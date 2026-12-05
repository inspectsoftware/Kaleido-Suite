//! Offline timeline rendering and export for Kaleido Suite.
//! Composites video/photo clips, color grades, effects, text overlays, and mixed
//! audio tracks into MP4, MOV, PNG, JPG, or WAV.
use crate::{
    composite::{Graph, Picture as GraphPicture},
    correct::Correction,
    steady::Footage,
    cutout::Cutout,
    ffmpeg::{Hdr, Intermediate, Writer},
    filters::{Filter, FilterSlot, open as open_filter},
    fx::{Background, ColorGrade, Effects, Keyer, Lut, MAX_NODES, Node, SourceColour, TextOverlay, Tone, Transform, Window, composite_text, load_photo, steady},
    gpu::{Compositor, Layer, Look, NodeLook, Pixels},
    loudness::{gain_to, measure},
    mix::{ChainSpec, Duck, InsertSlots, Inserts, SoundCache, mix, voices},
    plugins::PluginSlot,
    motion::{Key, Shape, SpeedCurve, TransitionKind, source_offset, transform_at},
    retime::{Retime, blend, flow},
};
use kaleido_engine::{Codec, Container, OfflineVideo, RateControl, SAMPLE_RATE as RATE, Viewer, save_picture};
use std::{
    collections::HashMap,
    fs::File,
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    time::Duration,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ExportFormat {
    #[default]
    Mp4,
    Mov,
    Png,
    Jpg,
    Wav,
    ProRes,
    Dnxhr,
    HdrPq,
    HdrHlg,
}

impl ExportFormat {
    pub fn extension(self) -> &'static str {
        match self {
            ExportFormat::Mp4 => "mp4",
            ExportFormat::Mov | ExportFormat::ProRes | ExportFormat::Dnxhr | ExportFormat::HdrPq | ExportFormat::HdrHlg => "mov",
            ExportFormat::Png => "png",
            ExportFormat::Jpg => "jpg",
            ExportFormat::Wav => "wav",
        }
    }

    /// The intermediate codec FFmpeg writes this format in, for ProRes and DNxHR.
    pub fn intermediate(self) -> Option<Intermediate> {
        match self {
            ExportFormat::ProRes => Some(Intermediate::ProRes),
            ExportFormat::Dnxhr => Some(Intermediate::Dnxhr),
            ExportFormat::HdrPq => Some(Intermediate::ProResHdr(Hdr::Pq)),
            ExportFormat::HdrHlg => Some(Intermediate::ProResHdr(Hdr::Hlg)),
            _ => None,
        }
    }

    pub fn is_image(self) -> bool {
        matches!(self, ExportFormat::Png | ExportFormat::Jpg)
    }
}

#[derive(Clone, Debug)]
pub struct ExportConfig {
    pub output_path: PathBuf,
    pub include_video: bool,
    pub width: u32,
    pub height: u32,
    pub bitrate_kbps: u32,
    pub rate_control: RateControl,
    pub codec: Codec,
    pub format: ExportFormat,
    pub fps: u32,
    /// Brings the sound to this loudness, in LUFS, without passing -1 dBFS.
    pub loudness_target: Option<f32>,
}

/// The timeline's sound for `config`: mixed, then brought to its loudness target.
fn mixed_for(timeline: &TimelineSpec, config: &ExportConfig) -> std::result::Result<Vec<[f32; 2]>, String> {
    let mut mixed = mix_timeline_audio(timeline)?;
    if let Some(target) = config.loudness_target {
        let gain = 10f32.powf(gain_to(measure(&mixed), target) / 20.0);
        mixed.iter_mut().for_each(|s| *s = [s[0] * gain, s[1] * gain]);
    }
    Ok(mixed)
}

#[derive(Clone, Debug)]
pub struct VideoClipSpec {
    pub path: PathBuf,
    pub is_photo: bool,
    pub timeline_start: f32,
    pub source_start: f32,
    pub duration: f32,
    pub audio_linked: bool,
    pub volume: f32,
    pub muted: bool,
    pub grade: ColorGrade,
    pub effects: Effects,
    /// How long its sound fades in and out, in seconds, apart from its picture.
    pub sound_fades: (f32, f32),
    /// How far its sound goes down while other clips' sound plays.
    pub duck: Duck,
    pub transform: Transform,
    /// The video track it is on, from the main track up.
    pub track: usize,
    /// Its transform over time, by seconds of its source, in time order.
    pub keys: Vec<Key>,
    /// How the clip before it on its track gives way to it, and over how many seconds,
    /// centred on the cut.
    pub transition: Option<(TransitionKind, f32)>,
    /// A look-up table file, mixed in at `lut_strength`.
    pub lut: Option<PathBuf>,
    pub lut_strength: f32,
    /// The wheels and curves, after the table.
    pub tone: Tone,
    /// The corrections after those, at most `MAX_NODES` of them used.
    pub nodes: Vec<Node>,
    /// The node whose mask to draw instead of the picture, in the preview.
    pub show_mask: Option<usize>,
    /// How the file holds its colour.
    pub source_colour: SourceColour,
    pub keyer: Option<Keyer>,
    /// The shape the clip shows inside (or outside) of.
    pub matte: Option<Window>,
    /// Draws what the keyer and the matte leave, in grey, in the preview.
    pub show_matte: bool,
    /// How the moments between its file's frames are shown.
    pub retime: Retime,
    /// Video effects from plugins, run on its pictures in order before the grade.
    pub filters: Vec<FilterSlot>,
    /// The matting model that keeps only the people in its pictures, when it should.
    pub cutout: Option<PathBuf>,
    /// Its compositing graph, whose output is its picture.
    pub graph: Option<Graph>,
    /// The photographer's corrections, before everything else on its picture.
    pub correction: Correction,
    /// Its measured motion and light, how strongly to hold it still (0 to 1), and
    /// whether to even its light.
    pub footage: Option<(Footage, f32, bool)>,
    /// The chain of plugins its sound goes through first, by its place in `chains`.
    pub route: Option<u16>,
    /// Its file's frames a second (0 when not known).
    pub fps: f32,
    /// How many sound tracks its file has; its sound plays them all.
    pub audio_streams: usize,
    pub speed: Speed,
    /// A lighter copy of the file to draw its pictures from; its sound comes from `path`.
    pub proxy: Option<PathBuf>,
    /// A whole timeline the clip plays in place of a file: its picture as one layer, its
    /// sound mixed in where the clip is.
    pub nested: Option<Box<TimelineSpec>>,
}

/// How fast a clip plays its source: `rate` times (zero holds one frame), backwards
/// when `reverse`, shaped by `curve`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Speed {
    pub rate: f32,
    pub reverse: bool,
    pub curve: Option<SpeedCurve>,
}

impl Default for Speed {
    fn default() -> Self {
        Self { rate: 1.0, reverse: false, curve: None }
    }
}

impl Speed {
    pub fn offset(&self, local: f32, duration: f32) -> f32 {
        source_offset(local, duration, self.rate, self.reverse, self.curve)
    }
}

#[derive(Clone, Debug)]
pub struct AudioClipSpec {
    pub path: PathBuf,
    /// Which sound track of the file it plays.
    pub stream: usize,
    pub speed: Speed,
    pub timeline_start: f32,
    pub source_start: f32,
    pub duration: f32,
    pub volume: f32,
    pub muted: bool,
    pub fade_in: f32,
    pub fade_out: f32,
    /// How far its sound goes down while other clips' sound plays.
    pub duck: Duck,
    /// The chain of plugins its sound goes through first, by its place in `chains`.
    pub route: Option<u16>,
}

#[derive(Clone, Debug)]
pub struct TextClipSpec {
    pub timeline_start: f32,
    pub duration: f32,
    pub overlay: TextOverlay,
}

