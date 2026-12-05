//! What a project's edit is made of, with no window code: exact time, the media bin,
//! and the tracks of the timeline with the edits on them. Clips on a track never
//! overlap, and the main track (V1) is magnetic: its clips follow one another from
//! the start with no gaps.
use kaleido_suite_media::{
    composite::Graph,
    filters::FilterSlot,
    mix::{ChainSpec, Duck},
    plugins::PluginSlot,
    retime::Retime,
    correct::Correction,
    steady::Footage,
    fx::{Background, ColorGrade, Effects, Keyer, Node, SourceColour, TextOverlay, Tone, Transform, Window},
    motion::{Ease, Key, SpeedCurve, TransitionKind, source_offset, transform_at},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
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

/// The files among `dropped` that Suite can use, and those directly inside dropped
/// folders, in name order within each folder.
pub fn media_in(dropped: &[PathBuf]) -> Vec<PathBuf> {
    let usable = |p: &Path| p.is_file() && MediaKind::is_media(p);
    let mut found = Vec::new();
    for path in dropped {
        if path.is_dir() {
            let mut inside: Vec<PathBuf> = std::fs::read_dir(path).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| usable(p)).collect();
            inside.sort();
            found.extend(inside);
        } else if usable(path) {
            found.push(path.clone());
        }
    }
    found
}

impl MediaKind {
    /// Whether the file's extension is one Suite reads.
    pub fn is_media(path: &Path) -> bool {
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        matches!(
            ext.as_str(),
            "mp4" | "mov" | "mkv" | "avi" | "wmv" | "m4v" | "mts" | "m2ts" | "ts" | "mxf" | "webm" | "flv" | "mpg" | "mpeg" | "ogv" | "3gp" | "png" | "jpg" | "jpeg" | "bmp" | "gif" | "webp" | "wav" | "mp3" | "m4a" | "aac" | "flac" | "ogg" | "opus" | "aif" | "aiff" | "wma"
        )
    }

    pub fn from_path(path: &Path) -> Self {
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        match ext.as_str() {
            "png" | "jpg" | "jpeg" | "bmp" | "gif" | "webp" => MediaKind::Photo,
            "wav" | "mp3" | "m4a" | "aac" | "flac" | "ogg" | "opus" | "aif" | "aiff" | "wma" => MediaKind::Audio,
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
    /// How many sound tracks the file has (a Kaleido recording can hold the microphone
    /// and the desktop's sound apart).
    #[serde(default = "one")]
    pub audio_tracks: u32,
    /// Its beats, at times of the file, once they were looked for.
    #[serde(default)]
    pub beats: Vec<Ticks>,
    /// A lighter copy of a video for the preview to draw from, once one was made.
    #[serde(default)]
    pub proxy: Option<PathBuf>,
    /// The bin it is sorted into on the Media page.
    #[serde(default)]
    pub bin: Option<String>,
}

fn one() -> u32 {
    1
}

fn full() -> f32 {
    1.0
}

/// A video or photo clip on a video track.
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
    /// How long its sound fades in and out, in seconds, apart from its picture's fades.
    #[serde(default)]
    pub sound_fades: [f32; 2],
    /// How far its sound goes down while other clips' sound plays.
    #[serde(default)]
    pub duck: Duck,
    #[serde(default)]
    pub transform: Transform,
    /// The transform over time, in time order. Each keyframe is at a time of the source,
    /// so it stays with the picture when the clip is trimmed.
    #[serde(default)]
    pub keys: Vec<Keyframe>,
    /// How the clip before it on its track gives way to it.
    #[serde(default)]
    pub transition: Option<Transition>,
    #[serde(default)]
    pub pace: Pace,
    /// A look-up table file for its colour, mixed in at `lut_strength`.
    #[serde(default)]
    pub lut: Option<PathBuf>,
    #[serde(default = "full")]
    pub lut_strength: f32,
    /// The sequence of the project this clip plays, for a nested clip.
    #[serde(default)]
    pub sequence: Option<u64>,
    /// For a multicam clip, the one video track of its sequence it shows (its angle).
    #[serde(default)]
    pub angle: Option<usize>,
    /// The colour wheels and curves, after the look-up table.
    #[serde(default)]
    pub tone: Tone,
    /// The colour nodes after `tone`, each where its qualifier and window let it.
    #[serde(default)]
    pub nodes: Vec<Node>,
    /// How its file holds its colour, turned into Rec.709 before the grade.
    #[serde(default)]
    pub source_colour: SourceColour,
    /// What it leaves out so the tracks under it show.
    #[serde(default)]
    pub keyer: Option<Keyer>,
    /// The shape it shows inside (or outside) of.
    #[serde(default)]
    pub matte: Option<Window>,
    /// How it shows the moments between its file's frames when slowed down.
    #[serde(default)]
    pub retime: Retime,
    /// Video effects from plugins, run on its pictures before the grade.
    #[serde(default)]
    pub filters: Vec<FilterSlot>,
    /// Whether only the people in its pictures show, the background taken away.
    #[serde(default)]
    pub cutout: bool,
    /// Its compositing graph, whose output is its picture.
    #[serde(default)]
    pub graph: Option<Graph>,
    /// The photographer's corrections of its picture.
    #[serde(default)]
    pub correction: Correction,
    /// Its motion and light, once measured; how strongly to hold it still, from 0 to
    /// 1; and whether to even its light.
    #[serde(default)]
    pub footage: Option<Footage>,
    #[serde(default)]
    pub stabilise: f32,
    #[serde(default)]
    pub deflicker: bool,
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub struct Keyframe {
    pub at: Ticks,
    pub transform: Transform,
    #[serde(default)]
    pub ease: Ease,
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub struct Transition {
    pub kind: TransitionKind,
    pub len: Ticks,
}

impl VideoClip {
    /// The time of its source at timeline time `t`, held inside the clip.
    pub fn source_at(&self, t: Ticks) -> Ticks {
        self.source_start + self.pace.offset((t - self.timeline_start).clamp(0, (self.duration - 1).max(0)), self.duration)
    }

    pub fn motion_keys(&self) -> Vec<Key> {
        self.keys.iter().map(|k| Key { at: secs(k.at), transform: k.transform, ease: k.ease }).collect()
    }

    pub fn transform_at(&self, source: Ticks) -> Transform {
        transform_at(self.transform, &self.motion_keys(), secs(source))
    }

    /// Where the keyframe at `source` is, if there is one there.
    pub fn key_at(&self, source: Ticks) -> Option<usize> {
        self.keys.iter().position(|k| k.at == source)
    }

    /// Sets the transform: without keyframes, for the whole clip; with them, as a
    /// keyframe at `source`, added there if need be.
    pub fn set_transform_at(&mut self, source: Ticks, transform: Transform) {
        if self.keys.is_empty() {
            self.transform = transform;
            return;
        }
        self.add_key(source);
        if let Some(i) = self.key_at(source) {
            self.keys[i].transform = transform;
        }
    }

    /// Adds a keyframe at `source` holding the transform shown there.
    pub fn add_key(&mut self, source: Ticks) {
        if self.key_at(source).is_none() {
            let transform = self.transform_at(source);
            self.keys.push(Keyframe { at: source, transform, ease: Ease::default() });
            self.keys.sort_by_key(|k| k.at);
        }
    }

    /// Removes the keyframe at `source`. The last one to go leaves its transform for the
    /// whole clip.
    pub fn remove_key(&mut self, source: Ticks) {
        if let Some(i) = self.key_at(source) {
            let gone = self.keys.remove(i);
            if self.keys.is_empty() {
                self.transform = gone.transform;
            }
        }
    }
}

/// A sound clip on an audio track: an imported sound, or a video's detached sound.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct AudioClip {
    pub id: u64,
    pub path: PathBuf,
    /// Which sound track of the file it plays.
    #[serde(default)]
    pub stream: usize,
    pub name: String,
    pub timeline_start: Ticks,
    pub source_start: Ticks,
    pub duration: Ticks,
    pub max_source_duration: Ticks,
    pub volume: f32,
    pub muted: bool,
    pub fade_in: f32,
    pub fade_out: f32,
    /// How far its sound goes down while other clips' sound plays.
    #[serde(default)]
    pub duck: Duck,
    #[serde(default)]
    pub pace: Pace,
}

/// How fast a clip plays its source: `rate` times (zero holds one frame), backwards
/// when `reverse`, shaped by `curve`. Its length on the timeline is the part of the
/// source it plays over `rate`.
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Pace {
    pub rate: f32,
    pub reverse: bool,
    pub curve: Option<SpeedCurve>,
}

impl Default for Pace {
    fn default() -> Self {
        Self { rate: 1.0, reverse: false, curve: None }
    }
}

impl Pace {
    pub fn frozen(self) -> bool {
        self.rate <= 0.0
    }

    /// How much source `t` of timeline plays.
    pub fn scale(self, t: Ticks) -> Ticks {
        (t as f64 * self.rate as f64).round() as Ticks
    }

    /// How far into the source a clip `len` long is `local` into it.
    pub fn offset(self, local: Ticks, len: Ticks) -> Ticks {
        ticks(source_offset(secs(local), secs(len), self.rate, self.reverse, self.curve) as f64)
    }

    /// Where on a clip `len` long its source plays `at` (from the clip's source start),
    /// for a steady pace.
    pub fn local(self, at: Ticks, len: Ticks) -> Option<Ticks> {
        if self.frozen() || self.curve.is_some() {
            return None;
        }
        let forward = (at as f64 / self.rate as f64).round() as Ticks;
        Some(if self.reverse { len - forward } else { forward })
    }
}

/// Where a clip lands when dragged, as `dragged` says, for a clip that plays its source
/// at `pace`: a faster clip reaches the end of its source sooner, and a reversed one
/// is trimmed at the other end of it.
pub fn paced_drag(edge: Edge, from: Span, delta: Ticks, rate: Rate, source_len: Option<Ticks>, pace: Pace) -> Span {
    let Some(available) = source_len.filter(|_| !pace.frozen()) else { return dragged(edge, from, delta, rate, None) };
    if pace.rate == 1.0 && !pace.reverse {
        return dragged(edge, from, delta, rate, Some(available));
    }
    let on_timeline = |t: Ticks| (t as f64 / pace.rate as f64).round() as Ticks;
    let total = on_timeline(available);
    let mirror = |source: Ticks, len: Ticks| if pace.reverse { total - source - len } else { source };
    let to = dragged(edge, Span { source: mirror(on_timeline(from.source), from.len), ..from }, delta, rate, Some(total));
    Span { source: pace.scale(mirror(to.source, to.len)), ..to }
}

/// A text overlay clip on a text track.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct TextClip {
    pub id: u64,
    pub timeline_start: Ticks,
    pub duration: Ticks,
    pub overlay: TextOverlay,
}

/// The shape of the picture a timeline makes.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Aspect {
    /// The shape of the first video or photo.
    #[default]
    Source,
    Wide,
    Tall,
    Square,
    Portrait,
}

impl Aspect {
    pub const ALL: [Aspect; 5] = [Aspect::Source, Aspect::Wide, Aspect::Tall, Aspect::Square, Aspect::Portrait];

    pub fn name(self) -> &'static str {
        match self {
            Aspect::Source => "Source",
            Aspect::Wide => "16:9",
            Aspect::Tall => "9:16",
            Aspect::Square => "1:1",
            Aspect::Portrait => "4:5",
        }
    }

    /// The canvas for a timeline whose first picture is `source`: that size, or this
    /// shape with the source's short side.
    pub fn size(self, source: (u32, u32)) -> (u32, u32) {
        let short = source.0.min(source.1).max(2);
        let (w, h) = match self {
            Aspect::Source => return (source.0.max(2) & !1, source.1.max(2) & !1),
            Aspect::Wide => (short * 16 / 9, short),
            Aspect::Tall => (short, short * 16 / 9),
            Aspect::Square => (short, short),
            Aspect::Portrait => (short, short * 5 / 4),
        };
        (w & !1, h & !1)
    }
}

