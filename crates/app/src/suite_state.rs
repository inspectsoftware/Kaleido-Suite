//! Plain data model and non-destructive timeline editing operations for Kaleido Suite:
//! projects (one tab each), their timelines in exact frame-based time, undo and redo,
//! and the project files they are kept in.
use kaleido_engine::{Codec, RateControl};
use kaleido_suite_media::{
    whisper::Caption,
    filters::FilterSlot,
    plugins::{Effect, open as open_plugin},
    retime::Retime,
    export::{AudioClipSpec, ExportConfig, ExportFormat, Speed, TextClipSpec, TimelineSpec, VideoClipSpec},
    fx::{ColorGrade, Effects, FILTERS, Keyer, Node, SourceColour, TextAlign, TextMotion, TextOverlay, Tone, Transform, Window, load_photo},
    mix::Duck,
    motion::TransitionKind,
};
use crate::{doc::*, kit::studio::MeterHold, suite::Section};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    io::Write,
    path::{Path, PathBuf},
};

/// What the viewer sets beside the picture, left of the wipe.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Compare {
    #[default]
    Off,
    /// The same frame with every grade left out.
    Before,
    /// One of the project's stills, by its place in the gallery.
    Still(usize),
}

/// A picture kept to compare grades against, with the file it is kept in.
pub struct Still {
    pub picture: (usize, usize, Vec<u8>),
    pub file: Option<PathBuf>,
    pub texture: Option<eframe::egui::TextureHandle>,
}

/// How many pictures across a filmstrip's atlas holds.
pub const STRIP_COLUMNS: usize = 32;
/// The most pictures a filmstrip holds, so its atlas stays within 8192 pixels.
pub const STRIP_MOST: usize = 4096;
/// The viewer's guides that show at first: thirds and safe areas, not the centre.
pub const GUIDES_SHOWN: [bool; 3] = [true, true, false];
/// The viewer's zoom choices besides fitting, as a share of the picture's own pixels.
pub const VIEWER_ZOOMS: [f32; 5] = [0.25, 0.5, 1.0, 2.0, 4.0];
/// The loudness targets, in LUFS, a clip or the export's sound is brought to.
pub const LOUDNESS_TARGETS: [(&str, f32); 3] = [("\u{2212}14 LUFS · Streaming", -14.0), ("\u{2212}16 LUFS · Podcast", -16.0), ("\u{2212}23 LUFS · Broadcast", -23.0)];
/// On every how many beats shots can be laid.
pub const BEAT_EVERY: [(&str, usize); 5] = [("1 beat", 1), ("2 beats", 2), ("4 beats", 4), ("8 beats", 8), ("16 beats", 16)];
/// The range of a clip's gain, in decibels.
pub const GAIN_DB: (f32, f32) = (-40.0, 12.0);

/// The volume that brings a clip measured as `found` at its own loudness to `target`
/// LUFS, short of clipping and within the gain range. None for a silent clip.
pub fn normalized_volume(found: kaleido_suite_media::loudness::Loudness, target: f32) -> Option<f32> {
    found.integrated?;
    Some(10f32.powf(kaleido_suite_media::loudness::gain_to(found, target).clamp(GAIN_DB.0, GAIN_DB.1) / 20.0))
}

/// A loudness as Suite writes it, such as "−14 LUFS".
pub fn lufs_text(lufs: f32) -> String {
    if lufs < 0.0 { format!("\u{2212}{} LUFS", -lufs) } else { format!("{lufs} LUFS") }
}

/// How long a side, in pixels, the program picture is drawn at for the viewer: as many
/// pixels as it takes on screen, from 800 up to the canvas's own.
pub fn picture_long_side(viewer_px: (u32, u32), canvas: (u32, u32)) -> usize {
    (viewer_px.0.max(viewer_px.1) as usize).min(canvas.0.max(canvas.1) as usize).max(800)
}

/// How far apart a filmstrip's pictures are, and how many it holds, for a video
/// `len_secs` long.
pub fn strip_plan(len_secs: f32) -> (f32, usize) {
    let every = kaleido_suite_media::strip::strip_step(len_secs).max(len_secs / (STRIP_MOST - 1) as f32);
    (every, ((len_secs.max(0.0) / every).floor() as usize + 1).min(STRIP_MOST))
}

/// A video's filmstrip: `count` pictures `every` seconds apart, each `cell` pixels, in
/// an atlas `STRIP_COLUMNS` pictures across; `have` says which have come.
pub struct Strip {
    pub every: f32,
    pub count: usize,
    pub cell: [usize; 2],
    pub atlas: eframe::egui::TextureHandle,
    pub have: Vec<bool>,
}

impl Strip {
    /// Where in the atlas the picture nearest `at_secs` of the video is, once it has come.
    pub fn part(&self, at_secs: f32) -> Option<eframe::egui::Rect> {
        let i = ((at_secs.max(0.0) / self.every).round() as usize).min(self.count.saturating_sub(1));
        if !self.have.get(i).copied().unwrap_or(false) {
            return None;
        }
        let size = self.atlas.size_vec2();
        let [w, h] = self.cell.map(|c| c as f32);
        let (x, y) = ((i % STRIP_COLUMNS) as f32 * w, (i / STRIP_COLUMNS) as f32 * h);
        Some(eframe::egui::Rect::from_min_max(eframe::egui::pos2((x + 0.5) / size.x, (y + 0.5) / size.y), eframe::egui::pos2((x + w - 0.5) / size.x, (y + h - 0.5) / size.y)))
    }
}

/// How a new text clip is laid out.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TextPreset {
    Title,
    LowerThird,
    Caption,
}

impl TextPreset {
    pub const ALL: [TextPreset; 3] = [TextPreset::Title, TextPreset::LowerThird, TextPreset::Caption];

    pub fn name(self) -> &'static str {
        match self {
            TextPreset::Title => "Title",
            TextPreset::LowerThird => "Lower third",
            TextPreset::Caption => "Caption",
        }
    }

    fn overlay(self) -> TextOverlay {
        let base = TextOverlay::default();
        match self {
            TextPreset::Title => TextOverlay { font_size: 96.0, bold: true, align: TextAlign::Center, x: 0.5, y: 0.5, bg_color: None, ..base },
            TextPreset::LowerThird => TextOverlay { x: 0.28, y: 0.82, align: TextAlign::Left, ..base },
            TextPreset::Caption => TextOverlay { y: 0.88, font_size: 42.0, ..base },
        }
    }
}

/// One value of a layer's transform, as the timeline's Graph draws and edits it.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum KeyChannel {
    Across,
    Down,
    #[default]
    Scale,
    Rotation,
    Opacity,
}

impl KeyChannel {
    pub const ALL: [KeyChannel; 5] = [KeyChannel::Across, KeyChannel::Down, KeyChannel::Scale, KeyChannel::Rotation, KeyChannel::Opacity];

    pub fn name(self) -> &'static str {
        match self {
            KeyChannel::Across => "Across",
            KeyChannel::Down => "Down",
            KeyChannel::Scale => "Scale",
            KeyChannel::Rotation => "Rotation",
            KeyChannel::Opacity => "Opacity",
        }
    }

    /// The values the Graph spans from its bottom to its top.
    pub fn range(self) -> (f32, f32) {
        match self {
            KeyChannel::Across | KeyChannel::Down => (-0.5, 1.5),
            KeyChannel::Opacity => (0.0, 1.0),
            KeyChannel::Scale => (0.0, 4.0),
            KeyChannel::Rotation => (-180.0, 180.0),
        }
    }

    pub fn get(self, t: &Transform) -> f32 {
        match self {
            KeyChannel::Across => t.x,
            KeyChannel::Down => t.y,
            KeyChannel::Scale => t.scale,
            KeyChannel::Rotation => t.rotation,
            KeyChannel::Opacity => t.opacity,
        }
    }

    /// Sets this value of `t`, kept within the Graph's range (a scale of at least 10 %).
    pub fn set(self, t: &mut Transform, v: f32) {
        let (lo, hi) = self.range();
        let v = v.clamp(lo, hi);
        match self {
            KeyChannel::Across => t.x = v,
            KeyChannel::Down => t.y = v,
            KeyChannel::Scale => t.scale = v.max(0.1),
            KeyChannel::Rotation => t.rotation = v,
            KeyChannel::Opacity => t.opacity = v,
        }
    }

    /// Where `v` sits in the Graph's range, from 0 at its bottom to 1 at its top.
    pub fn share(self, v: f32) -> f32 {
        let (lo, hi) = self.range();
        ((v - lo) / (hi - lo)).clamp(0.0, 1.0)
    }

    pub fn text(self, v: f32) -> String {
        match self {
            KeyChannel::Across | KeyChannel::Down => format!("{:+.0}%", (v - 0.5) * 100.0),
            KeyChannel::Scale | KeyChannel::Opacity => format!("{:.0}%", v * 100.0),
            KeyChannel::Rotation => format!("{v:+.0}°"),
        }
    }
}

/// What a click or a drag on the timeline does.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum EditTool {
    #[default]
    Select,
    Blade,
    Roll,
    Slip,
    Slide,
    Text,
}

impl EditTool {
    pub const ALL: [EditTool; 6] = [EditTool::Select, EditTool::Blade, EditTool::Roll, EditTool::Slip, EditTool::Slide, EditTool::Text];

    pub fn name(self) -> &'static str {
        match self {
            EditTool::Select => "Select",
            EditTool::Blade => "Blade",
            EditTool::Roll => "Roll",
            EditTool::Slip => "Slip",
            EditTool::Slide => "Slide",
            EditTool::Text => "Text",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            EditTool::Select => "Select and move clips, trim their edges (V). Alt and Ctrl+Alt still roll, slip and slide",
            EditTool::Blade => "Click a clip to cut it there (C)",
            EditTool::Roll => "Drag a cut to move it, one clip growing as the other shrinks (N)",
            EditTool::Slip => "Drag a clip to change which part of its file it shows (Y)",
            EditTool::Slide => "Drag a clip between its neighbours, which give and take the time (U)",
            EditTool::Text => "Click the timeline to put a title there (T)",
        }
    }
}

/// Which files the Media page shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum MediaFilter {
    #[default]
    All,
    Kind(MediaKind),
    Unused,
    Missing,
}

/// How the Media page orders its files: in their bins, or in one list.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum MediaSort {
    #[default]
    Bin,
    Name,
    Length,
    Kind,
}

impl MediaSort {
    pub fn name(self) -> &'static str {
        match self {
            MediaSort::Bin => "Bin",
            MediaSort::Name => "Name",
            MediaSort::Length => "Length",
            MediaSort::Kind => "Kind",
        }
    }
}

/// A clip's grade as copied, to paste onto other clips.
#[derive(Clone, Debug, PartialEq)]
pub struct GradeCopy {
    pub grade: ColorGrade,
    pub tone: Tone,
    pub lut: Option<PathBuf>,
    pub lut_strength: f32,
    pub nodes: Vec<Node>,
}

impl GradeCopy {
    pub fn of(clip: &VideoClip) -> GradeCopy {
        GradeCopy { grade: clip.grade, tone: clip.tone.clone(), lut: clip.lut.clone(), lut_strength: clip.lut_strength, nodes: clip.nodes.clone() }
    }

    pub fn onto(&self, clip: &mut VideoClip) {
        clip.grade = self.grade;
        clip.tone = self.tone.clone();
        clip.lut = self.lut.clone();
        clip.lut_strength = self.lut_strength;
        clip.nodes = self.nodes.clone();
    }

    /// Whether a clip with this grade looks other than it was shot.
    pub fn changes(&self) -> bool {
        *self != GradeCopy { grade: ColorGrade::default(), tone: Tone::default(), lut: None, lut_strength: self.lut_strength, nodes: Vec::new() }
    }
}

/// A clip's effects kept under a name, to give to other clips.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EffectPreset {
    pub name: String,
    #[serde(default)]
    pub effects: Effects,
    #[serde(default)]
    pub filters: Vec<FilterSlot>,
    #[serde(default)]
    pub keyer: Option<Keyer>,
    #[serde(default)]
    pub matte: Option<Window>,
    #[serde(default)]
    pub transition: Option<Transition>,
}

/// The presets kept in `file`, or none when it cannot be read.
pub fn read_presets(file: &Path) -> Vec<EffectPreset> {
    std::fs::read_to_string(file).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
}

/// Something from the FX page's library to give clips.
#[derive(Clone, Debug, PartialEq)]
pub enum Treatment {
    Look(usize),
    Grayscale,
    Sepia,
    Vignette,
    Blur,
    Sharpen,
    Denoise,
    DenoiseOverTime,
    FadeIn,
    FadeOut,
    Cutout,
    Transition(TransitionKind),
    Motion(TextMotion),
    Plugin(PathBuf),
    Preset(usize),
}

impl Treatment {
    pub const EFFECTS: [Treatment; 10] = [
        Treatment::Grayscale,
        Treatment::Sepia,
        Treatment::Vignette,
        Treatment::Blur,
        Treatment::Sharpen,
        Treatment::Denoise,
        Treatment::DenoiseOverTime,
        Treatment::FadeIn,
        Treatment::FadeOut,
        Treatment::Cutout,
    ];

    pub fn name(&self, presets: &[EffectPreset]) -> String {
        let name = match self {
            Treatment::Look(i) => match FILTERS.get(*i) {
                Some(("None", ..)) => "No look",
                Some(look) => look.0,
                None => "",
            },
            Treatment::Grayscale => "Grayscale",
            Treatment::Sepia => "Sepia",
            Treatment::Vignette => "Vignette",
            Treatment::Blur => "Blur",
            Treatment::Sharpen => "Sharpen",
            Treatment::Denoise => "Noise reduction",
            Treatment::DenoiseOverTime => "Noise reduction over time",
            Treatment::FadeIn => "Fade in",
            Treatment::FadeOut => "Fade out",
            Treatment::Cutout => "Remove the background",
            Treatment::Transition(kind) => kind.name(),
            Treatment::Motion(motion) => motion.name(),
            Treatment::Plugin(path) => return path.file_stem().map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
            Treatment::Preset(i) => return presets.get(*i).map_or_else(String::new, |p| p.name.clone()),
        };
        name.to_owned()
    }
}

/// A part of the library, in the order the FX page lists them.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LibSection {
    Presets,
    Looks,
    Effects,
    Transitions,
    TextMotion,
    Plugins,
}

impl LibSection {
    pub const ALL: [LibSection; 6] = [LibSection::Presets, LibSection::Looks, LibSection::Effects, LibSection::Transitions, LibSection::TextMotion, LibSection::Plugins];

    /// The heading the FX page gives it.
    pub fn name(self) -> &'static str {
        match self {
            LibSection::Presets => "Presets",
            LibSection::Looks => "Looks",
            LibSection::Effects => "Effects",
            LibSection::Transitions => "Transitions",
            LibSection::TextMotion => "Text motion",
            LibSection::Plugins => "Plugin effects",
        }
    }

    /// The short name Studio's chips and rows give it.
    pub fn short(self) -> &'static str {
        match self {
            LibSection::TextMotion => "Text",
            LibSection::Plugins => "Plugins",
            _ => self.name(),
        }
    }
}

/// Which tab Studio's left panel shows while the mixer is closed.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum LeftTab {
    #[default]
    Media,
    Effects,
}

/// What giving clips a treatment came to: how many took it, the plugin effects to load
/// onto clips, and whether background removal needs its model.
#[derive(Default, Debug)]
pub struct Treated {
    pub clips: usize,
    pub filters: Vec<(u64, PathBuf)>,
    pub cutout: bool,
}