#[derive(Clone, Debug, Default)]
pub struct TimelineSpec {
    /// From the bottom layer up.
    pub video_clips: Vec<VideoClipSpec>,
    pub audio_clips: Vec<AudioClipSpec>,
    pub text_clips: Vec<TextClipSpec>,
    pub background: Background,
    /// The plugins the whole mix goes through, in order.
    pub effects: Vec<PluginSlot>,
    /// The chains of plugins of its tracks and buses, which clips are routed to.
    pub chains: Vec<ChainSpec>,
    /// Whether it is an ACES project: clips brought into ACEScct, graded there, and
    /// the picture shown through the ACES output transform.
    pub aces: bool,
}

impl TimelineSpec {
    /// Every plugin of its mix.
    pub fn inserts(&self) -> InsertSlots {
        InsertSlots { chains: self.chains.clone(), master: self.effects.clone() }
    }

    /// The video clips drawn at `t`, from the bottom up, each with what a transition
    /// does to it. Across a transition both clips are drawn, each held on its last or
    /// first frame past its own end.
    pub fn drawn_at(&self, t: f32) -> Vec<(&VideoClipSpec, Shape)> {
        let clips = &self.video_clips;
        let mut drawn: Vec<(usize, Shape)> = clips.iter().enumerate().filter(|(_, c)| t >= c.timeline_start && t < c.timeline_start + c.duration).map(|(i, _)| (i, Shape::default())).collect();
        if drawn.is_empty()
            && let Some(last) = clips.iter().rposition(|c| t >= c.timeline_start && t <= c.timeline_start + c.duration + 1e-3)
        {
            drawn.push((last, Shape::default()));
        }
        for (into, clip) in clips.iter().enumerate().skip(1) {
            let Some((kind, len)) = clip.transition.filter(|(_, len)| *len > 0.0) else { continue };
            let from = &clips[into - 1];
            let progress = (t - (clip.timeline_start - len / 2.0)) / len;
            if from.track != clip.track || (from.timeline_start + from.duration - clip.timeline_start).abs() > 1e-3 || !(0.0..1.0).contains(&progress) {
                continue;
            }
            let at = drawn.iter().position(|(i, _)| *i == into - 1 || *i == into).unwrap_or(drawn.len());
            drawn.retain(|(i, _)| *i != into - 1 && *i != into);
            let (out, inn) = kind.shapes(progress);
            drawn.splice(at.min(drawn.len())..at.min(drawn.len()), [(into - 1, out), (into, inn)]);
        }
        drawn.into_iter().map(|(i, shape)| (&clips[i], shape)).collect()
    }

    pub fn duration(&self) -> f32 {
        let v = self.video_clips.iter().map(|c| c.timeline_start + c.duration).fold(0.0f32, f32::max);
        let a = self.audio_clips.iter().map(|c| c.timeline_start + c.duration).fold(0.0f32, f32::max);
        let t = self.text_clips.iter().map(|c| c.timeline_start + c.duration).fold(0.0f32, f32::max);
        v.max(a).max(t)
    }

    /// Returns a content fingerprint of all audible tracks & clip timings so the
    /// audio playback worker can reuse an already-mixed timeline buffer on Play/Pause.
    pub fn audio_fingerprint(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.duration().to_bits().hash(&mut h);
        let chains = self.chains.iter().flat_map(|c| c.slots.iter().map(move |s| (s, c.into)));
        for (slot, into) in self.effects.iter().map(|s| (s, None)).chain(chains).filter(|(s, _)| s.enabled) {
            (&slot.path, &slot.id, into, &slot.state).hash(&mut h);
            slot.keys.iter().for_each(|k| (k.at.to_bits(), k.id, k.value.to_bits()).hash(&mut h));
            slot.params.iter().for_each(|p| (p.id, p.value.to_bits()).hash(&mut h));
        }
        for v in &self.video_clips {
            v.route.hash(&mut h);
        }
        for a in &self.audio_clips {
            a.route.hash(&mut h);
        }
        for v in &self.video_clips {
            if !v.is_photo && v.audio_linked && !v.muted && v.volume > 1e-4 && v.duration > 0.0 {
                1u8.hash(&mut h);
                v.path.hash(&mut h);
                v.timeline_start.to_bits().hash(&mut h);
                v.source_start.to_bits().hash(&mut h);
                v.duration.to_bits().hash(&mut h);
                v.volume.to_bits().hash(&mut h);
                v.speed.rate.to_bits().hash(&mut h);
                v.nested.as_ref().map(|inner| inner.audio_fingerprint()).hash(&mut h);
                (v.speed.reverse, v.speed.curve.map(|c| c as u8), v.audio_streams).hash(&mut h);
                v.sound_fades.0.to_bits().hash(&mut h);
                v.sound_fades.1.to_bits().hash(&mut h);
                (v.duck as u8).hash(&mut h);
            }
        }
        for a in &self.audio_clips {
            if !a.muted && a.volume > 1e-4 && a.duration > 0.0 {
                2u8.hash(&mut h);
                a.path.hash(&mut h);
                a.stream.hash(&mut h);
                a.timeline_start.to_bits().hash(&mut h);
                a.source_start.to_bits().hash(&mut h);
                a.duration.to_bits().hash(&mut h);
                a.volume.to_bits().hash(&mut h);
                a.speed.rate.to_bits().hash(&mut h);
                (a.speed.reverse, a.speed.curve.map(|c| c as u8)).hash(&mut h);
                a.fade_in.to_bits().hash(&mut h);
                a.fade_out.to_bits().hash(&mut h);
                (a.duck as u8).hash(&mut h);
            }
        }
        h.finish()
    }
}

/// Mixes the timeline's sound for an export, failing on a clip whose sound cannot
/// be decoded instead of leaving it silent.
pub fn mix_timeline_audio(timeline: &TimelineSpec) -> std::result::Result<Vec<[f32; 2]>, String> {
    let mut cache = SoundCache::new();
    let (mixed, problems) = mix_with_inserts(timeline, &mut cache);
    if !problems.is_empty() {
        return Err(problems.join("; "));
    }
    for ((path, _), sound) in &cache {
        let has_sound = kaleido_engine::probe(path).map(|info| info.audio_tracks > 0).or_else(|| crate::ffmpeg::probe(path).map(|p| p.audio_tracks > 0)).unwrap_or(true);
        if sound.is_empty() && has_sound {
            return Err(format!("Could not decode the sound of {}", file_name(path)));
        }
    }
    Ok(mixed)
}

fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(|| path.display().to_string(), |name| name.to_string_lossy().into_owned())
}

/// Mixes all audible clips in `timeline` into a 48 kHz stereo `f32` buffer, reusing
/// the sound already decoded into `cache`.
pub fn mix_timeline_audio_cached(timeline: &TimelineSpec, cache: &mut SoundCache) -> Vec<[f32; 2]> {
    mix_with_inserts(timeline, cache).0
}

/// The timeline's sound through its tracks', buses' and master's plugins, and which of
/// those plugins could not be used.
pub fn mix_with_inserts(timeline: &TimelineSpec, cache: &mut SoundCache) -> (Vec<[f32; 2]>, Vec<String>) {
    let total = timeline.duration();
    if total <= 0.0 {
        return (Vec::new(), Vec::new());
    }
    let (voices, frames) = (voices(timeline, cache), ((total as f64) * RATE as f64).ceil() as usize);
    let slots = timeline.inserts();
    if !slots.any() {
        return (mix(&voices, frames), Vec::new());
    }
    let mut inserts = Inserts::build(&slots, f64::from(RATE));
    let mixed = inserts.render(&voices, frames);
    (mixed, inserts.problems)
}