/// The picture a timeline makes: its shape, and what shows where no layer covers it.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Canvas {
    pub aspect: Aspect,
    pub background: Background,
}

/// Where a clip sits on the timeline and which part of its source it shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Span {
    pub start: Ticks,
    pub source: Ticks,
    pub len: Ticks,
}

impl Span {
    pub fn end(self) -> Ticks {
        self.start + self.len
    }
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

/// `t` as SMPTE timecode at `rate`: hours, minutes, seconds and frames, counted with
/// drop frames (`;` before the frames) at 29.97 and 59.94, so the clock keeps to real
/// time.
pub fn timecode(t: Ticks, rate: Rate) -> String {
    let frame = t.max(0) / rate.frame();
    let base = (rate.fps().round() as i64).max(1);
    let drop = rate.den == 1001 && (base == 30 || base == 60);
    let shown = if drop {
        let dropped = base / 15;
        let per_ten = base * 600 - dropped * 9;
        let per_minute = base * 60 - dropped;
        let (tens, rest) = (frame / per_ten, frame % per_ten);
        frame + dropped * 9 * tens + if rest > dropped { dropped * ((rest - dropped) / per_minute) } else { 0 }
    } else {
        frame
    };
    let (ff, ss, mm, hh) = (shown % base, shown / base % 60, shown / base / 60 % 60, shown / base / 3600);
    format!("{hh:02}:{mm:02}:{ss:02}{}{ff:02}", if drop { ';' } else { ':' })
}

/// The edge in `targets` nearest to `t`, if one is within `within`.
pub fn snap_near(t: Ticks, targets: &[Ticks], within: Ticks) -> Option<Ticks> {
    targets.iter().copied().filter(|target| (target - t).abs() <= within).min_by_key(|target| (target - t).abs())
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Selection {
    Video(u64),
    Audio(u64),
    Text(u64),
}

impl Selection {
    pub fn id(self) -> u64 {
        match self {
            Selection::Video(id) | Selection::Audio(id) | Selection::Text(id) => id,
        }
    }

    pub fn kind(self) -> TrackKind {
        match self {
            Selection::Video(_) => TrackKind::Video,
            Selection::Audio(_) => TrackKind::Audio,
            Selection::Text(_) => TrackKind::Text,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum TrackKind {
    Video,
    Audio,
    Text,
}

/// A track's place in the timeline: its kind and its number among the tracks of that
/// kind, from 0 (V1, A1, T1).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub struct TrackRef {
    pub kind: TrackKind,
    pub index: usize,
}

impl TrackRef {
    pub const MAIN: TrackRef = TrackRef { kind: TrackKind::Video, index: 0 };

    pub fn name(self) -> String {
        let letter = match self.kind {
            TrackKind::Video => 'V',
            TrackKind::Audio => 'A',
            TrackKind::Text => 'T',
        };
        format!("{letter}{}", self.index + 1)
    }
}

/// What every kind of clip has: where it sits and, for a video or a sound, which part
/// of its file it plays.
pub trait Clip: Clone {
    fn id(&self) -> u64;
    fn set_id(&mut self, id: u64);
    fn span(&self) -> Span;
    fn set_span(&mut self, span: Span);
    /// The length of the file it plays, for a clip that plays a part of one.
    fn source_len(&self) -> Option<Ticks>;

    fn pace(&self) -> Pace {
        Pace::default()
    }

    fn set_pace(&mut self, _pace: Pace) {}

    /// The clip with its first `by` cut off: it starts later and, when it plays a file,
    /// plays it from later.
    fn without_head(&self, by: Ticks) -> Self {
        let mut rest = self.clone();
        let (span, pace) = (self.span(), self.pace());
        let moves = self.source_len().is_some() && !pace.reverse;
        let source = if moves { span.source + pace.scale(by) } else { span.source };
        rest.set_span(Span { start: span.start + by, source, len: span.len - by });
        rest.set_pace(Pace { curve: None, ..pace });
        rest
    }

    /// Keeps the first `len` of the clip.
    fn keep_head(&mut self, len: Ticks) {
        let (span, pace) = (self.span(), self.pace());
        let source = if self.source_len().is_some() && pace.reverse { span.source + pace.scale(span.len - len) } else { span.source };
        self.set_span(Span { len, source, ..span });
        self.set_pace(Pace { curve: None, ..pace });
    }

    /// Forgets what tied the clip to the one before it, once it is a new piece cut off
    /// another clip.
    fn begins_anew(&mut self) {}

    /// Forgets what tied the clip's end to the one after it, once another clip is cut
    /// off its end.
    fn ends_anew(&mut self) {}
}

impl Clip for VideoClip {
    fn id(&self) -> u64 {
        self.id
    }

    fn set_id(&mut self, id: u64) {
        self.id = id;
    }

    fn span(&self) -> Span {
        Span { start: self.timeline_start, source: self.source_start, len: self.duration }
    }

    fn set_span(&mut self, span: Span) {
        (self.timeline_start, self.source_start, self.duration) = (span.start, span.source, span.len);
    }

    fn source_len(&self) -> Option<Ticks> {
        (!self.is_photo).then_some(self.max_source_duration)
    }

    fn pace(&self) -> Pace {
        self.pace
    }

    fn set_pace(&mut self, pace: Pace) {
        self.pace = pace;
    }

    fn begins_anew(&mut self) {
        self.transition = None;
    }

    fn ends_anew(&mut self) {
        self.effects.dip = None;
    }
}

impl Clip for AudioClip {
    fn id(&self) -> u64 {
        self.id
    }

    fn set_id(&mut self, id: u64) {
        self.id = id;
    }

    fn span(&self) -> Span {
        Span { start: self.timeline_start, source: self.source_start, len: self.duration }
    }

    fn set_span(&mut self, span: Span) {
        (self.timeline_start, self.source_start, self.duration) = (span.start, span.source, span.len);
    }

    fn source_len(&self) -> Option<Ticks> {
        Some(self.max_source_duration)
    }

    fn pace(&self) -> Pace {
        self.pace
    }

    fn set_pace(&mut self, pace: Pace) {
        self.pace = pace;
    }
}

impl Clip for TextClip {
    fn id(&self) -> u64 {
        self.id
    }

    fn set_id(&mut self, id: u64) {
        self.id = id;
    }

    fn span(&self) -> Span {
        Span { start: self.timeline_start, source: 0, len: self.duration }
    }

    fn set_span(&mut self, span: Span) {
        (self.timeline_start, self.duration) = (span.start, span.len);
    }

    fn source_len(&self) -> Option<Ticks> {
        None
    }
}

/// A row of the timeline. Its clips are kept in time order and never overlap.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Track<C> {
    pub id: u64,
    /// A hidden video or text track shows nothing.
    #[serde(default)]
    pub hidden: bool,
    /// A muted video or audio track plays no sound.
    #[serde(default)]
    pub muted: bool,
    /// How loud its clips' sound plays, on top of each clip's own volume.
    #[serde(default = "full")]
    pub volume: f32,
    /// The bus its sound goes to; none sends it straight to the master.
    #[serde(default)]
    pub bus: Option<u64>,
    /// The plugins its sound goes through before its bus.
    #[serde(default)]
    pub effects: Vec<PluginSlot>,
    /// A locked track's clips are not moved, cut, trimmed or removed, and nothing new is
    /// put on it.
    #[serde(default)]
    pub locked: bool,
    pub clips: Vec<C>,
}

impl<C: Clip> Track<C> {
    pub fn new(id: u64) -> Self {
        Self { id, hidden: false, muted: false, volume: 1.0, bus: None, effects: Vec::new(), locked: false, clips: Vec::new() }
    }

    pub fn end(&self) -> Ticks {
        self.clips.iter().map(|c| c.span().end()).max().unwrap_or(0)
    }

    pub fn get(&self, id: u64) -> Option<&C> {
        self.clips.iter().find(|c| c.id() == id)
    }

    pub fn get_mut(&mut self, id: u64) -> Option<&mut C> {
        self.clips.iter_mut().find(|c| c.id() == id)
    }

    fn sort(&mut self) {
        self.clips.sort_by_key(|c| c.span().start);
    }

    /// Whether `start..start + len` holds no clip but those in `except`.
    pub fn is_free(&self, start: Ticks, len: Ticks, except: &[u64]) -> bool {
        self.clips.iter().filter(|c| !except.contains(&c.id())).all(|c| c.span().end() <= start || c.span().start >= start + len)
    }

    /// Puts the clips one after another from the start, in their order.
    pub fn pack(&mut self) {
        self.sort();
        let mut at = 0;
        for clip in &mut self.clips {
            clip.set_span(Span { start: at, ..clip.span() });
            at += clip.span().len;
        }
    }

    /// Where a clip whose middle is at `t` goes among the others when the track is packed.
    fn packed_index(&self, t: Ticks, except: u64) -> usize {
        self.clips.iter().filter(|c| c.id() != except && c.span().start + c.span().len / 2 < t).count()
    }

    /// Puts `clip` into this packed track at the gap nearest to `t`.
    pub fn insert_packed(&mut self, clip: C, t: Ticks) {
        let at = self.packed_index(t, clip.id());
        self.clips.insert(at.min(self.clips.len()), clip);
        let order: Vec<u64> = self.clips.iter().map(Clip::id).collect();
        self.repack(&order);
    }

    /// Moves clip `id` of this packed track to where its middle, at `t`, falls.
    pub fn move_packed(&mut self, id: u64, t: Ticks) -> bool {
        let Some(from) = self.clips.iter().position(|c| c.id() == id) else { return false };
        let to = self.packed_index(t, id);
        if to == from {
            return false;
        }
        let clip = self.clips.remove(from);
        self.clips.insert(to, clip);
        let order: Vec<u64> = self.clips.iter().map(Clip::id).collect();
        self.repack(&order);
        true
    }

    fn repack(&mut self, order: &[u64]) {
        let mut at = 0;
        for id in order {
            if let Some(clip) = self.get_mut(*id) {
                clip.set_span(Span { start: at, ..clip.span() });
                at += clip.span().len;
            }
        }
        self.sort();
    }

    /// Makes room for clip `active` where it lies: the parts of other clips under it are
    /// cut away, split around it, or removed, and none shorter than `min_piece` is kept.
    pub fn overwrite(&mut self, active: u64, min_piece: Ticks, next_id: &mut u64) {
        let Some(over) = self.get(active).map(Clip::span) else { return };
        let mut kept = Vec::with_capacity(self.clips.len() + 1);
        for clip in std::mem::take(&mut self.clips) {
            let under = clip.span();
            if clip.id() == active || under.end() <= over.start || under.start >= over.end() {
                kept.push(clip);
                continue;
            }
            if under.start < over.start {
                let mut head = clip.clone();
                head.keep_head(over.start - under.start);
                head.ends_anew();
                if head.span().len >= min_piece {
                    kept.push(head);
                }
            }
            if under.end() > over.end() {
                let mut tail = clip.without_head(over.end() - under.start);
                tail.begins_anew();
                if under.start < over.start {
                    tail.set_id(*next_id);
                    *next_id += 1;
                }
                if tail.span().len >= min_piece {
                    kept.push(tail);
                }
            }
        }
        self.clips = kept;
        self.sort();
    }

    /// Removes the clips in `ids`. With `ripple`, the clips after each one move back by
    /// its length, so no gap is left.
    pub fn remove(&mut self, ids: &[u64], ripple: bool) -> bool {
        let mut gone: Vec<Span> = self.clips.iter().filter(|c| ids.contains(&c.id())).map(Clip::span).collect();
        if gone.is_empty() {
            return false;
        }
        self.clips.retain(|c| !ids.contains(&c.id()));
        if ripple {
            gone.sort_by_key(|span| std::cmp::Reverse(span.start));
            for span in gone {
                for clip in self.clips.iter_mut().filter(|c| c.span().start >= span.end()) {
                    clip.set_span(Span { start: clip.span().start - span.len, ..clip.span() });
                }
            }
        }
        true
    }

    /// Cuts clip `id` in two at `at`; the part after gets `new_id`.
    pub fn split(&mut self, id: u64, at: Ticks, new_id: u64) -> bool {
        let Some(idx) = self.clips.iter().position(|c| c.id() == id) else { return false };
        let span = self.clips[idx].span();
        let mut after = self.clips[idx].without_head(at - span.start);
        after.set_id(new_id);
        after.begins_anew();
        self.clips[idx].keep_head(at - span.start);
        self.clips[idx].ends_anew();
        self.clips.insert(idx + 1, after);
        true
    }

    /// Merges clip `id` with the clip right after it when the cut between them changes
    /// nothing: the same clip either side, its source running on across the cut, and no
    /// transition into the second. Returns the clip taken in.
    fn join(&mut self, id: u64) -> Option<C>
    where
        C: PartialEq,
    {
        let at = self.clips.iter().position(|c| c.id() == id)?;
        let (a, b) = (&self.clips[at], self.clips.get(at + 1)?);
        let (first, second, pace) = (a.span(), b.span(), a.pace());
        let bare = |clip: &C| {
            let mut clip = clip.clone();
            clip.set_id(id);
            clip.set_span(first);
            clip.begins_anew();
            clip.ends_anew();
            clip
        };
        let mut fresh = b.clone();
        fresh.begins_anew();
        let runs_on = match (a.source_len(), pace.reverse) {
            (None, _) => first.source == second.source,
            (Some(_), false) => first.source + pace.scale(first.len) == second.source,
            (Some(_), true) => second.source + pace.scale(second.len) == first.source,
        };
        if second.start != first.end() || pace.curve.is_some() || fresh != *b || bare(a) != bare(b) || !runs_on {
            return None;
        }
        let source = if a.source_len().is_some() && pace.reverse { second.source } else { first.source };
        let taken = self.clips.remove(at + 1);
        self.clips[at].set_span(Span { start: first.start, source, len: first.len + second.len });
        Some(taken)
    }
}

/// What a moved clip snaps to while snapping is on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct SnapTo {
    pub edges: bool,
    pub playhead: bool,
    pub markers: bool,
    pub beats: bool,
}

impl Default for SnapTo {
    fn default() -> Self {
        Self { edges: true, playhead: true, markers: true, beats: true }
    }
}

/// What an edit can change, and what undo goes back through: the frame rate, the media
/// bin and the tracks. Video tracks go from the main track (V1) up, each drawn over the
/// ones below it; text tracks are drawn over all of them.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Doc {
    pub rate: Rate,
    #[serde(default)]
    pub canvas: Canvas,
    pub next_id: u64,
    pub media: Vec<MediaAsset>,
    pub video: Vec<Track<VideoClip>>,
    pub audio: Vec<Track<AudioClip>>,
    pub text: Vec<Track<TextClip>>,
    /// Points marked on the timeline, in time order.
    #[serde(default)]
    pub markers: Vec<Ticks>,
    /// The groups tracks send their sound to, each with a level of its own.
    #[serde(default)]
    pub buses: Vec<Bus>,
    /// The level of the whole mix.
    #[serde(default = "full")]
    pub master: f32,
    /// The CLAP plugins the whole mix goes through, in order.
    #[serde(default)]
    pub effects: Vec<PluginSlot>,
    /// Whether the project is graded in ACES: clips brought into ACEScct and the
    /// picture shown through the ACES output transform for Rec.709.
    #[serde(default)]
    pub aces: bool,
    /// Where the program's part to play starts, if marked.
    #[serde(default)]
    pub mark_in: Option<Ticks>,
    /// Where the program's part to play ends, if marked.
    #[serde(default)]
    pub mark_out: Option<Ticks>,
}

/// A group of tracks mixed together: dialogue, music, effects.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Bus {
    pub id: u64,
    pub name: String,
    pub volume: f32,
    #[serde(default)]
    pub muted: bool,
    /// The plugins the sound of its tracks goes through, together.
    #[serde(default)]
    pub effects: Vec<PluginSlot>,
}