/// `spec` with every clip's grade, tables and nodes left out, its source colour kept.
pub fn ungraded(mut spec: TimelineSpec) -> TimelineSpec {
    for clip in &mut spec.video_clips {
        clip.grade = ColorGrade::default();
        clip.tone = Tone::default();
        clip.lut = None;
        clip.nodes.clear();
        if let Some(inner) = clip.nested.take() {
            clip.nested = Some(Box::new(ungraded(*inner)));
        }
    }
    spec
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum InspectorTab {
    #[default]
    Color,
    Effects,
    Layer,
    Speed,
    Text,
    Graph,
    Focus,
    Sound,
}

impl InspectorTab {
    pub fn label(self) -> &'static str {
        match self {
            InspectorTab::Color => "Color",
            InspectorTab::Effects => "Effects",
            InspectorTab::Layer => "Layer",
            InspectorTab::Speed => "Speed",
            InspectorTab::Text => "Text",
            InspectorTab::Graph => "Graph",
            InspectorTab::Focus => "Focus",
            InspectorTab::Sound => "Sound",
        }
    }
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

pub const FORMATS: [(&str, ExportFormat); 8] = [
    ("mp4", ExportFormat::Mp4),
    ("mov", ExportFormat::Mov),
    ("png", ExportFormat::Png),
    ("jpg", ExportFormat::Jpg),
    ("ProRes", ExportFormat::ProRes),
    ("DNxHR", ExportFormat::Dnxhr),
    ("HDR PQ", ExportFormat::HdrPq),
    ("HDR HLG", ExportFormat::HdrHlg),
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
    /// The loudness, in LUFS, the export's sound is brought to; None leaves it as mixed.
    #[serde(default)]
    pub loudness: Option<f32>,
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
            loudness: None,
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

    /// The size of the export of a timeline whose canvas is `canvas`: that size, or
    /// that shape with the chosen resolution's short side (1080 for 1080p).
    pub fn resolved_size(&self, canvas: (u32, u32)) -> (u32, u32) {
        let (_, _, short) = RESOLUTIONS.get(self.resolution).copied().unwrap_or(RESOLUTIONS[3]);
        let (w, h) = (canvas.0.max(2), canvas.1.max(2));
        if short == 0 {
            return (w & !1, h & !1);
        }
        let side = |length: u32| ((length as u64 * short as u64 / w.min(h) as u64) as u32).max(2) & !1;
        (side(w), side(h))
    }

    pub fn fps_value(&self) -> u32 {
        FRAME_RATES.get(self.fps).map_or(30, |(_, f)| *f)
    }

    pub fn bitrate_kbps(&self, source_size: (u32, u32)) -> u32 {
        self.bitrate_kbps_text
            .trim()
            .parse::<u32>()
            .unwrap_or_else(|_| {
                let (w, h) = self.resolved_size(source_size);
                self.bitrate_preset.kbps_for(w.min(h), self.fps_value())
            })
            .clamp(200, 300_000)
    }

    pub fn sync_preset_bitrate(&mut self, source_size: (u32, u32)) {
        if self.bitrate_preset != BitratePreset::Custom {
            let (w, h) = self.resolved_size(source_size);
            self.bitrate_kbps_text = self.bitrate_preset.kbps_for(w.min(h), self.fps_value()).to_string();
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
            loudness_target: self.loudness,
        }
    }
}

/// `path` if nothing is there, otherwise the first free `name (2).ext`, `name (3).ext`...
pub fn free_path(path: &Path) -> PathBuf {
    free_path_beside(path, &[])
}

/// `path`, or the first of `name (2).ext`, `name (3).ext`… that is neither a file nor in
/// `taken` (the outputs of exports still waiting to run).
pub fn free_path_beside(path: &Path, taken: &[PathBuf]) -> PathBuf {
    let free = |p: &Path| !p.exists() && !taken.iter().any(|t| t == p);
    if free(path) {
        return path.to_path_buf();
    }
    let stem = path.file_stem().map_or_else(String::new, |s| s.to_string_lossy().into_owned());
    let ext = path.extension().map_or_else(String::new, |e| format!(".{}", e.to_string_lossy()));
    (2..).map(|n| path.with_file_name(format!("{stem} ({n}){ext}"))).find(|p| free(p)).unwrap_or_else(|| path.to_path_buf())
}

#[derive(Clone, Debug, PartialEq)]
pub enum JobState {
    Waiting,
    Running(f32),
    Done,
    Failed(String),
    Cancelled,
}

/// One export in the queue: the file it makes, how far it is, and its cancel switch.
pub struct ExportJob {
    pub id: u64,
    pub output: PathBuf,
    pub state: JobState,
    pub cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// The video this job makes a proxy of, for a proxy job.
    pub proxy_of: Option<PathBuf>,
}

impl ExportJob {
    pub fn finished(&self) -> bool {
        !matches!(self.state, JobState::Waiting | JobState::Running(_))
    }
}

/// A ready-made set of export settings; some also set the picture's shape.
pub struct Preset {
    pub name: &'static str,
    pub format: ExportFormat,
    pub codec: Codec,
    pub resolution: usize,
    pub fps: Option<u32>,
    pub bitrate: BitratePreset,
    pub aspect: Option<Aspect>,
}

pub const PRESETS: [Preset; 9] = [
    Preset { name: "YouTube 1080p", format: ExportFormat::Mp4, codec: Codec::H264, resolution: 3, fps: None, bitrate: BitratePreset::Recommended, aspect: None },
    Preset { name: "YouTube 4K", format: ExportFormat::Mp4, codec: Codec::Hevc, resolution: 1, fps: None, bitrate: BitratePreset::Recommended, aspect: None },
    Preset { name: "TikTok, Reels, Shorts", format: ExportFormat::Mp4, codec: Codec::H264, resolution: 3, fps: Some(30), bitrate: BitratePreset::Recommended, aspect: Some(Aspect::Tall) },
    Preset { name: "Instagram square", format: ExportFormat::Mp4, codec: Codec::H264, resolution: 3, fps: Some(30), bitrate: BitratePreset::Recommended, aspect: Some(Aspect::Square) },
    Preset { name: "Small file (720p)", format: ExportFormat::Mp4, codec: Codec::H264, resolution: 4, fps: None, bitrate: BitratePreset::Lower, aspect: None },
    Preset { name: "Master (ProRes 422 HQ)", format: ExportFormat::ProRes, codec: Codec::H264, resolution: 0, fps: None, bitrate: BitratePreset::Recommended, aspect: None },
    Preset { name: "Master (DNxHR HQ)", format: ExportFormat::Dnxhr, codec: Codec::H264, resolution: 0, fps: None, bitrate: BitratePreset::Recommended, aspect: None },
    Preset { name: "HDR master (ProRes, PQ)", format: ExportFormat::HdrPq, codec: Codec::H264, resolution: 0, fps: None, bitrate: BitratePreset::Recommended, aspect: None },
    Preset { name: "HEVC master", format: ExportFormat::Mov, codec: Codec::Hevc, resolution: 0, fps: None, bitrate: BitratePreset::Higher, aspect: None },
];

impl ExportUiState {
    /// Takes `preset`'s settings, with the codec it names when this PC can encode it and
    /// H.264 otherwise.
    pub fn apply(&mut self, preset: &Preset, codecs: &[Codec]) {
        self.format = FORMATS.iter().position(|(_, f)| *f == preset.format).unwrap_or(0);
        self.codec = codecs.iter().position(|c| *c == preset.codec).or_else(|| codecs.iter().position(|c| *c == Codec::H264)).unwrap_or(0);
        self.resolution = preset.resolution;
        if let Some(fps) = preset.fps {
            self.fps = FRAME_RATES.iter().position(|(_, f)| *f == fps).unwrap_or(self.fps);
        }
        self.bitrate_preset = preset.bitrate;
        self.include_video = true;
    }

    /// Which preset these settings are, if any: one made for the picture's shape first.
    pub fn preset(&self, codecs: &[Codec], aspect: Aspect) -> Option<usize> {
        let fits = |p: &Preset| {
            let mut probe = self.clone();
            probe.apply(p, codecs);
            probe.format == self.format && probe.codec == self.codec && probe.resolution == self.resolution && probe.fps == self.fps && probe.bitrate_preset == self.bitrate_preset && self.include_video
        };
        PRESETS.iter().position(|p| p.aspect == Some(aspect) && fits(p)).or_else(|| PRESETS.iter().position(|p| p.aspect.is_none() && fits(p)))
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
const PROJECT_VERSION: u64 = 36;

/// What a project is for: an edit, or one photo worked on the Focus page and exported
/// as an image.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum ProjectKind {
    #[default]
    Video,
    Photo,
}

/// One project: its media bin, timeline, playhead and export settings, in a tab of its
/// own and kept in a file of its own.
#[derive(Serialize, Deserialize)]
pub struct SuiteProject {
    #[serde(skip)]
    pub id: u64,
    pub name: String,
    #[serde(default)]
    pub kind: ProjectKind,
    /// The open sequence.
    pub doc: Doc,
    #[serde(default)]
    pub sequence: u64,
    #[serde(default = "first_sequence")]
    pub sequence_name: String,
    /// The project's other sequences, sharing its media bin.
    #[serde(default)]
    pub sequences: Vec<Sequence>,
    #[serde(skip)]
    shelved: HashMap<u64, History>,
    #[serde(skip)]
    pub playhead: Ticks,
    /// Pixels per second on the timeline.
    pub zoom: f32,
    pub export: ExportUiState,
    #[serde(skip)]
    pub selection: Vec<Selection>,
    #[serde(skip)]
    pub inspector_tab: InspectorTab,
    /// The inspector tab Studio's inspector last went to the section of.
    #[serde(skip)]
    pub inspector_bridged: InspectorTab,
    /// Whether the preview draws videos from their proxies.
    #[serde(skip)]
    pub use_proxies: bool,
    #[serde(skip)]
    pub history: History,
    #[serde(skip)]
    pub file: Option<PathBuf>,
    #[serde(skip)]
    saved: String,
    /// The stills grabbed to compare against, read from beside the file when first
    /// wanted.
    #[serde(skip)]
    stills: Option<Vec<Still>>,
}

impl SuiteProject {
    pub fn new(id: u64, name: String, export_folder: PathBuf) -> Self {
        let export = ExportUiState::new(export_folder, &name);
        Self {
            id,
            name,
            kind: ProjectKind::Video,
            doc: Doc::default(),
            sequence: 0,
            sequence_name: first_sequence(),
            sequences: Vec::new(),
            shelved: HashMap::new(),
            playhead: 0,
            zoom: 60.0,
            export,
            selection: Vec::new(),
            inspector_tab: InspectorTab::Color,
            inspector_bridged: InspectorTab::Color,
            use_proxies: false,
            history: History::default(),
            file: None,
            saved: String::new(),
            stills: None,
        }
    }

    /// The folder beside the project's file that keeps its stills.
    pub fn stills_folder(&self) -> Option<PathBuf> {
        self.file.as_ref().map(|file| file.with_extension("stills"))
    }

    /// The project's stills, oldest first.
    pub fn stills(&mut self) -> &mut Vec<Still> {
        let folder = self.stills_folder();
        self.stills.get_or_insert_with(|| {
            let mut files: Vec<PathBuf> = folder.and_then(|f| std::fs::read_dir(f).ok()).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "png")).collect();
            files.sort();
            files.into_iter().filter_map(|file| load_photo(&file, None).ok().map(|picture| Still { picture, file: Some(file), texture: None })).collect()
        })
    }

    /// Keeps `picture` as a still, in the project's stills folder when it has a file.
    pub fn grab_still(&mut self, picture: (usize, usize, Vec<u8>)) {
        let folder = self.stills_folder();
        let stills = self.stills();
        let file = folder.and_then(|folder| {
            std::fs::create_dir_all(&folder).ok()?;
            let file = (stills.len() + 1..).map(|n| folder.join(format!("still-{n:04}.png"))).find(|f| !f.exists())?;
            kaleido_engine::save_picture(&file, picture.0 as u32, picture.1 as u32, &picture.2, false).ok()?;
            Some(file)
        });
        stills.push(Still { picture, file, texture: None });
    }

    pub fn remove_still(&mut self, index: usize) {
        let stills = self.stills();
        if index < stills.len() {
            let still = stills.remove(index);
            if let Some(file) = still.file {
                let _ = std::fs::remove_file(file);
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.doc.is_empty()
    }

    fn to_json(&self) -> String {
        serde_json::to_string_pretty(&serde_json::json!({ "format": PROJECT_FORMAT, "version": PROJECT_VERSION, "project": self })).unwrap_or_default()
    }

    /// Reads a project file, bringing one from an older Kaleido Suite up to date. A file
    /// from a newer Kaleido Suite is refused, not guessed at.
    pub fn load(file: &Path, id: u64) -> Result<Self, String> {
        let text = std::fs::read_to_string(file).map_err(|e| format!("Could not open {}: {e}", file.display()))?;
        let mut value: serde_json::Value = serde_json::from_str(&text).map_err(|e| format!("{} is not a project: {e}", file.display()))?;
        if value["format"] != PROJECT_FORMAT {
            return Err(format!("{} is not a Kaleido Suite project", file.display()));
        }
        let version = value["version"].as_u64().filter(|v| *v <= PROJECT_VERSION).ok_or_else(|| format!("{} was saved by a newer Kaleido Suite", file.display()))?;
        if version < 2 {
            migrate_v1(&mut value["project"]["doc"]);
        }
        let mut project: SuiteProject = serde_json::from_value(value["project"].take()).map_err(|e| format!("{} is damaged: {e}", file.display()))?;
        project.id = id;
        if version < 35 {
            sound_fades_from_picture(&mut project.doc);
            project.sequences.iter_mut().for_each(|s| sound_fades_from_picture(&mut s.doc));
        }
        project.doc.repair();
        project.sequences.iter_mut().for_each(|s| s.doc.repair());
        project.history.committed = project.doc.clone();
        project.file = Some(file.to_path_buf());
        project.saved = if version == PROJECT_VERSION { project.to_json() } else { String::new() };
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

    fn frame(&self) -> Ticks {
        self.doc.rate.frame()
    }

    pub fn set_playhead(&mut self, t: Ticks) {
        self.playhead = self.doc.rate.snap(t).clamp(0, self.duration().max(0));
    }

    /// The clip the inspector shows: the one selected last.
    pub fn selected(&self) -> Option<Selection> {
        self.selection.last().copied()
    }

    pub fn is_selected(&self, sel: Selection) -> bool {
        self.selection.contains(&sel)
    }

    pub fn select(&mut self, sel: Selection) {
        self.selection = vec![sel];
    }

    /// Adds `sel` to the selection, or takes it out when it is in it.
    pub fn toggle_selected(&mut self, sel: Selection) {
        if let Some(at) = self.selection.iter().position(|s| *s == sel) {
            self.selection.remove(at);
        } else {
            self.selection.push(sel);
        }
    }

    pub fn select_all(&mut self) {
        let doc = &self.doc;
        self.selection = doc.video_clips().map(|c| Selection::Video(c.id)).chain(doc.audio_clips().map(|c| Selection::Audio(c.id))).chain(doc.text_clips().map(|c| Selection::Text(c.id))).collect();
    }

    /// Adds a media file to this project's Media bin (returns its asset ID; deduplicates by path).
    pub fn add_media(&mut self, path: PathBuf, duration: Option<f32>, size: (u32, u32), fps: f32, has_audio: bool) -> u64 {
        if let Some(existing) = self.doc.media.iter().find(|m| m.path == path) {
            return existing.id;
        }
        let id = self.doc.alloc_id();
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
            audio_tracks: 1,
            beats: Vec::new(),
            proxy: None,
            bin: None,
        });
        id
    }

    /// Drops a Media bin asset onto track `track` of its kind (a video or photo onto a
    /// video track, a sound onto an audio track), at `at` or after the track's last
    /// clip. On the main track it goes into the gap nearest `at`; on another track,
    /// where that time is taken or the track is locked, it goes onto the next unlocked
    /// track with room, made if need be. The first video sets the timeline's frame rate.
    pub fn add_asset(&mut self, asset_id: u64, track: usize, at: Option<Ticks>) -> Option<u64> {
        let asset = self.doc.media.iter().find(|m| m.id == asset_id)?.clone();
        if asset.kind == MediaKind::Video && self.doc.video_clips().next().is_none() && asset.fps > 0.0 {
            self.doc.rate = Rate::nearest(asset.fps);
        }
        let rate = self.doc.rate;
        let len = rate.floor(asset.duration).max(self.frame());
        let id = self.doc.alloc_id();
        match asset.kind {
            MediaKind::Audio => {
                let mut index = track.min(self.doc.audio.len() - 1);
                let start = rate.snap(at.unwrap_or_else(|| self.doc.audio[index].end()).max(0));
                if self.doc.audio[index].locked || !self.doc.audio[index].is_free(start, len, &[]) {
                    index = self.doc.free_track(TrackKind::Audio, index, start, len);
                }
                let clip = AudioClip { timeline_start: start, ..sound_of(&asset, id, 0, len) };
                self.doc.audio[index].clips.push(clip);
                self.doc.audio[index].clips.sort_by_key(|c| c.timeline_start);
                self.select(Selection::Audio(id));
            }
            MediaKind::Video | MediaKind::Photo => {
                let mut clip = picture_of(&asset, id, 0, len);
                let mut index = track.min(self.doc.video.len() - 1);
                if index == 0 && !self.doc.video[0].locked {
                    self.doc.video[0].insert_packed(clip, at.unwrap_or(Ticks::MAX));
                } else {
                    let start = rate.snap(at.unwrap_or_else(|| self.doc.video[index].end()).max(0));
                    if self.doc.video[index].locked || !self.doc.video[index].is_free(start, len, &[]) {
                        index = self.doc.free_track(TrackKind::Video, index, start, len);
                    }
                    clip.timeline_start = start;
                    self.doc.video[index].clips.push(clip);
                    self.doc.video[index].clips.sort_by_key(|c| c.timeline_start);
                }
                self.select(Selection::Video(id));
            }
        }
        Some(id)
    }

    pub fn remove_media(&mut self, asset_id: u64) {
        self.doc.media.retain(|m| m.id != asset_id);
    }

    /// A three-point edit: the part `from..to` of media `asset_id` put at the playhead on
    /// the track of the selected clip (if of its kind) or on V1 or A1, pushing what is
    /// after it later (`insert`) or covering it. With `append`, it goes after the last
    /// clip of that track instead.
    pub fn three_point(&mut self, asset_id: u64, from: Ticks, to: Ticks, insert: bool, append: bool) -> Option<u64> {
        let asset = self.doc.media.iter().find(|m| m.id == asset_id)?.clone();
        if asset.kind == MediaKind::Video && self.doc.video_clips().next().is_none() && asset.fps > 0.0 {
            self.doc.rate = Rate::nearest(asset.fps);
        }
        let rate = self.doc.rate;
        let from = rate.floor(from.max(0));
        let len = rate.floor(to - from).max(self.frame());
        let id = self.doc.alloc_id();
        let target = self.selected().and_then(|sel| self.doc.track_of(sel));
        match asset.kind {
            MediaKind::Audio => {
                let index = target.filter(|t| t.kind == TrackKind::Audio).map_or(0, |t| t.index);
                let at = if append { self.doc.audio[index].end() } else { rate.snap(self.playhead) };
                self.doc.place_audio(index, sound_of(&asset, id, from, len), at, insert && !append);
                self.select(Selection::Audio(id));
            }
            MediaKind::Video | MediaKind::Photo => {
                let index = target.filter(|t| t.kind == TrackKind::Video).map_or(0, |t| t.index);
                let at = if append { self.doc.video[index].end() } else { rate.snap(self.playhead) };
                let source = if asset.kind == MediaKind::Photo { 0 } else { from };
                self.doc.place_video(index, picture_of(&asset, id, source, len), at, insert && !append);
                self.select(Selection::Video(id));
            }
        }
        self.set_playhead(self.playhead);
        Some(id)
    }

    /// Adds a text clip laid out as `preset` at the playhead, on the first text track
    /// with room for it.
    pub fn add_text_clip(&mut self, preset: TextPreset) -> u64 {
        let id = self.doc.alloc_id();
        let start = self.doc.rate.snap(self.playhead.max(0));
        let len = self.doc.rate.floor(4 * SECOND);
        let index = self.doc.free_track(TrackKind::Text, 0, start, len);
        self.doc.text[index].clips.push(TextClip { id, timeline_start: start, duration: len, overlay: preset.overlay() });
        self.doc.text[index].clips.sort_by_key(|c| c.timeline_start);
        self.select(Selection::Text(id));
        self.inspector_tab = InspectorTab::Text;
        id
    }

    /// Splits the selected clips at the playhead, or, with none selected, the picture
    /// under it, leaving at least a frame on each side.
    pub fn split_at_playhead(&mut self) -> bool {
        let t = self.doc.rate.snap(self.playhead);
        let frame = self.frame();
        let inside = |span: Span| t >= span.start + frame && t <= span.end() - frame;
        let targets: Vec<Selection> = if self.selection.is_empty() {
            self.doc.video.iter().rev().filter(|track| !track.locked).find_map(|track| track.clips.iter().find(|c| inside(c.span()))).map(|c| Selection::Video(c.id)).into_iter().collect()
        } else {
            self.selection.clone()
        };
        let mut split = false;
        for sel in targets {
            if self.doc.span_of(sel).is_some_and(inside) {
                split |= self.doc.split(sel, t);
            }
        }
        split
    }

    /// Detaches the sound of the selected video clip onto audio tracks with room for it,
    /// one clip for each sound track of its file, made if need be.
    pub fn detach_audio(&mut self) -> bool {
        let Some(Selection::Video(id)) = self.selected() else { return false };
        let Some(clip) = self.doc.video_clips().find(|c| c.id == id).cloned() else { return false };
        if clip.is_photo || !clip.audio_linked || self.doc.locked(Selection::Video(id)) {
            return false;
        }
        let streams = self.doc.media.iter().find(|m| m.id == clip.asset_id).map_or(1, |m| m.audio_tracks.max(1)) as usize;
        let mut detached = Vec::new();
        let mut index = 0;
        for stream in 0..streams {
            let audio_id = self.doc.alloc_id();
            index = self.doc.free_track(TrackKind::Audio, index, clip.timeline_start, clip.duration);
            let name = if streams > 1 { format!("{} (Sound {})", clip.name, stream + 1) } else { format!("{} (Audio)", clip.name) };
            self.doc.audio[index].clips.push(AudioClip {
                id: audio_id,
                path: clip.path.clone(),
                stream,
                name,
                timeline_start: clip.timeline_start,
                source_start: clip.source_start,
                duration: clip.duration,
                max_source_duration: clip.max_source_duration,
                volume: clip.volume,
                muted: clip.muted,
                fade_in: clip.sound_fades[0],
                fade_out: clip.sound_fades[1],
                duck: clip.duck,
                pace: clip.pace,
            });
            self.doc.audio[index].clips.sort_by_key(|c| c.timeline_start);
            detached.push(Selection::Audio(audio_id));
        }
        if let Some(video) = self.doc.video_clip_mut(id) {
            video.audio_linked = false;
        }
        self.selection = detached;
        true
    }

    /// Holds the frame under the playhead for two seconds: the selected video clip, or
    /// the picture under the playhead, is split there and the held frame goes between
    /// the two pieces, pushing what follows on its track later.
    pub fn freeze_frame(&mut self) -> bool {
        let t = self.doc.rate.snap(self.playhead);
        let under = |c: &VideoClip| !c.is_photo && t >= c.timeline_start && t < c.timeline_start + c.duration;
        let chosen = match self.selected() {
            Some(Selection::Video(id)) => self.doc.video_clips().find(|c| c.id == id && under(c)).cloned(),
            _ => self.doc.video.iter().rev().filter(|track| !track.locked).find_map(|track| track.clips.iter().find(|c| under(c))).cloned(),
        };
        let Some(clip) = chosen.filter(|c| !self.doc.locked(Selection::Video(c.id))) else { return false };
        let Some(at) = self.doc.track_of(Selection::Video(clip.id)) else { return false };
        let len = self.doc.rate.floor(2 * SECOND);
        if t > clip.timeline_start {
            self.doc.split(Selection::Video(clip.id), t);
        }
        let id = self.doc.alloc_id();
        let mut held = VideoClip {
            id,
            timeline_start: t,
            source_start: clip.source_at(t),
            duration: len,
            pace: Pace { rate: 0.0, reverse: false, curve: None },
            audio_linked: false,
            transition: None,
            ..clip
        };
        held.effects.dip = None;
        let track = &mut self.doc.video[at.index];
        if at.index == 0 {
            track.insert_packed(held, t);
        } else {
            for later in track.clips.iter_mut().filter(|c| c.timeline_start >= t) {
                later.timeline_start += len;
            }
            track.clips.push(held);
            track.clips.sort_by_key(|c| c.timeline_start);
        }
        self.select(Selection::Video(id));
        true
    }

    /// Deletes the selected clips. With `ripple`, the clips after them move up to close
    /// the gaps; on the main track they always do.
    pub fn delete_selected(&mut self, ripple: bool) -> bool {
        let selection = std::mem::take(&mut self.selection);
        let done = self.doc.delete(&selection, ripple);
        self.set_playhead(self.playhead);
        done
    }

    fn forget_missing_selection(&mut self) {
        let doc = &self.doc;
        self.selection.retain(|sel| doc.track_of(*sel).is_some());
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
    /// has sound. A clip that played the whole file grows or shrinks to its real length;
    /// a trimmed one keeps its trim. The timeline takes the frame rate of its only video.
    pub fn learn_file(&mut self, path: &Path, length: Option<Ticks>, size: (u32, u32), fps: f32, audio_tracks: u32) {
        self.learn(|doc| {
            if let Some(asset) = doc.media.iter_mut().find(|m| m.path == path) {
                if let Some(length) = length {
                    asset.duration = length;
                }
                if size.0 > 0 && size.1 > 0 {
                    asset.size = size;
                }
                asset.fps = fps;
                asset.has_audio = audio_tracks > 0;
                asset.audio_tracks = audio_tracks.max(1);
            }
            let videos: Vec<&Path> = doc.video_clips().filter(|c| !c.is_photo).map(|c| c.path.as_path()).take(2).collect();
            if fps > 0.0 && videos == [path] {
                doc.adopt(Rate::nearest(fps));
            }
            let (Some(length), rate) = (length, doc.rate) else { return };
            let whole = |source: Ticks, len: Ticks, max: Ticks| source == 0 && len == rate.floor(max).max(rate.frame());
            let fitted = rate.floor(length).max(rate.frame());
            for clip in doc.video.iter_mut().flat_map(|t| &mut t.clips).filter(|c| c.path == path && !c.is_photo && c.max_source_duration != length && c.pace == Pace::default()) {
                if whole(clip.source_start, clip.duration, clip.max_source_duration) {
                    clip.duration = fitted;
                }
                clip.max_source_duration = length;
            }
            for clip in doc.audio.iter_mut().flat_map(|t| &mut t.clips).filter(|c| c.path == path && c.max_source_duration != length && c.pace == Pace::default()) {
                if whole(clip.source_start, clip.duration, clip.max_source_duration) {
                    clip.duration = fitted;
                }
                clip.max_source_duration = length;
            }
            doc.video[0].pack();
        });
        self.set_playhead(self.playhead);
    }

    pub fn duration(&self) -> Ticks {
        self.doc.end()
    }

    /// The size of the picture the timeline makes at the size of its sources: the
    /// canvas's shape, with the first video's or photo's short side.
    pub fn canvas_size(&self) -> (u32, u32) {
        if self.kind == ProjectKind::Photo
            && let Some(clip) = self.doc.video_clips().next()
            && let Some(asset) = self.doc.media.iter().find(|m| m.id == clip.asset_id).filter(|m| m.size.0 >= 2 && m.size.1 >= 2)
        {
            let (w, h) = clip.correction.shaped_size(asset.size.0 as usize, asset.size.1 as usize);
            return (w as u32, h as u32);
        }
        let source = self
            .doc
            .video_clips()
            .filter_map(|c| self.doc.media.iter().find(|m| m.id == c.asset_id))
            .map(|asset| asset.size)
            .find(|size| size.0 >= 2 && size.1 >= 2)
            .unwrap_or((1920, 1080));
        self.doc.canvas.aspect.size(source)
    }

    /// The timeline as the preview draws it: with proxies in place of videos that have
    /// one, when proxies are on. Exports and sound always use the files themselves.
    pub fn preview_spec(&self) -> TimelineSpec {
        let mut spec = self.to_timeline_spec();
        if self.use_proxies {
            for clip in &mut spec.video_clips {
                clip.proxy = self.doc.media.iter().find(|m| m.path == clip.path).and_then(|m| m.proxy.clone()).filter(|p| p.is_file());
            }
        }
        spec
    }

    /// The preview's timeline, with the mask of node `mask.1` of clip `mask.0` drawn in
    /// place of its picture.
    pub fn preview_spec_showing(&self, mask: Option<(u64, usize)>, matte: Option<u64>) -> TimelineSpec {
        let mut spec = self.preview_spec();
        let place = |id: u64| self.doc.video.iter().filter(|t| !t.hidden).flat_map(|t| &t.clips).position(|c| c.id == id);
        if let Some((id, node)) = mask
            && let Some(i) = place(id)
        {
            spec.video_clips[i].show_mask = Some(node);
        }
        if let Some(i) = matte.and_then(place) {
            spec.video_clips[i].show_matte = true;
        }
        spec
    }

    /// Cheap content fingerprint of all audible clip settings so live playback
    /// immediately reflects volume, mute, fade, trim, or track changes.
    pub fn audio_fingerprint(&self) -> u64 {
        self.to_timeline_spec().audio_fingerprint()
    }

    /// The timeline as the media code draws and mixes it: video clips from the main
    /// track up, so a later one is drawn over an earlier one; hidden tracks left out,
    /// muted ones silent.
    pub fn to_timeline_spec(&self) -> TimelineSpec {
        self.spec_of(&self.doc, 0)
    }

    /// The timeline with only the clip `sel` on it, where it is, so times stay those of
    /// the timeline. With `unity` it plays at its file's own loudness: the clip, its
    /// track, its bus and the master at full volume and unmuted.
    pub fn spec_of_clip(&self, sel: Selection, unity: bool) -> TimelineSpec {
        let mut doc = self.doc.clone();
        doc.video.iter_mut().for_each(|t| t.clips.retain(|c| Selection::Video(c.id) == sel));
        doc.audio.iter_mut().for_each(|t| t.clips.retain(|c| Selection::Audio(c.id) == sel));
        doc.text.iter_mut().for_each(|t| t.clips.clear());
        if unity {
            doc.master = 1.0;
            for track in &mut doc.video {
                (track.volume, track.muted, track.hidden, track.bus) = (1.0, false, false, None);
            }
            for track in &mut doc.audio {
                (track.volume, track.muted, track.bus) = (1.0, false, None);
            }
            for clip in doc.video.iter_mut().flat_map(|t| t.clips.iter_mut()) {
                (clip.volume, clip.muted) = (1.0, false);
            }
            for clip in doc.audio.iter_mut().flat_map(|t| t.clips.iter_mut()) {
                (clip.volume, clip.muted) = (1.0, false);
            }
        }
        self.spec_of(&doc, 0)
    }

    /// The doc of sequence `id`: the open one, or one of the others.
    pub fn sequence_doc(&self, id: u64) -> Option<&Doc> {
        if id == self.sequence { Some(&self.doc) } else { self.sequences.iter().find(|s| s.id == id).map(|s| &s.doc) }
    }

    /// The sequences, the open one among them, in the order they were made.
    pub fn sequence_names(&self) -> Vec<(u64, String)> {
        let mut all: Vec<(u64, String)> = self.sequences.iter().map(|s| (s.id, s.name.clone())).chain([(self.sequence, self.sequence_name.clone())]).collect();
        all.sort_by_key(|(id, _)| *id);
        all
    }

    /// Opens sequence `id` in the timeline: the open one is put away with its undo steps,
    /// and the media bin goes with the project to the one opened.
    pub fn open_sequence(&mut self, id: u64) -> bool {
        let Some(at) = self.sequences.iter().position(|s| s.id == id).filter(|_| id != self.sequence) else { return false };
        self.commit();
        let mut incoming = self.sequences.remove(at);
        incoming.doc.media = self.doc.media.clone();
        incoming.doc.next_id = incoming.doc.next_id.max(self.doc.next_id);
        let outgoing = Sequence { id: self.sequence, name: std::mem::take(&mut self.sequence_name), doc: std::mem::replace(&mut self.doc, incoming.doc) };
        self.shelved.insert(outgoing.id, std::mem::take(&mut self.history));
        self.sequences.push(outgoing);
        self.history = self.shelved.remove(&id).unwrap_or_default();
        self.history.committed = self.doc.clone();
        (self.sequence, self.sequence_name) = (id, incoming.name);
        self.selection.clear();
        self.set_playhead(self.playhead);
        true
    }

    /// A new, empty sequence with the open one's frame rate, canvas and media bin. Returns
    /// its id; it is not opened.
    pub fn new_sequence(&mut self, name: String) -> u64 {
        let id = self.sequences.iter().map(|s| s.id).chain([self.sequence]).max().unwrap_or(0) + 1;
        let doc = Doc { rate: self.doc.rate, canvas: self.doc.canvas, media: self.doc.media.clone(), next_id: self.doc.next_id, ..Doc::default() };
        self.sequences.push(Sequence { id, name, doc });
        id
    }

    /// Moves the selected clips into a new sequence of their own, keeping their places
    /// relative to one another, and puts one clip playing that sequence where they were:
    /// on the main track if one of them was there (starting where the first of those
    /// did; a clip that ends before that stays out, one that starts before is cut
    /// there), else on the lowest video track they were on. Returns the nested clip's id.
    /// Clips on locked tracks are left where they are.
    pub fn nest_selection(&mut self, name: String) -> Option<u64> {
        let free: Vec<Selection> = self.selection.iter().copied().filter(|s| !self.doc.locked(*s)).collect();
        let on_main = |s: &Selection| self.doc.track_of(*s) == Some(TrackRef::MAIN);
        let main_start = free.iter().filter(|s| on_main(s)).filter_map(|s| self.doc.span_of(*s)).map(|s| s.start).min();
        let picked: Vec<Selection> = free.iter().copied().filter(|s| self.doc.span_of(*s).is_some_and(|span| main_start.is_none_or(|m| span.end() > m))).collect();
        let spans: Vec<Span> = picked.iter().filter_map(|s| self.doc.span_of(*s)).collect();
        let start = main_start.or_else(|| spans.iter().map(|s| s.start).min())?;
        let end = spans.iter().map(|s| s.end()).max()?;
        let child_id = self.new_sequence(name.clone());
        let lowest = picked.iter().filter_map(|s| self.doc.track_of(*s)).filter(|t| t.kind == TrackKind::Video).map(|t| t.index).min();
        let moved: Vec<(TrackRef, Selection)> = picked.iter().filter_map(|s| Some((self.doc.track_of(*s)?, *s))).collect();
        let parent = self.doc.clone();
        let child = &mut self.sequences.last_mut()?.doc;
        for (track, sel) in moved {
            let index = if track.kind == TrackKind::Video { track.index + 1 } else { track.index };
            while child.tracks(track.kind) <= index {
                child.add_track(track.kind);
            }
            let id = sel.id();
            match track.kind {
                TrackKind::Video => {
                    let Some(mut clip) = parent.video_clips().find(|c| c.id == id).cloned() else { continue };
                    if clip.timeline_start < start {
                        clip = clip.without_head(start - clip.timeline_start);
                    }
                    clip.timeline_start -= start;
                    child.video[index].clips.push(clip);
                    child.video[index].clips.sort_by_key(|c| c.timeline_start);
                }
                TrackKind::Audio => {
                    let Some(mut clip) = parent.audio_clips().find(|c| c.id == id).cloned() else { continue };
                    if clip.timeline_start < start {
                        clip = clip.without_head(start - clip.timeline_start);
                    }
                    clip.timeline_start -= start;
                    child.audio[index].clips.push(clip);
                    child.audio[index].clips.sort_by_key(|c| c.timeline_start);
                }
                TrackKind::Text => {
                    let Some(mut clip) = parent.text_clips().find(|c| c.id == id).cloned() else { continue };
                    if clip.timeline_start < start {
                        clip = clip.without_head(start - clip.timeline_start);
                    }
                    clip.timeline_start -= start;
                    child.text[index].clips.push(clip);
                    child.text[index].clips.sort_by_key(|c| c.timeline_start);
                }
            }
        }
        child.next_id = child.next_id.max(parent.next_id);
        self.doc.delete(&picked, false);
        let id = self.doc.alloc_id();
        let nested = VideoClip {
            id,
            asset_id: 0,
            path: PathBuf::new(),
            name,
            is_photo: false,
            timeline_start: start,
            source_start: 0,
            duration: end - start,
            max_source_duration: end - start,
            audio_linked: true,
            volume: 1.0,
            muted: false,
            grade: ColorGrade::default(),
            effects: Effects::default(),
            sound_fades: [0.0, 0.0],
            duck: Duck::Off,
            transform: Transform::default(),
            keys: Vec::new(),
            transition: None,
            pace: Pace::default(),
            lut: None,
            lut_strength: 1.0,
            sequence: Some(child_id),
            angle: None,
            tone: Tone::default(),
            nodes: Vec::new(),
            source_colour: SourceColour::Rec709,
            keyer: None,
            matte: None,
            retime: Retime::Nearest,
            filters: Vec::new(),
            cutout: false,
            graph: None,
            correction: Default::default(),
            footage: None,
            stabilise: 0.0,
            deflicker: false,
        };
        match lowest {
            Some(0) => self.doc.place_video(0, nested, start, true),
            Some(index) => self.doc.place_video(index, nested, start, false),
            None => {
                let index = self.doc.free_track(TrackKind::Video, 1, start, end - start);
                self.doc.place_video(index, nested, start, false);
            }
        }
        self.select(Selection::Video(id));
        Some(id)
    }

    /// Makes the selected video clips the angles of one multicam clip: each on a track of
    /// a new sequence, lined up by their sound when `waveforms` has it for both (within a
    /// minute), else by where they were. The multicam clip takes the first one's place
    /// and shows it. Returns its id.
    pub fn make_multicam(&mut self, name: String, waveforms: &HashMap<(PathBuf, usize), std::sync::Arc<[f32]>>) -> Option<u64> {
        let angles: Vec<VideoClip> = self.selection.iter().filter_map(|s| match s {
            Selection::Video(id) => self.doc.video_clips().find(|c| c.id == *id && !c.is_photo && c.sequence.is_none()).filter(|_| !self.doc.locked(*s)).cloned(),
            _ => None,
        }).collect();
        let first = angles.first()?.clone();
        if angles.len() < 2 {
            return None;
        }
        let sound = |c: &VideoClip| waveforms.get(&(c.path.clone(), 0));
        let mut starts: Vec<Ticks> = angles
            .iter()
            .map(|c| {
                let heard = match (sound(&first), sound(c)) {
                    (Some(a), Some(b)) if c.id != first.id => kaleido_suite_media::sync::lag(a, b, 6000).map(|steps| ticks(steps as f64 / 100.0)),
                    _ => None,
                };
                match heard {
                    Some(later) => c.source_start - later - first.source_start,
                    None => c.timeline_start - first.timeline_start,
                }
            })
            .collect();
        let shift = -starts.iter().copied().min().unwrap_or(0).min(0);
        starts.iter_mut().for_each(|s| *s = self.doc.rate.snap(*s + shift));
        let child_id = self.new_sequence(name.clone());
        let child = &mut self.sequences.last_mut()?.doc;
        for (i, (clip, start)) in angles.iter().zip(&starts).enumerate() {
            while child.video.len() <= i + 1 {
                child.add_track(TrackKind::Video);
            }
            child.video[i + 1].clips.push(VideoClip { timeline_start: *start, transition: None, ..clip.clone() });
        }
        child.next_id = child.next_id.max(self.doc.next_id);
        let end = child.end();
        let at = self.doc.track_of(Selection::Video(first.id))?;
        let picked: Vec<Selection> = angles.iter().map(|c| Selection::Video(c.id)).collect();
        self.doc.delete(&picked, false);
        let id = self.doc.alloc_id();
        let multicam = VideoClip {
            id,
            asset_id: 0,
            path: PathBuf::new(),
            name,
            is_photo: false,
            timeline_start: first.timeline_start,
            source_start: starts[0],
            duration: first.duration,
            max_source_duration: end,
            audio_linked: true,
            volume: 1.0,
            muted: false,
            grade: ColorGrade::default(),
            effects: Effects::default(),
            sound_fades: [0.0, 0.0],
            duck: Duck::Off,
            transform: Transform::default(),
            keys: Vec::new(),
            transition: None,
            pace: Pace::default(),
            lut: None,
            lut_strength: 1.0,
            sequence: Some(child_id),
            angle: Some(1),
            tone: Tone::default(),
            nodes: Vec::new(),
            source_colour: SourceColour::Rec709,
            keyer: None,
            matte: None,
            retime: Retime::Nearest,
            filters: Vec::new(),
            cutout: false,
            graph: None,
            correction: Default::default(),
            footage: None,
            stabilise: 0.0,
            deflicker: false,
        };
        self.doc.place_video(at.index, multicam, first.timeline_start, at.index == 0);
        self.select(Selection::Video(id));
        Some(id)
    }

    /// The names of multicam clip `id`'s angles, the first being angle 1; empty for any
    /// other clip.
    pub fn angles(&self, id: u64) -> Vec<String> {
        let Some(clip) = self.doc.video_clips().find(|c| c.id == id && c.angle.is_some()) else { return Vec::new() };
        let Some(inner) = clip.sequence.and_then(|s| self.sequence_doc(s)) else { return Vec::new() };
        inner.video.iter().skip(1).map(|t| t.clips.first().map_or_else(|| "Empty".to_owned(), |c| c.name.clone())).collect()
    }

    /// Cuts to angle `angle` (from 1) at the playhead, in the selected multicam clip if
    /// the playhead is on it, else the uppermost one there: the clip is split at the
    /// playhead and what follows shows that angle.
    pub fn switch_angle(&mut self, angle: usize) -> bool {
        let t = self.doc.rate.snap(self.playhead);
        let under = |c: &VideoClip| c.angle.is_some() && t >= c.timeline_start && t < c.timeline_start + c.duration;
        let picked = match self.selected() {
            Some(Selection::Video(id)) => self.doc.video_clips().find(|c| c.id == id && under(c)).map(|c| c.id),
            _ => None,
        };
        let Some(id) = picked.or_else(|| self.doc.video.iter().rev().find_map(|track| track.clips.iter().find(|c| under(c))).map(|c| c.id)) else { return false };
        if angle < 1 || angle > self.angles(id).len() || self.doc.locked(Selection::Video(id)) {
            return false;
        }
        let Some(span) = self.doc.span_of(Selection::Video(id)) else { return false };
        let frame = self.frame();
        let target = if t >= span.start + frame && t <= span.end() - frame {
            let piece = self.doc.next_id;
            self.doc.split(Selection::Video(id), t);
            piece
        } else {
            id
        };
        if let Some(clip) = self.doc.video_clip_mut(target) {
            clip.angle = Some(angle);
        }
        self.select(Selection::Video(target));
        true
    }

    /// `doc` as the media code draws and mixes it, with the sequences its nested clips
    /// play drawn inside it, `depth` levels down.
    fn spec_of(&self, doc: &Doc, depth: usize) -> TimelineSpec {
        let (chains, routes) = if depth == 0 { doc.chains() } else { Default::default() };
        let route = |kind: TrackKind, index: usize| routes.get(&(kind, index)).copied();
        let video_clips = doc
            .video
            .iter()
            .enumerate()
            .filter(|(_, t)| !t.hidden)
            .flat_map(|(track, t)| t.clips.iter().map(move |c| (track, t, c)))
            .map(|(track, on, c)| VideoClipSpec {
                path: c.path.clone(),
                is_photo: c.is_photo,
                timeline_start: secs(c.timeline_start),
                source_start: secs(c.source_start),
                duration: secs(c.duration),
                audio_linked: c.audio_linked,
                volume: c.volume * on.volume * doc.routed_gain(on.bus),
                muted: c.muted || on.muted,
                grade: c.grade,
                tone: c.tone.clone(),
                nodes: c.nodes.clone(),
                show_mask: None,
                source_colour: c.source_colour,
                keyer: c.keyer,
                matte: c.matte,
                show_matte: false,
                retime: c.retime,
                filters: c.filters.clone(),
                cutout: c.cutout.then(|| cutout_model_path()),
                graph: c.graph.clone(),
                correction: c.correction.clone(),
                footage: c.footage.clone().filter(|_| c.stabilise > 0.0 || c.deflicker).map(|f| (f, c.stabilise, c.deflicker)),
                route: route(TrackKind::Video, track),
                fps: doc.media.iter().find(|m| m.id == c.asset_id).map_or(0.0, |m| m.fps),
                effects: c.effects,
                sound_fades: (c.sound_fades[0], c.sound_fades[1]),
                duck: c.duck,
                transform: c.transform,
                track,
                keys: c.motion_keys(),
                transition: c.transition.map(|t| (t.kind, secs(t.len))),
                lut: c.lut.clone(),
                lut_strength: c.lut_strength,
                audio_streams: doc.media.iter().find(|m| m.id == c.asset_id).map_or(1, |m| m.audio_tracks as usize),
                speed: speed(c.pace),
                proxy: None,
                nested: c.sequence.filter(|_| depth < 8).and_then(|id| self.sequence_doc(id)).map(|inner| {
                    let mut spec = self.spec_of(inner, depth + 1);
                    if let Some(angle) = c.angle {
                        spec.video_clips.retain(|v| v.track == angle);
                    }
                    Box::new(spec)
                }),
            })
            .collect();
        let audio_clips = doc
            .audio
            .iter()
            .enumerate()
            .filter(|(_, t)| !t.muted)
            .flat_map(|(index, t)| t.clips.iter().map(move |c| (index, t.volume * doc.routed_gain(t.bus), c)))
            .map(|(index, track_volume, c)| AudioClipSpec {
                route: route(TrackKind::Audio, index),
                speed: speed(c.pace),
                path: c.path.clone(),
                stream: c.stream,
                timeline_start: secs(c.timeline_start),
                source_start: secs(c.source_start),
                duration: secs(c.duration),
                volume: c.volume * track_volume,
                muted: c.muted,
                fade_in: c.fade_in,
                fade_out: c.fade_out,
                duck: c.duck,
            })
            .collect();
        let text_clips = doc
            .text
            .iter()
            .filter(|t| !t.hidden)
            .flat_map(|t| &t.clips)
            .map(|c| TextClipSpec { timeline_start: secs(c.timeline_start), duration: secs(c.duration), overlay: c.overlay.clone() })
            .collect();
        let effects = if depth == 0 { doc.effects.clone() } else { Vec::new() };
        TimelineSpec { video_clips, audio_clips, text_clips, background: doc.canvas.background, effects, chains, aces: self.doc.aces }
    }
}

fn sound_fades_from_picture(doc: &mut Doc) {
    for clip in doc.video.iter_mut().flat_map(|t| t.clips.iter_mut()).filter(|c| c.sequence.is_none()) {
        clip.sound_fades = [clip.effects.fade_in, clip.effects.fade_out];
    }
}

/// A video or photo clip of `asset`, `len` long from `source` on.
fn picture_of(asset: &MediaAsset, id: u64, source: Ticks, len: Ticks) -> VideoClip {
    let is_photo = asset.kind == MediaKind::Photo;
    VideoClip {
        id,
        asset_id: asset.id,
        path: asset.path.clone(),
        name: asset.name.clone(),
        is_photo,
        timeline_start: 0,
        source_start: source,
        duration: len,
        max_source_duration: if is_photo { 3600 * SECOND } else { asset.duration },
        audio_linked: asset.has_audio,
        volume: 1.0,
        muted: false,
        grade: ColorGrade::default(),
        effects: Effects::default(),
        sound_fades: [0.0, 0.0],
        duck: Duck::Off,
        transform: Transform::default(),
        keys: Vec::new(),
        transition: None,
        pace: Pace::default(),
        lut: None,
        lut_strength: 1.0,
        sequence: None,
        angle: None,
        tone: Tone::default(),
        nodes: Vec::new(),
        source_colour: SourceColour::Rec709,
        keyer: None,
        matte: None,
        retime: Retime::Nearest,
        filters: Vec::new(),
        cutout: false,
        graph: None,
        correction: Default::default(),
        footage: None,
        stabilise: 0.0,
        deflicker: false,
    }
}

/// A sound clip of `asset`, `len` long from `source` on.
fn sound_of(asset: &MediaAsset, id: u64, source: Ticks, len: Ticks) -> AudioClip {
    AudioClip { id, path: asset.path.clone(), stream: 0, name: asset.name.clone(), timeline_start: 0, source_start: source, duration: len, max_source_duration: asset.duration, volume: 1.0, muted: false, fade_in: 0.0, fade_out: 0.0, duck: Duck::Off, pace: Pace::default() }
}

/// One timeline of a project.
#[derive(Clone, Serialize, Deserialize)]
pub struct Sequence {
    pub id: u64,
    pub name: String,
    pub doc: Doc,
}

fn first_sequence() -> String {
    "Sequence 1".to_owned()
}

/// What the Source monitor shows: a media bin file at `at`, with its In and Out marks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SourceView {
    pub asset: u64,
    pub at: Ticks,
    pub mark_in: Option<Ticks>,
    pub mark_out: Option<Ticks>,
}

/// The part of the program that plays and loops: from its In mark, or the start, to its
/// Out mark, or the end. The whole timeline when the marks leave nothing between them.
pub fn play_range(doc: &Doc) -> (Ticks, Ticks) {
    let end = doc.end();
    let stop = doc.mark_out.unwrap_or(end).min(end);
    let start = doc.mark_in.unwrap_or(0).min(end);
    if start < stop { (start, stop) } else { (0, end) }
}

/// Where looped playback jumps back to once `playhead` reaches the end of `range`.
pub fn looped(playhead: Ticks, range: (Ticks, Ticks)) -> Option<Ticks> {
    (playhead >= range.1).then_some(range.0)
}

fn speed(pace: Pace) -> Speed {
    Speed { rate: pace.rate, reverse: pace.reverse, curve: pace.curve }
}

/// A project listed in the Projects window, read from its file.
#[derive(Clone)]
pub struct SavedProject {
    pub file: PathBuf,
    pub name: String,
    pub clips: usize,
    pub modified: std::time::SystemTime,
    /// Its first video or photo, for its picture on Home.
    pub cover: Option<PathBuf>,
    pub photo: bool,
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
            let count = |list: &serde_json::Value| list.as_array().map_or(0, Vec::len);
            let tracks = |kind: &str| doc[kind].as_array().map_or(0, |tracks| tracks.iter().map(|t| count(&t["clips"])).sum::<usize>());
            let clips = ["video", "audio", "text"].into_iter().map(tracks).sum::<usize>() + ["video_clips", "audio_clips", "text_clips"].into_iter().map(|k| count(&doc[k])).sum::<usize>();
            let cover = doc["media"].as_array().and_then(|media| media.iter().find(|m| m["kind"] != "Audio")).and_then(|m| m["path"].as_str()).map(PathBuf::from);
            let photo = project["kind"] == "Photo";
            Some(SavedProject { name: project["name"].as_str().unwrap_or("Untitled").to_owned(), clips, modified, file, cover, photo })
        })
        .collect();
    found.sort_by(|a, b| b.modified.cmp(&a.modified));
    found
}