/// A photo's or video's picture at `at` seconds for a graph's Media node, stretched to
/// `size`.
fn graph_media(photos: &mut HashMap<PathBuf, Option<(usize, usize, Vec<u8>)>>, viewers: &mut HashMap<PathBuf, Option<Pictures>>, path: &Path, at: f32, size: (usize, usize)) -> Option<GraphPicture> {
    let is_photo = matches!(path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref(), Some("png" | "jpg" | "jpeg" | "bmp" | "gif" | "webp"));
    let most = (size.0 as u32, size.1 as u32);
    let (w, h, rgba) = if is_photo {
        photos.entry(path.to_path_buf()).or_insert_with(|| load_photo(path, Some(most)).ok()).clone()?
    } else {
        viewers.entry(path.to_path_buf()).or_insert_with(|| Pictures::open(path, most)).as_mut()?.frame_mode(Duration::from_secs_f32(at.max(0.0)), true)?
    };
    let mut out = Vec::with_capacity(size.0 * size.1 * 4);
    for y in 0..size.1 {
        for x in 0..size.0 {
            let (sx, sy) = ((x * w / size.0).min(w - 1), (y * h / size.1).min(h - 1));
            out.extend_from_slice(&rgba[(sy * w + sx) * 4..][..4]);
        }
    }
    Some(GraphPicture::from_bytes(size.0, size.1, &out))
}

/// The picture of `viewer`'s file at `at` seconds: its frame there, or for a moment
/// between two of its `fps` frames, the two made into one as `retime` says.
/// Where a video clip's pictures come from: Windows' own decoders, or FFmpeg for the
/// files Windows cannot read.
pub enum Pictures {
    Windows(Viewer),
    Ffmpeg(crate::ffmpeg::Reader),
}

impl Pictures {
    /// Windows' decoders for `file` within `most`, or FFmpeg's when Windows cannot open it.
    pub fn open(file: &Path, most: (u32, u32)) -> Option<Pictures> {
        Viewer::open_within(file, most).map(Pictures::Windows).or_else(|| crate::ffmpeg::Reader::open(file, most).map(Pictures::Ffmpeg))
    }

    pub fn frame_mode(&mut self, at: Duration, exact: bool) -> Option<(usize, usize, Vec<u8>)> {
        match self {
            Pictures::Windows(viewer) => viewer.frame_mode(at, exact),
            Pictures::Ffmpeg(reader) => reader.frame(at),
        }
    }
}

fn between_frames(viewer: &mut Pictures, at: f32, fps: f32, retime: Retime, exact: bool) -> Option<(usize, usize, Vec<u8>)> {
    let place = at * fps;
    let toward = place - place.floor();
    if retime == Retime::Nearest || fps <= 0.0 || !(0.02..=0.98).contains(&toward) {
        return viewer.frame_mode(Duration::from_secs_f32(at), exact);
    }
    let frame_at = |n: f32| Duration::from_secs_f32(((place.floor() + n + 0.25) / fps).max(0.0));
    let first = viewer.frame_mode(frame_at(0.0), true)?;
    let Some(second) = viewer.frame_mode(frame_at(1.0), true).filter(|s| s.0 == first.0 && s.1 == first.1) else { return Some(first) };
    let (w, h) = (first.0, first.1);
    let made = match retime {
        Retime::Flow => flow(&first.2, &second.2, w, h, toward),
        _ => blend(&first.2, &second.2, toward),
    };
    Some((w, h, made))
}

enum Frame {
    Narrow(Vec<u8>),
    Wide(Vec<u16>),
}

enum Canvas {
    Narrow(Vec<u8>),
    Wide(Vec<f32>),
}

/// Draws a timeline's pictures, keeping the files it has open and its compositor from
/// one picture to the next.
#[derive(Default)]
pub struct Renderer {
    deep: bool,
    hdr: bool,
    deep_viewers: HashMap<PathBuf, Option<crate::ffmpeg::Reader>>,
    viewers: HashMap<PathBuf, Option<Pictures>>,
    photos: HashMap<PathBuf, Option<(usize, usize, Vec<u8>)>>,
    luts: HashMap<PathBuf, Option<Lut>>,
    toned: HashMap<u64, (PathBuf, Lut)>,
    inputs: HashMap<(SourceColour, bool, bool), (PathBuf, Lut)>,
    view: Option<Lut>,
    settled: HashMap<PathBuf, (f32, Vec<u8>)>,
    filters: HashMap<(PathBuf, String, usize), Box<dyn Filter>>,
    cutouts: HashMap<PathBuf, Option<Cutout>>,
    gpu: Option<Compositor>,
}

fn tone_key(lut: Option<&PathBuf>, strength: f32, tone: &Tone) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    lut.hash(&mut hasher);
    strength.to_bits().hash(&mut hasher);
    let wheels = tone.wheels;
    let curves = &tone.curves;
    let points = [&curves.master, &curves.red, &curves.green, &curves.blue].into_iter().flat_map(|c| c.0.iter().copied().chain([[f32::NAN; 2]]));
    for value in [wheels.lift, wheels.gamma, wheels.gain].into_iter().flatten().chain(points.flatten()) {
        value.to_bits().hash(&mut hasher);
    }
    hasher.finish()
}

impl Renderer {
    /// A renderer for an export: log and HDR footage read at 16 bits a channel through
    /// FFmpeg, and with `hdr`, their light past white kept for an HDR file.
    pub fn for_export(hdr: bool) -> Renderer {
        Renderer { deep: true, hdr, ..Renderer::default() }
    }

    /// The key of the one table `lut` at `strength` and then `tone` come to, baked now
    /// if it was not yet.
    fn bake(&mut self, lut: Option<&PathBuf>, strength: f32, tone: &Tone) -> u64 {
        let key = tone_key(lut, strength, tone);
        if !self.toned.contains_key(&key) {
            let base = lut.and_then(|file| self.luts.get(file)).and_then(Option::as_ref);
            let baked = tone.baked(base, strength);
            self.toned.insert(key, (PathBuf::from(format!("tone:{key:016x}")), baked));
        }
        key
    }

    /// The timeline's picture at `t` seconds on a `width` × `height` canvas, with
    /// `exact` asking for the very frame rather than the nearest key frame, and the
    /// file of a clip under `t` that could not be opened (a photo Windows cannot read,
    /// or a video without a decoder for its codec). Fails only when Direct3D cannot
    /// start.
    pub fn render(&mut self, timeline: &TimelineSpec, t: f32, width: usize, height: usize, exact: bool) -> std::result::Result<(Vec<u8>, Option<PathBuf>), String> {
        let (mut canvas, missing) = self.draw_narrow(timeline, t, width, height, exact)?;
        if timeline.aces {
            let view = self.view.get_or_insert_with(crate::fx::aces_view_table);
            for pixel in canvas.chunks_exact_mut(4) {
                let shown = view.sample([pixel[0], pixel[1], pixel[2]].map(|v| f32::from(v) / 255.0));
                for k in 0..3 {
                    pixel[k] = (shown[k] * 255.0).round() as u8;
                }
            }
        }
        for tc in &timeline.text_clips {
            if t >= tc.timeline_start && t < tc.timeline_start + tc.duration {
                composite_text(&mut canvas, width, height, &tc.overlay.at(t - tc.timeline_start, tc.duration));
            }
        }
        Ok((canvas, missing))
    }