/// A place in the mix that can hold plugins.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum PluginTarget {
    Master,
    Track(TrackRef),
    Bus(u64),
}

impl Default for Doc {
    fn default() -> Self {
        Self { rate: Rate::default(), canvas: Canvas::default(), next_id: 4, media: Vec::new(), video: vec![Track::new(1)], audio: vec![Track::new(2)], text: vec![Track::new(3)], markers: Vec::new(), buses: Vec::new(), master: 1.0, effects: Vec::new(), aces: false, mark_in: None, mark_out: None }
    }
}

/// Runs `$body` with `$track` bound to each track of the doc, of every kind.
macro_rules! each_track {
    ($doc:expr, |$track:ident| $body:expr) => {{
        for $track in $doc.video.iter_mut() {
            $body;
        }
        for $track in $doc.audio.iter_mut() {
            $body;
        }
        for $track in $doc.text.iter_mut() {
            $body;
        }
    }};
}

impl Doc {
    pub fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    pub fn frame(&self) -> Ticks {
        self.rate.frame()
    }

    pub fn is_empty(&self) -> bool {
        self.media.is_empty() && self.clip_count() == 0
    }

    pub fn clip_count(&self) -> usize {
        self.video.iter().map(|t| t.clips.len()).sum::<usize>() + self.audio.iter().map(|t| t.clips.len()).sum::<usize>() + self.text.iter().map(|t| t.clips.len()).sum::<usize>()
    }

    pub fn tracks(&self, kind: TrackKind) -> usize {
        match kind {
            TrackKind::Video => self.video.len(),
            TrackKind::Audio => self.audio.len(),
            TrackKind::Text => self.text.len(),
        }
    }

    pub fn video_clips(&self) -> impl Iterator<Item = &VideoClip> {
        self.video.iter().flat_map(|t| &t.clips)
    }

    pub fn audio_clips(&self) -> impl Iterator<Item = &AudioClip> {
        self.audio.iter().flat_map(|t| &t.clips)
    }

    pub fn text_clips(&self) -> impl Iterator<Item = &TextClip> {
        self.text.iter().flat_map(|t| &t.clips)
    }

    pub fn video_clip_mut(&mut self, id: u64) -> Option<&mut VideoClip> {
        self.video.iter_mut().find_map(|t| t.get_mut(id))
    }

    pub fn audio_clip_mut(&mut self, id: u64) -> Option<&mut AudioClip> {
        self.audio.iter_mut().find_map(|t| t.get_mut(id))
    }

    pub fn text_clip_mut(&mut self, id: u64) -> Option<&mut TextClip> {
        self.text.iter_mut().find_map(|t| t.get_mut(id))
    }

    /// The track that holds clip `sel`.
    pub fn track_of(&self, sel: Selection) -> Option<TrackRef> {
        let id = sel.id();
        let index = match sel.kind() {
            TrackKind::Video => self.video.iter().position(|t| t.get(id).is_some()),
            TrackKind::Audio => self.audio.iter().position(|t| t.get(id).is_some()),
            TrackKind::Text => self.text.iter().position(|t| t.get(id).is_some()),
        }?;
        Some(TrackRef { kind: sel.kind(), index })
    }

    /// The audio clips holding video clip `id`'s separated sound: those of its file that
    /// start where it does.
    pub fn separated_sound(&self, id: u64) -> Vec<Selection> {
        let Some(video) = self.video_clips().find(|c| c.id == id) else { return Vec::new() };
        self.audio_clips().filter(|a| a.path == video.path && a.timeline_start == video.timeline_start).map(|a| Selection::Audio(a.id)).collect()
    }

    /// Whether track `at` is locked.
    pub fn track_locked(&self, at: TrackRef) -> bool {
        match at.kind {
            TrackKind::Video => self.video.get(at.index).is_some_and(|t| t.locked),
            TrackKind::Audio => self.audio.get(at.index).is_some_and(|t| t.locked),
            TrackKind::Text => self.text.get(at.index).is_some_and(|t| t.locked),
        }
    }

    /// Whether clip `sel` lies on a locked track.
    pub fn locked(&self, sel: Selection) -> bool {
        self.track_of(sel).is_some_and(|at| self.track_locked(at))
    }

    pub fn span_of(&self, sel: Selection) -> Option<Span> {
        let id = sel.id();
        match sel.kind() {
            TrackKind::Video => self.video.iter().find_map(|t| t.get(id)).map(Clip::span),
            TrackKind::Audio => self.audio.iter().find_map(|t| t.get(id)).map(Clip::span),
            TrackKind::Text => self.text.iter().find_map(|t| t.get(id)).map(Clip::span),
        }
    }

    pub fn pace_of(&self, sel: Selection) -> Pace {
        let id = sel.id();
        match sel.kind() {
            TrackKind::Video => self.video.iter().find_map(|t| t.get(id)).map_or_else(Pace::default, Clip::pace),
            TrackKind::Audio => self.audio.iter().find_map(|t| t.get(id)).map_or_else(Pace::default, Clip::pace),
            TrackKind::Text => Pace::default(),
        }
    }

    /// Plays clip `sel` at `pace`, keeping the part of its source it played at `from`
    /// (its length and pace when the change began): faster makes it shorter, slower
    /// longer. A held frame keeps its length.
    pub fn set_pace(&mut self, sel: Selection, from: (Ticks, Pace), pace: Pace) {
        let Some(span) = self.span_of(sel).filter(|_| !self.locked(sel)) else { return };
        let (was, old) = from;
        let len = if old.frozen() || pace.frozen() { span.len } else { self.rate.floor((was as f64 * old.rate as f64 / pace.rate as f64) as Ticks).max(self.frame()) };
        let id = sel.id();
        match sel.kind() {
            TrackKind::Video => self.video_clip_mut(id).map(|c| c.pace = pace),
            TrackKind::Audio => self.audio_clip_mut(id).map(|c| c.pace = pace),
            TrackKind::Text => None,
        };
        self.set_span(sel, Span { len, ..span });
        self.settle_clip(sel);
    }

    pub fn source_len_of(&self, sel: Selection) -> Option<Ticks> {
        let id = sel.id();
        match sel.kind() {
            TrackKind::Video => self.video.iter().find_map(|t| t.get(id)).and_then(Clip::source_len),
            TrackKind::Audio => self.audio.iter().find_map(|t| t.get(id)).and_then(Clip::source_len),
            TrackKind::Text => None,
        }
    }

    /// Puts clip `sel` at `span`, unless its track is locked.
    pub fn set_span(&mut self, sel: Selection, span: Span) {
        if self.locked(sel) {
            return;
        }
        let id = sel.id();
        match sel.kind() {
            TrackKind::Video => self.video_clip_mut(id).map(|c| c.set_span(span)),
            TrackKind::Audio => self.audio_clip_mut(id).map(|c| c.set_span(span)),
            TrackKind::Text => self.text_clip_mut(id).map(|c| c.set_span(span)),
        };
    }

    pub fn video_end(&self) -> Ticks {
        self.video.iter().map(Track::end).max().unwrap_or(0)
    }