/// A clip being dragged on the timeline: the one held, by which edge, and where it and
/// the others selected with it were when the drag began.
#[derive(Clone, Debug)]
pub struct Drag {
    pub held: Selection,
    pub edge: Edge,
    pub from: Vec<(Selection, Span)>,
    pub tool: Tool,
}

/// What a drag does: move or trim, or one of the trims that keep the rest of the track
/// in place.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tool {
    Move,
    /// Moves the cut between two clips: `left` grows as `right` shrinks.
    Roll { left: (Selection, Span), right: (Selection, Span) },
    /// Shows another part of the clip's source in the same place.
    Slip,
    /// Moves the clip between its neighbours, which give and take the time.
    Slide { before: Option<(Selection, Span)>, after: Option<(Selection, Span)> },
}

/// An audio plugin showing its own window: a copy of the plugin at `index` in `place`
/// of project `project`, whose settings are read back into that slot as they change
/// and whose state is kept there when the window closes.
pub struct PluginEditor {
    pub project: usize,
    pub sequence: u64,
    pub place: PluginTarget,
    pub index: usize,
    pub path: PathBuf,
    pub effect: Box<dyn Effect>,
    pub checked: f64,
}

/// Where the background-removal model is kept once downloaded.
pub fn cutout_model_path() -> PathBuf {
    crate::win::projects_folder().with_file_name("Models").join(kaleido_suite_media::cutout::MODEL.0)
}