    /// `render` in floating point, four floats a pixel, with what is brighter than
    /// white kept above 1 for an HDR file.
    pub fn render_wide(&mut self, timeline: &TimelineSpec, t: f32, width: usize, height: usize, exact: bool) -> std::result::Result<(Vec<f32>, Option<PathBuf>), String> {
        let (canvas, missing) = self.draw(timeline, t, width, height, exact, true)?;
        let mut canvas = match canvas {
            Canvas::Wide(canvas) => canvas,
            Canvas::Narrow(bytes) => bytes.iter().map(|v| f32::from(*v) / 255.0).collect(),
        };
        if timeline.aces {
            let view = self.view.get_or_insert_with(crate::fx::aces_view_table);
            for pixel in canvas.chunks_exact_mut(4) {
                let shown = view.sample([pixel[0], pixel[1], pixel[2]]);
                pixel[..3].copy_from_slice(&shown);
            }
        }
        let texts: Vec<_> = timeline.text_clips.iter().filter(|tc| t >= tc.timeline_start && t < tc.timeline_start + tc.duration).collect();
        if !texts.is_empty() {
            let before: Vec<u8> = canvas.iter().map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8).collect();
            let mut lettered = before.clone();
            for tc in texts {
                composite_text(&mut lettered, width, height, &tc.overlay.at(t - tc.timeline_start, tc.duration));
            }
            for ((pixel, was), now) in canvas.chunks_exact_mut(4).zip(before.chunks_exact(4)).zip(lettered.chunks_exact(4)) {
                if was != now {
                    pixel.iter_mut().zip(now).for_each(|(v, n)| *v = f32::from(*n) / 255.0);
                }
            }
        }
        Ok((canvas, missing))
    }

    fn draw_narrow(&mut self, timeline: &TimelineSpec, t: f32, width: usize, height: usize, exact: bool) -> std::result::Result<(Vec<u8>, Option<PathBuf>), String> {
        let (canvas, missing) = self.draw(timeline, t, width, height, exact, false)?;
        let canvas = match canvas {
            Canvas::Narrow(bytes) => bytes,
            Canvas::Wide(floats) => floats.iter().map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8).collect(),
        };
        Ok((canvas, missing))
    }

    /// A frame of `clip`'s file at 16 bits a channel, when it is log or HDR footage
    /// read for an export and nothing worked out on the processor needs it at 8.
    fn deep_frame(&mut self, clip: &VideoClipSpec, at: f32, most: (u32, u32), exact: bool) -> Option<(usize, usize, Vec<u16>)> {
        let worked_on_processor = !clip.correction.is_neutral() || clip.filters.iter().any(|s| s.enabled) || clip.cutout.is_some() || clip.graph.is_some() || clip.effects.denoise_time > 0.0 || (exact && clip.retime != Retime::Nearest);
        if !self.deep || clip.source_colour == SourceColour::Rec709 || clip.is_photo || clip.nested.is_some() || worked_on_processor {
            return None;
        }
        let reader = self.deep_viewers.entry(clip.path.clone()).or_insert_with(|| crate::ffmpeg::Reader::open_wide(&clip.path, most));
        reader.as_mut()?.frame_wide(Duration::from_secs_f32(at.max(0.0)))
    }

    /// The timeline's layers drawn, before its text and its output transform.
    fn draw(&mut self, timeline: &TimelineSpec, t: f32, width: usize, height: usize, exact: bool, wide: bool) -> std::result::Result<(Canvas, Option<PathBuf>), String> {
        let mut undecodable = None;
        let mut pictures = Vec::new();
        if self.toned.len() >= 48 {
            self.toned.clear();
        }
        for (clip, shape) in timeline.drawn_at(t) {
            let local_t = (t - clip.timeline_start).clamp(0.0, (clip.duration - 1e-3).max(0.0));
            let deep = self.deep_frame(clip, (clip.source_start + clip.speed.offset(local_t, clip.duration)).max(0.0), (width as u32, height as u32), exact);
            let raw = if deep.is_some() {
                None
            } else if let Some(inner) = &clip.nested {
                let inner_t = clip.source_start + clip.speed.offset(local_t, clip.duration);
                let (rgba, missing) = if timeline.aces { self.draw_narrow(inner, inner_t, width, height, exact)? } else { self.render(inner, inner_t, width, height, exact)? };
                if missing.is_some() {
                    undecodable = missing;
                }
                Some((width, height, rgba))
            } else if clip.is_photo {
                self.photos.entry(clip.path.clone()).or_insert_with(|| load_photo(&clip.path, Some((width as u32, height as u32))).ok()).clone()
            } else {
                let file = clip.proxy.as_ref().unwrap_or(&clip.path);
                let at = (clip.source_start + clip.speed.offset(local_t, clip.duration)).max(0.0);
                let most = (width as u32, height as u32);
                let retime = if exact { clip.retime } else { Retime::Nearest };
                let source = self.viewers.entry(file.clone()).or_insert_with(|| Pictures::open(file, most));
                let found = source.as_mut().and_then(|v| between_frames(v, at, clip.fps, retime, exact));
                if found.is_none() && matches!(source, Some(Pictures::Windows(_))) {
                    *source = crate::ffmpeg::Reader::open(file, most).map(Pictures::Ffmpeg);
                    source.as_mut().and_then(|v| between_frames(v, at, clip.fps, retime, exact))
                } else {
                    found
                }
            };
            let raw = match raw {
                Some((w, h, rgba)) if !clip.correction.is_neutral() => Some(clip.correction.apply(w, h, &rgba)),
                raw => raw,
            };
            let (w, h, mut frame) = match (deep, raw) {
                (Some((w, h, words)), _) => (w, h, Frame::Wide(words)),
                (None, Some((w, h, rgba))) => (w, h, Frame::Narrow(rgba)),
                (None, None) => {
                    undecodable = Some(clip.path.clone());
                    continue;
                }
            };
            if let Frame::Narrow(taken) = &mut frame {
                let mut rgba = std::mem::take(taken);
                for (n, slot) in clip.filters.iter().enumerate().filter(|(_, s)| s.enabled) {
                    let key = (slot.path.clone(), slot.id.clone(), n);
                    if !self.filters.contains_key(&key) {
                        let Ok((filter, _)) = open_filter(slot.format, &slot.path, &slot.id) else { continue };
                        self.filters.insert(key.clone(), filter);
                    }
                    if let Some(filter) = self.filters.get_mut(&key) {
                        let at = f64::from(clip.source_start + clip.speed.offset(local_t, clip.duration));
                        slot.params.iter().for_each(|p| filter.set(p.id, crate::plugins::value_at(&slot.keys, p.id, at, p.value)));
                        filter.apply(at, &mut rgba, w, h);
                    }
                }
                if let Some(model) = &clip.cutout
                    && let Some(cutout) = self.cutouts.entry(model.clone()).or_insert_with(|| Cutout::open(model).ok())
                    && let Ok(alpha) = cutout.alpha(&rgba, w, h)
                {
                    for (pixel, kept) in rgba.chunks_exact_mut(4).zip(alpha) {
                        pixel[3] = ((u16::from(pixel[3]) * u16::from(kept)) / 255) as u8;
                    }
                }
                if let Some(graph) = &clip.graph {
                    let at = clip.source_start + clip.speed.offset(local_t, clip.duration);
                    let (photos, viewers) = (&mut self.photos, &mut self.viewers);
                    let mut media = |path: &Path| graph_media(photos, viewers, path, at, (w, h));
                    rgba = graph.evaluate(&GraphPicture::from_bytes(w, h, &rgba), &mut media).to_bytes();
                }
                if clip.effects.denoise_time > 0.0 && !clip.is_photo && clip.nested.is_none() {
                    let at = clip.source_start + clip.speed.offset(local_t, clip.duration);
                    if let Some((before, previous)) = self.settled.get(&clip.path)
                        && previous.len() == rgba.len()
                        && (at - before).abs() > 1e-4
                        && (at - before).abs() < 0.1
                    {
                        steady(previous, &mut rgba, clip.effects.denoise_time);
                    }
                    if self.settled.len() >= 8 && !self.settled.contains_key(&clip.path) {
                        self.settled.clear();
                    }
                    self.settled.insert(clip.path.clone(), (at, rgba.clone()));
                }
                *taken = rgba;
            }
            if let Some(file) = &clip.lut {
                self.luts.entry(file.clone()).or_insert_with(|| Lut::read(file).ok());
            }
            let primary = (!clip.tone.is_neutral()).then(|| self.bake(clip.lut.as_ref(), clip.lut_strength, &clip.tone));
            let nodes: Vec<(usize, u64)> = clip.nodes.iter().enumerate().filter(|(_, n)| n.enabled).take(MAX_NODES).map(|(i, n)| (i, self.bake(None, 1.0, &n.tone))).collect();
            let mut transform = transform_at(clip.transform, &clip.keys, clip.source_start + clip.speed.offset(local_t, clip.duration));
            let mut lift = 0.0;
            if let Some((footage, hold, even)) = &clip.footage {
                let at = clip.source_start + clip.speed.offset(local_t, clip.duration);
                let (shift, zoom) = footage.steadying(at, *hold);
                let fit = (width as f32 / w.max(1) as f32).min(height as f32 / h.max(1) as f32);
                transform.scale *= zoom;
                transform.x += shift[0] * w as f32 * fit * transform.scale / width.max(1) as f32;
                transform.y += shift[1] * h as f32 * fit * transform.scale / height.max(1) as f32;
                if *even {
                    lift = footage.deflicker(at);
                }
            }
            transform.x += shape.shift;
            let opacity = transform.opacity * clip.effects.fade_at(local_t, clip.duration) * shape.opacity;
            let source = clip.source_start + clip.speed.offset(local_t, clip.duration);
            let aces = timeline.aces;
            let open = self.hdr && !aces;
            if (clip.source_colour != SourceColour::Rec709 || aces) && !(aces && clip.nested.is_some()) {
                let colour = clip.source_colour;
                self.inputs.entry((colour, aces, open)).or_insert_with(|| {
                    let table = if aces {
                        colour.aces_table()
                    } else if open {
                        colour.open_table()
                    } else {
                        colour.table()
                    };
                    (PathBuf::from(format!("input:{colour:?}:{aces}:{open}")), table)
                });
            }
            let dip = clip.effects.dip_at(local_t, clip.duration).map_or([0.0; 4], |([r, g, b], amount)| [r, g, b, amount]);
            pictures.push((w, h, frame, transform, opacity, shape.crop, clip, primary, nodes, source, lift, dip));
        }
        let gpu = match &mut self.gpu {
            Some(gpu) => gpu,
            None => self.gpu.insert(Compositor::new().map_err(|e| format!("Direct3D could not start: {}", e.message()))?),
        };
        let (luts, toned, inputs) = (&self.luts, &self.toned, &self.inputs);
        let open = self.hdr && !timeline.aces;
        let layers: Vec<Layer> = pictures
            .iter()
            .map(|(w, h, frame, transform, opacity, crop, clip, primary, nodes, source, lift, dip)| {
                let baked = primary.and_then(|key| toned.get(&key)).map(|(key, lut)| (key.as_path(), lut));
                let lut = baked.or_else(|| clip.lut.as_deref().and_then(|file| Some((file, luts.get(file)?.as_ref()?))));
                let strength = if baked.is_some() { 1.0 } else { clip.lut_strength };
                let mut node_looks = [None; MAX_NODES];
                for (slot, (index, key)) in nodes.iter().enumerate() {
                    let node = &clip.nodes[*index];
                    node_looks[slot] = toned.get(key).map(|(key, lut)| NodeLook { lut: (key.as_path(), lut), qualifier: node.qualifier, window: node.window_at(*source), parallel: node.parallel, show_mask: clip.show_mask == Some(*index) });
                }
                let input = if timeline.aces && clip.nested.is_some() { None } else { inputs.get(&(clip.source_colour, timeline.aces, open)).map(|(key, table)| (key.as_path(), table)) };
                let grade = ColorGrade { exposure: clip.grade.exposure + lift, ..clip.grade };
                let look = Look { grade, effects: clip.effects, lut, lut_strength: strength, nodes: node_looks, input, keyer: clip.keyer, matte: clip.matte, show_matte: clip.show_matte, dip: *dip };
                let pixels = match frame {
                    Frame::Narrow(bytes) => Pixels::Narrow(bytes),
                    Frame::Wide(words) => Pixels::Wide(words),
                };
                Layer { pixels, width: *w, height: *h, transform: *transform, opacity: *opacity, crop: *crop, look }
            })
            .collect();
        let failed = |e: windows::core::Error| format!("Could not draw the picture: {}", e.message());
        let canvas = if wide { Canvas::Wide(gpu.compose_wide(&layers, (width, height), timeline.background).map_err(failed)?) } else { Canvas::Narrow(gpu.compose(&layers, (width, height), timeline.background).map_err(failed)?) };
        Ok((canvas, undecodable))
    }
}

