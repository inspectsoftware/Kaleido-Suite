//! Plain data model and non-destructive timeline editing operations for Kaleido Suite:
//! projects (one tab each), their timelines in exact frame-based time, undo and redo,
//! and the project files they are kept in.
use kaleido_engine::{Codec, RateControl};
use kaleido_suite_media::{
    export::{AudioClipSpec, ExportConfig, ExportFormat, TextClipSpec, TimelineSpec, VideoClipSpec},
    fx::{ColorGrade, Effects, TextOverlay},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    io::Write,
    path::{Path, PathBuf},
};

/// A point or a length on a timeline, in flicks: 705,600,000 to a second, which every
/// common frame rate (23.976 to 120) and audio rate divides exactly.
pub type Ticks = i64;
pub const SECOND: Ticks = 705_600_000;

pub fn secs(t: Ticks) -> f32 {
    (t as f64 / SECOND as f64) as f32
}

pub fn ticks(secs: f64) -> Ticks {
    (secs * SECOND as f64).round() as Ticks
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Rate {
    pub num: u32,
    pub den: u32,
}

impl Default for Rate {
    fn default() -> Self {
        Self { num: 30, den: 1 }
    }
}

impl Rate {
    pub const STANDARD: [Rate; 9] = [
        Rate { num: 24000, den: 1001 },
        Rate { num: 24, den: 1 },
        Rate { num: 25, den: 1 },
        Rate { num: 30000, den: 1001 },
        Rate { num: 30, den: 1 },
        Rate { num: 50, den: 1 },
        Rate { num: 60000, den: 1001 },
        Rate { num: 60, den: 1 },
        Rate { num: 120, den: 1 },
    ];

    pub fn frame(self) -> Ticks {
        SECOND * self.den as Ticks / self.num.max(1) as Ticks
    }

    pub fn snap(self, t: Ticks) -> Ticks {
        let frame = self.frame();
        (t + frame / 2).div_euclid(frame) * frame
    }

    pub fn floor(self, t: Ticks) -> Ticks {
        t.div_euclid(self.frame()) * self.frame()
    }

    pub fn nearest(fps: f32) -> Rate {
        Self::STANDARD.into_iter().min_by(|a, b| (a.fps() - fps as f64).abs().total_cmp(&(b.fps() - fps as f64).abs())).unwrap_or_default()
    }

    pub fn fps(self) -> f64 {
        self.num as f64 / self.den.max(1) as f64
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum MediaKind {
    Video,
    Photo,
    Audio,
}

impl MediaKind {
    pub fn from_path(path: &Path) -> Self {
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        match ext.as_str() {
            "png" | "jpg" | "jpeg" | "bmp" | "gif" | "webp" => MediaKind::Photo,
            "wav" | "mp3" | "m4a" | "aac" | "flac" | "ogg" | "wma" => MediaKind::Audio,
            _ => MediaKind::Video,
        }
    }
}

/// A video, photo, or audio file imported into a project's Media bin.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct MediaAsset {
    pub id: u64,
    pub path: PathBuf,
    pub name: String,
    pub kind: MediaKind,
    /// A video's or a sound's length; 5 s for a photo.
    pub duration: Ticks,
    pub size: (u32, u32),
    pub fps: f32,
    pub has_audio: bool,
}

/// A video or photo clip on the V1 track.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct VideoClip {
    pub id: u64,
    pub asset_id: u64,
    pub path: PathBuf,
    pub name: String,
    pub is_photo: bool,
    pub timeline_start: Ticks,
    pub source_start: Ticks,
    pub duration: Ticks,
    pub max_source_duration: Ticks,
    pub audio_linked: bool,
    pub volume: f32,
    pub muted: bool,
    pub grade: ColorGrade,
    pub effects: Effects,
}

/// A sound clip on the A1 track: an imported sound, or a video's detached sound.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct AudioClip {
    pub id: u64,
    pub path: PathBuf,
    pub name: String,
    pub timeline_start: Ticks,
    pub source_start: Ticks,
    pub duration: Ticks,
    pub max_source_duration: Ticks,
    pub volume: f32,
    pub muted: bool,
    pub fade_in: f32,
    pub fade_out: f32,
}

/// A text overlay clip on the T1 track.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct TextClip {
    pub id: u64,
    pub timeline_start: Ticks,
    pub duration: Ticks,
    pub overlay: TextOverlay,
}

/// Where a clip sits on the timeline and which part of its source it shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Span {
    pub start: Ticks,
    pub source: Ticks,
    pub len: Ticks,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Edge {
    Body,
    Left,
    Right,
}