    pub fn audio_end(&self) -> Ticks {
        self.audio.iter().map(Track::end).max().unwrap_or(0)
    }

    pub fn end(&self) -> Ticks {
        self.video_end().max(self.audio_end()).max(self.text.iter().map(Track::end).max().unwrap_or(0))
    }

    /// Where the beats of the file at `path` fall on the timeline, for a clip at `span`
    /// playing it at `pace`.
    pub fn beats_in(&self, path: &Path, span: Span, pace: Pace) -> Vec<Ticks> {
        let Some(asset) = self.media.iter().find(|m| m.path == path) else { return Vec::new() };
        asset.beats.iter().filter_map(|beat| Some(span.start + pace.local(beat - span.source, span.len)?)).filter(|t| *t >= span.start && *t <= span.end()).collect()
    }

    /// Where the beats of video clip `clip` fall on the timeline, while it plays its own
    /// sound.
    pub fn video_beats(&self, clip: &VideoClip) -> Vec<Ticks> {
        if clip.is_photo || !clip.audio_linked || clip.sequence.is_some() {
            return Vec::new();
        }
        self.beats_in(&clip.path, clip.span(), clip.pace)
    }

    /// The beats of every sound clip and of every video playing its own sound, but those
    /// of the clips in `except`, in no order.
    pub fn beats(&self, except: &[u64]) -> Vec<Ticks> {
        let sounds = self.audio_clips().filter(|c| !except.contains(&c.id)).flat_map(|c| self.beats_in(&c.path, c.span(), c.pace));
        sounds.chain(self.video_clips().filter(|c| !except.contains(&c.id)).flat_map(|c| self.video_beats(c))).collect()
    }

    /// Every `every`th of the beats on the timeline but those of the clips in `except`, in
    /// time order.
    pub fn beat_grid(&self, every: usize, except: &[u64]) -> Vec<Ticks> {
        let mut all = self.beats(except);
        all.sort_unstable();
        all.dedup();
        all.into_iter().step_by(every.max(1)).collect()
    }

    /// Lays `shots` on the beat grid of every `every`th beat. Two or more video clips
    /// (all the unlocked main track's when none is given) are walked in time order from
    /// the first one's start, each lasting to the first beat at least `min` after where
    /// it starts, or as far as its source goes, and laid end to end (the main track
    /// closing up as always, its clips between the given ones keeping their length and
    /// their place in its order). One video clip is cut at every beat inside it. Returns
    /// how many shots were laid. The beats of the shots being laid, which move, are left
    /// out of the grid.
    pub fn lay_on_beats(&mut self, shots: &[Selection], every: usize, min: Ticks) -> usize {
        let chosen: Vec<u64> = shots.iter().filter_map(|s| matches!(s, Selection::Video(_)).then_some(s.id())).collect();
        let ids = match chosen.len() {
            0 if self.video[0].locked => Vec::new(),
            0 => self.video[0].clips.iter().map(|c| c.id).collect(),
            _ => chosen,
        };
        let mut clips: Vec<VideoClip> = self.video_clips().filter(|c| ids.contains(&c.id) && !self.locked(Selection::Video(c.id))).cloned().collect();
        let cut_one = ids.len() == 1;
        let grid: Vec<Ticks> = self.beat_grid(every, if cut_one { &[] } else { &ids }).into_iter().map(|t| self.rate.snap(t)).collect();
        if grid.is_empty() || clips.is_empty() {
            return 0;
        }
        let frame = self.frame();
        if cut_one && let [clip] = &clips[..] {
            let span = clip.span();
            let cuts: Vec<Ticks> = grid.iter().copied().filter(|t| *t >= span.start + frame && *t <= span.end() - frame).collect();
            for at in cuts.iter().rev() {
                self.split(Selection::Video(clip.id), *at);
            }
            return if cuts.is_empty() { 0 } else { cuts.len() + 1 };
        }
        let laid: Vec<u64> = clips.iter().map(|c| c.id).collect();
        let main_order: Vec<u64> = self.video[0].clips.iter().map(|c| c.id).collect();
        if let (Some(first), Some(last)) = (main_order.iter().position(|id| laid.contains(id)), main_order.iter().rposition(|id| laid.contains(id))) {
            clips.extend(self.video[0].clips[first..=last].iter().filter(|c| !laid.contains(&c.id)).cloned());
        }
        clips.sort_by_key(|c| c.timeline_start);
        let mut at = clips[0].timeline_start;
        for clip in &clips {
            let span = clip.span();
            if !laid.contains(&clip.id) {
                at += span.len;
                continue;
            }
            let pace = clip.pace;
            let room = match clip.source_len().filter(|_| !pace.frozen()) {
                None => Ticks::MAX,
                Some(len) => {
                    let left = if pace.reverse { span.source + pace.scale(span.len) } else { len - span.source };
                    self.rate.floor((left as f64 / pace.rate as f64) as Ticks)
                }
            };
            let until = grid.iter().find(|t| **t >= at + min).map_or(span.len, |t| t - at);
            let len = until.min(room).max(frame);
            let source = if pace.reverse && clip.source_len().is_some() { (span.source + pace.scale(span.len) - pace.scale(len)).max(0) } else { span.source };
            self.set_span(Selection::Video(clip.id), Span { start: at, source, len });
            at += len;
        }
        let mut next = self.next_id;
        for (i, track) in self.video.iter_mut().enumerate() {
            if i == 0 {
                track.repack(&main_order);
            } else {
                track.sort();
                let held: Vec<u64> = laid.iter().copied().filter(|id| track.get(*id).is_some()).collect();
                for id in held {
                    track.overwrite(id, frame, &mut next);
                }
            }
        }
        self.next_id = next;
        laid.len()
    }

    /// Merges clip `sel` with the clip after it on its track when the cut between them
    /// changes nothing (as a split leaves it), unless its track is locked.
    pub fn join(&mut self, sel: Selection) -> bool {
        if self.locked(sel) {
            return false;
        }
        let id = sel.id();
        match sel.kind() {
            TrackKind::Video => self.video.iter_mut().find(|t| t.get(id).is_some()).and_then(|t| {
                let taken = t.join(id)?;
                t.get_mut(id)?.effects.dip = taken.effects.dip;
                Some(())
            }),
            TrackKind::Audio => self.audio.iter_mut().find(|t| t.get(id).is_some()).and_then(|t| t.join(id).map(drop)),
            TrackKind::Text => self.text.iter_mut().find(|t| t.get(id).is_some()).and_then(|t| t.join(id).map(drop)),
        }
        .is_some()
    }

    /// How much a track sending to `bus` is turned up or down by its bus and the master:
    /// silent when the bus is muted.
    pub fn routed_gain(&self, bus: Option<u64>) -> f32 {
        let through = bus.and_then(|id| self.buses.iter().find(|b| b.id == id)).map_or(1.0, |b| if b.muted { 0.0 } else { b.volume });
        through * self.master
    }

    /// Adds a bus called `name` and returns its id.
    pub fn add_bus(&mut self, name: &str) -> u64 {
        let id = self.alloc_id();
        self.buses.push(Bus { id, name: name.to_owned(), volume: 1.0, muted: false, effects: Vec::new() });
        id
    }

    /// The plugins at `place`, when it is there.
    pub fn effects_mut(&mut self, place: PluginTarget) -> Option<&mut Vec<PluginSlot>> {
        match place {
            PluginTarget::Master => Some(&mut self.effects),
            PluginTarget::Track(TrackRef { kind: TrackKind::Video, index }) => self.video.get_mut(index).map(|t| &mut t.effects),
            PluginTarget::Track(TrackRef { kind: TrackKind::Audio, index }) => self.audio.get_mut(index).map(|t| &mut t.effects),
            PluginTarget::Track(_) => None,
            PluginTarget::Bus(id) => self.buses.iter_mut().find(|b| b.id == id).map(|b| &mut b.effects),
        }
    }

    /// The chains of plugins of its tracks (video tracks' sound, then audio tracks) and
    /// then of its buses, as the mix runs them, with the chain each track's clips go
    /// through first, by kind and index.
    pub fn chains(&self) -> (Vec<ChainSpec>, HashMap<(TrackKind, usize), u16>) {
        let live = |slots: &[PluginSlot]| slots.iter().any(|s| s.enabled);
        let buses: Vec<&Bus> = self.buses.iter().filter(|b| live(&b.effects)).collect();
        let tracks: Vec<(TrackKind, usize, &Vec<PluginSlot>, Option<u64>)> = self
            .video
            .iter()
            .enumerate()
            .map(|(i, t)| (TrackKind::Video, i, &t.effects, t.bus))
            .chain(self.audio.iter().enumerate().map(|(i, t)| (TrackKind::Audio, i, &t.effects, t.bus)))
            .collect();
        let with_chain: Vec<_> = tracks.iter().filter(|t| live(t.2)).collect();
        let bus_chain = |bus: Option<u64>| bus.and_then(|id| buses.iter().position(|b| b.id == id)).map(|i| (with_chain.len() + i) as u16);
        let mut chains: Vec<ChainSpec> = with_chain.iter().map(|t| ChainSpec { slots: t.2.clone(), into: bus_chain(t.3) }).collect();
        chains.extend(buses.iter().map(|b| ChainSpec { slots: b.effects.clone(), into: None }));
        let routes = tracks
            .iter()
            .filter_map(|t| {
                let own = with_chain.iter().position(|w| w.0 == t.0 && w.1 == t.1).map(|i| i as u16);
                Some(((t.0, t.1), own.or_else(|| bus_chain(t.3))?))
            })
            .collect();
        (chains, routes)
    }

    /// Removes bus `id`; its tracks go straight to the master.
    pub fn remove_bus(&mut self, id: u64) {
        self.buses.retain(|b| b.id != id);
        self.video.iter_mut().filter(|t| t.bus == Some(id)).for_each(|t| t.bus = None);
        self.audio.iter_mut().filter(|t| t.bus == Some(id)).for_each(|t| t.bus = None);
    }

    /// Adds a marker at `t`, or removes the one there.
    pub fn toggle_marker(&mut self, t: Ticks) {
        match self.markers.binary_search(&t) {
            Ok(at) => drop(self.markers.remove(at)),
            Err(at) => self.markers.insert(at, t),
        }
    }

    /// The nearest clip edge or marker before (`forward` false) or after `t`.
    pub fn next_edit(&self, t: Ticks, forward: bool) -> Option<Ticks> {
        let edits = self.edges(&[]).into_iter().chain([self.end()]);
        if forward { edits.filter(|e| *e > t).min() } else { edits.filter(|e| *e < t).max() }
    }

    /// Moves the cut between clip `left` and the clip that follows it on its track by
    /// `delta`: one grows as the other shrinks, both within their sources.
    pub fn roll(&mut self, left: Selection, from: (Span, Span), right: Selection, delta: Ticks) {
        let (a, b) = from;
        let (len_a, len_b) = (self.source_len_of(left), self.source_len_of(right));
        let (pace_a, pace_b) = (self.pace_of(left), self.pace_of(right));
        let mut delta = paced_drag(Edge::Right, a, delta, self.rate, len_a, pace_a).end() - a.end();
        delta = paced_drag(Edge::Left, b, delta, self.rate, len_b, pace_b).start - b.start;
        let new_a = paced_drag(Edge::Right, a, delta, self.rate, len_a, pace_a);
        let new_b = paced_drag(Edge::Left, b, delta, self.rate, len_b, pace_b);
        if new_a.end() == new_b.start {
            self.set_span(left, new_a);
            self.set_span(right, new_b);
        }
    }