/// A video effect to load for clip `clip`: effect `id` (empty for the first) of the
/// plugin file at `path`, in place of the clip's effect `replace` or after the others.
#[derive(Clone, Debug, PartialEq)]
pub struct FilterAsk {
    pub clip: u64,
    pub path: PathBuf,
    pub id: String,
    pub replace: Option<usize>,
}

/// A window to track, as `SuiteState::track_request` gathers it.
#[derive(Clone, Debug, PartialEq)]
pub struct TrackRequest {
    pub clip: u64,
    pub node: usize,
    pub file: PathBuf,
    pub start: f32,
    pub from: f32,
    pub end: f32,
    pub fps: f32,
    pub centre: [f32; 2],
    pub size: [f32; 2],
}

pub struct SuiteState {
    next_project_id: u64,
    pub default_export_folder: PathBuf,
    pub projects: Vec<SuiteProject>,
    pub active_project: usize,
    pub thumbs: HashMap<PathBuf, eframe::egui::TextureHandle>,
    /// Each video's filmstrip, by its file, and the files whose filmstrips were asked for.
    pub strips: HashMap<PathBuf, Strip>,
    pub strips_asked: HashSet<PathBuf>,
    pub playing: bool,
    pub play_gen: u64,
    pub playing_audio_fp: Option<u64>,
    pub last_tick: f64,
    /// Asset ID currently being dragged from the Media bin toward the Timeline.
    pub dragging_asset: Option<u64>,
    pub drag: Option<Drag>,
    pace_from: Option<(Selection, Ticks, Pace)>,
    /// The J/K/L speed: negative backwards, 1 normal play.
    pub shuttle: i8,
    /// Whether playback goes back to the start of the play range at its end.
    pub looping: bool,
    /// The media bin file open in the Source monitor, if any.
    pub source: Option<SourceView>,
    /// Whether dragged clip edges snap to other clips' edges and to the playhead.
    pub snapping: bool,
    /// What they snap to while snapping is on.
    pub snap_to: SnapTo,
    /// Files that could not be read when they were last looked for.
    pub missing: HashSet<PathBuf>,
    /// How loud each file's sound tracks are, a hundred times a second.
    pub waveforms: HashMap<(PathBuf, usize), std::sync::Arc<[f32]>>,
    /// The colour node whose mask the preview shows, by clip and node.
    pub mask_shown: Option<(u64, usize)>,
    /// The CLAP plugin files found on the PC, looked for when first needed.
    pub installed_plugins: Option<Vec<PathBuf>>,
    /// The video effect plugin files found on the PC, looked for when first needed.
    pub installed_filters: Option<Vec<PathBuf>>,
    /// Audio plugins showing their own windows.
    pub editors: Vec<PluginEditor>,
    /// The clip whose key and matte the preview shows in grey.
    pub matte_shown: Option<u64>,
    /// The colour node the inspector shows: 0 for the clip's own grade, then its nodes.
    pub grade_node: usize,
    pub renaming: Option<usize>,
    pub projects_list: Option<Vec<SavedProject>>,
    /// Export modal open state.
    pub export_open: bool,
    /// The exports asked for since Suite started, in order; they run one at a time.
    pub jobs: Vec<ExportJob>,
    pub jobs_open: bool,
    pub jobs_anchor: eframe::egui::Pos2,
    /// Whether the scopes take the inspector's place.
    pub scopes_open: bool,
    /// Whether the mixer takes the inspector's place.
    pub mixer_open: bool,
    /// The waveform, vectorscope and histogram of the last preview picture.
    pub scopes: Option<[eframe::egui::TextureHandle; 3]>,
    /// The last mix measured: its sound's fingerprint and its loudness.
    pub measured: Option<(u64, kaleido_suite_media::loudness::Loudness)>,
    /// Whether captions are being made from speech, until they come back.
    pub captioning: bool,
    /// The loudness, in LUFS, Normalize brings one clip to.
    pub clip_loudness: f32,
    /// The clip being measured to be normalized, and the fingerprint its measure comes back with.
    pub normalizing: Option<(Selection, u64)>,
    /// The file whose beats are being looked for, until they come back.
    pub finding_beats: Option<PathBuf>,
    /// On every how many beats Lay shots on beats lays them.
    pub beat_every: usize,
    /// Whether the timeline grows the chosen video clip's track to draw its keyframe
    /// curves, and the curve they edit.
    pub curves_open: bool,
    pub curve: KeyChannel,
    next_job: u64,
    /// What the viewer compares the picture with, on the Spectrum page.
    pub compare: Compare,
    /// Where the wipe between the comparison and the picture is, from 0 to 1 across.
    pub wipe: f32,
    /// The source monitor's picture, beside the program's in Studio.
    pub source_preview: Option<eframe::egui::TextureHandle>,
    /// The picture with its grades left out, while the viewer compares with it.
    pub before: Option<eframe::egui::TextureHandle>,
    /// The last preview picture's pixels, kept for a still.
    pub shown: Option<(usize, usize, Vec<u8>)>,
    /// The grade copied to paste onto other clips.
    pub copied_grade: Option<GradeCopy>,
    /// What a click or a drag on the timeline does.
    pub tool: EditTool,
    /// Whether Studio's left panel and its inspector are open, and the Source monitor's
    /// file while Program is shown.
    pub media_panel_open: bool,
    pub inspector_panel_open: bool,
    pub parked_source: Option<SourceView>,
    /// The files chosen on the Media page, what it shows and in what order.
    pub media_chosen: Vec<u64>,
    pub media_filter: MediaFilter,
    pub media_search: String,
    pub media_sort: MediaSort,
    /// Whether Studio's media panel shows its files as pictures instead of a table.
    pub media_grid: bool,
    /// The tab of Studio's left panel, and what its effects library is searched for and
    /// narrowed to.
    pub left_tab: LeftTab,
    pub library_search: String,
    pub library_section: Option<LibSection>,
    /// What Studio's inspector is searched for, its folded sections, the section shown at
    /// its top, and the one it scrolls to on its next frame.
    pub inspector_find: String,
    pub inspector_folded: HashSet<Section>,
    pub inspector_active: Option<Section>,
    pub inspector_jump: Option<Section>,
    /// The program meter's held peaks and clip lights.
    pub meter_hold: MeterHold,
    /// How far Studio's viewer zooms (none for fitting the picture in), how far it is
    /// panned from the middle, and how many pixels the picture takes on screen.
    pub viewer_zoom: Option<f32>,
    pub viewer_pan: eframe::egui::Vec2,
    pub viewer_px: (u32, u32),
    /// Whether the viewer's guides show, and which: thirds, safe areas, the centre.
    pub guides_on: bool,
    pub guides: [bool; 3],
    /// Whether Studio's viewer fills the screen.
    pub viewer_full: bool,
    /// The long side of the last program picture asked for, in pixels.
    pub preview_long: usize,
    /// Files' sizes on disk, read when first shown.
    pub disk_sizes: HashMap<PathBuf, Option<u64>>,
    /// The saved projects as last read for Home, and when.
    pub saved: Option<(f64, Vec<SavedProject>)>,
    /// The project covers whose pictures were asked for.
    pub covers_asked: HashSet<PathBuf>,
    /// The effect presets, and the file they are kept in.
    pub presets: Vec<EffectPreset>,
    pub presets_file: Option<PathBuf>,
    /// What is being dragged from the library onto a clip.
    pub treating: Option<Treatment>,
    /// Whether the FX page shows the node board where the timeline was.
    pub board_open: bool,
    /// Whether a click in the viewer mends a spot, on the Focus page; healing it or
    /// cloning, and how big, as a share of the picture's width.
    pub mending: bool,
    pub spot_heal: bool,
    pub spot_radius: f32,
    /// Current rendered preview frame texture + generation counter to trigger re-render.
    pub preview: Option<eframe::egui::TextureHandle>,
    pub preview_dirty: bool,
    pub preview_exact: bool,
    pub preview_undecodable: bool,
    pub scrubbing: bool,
    /// Where the timeline scrolls across to on its next frame, in points from its start.
    pub tl_scroll_to: Option<f32>,
    /// How far the timeline was scrolled across when it was last drawn, in points.
    pub tl_scroll: f32,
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
            strips: HashMap::new(),
            strips_asked: HashSet::new(),
            playing: false,
            play_gen: 0,
            playing_audio_fp: None,
            last_tick: 0.0,
            dragging_asset: None,
            drag: None,
            snapping: true,
            snap_to: SnapTo::default(),
            pace_from: None,
            shuttle: 1,
            looping: false,
            source: None,
            missing: HashSet::new(),
            waveforms: HashMap::new(),
            mask_shown: None,
            grade_node: 0,
            matte_shown: None,
            installed_plugins: None,
            installed_filters: None,
            editors: Vec::new(),
            renaming: None,
            projects_list: None,
            export_open: false,
            jobs: Vec::new(),
            jobs_open: false,
            measured: None,
            captioning: false,
            clip_loudness: LOUDNESS_TARGETS[0].1,
            normalizing: None,
            finding_beats: None,
            beat_every: 1,
            curves_open: false,
            curve: KeyChannel::default(),
            scopes_open: false,
            mixer_open: false,
            scopes: None,
            jobs_anchor: eframe::egui::Pos2::ZERO,
            next_job: 1,
            compare: Compare::Off,
            source_preview: None,
            wipe: 0.5,
            before: None,
            shown: None,
            copied_grade: None,
            saved: None,
            covers_asked: HashSet::new(),
            tool: EditTool::Select,
            media_panel_open: true,
            inspector_panel_open: true,
            parked_source: None,
            media_chosen: Vec::new(),
            media_filter: MediaFilter::All,
            media_search: String::new(),
            media_sort: MediaSort::Bin,
            media_grid: false,
            left_tab: LeftTab::Media,
            library_search: String::new(),
            library_section: None,
            inspector_find: String::new(),
            inspector_folded: HashSet::new(),
            inspector_active: None,
            inspector_jump: None,
            meter_hold: MeterHold::default(),
            viewer_zoom: None,
            viewer_pan: eframe::egui::Vec2::ZERO,
            viewer_px: (0, 0),
            guides_on: false,
            guides: GUIDES_SHOWN,
            viewer_full: false,
            preview_long: 0,
            disk_sizes: HashMap::new(),
            presets: Vec::new(),
            presets_file: None,
            treating: None,
            board_open: false,
            mending: false,
            spot_heal: true,
            spot_radius: 0.03,
            preview: None,
            preview_dirty: true,
            preview_exact: true,
            preview_undecodable: false,
            scrubbing: false,
            tl_scroll_to: None,
            tl_scroll: 0.0,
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
    /// Opens `photo` as a photo project of its own, its one clip on the timeline and
    /// its export a full-size JPEG.
    pub fn new_photo_project(&mut self, photo: PathBuf, size: (u32, u32)) -> usize {
        let name = photo.file_stem().map_or_else(|| "Photo".to_owned(), |n| n.to_string_lossy().into_owned());
        let id = self.next_project_id;
        self.next_project_id += 1;
        let mut project = SuiteProject::new(id, name, self.default_export_folder.clone());
        project.kind = ProjectKind::Photo;
        project.export.format = FORMATS.iter().position(|f| f.1 == ExportFormat::Jpg).unwrap_or(0);
        project.export.resolution = 0;
        self.projects.push(project);
        self.show_project(self.projects.len() - 1);
        let asset = self.add_media(photo, None, size, 0.0, false);
        if let Some(clip) = self.add_asset(asset, 0, None) {
            self.project_mut().select(Selection::Video(clip));
        }
        self.mark_dirty();
        self.active_project
    }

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
        self.viewer_full = false;
        self.dragging_asset = None;
        self.drag = None;
        self.renaming = None;
        self.normalizing = None;
        self.finding_beats = None;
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

    /// Gives `targets` the library's `item`, and says what that came to.
    pub fn treat(&mut self, item: &Treatment, targets: &[Selection]) -> Treated {
        let presets = self.presets.clone();
        let proj = self.project_mut();
        let mut treated = Treated::default();
        for sel in targets {
            match (sel, item) {
                (Selection::Text(id), Treatment::Motion(motion)) => {
                    if let Some(tc) = proj.doc.text_clip_mut(*id) {
                        tc.overlay.motion_in = *motion;
                        treated.clips += 1;
                    }
                }
                (Selection::Video(id), _) => {
                    let Some(clip) = proj.doc.video_clip_mut(*id) else { continue };
                    match item {
                        Treatment::Look(i) => {
                            let Some((_, grade, grey, sepia, vignette)) = FILTERS.get(*i) else { continue };
                            clip.grade = *grade;
                            (clip.effects.grayscale, clip.effects.sepia, clip.effects.vignette) = (*grey, *sepia, *vignette);
                        }
                        Treatment::Grayscale => clip.effects.grayscale = true,
                        Treatment::Sepia => clip.effects.sepia = true,
                        Treatment::Vignette => clip.effects.vignette = clip.effects.vignette.max(0.5),
                        Treatment::Blur => clip.effects.blur = clip.effects.blur.max(3.0),
                        Treatment::Sharpen => clip.effects.sharpen = clip.effects.sharpen.max(0.5),
                        Treatment::Denoise => clip.effects.denoise = clip.effects.denoise.max(0.5),
                        Treatment::DenoiseOverTime if clip.is_photo => continue,
                        Treatment::DenoiseOverTime => clip.effects.denoise_time = clip.effects.denoise_time.max(0.5),
                        Treatment::FadeIn => clip.effects.fade_in = clip.effects.fade_in.max(0.5),
                        Treatment::FadeOut => clip.effects.fade_out = clip.effects.fade_out.max(0.5),
                        Treatment::Cutout => {
                            clip.cutout = true;
                            treated.cutout = true;
                        }
                        Treatment::Transition(kind) => clip.transition = Some(Transition { kind: *kind, len: clip.transition.map_or(SECOND / 2, |t| t.len) }),
                        Treatment::Plugin(path) => treated.filters.push((clip.id, path.clone())),
                        Treatment::Preset(i) => {
                            let Some(preset) = presets.get(*i) else { continue };
                            clip.effects = preset.effects;
                            clip.filters = preset.filters.clone();
                            clip.keyer = preset.keyer.or(clip.keyer);
                            clip.matte = preset.matte.or(clip.matte);
                            clip.transition = preset.transition.or(clip.transition);
                        }
                        Treatment::Motion(_) => continue,
                    }
                    treated.clips += 1;
                }
                _ => {}
            }
        }
        if treated.clips > 0 {
            self.mark_dirty();
        }
        treated
    }

    /// Keeps the selected video clip's effects as a preset, and gives its name.
    pub fn save_preset(&mut self) -> Option<String> {
        let Some(Selection::Video(id)) = self.project().selected() else { return None };
        let clip = self.project().doc.video_clips().find(|c| c.id == id)?;
        let base = format!("{} effects", clip.name.rsplit_once('.').map_or(clip.name.as_str(), |(stem, _)| stem));
        let name = (1..).map(|n| if n == 1 { base.clone() } else { format!("{base} {n}") }).find(|n| !self.presets.iter().any(|p| &p.name == n))?;
        let preset = EffectPreset { name: name.clone(), effects: clip.effects, filters: clip.filters.clone(), keyer: clip.keyer, matte: clip.matte, transition: clip.transition };
        self.presets.push(preset);
        self.write_presets();
        Some(name)
    }

    pub fn remove_preset(&mut self, index: usize) {
        if index < self.presets.len() {
            self.presets.remove(index);
            self.write_presets();
        }
    }