/// Where a clip lands when one of its edges, or the whole of it, is dragged `delta`
/// from `from`: on the frame grid, never before the timeline's start, never shorter
/// than a frame, and, when it has a source of `source_len`, never past its ends.
pub fn dragged(edge: Edge, from: Span, delta: Ticks, rate: Rate, source_len: Option<Ticks>) -> Span {
    let frame = rate.frame();
    match edge {
        Edge::Body => Span { start: rate.snap(from.start + delta).max(0), ..from },
        Edge::Left => {
            let lowest = source_len.map_or(-from.start, |_| (-from.start).max(-from.source));
            let shift = (rate.snap(from.start + delta) - from.start).clamp(lowest, (from.len - frame).max(lowest));
            Span { start: from.start + shift, source: from.source + if source_len.is_some() { shift } else { 0 }, len: from.len - shift }
        }
        Edge::Right => {
            let longest = source_len.map_or(Ticks::MAX, |len| len - from.source);
            let end = rate.snap(from.start + from.len + delta);
            Span { len: (end - from.start).clamp(frame.min(longest), longest.max(frame.min(longest))), ..from }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Selection {
    Video(u64),
    Audio(u64),
    Text(u64),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum InspectorTab {
    #[default]
    Color,
    Effects,
    Text,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum BitratePreset {
    Lower,
    #[default]
    Recommended,
    Higher,
    Custom,
}

impl BitratePreset {
    pub const ALL: [&'static str; 4] = ["Lower", "Recommended", "Higher", "Custom"];

    pub fn index(self) -> usize {
        match self {
            Self::Lower => 0,
            Self::Recommended => 1,
            Self::Higher => 2,
            Self::Custom => 3,
        }
    }

    pub fn from_index(i: usize) -> Self {
        match i {
            0 => Self::Lower,
            1 => Self::Recommended,
            2 => Self::Higher,
            _ => Self::Custom,
        }
    }

    pub fn kbps_for(self, height: u32, fps: u32) -> u32 {
        let base = match height {
            0..=540 => 4_000,
            541..=800 => 8_000,
            801..=1150 => 16_000,
            1151..=1600 => 28_000,
            _ => 50_000,
        };
        let fps_scale = if fps >= 60 { 1.45 } else { 1.0 };
        let mult = match self {
            Self::Lower => 0.6,
            Self::Recommended => 1.0,
            Self::Higher => 1.7,
            Self::Custom => 1.0,
        };
        ((base as f32) * fps_scale * mult).round() as u32
    }
}

pub const RESOLUTIONS: [(&str, u32, u32); 6] = [
    ("Source", 0, 0),
    ("4K", 3840, 2160),
    ("1440p", 2560, 1440),
    ("1080p", 1920, 1080),
    ("720p", 1280, 720),
    ("480p", 854, 480),
];

pub const FRAME_RATES: [(&str, u32); 6] = [
    ("24fps", 24),
    ("25fps", 25),
    ("30fps", 30),
    ("50fps", 50),
    ("60fps", 60),
    ("120fps", 120),
];

pub const FORMATS: [(&str, ExportFormat); 4] = [
    ("mp4", ExportFormat::Mp4),
    ("mov", ExportFormat::Mov),
    ("png", ExportFormat::Png),
    ("jpg", ExportFormat::Jpg),
];

mod rate_control {
    use super::RateControl;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(rate: &RateControl, to: S) -> Result<S::Ok, S::Error> {
        to.serialize_str(if *rate == RateControl::Cbr { "cbr" } else { "vbr" })
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<RateControl, D::Error> {
        Ok(if String::deserialize(from)? == "cbr" { RateControl::Cbr } else { RateControl::Vbr })
    }
}

/// The Export dialog's settings, kept with each project.
#[derive(Clone, Serialize, Deserialize)]
pub struct ExportUiState {
    pub timeline_name: String,
    pub name: String,
    pub folder: PathBuf,
    pub include_video: bool,
    pub video_expanded: bool,
    pub resolution: usize,
    pub bitrate_preset: BitratePreset,
    pub bitrate_kbps_text: String,
    #[serde(with = "rate_control")]
    pub rate_control: RateControl,
    pub codec: usize,
    pub format: usize,
    pub fps: usize,
}

impl ExportUiState {
    pub fn new(folder: PathBuf, project_name: &str) -> Self {
        Self {
            timeline_name: project_name.to_owned(),
            name: project_name.to_owned(),
            folder,
            include_video: true,
            video_expanded: true,
            resolution: 3,
            bitrate_preset: BitratePreset::Recommended,
            bitrate_kbps_text: "16000".to_owned(),
            rate_control: RateControl::Vbr,
            codec: 0,
            format: 0,
            fps: 2,
        }
    }

    pub fn format(&self) -> ExportFormat {
        if !self.include_video {
            return ExportFormat::Wav;
        }
        FORMATS.get(self.format).map_or(ExportFormat::Mp4, |(_, f)| *f)
    }

    pub fn output_path(&self) -> PathBuf {
        let stem = self.name.trim();
        let stem = if stem.is_empty() { "Untitled" } else { stem };
        self.folder.join(format!("{stem}.{}", self.format().extension()))
    }

    pub fn resolved_size(&self, source_size: (u32, u32)) -> (u32, u32) {
        let (_, w, h) = RESOLUTIONS.get(self.resolution).copied().unwrap_or(RESOLUTIONS[3]);
        if w == 0 || h == 0 {
            if source_size.0 >= 2 && source_size.1 >= 2 {
                (source_size.0 & !1, source_size.1 & !1)
            } else {
                (1920, 1080)
            }
        } else {
            (w, h)
        }
    }

    pub fn fps_value(&self) -> u32 {
        FRAME_RATES.get(self.fps).map_or(30, |(_, f)| *f)
    }

    pub fn bitrate_kbps(&self, source_size: (u32, u32)) -> u32 {
        self.bitrate_kbps_text
            .trim()
            .parse::<u32>()
            .unwrap_or_else(|_| {
                let (_, h) = self.resolved_size(source_size);
                self.bitrate_preset.kbps_for(h, self.fps_value())
            })
            .clamp(200, 300_000)
    }

    pub fn sync_preset_bitrate(&mut self, source_size: (u32, u32)) {
        if self.bitrate_preset != BitratePreset::Custom {
            let (_, h) = self.resolved_size(source_size);
            self.bitrate_kbps_text = self.bitrate_preset.kbps_for(h, self.fps_value()).to_string();
        }
    }

    pub fn to_config(&self, codecs: &[Codec], source_size: (u32, u32)) -> ExportConfig {
        let (width, height) = self.resolved_size(source_size);
        let codec = codecs.get(self.codec).copied().unwrap_or(Codec::H264);
        ExportConfig {
            output_path: free_path(&self.output_path()),
            include_video: self.include_video,
            width,
            height,
            bitrate_kbps: self.bitrate_kbps(source_size),
            rate_control: self.rate_control,
            codec,
            format: self.format(),
            fps: self.fps_value(),
        }
    }
}

/// `path` if nothing is there, otherwise the first free `name (2).ext`, `name (3).ext`...
pub fn free_path(path: &Path) -> PathBuf {
    if !path.exists() {
        return path.to_path_buf();
    }
    let stem = path.file_stem().map_or_else(String::new, |s| s.to_string_lossy().into_owned());
    let ext = path.extension().map_or_else(String::new, |e| format!(".{}", e.to_string_lossy()));
    (2..).map(|n| path.with_file_name(format!("{stem} ({n}){ext}"))).find(|p| !p.exists()).unwrap_or_else(|| path.to_path_buf())
}

/// What an edit changes, and so what undo and redo step through: the media bin and
/// the timeline.
#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
pub struct Doc {
    pub rate: Rate,
    pub next_id: u64,
    pub media: Vec<MediaAsset>,
    pub video_clips: Vec<VideoClip>,
    pub audio_clips: Vec<AudioClip>,
    pub text_clips: Vec<TextClip>,
}

impl Doc {
    /// Moves the timeline to another frame rate, every clip onto its frames.
    pub fn adopt(&mut self, rate: Rate) {
        if rate == self.rate {
            return;
        }
        self.rate = rate;
        let fit = |start: &mut Ticks, len: &mut Ticks| {
            *start = rate.snap(*start);
            *len = rate.floor(*len).max(rate.frame());
        };
        self.video_clips.iter_mut().for_each(|c| fit(&mut c.timeline_start, &mut c.duration));
        self.audio_clips.iter_mut().for_each(|c| fit(&mut c.timeline_start, &mut c.duration));
        self.text_clips.iter_mut().for_each(|c| fit(&mut c.timeline_start, &mut c.duration));
    }
}

#[derive(Default)]
pub struct History {
    undo: Vec<Doc>,
    redo: Vec<Doc>,
    committed: Doc,
}

const UNDO_STEPS: usize = 200;
const PROJECT_FORMAT: &str = "kaleido-suite-project";
const PROJECT_VERSION: u64 = 1;

/// One project: its media bin, timeline, playhead and export settings, in a tab of its
/// own and kept in a file of its own.
#[derive(Serialize, Deserialize)]
pub struct SuiteProject {
    #[serde(skip)]
    pub id: u64,
    pub name: String,
    pub doc: Doc,
    #[serde(skip)]
    pub playhead: Ticks,
    /// Pixels per second on the timeline.
    pub zoom: f32,
    pub export: ExportUiState,
    #[serde(skip)]
    pub selected: Option<Selection>,
    #[serde(skip)]
    pub inspector_tab: InspectorTab,
    #[serde(skip)]
    pub history: History,
    #[serde(skip)]
    pub file: Option<PathBuf>,
    #[serde(skip)]
    saved: String,
}

impl SuiteProject {
    pub fn new(id: u64, name: String, export_folder: PathBuf) -> Self {
        let export = ExportUiState::new(export_folder, &name);
        Self {
            id,
            name,
            doc: Doc { next_id: 1, ..Doc::default() },
            playhead: 0,
            zoom: 60.0,
            export,
            selected: None,
            inspector_tab: InspectorTab::Color,
            history: History { committed: Doc { next_id: 1, ..Doc::default() }, ..History::default() },
            file: None,
            saved: String::new(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.doc.media.is_empty() && self.doc.video_clips.is_empty() && self.doc.audio_clips.is_empty() && self.doc.text_clips.is_empty()
    }

    fn to_json(&self) -> String {
        serde_json::to_string_pretty(&serde_json::json!({ "format": PROJECT_FORMAT, "version": PROJECT_VERSION, "project": self })).unwrap_or_default()
    }

    /// Reads a project file. A file from a newer Kaleido Suite is refused, not guessed at.
    pub fn load(file: &Path, id: u64) -> Result<Self, String> {
        let text = std::fs::read_to_string(file).map_err(|e| format!("Could not open {}: {e}", file.display()))?;
        let mut value: serde_json::Value = serde_json::from_str(&text).map_err(|e| format!("{} is not a project: {e}", file.display()))?;
        if value["format"] != PROJECT_FORMAT {
            return Err(format!("{} is not a Kaleido Suite project", file.display()));
        }
        if value["version"].as_u64().is_none_or(|version| version > PROJECT_VERSION) {
            return Err(format!("{} was saved by a newer Kaleido Suite", file.display()));
        }
        let mut project: SuiteProject = serde_json::from_value(value["project"].take()).map_err(|e| format!("{} is damaged: {e}", file.display()))?;
        project.id = id;
        if !Rate::STANDARD.contains(&project.doc.rate) {
            project.doc.rate = Rate::nearest(project.doc.rate.fps() as f32);
        }
        project.history.committed = project.doc.clone();
        project.file = Some(file.to_path_buf());
        project.saved = project.to_json();
        Ok(project)
    }

    /// Writes the project to its file when it changed since the last write, through a
    /// temporary file, so a crash mid-write never leaves a half-written project. An
    /// empty project that was never saved gets no file.
    pub fn save(&mut self, folder: &Path) -> std::io::Result<bool> {
        let json = self.to_json();
        if json == self.saved || (self.file.is_none() && self.is_empty()) {
            return Ok(false);
        }
        std::fs::create_dir_all(self.file.as_deref().and_then(Path::parent).unwrap_or(folder))?;
        let file = match &self.file {
            Some(file) => file.clone(),
            None => {
                let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
                (0..).map(|n| folder.join(format!("{stamp}-{n}.kproj"))).find(|f| !f.exists()).unwrap_or_default()
            }
        };
        let temporary = file.with_extension("kproj.tmp");
        let mut written = std::fs::File::create(&temporary)?;
        written.write_all(json.as_bytes())?;
        written.sync_all()?;
        drop(written);
        std::fs::rename(&temporary, &file)?;
        self.file = Some(file);
        self.saved = json;
        Ok(true)
    }

    fn alloc_id(&mut self) -> u64 {
        let id = self.doc.next_id;
        self.doc.next_id += 1;
        id
    }

    fn frame(&self) -> Ticks {
        self.doc.rate.frame()
    }

    pub fn set_playhead(&mut self, t: Ticks) {
        self.playhead = self.doc.rate.snap(t).clamp(0, self.duration().max(0));
    }

    /// Adds a media file to this project's Media bin (returns its asset ID; deduplicates by path).
    pub fn add_media(&mut self, path: PathBuf, duration: Option<f32>, size: (u32, u32), fps: f32, has_audio: bool) -> u64 {
        if let Some(existing) = self.doc.media.iter().find(|m| m.path == path) {
            return existing.id;
        }
        let id = self.alloc_id();
        let kind = MediaKind::from_path(&path);
        let name = path.file_name().map_or_else(|| "Media".to_owned(), |n| n.to_string_lossy().into_owned());
        let secs = match kind {
            MediaKind::Photo => 5.0,
            MediaKind::Video => duration.unwrap_or(10.0).max(0.5),
            MediaKind::Audio => duration.unwrap_or(5.0).max(0.25),
        };
        self.doc.media.push(MediaAsset {
            id,
            path,
            name,
            kind,
            duration: ticks(secs as f64),
            size: if kind == MediaKind::Audio { (0, 0) } else { size },
            fps: if kind == MediaKind::Audio { 0.0 } else { fps },
            has_audio: match kind {
                MediaKind::Audio => true,
                MediaKind::Video => has_audio,
                MediaKind::Photo => false,
            },
        });
        id
    }

    /// Drops a Media bin asset onto its track (V1 for a video or photo, A1 for a sound),
    /// at `at` or after the track's last clip. The first video sets the timeline's frame
    /// rate.
    pub fn add_asset_to_timeline(&mut self, asset_id: u64, at: Option<Ticks>) -> Option<u64> {
        let asset = self.doc.media.iter().find(|m| m.id == asset_id)?.clone();
        if asset.kind == MediaKind::Video && self.doc.video_clips.is_empty() && asset.fps > 0.0 {
            self.doc.rate = Rate::nearest(asset.fps);
        }
        let rate = self.doc.rate;
        let length = rate.floor(asset.duration).max(self.frame());
        let clip_id = self.alloc_id();
        match asset.kind {
            MediaKind::Audio => {
                let start = rate.snap(at.unwrap_or_else(|| self.audio_end()).max(0));
                self.doc.audio_clips.push(AudioClip {
                    id: clip_id,
                    path: asset.path,
                    name: asset.name,
                    timeline_start: start,
                    source_start: 0,
                    duration: length,
                    max_source_duration: asset.duration,
                    volume: 1.0,
                    muted: false,
                    fade_in: 0.0,
                    fade_out: 0.0,
                });
                self.selected = Some(Selection::Audio(clip_id));
            }
            MediaKind::Video | MediaKind::Photo => {
                let is_photo = asset.kind == MediaKind::Photo;
                let start = rate.snap(at.unwrap_or_else(|| self.video_end()).max(0));
                self.doc.video_clips.push(VideoClip {
                    id: clip_id,
                    asset_id,
                    path: asset.path,
                    name: asset.name,
                    is_photo,
                    timeline_start: start,
                    source_start: 0,
                    duration: length,
                    max_source_duration: if is_photo { 3600 * SECOND } else { asset.duration },
                    audio_linked: asset.has_audio,
                    volume: 1.0,
                    muted: false,
                    grade: ColorGrade::default(),
                    effects: Effects::default(),
                });
                self.resolve_video_overlaps(clip_id);
                self.selected = Some(Selection::Video(clip_id));
            }
        }
        Some(clip_id)
    }

    pub fn remove_media(&mut self, asset_id: u64) {
        self.doc.media.retain(|m| m.id != asset_id);
    }

    /// Moves the given video clip to the end of `video_clips` so it renders on top while dragging.
    pub fn bring_video_to_front(&mut self, id: u64) {
        if let Some(pos) = self.doc.video_clips.iter().position(|c| c.id == id) {
            let clip = self.doc.video_clips.remove(pos);
            self.doc.video_clips.push(clip);
        }
    }

    /// Resolves any V1 overlaps with `active_id` using standard single-track overwrite behavior:
    /// overlapped portions of other video clips are trimmed, split, or removed so clips never
    /// play underneath each other or leave stale tail duration.
    pub fn resolve_video_overlaps(&mut self, active_id: u64) {
        let Some(active) = self.doc.video_clips.iter().find(|c| c.id == active_id).cloned() else { return };
        let a0 = active.timeline_start;
        let a1 = active.timeline_start + active.duration;
        let min_piece = self.frame();

        let mut next = Vec::with_capacity(self.doc.video_clips.len() + 1);
        let old = std::mem::take(&mut self.doc.video_clips);
        for mut c in old {
            if c.id == active_id {
                next.push(c);
                continue;
            }
            let o0 = c.timeline_start;
            let o1 = c.timeline_start + c.duration;
            if o1 <= a0 || o0 >= a1 {
                next.push(c);
                continue;
            }
            if a0 <= o0 && a1 >= o1 {
                continue;
            }
            if o0 < a0 && a1 < o1 {
                let left_dur = a0 - o0;
                let right_dur = o1 - a1;
                if left_dur >= min_piece {
                    let mut left = c.clone();
                    left.duration = left_dur;
                    next.push(left);
                }
                if right_dur >= min_piece {
                    let mut right = c;
                    right.id = self.alloc_id();
                    if !right.is_photo {
                        right.source_start += a1 - o0;
                    }
                    right.timeline_start = a1;
                    right.duration = right_dur;
                    next.push(right);
                }
                continue;
            }
            if o0 < a0 {
                let new_dur = a0 - o0;
                if new_dur >= min_piece {
                    c.duration = new_dur;
                    next.push(c);
                }
                continue;
            }
            let new_dur = o1 - a1;
            if new_dur >= min_piece {
                if !c.is_photo {
                    c.source_start += a1 - o0;
                }
                c.timeline_start = a1;
                c.duration = new_dur;
                next.push(c);
            }
        }
        self.doc.video_clips = next;
        self.playhead = self.playhead.min(self.duration());
    }

    /// Adds a new text overlay clip on T1 at the current playhead.
    pub fn add_text_clip(&mut self) -> u64 {
        let id = self.alloc_id();
        let start = self.doc.rate.snap(self.playhead.max(0));
        self.doc.text_clips.push(TextClip { id, timeline_start: start, duration: self.doc.rate.floor(4 * SECOND), overlay: TextOverlay::default() });
        self.selected = Some(Selection::Text(id));
        self.inspector_tab = InspectorTab::Text;
        id
    }

    /// Splits the selected clip (or the video clip under the playhead) at the playhead,
    /// leaving at least a frame on each side.
    pub fn split_at_playhead(&mut self) -> bool {
        let t = self.doc.rate.snap(self.playhead);
        let frame = self.frame();
        let inside = |start: Ticks, len: Ticks| t >= start + frame && t <= start + len - frame;
        let target = self.selected.or_else(|| self.doc.video_clips.iter().rfind(|c| inside(c.timeline_start, c.duration)).map(|c| Selection::Video(c.id)));
        let new_id = self.doc.next_id;
        let split = match target {
            Some(Selection::Video(id)) => split_in(&mut self.doc.video_clips, id, t, new_id, inside),
            Some(Selection::Audio(id)) => split_in(&mut self.doc.audio_clips, id, t, new_id, inside),
            Some(Selection::Text(id)) => split_in(&mut self.doc.text_clips, id, t, new_id, inside),
            None => false,
        };
        if split {
            self.doc.next_id += 1;
        }
        split
    }

    /// Detaches audio from the selected video clip onto the A1 audio track.
    pub fn detach_audio(&mut self) -> bool {
        let Some(Selection::Video(id)) = self.selected else { return false };
        let Some(idx) = self.doc.video_clips.iter().position(|c| c.id == id) else { return false };
        let clip = self.doc.video_clips[idx].clone();
        if clip.is_photo || !clip.audio_linked {
            return false;
        }
        let audio_id = self.alloc_id();
        self.doc.audio_clips.push(AudioClip {
            id: audio_id,
            path: clip.path,
            name: format!("{} (Audio)", clip.name),
            timeline_start: clip.timeline_start,
            source_start: clip.source_start,
            duration: clip.duration,
            max_source_duration: clip.max_source_duration,
            volume: clip.volume,
            muted: clip.muted,
            fade_in: clip.effects.fade_in,
            fade_out: clip.effects.fade_out,
        });
        self.doc.video_clips[idx].audio_linked = false;
        self.selected = Some(Selection::Audio(audio_id));
        true
    }

    /// Deletes the currently selected clip.
    pub fn delete_selected(&mut self) -> bool {
        let Some(sel) = self.selected.take() else { return false };
        match sel {
            Selection::Video(id) => self.doc.video_clips.retain(|c| c.id != id),
            Selection::Audio(id) => self.doc.audio_clips.retain(|c| c.id != id),
            Selection::Text(id) => self.doc.text_clips.retain(|c| c.id != id),
        }
        true
    }

    fn forget_missing_selection(&mut self) {
        let exists = match self.selected {
            Some(Selection::Video(id)) => self.doc.video_clips.iter().any(|c| c.id == id),
            Some(Selection::Audio(id)) => self.doc.audio_clips.iter().any(|c| c.id == id),
            Some(Selection::Text(id)) => self.doc.text_clips.iter().any(|c| c.id == id),
            None => true,
        };
        if !exists {
            self.selected = None;
        }
    }

    /// Makes the timeline as it is now one undo step, if it differs from the last one.
    fn commit(&mut self) {
        if self.doc != self.history.committed {
            let before = std::mem::replace(&mut self.history.committed, self.doc.clone());
            self.history.undo.push(before);
            if self.history.undo.len() > UNDO_STEPS {
                self.history.undo.remove(0);
            }
            self.history.redo.clear();
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.history.undo.is_empty() || self.doc != self.history.committed
    }

    pub fn can_redo(&self) -> bool {
        !self.history.redo.is_empty()
    }

    pub fn undo(&mut self) -> bool {
        self.commit();
        let Some(before) = self.history.undo.pop() else { return false };
        let now = std::mem::replace(&mut self.doc, before.clone());
        self.history.redo.push(now);
        self.history.committed = before;
        self.forget_missing_selection();
        self.set_playhead(self.playhead);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(after) = self.history.redo.pop() else { return false };
        let now = std::mem::replace(&mut self.doc, after.clone());
        self.history.undo.push(now);
        self.history.committed = after;
        self.forget_missing_selection();
        self.set_playhead(self.playhead);
        true
    }

    /// Changes the timeline and every step of its history alike, for facts learned
    /// about the media that are not an edit (a file's real length once it is read).
    pub fn learn(&mut self, mut fix: impl FnMut(&mut Doc)) {
        fix(&mut self.doc);
        fix(&mut self.history.committed);
        self.history.undo.iter_mut().chain(self.history.redo.iter_mut()).for_each(fix);
    }

    /// What reading a file found: its length, picture size, frame rate and whether it
    /// has sound. A sound clip that held the whole file grows or shrinks to its real
    /// length; a trimmed one keeps its trim. The timeline takes the frame rate of its
    /// only video.
    pub fn learn_file(&mut self, path: &Path, length: Option<Ticks>, size: (u32, u32), fps: f32, has_audio: bool) {
        self.learn(|doc| {
            if let Some(asset) = doc.media.iter_mut().find(|m| m.path == path) {
                if let Some(length) = length {
                    asset.duration = length;
                }
                if size.0 > 0 && size.1 > 0 {
                    asset.size = size;
                }
                asset.fps = fps;
                asset.has_audio = has_audio;
            }
            if fps > 0.0 && doc.video_clips.len() == 1 && doc.video_clips[0].path == path {
                doc.adopt(Rate::nearest(fps));
            }
            let (Some(length), rate) = (length, doc.rate) else { return };
            for ac in doc.audio_clips.iter_mut().filter(|ac| ac.path == path && ac.max_source_duration != length) {
                let whole = ac.source_start == 0 && ac.duration == rate.floor(ac.max_source_duration).max(rate.frame());
                ac.max_source_duration = length;
                if whole {
                    ac.duration = rate.floor(length).max(rate.frame());
                }
            }
        });
        self.set_playhead(self.playhead);
    }

    pub fn video_end(&self) -> Ticks {
        self.doc.video_clips.iter().map(|c| c.timeline_start + c.duration).max().unwrap_or(0)
    }

    pub fn audio_end(&self) -> Ticks {
        self.doc.audio_clips.iter().map(|c| c.timeline_start + c.duration).max().unwrap_or(0)
    }

    pub fn duration(&self) -> Ticks {
        let text = self.doc.text_clips.iter().map(|c| c.timeline_start + c.duration).max().unwrap_or(0);
        self.video_end().max(self.audio_end()).max(text)
    }

    pub fn source_size(&self) -> (u32, u32) {
        self.doc
            .video_clips
            .iter()
            .filter_map(|c| self.doc.media.iter().find(|m| m.id == c.asset_id))
            .map(|asset| asset.size)
            .find(|size| size.0 >= 2 && size.1 >= 2)
            .unwrap_or((1920, 1080))
    }

    /// Cheap content fingerprint of all audible clip settings so live playback
    /// immediately reflects volume, mute, fade, trim, or track changes.
    pub fn audio_fingerprint(&self) -> u64 {
        self.to_timeline_spec().audio_fingerprint()
    }

    pub fn to_timeline_spec(&self) -> TimelineSpec {
        TimelineSpec {
            video_clips: self
                .doc
                .video_clips
                .iter()
                .map(|c| VideoClipSpec {
                    path: c.path.clone(),
                    is_photo: c.is_photo,
                    timeline_start: secs(c.timeline_start),
                    source_start: secs(c.source_start),
                    duration: secs(c.duration),
                    audio_linked: c.audio_linked,
                    volume: c.volume,
                    muted: c.muted,
                    grade: c.grade,
                    effects: c.effects,
                })
                .collect(),
            audio_clips: self
                .doc
                .audio_clips
                .iter()
                .map(|c| AudioClipSpec {
                    path: c.path.clone(),
                    timeline_start: secs(c.timeline_start),
                    source_start: secs(c.source_start),
                    duration: secs(c.duration),
                    volume: c.volume,
                    muted: c.muted,
                    fade_in: c.fade_in,
                    fade_out: c.fade_out,
                })
                .collect(),
            text_clips: self
                .doc
                .text_clips
                .iter()
                .map(|c| TextClipSpec { timeline_start: secs(c.timeline_start), duration: secs(c.duration), overlay: c.overlay.clone() })
                .collect(),
        }
    }
}

trait Piece: Clone {
    fn id(&self) -> u64;
    fn span(&self) -> (Ticks, Ticks);
    fn cut(&mut self, at: Ticks, id: u64) -> Self;
}

impl Piece for VideoClip {
    fn id(&self) -> u64 {
        self.id
    }

    fn span(&self) -> (Ticks, Ticks) {
        (self.timeline_start, self.duration)
    }

    fn cut(&mut self, at: Ticks, id: u64) -> Self {
        let before = at - self.timeline_start;
        let source_start = if self.is_photo { self.source_start } else { self.source_start + before };
        let after = Self { id, timeline_start: at, source_start, duration: self.duration - before, ..self.clone() };
        self.duration = before;
        after
    }
}

impl Piece for AudioClip {
    fn id(&self) -> u64 {
        self.id
    }

    fn span(&self) -> (Ticks, Ticks) {
        (self.timeline_start, self.duration)
    }

    fn cut(&mut self, at: Ticks, id: u64) -> Self {
        let before = at - self.timeline_start;
        let after = Self { id, timeline_start: at, source_start: self.source_start + before, duration: self.duration - before, ..self.clone() };
        self.duration = before;
        after
    }
}

impl Piece for TextClip {
    fn id(&self) -> u64 {
        self.id
    }

    fn span(&self) -> (Ticks, Ticks) {
        (self.timeline_start, self.duration)
    }

    fn cut(&mut self, at: Ticks, id: u64) -> Self {
        let before = at - self.timeline_start;
        let after = Self { id, timeline_start: at, duration: self.duration - before, ..self.clone() };
        self.duration = before;
        after
    }
}

fn split_in<C: Piece>(clips: &mut Vec<C>, id: u64, at: Ticks, new_id: u64, inside: impl Fn(Ticks, Ticks) -> bool) -> bool {
    let Some(idx) = clips.iter().position(|c| c.id() == id) else { return false };
    let (start, len) = clips[idx].span();
    if !inside(start, len) {
        return false;
    }
    let after = clips[idx].cut(at, new_id);
    clips.insert(idx + 1, after);
    true
}

/// A project listed in the Projects window, read from its file.
pub struct SavedProject {
    pub file: PathBuf,
    pub name: String,
    pub clips: usize,
    pub modified: std::time::SystemTime,
}

/// The projects kept in `folder`, most recently changed first.
pub fn saved_projects(folder: &Path) -> Vec<SavedProject> {
    let mut found: Vec<SavedProject> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|file| file.extension().is_some_and(|ext| ext == "kproj"))
        .filter_map(|file| {
            let modified = std::fs::metadata(&file).and_then(|m| m.modified()).ok()?;
            let value: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&file).ok()?).ok()?;
            let project = &value["project"];
            let doc = &project["doc"];
            let clips = ["video_clips", "audio_clips", "text_clips"].iter().map(|k| doc[k].as_array().map_or(0, Vec::len)).sum();
            Some(SavedProject { name: project["name"].as_str().unwrap_or("Untitled").to_owned(), clips, modified, file })
        })
        .collect();
    found.sort_by(|a, b| b.modified.cmp(&a.modified));
    found
}

pub struct SuiteState {
    next_project_id: u64,
    pub default_export_folder: PathBuf,
    pub projects: Vec<SuiteProject>,
    pub active_project: usize,
    pub thumbs: HashMap<PathBuf, eframe::egui::TextureHandle>,
    pub playing: bool,
    pub play_gen: u64,
    pub playing_audio_fp: Option<u64>,
    pub last_tick: f64,
    /// Asset ID currently being dragged from the Media bin toward the Timeline.
    pub dragging_asset: Option<u64>,
    pub drag: Option<(u64, Edge, Span)>,
    pub renaming: Option<usize>,
    pub projects_list: Option<Vec<SavedProject>>,
    /// Export modal open state.
    pub export_open: bool,
    /// Active background export progress (0.0..=1.0) if running.
    pub export_progress: Option<f32>,
    /// Last export error message, shown right inside the Export modal.
    pub export_error: Option<String>,
    /// Current rendered preview frame texture + generation counter to trigger re-render.
    pub preview: Option<eframe::egui::TextureHandle>,
    pub preview_dirty: bool,
    pub preview_exact: bool,
    pub preview_undecodable: bool,
    pub scrubbing: bool,
    pub preview_revision: u64,
    settled_revision: u64,
}

impl SuiteState {
    pub fn new(export_folder: PathBuf) -> Self {
        let first = SuiteProject::new(1, "Project 1".to_owned(), export_folder.clone());
        Self {
            next_project_id: 2,
            default_export_folder: export_folder,
            projects: vec![first],
            active_project: 0,
            thumbs: HashMap::new(),
            playing: false,
            play_gen: 0,
            playing_audio_fp: None,
            last_tick: 0.0,
            dragging_asset: None,
            drag: None,
            renaming: None,
            projects_list: None,
            export_open: false,
            export_progress: None,
            export_error: None,
            preview: None,
            preview_dirty: true,
            preview_exact: true,
            preview_undecodable: false,
            scrubbing: false,
            preview_revision: 0,
            settled_revision: 0,
        }
    }

    pub fn project(&self) -> &SuiteProject {
        &self.projects[self.active_project.min(self.projects.len().saturating_sub(1))]
    }

    pub fn project_mut(&mut self) -> &mut SuiteProject {
        let idx = self.active_project.min(self.projects.len().saturating_sub(1));
        &mut self.projects[idx]
    }

    pub fn fresh_name(&self, taken: &[String]) -> String {
        (1..).map(|n| format!("Project {n}")).find(|name| !taken.contains(name) && !self.projects.iter().any(|p| &p.name == name)).unwrap_or_default()
    }

    /// Creates a new empty project tab and switches to it. Returns its index. `taken`
    /// holds the names of saved projects, so a new one is not named like one of them.
    pub fn new_project(&mut self, taken: &[String]) -> usize {
        let name = self.fresh_name(taken);
        let id = self.next_project_id;
        self.next_project_id += 1;
        self.projects.push(SuiteProject::new(id, name, self.default_export_folder.clone()));
        self.show_project(self.projects.len() - 1);
        self.active_project
    }

    /// Opens a saved project in a new tab, or switches to its tab when it is open.
    pub fn open_project(&mut self, file: &Path) -> Result<usize, String> {
        if let Some(idx) = self.projects.iter().position(|p| p.file.as_deref() == Some(file)) {
            self.switch_project(idx);
            return Ok(idx);
        }
        let project = SuiteProject::load(file, self.next_project_id)?;
        self.next_project_id += 1;
        self.projects.push(project);
        self.show_project(self.projects.len() - 1);
        Ok(self.active_project)
    }

    fn show_project(&mut self, idx: usize) {
        if self.playing
            && let Some(proj) = self.projects.get_mut(self.active_project)
        {
            proj.set_playhead(proj.playhead);
        }
        self.active_project = idx;
        self.playing = false;
        self.dragging_asset = None;
        self.drag = None;
        self.renaming = None;
        self.settled_revision = self.preview_revision;
        self.mark_dirty();
    }

    /// Switches to another open project tab.
    pub fn switch_project(&mut self, idx: usize) {
        if idx < self.projects.len() && idx != self.active_project {
            self.settle(false);
            self.show_project(idx);
        }
    }

    /// Closes a project tab, if another one stays open. Its file is kept.
    pub fn close_project(&mut self, idx: usize) -> Option<SuiteProject> {
        if self.projects.len() <= 1 || idx >= self.projects.len() {
            return None;
        }
        self.settle(false);
        let closed = self.projects.remove(idx);
        let active = if self.active_project > idx || self.active_project >= self.projects.len() { self.active_project.saturating_sub(1) } else { self.active_project };
        self.show_project(active.min(self.projects.len() - 1));
        Some(closed)
    }

    pub fn mark_dirty(&mut self) {
        self.preview_dirty = true;
        self.preview_exact = true;
        self.preview_revision = self.preview_revision.wrapping_add(1);
    }

    pub fn mark_scrub_dirty(&mut self) {
        self.preview_dirty = true;
        self.preview_exact = false;
        self.preview_revision = self.preview_revision.wrapping_add(1);
    }

    /// Called once a frame: while nothing is held (a drag, a slider, a text being
    /// typed), the changes made since the last call become one undo step.
    pub fn settle(&mut self, busy: bool) {
        if busy || self.settled_revision == self.preview_revision {
            return;
        }
        self.settled_revision = self.preview_revision;
        self.project_mut().commit();
    }

    pub fn undo(&mut self) -> bool {
        self.settle(false);
        let done = self.project_mut().undo();
        if done {
            self.drag = None;
            self.mark_dirty();
            self.settled_revision = self.preview_revision;
        }
        done
    }

    pub fn redo(&mut self) -> bool {
        self.settle(false);
        let done = self.project_mut().redo();
        if done {
            self.drag = None;
            self.mark_dirty();
            self.settled_revision = self.preview_revision;
        }
        done
    }

    pub fn add_media(&mut self, path: PathBuf, duration: Option<f32>, size: (u32, u32), fps: f32, has_audio: bool) -> u64 {
        let id = self.project_mut().add_media(path, duration, size, fps, has_audio);
        self.mark_dirty();
        id
    }

    pub fn remove_media(&mut self, asset_id: u64) {
        self.project_mut().remove_media(asset_id);
        self.mark_dirty();
    }

    pub fn add_asset_to_timeline(&mut self, asset_id: u64, at: Option<Ticks>) -> Option<u64> {
        let id = self.project_mut().add_asset_to_timeline(asset_id, at)?;
        self.mark_dirty();
        Some(id)
    }

    pub fn add_text_clip(&mut self) -> u64 {
        let id = self.project_mut().add_text_clip();
        self.mark_dirty();
        id
    }

    pub fn split_at_playhead(&mut self) -> bool {
        let done = self.project_mut().split_at_playhead();
        if done {
            self.mark_dirty();
        }
        done
    }

    pub fn detach_audio(&mut self) -> bool {
        let done = self.project_mut().detach_audio();
        if done {
            self.mark_dirty();
        }
        done
    }

    pub fn delete_selected(&mut self) -> bool {
        let done = self.project_mut().delete_selected();
        if done {
            self.mark_dirty();
        }
        done
    }

    pub fn step(&mut self, frames: i64) {
        let proj = self.project_mut();
        let to = proj.playhead + frames * proj.doc.rate.frame();
        proj.set_playhead(to);
        self.mark_dirty();
    }

    pub fn video_end(&self) -> Ticks {
        self.project().video_end()
    }

    pub fn audio_end(&self) -> Ticks {
        self.project().audio_end()
    }

    pub fn duration(&self) -> Ticks {
        self.project().duration()
    }

    pub fn source_size(&self) -> (u32, u32) {
        self.project().source_size()
    }

    pub fn to_timeline_spec(&self) -> TimelineSpec {
        self.project().to_timeline_spec()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(secs: f64) -> Ticks {
        ticks(secs)
    }

    fn state() -> SuiteState {
        SuiteState::new(PathBuf::from("C:/Downloads"))
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("kaleido-suite-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn every_common_rate_has_a_whole_number_of_ticks_a_frame() {
        for rate in Rate::STANDARD {
            assert_eq!(rate.frame() * rate.num as Ticks, SECOND * rate.den as Ticks, "{rate:?}");
        }
        let ntsc = Rate { num: 30000, den: 1001 };
        assert_eq!(ntsc.snap(ntsc.frame() * 3 + ntsc.frame() / 3), ntsc.frame() * 3);
        assert_eq!(ntsc.snap(ntsc.frame() * 3 - ntsc.frame() / 3), ntsc.frame() * 3);
        assert_eq!(Rate::nearest(29.97), ntsc);
        assert_eq!(Rate::nearest(59.94), Rate { num: 60000, den: 1001 });
        assert_eq!(Rate::nearest(25.0), Rate { num: 25, den: 1 });
    }

    #[test]
    fn drags_land_on_frames_and_stay_inside_the_source() {
        let rate = Rate::default();
        let frame = rate.frame();
        let from = Span { start: s(2.0), source: s(1.0), len: s(3.0) };
        let moved = dragged(Edge::Body, from, s(0.51), rate, Some(s(10.0)));
        assert_eq!(moved.start % frame, 0);
        assert_eq!(moved.start, rate.snap(s(2.51)));
        assert_eq!(dragged(Edge::Body, from, -s(5.0), rate, Some(s(10.0))).start, 0);
        assert_eq!(dragged(Edge::Left, from, -s(4.0), rate, Some(s(10.0))), Span { start: s(1.0), source: 0, len: s(4.0) });
        assert_eq!(dragged(Edge::Left, from, s(9.0), rate, Some(s(10.0))).len, frame);
        assert_eq!(dragged(Edge::Right, from, s(20.0), rate, Some(s(10.0))).len, s(9.0));
        assert_eq!(dragged(Edge::Right, from, -s(20.0), rate, Some(s(10.0))).len, frame);
        assert_eq!(dragged(Edge::Left, from, -s(1.0), rate, None), Span { start: s(1.0), source: s(1.0), len: s(4.0) });
    }

    #[test]
    fn split_and_detach_audio_work_cleanly() {
        let mut st = state();
        let a = st.add_media(PathBuf::from("clip.mp4"), Some(10.0), (1920, 1080), 60.0, true);
        let c = st.add_asset_to_timeline(a, Some(0)).unwrap();
        assert_eq!(st.duration(), s(10.0));
        assert_eq!(st.project().doc.rate, Rate { num: 60, den: 1 });

        st.project_mut().set_playhead(s(4.0));
        st.project_mut().selected = Some(Selection::Video(c));
        assert!(st.split_at_playhead());
        let clips = &st.project().doc.video_clips;
        assert_eq!(clips.len(), 2);
        assert_eq!((clips[0].duration, clips[1].timeline_start, clips[1].source_start, clips[1].duration), (s(4.0), s(4.0), s(4.0), s(6.0)));
        assert_ne!(clips[0].id, clips[1].id);

        let first_id = clips[0].id;
        st.project_mut().selected = Some(Selection::Video(first_id));
        assert!(st.detach_audio());
        assert!(!st.project().doc.video_clips[0].audio_linked);
        assert_eq!(st.project().doc.audio_clips[0].duration, s(4.0));

        assert!(st.delete_selected());
        assert!(st.project().doc.audio_clips.is_empty());
    }

    #[test]
    fn direct_audio_import_places_on_audio_track() {
        let mut st = state();
        let a = st.add_media(PathBuf::from("boom.mp3"), Some(3.5), (0, 0), 0.0, true);
        assert_eq!(st.project().doc.media[0].kind, MediaKind::Audio);
        let clip_id = st.add_asset_to_timeline(a, Some(s(1.0))).unwrap();
        assert!(st.project().doc.video_clips.is_empty());
        let clip = &st.project().doc.audio_clips[0];
        assert_eq!((clip.id, clip.timeline_start, clip.duration), (clip_id, s(1.0), s(3.5)));
        assert_eq!(st.project().selected, Some(Selection::Audio(clip_id)));
    }

    #[test]
    fn overlapping_cut_clips_overwrite_underneath() {
        let mut st = state();
        let a = st.add_media(PathBuf::from("clip.mp4"), Some(10.0), (1920, 1080), 60.0, true);
        let c = st.add_asset_to_timeline(a, Some(0)).unwrap();
        st.project_mut().set_playhead(s(5.0));
        st.project_mut().selected = Some(Selection::Video(c));
        assert!(st.split_at_playhead());

        let right_id = st.project().doc.video_clips[1].id;
        st.project_mut().doc.video_clips[1].timeline_start = s(2.0);
        st.project_mut().resolve_video_overlaps(right_id);

        let clips = &st.project().doc.video_clips;
        assert_eq!(clips.len(), 2);
        assert_eq!((clips[0].timeline_start, clips[0].duration), (0, s(2.0)));
        assert_eq!((clips[1].timeline_start, clips[1].source_start, clips[1].duration), (s(2.0), s(5.0), s(5.0)));
        assert_eq!(st.duration(), s(7.0));
    }

    #[test]
    fn multiple_projects_keep_independent_timelines() {
        let mut st = state();
        let a1 = st.add_media(PathBuf::from("one.mp4"), Some(8.0), (1920, 1080), 60.0, true);
        st.add_asset_to_timeline(a1, Some(0));
        assert_eq!(st.duration(), s(8.0));

        assert_eq!(st.new_project(&["Project 2".to_owned()]), 1);
        assert_eq!(st.project().name, "Project 3");
        assert_eq!(st.duration(), 0);
        let a2 = st.add_media(PathBuf::from("two.mp4"), Some(4.0), (1280, 720), 30.0, true);
        st.add_asset_to_timeline(a2, Some(0));
        assert_eq!(st.duration(), s(4.0));

        st.switch_project(0);
        assert_eq!(st.duration(), s(8.0));
        assert!(st.close_project(1).is_some());
        assert!(st.close_project(0).is_none());
    }

    #[test]
    fn audio_fingerprint_tracks_volume_and_mute() {
        let mut st = state();
        let a = st.add_media(PathBuf::from("clip.mp4"), Some(8.0), (1920, 1080), 60.0, true);
        st.add_asset_to_timeline(a, Some(0));
        let fp_default = st.project().audio_fingerprint();
        st.project_mut().doc.video_clips[0].volume = 0.5;
        let fp_half = st.project().audio_fingerprint();
        st.project_mut().doc.video_clips[0].muted = true;
        let fp_muted = st.project().audio_fingerprint();
        assert!(fp_default != fp_half && fp_half != fp_muted && fp_default != fp_muted);
    }

    #[test]
    fn a_held_gesture_is_one_undo_step_and_redo_brings_it_back() {
        let mut st = state();
        let a = st.add_media(PathBuf::from("clip.mp4"), Some(10.0), (1920, 1080), 30.0, true);
        st.settle(false);
        st.add_asset_to_timeline(a, Some(0));
        st.settle(false);
        for step in 1..=5 {
            st.project_mut().doc.video_clips[0].timeline_start = s(step as f64);
            st.mark_dirty();
            st.settle(true);
        }
        st.settle(false);
        assert_eq!(st.project().doc.video_clips[0].timeline_start, s(5.0));

        assert!(st.undo());
        assert_eq!(st.project().doc.video_clips[0].timeline_start, 0);
        assert!(st.undo());
        assert!(st.project().doc.video_clips.is_empty());
        assert!(st.undo());
        assert!(st.project().doc.media.is_empty());
        assert!(!st.undo());

        assert!(st.redo() && st.redo() && st.redo());
        assert_eq!(st.project().doc.video_clips[0].timeline_start, s(5.0));
        assert!(!st.redo());

        assert!(st.undo());
        st.add_text_clip();
        st.settle(false);
        assert!(!st.project().can_redo());
    }

    #[test]
    fn undo_forgets_a_selection_that_no_longer_exists() {
        let mut st = state();
        let a = st.add_media(PathBuf::from("clip.mp4"), Some(10.0), (1920, 1080), 30.0, true);
        st.settle(false);
        st.add_asset_to_timeline(a, Some(0));
        st.settle(false);
        assert!(st.project().selected.is_some());
        st.undo();
        assert_eq!(st.project().selected, None);
    }

    #[test]
    fn what_is_learned_about_media_is_not_an_undo_step() {
        let mut st = state();
        st.add_media(PathBuf::from("clip.mp4"), None, (1920, 1080), 30.0, true);
        st.settle(false);
        st.project_mut().learn(|doc| doc.media.iter_mut().for_each(|m| m.duration = s(42.0)));
        st.mark_dirty();
        st.settle(false);
        assert!(st.undo());
        assert!(st.project().doc.media.is_empty());
        assert!(st.redo());
        assert_eq!(st.project().doc.media[0].duration, s(42.0));
    }

    #[test]
    fn learning_a_file_keeps_trims_and_takes_its_frame_rate() {
        let mut st = state();
        let clip = PathBuf::from("clip.mp4");
        let a = st.add_media(clip.clone(), None, (1920, 1080), 30.0, true);
        let v = st.add_asset_to_timeline(a, Some(0)).unwrap();
        st.project_mut().selected = Some(Selection::Video(v));
        assert!(st.detach_audio());
        let song = st.add_media(PathBuf::from("song.wav"), None, (0, 0), 0.0, true);
        st.add_asset_to_timeline(song, Some(0));
        st.project_mut().doc.audio_clips[0].duration = s(3.0);
        let proj = st.project_mut();

        proj.learn_file(&clip, Some(s(20.0)), (3840, 2160), 25.0, true);
        proj.learn_file(Path::new("song.wav"), Some(s(7.0)), (0, 0), 0.0, true);
        assert_eq!(proj.doc.rate, Rate { num: 25, den: 1 });
        assert_eq!(proj.doc.audio_clips.iter().map(|c| (c.duration, c.max_source_duration)).collect::<Vec<_>>(), [(s(3.0), s(20.0)), (s(7.0), s(7.0))]);
        assert_eq!(proj.doc.media[0].size, (3840, 2160));
    }

    #[test]
    fn a_project_is_saved_and_read_back_the_same() {
        let folder = scratch("projects");
        let mut st = state();
        assert!(!st.project_mut().save(&folder).unwrap(), "an empty project gets no file");
        let a = st.add_media(PathBuf::from("D:\\Ünïcode\\clip.mp4"), Some(12.5), (3840, 2160), 29.97, true);
        let c = st.add_asset_to_timeline(a, Some(0)).unwrap();
        st.project_mut().selected = Some(Selection::Video(c));
        st.project_mut().doc.video_clips[0].grade.exposure = 0.75;
        st.add_text_clip();
        st.project_mut().export.rate_control = RateControl::Cbr;
        st.project_mut().name = "Trip".to_owned();
        assert!(st.project_mut().save(&folder).unwrap());
        st.project_mut().set_playhead(s(1.5));
        assert!(!st.project_mut().save(&folder).unwrap(), "only the playhead moved, nothing written");

        let file = st.project().file.clone().unwrap();
        let back = SuiteProject::load(&file, 9).unwrap();
        assert_eq!(back.doc, st.project().doc);
        assert_eq!((back.name.as_str(), back.playhead, back.export.rate_control), ("Trip", 0, RateControl::Cbr));
        assert!(!back.can_undo());
        assert_eq!(saved_projects(&folder).iter().map(|p| (p.name.as_str(), p.clips)).collect::<Vec<_>>(), [("Trip", 2)]);
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1, "no temporary file is left");

        let broken = folder.join("broken.kproj");
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("\"den\": 1001"));
        std::fs::write(&broken, text.replace("\"den\": 1001", "\"den\": 0")).unwrap();
        assert!(Rate::STANDARD.contains(&SuiteProject::load(&broken, 1).unwrap().doc.rate));
        std::fs::remove_file(&broken).unwrap();

        let newer = folder.join("newer.kproj");
        std::fs::write(&newer, "{\"format\":\"kaleido-suite-project\",\"version\":99,\"project\":{}}").unwrap();
        assert!(matches!(SuiteProject::load(&newer, 1), Err(why) if why.contains("newer")));
        std::fs::write(&newer, "not json").unwrap();
        assert!(SuiteProject::load(&newer, 1).is_err());
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn an_export_never_takes_the_name_of_a_file_that_is_there() {
        let folder = scratch("free-path");
        std::fs::create_dir_all(&folder).unwrap();
        let wanted = folder.join("Clip.mp4");
        assert_eq!(free_path(&wanted), wanted);
        std::fs::write(&wanted, b"mine").unwrap();
        std::fs::write(folder.join("Clip (2).mp4"), b"mine too").unwrap();
        assert_eq!(free_path(&wanted), folder.join("Clip (3).mp4"));
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