    /// Shows another part of clip `sel`'s source in the same place: dragging right shows
    /// what came earlier.
    pub fn slip(&mut self, sel: Selection, from: Span, delta: Ticks) {
        let (Some(available), pace) = (self.source_len_of(sel), self.pace_of(sel)) else { return };
        if pace.frozen() {
            return;
        }
        let shift = pace.scale(self.rate.snap(delta)) * if pace.reverse { -1 } else { 1 };
        let source = (from.source - shift).clamp(0, (available - pace.scale(from.len)).max(0));
        self.set_span(sel, Span { source, ..from });
    }

    /// Moves clip `sel` between its neighbours: the clip before it grows or shrinks to
    /// meet it, the clip after it the other way, so nothing else moves.
    pub fn slide(&mut self, sel: Selection, from: (Option<(Selection, Span)>, Span, Option<(Selection, Span)>), delta: Ticks) {
        let (before, span, after) = from;
        let mut delta = self.rate.snap(delta);
        if let Some((prev, p)) = before {
            delta = paced_drag(Edge::Right, p, delta, self.rate, self.source_len_of(prev), self.pace_of(prev)).end() - p.end();
        } else {
            delta = delta.max(-span.start);
        }
        if let Some((next, n)) = after {
            delta = paced_drag(Edge::Left, n, delta, self.rate, self.source_len_of(next), self.pace_of(next)).start - n.start;
        }
        if let Some((prev, p)) = before {
            self.set_span(prev, paced_drag(Edge::Right, p, delta, self.rate, self.source_len_of(prev), self.pace_of(prev)));
        }
        if let Some((next, n)) = after {
            self.set_span(next, paced_drag(Edge::Left, n, delta, self.rate, self.source_len_of(next), self.pace_of(next)));
        }
        self.set_span(sel, Span { start: span.start + delta, ..span });
    }

    /// Puts a video `clip` on video track `index` at `t`: with `insert`, everything on the
    /// track from `t` on moves later to make room (a clip across `t` is split); without,
    /// it takes the place of what is under it. On the main track the clips close up as
    /// always. A locked track is passed over for the next free one.
    pub fn place_video(&mut self, index: usize, mut clip: VideoClip, t: Ticks, insert: bool) {
        let mut index = index.min(self.video.len() - 1);
        if self.video[index].locked {
            index = self.free_track(TrackKind::Video, index, t, clip.duration);
        }
        let (min, new_id, id) = (self.frame(), self.next_id, clip.id);
        let len = clip.duration;
        let track = &mut self.video[index];
        if insert {
            if let Some(under) = track.clips.iter().find(|c| c.timeline_start < t && c.timeline_start + c.duration > t).map(|c| c.id) {
                track.split(under, t, new_id);
                self.next_id += 1;
            }
            let track = &mut self.video[index];
            if index == 0 {
                track.insert_packed(clip, t);
            } else {
                track.clips.iter_mut().filter(|c| c.timeline_start >= t).for_each(|c| c.timeline_start += len);
                clip.timeline_start = t;
                track.clips.push(clip);
                track.clips.sort_by_key(|c| c.timeline_start);
            }
        } else {
            clip.timeline_start = t;
            track.clips.push(clip);
            let mut next = self.next_id;
            self.video[index].overwrite(id, min, &mut next);
            self.next_id = next;
            if index == 0 {
                self.video[0].pack();
            }
        }
    }

    /// Puts an audio `clip` on audio track `index` at `t`, inserting or overwriting as
    /// `place_video` does.
    pub fn place_audio(&mut self, index: usize, mut clip: AudioClip, t: Ticks, insert: bool) {
        let mut index = index.min(self.audio.len() - 1);
        if self.audio[index].locked {
            index = self.free_track(TrackKind::Audio, index, t, clip.duration);
        }
        let (min, new_id, id, len) = (self.frame(), self.next_id, clip.id, clip.duration);
        let track = &mut self.audio[index];
        if insert {
            if let Some(under) = track.clips.iter().find(|c| c.timeline_start < t && c.timeline_start + c.duration > t).map(|c| c.id) {
                track.split(under, t, new_id);
                self.next_id += 1;
            }
            let track = &mut self.audio[index];
            track.clips.iter_mut().filter(|c| c.timeline_start >= t).for_each(|c| c.timeline_start += len);
        }
        clip.timeline_start = t;
        let track = &mut self.audio[index];
        track.clips.push(clip);
        let mut next = self.next_id;
        self.audio[index].overwrite(id, min, &mut next);
        self.next_id = next;
    }

    /// The clips that touch clip `sel` on its track, before and after it.
    pub fn neighbours(&self, sel: Selection) -> (Option<(Selection, Span)>, Option<(Selection, Span)>) {
        let Some(span) = self.span_of(sel) else { return (None, None) };
        let Some(at) = self.track_of(sel) else { return (None, None) };
        let spans: Vec<(Selection, Span)> = match at.kind {
            TrackKind::Video => self.video[at.index].clips.iter().map(|c| (Selection::Video(c.id), c.span())).collect(),
            TrackKind::Audio => self.audio[at.index].clips.iter().map(|c| (Selection::Audio(c.id), c.span())).collect(),
            TrackKind::Text => self.text[at.index].clips.iter().map(|c| (Selection::Text(c.id), c.span())).collect(),
        };
        let before = spans.iter().find(|(s, other)| *s != sel && other.end() == span.start).copied();
        let after = spans.iter().find(|(s, other)| *s != sel && other.start == span.end()).copied();
        (before, after)
    }

    /// Every clip's start and end, every beat and every marker, but those of the clips in
    /// `except`, for snapping.
    pub fn edges(&self, except: &[u64]) -> Vec<Ticks> {
        self.edges_with(except, SnapTo::default())
    }

    /// `edges`, keeping only the kinds `to` asks for. The playhead is not the doc's, so
    /// the caller adds it.
    pub fn edges_with(&self, except: &[u64], to: SnapTo) -> Vec<Ticks> {
        let mut edges = Vec::new();
        if to.markers {
            edges.extend(&self.markers);
        }
        if to.edges {
            edges.push(0);
            let mut add = |id: u64, span: Span| {
                if !except.contains(&id) {
                    edges.extend([span.start, span.end()]);
                }
            };
            self.video_clips().for_each(|c| add(c.id, c.span()));
            self.audio_clips().for_each(|c| add(c.id, c.span()));
            self.text_clips().for_each(|c| add(c.id, c.span()));
        }
        if to.beats {
            edges.extend(self.beats(except));
        }
        edges
    }

    /// Adds an empty track of `kind`: a video or text track above the others of its
    /// kind, an audio track below them.
    pub fn add_track(&mut self, kind: TrackKind) -> TrackRef {
        let id = self.alloc_id();
        let index = match kind {
            TrackKind::Video => {
                self.video.push(Track::new(id));
                self.video.len() - 1
            }
            TrackKind::Audio => {
                self.audio.push(Track::new(id));
                self.audio.len() - 1
            }
            TrackKind::Text => {
                self.text.push(Track::new(id));
                self.text.len() - 1
            }
        };
        TrackRef { kind, index }
    }

    /// Removes an empty track. The main track and the last track of a kind stay.
    pub fn remove_track(&mut self, at: TrackRef) -> bool {
        let empty = match at.kind {
            TrackKind::Video => self.video.get(at.index).map(|t| t.clips.is_empty()),
            TrackKind::Audio => self.audio.get(at.index).map(|t| t.clips.is_empty()),
            TrackKind::Text => self.text.get(at.index).map(|t| t.clips.is_empty()),
        };
        if empty != Some(true) || self.tracks(at.kind) == 1 || at == TrackRef::MAIN {
            return false;
        }
        match at.kind {
            TrackKind::Video => drop(self.video.remove(at.index)),
            TrackKind::Audio => drop(self.audio.remove(at.index)),
            TrackKind::Text => drop(self.text.remove(at.index)),
        }
        true
    }

    /// The first unlocked track of `kind`, from `from` on, where `start..start + len` is
    /// free, added when there is none.
    pub fn free_track(&mut self, kind: TrackKind, from: usize, start: Ticks, len: Ticks) -> usize {
        let free = match kind {
            TrackKind::Video => (from.max(1)..self.video.len()).find(|&i| !self.video[i].locked && self.video[i].is_free(start, len, &[])),
            TrackKind::Audio => (from..self.audio.len()).find(|&i| !self.audio[i].locked && self.audio[i].is_free(start, len, &[])),
            TrackKind::Text => (from..self.text.len()).find(|&i| !self.text[i].locked && self.text[i].is_free(start, len, &[])),
        };
        free.unwrap_or_else(|| self.add_track(kind).index)
    }

    /// Moves clip `sel` to track `to` of its kind, keeping where it is in time; neither
    /// track may be locked.
    pub fn move_to_track(&mut self, sel: Selection, to: usize) -> bool {
        let Some(from) = self.track_of(sel) else { return false };
        if from.index == to || to >= self.tracks(sel.kind()) || self.track_locked(from) || self.track_locked(TrackRef { kind: sel.kind(), index: to }) {
            return false;
        }
        let id = sel.id();
        match sel.kind() {
            TrackKind::Video => {
                let Some(clip) = self.video[from.index].get(id).cloned() else { return false };
                self.video[from.index].remove(&[id], false);
                if to == 0 {
                    let middle = clip.span().start + clip.span().len / 2;
                    self.video[0].insert_packed(clip, middle);
                } else {
                    self.video[to].clips.push(clip);
                    self.video[to].sort();
                }
                if from.index == 0 {
                    self.video[0].pack();
                }
            }
            TrackKind::Audio => {
                let Some(clip) = self.audio[from.index].get(id).cloned() else { return false };
                self.audio[from.index].remove(&[id], false);
                self.audio[to].clips.push(clip);
                self.audio[to].sort();
            }
            TrackKind::Text => {
                let Some(clip) = self.text[from.index].get(id).cloned() else { return false };
                self.text[from.index].remove(&[id], false);
                self.text[to].clips.push(clip);
                self.text[to].sort();
            }
        }
        true
    }

    /// Settles clip `sel` where an edit left it: the main track closes up around it, any
    /// other track makes room for it by overwriting what is under it.
    pub fn settle_clip(&mut self, sel: Selection) {
        let Some(at) = self.track_of(sel).filter(|at| !self.track_locked(*at)) else { return };
        let (min, mut next) = (self.frame(), self.next_id);
        match at.kind {
            TrackKind::Video if at.index == 0 => self.video[0].pack(),
            TrackKind::Video => self.video[at.index].overwrite(sel.id(), min, &mut next),
            TrackKind::Audio => self.audio[at.index].overwrite(sel.id(), min, &mut next),
            TrackKind::Text => self.text[at.index].overwrite(sel.id(), min, &mut next),
        }
        self.next_id = next;
    }

    /// Removes the clips in `sel` but those on locked tracks. With `ripple`, each track
    /// closes the gaps they leave; the main track always does. Locked tracks never move.
    pub fn delete(&mut self, sel: &[Selection], ripple: bool) -> bool {
        let ids: Vec<u64> = sel.iter().map(|s| s.id()).collect();
        let mut done = false;
        for (i, track) in self.video.iter_mut().enumerate().filter(|(_, t)| !t.locked) {
            done |= track.remove(&ids, ripple || i == 0);
        }
        for track in self.audio.iter_mut().filter(|t| !t.locked) {
            done |= track.remove(&ids, ripple);
        }
        for track in self.text.iter_mut().filter(|t| !t.locked) {
            done |= track.remove(&ids, ripple);
        }
        done
    }