    fn write_presets(&self) {
        if let Some(file) = &self.presets_file
            && let Ok(text) = serde_json::to_string_pretty(&self.presets)
        {
            if let Some(folder) = file.parent() {
                let _ = std::fs::create_dir_all(folder);
            }
            let _ = std::fs::write(file, text);
        }
    }

    /// Copies the selected video clip's grade, and says whether there was one.
    pub fn copy_grade(&mut self) -> bool {
        let proj = self.project();
        let Some(Selection::Video(id)) = proj.selected() else { return false };
        let copied = proj.doc.video_clips().find(|c| c.id == id).map(GradeCopy::of);
        self.copied_grade = copied;
        self.copied_grade.is_some()
    }

    /// Pastes the copied grade onto the selected video clips, or onto every video clip
    /// of the sequence, and says onto how many.
    pub fn paste_grade(&mut self, everywhere: bool) -> usize {
        let Some(copied) = self.copied_grade.clone() else { return 0 };
        let proj = self.project_mut();
        let chosen: Vec<u64> = proj.selection.iter().filter_map(|s| if let Selection::Video(id) = s { Some(*id) } else { None }).collect();
        let mut pasted = 0;
        for clip in proj.doc.video.iter_mut().flat_map(|t| t.clips.iter_mut()) {
            if everywhere || chosen.contains(&clip.id) {
                copied.onto(clip);
                pasted += 1;
            }
        }
        if pasted > 0 {
            self.mark_dirty();
        }
        pasted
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
        if !busy {
            self.pace_from = None;
        }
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

    #[cfg(test)]
    pub fn add_asset_to_timeline(&mut self, asset_id: u64, at: Option<Ticks>) -> Option<u64> {
        self.add_asset(asset_id, 0, at)
    }

    /// Chooses the clips of the files `ids` on the open sequence, first putting any file
    /// that has none after the last clip of its track, takes the playhead to the first
    /// of them, and says how many clips are chosen.
    pub fn send_media(&mut self, ids: &[u64]) -> usize {
        let proj = self.project_mut();
        let mut chosen = Vec::new();
        for id in ids {
            let Some(asset) = proj.doc.media.iter().find(|m| m.id == *id).cloned() else { continue };
            let mut found: Vec<Selection> = proj.doc.video_clips().filter(|c| c.asset_id == *id).map(|c| Selection::Video(c.id)).collect();
            found.extend(proj.doc.audio_clips().filter(|c| c.path == asset.path).map(|c| Selection::Audio(c.id)));
            if found.is_empty()
                && let Some(clip) = proj.add_asset(*id, 0, None)
            {
                found.push(if asset.kind == MediaKind::Audio { Selection::Audio(clip) } else { Selection::Video(clip) });
            }
            chosen.extend(found);
        }
        let start = chosen.iter().find_map(|sel| match sel {
            Selection::Video(id) => proj.doc.video_clips().find(|c| c.id == *id).map(|c| c.timeline_start),
            Selection::Audio(id) => proj.doc.audio_clips().find(|c| c.id == *id).map(|c| c.timeline_start),
            Selection::Text(_) => None,
        });
        if let Some(start) = start {
            proj.set_playhead(start);
        }
        let count = chosen.len();
        proj.selection = chosen;
        self.mark_dirty();
        count
    }

    pub fn add_asset(&mut self, asset_id: u64, track: usize, at: Option<Ticks>) -> Option<u64> {
        let id = self.project_mut().add_asset(asset_id, track, at)?;
        self.mark_dirty();
        Some(id)
    }

    pub fn add_track(&mut self, kind: TrackKind) -> TrackRef {
        let added = self.project_mut().doc.add_track(kind);
        self.mark_dirty();
        added
    }

    pub fn remove_track(&mut self, at: TrackRef) -> bool {
        let done = self.project_mut().doc.remove_track(at);
        if done {
            self.mark_dirty();
        }
        done
    }

    /// Points media `asset_id` of the open project at `to`, and every other missing file
    /// of the project that is in `to`'s folder under its old name at that one. Returns
    /// the files to read again.
    pub fn relink(&mut self, asset_id: u64, to: PathBuf) -> Vec<PathBuf> {
        let Some(from) = self.project().doc.media.iter().find(|m| m.id == asset_id).map(|m| m.path.clone()) else { return Vec::new() };
        let folder = to.parent().map(Path::to_path_buf).unwrap_or_default();
        let mut moves = vec![(from.clone(), to)];
        for other in self.project().doc.media.iter().filter(|m| m.path != from && self.missing.contains(&m.path)) {
            if let Some(name) = other.path.file_name()
                && folder.join(name).is_file()
            {
                moves.push((other.path.clone(), folder.join(name)));
            }
        }
        for (old, new) in &moves {
            self.project_mut().doc.relink(old, new);
            self.missing.remove(old);
            self.forget_strip(old);
        }
        self.mark_dirty();
        moves.into_iter().map(|(_, new)| new).collect()
    }

    /// Drops `path`'s filmstrip and that it was asked for, so the timeline asks again.
    pub fn forget_strip(&mut self, path: &Path) {
        self.strips.remove(path);
        self.strips_asked.remove(path);
    }

    pub fn add_text_clip(&mut self, preset: TextPreset) -> u64 {
        let id = self.project_mut().add_text_clip(preset);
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

    /// Joins the selected clip with the clip after it when the cut between them changes
    /// nothing.
    pub fn join_selected(&mut self) -> bool {
        let Some(sel) = self.project().selected() else { return false };
        let proj = self.project_mut();
        let after = proj.doc.neighbours(sel).1.map(|(next, _)| next);
        let done = proj.doc.join(sel);
        if done {
            proj.selection.retain(|s| Some(*s) != after);
            self.mark_dirty();
        }
        done
    }

    /// Lays the selected shots, or the main track's, on every `beat_every`th beat; returns
    /// how many were laid.
    pub fn lay_on_beats(&mut self) -> usize {
        let every = self.beat_every;
        let proj = self.project_mut();
        let (shots, min) = (proj.selection.clone(), proj.doc.rate.snap(SECOND / 4));
        let laid = proj.doc.lay_on_beats(&shots, every, min);
        if laid > 0 {
            self.mark_dirty();
        }
        laid
    }

    /// The exports the preview needs: one per video of the open project with no proxy yet,
    /// a 540p H.264 copy in `folder`. Returns each one's job id and settings.
    pub fn queue_proxies(&mut self, folder: &Path, codecs: &[Codec]) -> Vec<(u64, TimelineSpec, ExportConfig)> {
        let wanted: Vec<MediaAsset> = self.project().doc.media.iter().filter(|m| m.kind == MediaKind::Video && m.proxy.is_none() && !self.missing.contains(&m.path)).cloned().collect();
        let mut queued = Vec::new();
        for asset in wanted {
            if self.jobs.iter().any(|j| !j.finished() && j.proxy_of.as_ref() == Some(&asset.path)) {
                continue;
            }
            let stem = asset.path.file_stem().map_or_else(|| "proxy".to_owned(), |s| s.to_string_lossy().into_owned());
            let mut hash = std::hash::DefaultHasher::new();
            std::hash::Hash::hash(&asset.path, &mut hash);
            let output = folder.join(format!("{stem}-{:016x}.mp4", std::hash::Hasher::finish(&hash)));
            let (w, h) = Aspect::Source.size(asset.size);
            let scale = (540.0 / w.min(h).max(2) as f32).min(1.0);
            let clip = VideoClipSpec {
                path: asset.path.clone(),
                is_photo: false,
                timeline_start: 0.0,
                source_start: 0.0,
                duration: secs(asset.duration),
                audio_linked: false,
                volume: 0.0,
                muted: true,
                grade: ColorGrade::default(),
                effects: Effects::default(),
                sound_fades: (0.0, 0.0),
                duck: Duck::Off,
                transform: Transform::default(),
                track: 0,
                keys: Vec::new(),
                transition: None,
                lut: None,
                lut_strength: 1.0,
                tone: Tone::default(),
                nodes: Vec::new(),
                show_mask: None,
                source_colour: SourceColour::Rec709,
                keyer: None,
                matte: None,
                show_matte: false,
                retime: Retime::Nearest,
                filters: Vec::new(),
                cutout: None,
                graph: None,
                correction: Default::default(),
                footage: None,
                fps: 0.0,
            route: None,
                audio_streams: 0,
                speed: Speed::default(),
                proxy: None,
                nested: None,
            };
            let config = ExportConfig {
                output_path: output.clone(),
                include_video: true,
                width: ((w as f32 * scale) as u32).max(2) & !1,
                height: ((h as f32 * scale) as u32).max(2) & !1,
                bitrate_kbps: 3_000,
                rate_control: RateControl::Vbr,
                codec: if codecs.contains(&Codec::H264) { Codec::H264 } else { codecs.first().copied().unwrap_or(Codec::H264) },
                format: ExportFormat::Mp4,
                fps: asset.fps.round().clamp(1.0, 120.0) as u32,
                loudness_target: None,
            };
            let _ = std::fs::remove_file(&output);
            let id = self.next_job;
            self.next_job += 1;
            self.jobs.push(ExportJob { id, output, state: JobState::Waiting, cancel: Default::default(), proxy_of: Some(asset.path.clone()) });
            queued.push((id, TimelineSpec { video_clips: vec![clip], ..TimelineSpec::default() }, config));
        }
        queued
    }

    /// Puts an export of the open project in the queue: its file named so it takes no
    /// existing file's name nor that of an export still waiting. Returns the job's id.
    pub fn queue_export(&mut self, config: &mut ExportConfig) -> u64 {
        let taken: Vec<PathBuf> = self.jobs.iter().filter(|j| !j.finished()).map(|j| j.output.clone()).collect();
        config.output_path = free_path_beside(&self.project().export.output_path(), &taken);
        let id = self.next_job;
        self.next_job += 1;
        self.jobs.push(ExportJob { id, output: config.output_path.clone(), state: JobState::Waiting, cancel: Default::default(), proxy_of: None });
        id
    }

    pub fn freeze_frame(&mut self) -> bool {
        let done = self.project_mut().freeze_frame();
        if done {
            self.mark_dirty();
        }
        done
    }

    /// Sets the pace of clip `sel`. While one gesture goes on (a slider held), every
    /// change starts from the clip as it was when the gesture began, so its length
    /// does not drift by a rounding each frame.
    pub fn set_pace(&mut self, sel: Selection, pace: Pace) {
        let doc = &self.project().doc;
        let from = match self.pace_from {
            Some((held, len, was)) if held == sel => (len, was),
            _ => match doc.span_of(sel) {
                Some(span) => (span.len, doc.pace_of(sel)),
                None => return,
            },
        };
        self.pace_from = Some((sel, from.0, from.1));
        self.project_mut().doc.set_pace(sel, from, pace);
        self.mark_dirty();
    }

    pub fn detach_audio(&mut self) -> bool {
        let done = self.project_mut().detach_audio();
        if done {
            self.mark_dirty();
        }
        done
    }

    /// The measure that normalizes `sel`: the clip alone at its file's own loudness,
    /// remembered by its fingerprint until it comes back.
    pub fn normalize_clip(&mut self, sel: Selection) -> TimelineSpec {
        let spec = self.project().spec_of_clip(sel, true);
        self.normalizing = Some((sel, spec.audio_fingerprint()));
        spec
    }

    /// Brings the clip being normalized to `clip_loudness` when `fingerprint` is its
    /// measure, and says what came of it. None when the measure is not the clip's.
    pub fn normalized(&mut self, fingerprint: u64, found: kaleido_suite_media::loudness::Loudness) -> Option<String> {
        let (sel, _) = self.normalizing.filter(|(_, of)| *of == fingerprint)?;
        self.normalizing = None;
        if self.project().spec_of_clip(sel, true).audio_fingerprint() != fingerprint {
            return Some("The clip changed while it was measured: normalize it again".to_owned());
        }
        let Some(volume) = normalized_volume(found, self.clip_loudness) else { return Some("The clip is silent".to_owned()) };
        let doc = &mut self.project_mut().doc;
        let clip_volume = match sel {
            Selection::Video(id) => doc.video_clip_mut(id).map(|c| &mut c.volume),
            Selection::Audio(id) => doc.audio_clip_mut(id).map(|c| &mut c.volume),
            Selection::Text(_) => None,
        };
        if let Some(clip_volume) = clip_volume {
            *clip_volume = volume;
        }
        self.mark_dirty();
        Some(format!("Brought to {} ({:+.1} dB)", lufs_text(self.clip_loudness), 20.0 * volume.log10()))
    }

    pub fn delete_selected(&mut self, ripple: bool) -> bool {
        let done = self.project_mut().delete_selected(ripple);
        if done {
            self.mark_dirty();
        }
        done
    }

    /// Puts the Source monitor's marked part (all of it without marks) on the timeline.
    pub fn edit_from_source(&mut self, insert: bool, append: bool) -> bool {
        let Some(view) = self.source else { return false };
        let Some(length) = self.project().doc.media.iter().find(|m| m.id == view.asset).map(|m| m.duration) else { return false };
        let (from, to) = (view.mark_in.unwrap_or(0), view.mark_out.unwrap_or(length));
        if to <= from {
            return false;
        }
        let done = self.project_mut().three_point(view.asset, from, to, insert, append).is_some();
        self.mark_dirty();
        done
    }

    /// The Source monitor's file as a timeline of its own, and the time to show.
    pub fn source_spec(&self) -> Option<(TimelineSpec, f32)> {
        let view = self.source?;
        let asset = self.project().doc.media.iter().find(|m| m.id == view.asset)?;
        let clip = picture_of(asset, 0, 0, asset.duration);
        let spec = VideoClipSpec {
            path: clip.path,
            is_photo: clip.is_photo,
            timeline_start: 0.0,
            source_start: 0.0,
            duration: secs(asset.duration),
            audio_linked: false,
            volume: 1.0,
            muted: true,
            grade: ColorGrade::default(),
            effects: Effects::default(),
            sound_fades: (0.0, 0.0),
            duck: Duck::Off,
            transform: Transform::default(),
            track: 0,
            keys: Vec::new(),
            transition: None,
            lut: None,
            lut_strength: 1.0,
            tone: Tone::default(),
            nodes: Vec::new(),
            show_mask: None,
            source_colour: SourceColour::Rec709,
            keyer: None,
            matte: None,
            show_matte: false,
            retime: Retime::Nearest,
            filters: Vec::new(),
            cutout: None,
            graph: None,
            correction: Default::default(),
            footage: None,
            fps: 0.0,
            route: None,
            audio_streams: 1,
            speed: Speed::default(),
            proxy: None,
            nested: None,
        };
        let video_clips = if asset.kind == MediaKind::Audio { Vec::new() } else { vec![spec] };
        Some((TimelineSpec { video_clips, ..TimelineSpec::default() }, secs(view.at)))
    }

    /// How loud track `track` of the open sequence is at the playhead, from 0 to 1, read
    /// off the waveforms of its clips' files and its levels.
    pub fn level(&self, track: TrackRef) -> f32 {
        let doc = &self.project().doc;
        let t = self.project().playhead;
        let peak = |file: &Path, stream: usize, source: Ticks| self.waveforms.get(&(file.to_path_buf(), stream)).and_then(|p| p.get((secs(source) * 100.0) as usize).copied()).unwrap_or(0.0);
        let inside = |span: Span| t >= span.start && t < span.end();
        let (clips, gain): (f32, f32) = match track.kind {
            TrackKind::Video => {
                let on = &doc.video[track.index];
                let loudest = on.clips.iter().filter(|c| c.audio_linked && !c.muted && !c.is_photo && inside(c.span())).map(|c| {
                    let source = c.source_at(t);
                    let streams = doc.media.iter().find(|m| m.id == c.asset_id).map_or(1, |m| m.audio_tracks.max(1)) as usize;
                    (0..streams).map(|s| peak(&c.path, s, source)).fold(0.0, f32::max) * c.volume
                });
                (loudest.fold(0.0, f32::max), if on.muted { 0.0 } else { on.volume * doc.routed_gain(on.bus) })
            }
            TrackKind::Audio => {
                let on = &doc.audio[track.index];
                let loudest = on.clips.iter().filter(|c| !c.muted && inside(c.span())).map(|c| {
                    let source = c.source_start + c.pace.offset(t - c.timeline_start, c.duration);
                    peak(&c.path, c.stream, source) * c.volume
                });
                (loudest.fold(0.0, f32::max), if on.muted { 0.0 } else { on.volume * doc.routed_gain(on.bus) })
            }
            TrackKind::Text => (0.0, 0.0),
        };
        clips * gain
    }

    /// How loud the whole mix of the open sequence is at the playhead, from 0 to 1, for
    /// the left and the right: its loudest track through its levels, its bus and the master.
    pub fn master_level(&self) -> [f32; 2] {
        let doc = &self.project().doc;
        let tracks = (0..doc.video.len()).map(|index| TrackRef { kind: TrackKind::Video, index }).chain((0..doc.audio.len()).map(|index| TrackRef { kind: TrackKind::Audio, index }));
        [tracks.map(|track| self.level(track)).fold(0.0, f32::max); 2]
    }

    /// How loud the Source monitor's file is where it is shown, from 0 to 1, for the left
    /// and the right; `None` while no file is open there.
    pub fn source_level(&self) -> Option<[f32; 2]> {
        let view = self.source?;
        let asset = self.project().doc.media.iter().find(|m| m.id == view.asset)?;
        let at = (secs(view.at) * 100.0) as usize;
        let loudest = (0..asset.audio_tracks.max(1) as usize).filter_map(|stream| self.waveforms.get(&(asset.path.clone(), stream))?.get(at).copied()).fold(0.0, f32::max);
        Some([loudest; 2])
    }

    /// Opens sequence `id` of the open project in the timeline.
    pub fn open_sequence(&mut self, id: u64) {
        self.settle(false);
        if self.project_mut().open_sequence(id) {
            self.drag = None;
            self.source = None;
            self.normalizing = None;
            self.finding_beats = None;
            self.mark_dirty();
            self.settled_revision = self.preview_revision;
        }
    }

    /// Makes a new sequence in the open project and opens it.
    pub fn new_sequence(&mut self) {
        let name = format!("Sequence {}", self.project().sequence_names().len() + 1);
        let id = self.project_mut().new_sequence(name);
        self.open_sequence(id);
    }

    /// Makes the selected video clips the angles of one multicam clip.
    pub fn make_multicam(&mut self) -> bool {
        let name = format!("Multicam {}", self.project().sequence_names().len());
        let waveforms = std::mem::take(&mut self.waveforms);
        let done = self.project_mut().make_multicam(name, &waveforms).is_some();
        self.waveforms = waveforms;
        if done {
            self.mark_dirty();
        }
        done
    }

    /// What tracking the window of node `node` of clip `id` needs, in the open sequence:
    /// the file to read (its proxy when it has one), and in seconds of it the clip's
    /// first and last moment and the playhead's, with the file's frame rate and the
    /// window's centre and size.
    /// What to measure for a video clip's motion and light: its file, and the part of
    /// it the clip plays, with a second either side, at its frame rate.
    pub fn footage_request(&self, id: u64) -> Option<(PathBuf, f32, f32, f32)> {
        let proj = self.project();
        let clip = proj.doc.video_clips().find(|c| c.id == id && !c.is_photo && c.sequence.is_none())?;
        let fps = proj.doc.media.iter().find(|m| m.id == clip.asset_id).map_or(30.0, |m| m.fps).max(1.0);
        let ends = [clip.source_at(clip.timeline_start), clip.source_at(clip.timeline_start + clip.duration - 1)];
        Some((clip.path.clone(), (secs(ends[0].min(ends[1])) - 1.0).max(0.0), secs(ends[0].max(ends[1])) + 1.0, fps))
    }

    pub fn track_request(&self, id: u64, node: usize) -> Option<TrackRequest> {
        let proj = self.project();
        let clip = proj.doc.video_clips().find(|c| c.id == id && !c.is_photo && c.sequence.is_none())?;
        let window = clip.nodes.get(node)?.window?;
        let asset = proj.doc.media.iter().find(|m| m.id == clip.asset_id);
        let file = asset.and_then(|m| m.proxy.clone()).filter(|p| p.is_file()).unwrap_or_else(|| clip.path.clone());
        let ends = [clip.source_at(clip.timeline_start), clip.source_at(clip.timeline_start + clip.duration - 1)];
        let from = clip.source_at(proj.doc.rate.snap(proj.playhead).clamp(clip.timeline_start, clip.timeline_start + clip.duration - 1));
        Some(TrackRequest {
            clip: id,
            node,
            file,
            start: secs(ends[0].min(ends[1])),
            from: secs(from),
            end: secs(ends[0].max(ends[1])),
            fps: asset.map_or(30.0, |m| m.fps).max(1.0),
            centre: [window.x, window.y],
            size: [window.width, window.height],
        })
    }

    /// Puts what tracking found on node `node` of clip `id`, wherever that clip is.
    pub fn tracked(&mut self, id: u64, node: usize, path: Vec<[f32; 3]>) -> bool {
        let mut found = false;
        for proj in &mut self.projects {
            if let Some(n) = proj.doc.video_clip_mut(id).and_then(|c| c.nodes.get_mut(node)) {
                n.tracked = path.clone();
                found = true;
            }
        }
        if found {
            self.mark_dirty();
        }
        found
    }

    /// Opens the window of the plugin at `index` in `place` of the open sequence, with
    /// the slot's state and settings.
    pub fn open_editor(&mut self, place: PluginTarget, index: usize) -> Result<(), String> {
        let (project, sequence) = (self.active_project, self.project().sequence);
        if self.editors.iter().any(|e| (e.project, e.sequence, e.place, e.index) == (project, sequence, place, index)) {
            return Ok(());
        }
        let slot = self.project_mut().doc.effects_mut(place).and_then(|e| e.get(index)).cloned().ok_or("That effect is gone")?;
        let mut effect = open_plugin(slot.format, &slot.path, &slot.id, 48_000.0)?;
        if let Some(state) = &slot.state {
            effect.load_state(state);
        }
        slot.params.iter().for_each(|p| effect.set(p.id, p.value));
        effect.open_editor(&format!("{} — Kaleido Suite", slot.name))?;
        self.editors.push(PluginEditor { project, sequence, place, index, path: slot.path, effect, checked: 0.0 });
        Ok(())
    }

    /// Lets the plugin windows run, copies changed settings back into their slots a few
    /// times a second, and keeps the state of those their users closed.
    pub fn tend_editors(&mut self, now: f64) {
        let mut changed = false;
        let mut open = std::mem::take(&mut self.editors);
        open.retain_mut(|editor| {
            editor.effect.idle();
            let closed = editor.effect.editor_closed();
            let due = closed || now - editor.checked >= 0.25;
            if !due {
                return true;
            }
            editor.checked = now;
            let Some(proj) = self.projects.get_mut(editor.project).filter(|p| p.sequence == editor.sequence) else { return false };
            let Some(slot) = proj.doc.effects_mut(editor.place).and_then(|e| e.get_mut(editor.index)).filter(|s| s.path == editor.path) else { return false };
            for now in editor.effect.params() {
                if let Some(p) = slot.params.iter_mut().find(|p| p.id == now.id && (p.value - now.value).abs() > 1e-9) {
                    p.value = now.value;
                    changed = true;
                }
            }
            if closed {
                slot.state = editor.effect.save_state();
                editor.effect.close_editor();
                changed = true;
            }
            !closed
        });
        self.editors = open;
        if changed {
            self.mark_dirty();
        }
    }

    /// Puts `captions` on a text track of their own in the open sequence, each from its
    /// start until the next begins (or its own end), low in the picture. Returns how
    /// many it put.
    pub fn add_captions(&mut self, captions: &[Caption]) -> usize {
        let proj = self.project_mut();
        let rate = proj.doc.rate;
        let index = proj.doc.text.len();
        proj.doc.add_track(TrackKind::Text);
        let mut placed = 0;
        for (i, caption) in captions.iter().enumerate() {
            let start = rate.snap(ticks(f64::from(caption.start)));
            let next = captions.get(i + 1).map_or(f64::MAX, |c| f64::from(c.start));
            let end = rate.snap(ticks(f64::from(caption.end).min(next).max(f64::from(caption.start) + 0.5)));
            if end <= start {
                continue;
            }
            let id = proj.doc.alloc_id();
            let overlay = TextOverlay { text: caption.text.clone(), font_size: 40.0, y: 0.86, ..TextOverlay::default() };
            if let Some(track) = proj.doc.text.get_mut(index) {
                track.clips.push(TextClip { id, timeline_start: start, duration: end - start, overlay });
                placed += 1;
            }
        }
        if placed > 0 {
            self.mark_dirty();
        }
        placed
    }

    /// Puts a loaded video effect on clip `id`, wherever that clip is: in place of
    /// its effect `replace`, or after the others.
    pub fn add_filter(&mut self, id: u64, slot: FilterSlot, replace: Option<usize>) -> bool {
        let mut found = false;
        for proj in &mut self.projects {
            if let Some(clip) = proj.doc.video_clip_mut(id) {
                match replace.and_then(|i| clip.filters.get_mut(i)) {
                    Some(old) => *old = FilterSlot { enabled: old.enabled, ..slot.clone() },
                    None => clip.filters.push(slot.clone()),
                }
                found = true;
            }
        }
        if found {
            self.mark_dirty();
        }
        found
    }

    /// Cuts to angle `angle` at the playhead.
    pub fn switch_angle(&mut self, angle: usize) -> bool {
        let done = self.project_mut().switch_angle(angle);
        if done {
            self.mark_dirty();
        }
        done
    }

    /// Nests the selected clips into a sequence of their own.
    pub fn nest_selection(&mut self) -> bool {
        let name = format!("Nested {}", self.project().sequence_names().len());
        let done = self.project_mut().nest_selection(name).is_some();
        if done {
            self.mark_dirty();
        }
        done
    }

    pub fn toggle_marker(&mut self) {
        let proj = self.project_mut();
        let at = proj.doc.rate.snap(proj.playhead);
        proj.doc.toggle_marker(at);
        self.mark_dirty();
    }

    /// Marks the program's In, or its Out when `out`, at the playhead's frame. Marking the
    /// frame a mark is on takes it away, and a mark that would cross the other takes that one.
    pub fn mark_program(&mut self, out: bool) {
        let proj = self.project_mut();
        let at = proj.doc.rate.snap(proj.playhead);
        let Doc { mark_in, mark_out, .. } = &mut proj.doc;
        let (mark, other) = if out { (mark_out, mark_in) } else { (mark_in, mark_out) };
        *mark = if *mark == Some(at) { None } else { Some(at) };
        if mark.is_some() && other.is_some_and(|t| if out { t >= at } else { t <= at }) {
            *other = None;
        }
        self.mark_dirty();
    }

    /// Moves the playhead to the next or the previous clip edge or marker.
    pub fn jump_to_edit(&mut self, forward: bool) {
        let proj = self.project_mut();
        if let Some(t) = proj.doc.next_edit(proj.playhead, forward) {
            proj.set_playhead(t);
            self.mark_dirty();
        }
    }

    /// The last frame the Source monitor's file shows.
    fn source_last(&self, view: SourceView) -> Ticks {
        let length = self.project().doc.media.iter().find(|m| m.id == view.asset).map_or(0, |m| m.duration);
        (length - self.project().doc.rate.frame()).max(0)
    }

    fn show_source_at(&mut self, view: SourceView, at: Ticks) {
        if at != view.at {
            self.source = Some(SourceView { at, ..view });
            self.mark_dirty();
        }
    }

    /// Moves `frames` frames on (back when negative): in the Source monitor while it is
    /// open, else on the timeline.
    pub fn step(&mut self, frames: i64) {
        if let Some(view) = self.source {
            let at = (view.at + frames * self.project().doc.rate.frame()).clamp(0, self.source_last(view));
            return self.show_source_at(view, at);
        }
        let proj = self.project_mut();
        let to = proj.playhead + frames * proj.doc.rate.frame();
        proj.set_playhead(to);
        self.mark_dirty();
    }

    /// Stops playing and goes to the first frame, or the last when `end`: of the Source
    /// monitor's file while it is open, else of the timeline.
    pub fn go_to(&mut self, end: bool) {
        self.playing = false;
        if let Some(view) = self.source {
            let at = if end { self.source_last(view) } else { 0 };
            return self.show_source_at(view, at);
        }
        let proj = self.project_mut();
        let to = if end { proj.duration() - proj.frame() } else { 0 };
        proj.set_playhead(to);
        self.mark_dirty();
    }

    pub fn duration(&self) -> Ticks {
        self.project().duration()
    }

    pub fn canvas_size(&self) -> (u32, u32) {
        self.project().canvas_size()
    }

    pub fn to_timeline_spec(&self) -> TimelineSpec {
        self.project().to_timeline_spec()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kaleido_suite_media::fx::{Dip, DipColour};

    #[test]
    fn a_photo_opens_as_a_project_of_its_own_whose_canvas_is_its_crop() {
        let mut suite = SuiteState::new(PathBuf::new());
        suite.new_photo_project(PathBuf::from("Harbour.jpg"), (4000, 3000));
        let proj = suite.project();
        assert_eq!((proj.kind, proj.name.as_str(), proj.doc.video_clips().count()), (ProjectKind::Photo, "Harbour", 1));
        assert_eq!(FORMATS[proj.export.format].1, ExportFormat::Jpg);
        assert_eq!(proj.selected().map(|s| s.kind()), Some(TrackKind::Video));
        assert_eq!(suite.canvas_size(), (4000, 3000));
        let clip = suite.project().doc.video[0].clips[0].id;
        suite.project_mut().doc.video_clip_mut(clip).unwrap().correction.crop = [0.0, 0.0, 0.5, 1.0];
        assert_eq!(suite.canvas_size(), (2000, 3000), "the canvas follows the crop");
        let saved = suite.project().to_json();
        assert!(saved.contains("\"Photo\"") && saved.contains("\"crop\""));
    }

    #[test]
    fn the_library_treats_the_clips_it_is_given_and_keeps_presets() {
        let mut suite = SuiteState::new(PathBuf::new());
        let asset = suite.add_media(PathBuf::from("a.mp4"), Some(4.0), (1920, 1080), 30.0, true);
        suite.add_asset_to_timeline(asset, None);
        let clip = suite.project().doc.video[0].clips[0].id;
        let picked = [Selection::Video(clip)];
        assert_eq!(suite.treat(&Treatment::Blur, &picked).clips, 1);
        let treated = suite.treat(&Treatment::Plugin(PathBuf::from("glow.ofx")), &picked);
        assert_eq!(treated.filters, [(clip, PathBuf::from("glow.ofx"))], "a plugin effect is loaded onto the clip afterwards");
        assert_eq!(suite.treat(&Treatment::Motion(TextMotion::Rise), &picked).clips, 0, "a text motion is for text clips");
        suite.project_mut().select(Selection::Video(clip));
        assert_eq!(suite.save_preset().as_deref(), Some("a effects"));
        suite.project_mut().doc.video_clip_mut(clip).unwrap().effects = Effects::default();
        suite.treat(&Treatment::Preset(0), &picked);
        assert_eq!(suite.project().doc.video[0].clips[0].effects.blur, 3.0, "the preset gives back the blur");
    }
    use kaleido_suite_media::fx::Background;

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

    fn main_spans(st: &SuiteState) -> Vec<(u64, Ticks, Ticks)> {
        st.project().doc.video[0].clips.iter().map(|c| (c.asset_id, c.timeline_start, c.duration)).collect()
    }

    #[test]
    fn split_and_detach_audio_work_cleanly() {
        let mut st = state();
        let a = st.add_media(PathBuf::from("clip.mp4"), Some(10.0), (1920, 1080), 60.0, true);
        let c = st.add_asset_to_timeline(a, Some(0)).unwrap();
        assert_eq!(st.duration(), s(10.0));
        assert_eq!(st.project().doc.rate, Rate { num: 60, den: 1 });

        st.project_mut().set_playhead(s(4.0));
        st.project_mut().select(Selection::Video(c));
        assert!(st.split_at_playhead());
        let clips = &st.project().doc.video[0].clips;
        assert_eq!(clips.len(), 2);
        assert_eq!((clips[0].duration, clips[1].timeline_start, clips[1].source_start, clips[1].duration), (s(4.0), s(4.0), s(4.0), s(6.0)));
        assert_ne!(clips[0].id, clips[1].id);

        let first_id = clips[0].id;
        st.project_mut().select(Selection::Video(first_id));
        assert!(st.detach_audio());
        assert!(!st.project().doc.video[0].clips[0].audio_linked);
        assert_eq!(st.project().doc.audio[0].clips[0].duration, s(4.0));

        assert!(st.delete_selected(false));
        assert_eq!(st.project().doc.audio_clips().count(), 0);
    }

    #[test]
    fn a_sound_goes_onto_an_audio_track_with_room_for_it() {
        let mut st = state();
        let a = st.add_media(PathBuf::from("boom.mp3"), Some(3.5), (0, 0), 0.0, true);
        assert_eq!(st.project().doc.media[0].kind, MediaKind::Audio);
        let first = st.add_asset_to_timeline(a, Some(s(1.0))).unwrap();
        assert_eq!(st.project().doc.video_clips().count(), 0);
        let clip = &st.project().doc.audio[0].clips[0];
        assert_eq!((clip.id, clip.timeline_start, clip.duration), (first, s(1.0), s(3.5)));
        assert_eq!(st.project().selected(), Some(Selection::Audio(first)));

        let second = st.add_asset(a, 0, Some(s(2.0))).unwrap();
        assert_eq!(st.project().doc.audio.len(), 2);
        assert_eq!(st.project().doc.audio[1].clips[0].id, second);
    }

    #[test]
    fn the_main_track_stays_closed_up() {
        let mut st = state();
        let one = st.add_media(PathBuf::from("one.mp4"), Some(4.0), (1920, 1080), 30.0, true);
        let two = st.add_media(PathBuf::from("two.mp4"), Some(2.0), (1920, 1080), 30.0, true);
        st.add_asset_to_timeline(one, None);
        st.add_asset_to_timeline(two, Some(s(30.0)));
        assert_eq!(main_spans(&st), [(one, 0, s(4.0)), (two, s(4.0), s(2.0))]);
        st.add_asset_to_timeline(two, Some(0));
        assert_eq!(main_spans(&st), [(two, 0, s(2.0)), (one, s(2.0), s(4.0)), (two, s(6.0), s(2.0))]);

        let middle = st.project().doc.video[0].clips[1].id;
        st.project_mut().select(Selection::Video(middle));
        assert!(st.delete_selected(false));
        assert_eq!(main_spans(&st), [(two, 0, s(2.0)), (two, s(2.0), s(2.0))]);
    }

    #[test]
    fn an_overlay_goes_where_it_is_dropped_or_onto_a_track_of_its_own() {
        let mut st = state();
        let logo = st.add_media(PathBuf::from("logo.png"), None, (512, 512), 0.0, false);
        assert_eq!(st.add_track(TrackKind::Video).index, 1);
        st.add_asset(logo, 1, Some(s(3.0)));
        st.add_asset(logo, 1, Some(s(4.0)));
        let doc = &st.project().doc;
        assert_eq!(doc.video.len(), 3);
        assert_eq!((doc.video[1].clips[0].timeline_start, doc.video[2].clips[0].timeline_start), (s(3.0), s(4.0)));
        assert!(doc.video[0].clips.is_empty());

        let spec = st.to_timeline_spec();
        assert_eq!(spec.video_clips.iter().map(|c| c.timeline_start).collect::<Vec<_>>(), [3.0, 4.0]);
        st.project_mut().doc.video[2].hidden = true;
        assert_eq!(st.to_timeline_spec().video_clips.len(), 1);
    }

    #[test]
    fn every_sound_track_of_a_file_is_detached_and_heard() {
        let mut st = state();
        let clip = PathBuf::from("recording.mp4");
        let a = st.add_media(clip.clone(), Some(3.0), (1920, 1080), 30.0, true);
        let v = st.add_asset_to_timeline(a, Some(0)).unwrap();
        st.project_mut().learn_file(&clip, Some(s(3.0)), (1920, 1080), 30.0, 2);
        assert_eq!(st.to_timeline_spec().video_clips[0].audio_streams, 2);
        st.project_mut().select(Selection::Video(v));
        assert!(st.detach_audio());
        let doc = &st.project().doc;
        assert_eq!(doc.audio.iter().map(|t| t.clips.iter().map(|c| c.stream).collect::<Vec<_>>()).collect::<Vec<_>>(), [vec![0], vec![1]]);
        assert_eq!(st.project().selection.len(), 2);
        st.project_mut().doc.audio[1].volume = 0.5;
        assert_eq!(st.to_timeline_spec().audio_clips.iter().map(|c| (c.stream, c.volume)).collect::<Vec<_>>(), [(0, 1.0), (1, 0.5)]);
    }

    #[test]
    fn a_filmstrip_shows_the_picture_nearest_the_time_once_it_has_come_and_forgets_a_relinked_file() {
        assert_eq!(strip_plan(10.0), (0.25, 41));
        assert_eq!(strip_plan(100_000.0).1, STRIP_MOST);
        let image = eframe::egui::ColorImage::filled([STRIP_COLUMNS * 50, 2 * 25], eframe::egui::Color32::BLACK);
        let atlas = eframe::egui::Context::default().load_texture("strip", image, Default::default());
        let mut have = vec![false; 41];
        have[33] = true;
        let strip = Strip { every: 0.25, count: 41, cell: [50, 25], atlas, have };
        assert_eq!(strip.part(8.0), None, "picture 32 has not come yet");
        let part = strip.part(8.2).expect("picture 33, second row, second column");
        let texels = [part.min.x * 1600.0, part.min.y * 50.0, part.max.x * 1600.0, part.max.y * 50.0];
        assert!(texels.iter().zip([50.5, 25.5, 99.5, 49.5]).all(|(got, want)| (got - want).abs() < 0.01), "half a texel inside its cell: {texels:?}");
        let mut suite = SuiteState::new(PathBuf::new());
        let id = suite.add_media(PathBuf::from("a.mp4"), Some(10.0), (1920, 1080), 30.0, true);
        suite.strips.insert(PathBuf::from("a.mp4"), strip);
        suite.strips_asked.insert(PathBuf::from("a.mp4"));
        suite.relink(id, PathBuf::from("b.mp4"));
        assert!(suite.strips.is_empty() && suite.strips_asked.is_empty());
    }

    #[test]
    fn going_to_an_end_stops_playing_on_the_first_or_the_last_frame() {
        let mut st = state();
        let a = st.add_media(PathBuf::from("a.mp4"), Some(6.0), (1920, 1080), 30.0, true);
        st.add_asset_to_timeline(a, None);
        let frame = st.project().doc.rate.frame();
        st.project_mut().set_playhead(s(2.0));
        st.playing = true;
        st.go_to(true);
        assert_eq!((st.project().playhead, st.playing), (s(6.0) - frame, false));
        st.playing = true;
        st.go_to(false);
        assert_eq!((st.project().playhead, st.playing), (0, false));

        st.source = Some(SourceView { asset: a, at: s(1.0), mark_in: None, mark_out: None });
        st.go_to(true);
        st.step(-1);
        assert_eq!(st.source.map(|v| v.at), Some(s(6.0) - frame * 2), "the Source monitor's file, not the timeline");
        st.go_to(false);
        assert_eq!((st.source.map(|v| v.at), st.project().playhead), (Some(0), 0));
    }

    #[test]
    fn program_marks_set_the_part_that_plays_and_loops() {
        let mut st = state();
        let a = st.add_media(PathBuf::from("a.mp4"), Some(6.0), (1920, 1080), 30.0, true);
        st.add_asset_to_timeline(a, None);
        assert_eq!(play_range(&st.project().doc), (0, s(6.0)), "no marks, the whole timeline");
        st.project_mut().set_playhead(s(2.0));
        st.mark_program(false);
        st.project_mut().set_playhead(s(4.0));
        st.mark_program(true);
        assert_eq!(play_range(&st.project().doc), (s(2.0), s(4.0)));
        assert_eq!((looped(s(3.0), (s(2.0), s(4.0))), looped(s(4.0), (s(2.0), s(4.0)))), (None, Some(s(2.0))));

        st.mark_program(true);
        assert_eq!(st.project().doc.mark_out, None, "marking the same frame again takes the mark away");
        assert_eq!(play_range(&st.project().doc), (s(2.0), s(6.0)));
        st.project_mut().set_playhead(s(1.0));
        st.mark_program(true);
        assert_eq!((st.project().doc.mark_in, st.project().doc.mark_out), (None, Some(s(1.0))), "an Out before the In takes the In");
        st.project_mut().set_playhead(s(5.0));
        st.mark_program(false);
        assert_eq!((st.project().doc.mark_in, st.project().doc.mark_out), (Some(s(5.0)), None));
        st.project_mut().doc.mark_out = Some(s(9.0));
        assert_eq!(play_range(&st.project().doc), (s(5.0), s(6.0)), "an Out past the end plays to the end");
        st.project_mut().doc.mark_in = Some(s(7.0));
        assert_eq!(play_range(&st.project().doc), (0, s(6.0)), "nothing left between them plays it all");
    }

    #[test]
    fn the_marked_part_of_a_source_goes_onto_the_target_track() {
        let mut st = state();
        let a = st.add_media(PathBuf::from("a.mp4"), Some(6.0), (1920, 1080), 30.0, true);
        let song = st.add_media(PathBuf::from("song.wav"), Some(30.0), (0, 0), 0.0, true);
        st.add_asset_to_timeline(a, None);
        st.source = Some(SourceView { asset: a, at: 0, mark_in: Some(s(1.0)), mark_out: Some(s(3.0)) });
        st.project_mut().set_playhead(s(2.0));
        assert!(st.edit_from_source(true, false));
        let main: Vec<_> = st.project().doc.video[0].clips.iter().map(|c| (c.timeline_start, c.source_start, c.duration)).collect();
        assert_eq!(main, [(0, 0, s(2.0)), (s(2.0), s(1.0), s(2.0)), (s(4.0), s(2.0), s(4.0))]);

        st.source = Some(SourceView { asset: song, at: 0, mark_in: Some(s(10.0)), mark_out: None });
        st.project_mut().selection.clear();
        assert!(st.edit_from_source(false, true));
        let sound = &st.project().doc.audio[0].clips[0];
        assert_eq!((sound.timeline_start, sound.source_start, sound.duration), (0, s(10.0), s(20.0)), "appended to the empty A1, the rest of the song from its In");
        st.source = Some(SourceView { asset: song, at: 0, mark_in: Some(s(5.0)), mark_out: Some(s(5.0)) });
        assert!(!st.edit_from_source(true, false), "nothing is marked between an In and an Out at the same time");
    }

    #[test]
    fn proxies_are_made_once_and_drawn_only_in_the_preview() {
        let folder = scratch("proxies");
        std::fs::create_dir_all(&folder).unwrap();
        let mut st = state();
        let a = st.add_media(PathBuf::from("big.mp4"), Some(4.0), (3840, 2160), 30.0, true);
        st.add_asset_to_timeline(a, None);
        let jobs = st.queue_proxies(&folder, &[Codec::H264]);
        assert_eq!(jobs.len(), 1);
        assert_eq!((jobs[0].2.width, jobs[0].2.height, jobs[0].2.fps), (960, 540, 30));
        assert!(st.queue_proxies(&folder, &[Codec::H264]).is_empty(), "one is already on its way");

        let made = folder.join("big-proxy.mp4");
        std::fs::write(&made, b"made").unwrap();
        st.project_mut().doc.media[0].proxy = Some(made.clone());
        assert_eq!(st.project().preview_spec().video_clips[0].proxy, None, "off until asked for");
        st.project_mut().use_proxies = true;
        assert_eq!(st.project().preview_spec().video_clips[0].proxy, Some(made));
        assert_eq!(st.to_timeline_spec().video_clips[0].proxy, None, "exports use the file itself");
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn sequences_keep_their_own_timelines_and_undo_steps() {
        let mut st = state();
        let a = st.add_media(PathBuf::from("a.mp4"), Some(4.0), (1920, 1080), 30.0, true);
        st.add_asset_to_timeline(a, None);
        st.settle(false);
        let second = st.project_mut().new_sequence("Sequence 2".to_owned());
        assert!(st.project_mut().open_sequence(second));
        assert_eq!(st.project().doc.clip_count(), 0);
        assert_eq!(st.project().doc.media.len(), 1, "the media bin goes along");
        st.add_text_clip(TextPreset::Title);
        st.settle(false);
        assert!(st.project_mut().open_sequence(0));
        assert_eq!(st.project().doc.video_clips().count(), 1);
        assert!(st.undo(), "the first sequence's own undo steps come back with it");
        assert_eq!(st.project().doc.video_clips().count(), 0);
        assert_eq!(st.project().sequence_names().iter().map(|s| s.1.as_str()).collect::<Vec<_>>(), ["Sequence 1", "Sequence 2"]);
    }

    #[test]
    fn nested_clips_play_their_sequence_in_place() {
        let mut st = state();
        let a = st.add_media(PathBuf::from("a.mp4"), Some(4.0), (1920, 1080), 30.0, true);
        let b = st.add_media(PathBuf::from("b.mp4"), Some(2.0), (1920, 1080), 30.0, true);
        st.add_asset_to_timeline(a, None);
        st.add_asset_to_timeline(b, None);
        st.add_track(TrackKind::Video);
        st.add_asset(b, 1, Some(s(5.0)));
        st.add_asset(b, 1, Some(s(1.0)));
        let proj = st.project_mut();
        proj.selection = vec![Selection::Video(proj.doc.video[0].clips[1].id), Selection::Video(proj.doc.video[1].clips[1].id), Selection::Video(proj.doc.video[1].clips[0].id)];
        let nested = proj.nest_selection("Nested 1".to_owned()).unwrap();
        let main: Vec<_> = proj.doc.video[0].clips.iter().map(|c| (c.id, c.timeline_start, c.duration, c.sequence.is_some())).collect();
        assert_eq!(main.len(), 2, "the clip before the nest is not split");
        assert_eq!(main[1], (nested, s(4.0), s(3.0), true), "from the main clip's start at 4 s to the overlay's end at 7 s");
        assert_eq!(proj.doc.video[1].clips.len(), 1, "the overlay that ended before 4 s stays");
        let spec = proj.to_timeline_spec();
        let inner = spec.video_clips[1].nested.as_ref().unwrap();
        assert_eq!(inner.video_clips.iter().map(|c| (c.timeline_start, c.track)).collect::<Vec<_>>(), [(0.0, 1), (1.0, 2)]);
    }

    #[test]
    fn a_multicam_lines_its_angles_up_by_sound_and_cuts_between_them() {
        let mut st = state();
        let a = st.add_media(PathBuf::from("a.mp4"), Some(6.0), (1920, 1080), 30.0, true);
        let b = st.add_media(PathBuf::from("b.mp4"), Some(6.0), (1920, 1080), 30.0, true);
        st.add_asset_to_timeline(a, None);
        st.add_track(TrackKind::Video);
        st.add_asset(b, 1, Some(0));
        let clap = |at: usize| (0..600).map(|i| if i == at { 1.0 } else { 0.02 }).collect::<Vec<f32>>().into();
        st.waveforms.insert((PathBuf::from("a.mp4"), 0), clap(200));
        st.waveforms.insert((PathBuf::from("b.mp4"), 0), clap(150));
        let proj = st.project_mut();
        proj.selection = vec![Selection::Video(proj.doc.video[0].clips[0].id), Selection::Video(proj.doc.video[1].clips[0].id)];
        assert!(st.make_multicam());
        let proj = st.project();
        assert!(proj.doc.video[1].clips.is_empty());
        let multicam = &proj.doc.video[0].clips[0];
        assert_eq!((multicam.timeline_start, multicam.duration, multicam.angle), (0, s(6.0), Some(1)));
        assert_eq!(proj.angles(multicam.id), ["a.mp4", "b.mp4"]);
        let inner = proj.sequence_doc(multicam.sequence.unwrap()).unwrap();
        assert_eq!(inner.video[2].clips[0].timeline_start, s(0.5), "b heard the clap half a second sooner, so it starts half a second later");
        let shown = |st: &SuiteState, i: usize| st.to_timeline_spec().video_clips[i].nested.as_ref().unwrap().video_clips.iter().map(|c| c.track).collect::<Vec<_>>();
        assert_eq!(shown(&st, 0), [1]);

        st.project_mut().set_playhead(s(3.0));
        assert!(!st.switch_angle(3), "there is no third angle");
        assert!(st.switch_angle(2));
        let main: Vec<_> = st.project().doc.video[0].clips.iter().map(|c| (c.timeline_start, c.duration, c.angle)).collect();
        assert_eq!(main, [(0, s(3.0), Some(1)), (s(3.0), s(3.0), Some(2))]);
        assert_eq!((shown(&st, 0), shown(&st, 1)), (vec![1], vec![2]));
    }

    #[test]
    fn colour_nodes_reach_the_renderer_and_the_preview_can_show_a_mask() {
        let mut st = state();
        let a = st.add_media(PathBuf::from("a.mp4"), Some(4.0), (1920, 1080), 30.0, true);
        let b = st.add_media(PathBuf::from("b.mp4"), Some(4.0), (1920, 1080), 30.0, true);
        st.add_asset_to_timeline(a, None);
        st.add_asset_to_timeline(b, None);
        let second = st.project().doc.video[0].clips[1].id;
        st.project_mut().doc.video_clip_mut(second).unwrap().nodes = vec![kaleido_suite_media::fx::Node { window: Some(Default::default()), ..Default::default() }];
        st.project_mut().doc.video_clip_mut(second).unwrap().source_colour = SourceColour::VLog;
        let spec = st.to_timeline_spec();
        assert_eq!(spec.video_clips.iter().map(|c| c.source_colour).collect::<Vec<_>>(), [SourceColour::Rec709, SourceColour::VLog]);
        assert_eq!(spec.video_clips[1].nodes.len(), 1);
        assert_eq!(spec.video_clips[1].show_mask, None, "an export never shows a mask");
        let shown = st.project().preview_spec_showing(Some((second, 0)), None);
        assert_eq!(shown.video_clips.iter().map(|c| c.show_mask).collect::<Vec<_>>(), [None, Some(0)]);
        st.project_mut().doc.video_clip_mut(second).unwrap().keyer = Some(Default::default());
        let shown = st.project().preview_spec_showing(None, Some(second));
        assert_eq!(shown.video_clips.iter().map(|c| (c.keyer.is_some(), c.show_matte)).collect::<Vec<_>>(), [(false, false), (true, true)]);
        assert!(!st.to_timeline_spec().video_clips[1].show_matte);
    }

    #[test]
    fn tracking_asks_for_the_clip_s_span_and_puts_the_path_on_its_node() {
        let mut st = state();
        let a = st.add_media(PathBuf::from("a.mp4"), Some(4.0), (1920, 1080), 25.0, true);
        st.add_asset_to_timeline(a, None);
        let id = st.project().doc.video[0].clips[0].id;
        assert_eq!(st.track_request(id, 0), None, "no node, nothing to track");
        st.project_mut().doc.video_clip_mut(id).unwrap().nodes = vec![kaleido_suite_media::fx::Node { window: Some(Default::default()), ..Default::default() }];
        st.project_mut().set_playhead(s(1.0));
        let ask = st.track_request(id, 0).unwrap();
        assert_eq!((ask.start, ask.from, ask.fps, ask.file.clone()), (0.0, 1.0, 25.0, PathBuf::from("a.mp4")));
        assert!((ask.end - 4.0).abs() < 0.01);
        assert!(st.tracked(id, 0, vec![[0.0, 0.0, 0.0], [4.0, 0.1, 0.0]]));
        st.project_mut().doc.video_clip_mut(id).unwrap().retime = Retime::Flow;
        let spec = st.to_timeline_spec();
        assert_eq!((spec.video_clips[0].retime, spec.video_clips[0].fps), (Retime::Flow, 25.0));
        assert_eq!(st.to_timeline_spec().video_clips[0].nodes[0].tracked.len(), 2);
    }

    #[test]
    fn dropped_files_and_folders_give_the_media_in_them() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/drop-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("shoot")).unwrap();
        for name in ["shoot/b.MOV", "shoot/a.wav", "shoot/notes.txt", "cover.png", "readme.md"] {
            std::fs::write(dir.join(name), b"x").unwrap();
        }
        let found = crate::doc::media_in(&[dir.join("shoot"), dir.join("cover.png"), dir.join("readme.md"), dir.join("gone.mp4")]);
        assert_eq!(found, [dir.join("shoot/a.wav"), dir.join("shoot/b.MOV"), dir.join("cover.png")]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_plugin_window_s_changes_are_kept_in_its_slot() {
        struct Turned {
            gain: f64,
            closed: bool,
        }
        impl kaleido_suite_media::plugins::Effect for Turned {
            fn params(&self) -> Vec<kaleido_suite_media::plugins::Param> {
                vec![kaleido_suite_media::plugins::Param { id: 7, name: "Gain".to_owned(), min: 0.0, max: 2.0, value: self.gain }]
            }
            fn set(&mut self, _: u32, value: f64) {
                self.gain = value;
            }
            fn process(&mut self, _: &mut [[f32; 2]]) {}
            fn reset(&mut self) {}
            fn save_state(&mut self) -> Option<Vec<u8>> {
                Some(self.gain.to_le_bytes().to_vec())
            }
            fn editor_closed(&self) -> bool {
                self.closed
            }
        }
        let mut st = state();
        let path = PathBuf::from("comp.clap");
        let slot = kaleido_suite_media::plugins::PluginSlot { path: path.clone(), name: "Comp".to_owned(), params: vec![kaleido_suite_media::plugins::Param { id: 7, name: "Gain".to_owned(), min: 0.0, max: 2.0, value: 1.0 }], ..Default::default() };
        st.project_mut().doc.effects.push(slot);
        let sequence = st.project().sequence;
        st.editors.push(PluginEditor { project: 0, sequence, place: PluginTarget::Master, index: 0, path, effect: Box::new(Turned { gain: 1.5, closed: false }), checked: 0.0 });
        st.tend_editors(1.0);
        assert_eq!(st.project().doc.effects[0].params[0].value, 1.5, "a turned knob is read back");
        assert_eq!(st.editors.len(), 1);
        st.editors[0].effect = Box::new(Turned { gain: 0.5, closed: true });
        st.tend_editors(1.1);
        let kept = &st.project().doc.effects[0];
        assert_eq!((kept.params[0].value, kept.state.clone()), (0.5, Some(0.5f64.to_le_bytes().to_vec())), "closing keeps its state");
        assert!(st.editors.is_empty());
        assert!(st.open_editor(PluginTarget::Master, 5).is_err(), "no such effect");
    }

    #[test]
    fn captions_land_on_a_track_of_their_own_and_never_overlap() {
        let mut st = state();
        let before = st.project().doc.text.len();
        let lines = [Caption { start: 0.0, end: 2.4, text: "Hello there.".to_owned() }, Caption { start: 2.0, end: 3.0, text: "Hi.".to_owned() }, Caption { start: 5.0, end: 5.1, text: "Bye.".to_owned() }];
        assert_eq!(st.add_captions(&lines), 3);
        let track = &st.project().doc.text[before];
        let spans: Vec<(Ticks, Ticks, &str)> = track.clips.iter().map(|c| (c.timeline_start, c.timeline_start + c.duration, c.overlay.text.as_str())).collect();
        assert_eq!(spans, [(0, s(2.0), "Hello there."), (s(2.0), s(3.0), "Hi."), (s(5.0), s(5.5), "Bye.")], "each runs until the next, and at least half a second");
        assert!(track.clips.iter().all(|c| c.overlay.y > 0.8));
    }

    #[test]
    fn a_loaded_video_effect_lands_on_its_clip_and_reaches_the_renderer() {
        let mut st = state();
        let a = st.add_media(PathBuf::from("a.mp4"), Some(4.0), (1920, 1080), 25.0, true);
        st.add_asset_to_timeline(a, None);
        let id = st.project().doc.video[0].clips[0].id;
        assert!(st.add_filter(id, FilterSlot { name: "Glow".to_owned(), ..FilterSlot::default() }, None));
        assert!(!st.add_filter(9999, FilterSlot::default(), None), "a clip that is gone takes nothing");
        st.project_mut().doc.video_clip_mut(id).unwrap().filters[0].enabled = false;
        assert!(st.add_filter(id, FilterSlot { name: "Blur".to_owned(), ..FilterSlot::default() }, Some(0)));
        let clip = st.project().doc.video_clips().next().unwrap().clone();
        assert_eq!((clip.filters.len(), clip.filters[0].name.as_str(), clip.filters[0].enabled), (1, "Blur", false), "another effect of the same file takes its place, still off");
        assert_eq!(st.to_timeline_spec().video_clips[0].filters.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["Blur"]);
    }

    #[test]
    fn clips_go_through_their_track_s_plugins_then_their_bus_s() {
        let mut st = state();
        let song = st.add_media(PathBuf::from("song.wav"), Some(4.0), (0, 0), 0.0, true);
        st.add_asset_to_timeline(song, Some(0));
        st.add_track(TrackKind::Audio);
        st.add_asset(song, 1, Some(0));
        let slot = |name: &str| kaleido_suite_media::plugins::PluginSlot { name: name.to_owned(), ..Default::default() };
        let doc = &mut st.project_mut().doc;
        let bus = doc.add_bus("Music");
        doc.audio[0].bus = Some(bus);
        doc.audio[1].bus = Some(bus);
        doc.effects_mut(PluginTarget::Track(TrackRef { kind: TrackKind::Audio, index: 0 })).unwrap().push(slot("Comp"));
        doc.effects_mut(PluginTarget::Bus(bus)).unwrap().push(slot("Reverb"));
        let spec = st.to_timeline_spec();
        assert_eq!(spec.chains.iter().map(|c| (c.slots[0].name.as_str(), c.into)).collect::<Vec<_>>(), [("Comp", Some(1)), ("Reverb", None)]);
        assert_eq!(spec.audio_clips.iter().map(|c| c.route).collect::<Vec<_>>(), [Some(0), Some(1)], "A2 has none of its own, so it goes to its bus's");
        st.project_mut().doc.buses[0].effects[0].enabled = false;
        let spec = st.to_timeline_spec();
        assert_eq!((spec.chains.len(), spec.chains[0].into, spec.audio_clips[1].route), (1, None, None), "a bus with nothing on is passed by");
    }

    #[test]
    fn a_track_s_meter_reads_its_clip_s_waveform_through_its_levels() {
        let mut st = state();
        let song = st.add_media(PathBuf::from("song.wav"), Some(10.0), (0, 0), 0.0, true);
        st.add_asset_to_timeline(song, Some(0));
        st.waveforms.insert((PathBuf::from("song.wav"), 0), (0..1000).map(|i| if i == 150 { 0.8 } else { 0.1 }).collect::<Vec<f32>>().into());
        st.project_mut().set_playhead(s(1.5));
        let a1 = TrackRef { kind: TrackKind::Audio, index: 0 };
        assert!((st.level(a1) - 0.8).abs() < 1e-6);
        let doc = &mut st.project_mut().doc;
        let bus = doc.add_bus("Music");
        doc.audio[0].bus = Some(bus);
        doc.buses[0].volume = 0.5;
        assert!((st.level(a1) - 0.4).abs() < 1e-6);
        assert_eq!(st.to_timeline_spec().audio_clips[0].volume, 0.5, "the export hears the bus too");
    }

    #[test]
    fn the_program_meter_hears_the_loudest_track_through_the_master() {
        let mut st = state();
        let song = st.add_media(PathBuf::from("song.wav"), Some(10.0), (0, 0), 0.0, true);
        let clip = st.add_media(PathBuf::from("clip.mp4"), Some(10.0), (1920, 1080), 30.0, true);
        st.add_asset_to_timeline(song, Some(0));
        st.add_asset_to_timeline(clip, None);
        st.waveforms.insert((PathBuf::from("song.wav"), 0), vec![0.5; 1000].into());
        st.waveforms.insert((PathBuf::from("clip.mp4"), 0), vec![0.3; 1000].into());
        st.project_mut().set_playhead(s(1.0));
        let near = |level: [f32; 2], want: f32| level.iter().all(|l| (l - want).abs() < 1e-6);
        assert!(near(st.master_level(), 0.5), "the song is the loudest");
        st.project_mut().doc.audio[0].volume = 0.4;
        assert!(near(st.master_level(), 0.3), "turned down under the clip's sound");
        st.project_mut().doc.video[0].muted = true;
        assert!(near(st.master_level(), 0.2));
        st.project_mut().doc.master = 0.5;
        assert!(near(st.master_level(), 0.1));
        st.project_mut().doc.audio[0].muted = true;
        assert!(near(st.master_level(), 0.0));
    }

    #[test]
    fn the_source_meter_reads_its_file_where_it_is_shown() {
        let mut st = state();
        let song = st.add_media(PathBuf::from("song.wav"), Some(10.0), (0, 0), 0.0, true);
        st.waveforms.insert((PathBuf::from("song.wav"), 0), (0..1000).map(|i| if i == 250 { 0.9 } else { 0.1 }).collect::<Vec<f32>>().into());
        assert_eq!(st.source_level(), None);
        st.source = Some(SourceView { asset: song, at: s(2.5), mark_in: None, mark_out: None });
        assert_eq!(st.source_level(), Some([0.9; 2]));
    }

    #[test]
    fn a_held_frame_goes_between_the_two_pieces_of_its_clip() {
        let mut st = state();
        let a = st.add_media(PathBuf::from("clip.mp4"), Some(4.0), (1920, 1080), 30.0, true);
        st.add_asset_to_timeline(a, None);
        let dip = Dip { colour: DipColour::Black, secs: 1.0 };
        st.project_mut().doc.video[0].clips[0].effects.dip = Some(dip);
        st.project_mut().set_playhead(s(1.0));
        assert!(st.freeze_frame());
        let main = &st.project().doc.video[0].clips;
        assert_eq!(main.iter().map(|c| (c.timeline_start, c.source_start, c.duration, c.pace.rate)).collect::<Vec<_>>(), [(0, 0, s(1.0), 1.0), (s(1.0), s(1.0), s(2.0), 0.0), (s(3.0), s(1.0), s(3.0), 1.0)]);
        assert_eq!(main.iter().map(|c| c.effects.dip).collect::<Vec<_>>(), [None, None, Some(dip)]);
        assert_eq!(st.to_timeline_spec().video_clips[1].speed.rate, 0.0);
        assert!(!st.to_timeline_spec().video_clips[1].audio_linked);
    }

    #[test]
    fn a_muted_track_is_not_heard() {
        let mut st = state();
        let song = st.add_media(PathBuf::from("song.wav"), Some(3.0), (0, 0), 0.0, true);
        let clip = st.add_media(PathBuf::from("clip.mp4"), Some(3.0), (1920, 1080), 30.0, true);
        st.add_asset_to_timeline(song, Some(0));
        st.add_asset_to_timeline(clip, Some(0));
        st.project_mut().doc.audio[0].muted = true;
        st.project_mut().doc.video[0].muted = true;
        let spec = st.to_timeline_spec();
        assert!(spec.audio_clips.is_empty());
        assert!(spec.video_clips[0].muted);
    }

    #[test]
    fn each_text_preset_puts_its_text_at_its_own_height() {
        let mut st = state();
        let heights: Vec<f32> = TextPreset::ALL
            .into_iter()
            .map(|preset| {
                let id = st.add_text_clip(preset);
                st.project().doc.text_clips().find(|c| c.id == id).unwrap().overlay.y
            })
            .collect();
        assert_eq!(heights, [0.5, 0.82, 0.88]);
        let lower = st.project().doc.text_clips().find(|c| c.overlay.y == 0.82).unwrap();
        assert_eq!((lower.overlay.align, lower.overlay.x), (TextAlign::Left, 0.28));
    }

    #[test]
    fn several_clips_are_selected_and_deleted_at_once() {
        let mut st = state();
        let a = st.add_media(PathBuf::from("clip.mp4"), Some(3.0), (1920, 1080), 30.0, true);
        st.add_asset_to_timeline(a, None);
        st.add_text_clip(TextPreset::Title);
        st.add_text_clip(TextPreset::Title);
        assert_eq!(st.project().doc.text.len(), 2, "a second text at the same time goes onto a track of its own");
        let proj = st.project_mut();
        proj.select_all();
        assert_eq!(proj.selection.len(), 3);
        let first_text = Selection::Text(proj.doc.text[0].clips[0].id);
        proj.toggle_selected(first_text);
        assert!(!proj.is_selected(first_text));
        assert!(st.delete_selected(false));
        assert_eq!(st.project().doc.clip_count(), 1);
    }

    #[test]
    fn relinking_one_file_finds_its_missing_neighbours_too() {
        let folder = scratch("relink");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("a.mp4"), b"a").unwrap();
        std::fs::write(folder.join("b.mp4"), b"b").unwrap();
        let mut st = state();
        let a = st.add_media(PathBuf::from("Z:\\Gone\\a.mp4"), Some(3.0), (1920, 1080), 30.0, true);
        st.add_media(PathBuf::from("Z:\\Gone\\b.mp4"), Some(3.0), (1920, 1080), 30.0, true);
        st.missing.extend([PathBuf::from("Z:\\Gone\\a.mp4"), PathBuf::from("Z:\\Gone\\b.mp4")]);
        let found = st.relink(a, folder.join("a.mp4"));
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(found, [folder.join("a.mp4"), folder.join("b.mp4")]);
        assert_eq!(st.project().doc.media.iter().map(|m| m.path.clone()).collect::<Vec<_>>(), found);
        assert!(st.missing.is_empty());
    }

    #[test]
    fn the_canvas_shape_sets_the_export_size() {
        let mut st = state();
        let a = st.add_media(PathBuf::from("clip.mp4"), Some(4.0), (3840, 2160), 30.0, true);
        st.add_asset_to_timeline(a, None);
        assert_eq!(st.canvas_size(), (3840, 2160));
        assert_eq!(st.project().export.resolved_size(st.canvas_size()), (1920, 1080));
        st.project_mut().doc.canvas.aspect = Aspect::Tall;
        assert_eq!(st.canvas_size(), (2160, 3840));
        assert_eq!(st.project().export.resolved_size(st.canvas_size()), (1080, 1920));
        st.project_mut().doc.canvas.aspect = Aspect::Portrait;
        st.project_mut().export.resolution = 0;
        assert_eq!(st.project().export.resolved_size(st.canvas_size()), (2160, 2700));
        st.project_mut().doc.canvas.background = Background::Blur;
        assert_eq!(st.to_timeline_spec().background, Background::Blur);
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
        st.project_mut().doc.video[0].clips[0].volume = 0.5;
        let fp_half = st.project().audio_fingerprint();
        st.project_mut().doc.video[0].clips[0].muted = true;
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
            st.project_mut().doc.video[0].clips[0].duration = s(step as f64);
            st.mark_dirty();
            st.settle(true);
        }
        st.settle(false);
        assert_eq!(st.project().doc.video[0].clips[0].duration, s(5.0));

        assert!(st.undo());
        assert_eq!(st.project().doc.video[0].clips[0].duration, s(10.0));
        assert!(st.undo());
        assert_eq!(st.project().doc.video_clips().count(), 0);
        assert!(st.undo());
        assert!(st.project().doc.media.is_empty());
        assert!(!st.undo());

        assert!(st.redo() && st.redo() && st.redo());
        assert_eq!(st.project().doc.video[0].clips[0].duration, s(5.0));
        assert!(!st.redo());

        assert!(st.undo());
        st.add_text_clip(TextPreset::Title);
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
        assert!(st.project().selected().is_some());
        st.undo();
        assert_eq!(st.project().selected(), None);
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
        st.project_mut().select(Selection::Video(v));
        assert!(st.detach_audio());
        let song = st.add_media(PathBuf::from("song.wav"), None, (0, 0), 0.0, true);
        st.add_asset_to_timeline(song, Some(0));
        let proj = st.project_mut();
        proj.doc.audio[0].clips[0].duration = s(3.0);

        proj.learn_file(&clip, Some(s(20.0)), (3840, 2160), 25.0, 2);
        proj.learn_file(Path::new("song.wav"), Some(s(7.0)), (0, 0), 0.0, 1);
        assert_eq!(proj.doc.rate, Rate { num: 25, den: 1 });
        assert_eq!(proj.doc.video[0].clips[0].duration, s(20.0), "the video clip held the whole file");
        assert_eq!(proj.doc.audio_clips().map(|c| (c.duration, c.max_source_duration)).collect::<Vec<_>>(), [(s(3.0), s(20.0)), (s(7.0), s(7.0))]);
        assert_eq!(proj.doc.media[0].size, (3840, 2160));
    }

    #[test]
    fn a_project_is_saved_and_read_back_the_same() {
        let folder = scratch("projects");
        let mut st = state();
        assert!(!st.project_mut().save(&folder).unwrap(), "an empty project gets no file");
        let a = st.add_media(PathBuf::from("D:\\Ünïcode\\clip.mp4"), Some(12.5), (3840, 2160), 29.97, true);
        let c = st.add_asset_to_timeline(a, Some(0)).unwrap();
        st.project_mut().select(Selection::Video(c));
        st.project_mut().doc.video[0].clips[0].grade.exposure = 0.75;
        st.project_mut().doc.video[0].clips[0].effects.dip = Some(Dip { colour: DipColour::White, secs: 1.5 });
        (st.project_mut().doc.video[0].clips[0].effects.fade_in, st.project_mut().doc.video[0].clips[0].effects.fade_out) = (0.25, 0.75);
        st.project_mut().doc.video[0].clips[0].sound_fades = [0.5, 1.0];
        st.project_mut().doc.video[0].clips[0].duck = Duck::Medium;
        st.add_text_clip(TextPreset::Title);
        st.add_track(TrackKind::Audio);
        st.project_mut().doc.audio[1].muted = true;
        st.project_mut().doc.audio[1].locked = true;
        st.project_mut().export.rate_control = RateControl::Cbr;
        st.project_mut().name = "Trip".to_owned();
        (st.project_mut().doc.mark_in, st.project_mut().doc.mark_out) = (Some(s(0.5)), Some(s(2.0)));
        st.project_mut().new_sequence("Cuts".to_owned());
        assert!(st.project_mut().save(&folder).unwrap());
        st.project_mut().set_playhead(s(1.5));
        assert!(!st.project_mut().save(&folder).unwrap(), "only the playhead moved, nothing written");

        let file = st.project().file.clone().unwrap();
        let back = SuiteProject::load(&file, 9).unwrap();
        assert_eq!(back.doc, st.project().doc);
        assert_eq!((back.doc.mark_in, back.doc.mark_out), (Some(s(0.5)), Some(s(2.0))));
        assert_eq!(back.doc.audio.iter().map(|t| t.locked).collect::<Vec<_>>(), [false, true]);
        assert_eq!(back.doc.video[0].clips[0].effects.dip, Some(Dip { colour: DipColour::White, secs: 1.5 }));
        assert_eq!(back.doc.video[0].clips[0].sound_fades, [0.5, 1.0]);
        assert_eq!(back.doc.video[0].clips[0].duck, Duck::Medium);
        assert_eq!((back.name.as_str(), back.playhead, back.export.rate_control), ("Trip", 0, RateControl::Cbr));
        assert!(!back.can_undo());
        assert_eq!(back.sequence_names().iter().map(|s| s.1.as_str()).collect::<Vec<_>>(), ["Sequence 1", "Cuts"]);
        assert_eq!(saved_projects(&folder).iter().map(|p| (p.name.as_str(), p.clips)).collect::<Vec<_>>(), [("Trip", 2)]);
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1, "no temporary file is left");

        let broken = folder.join("broken.kproj");
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("\"den\": 1001"));
        std::fs::write(&broken, text.replace("\"den\": 1001", "\"den\": 0")).unwrap();
        assert!(Rate::STANDARD.contains(&SuiteProject::load(&broken, 1).unwrap().doc.rate));
        std::fs::remove_file(&broken).unwrap();

        let v32 = folder.join("v32.kproj");
        assert!(text.contains("\"locked\": true"));
        let unlocked: Vec<&str> = text.lines().filter(|line| !line.contains("\"locked\"")).collect();
        std::fs::write(&v32, unlocked.join("\n").replace("\"version\": 36", "\"version\": 32")).unwrap();
        let old = SuiteProject::load(&v32, 1).unwrap();
        assert!(old.doc.video.iter().all(|t| !t.locked) && old.doc.audio.iter().all(|t| !t.locked) && old.doc.text.iter().all(|t| !t.locked), "a version 32 file has no locked track");
        assert_eq!(old.doc.audio.len(), 2);
        std::fs::remove_file(&v32).unwrap();

        fn unsplit(value: &mut serde_json::Value) {
            match value {
                serde_json::Value::Object(fields) => {
                    fields.remove("sound_fades");
                    fields.remove("duck");
                    fields.values_mut().for_each(unsplit);
                }
                serde_json::Value::Array(items) => items.iter_mut().for_each(unsplit),
                _ => {}
            }
        }
        let v34 = folder.join("v34.kproj");
        let mut value: serde_json::Value = serde_json::from_str(&text).unwrap();
        unsplit(&mut value);
        value["version"] = 34.into();
        std::fs::write(&v34, value.to_string()).unwrap();
        let old = SuiteProject::load(&v34, 1).unwrap();
        let clips: Vec<&VideoClip> = old.doc.video_clips().chain(old.sequences.iter().flat_map(|s| s.doc.video_clips())).collect();
        assert!(!clips.is_empty() && clips.iter().all(|c| c.sound_fades == [c.effects.fade_in, c.effects.fade_out]), "a version 34 video's sound fades as its picture does");
        assert!(clips.iter().any(|c| c.sound_fades == [0.25, 0.75]));
        assert!(clips.iter().all(|c| c.duck == Duck::Off), "a clip saved before ducking does not duck");
        std::fs::remove_file(&v34).unwrap();

        let newer = folder.join("newer.kproj");
        std::fs::write(&newer, "{\"format\":\"kaleido-suite-project\",\"version\":99,\"project\":{}}").unwrap();
        assert!(matches!(SuiteProject::load(&newer, 1), Err(why) if why.contains("newer")));
        std::fs::write(&newer, "not json").unwrap();
        assert!(SuiteProject::load(&newer, 1).is_err());
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn one_clip_is_mixed_alone_where_it_is_or_at_its_own_loudness() {
        let mut st = state();
        let a = st.add_media(PathBuf::from("a.mp4"), Some(4.0), (1920, 1080), 25.0, true);
        let first = st.add_asset_to_timeline(a, Some(0)).unwrap();
        let second = st.add_asset_to_timeline(a, Some(s(6.0))).unwrap();
        st.project_mut().select(Selection::Video(first));
        st.project_mut().doc.video_clip_mut(first).unwrap().sound_fades = [0.5, 1.0];
        st.project_mut().doc.video_clip_mut(first).unwrap().duck = Duck::Strong;
        assert_eq!(st.project().spec_of_clip(Selection::Video(first), false).video_clips[0].duck, Duck::Strong);
        assert!(st.detach_audio());
        let sound = st.project().doc.separated_sound(first);
        assert_eq!(sound.len(), 1);
        assert_eq!(st.project().doc.audio_clips().map(|c| (c.fade_in, c.fade_out)).collect::<Vec<_>>(), [(0.5, 1.0)], "its sound keeps its fades");
        assert!(st.project().doc.audio_clips().all(|c| c.duck == Duck::Strong), "and how far it ducks");
        assert_eq!(st.project().to_timeline_spec().audio_clips[0].duck, Duck::Strong);
        assert!(st.project().doc.separated_sound(second).is_empty());
        let proj = st.project_mut();
        proj.doc.video[0].volume = 0.5;
        proj.doc.master = 0.8;
        proj.doc.video_clip_mut(second).unwrap().muted = true;

        let alone = st.project().spec_of_clip(Selection::Video(second), false);
        assert!(alone.audio_clips.is_empty() && alone.text_clips.is_empty());
        assert_eq!(alone.video_clips.len(), 1);
        let clip = &alone.video_clips[0];
        assert!(clip.timeline_start > 0.0, "it is not the first clip");
        assert_eq!(clip.timeline_start, secs(st.project().doc.video_clips().find(|c| c.id == second).unwrap().timeline_start), "it stays where it is on the timeline");
        assert!((clip.volume - 0.4).abs() < 1e-6 && clip.muted);
        let unity = st.project().spec_of_clip(Selection::Video(second), true);
        assert_eq!((unity.video_clips[0].volume, unity.video_clips[0].muted), (1.0, false));

        let heard = st.project().spec_of_clip(sound[0], false);
        assert!(heard.video_clips.is_empty());
        assert_eq!(heard.audio_clips.len(), 1);
        assert_eq!(heard.audio_clips[0].timeline_start, 0.0);
    }

    #[test]
    fn a_clip_is_brought_to_its_target_short_of_clipping_and_within_the_gain_range() {
        use kaleido_suite_media::loudness::Loudness;
        let db = |found: Loudness, target: f32| normalized_volume(found, target).map(|v| 20.0 * v.log10());
        assert!((db(Loudness { integrated: Some(-20.0), peak: -12.0 }, -14.0).unwrap() - 6.0).abs() < 1e-3, "a -20 LUFS clip goes up 6 dB to -14");
        assert!((db(Loudness { integrated: Some(-20.0), peak: -4.0 }, -14.0).unwrap() - 3.0).abs() < 1e-3, "its peak stops it at -1 dBFS");
        assert!((db(Loudness { integrated: Some(-12.0), peak: -6.0 }, -23.0).unwrap() + 11.0).abs() < 1e-3);
        assert!((db(Loudness { integrated: Some(-70.0), peak: -60.0 }, -14.0).unwrap() - GAIN_DB.1).abs() < 1e-3, "no more than the gain slider reaches");
        assert_eq!(normalized_volume(Loudness { integrated: None, peak: f32::NEG_INFINITY }, -14.0), None);
        assert_eq!(lufs_text(-14.0), "\u{2212}14 LUFS");

        let mut st = state();
        let a = st.add_media(PathBuf::from("a.mp4"), Some(4.0), (1920, 1080), 25.0, true);
        let clip = st.add_asset_to_timeline(a, Some(0)).unwrap();
        st.project_mut().doc.video_clip_mut(clip).unwrap().volume = 0.3;
        let spec = st.normalize_clip(Selection::Video(clip));
        assert_eq!(spec.video_clips[0].volume, 1.0, "it is measured at its own loudness");
        let fingerprint = spec.audio_fingerprint();
        assert_eq!(st.normalizing, Some((Selection::Video(clip), fingerprint)));
        let found = Loudness { integrated: Some(-20.0), peak: -12.0 };
        assert_eq!(st.normalized(fingerprint ^ 1, found), None, "the mix's measure is not the clip's");
        assert!(st.normalizing.is_some());
        assert_eq!(st.normalized(fingerprint, found).as_deref(), Some("Brought to \u{2212}14 LUFS (+6.0 dB)"));
        assert!(st.normalizing.is_none());
        let volume = |st: &SuiteState| st.project().doc.video_clips().find(|c| c.id == clip).unwrap().volume;
        assert!((volume(&st) - 10f32.powf(0.3)).abs() < 1e-4);
        assert_eq!(st.normalize_clip(Selection::Video(clip)).audio_fingerprint(), fingerprint, "its own volume does not change what is measured");
        assert_eq!(st.normalized(fingerprint, Loudness { integrated: None, peak: f32::NEG_INFINITY }).as_deref(), Some("The clip is silent"));
        assert!((volume(&st) - 10f32.powf(0.3)).abs() < 1e-4, "a silent clip keeps its volume");
        st.normalize_clip(Selection::Video(clip));
        st.project_mut().doc.video_clip_mut(clip).unwrap().sound_fades = [1.0, 0.0];
        assert!(st.normalized(fingerprint, found).is_some_and(|said| said.starts_with("The clip changed")));
        assert!((volume(&st) - 10f32.powf(0.3)).abs() < 1e-4, "a clip that changed meanwhile is left as it is");
    }

    #[test]
    fn a_version_1_project_opens_with_its_clips_on_tracks() {
        let folder = scratch("v1");
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("old.kproj");
        let v1 = r#"{"format":"kaleido-suite-project","version":1,"project":{"name":"Old","zoom":60.0,
            "export":{"bitrate_kbps_text":"16000","bitrate_preset":"Recommended","codec":0,"folder":"C:\\Downloads","format":0,"fps":2,"include_video":true,"name":"Old","rate_control":"vbr","resolution":3,"timeline_name":"Old","video_expanded":true},
            "doc":{"rate":{"num":30,"den":1},"next_id":5,"media":[],
            "video_clips":[{"id":2,"asset_id":1,"path":"C:\\a.mp4","name":"a.mp4","is_photo":false,"timeline_start":0,"source_start":0,"duration":705600000,"max_source_duration":705600000,"audio_linked":true,"volume":1.0,"muted":false,"grade":{},"effects":{}}],
            "audio_clips":[{"id":3,"path":"C:\\a.mp4","name":"a","timeline_start":0,"source_start":0,"duration":705600000,"max_source_duration":705600000,"volume":1.0,"muted":false,"fade_in":0.0,"fade_out":0.0},
                           {"id":4,"path":"C:\\a.mp4","name":"a","timeline_start":352800000,"source_start":0,"duration":705600000,"max_source_duration":705600000,"volume":1.0,"muted":false,"fade_in":0.0,"fade_out":0.0}],
            "text_clips":[]}}}"#;
        std::fs::write(&file, v1).unwrap();
        let mut project = SuiteProject::load(&file, 1).unwrap();
        assert_eq!(project.doc.video[0].clips[0].id, 2);
        assert_eq!(project.doc.audio.iter().map(|t| t.clips.len()).collect::<Vec<_>>(), [1, 1], "overlapping sounds get a track each");
        assert!(project.save(&folder).unwrap(), "it is written again in the new form");
        assert!(std::fs::read_to_string(&file).unwrap().contains("\"version\": 36"));
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn queued_exports_never_share_a_name() {
        let folder = scratch("queue");
        let mut st = state();
        st.project_mut().export.folder = folder.clone();
        st.project_mut().export.name = "Trip".to_owned();
        let codecs = [Codec::H264];
        let mut first = st.project().export.to_config(&codecs, (1920, 1080));
        let mut second = first.clone();
        st.queue_export(&mut first);
        st.queue_export(&mut second);
        assert_eq!((first.output_path, second.output_path), (folder.join("Trip.mp4"), folder.join("Trip (2).mp4")));
        st.jobs[0].state = JobState::Done;
        let mut third = st.project().export.to_config(&codecs, (1920, 1080));
        st.queue_export(&mut third);
        assert_eq!(third.output_path, folder.join("Trip.mp4"), "a finished export's name is free again unless its file is there");
        assert_eq!(st.jobs.iter().map(|j| j.id).collect::<Vec<_>>(), [1, 2, 3]);
    }

    #[test]
    fn a_preset_sets_the_export_and_is_recognised_again() {
        let mut st = state();
        let codecs = [Codec::H264];
        let export = &mut st.project_mut().export;
        export.apply(&PRESETS[1], &codecs);
        assert_eq!((export.codec, export.resolution), (0, 1), "no HEVC encoder here, so H.264 at 4K");
        assert_eq!(export.preset(&codecs, Aspect::Source), Some(1));
        export.apply(&PRESETS[2], &codecs);
        assert_eq!(export.preset(&codecs, Aspect::Tall), Some(2));
        assert_eq!(export.preset(&codecs, Aspect::Wide), Some(0), "on a wide picture the same settings are YouTube's");
        export.fps = 5;
        assert_ne!(export.preset(&codecs, Aspect::Tall), Some(2), "120 fps is not the vertical preset any more");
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