/// Exports a single composited frame at `at_secs` to PNG or JPG. It never replaces a
/// file that is already at `output`.
pub fn export_still_frame(timeline: &TimelineSpec, at_secs: f32, width: u32, height: u32, output: &Path, jpeg: bool) -> std::result::Result<PathBuf, String> {
    if output.exists() {
        return Err(format!("{} already exists", file_name(output)));
    }
    let (rgba, undecodable) = Renderer::default().render(timeline, at_secs, width as usize, height as usize, true)?;
    if let Some(path) = undecodable {
        return Err(format!("Could not decode {}", file_name(&path)));
    }
    if let Some(parent) = output.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    save_picture(output, width, height, &rgba, jpeg).map_err(|e| format!("Could not save image: {}", e.message()))?;
    Ok(output.to_path_buf())
}

/// Exports the full timeline according to `config`. It never replaces a file that is
/// already at the output path, and a cancelled or failed export leaves no file.
pub fn export_timeline(
    timeline: &TimelineSpec,
    config: &ExportConfig,
    at_secs: f32,
    progress: impl Fn(f32),
    cancel: Arc<AtomicBool>,
) -> std::result::Result<PathBuf, String> {
    if let Some(parent) = config.output_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let width = (config.width & !1).max(2);
    let height = (config.height & !1).max(2);

    if config.format.is_image() {
        progress(0.2);
        let out = export_still_frame(timeline, at_secs, width, height, &config.output_path, config.format == ExportFormat::Jpg)?;
        progress(1.0);
        return Ok(out);
    }

    let duration = timeline.duration();
    if duration <= 0.01 {
        return Err("Timeline is empty — add at least one clip before exporting.".to_owned());
    }

    if !config.include_video || config.format == ExportFormat::Wav {
        progress(0.1);
        let mixed = mixed_for(timeline, config)?;
        write_wav(&config.output_path, &mixed).map_err(|e| format!("Could not write audio file: {e}"))?;
        progress(1.0);
        return Ok(config.output_path.clone());
    }

    let fps = config.fps.clamp(1, 240);
    let total_frames = ((duration as f64) * fps as f64).ceil().max(1.0) as u64;
    if let Some(kind) = config.format.intermediate() {
        if config.output_path.exists() {
            return Err(format!("{} already exists", file_name(&config.output_path)));
        }
        let mut writer = Writer::create(&config.output_path, kind, (width, height), fps, &mixed_for(timeline, config)?)?;
        let hdr = matches!(kind, Intermediate::ProResHdr(_));
        let mut renderer = Renderer::for_export(hdr);
        for frame_idx in 0..total_frames {
            if cancel.load(Relaxed) {
                drop(writer);
                let _ = std::fs::remove_file(&config.output_path);
                return Err("Export cancelled.".to_owned());
            }
            let t = frame_idx as f32 / fps as f32;
            let undecodable = if hdr {
                let (picture, undecodable) = renderer.render_wide(timeline, t, width as usize, height as usize, true)?;
                writer.push_wide(&picture)?;
                undecodable
            } else {
                let (rgba, undecodable) = renderer.render(timeline, t, width as usize, height as usize, true)?;
                writer.push(&rgba)?;
                undecodable
            };
            if let Some(path) = undecodable {
                drop(writer);
                let _ = std::fs::remove_file(&config.output_path);
                return Err(format!("Could not decode {}", file_name(&path)));
            }
            progress(((frame_idx + 1) as f32 / total_frames as f32) * 0.95);
        }
        writer.finish()?;
        progress(1.0);
        return Ok(config.output_path.clone());
    }
    let container = if config.format == ExportFormat::Mov { Container::Mov } else { Container::Mp4 };
    if config.output_path.exists() {
        return Err(format!("{} already exists", file_name(&config.output_path)));
    }
    let mut video = OfflineVideo::create(&config.output_path, container, config.codec, (width, height), fps, config.bitrate_kbps, config.rate_control, &mixed_for(timeline, config)?)?;

    let mut renderer = Renderer::for_export(false);
    for frame_idx in 0..total_frames {
        if cancel.load(Relaxed) {
            return Err("Export cancelled.".to_owned());
        }
        let t = frame_idx as f32 / fps as f32;
        let (rgba, undecodable) = renderer.render(timeline, t, width as usize, height as usize, true)?;
        if let Some(path) = undecodable {
            return Err(format!("Could not decode {}", file_name(&path)));
        }
        video.push(&rgba)?;
        progress(((frame_idx + 1) as f32 / total_frames as f32) * 0.92);
    }
    video.finish()?;
    progress(1.0);
    Ok(config.output_path.clone())
}