    /// Cuts clip `sel` in two at `at`, unless its track is locked.
    pub fn split(&mut self, sel: Selection, at: Ticks) -> bool {
        if self.locked(sel) {
            return false;
        }
        let id = sel.id();
        let new_id = self.next_id;
        let done = match sel.kind() {
            TrackKind::Video => self.video.iter_mut().any(|t| t.split(id, at, new_id)),
            TrackKind::Audio => self.audio.iter_mut().any(|t| t.split(id, at, new_id)),
            TrackKind::Text => self.text.iter_mut().any(|t| t.split(id, at, new_id)),
        };
        if done {
            self.next_id += 1;
        }
        done
    }

    /// Points every use of `from` at `to`, a file that took its place.
    pub fn relink(&mut self, from: &Path, to: &Path) {
        let name = to.file_name().map_or_else(|| "Media".to_owned(), |n| n.to_string_lossy().into_owned());
        for asset in self.media.iter_mut().filter(|m| m.path == from) {
            asset.path = to.to_path_buf();
            asset.name = name.clone();
        }
        for track in &mut self.video {
            for clip in track.clips.iter_mut().filter(|c| c.path == from) {
                clip.path = to.to_path_buf();
                clip.name = name.clone();
            }
        }
        for track in &mut self.audio {
            for clip in track.clips.iter_mut().filter(|c| c.path == from) {
                clip.path = to.to_path_buf();
                clip.name = format!("{name} (Audio)");
            }
        }
    }

    /// Moves the timeline to another frame rate, every clip onto its frames.
    pub fn adopt(&mut self, rate: Rate) {
        if rate == self.rate {
            return;
        }
        self.rate = rate;
        each_track!(self, |track| {
            for clip in &mut track.clips {
                let span = clip.span();
                clip.set_span(Span { start: rate.snap(span.start), len: rate.floor(span.len).max(rate.frame()), ..span });
            }
            track.sort();
        });
        self.video[0].pack();
    }

    /// Makes the doc whole after it was read from a file: a known frame rate, the tracks
    /// there must be, clips in order, none overlapping another on its track, and program
    /// marks within the timeline with the In before the Out.
    pub fn repair(&mut self) {
        if !Rate::STANDARD.contains(&self.rate) {
            self.rate = Rate::nearest(self.rate.fps() as f32);
        }
        if self.video.is_empty() {
            let id = self.alloc_id();
            self.video.push(Track::new(id));
        }
        if self.audio.is_empty() {
            let id = self.alloc_id();
            self.audio.push(Track::new(id));
        }
        if self.text.is_empty() {
            let id = self.alloc_id();
            self.text.push(Track::new(id));
        }
        self.video[0].pack();
        let mut next = self.next_id;
        spread_overlaps(&mut self.video, 1, &mut next);
        spread_overlaps(&mut self.audio, 0, &mut next);
        spread_overlaps(&mut self.text, 0, &mut next);
        self.next_id = next;
        let end = self.end();
        self.mark_in = self.mark_in.map(|t| t.clamp(0, end));
        self.mark_out = self.mark_out.map(|t| t.clamp(0, end));
        if let (Some(start), Some(stop)) = (self.mark_in, self.mark_out)
            && start >= stop
        {
            (self.mark_in, self.mark_out) = (None, None);
        }
    }
}

/// Moves each clip that overlaps an earlier one on its track, from track `from` on, to
/// the first track above where it fits.
fn spread_overlaps<C: Clip>(tracks: &mut Vec<Track<C>>, from: usize, next_id: &mut u64) {
    let mut i = from;
    while i < tracks.len() {
        tracks[i].sort();
        let mut kept: Vec<C> = Vec::new();
        let mut moved = Vec::new();
        for clip in std::mem::take(&mut tracks[i].clips) {
            if kept.last().is_some_and(|last| last.span().end() > clip.span().start) {
                moved.push(clip);
            } else {
                kept.push(clip);
            }
        }
        tracks[i].clips = kept;
        if !moved.is_empty() {
            if i + 1 == tracks.len() {
                tracks.push(Track::new(*next_id));
                *next_id += 1;
            }
            tracks[i + 1].clips.extend(moved);
        }
        i += 1;
    }
}

/// Turns the doc of a version 1 project file, three lists of clips, into tracks. A main
/// track with gaps in it becomes V2 over an empty main track, so nothing moves in time.
pub fn migrate_v1(doc: &mut serde_json::Value) {
    let mut next = doc["next_id"].as_u64().unwrap_or(1);
    let mut track = |clips: serde_json::Value| {
        let clips = if clips.is_array() { clips } else { serde_json::json!([]) };
        let id = next;
        next += 1;
        serde_json::json!({ "id": id, "clips": clips })
    };
    let video = doc["video_clips"].take();
    let packed = video.as_array().is_none_or(|clips| {
        let mut spans: Vec<(i64, i64)> = clips.iter().map(|c| (c["timeline_start"].as_i64().unwrap_or(0), c["duration"].as_i64().unwrap_or(0))).collect();
        spans.sort();
        spans.iter().try_fold(0, |at, &(start, len)| (start == at).then_some(at + len)).is_some()
    });
    let video = if packed { vec![track(video)] } else { vec![track(serde_json::json!([])), track(video)] };
    let audio = track(doc["audio_clips"].take());
    let text = track(doc["text_clips"].take());
    if let Some(map) = doc.as_object_mut() {
        for old in ["video_clips", "audio_clips", "text_clips"] {
            map.remove(old);
        }
        map.insert("video".to_owned(), serde_json::Value::Array(video));
        map.insert("audio".to_owned(), serde_json::json!([audio]));
        map.insert("text".to_owned(), serde_json::json!([text]));
        map.insert("next_id".to_owned(), next.into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(secs: f64) -> Ticks {
        ticks(secs)
    }

    fn text(id: u64, start: f64, len: f64) -> TextClip {
        TextClip { id, timeline_start: s(start), duration: s(len), overlay: TextOverlay::default() }
    }

    fn spans(track: &Track<TextClip>) -> Vec<(u64, Ticks, Ticks)> {
        track.clips.iter().map(|c| (c.id, c.timeline_start, c.duration)).collect()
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
    fn an_edge_snaps_to_the_nearest_target_within_reach() {
        let targets = [0, s(2.0), s(2.2), s(5.0)];
        assert_eq!(snap_near(s(2.15), &targets, s(0.1)), Some(s(2.2)));
        assert_eq!(snap_near(s(3.0), &targets, s(0.1)), None);
    }

    #[test]
    fn overwriting_cuts_splits_or_removes_what_is_under() {
        let mut track = Track { id: 1, hidden: false, muted: false, volume: 1.0, bus: None, effects: Vec::new(), locked: false, clips: vec![text(1, 0.0, 4.0), text(2, 4.0, 2.0), text(3, 6.0, 4.0)] };
        track.clips.push(text(9, 1.0, 6.0));
        let mut next = 10;
        track.overwrite(9, s(0.1), &mut next);
        assert_eq!(spans(&track), [(1, 0, s(1.0)), (9, s(1.0), s(6.0)), (3, s(7.0), s(3.0))]);

        track.clips.push(text(8, 8.0, 1.0));
        track.overwrite(8, s(0.1), &mut next);
        assert_eq!(spans(&track), [(1, 0, s(1.0)), (9, s(1.0), s(6.0)), (3, s(7.0), s(1.0)), (8, s(8.0), s(1.0)), (10, s(9.0), s(1.0))]);
        assert_eq!(next, 11);
    }

    #[test]
    fn the_main_track_closes_up_and_reorders_by_the_middle() {
        let mut track = Track { id: 1, hidden: false, muted: false, volume: 1.0, bus: None, effects: Vec::new(), locked: false, clips: vec![text(1, 0.0, 2.0), text(2, 5.0, 3.0)] };
        track.pack();
        assert_eq!(spans(&track), [(1, 0, s(2.0)), (2, s(2.0), s(3.0))]);
        track.insert_packed(text(3, 0.0, 1.0), s(0.5));
        assert_eq!(spans(&track), [(3, 0, s(1.0)), (1, s(1.0), s(2.0)), (2, s(3.0), s(3.0))]);
        assert!(track.move_packed(3, s(5.0)));
        assert_eq!(spans(&track), [(1, 0, s(2.0)), (2, s(2.0), s(3.0)), (3, s(5.0), s(1.0))]);
        assert!(!track.move_packed(3, s(5.9)));
    }

    #[test]
    fn a_ripple_delete_closes_the_gap_on_its_track_only() {
        let mut doc = Doc::default();
        doc.text[0].clips = vec![text(10, 0.0, 2.0), text(11, 3.0, 2.0), text(12, 6.0, 1.0)];
        assert!(doc.delete(&[Selection::Text(11)], true));
        assert_eq!(spans(&doc.text[0]), [(10, 0, s(2.0)), (12, s(4.0), s(1.0))]);
        assert!(doc.delete(&[Selection::Text(10)], false));
        assert_eq!(spans(&doc.text[0]), [(12, s(4.0), s(1.0))]);
    }

    #[test]
    fn a_locked_track_keeps_its_clips_through_deletes_ripples_splits_moves_and_drops() {
        let mut doc = Doc::default();
        doc.add_track(TrackKind::Text);
        doc.text[0].clips = vec![text(10, 0.0, 2.0), text(11, 3.0, 2.0)];
        doc.text[1].clips = vec![text(20, 0.0, 2.0), text(21, 3.0, 2.0)];
        doc.text[1].locked = true;
        let held = spans(&doc.text[1]);
        assert!(doc.locked(Selection::Text(20)) && !doc.locked(Selection::Text(10)));
        assert!(doc.delete(&[Selection::Text(10), Selection::Text(20)], true));
        assert_eq!(spans(&doc.text[0]), [(11, s(1.0), s(2.0))]);
        assert_eq!(spans(&doc.text[1]), held, "a ripple delete neither removes nor moves a locked clip");
        assert!(!doc.split(Selection::Text(21), s(4.0)));
        assert!(!doc.move_to_track(Selection::Text(21), 0), "nothing leaves a locked track");
        assert!(!doc.move_to_track(Selection::Text(11), 1), "nothing goes onto a locked track");
        doc.set_span(Selection::Text(21), Span { start: s(8.0), source: 0, len: s(1.0) });
        doc.settle_clip(Selection::Text(21));
        assert_eq!(spans(&doc.text[1]), held);
        assert_eq!(doc.free_track(TrackKind::Text, 1, s(6.0), s(1.0)), 2, "a locked track has no room");

        doc.video[0].clips = vec![video(30, 0.0, 2.0)];
        doc.video[0].locked = true;
        doc.place_video(0, video(31, 0.0, 1.0), s(1.0), true);
        assert_eq!(doc.video[0].clips.iter().map(|c| (c.id, c.timeline_start, c.duration)).collect::<Vec<_>>(), [(30, 0, s(2.0))]);
        assert_eq!(doc.video[1].clips.iter().map(|c| (c.id, c.timeline_start)).collect::<Vec<_>>(), [(31, s(1.0))], "it goes onto the next free track");
    }

    #[test]
    fn tracks_are_added_and_only_empty_ones_removed() {
        let mut doc = Doc::default();
        let v2 = doc.add_track(TrackKind::Video);
        assert_eq!(v2, TrackRef { kind: TrackKind::Video, index: 1 });
        assert_eq!(v2.name(), "V2");
        assert!(!doc.remove_track(TrackRef::MAIN));
        assert!(!doc.remove_track(TrackRef { kind: TrackKind::Audio, index: 0 }), "the last audio track stays");
        doc.text[0].clips.push(text(20, 0.0, 1.0));
        assert_eq!(doc.free_track(TrackKind::Text, 0, s(0.5), s(1.0)), 1);
        assert!(!doc.remove_track(TrackRef { kind: TrackKind::Text, index: 0 }), "a track with clips stays");
        assert!(doc.remove_track(TrackRef { kind: TrackKind::Text, index: 1 }));
        assert!(doc.remove_track(v2));
        assert_eq!((doc.video.len(), doc.text.len()), (1, 1));
    }

    fn video(id: u64, start: f64, len: f64) -> VideoClip {
        VideoClip {
            id,
            asset_id: 1,
            path: PathBuf::from("a.mp4"),
            name: "a.mp4".into(),
            is_photo: false,
            timeline_start: s(start),
            source_start: 0,
            duration: s(len),
            max_source_duration: s(60.0),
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

    #[test]
    fn keyframes_hold_the_transform_at_their_times_of_the_source() {
        let mut clip = video(1, 10.0, 4.0);
        let moved = |x: f32| Transform { x, ..Transform::default() };
        clip.set_transform_at(s(1.0), moved(0.2));
        assert_eq!((clip.transform.x, clip.keys.len()), (0.2, 0), "without keyframes it is the whole clip's");
        clip.add_key(s(1.0));
        clip.set_transform_at(s(3.0), moved(0.8));
        assert_eq!(clip.keys.iter().map(|k| (k.at, k.transform.x)).collect::<Vec<_>>(), [(s(1.0), 0.2), (s(3.0), 0.8)]);
        assert_eq!(clip.transform_at(s(2.0)).x, 0.5);
        assert_eq!(clip.source_at(s(12.0)), s(2.0));
        clip.remove_key(s(1.0));
        clip.remove_key(s(3.0));
        assert_eq!((clip.transform.x, clip.keys.len()), (0.8, 0), "the last keyframe's transform stays");
    }

    #[test]
    fn a_faster_or_reversed_clip_is_trimmed_within_its_source() {
        let rate = Rate::default();
        let double = Pace { rate: 2.0, ..Pace::default() };
        let from = Span { start: 0, source: 0, len: s(1.0) };
        assert_eq!(paced_drag(Edge::Right, from, s(20.0), rate, Some(s(10.0)), double).len, s(5.0), "ten seconds of source last five at double speed");
        let back = Pace { reverse: true, ..Pace::default() };
        let from = Span { start: s(2.0), source: 0, len: s(2.0) };
        assert_eq!(paced_drag(Edge::Left, from, -s(1.0), rate, Some(s(10.0)), back), Span { start: s(1.0), source: 0, len: s(3.0) }, "a reversed clip grows at the top of its source");
        assert_eq!(paced_drag(Edge::Right, from, -s(0.5), rate, Some(s(10.0)), back), Span { start: s(2.0), source: s(0.5), len: s(1.5) });
        let held = Pace { rate: 0.0, ..Pace::default() };
        assert_eq!(paced_drag(Edge::Right, from, s(30.0), rate, Some(s(10.0)), held).len, s(32.0), "a held frame lasts as long as it is made to");
    }

    #[test]
    fn a_reversed_clip_cut_in_two_keeps_each_part_of_its_source() {
        let mut track = Track::new(1);
        let mut clip = video(2, 0.0, 4.0);
        clip.pace.reverse = true;
        track.clips.push(clip);
        assert!(track.split(2, s(1.0), 3));
        assert_eq!(track.clips.iter().map(|c| (c.source_start, c.duration)).collect::<Vec<_>>(), [(s(3.0), s(1.0)), (0, s(3.0))]);
        assert!((s(4.0) - track.clips[0].source_at(0)).abs() < s(0.002), "it starts at the top of its source");
    }

    #[test]
    fn a_new_speed_keeps_the_source_the_clip_plays() {
        let mut doc = Doc::default();
        doc.audio[0].clips.push(AudioClip { id: 9, path: PathBuf::from("a.wav"), stream: 0, name: "a".into(), timeline_start: 0, source_start: 0, duration: s(4.0), max_source_duration: s(60.0), volume: 1.0, muted: false, fade_in: 0.0, fade_out: 0.0, duck: Duck::Off, pace: Pace::default() });
        let sel = Selection::Audio(9);
        let from = (s(4.0), Pace::default());
        for step in 1..=20 {
            doc.set_pace(sel, from, Pace { rate: 1.0 + step as f32 * 0.05, ..Pace::default() });
        }
        assert_eq!(doc.span_of(sel).unwrap().len, s(2.0));
        doc.set_pace(sel, (s(2.0), Pace { rate: 2.0, ..Pace::default() }), Pace { rate: 0.5, ..Pace::default() });
        assert_eq!(doc.span_of(sel).unwrap().len, s(8.0));
    }

    #[test]
    fn a_song_s_beats_fall_on_its_clips_and_are_snapped_to() {
        let mut doc = Doc::default();
        doc.media.push(MediaAsset { id: 5, path: PathBuf::from("song.mp3"), name: "song.mp3".into(), kind: MediaKind::Audio, duration: s(60.0), size: (0, 0), fps: 0.0, has_audio: true, audio_tracks: 1, beats: vec![s(0.5), s(1.0), s(1.5), s(9.0)], proxy: None, bin: None });
        let clip = AudioClip { id: 6, path: PathBuf::from("song.mp3"), stream: 0, name: "song".into(), timeline_start: s(10.0), source_start: s(0.5), duration: s(2.0), max_source_duration: s(60.0), volume: 1.0, muted: false, fade_in: 0.0, fade_out: 0.0, duck: Duck::Off, pace: Pace::default() };
        assert_eq!(doc.beats_in(&clip.path, clip.span(), clip.pace), [s(10.0), s(10.5), s(11.0)]);
        doc.audio[0].clips.push(clip);
        assert!(doc.edges(&[]).contains(&s(10.5)));
        assert!(!doc.edges(&[6]).contains(&s(10.5)), "a clip being moved does not snap to its own beats");
    }

    #[test]
    fn a_video_s_beats_fall_on_it_while_it_plays_its_own_sound() {
        let mut doc = Doc::default();
        doc.media.push(MediaAsset { id: 1, path: PathBuf::from("a.mp4"), name: "a.mp4".into(), kind: MediaKind::Video, duration: s(60.0), size: (1920, 1080), fps: 30.0, has_audio: true, audio_tracks: 1, beats: vec![s(0.5), s(1.0)], proxy: None, bin: None });
        doc.video[0].clips.push(video(6, 10.0, 4.0));
        assert_eq!(doc.video_beats(&doc.video[0].clips[0]), [s(10.5), s(11.0)]);
        assert!(doc.edges(&[]).contains(&s(10.5)), "a video's beats are snapped to");
        doc.video[0].clips[0].audio_linked = false;
        assert!(!doc.edges(&[]).contains(&s(10.5)), "not once its sound is on a track of its own");
    }

    #[test]
    fn a_split_joined_again_is_the_clip_it_was() {
        let dip = kaleido_suite_media::fx::Dip { colour: kaleido_suite_media::fx::DipColour::White, secs: 0.5 };
        for reverse in [false, true] {
            let mut doc = Doc::default();
            let mut clip = video(2, 0.0, 4.0);
            (clip.source_start, clip.pace.reverse, clip.effects.dip) = (s(3.0), reverse, Some(dip));
            clip.transition = Some(Transition { kind: TransitionKind::Dissolve, len: s(0.5) });
            doc.video[0].clips.push(clip.clone());
            assert!(doc.split(Selection::Video(2), s(1.5)));
            assert!(doc.join(Selection::Video(2)));
            assert_eq!(doc.video[0].clips, [clip.clone()], "reversed: {reverse}");
        }
        let mut doc = Doc::default();
        doc.video[0].clips.push(video(2, 0.0, 4.0));
        doc.split(Selection::Video(2), s(1.5));
        doc.video[0].clips[1].volume = 0.5;
        assert!(!doc.join(Selection::Video(2)), "a cut between two different pieces stays");
        doc.video[0].clips[1].volume = 1.0;
        doc.video[0].clips[1].source_start += s(1.0);
        assert!(!doc.join(Selection::Video(2)), "nor one where the source jumps");
        assert!(!doc.join(Selection::Video(doc.video[0].clips[1].id)), "the last clip has nothing after it");
    }

    fn beat_doc(clips: &[(f64, f64, f64)]) -> Doc {
        let mut doc = Doc::default();
        doc.media.push(MediaAsset { id: 5, path: PathBuf::from("song.mp3"), name: "song.mp3".into(), kind: MediaKind::Audio, duration: s(60.0), size: (0, 0), fps: 0.0, has_audio: true, audio_tracks: 1, beats: (0..40).map(|i| s(i as f64 * 0.5)).collect(), proxy: None, bin: None });
        doc.audio[0].clips.push(AudioClip { id: 6, path: PathBuf::from("song.mp3"), stream: 0, name: "song".into(), timeline_start: 0, source_start: 0, duration: s(20.0), max_source_duration: s(60.0), volume: 1.0, muted: false, fade_in: 0.0, fade_out: 0.0, duck: Duck::Off, pace: Pace::default() });
        for (i, (start, source, len)) in clips.iter().enumerate() {
            let mut clip = video(10 + i as u64, *start, *len);
            clip.source_start = s(*source);
            doc.video[0].clips.push(clip);
        }
        doc
    }

    #[test]
    fn shots_are_laid_end_to_end_on_every_nth_beat_or_cut_on_it() {
        let ends = |doc: &Doc| doc.video[0].clips.iter().map(|c| c.span().end()).collect::<Vec<_>>();
        let mut doc = beat_doc(&[(0.0, 0.0, 3.0), (3.0, 0.0, 3.0), (6.0, 0.0, 3.0)]);
        assert_eq!(doc.lay_on_beats(&[], 2, s(0.25)), 3);
        assert_eq!(ends(&doc), [s(1.0), s(2.0), s(3.0)], "every second beat of a half-second grid");

        let mut doc = beat_doc(&[(0.0, 0.0, 3.0), (3.0, 59.6, 0.4), (3.4, 0.0, 3.0)]);
        doc.lay_on_beats(&[Selection::Video(10), Selection::Video(11), Selection::Video(12)], 2, s(0.25));
        assert_eq!(ends(&doc), [s(1.0), s(1.4), s(2.0)], "a short source stops early and the next shot finds the beat again");

        let mut doc = beat_doc(&[(0.0, 0.0, 3.0), (3.0, 0.0, 3.0), (6.0, 0.0, 3.0)]);
        assert_eq!(doc.lay_on_beats(&[Selection::Video(10), Selection::Video(12)], 2, s(0.25)), 2);
        assert_eq!(doc.video[0].clips.iter().map(|c| c.id).collect::<Vec<_>>(), [10, 11, 12], "a shot left out keeps its place on the main track");
        assert_eq!(ends(&doc), [s(1.0), s(4.0), s(5.0)], "and its length, the next shot finding the beat after it");

        let mut doc = beat_doc(&[(0.0, 0.0, 3.0)]);
        assert_eq!(doc.lay_on_beats(&[Selection::Video(10)], 2, s(0.25)), 3);
        assert_eq!(doc.video[0].clips.iter().map(|c| (c.timeline_start, c.source_start, c.duration)).collect::<Vec<_>>(), [(0, 0, s(1.0)), (s(1.0), s(1.0), s(1.0)), (s(2.0), s(2.0), s(1.0))], "one shot is cut on the beat");

        let mut doc = beat_doc(&[(0.0, 0.0, 3.0), (3.0, 0.0, 3.0)]);
        doc.media[0].beats.clear();
        assert_eq!(doc.lay_on_beats(&[], 1, s(0.25)), 0, "no beats, nothing laid");

        let mut doc = beat_doc(&[(0.0, 0.0, 3.0)]);
        let mut locked = Track::new(20);
        locked.locked = true;
        locked.clips.push(video(11, 0.0, 3.0));
        doc.video.push(locked);
        assert_eq!(doc.lay_on_beats(&[Selection::Video(10), Selection::Video(11)], 2, s(0.25)), 1);
        assert_eq!(ends(&doc), [s(1.0)], "the shot left over by a locked track is laid, not cut");

        let mut doc = beat_doc(&[(0.0, 0.0, 3.0), (3.0, 0.0, 3.0)]);
        let mut own = doc.media[0].clone();
        (own.id, own.path, own.beats) = (1, PathBuf::from("a.mp4"), vec![s(0.3)]);
        doc.media.push(own);
        doc.lay_on_beats(&[], 1, s(0.25));
        assert_eq!(ends(&doc), [s(0.5), s(1.0)], "the beats of the shots being moved are not laid on");
    }

    #[test]
    fn edges_with_leaves_out_what_is_not_snapped_to() {
        let mut doc = Doc::default();
        doc.audio[0].clips.push(AudioClip { id: 6, path: PathBuf::from("a.wav"), stream: 0, name: "a".into(), timeline_start: s(2.0), source_start: 0, duration: s(3.0), max_source_duration: s(60.0), volume: 1.0, muted: false, fade_in: 0.0, fade_out: 0.0, duck: Duck::Off, pace: Pace::default() });
        doc.markers.push(s(7.0));
        let edges_only = doc.edges_with(&[], SnapTo { playhead: false, markers: false, ..SnapTo::default() });
        assert!(edges_only.contains(&s(2.0)) && edges_only.contains(&s(5.0)));
        assert!(!edges_only.contains(&s(7.0)), "no markers asked for, none given");
        assert_eq!(doc.edges_with(&[], SnapTo { edges: false, ..SnapTo::default() }), [s(7.0)]);
    }

    #[test]
    fn timecode_counts_frames_and_drops_them_at_ntsc_rates() {
        let ntsc = Rate { num: 30000, den: 1001 };
        assert_eq!(timecode(ntsc.frame() * 1799, ntsc), "00:00:59;29");
        assert_eq!(timecode(ntsc.frame() * 1800, ntsc), "00:01:00;02", "frames 0 and 1 are dropped at each new minute");
        assert_eq!(timecode(ntsc.frame() * 17982, ntsc), "00:10:00;00", "but not at each tenth minute");
        assert_eq!(timecode(s(3661.5), Rate { num: 24, den: 1 }), "01:01:01:12");
    }

    #[test]
    fn roll_slip_and_slide_keep_everything_else_in_place() {
        let mut doc = Doc::default();
        let mut a = video(1, 0.0, 4.0);
        let mut b = video(2, 4.0, 4.0);
        let mut c = video(3, 8.0, 4.0);
        (a.source_start, b.source_start, c.source_start) = (s(10.0), s(10.0), s(10.0));
        doc.add_track(TrackKind::Video);
        doc.video[1].clips = vec![a, b, c];
        let spans = |doc: &Doc| doc.video[1].clips.iter().map(|c| (c.timeline_start, c.source_start, c.duration)).collect::<Vec<_>>();
        let (va, vb, vc) = (Selection::Video(1), Selection::Video(2), Selection::Video(3));
        let at = |doc: &Doc, sel| doc.span_of(sel).unwrap();

        doc.roll(va, (at(&doc, va), at(&doc, vb)), vb, s(1.0));
        assert_eq!(spans(&doc)[..2], [(0, s(10.0), s(5.0)), (s(5.0), s(11.0), s(3.0))]);

        doc.slip(vc, at(&doc, vc), s(2.0));
        assert_eq!(spans(&doc)[2], (s(8.0), s(8.0), s(4.0)), "dragged right, it shows what came two seconds earlier");

        let (before, after) = doc.neighbours(vb);
        doc.slide(vb, (before, at(&doc, vb), after), -s(1.0));
        assert_eq!(spans(&doc), [(0, s(10.0), s(4.0)), (s(4.0), s(11.0), s(3.0)), (s(7.0), s(7.0), s(5.0))]);

        doc.toggle_marker(s(6.0));
        assert_eq!(doc.next_edit(s(4.5), true), Some(s(6.0)));
        assert_eq!(doc.next_edit(s(4.0), false), Some(0));
        doc.toggle_marker(s(6.0));
        assert!(doc.markers.is_empty());
    }

    #[test]
    fn three_point_edits_insert_or_overwrite_at_the_playhead() {
        let mut doc = Doc::default();
        doc.video[0].clips = vec![video(1, 0.0, 4.0), video(2, 4.0, 4.0)];
        let mut piece = video(7, 0.0, 2.0);
        piece.source_start = s(30.0);
        doc.next_id = 10;
        doc.place_video(0, piece.clone(), s(1.0), true);
        let main = |doc: &Doc| doc.video[0].clips.iter().map(|c| (c.id, c.timeline_start, c.source_start, c.duration)).collect::<Vec<_>>();
        assert_eq!(main(&doc), [(1, 0, 0, s(1.0)), (7, s(1.0), s(30.0), s(2.0)), (10, s(3.0), s(1.0), s(3.0)), (2, s(6.0), 0, s(4.0))]);

        let mut doc = Doc::default();
        doc.video[0].clips = vec![video(1, 0.0, 4.0), video(2, 4.0, 4.0)];
        doc.next_id = 10;
        doc.place_video(0, piece, s(3.0), false);
        assert_eq!(main(&doc), [(1, 0, 0, s(3.0)), (7, s(3.0), s(30.0), s(2.0)), (2, s(5.0), s(1.0), s(3.0))], "it covers the end of one clip and the start of the next");
    }

    #[test]
    fn a_bus_and_the_master_turn_their_tracks_up_or_down() {
        let mut doc = Doc::default();
        let music = doc.add_bus("Music");
        doc.audio[0].bus = Some(music);
        doc.buses[0].volume = 0.5;
        doc.master = 0.8;
        assert_eq!(doc.routed_gain(doc.audio[0].bus), 0.4);
        assert_eq!(doc.routed_gain(None), 0.8);
        doc.buses[0].muted = true;
        assert_eq!(doc.routed_gain(Some(music)), 0.0);
        doc.remove_bus(music);
        assert_eq!(doc.audio[0].bus, None);
    }

    #[test]
    fn the_piece_after_a_cut_has_no_transition_into_it() {
        let mut track = Track::new(1);
        let mut clip = video(2, 0.0, 4.0);
        clip.transition = Some(Transition { kind: TransitionKind::Dissolve, len: s(0.5) });
        clip.keys.push(Keyframe { at: s(1.0), transform: Transform::default(), ease: Ease::Smooth });
        track.clips.push(clip);
        assert!(track.split(2, s(2.0), 3));
        assert!(track.clips[0].transition.is_some() && track.clips[1].transition.is_none());
        assert_eq!(track.clips[1].keys, track.clips[0].keys, "keyframes are by source time, so both pieces keep them");
    }

    #[test]
    fn only_the_piece_before_a_cut_loses_the_dip_at_the_end() {
        let dip = kaleido_suite_media::fx::Dip { colour: kaleido_suite_media::fx::DipColour::Black, secs: 1.0 };
        let mut track = Track::new(1);
        let mut clip = video(2, 0.0, 4.0);
        clip.effects.dip = Some(dip);
        track.clips.push(clip);
        assert!(track.split(2, s(2.0), 3));
        assert_eq!((track.clips[0].effects.dip, track.clips[1].effects.dip), (None, Some(dip)));
    }

    #[test]
    fn relinking_points_every_use_at_the_new_file() {
        let mut doc = Doc::default();
        let old = PathBuf::from("D:\\Old\\a.mp4");
        doc.media.push(MediaAsset { id: 5, path: old.clone(), name: "a.mp4".into(), kind: MediaKind::Video, duration: s(4.0), size: (1920, 1080), fps: 30.0, has_audio: true, audio_tracks: 1, beats: Vec::new(), proxy: None, bin: None });
        doc.audio[0].clips.push(AudioClip { id: 6, path: old.clone(), stream: 0, name: "a.mp4 (Audio)".into(), timeline_start: 0, source_start: 0, duration: s(4.0), max_source_duration: s(4.0), volume: 1.0, muted: false, fade_in: 0.0, fade_out: 0.0, duck: Duck::Off, pace: Pace::default() });
        doc.relink(&old, Path::new("E:\\New\\b.mp4"));
        assert_eq!((doc.media[0].path.as_path(), doc.media[0].name.as_str()), (Path::new("E:\\New\\b.mp4"), "b.mp4"));
        assert_eq!(doc.audio[0].clips[0].path, PathBuf::from("E:\\New\\b.mp4"));
    }

    #[test]
    fn a_version_1_doc_becomes_tracks_without_moving_anything() {
        let clip = |start: i64, len: i64| serde_json::json!({ "timeline_start": start, "duration": len });
        let mut packed = serde_json::json!({ "next_id": 7, "video_clips": [clip(0, 5), clip(5, 5)], "audio_clips": [clip(0, 4), clip(2, 4)], "text_clips": [] });
        migrate_v1(&mut packed);
        assert_eq!(packed["video"].as_array().unwrap().len(), 1);
        assert_eq!(packed["video"][0]["clips"].as_array().unwrap().len(), 2);
        assert_eq!((packed["audio"][0]["id"].as_u64(), packed["next_id"].as_u64()), (Some(8), Some(10)));
        assert!(packed.get("video_clips").is_none());

        let mut gapped = serde_json::json!({ "next_id": 1, "video_clips": [clip(3, 5)], "audio_clips": [], "text_clips": [] });
        migrate_v1(&mut gapped);
        assert_eq!(gapped["video"][0]["clips"].as_array().unwrap().len(), 0);
        assert_eq!(gapped["video"][1]["clips"][0]["timeline_start"], 3);
    }

    #[test]
    fn repair_moves_overlapping_clips_to_a_track_of_their_own() {
        let mut doc = Doc::default();
        doc.text[0].clips = vec![text(10, 0.0, 4.0), text(11, 2.0, 4.0), text(12, 5.0, 1.0)];
        doc.rate = Rate { num: 30000, den: 0 };
        doc.repair();
        assert!(Rate::STANDARD.contains(&doc.rate));
        assert_eq!(spans(&doc.text[0]).iter().map(|c| c.0).collect::<Vec<_>>(), [10, 12]);
        assert_eq!(spans(&doc.text[1]).iter().map(|c| c.0).collect::<Vec<_>>(), [11]);
    }

    #[test]
    fn repair_keeps_the_program_marks_on_the_timeline_and_in_order() {
        let mut doc = Doc::default();
        doc.text[0].clips = vec![text(10, 0.0, 6.0)];
        (doc.mark_in, doc.mark_out) = (Some(s(2.0)), Some(s(9.0)));
        doc.repair();
        assert_eq!((doc.mark_in, doc.mark_out), (Some(s(2.0)), Some(s(6.0))), "an Out past the end comes back to it");
        (doc.mark_in, doc.mark_out) = (Some(s(8.0)), Some(s(7.0)));
        doc.repair();
        assert_eq!((doc.mark_in, doc.mark_out), (None, None), "a crossed pair is dropped");
        doc.mark_in = Some(s(8.0));
        doc.repair();
        assert_eq!((doc.mark_in, doc.mark_out), (Some(s(6.0)), None));

        let mut v31 = serde_json::to_value(Doc::default()).unwrap();
        let fields = v31.as_object_mut().unwrap();
        assert!(fields.remove("mark_in").is_some() && fields.remove("mark_out").is_some());
        let old: Doc = serde_json::from_value(v31).unwrap();
        assert_eq!((old.mark_in, old.mark_out), (None, None), "a version 31 doc has no marks");
    }
}