fn write_wav(path: &Path, samples: &[[f32; 2]]) -> std::io::Result<()> {
    let written = write_wav_data(BufWriter::new(File::create_new(path)?), samples);
    if written.is_err() {
        let _ = std::fs::remove_file(path);
    }
    written
}

fn write_wav_data(mut f: BufWriter<File>, samples: &[[f32; 2]]) -> std::io::Result<()> {
    let data_bytes = (samples.len() * 4) as u32;
    f.write_all(b"RIFF")?;
    f.write_all(&(36 + data_bytes).to_le_bytes())?;
    f.write_all(b"WAVEfmt ")?;
    f.write_all(&16u32.to_le_bytes())?;
    f.write_all(&1u16.to_le_bytes())?;
    f.write_all(&2u16.to_le_bytes())?;
    f.write_all(&RATE.to_le_bytes())?;
    f.write_all(&(RATE * 4).to_le_bytes())?;
    f.write_all(&4u16.to_le_bytes())?;
    f.write_all(&16u16.to_le_bytes())?;
    f.write_all(b"data")?;
    f.write_all(&data_bytes.to_le_bytes())?;
    for s in samples {
        let l = (s[0].clamp(-1.0, 1.0) * 32767.0) as i16;
        let r = (s[1].clamp(-1.0, 1.0) * 32767.0) as i16;
        f.write_all(&l.to_le_bytes())?;
        f.write_all(&r.to_le_bytes())?;
    }
    f.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fx::{Curve, Curves, TextOverlay};

    #[test]
    fn both_clips_are_drawn_across_a_transition() {
        let clip = |start: f32, transition: Option<(TransitionKind, f32)>| VideoClipSpec {
            path: PathBuf::from(format!("{start}.png")),
            is_photo: true,
            timeline_start: start,
            source_start: 0.0,
            duration: 2.0,
            audio_linked: false,
            volume: 1.0,
            muted: false,
            grade: ColorGrade::default(),
            effects: Effects::default(),
            sound_fades: (0.0, 0.0),
            duck: Duck::Off,
            transform: Transform::default(),
            track: 0,
            keys: Vec::new(),
            transition,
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
            correction: Correction::default(),
            footage: None,
            fps: 0.0,
            route: None,
            audio_streams: 1,
            speed: Speed::default(),
            proxy: None,
            nested: None,
        };
        let timeline = TimelineSpec { video_clips: vec![clip(0.0, None), clip(2.0, Some((TransitionKind::Dissolve, 1.0)))], ..TimelineSpec::default() };
        let drawn = |t: f32| timeline.drawn_at(t).iter().map(|(c, shape)| (c.timeline_start, (shape.opacity * 10.0).round())).collect::<Vec<_>>();
        assert_eq!(drawn(1.4), [(0.0, 10.0)]);
        assert_eq!(drawn(1.6), [(0.0, 10.0), (2.0, 1.0)]);
        assert_eq!(drawn(2.4), [(0.0, 10.0), (2.0, 9.0)]);
        assert_eq!(drawn(2.6), [(2.0, 10.0)]);
    }

    #[test]
    fn a_changed_plugin_setting_or_route_is_heard_at_once() {
        let slot = |value: f64| PluginSlot { path: PathBuf::from("a.clap"), id: "a".to_owned(), name: "A".to_owned(), params: vec![crate::plugins::Param { id: 7, name: "Gain".to_owned(), min: 0.0, max: 2.0, value }], ..PluginSlot::default() };
        let mut timeline = TimelineSpec { effects: vec![slot(0.25)], ..TimelineSpec::default() };
        let before = timeline.audio_fingerprint();
        timeline.effects[0].params[0].value = 0.5;
        assert_ne!(timeline.audio_fingerprint(), before);
        let before = timeline.audio_fingerprint();
        timeline.chains.push(ChainSpec { slots: vec![slot(1.0)], into: None });
        assert_ne!(timeline.audio_fingerprint(), before);
        let mut cache = SoundCache::new();
        assert_eq!(mix_with_inserts(&timeline, &mut cache), (Vec::new(), Vec::new()), "nothing to mix, nothing loaded");
    }

    #[test]
    fn a_clip_with_its_background_removed_shows_what_is_under_it_there() {
        let model = crate::cutout::test_model();
        if !model.is_file() || crate::cutout::runtime_dir().is_none() {
            return;
        }
        let _ = unsafe { windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED) };
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/cutout-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (w, h) = (256usize, 256usize);
        let mut picture = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let (dx, dy) = (x as f32 - 128.0, y as f32 - 100.0);
                let figure = dx * dx + dy * dy < 30.0 * 30.0 || ((y as f32) > 130.0 && dx.abs() < 55.0 + (y as f32 - 130.0) * 0.3);
                let colour = if figure { [40, 60, 140, 255] } else { [200, 205, 210, 255] };
                picture[(y * w + x) * 4..][..4].copy_from_slice(&colour);
            }
        }
        let photo = dir.join("figure.png");
        save_picture(&photo, w as u32, h as u32, &picture, false).unwrap();
        let clip = VideoClipSpec { path: photo, is_photo: true, timeline_start: 0.0, source_start: 0.0, duration: 1.0, audio_linked: false, volume: 1.0, muted: false, grade: ColorGrade::default(), effects: Effects::default(), sound_fades: (0.0, 0.0), duck: Duck::Off, transform: Transform::default(), track: 0, keys: Vec::new(), transition: None, lut: None, lut_strength: 1.0, tone: Tone::default(), nodes: Vec::new(), show_mask: None, source_colour: SourceColour::Rec709, keyer: None, matte: None, show_matte: false, retime: Retime::Nearest, filters: Vec::new(), cutout: Some(model), graph: None, correction: Correction::default(), footage: None, fps: 0.0, route: None, audio_streams: 1, speed: Speed::default(), proxy: None, nested: None };
        let timeline = TimelineSpec { video_clips: vec![clip], background: Background::Black, ..TimelineSpec::default() };
        let (rgba, _) = Renderer::default().render(&timeline, 0.5, w, h, true).unwrap();
        let at = |x: usize, y: usize| rgba[(y * w + x) * 4..][..3].iter().map(|v| u32::from(*v)).sum::<u32>();
        assert!(at(10, 20) < at(128, 220) || at(10, 20) < 300, "the wall goes dark, the figure stays: {} vs {}", at(10, 20), at(128, 220));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_prores_master_is_written_and_read_back_through_ffmpeg() {
        if !crate::ffmpeg::available() {
            return;
        }
        let _ = unsafe { windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED) };
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/prores-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let photo = dir.join("green.png");
        save_picture(&photo, 64, 36, &[0, 200, 0, 255].repeat(64 * 36), false).unwrap();
        let still = VideoClipSpec { path: photo, is_photo: true, timeline_start: 0.0, source_start: 0.0, duration: 0.5, audio_linked: false, volume: 1.0, muted: false, grade: ColorGrade::default(), effects: Effects::default(), sound_fades: (0.0, 0.0), duck: Duck::Off, transform: Transform::default(), track: 0, keys: Vec::new(), transition: None, lut: None, lut_strength: 1.0, tone: Tone::default(), nodes: Vec::new(), show_mask: None, source_colour: SourceColour::Rec709, keyer: None, matte: None, show_matte: false, retime: Retime::Nearest, filters: Vec::new(), cutout: None, graph: None, correction: Correction::default(), footage: None, fps: 0.0, route: None, audio_streams: 1, speed: Speed::default(), proxy: None, nested: None };
        let timeline = TimelineSpec { video_clips: vec![still.clone()], background: Background::Black, ..TimelineSpec::default() };
        let out = dir.join("master.mov");
        let config = ExportConfig { output_path: out.clone(), include_video: true, width: 128, height: 72, bitrate_kbps: 0, rate_control: RateControl::Vbr, codec: Codec::H264, format: ExportFormat::ProRes, fps: 25, loudness_target: None };
        export_timeline(&timeline, &config, 0.0, |_| {}, Arc::new(AtomicBool::new(false))).unwrap();
        let probe = crate::ffmpeg::probe(&out).unwrap();
        assert_eq!(probe.size, (128, 72));
        let from_master = TimelineSpec { video_clips: vec![VideoClipSpec { path: out.clone(), is_photo: false, fps: 25.0, ..still.clone() }], background: Background::Black, ..TimelineSpec::default() };
        let (rgba, missing) = Renderer::default().render(&from_master, 0.2, 128, 72, true).unwrap();
        assert_eq!(missing, None, "the master is read, through FFmpeg if Windows cannot");
        let px = &rgba[(36 * 128 + 64) * 4..][..3];
        assert!(px[1] > 170 && px[0] < 40 && px[2] < 40, "green comes back: {px:?}");

        let bright = TimelineSpec { video_clips: vec![VideoClipSpec { grade: ColorGrade { exposure: 1.5, ..ColorGrade::default() }, ..still.clone() }], background: Background::Black, ..TimelineSpec::default() };
        let hdr = dir.join("hdr.mov");
        export_timeline(&bright, &ExportConfig { output_path: hdr.clone(), format: ExportFormat::HdrPq, ..config }, 0.0, |_| {}, Arc::new(AtomicBool::new(false))).unwrap();
        let from_hdr = TimelineSpec { video_clips: vec![VideoClipSpec { path: hdr, is_photo: false, fps: 25.0, source_colour: SourceColour::Pq, ..still }], background: Background::Black, ..TimelineSpec::default() };
        let (wide, missing) = Renderer::for_export(true).render_wide(&from_hdr, 0.2, 128, 72, true).unwrap();
        assert_eq!(missing, None);
        let px = &wide[(36 * 128 + 64) * 4..][..3];
        assert!(px[1] > 1.9 && px[1] < 2.5 && px[0] < 0.4 && px[2] < 0.4, "the green graded past white comes back from the HDR master at its light: {px:?}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_still_frame_draws_its_layers_where_they_were_put() {
        let _ = unsafe { windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED) };
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/still-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let photo = dir.join("red.png");
        save_picture(&photo, 64, 36, &[255, 0, 0, 255].repeat(64 * 36), false).unwrap();
        let clip = |transform: Transform| VideoClipSpec {
            path: photo.clone(),
            is_photo: true,
            timeline_start: 0.0,
            source_start: 0.0,
            duration: 2.0,
            audio_linked: false,
            volume: 1.0,
            muted: false,
            grade: ColorGrade::default(),
            effects: Effects::default(),
            sound_fades: (0.0, 0.0),
            duck: Duck::Off,
            transform,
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
            correction: Correction::default(),
            footage: None,
            fps: 0.0,
            route: None,
            audio_streams: 1,
            speed: Speed::default(),
            proxy: None,
            nested: None,
        };
        let timeline = TimelineSpec {
            video_clips: vec![clip(Transform { scale: 0.5, x: 0.25, ..Transform::default() })],
            audio_clips: Vec::new(),
            text_clips: Vec::new(),
            background: Background::White,
            effects: Vec::new(),
            chains: Vec::new(),
            aces: false,
        };
        let out = dir.join("still.png");
        export_still_frame(&timeline, 1.0, 160, 90, &out, false).unwrap();
        let (w, _, pixels) = load_photo(&out, None).unwrap();
        let at = |x: usize, y: usize| pixels[(y * w + x) * 4..][..3].to_vec();
        assert_eq!(at(40, 45), [255, 0, 0], "the photo, half size, a quarter of the way across");
        assert_eq!(at(120, 45), [255, 255, 255], "the white background beside it");

        let inner = TimelineSpec { video_clips: vec![clip(Transform::default())], background: Background::Black, ..TimelineSpec::default() };
        let nest = VideoClipSpec { nested: Some(Box::new(inner)), is_photo: false, ..clip(Transform { scale: 0.5, x: 0.75, ..Transform::default() }) };
        let outer = TimelineSpec { video_clips: vec![nest], background: Background::White, ..TimelineSpec::default() };
        let nested_out = dir.join("nested.png");
        export_still_frame(&outer, 1.0, 160, 90, &nested_out, false).unwrap();
        let (w, _, pixels) = load_photo(&nested_out, None).unwrap();
        let at = |x: usize, y: usize| pixels[(y * w + x) * 4..][..3].to_vec();
        let mut renderer = Renderer::default();
        let toned = |tone: Tone| TimelineSpec { video_clips: vec![VideoClipSpec { tone, ..clip(Transform::default()) }], background: Background::Black, ..TimelineSpec::default() };
        let half_red = Tone { curves: Curves { red: Curve(vec![[1.0, 0.5]]), ..Curves::default() }, ..Tone::default() };
        let (rgba, _) = renderer.render(&toned(half_red), 1.0, 16, 9, true).unwrap();
        assert!((i32::from(rgba[0]) - 128).abs() <= 3 && rgba[1] < 3 && rgba[2] < 3, "the red curve halves the red: {:?}", &rgba[..3]);
        let (rgba, _) = renderer.render(&toned(Tone::default()), 1.0, 16, 9, true).unwrap();
        assert_eq!(&rgba[..3], [255, 0, 0], "and a straight one leaves it");
        let (rgba, _) = renderer.render(&TimelineSpec { aces: true, ..toned(Tone::default()) }, 1.0, 16, 9, true).unwrap();
        assert!(rgba[0] > 150 && rgba[0] < 255 && rgba[1] < 60 && rgba[2] < 60, "through ACES, red is still red, rolled off a little: {:?}", &rgba[..3]);

        let pushed = TimelineSpec { video_clips: vec![VideoClipSpec { grade: ColorGrade { exposure: 1.5, ..ColorGrade::default() }, ..clip(Transform::default()) }], background: Background::Black, ..TimelineSpec::default() };
        let (wide, _) = Renderer::for_export(true).render_wide(&pushed, 1.0, 16, 9, true).unwrap();
        assert!(wide[0] > 2.5, "red graded past white keeps its light for an HDR file: {}", wide[0]);
        assert_eq!(Renderer::default().render(&pushed, 1.0, 16, 9, true).unwrap().0[0], 255);
        let pq = TimelineSpec { video_clips: vec![VideoClipSpec { source_colour: SourceColour::Pq, ..clip(Transform::default()) }], background: Background::Black, ..TimelineSpec::default() };
        let (wide, _) = Renderer::for_export(true).render_wide(&pq, 1.0, 16, 9, true).unwrap();
        assert!(wide[0] > 4.0, "a PQ file's 10,000-nit red stays far past white: {}", wide[0]);
        let (sdr, _) = Renderer::for_export(false).render_wide(&pq, 1.0, 16, 9, true).unwrap();
        assert!(sdr[0] <= 1.0 && sdr[0] > 0.8, "and rolls off below white for SDR: {}", sdr[0]);
        let invert = Path::new("built-in/render-invert.dll");
        crate::frei0r::invert::install(invert);
        let filtered = TimelineSpec { video_clips: vec![VideoClipSpec { filters: vec![FilterSlot { path: invert.to_path_buf(), name: "Test Invert".to_owned(), ..FilterSlot::default() }], ..clip(Transform::default()) }], background: Background::Black, ..TimelineSpec::default() };
        let (rgba, _) = renderer.render(&filtered, 1.0, 16, 9, true).unwrap();
        assert_eq!(&rgba[..3], [0, 255, 255], "a frei0r filter runs on the clip's picture");
        let keys = vec![crate::plugins::ParamKey { at: 0.0, id: 0, value: 0.0 }, crate::plugins::ParamKey { at: 2.0, id: 0, value: 1.0 }];
        let amount = crate::plugins::Param { id: 0, name: "Amount".to_owned(), min: 0.0, max: 1.0, value: 1.0 };
        let keyed = TimelineSpec { video_clips: vec![VideoClipSpec { filters: vec![FilterSlot { path: invert.to_path_buf(), params: vec![amount], keys, ..FilterSlot::default() }], ..clip(Transform::default()) }], background: Background::Black, ..TimelineSpec::default() };
        let (rgba, _) = renderer.render(&keyed, 1.0, 16, 9, true).unwrap();
        assert_eq!(&rgba[..3], [64, 128, 128], "halfway between its keys, it is half on");
        use crate::composite::{Graph, GraphNode, NodeKind};
        let half = Graph {
            nodes: vec![
                GraphNode { id: 0, kind: NodeKind::Clip, inputs: vec![], pos: [0.0; 2] },
                GraphNode { id: 1, kind: NodeKind::Solid { colour: [0.0, 0.0, 1.0, 1.0] }, inputs: vec![], pos: [0.0; 2] },
                GraphNode { id: 2, kind: NodeKind::Merge { blend: crate::fx::Blend::Normal, opacity: 0.5 }, inputs: vec![Some(0), Some(1)], pos: [0.0; 2] },
            ],
            output: 2,
        };
        let graphed = TimelineSpec { video_clips: vec![VideoClipSpec { graph: Some(half), ..clip(Transform::default()) }], background: Background::Black, ..TimelineSpec::default() };
        let (rgba, _) = renderer.render(&graphed, 1.0, 16, 9, true).unwrap();
        assert!((i32::from(rgba[0]) - 128).abs() <= 2 && (i32::from(rgba[2]) - 128).abs() <= 2, "the clip half over blue, by its graph: {:?}", &rgba[..3]);

        let halves = dir.join("halves.png");
        save_picture(&halves, 64, 36, &(0..64 * 36).flat_map(|i| if i % 64 < 32 { [120, 0, 0, 255] } else { [0, 0, 120, 255] }).collect::<Vec<u8>>(), false).unwrap();
        let shaken = Footage { start: 0.0, step: 0.5, drift: vec![[0.0, 0.0], [0.0, 0.0], [0.2, 0.0], [0.0, 0.0], [0.0, 0.0]], light: vec![0.5, 0.5, 0.25, 0.5, 0.5] };
        let steady = |footage: Option<(Footage, f32, bool)>| TimelineSpec { video_clips: vec![VideoClipSpec { path: halves.clone(), footage, ..clip(Transform::default()) }], background: Background::Black, ..TimelineSpec::default() };
        let edge = |rgba: &[u8]| (0..160).find(|x| rgba[(45 * 160 + x) * 4 + 2] > rgba[(45 * 160 + x) * 4]).unwrap_or(160);
        let (plain, _) = renderer.render(&steady(None), 1.0, 160, 90, true).unwrap();
        let (held, _) = renderer.render(&steady(Some((shaken, 1.0, true))), 1.0, 160, 90, true).unwrap();
        assert!(edge(&plain).abs_diff(80) <= 1 && edge(&held) < 65, "the drifted frame is moved back, enlarged: {} then {}", edge(&plain), edge(&held));
        assert!(held[(45 * 160 + 10) * 4] > 160, "the dark frame is brought up to the light around it: {}", held[(45 * 160 + 10) * 4]);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(at(120, 45), [255, 0, 0], "the nested timeline, drawn as one layer, half size, three quarters across");
        assert_eq!(at(40, 45), [255, 255, 255]);
    }

    #[test]
    fn a_clip_dipped_to_black_goes_dark_over_its_last_second() {
        let _ = unsafe { windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED) };
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/dip-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let photo = dir.join("red.png");
        save_picture(&photo, 16, 9, &[255, 0, 0, 255].repeat(16 * 9), false).unwrap();
        let effects = Effects { dip: Some(crate::fx::Dip { colour: crate::fx::DipColour::Black, secs: 1.0 }), ..Effects::default() };
        let clip = VideoClipSpec { path: photo, is_photo: true, timeline_start: 0.0, source_start: 0.0, duration: 2.0, audio_linked: false, volume: 1.0, muted: false, grade: ColorGrade::default(), effects, sound_fades: (0.0, 0.0), duck: Duck::Off, transform: Transform::default(), track: 0, keys: Vec::new(), transition: None, lut: None, lut_strength: 1.0, tone: Tone::default(), nodes: Vec::new(), show_mask: None, source_colour: SourceColour::Rec709, keyer: None, matte: None, show_matte: false, retime: Retime::Nearest, filters: Vec::new(), cutout: None, graph: None, correction: Correction::default(), footage: None, fps: 0.0, route: None, audio_streams: 1, speed: Speed::default(), proxy: None, nested: None };
        let timeline = TimelineSpec { video_clips: vec![clip], background: Background::White, ..TimelineSpec::default() };
        let mut renderer = Renderer::default();
        let (early, _) = renderer.render(&timeline, 0.5, 16, 9, true).unwrap();
        assert_eq!(&early[..3], [255, 0, 0], "before its last second the clip is as it was");
        let (late, _) = renderer.render(&timeline, 1.99, 16, 9, true).unwrap();
        assert!(late[..3].iter().all(|v| *v < 8), "at its end it is black, not the white under it: {:?}", &late[..3]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    #[ignore = "needs a hardware encoder"]
    fn export_synthetic_mp4_succeeds() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/hardware-test");
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("suite-export.mp4");
        let _ = std::fs::remove_file(&out);
        let timeline = TimelineSpec {
            video_clips: Vec::new(),
            audio_clips: Vec::new(),
            text_clips: vec![TextClipSpec { timeline_start: 0.0, duration: 1.0, overlay: TextOverlay::default() }],
            background: Background::Black,
            effects: Vec::new(),
            chains: Vec::new(),
            aces: false,
        };
        let cfg = ExportConfig {
            output_path: out.clone(),
            include_video: true,
            width: 640,
            height: 360,
            bitrate_kbps: 4000,
            rate_control: RateControl::Vbr,
            codec: match std::env::var("KALEIDO_CODEC").as_deref() {
                Ok("hevc") => Codec::Hevc,
                Ok("av1") => Codec::Av1,
                _ => Codec::H264,
            },
            format: ExportFormat::Mp4,
            fps: 30,
            loudness_target: None,
        };
        let res = export_timeline(&timeline, &cfg, 0.0, |_| {}, Arc::new(AtomicBool::new(false)));
        assert!(res.is_ok(), "export failed: {:?}", res.err());
        let meta = std::fs::metadata(&out).expect("output file missing");
        assert!(meta.len() > 1000, "output file too small: {} bytes", meta.len());
        if cfg.codec == Codec::H264 {
            let path = crate::track::track_window(&out, 0.0, 0.5, 1.0, 30.0, [0.5, 0.5], [0.1, 0.1]).expect("Windows decodes its own H.264, so the export can be tracked");
            assert!(path.len() >= 25, "a frame each thirtieth of a second: {}", path.len());
            assert!(path.iter().all(|p| p[1].abs() < 0.02 && p[2].abs() < 0.02), "still text stays put: {path:?}");
            let mut viewer = Pictures::open(&out, (320, 180)).unwrap();
            let (w, h, made) = between_frames(&mut viewer, 0.5 + 1.0 / 60.0, 30.0, Retime::Flow, true).expect("a frame made between two");
            assert_eq!(made.len(), w * h * 4);
            let mut strip = Vec::new();
            crate::strip::filmstrip(&out, 0.25, 4, (104, 58), |i, (w, h, rgba)| {
                strip.push((i, w, h, rgba.len()));
                true
            });
            assert!(strip.len() == 4 && strip.iter().enumerate().all(|(n, &(i, w, h, len))| i == n && w <= 104 && h <= 58 && len == w * h * 4), "four small pictures in order: {strip:?}");
        }
    }
}
