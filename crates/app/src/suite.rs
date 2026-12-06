//! Kaleido Suite's pages: the page dispatch, the project tabs, the multi-track Timeline,
//! the inspector tabs of Spectrum, FX and Focus, and the Export dialog. Studio's frame and
//! inspector are in `studio` and `inspector`.
use crate::{
    keys::{Chord, Command},
    doc::{Aspect, Clip, Doc, PluginTarget, Edge, MediaKind, Pace, SECOND, Transition, paced_drag, timecode, Selection, Span, Ticks, TrackKind, TrackRef, VideoClip, secs, snap_near, ticks},
    kit::{self, *},
    state::{Action, Page, State},
    suite_state::{BitratePreset, Compare, Drag, EditTool, FilterAsk, GradeCopy, LeftTab, LibSection, SourceView, Treated, Treatment, ungraded, Tool, TrackRequest, FORMATS, FRAME_RATES, InspectorTab, JobState, PRESETS, TextPreset, RESOLUTIONS, SuiteState, STRIP_COLUMNS, Strip, free_path, saved_projects, strip_plan, play_range, looped, picture_long_side, VIEWER_ZOOMS, LOUDNESS_TARGETS, BEAT_EVERY, SuiteProject, KeyChannel},
    win,
};
use eframe::egui::*;
use kaleido_engine::{Codec, RateControl};
use kaleido_suite_media::{
    composite::{Graph, GraphNode, NodeKind},
    correct::{Spot, auto_grade},
    filters::{FilterFormat, FilterSlot, folders as filter_folders, installed as installed_filters, slot_for},
    plugins::{PluginFormat, PluginSlot, describe, folders as plugin_folders, installed, open as open_plugin},
    retime::Retime,
    export::{
        ExportConfig, TimelineSpec, Renderer, export_still_frame, export_timeline, mix_timeline_audio_cached,
    },
    fx::{Background, Blend, ColorGrade, Curve, Effects, FILTERS, FONTS, KeyKind, Keyer, MAX_NODES, Node, Qualifier, SourceColour, TextAlign, TextMotion, Tone, Transform, Window, WindowShape, load_photo},
    motion::{Ease, SpeedCurve, TransitionKind},
    beats::beats,
    loudness::{Loudness, measure},
    mix::{SoundCache, Voice, peaks, sound, voices},
    scopes::{histogram, vectorscope, waveform},
    play::{AudioClock, AudioClockState, AudioPlayer},
    strip::filmstrip,
};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::PathBuf,
    sync::{
        Arc,
        atomic::AtomicBool,
        mpsc::{Receiver, Sender, channel},
    },
};

mod inspector;
mod studio;

pub(crate) use inspector::Section;

type Picture = (usize, usize, Vec<u8>);

const STRIP_CELL: (u32, u32) = (104, 58);
const STRIP_BATCH: usize = 8;

pub enum SuiteAsk {
    LoadAsset(PathBuf),
    RenderPreview { t: f32, exact: bool, timeline: TimelineSpec, size: (usize, usize), scopes: bool, before: Option<TimelineSpec>, source: Option<(TimelineSpec, f32, (usize, usize))> },
    Export { job: u64, timeline: TimelineSpec, config: ExportConfig, at_secs: f32, cancel: Arc<AtomicBool> },
    ExportFrame { timeline: TimelineSpec, at_secs: f32, width: u32, height: u32, output: PathBuf, jpeg: bool },
    TrackWindow(TrackRequest),
    MeasureFootage { clip: u64, file: PathBuf, start: f32, end: f32, fps: f32 },
    LoadPlugin(PathBuf, PluginTarget),
    LoadFilter(FilterAsk),
    Captions(TimelineSpec, PathBuf),
    Fetch(PathBuf, String),
}

/// A video whose filmstrip the timeline wants: its file, the file to decode it from (its
/// proxy when it has one) and its length.
pub struct StripAsk {
    pub path: PathBuf,
    pub decode_from: PathBuf,
    pub len_secs: f32,
}

pub enum AudioAsk {
    /// Decodes a file's sound tracks ahead of playing, and measures their waveforms.
    Predecode(PathBuf, usize),
    Play { token: u64, timeline: TimelineSpec, start_secs: f32 },
    /// Goes on playing with the timeline's sound as it now is.
    Remix { timeline: TimelineSpec },
    FindBeats(PathBuf),
    Measure(TimelineSpec),
    Pause,
}

pub enum SuiteFound {
    AssetLoaded { path: PathBuf, found: bool, duration: Option<f32>, size: (u32, u32), fps: f32, audio_tracks: u32, thumb: Option<Picture> },
    Peaks { path: PathBuf, stream: usize, peaks: Arc<[f32]> },
    Beats { path: PathBuf, beats: Vec<f32> },
    Measured(u64, Loudness),
    Preview { picture: Picture, undecodable: bool, scopes: Option<[Picture; 3]>, before: Option<Picture>, source: Option<Picture> },
    JobProgress(u64, f32),
    JobDone(u64, Result<PathBuf, String>),
    FrameDone(Result<PathBuf, String>),
    Tracked { clip: u64, node: usize, path: Result<Vec<[f32; 3]>, String> },
    FootageMeasured { clip: u64, footage: Result<kaleido_suite_media::steady::Footage, String> },
    PluginLoaded(PluginTarget, Result<PluginSlot, String>),
    FilterLoaded(FilterAsk, Result<FilterSlot, String>),
    Captions(Result<Vec<kaleido_suite_media::whisper::Caption>, String>),
    Fetched(Result<PathBuf, String>),
    Codecs(Vec<Codec>),
    /// Pictures `first` onward of a filmstrip of `count` pictures `every` seconds apart.
    StripFrames { path: PathBuf, every: f32, count: usize, first: usize, pictures: Vec<Picture> },
}

pub struct SuiteWorker {
    pub tx: Sender<SuiteAsk>,
    pub strip_tx: Sender<StripAsk>,
    pub audio_tx: Sender<AudioAsk>,
    pub audio_clock: Arc<AudioClock>,
    pub rx: Receiver<SuiteFound>,
}

#[derive(Default)]
struct AudioQueue {
    ctrl: Option<AudioAsk>,
    measures: VecDeque<TimelineSpec>,
    beats: VecDeque<PathBuf>,
    predecodes: VecDeque<(PathBuf, usize)>,
}

impl AudioQueue {
    fn is_empty(&self) -> bool {
        self.ctrl.is_none() && self.measures.is_empty() && self.beats.is_empty() && self.predecodes.is_empty()
    }

    fn push(&mut self, msg: AudioAsk) {
        match (msg, self.ctrl.take()) {
            (AudioAsk::Predecode(path, streams), before) => {
                self.ctrl = before;
                for stream in 0..streams.max(1) {
                    if !self.predecodes.iter().any(|(p, s)| *p == path && *s == stream) {
                        self.predecodes.push_back((path.clone(), stream));
                    }
                }
            }
            (AudioAsk::Measure(timeline), before) => {
                self.ctrl = before;
                self.measures.push_back(timeline);
            }
            (AudioAsk::FindBeats(path), before) => {
                self.ctrl = before;
                self.beats.push_back(path);
            }
            (AudioAsk::Remix { timeline }, Some(AudioAsk::Play { token, start_secs, .. })) => self.ctrl = Some(AudioAsk::Play { token, timeline, start_secs }),
            (ctrl, _) => self.ctrl = Some(ctrl),
        }
    }

    fn next(&mut self) -> Option<AudioAsk> {
        self.ctrl.take().or_else(|| self.measures.pop_front().map(AudioAsk::Measure)).or_else(|| self.beats.pop_front().map(AudioAsk::FindBeats))
    }
}

/// Spawns the background workers: one for media loading, live preview frames, and
/// offline exports, and a dedicated audio thread for pre-decoding, timeline mixing,
/// and clock-synced persistent WASAPI playback so video decoding never delays audio.
pub fn worker(wake: impl Fn() + Send + Sync + 'static) -> SuiteWorker {
    let (tx, rx_in) = channel::<SuiteAsk>();
    let (audio_tx, audio_rx) = channel::<AudioAsk>();
    let (tx_out, rx) = channel::<SuiteFound>();
    let audio_clock = Arc::new(AudioClock::new());
    let wake = Arc::new(wake);

    {
        let clock = audio_clock.clone();
        let wake_audio = wake.clone();
        let tx_peaks = tx_out.clone();
        let _ = std::thread::Builder::new()
            .name("suite-mix".into())
            .spawn(move || {
                let mut sounds = SoundCache::new();
                let mut player: Option<AudioPlayer> = None;
                let mut asks = AudioQueue::default();
                let frames = |secs: f32| ((secs.max(0.0) as f64) * 48_000.0).round() as usize;
                loop {
                    if asks.is_empty() {
                        match audio_rx.recv() {
                            Ok(msg) => asks.push(msg),
                            Err(_) => break,
                        }
                    }
                    for msg in audio_rx.try_iter() {
                        asks.push(msg);
                    }
                    if !player.as_ref().is_some_and(AudioPlayer::is_alive) {
                        player = Some(AudioPlayer::new(clock.clone()));
                    }
                    let live = player.as_ref().filter(|p| p.is_alive());
                    match asks.next() {
                        Some(AudioAsk::Play { token, timeline, start_secs }) => {
                            let voices: Arc<[Voice]> = voices(&timeline, &mut sounds).into();
                            let (start, end) = (frames(start_secs), frames(timeline.duration()));
                            match live {
                                Some(player) if voices.iter().any(|v| v.end() > start) => player.play(token, voices, start, end, timeline.inserts()),
                                _ => {
                                    if let Some(player) = live {
                                        player.silence();
                                    }
                                    clock.set_no_audio(token);
                                }
                            }
                            wake_audio();
                        }
                        Some(AudioAsk::Remix { timeline }) => {
                            if let Some(player) = live {
                                player.remix(voices(&timeline, &mut sounds).into(), frames(timeline.duration()), timeline.inserts());
                            }
                        }
                        Some(AudioAsk::Measure(timeline)) => {
                            let found = measure(&mix_timeline_audio_cached(&timeline, &mut sounds));
                            let _ = tx_peaks.send(SuiteFound::Measured(timeline.audio_fingerprint(), found));
                            wake_audio();
                        }
                        Some(AudioAsk::FindBeats(path)) => {
                            let found = beats(&sound(&mut sounds, &path, 0));
                            let _ = tx_peaks.send(SuiteFound::Beats { path, beats: found });
                            wake_audio();
                        }
                        Some(AudioAsk::Pause) => match live {
                            Some(player) => player.pause(),
                            None => clock.clear(),
                        },
                        Some(AudioAsk::Predecode(..)) | None => {
                            if let Some((path, stream)) = asks.predecodes.pop_front()
                                && !sounds.contains_key(&(path.clone(), stream))
                            {
                                let decoded = sound(&mut sounds, &path, stream);
                                let _ = tx_peaks.send(SuiteFound::Peaks { path, stream, peaks: peaks(&decoded).into() });
                                wake_audio();
                            }
                        }
                    }
                }
            });
    }

    let (exports, queued) = channel::<(u64, TimelineSpec, ExportConfig, f32, Arc<AtomicBool>)>();
    {
        let tx_exp = tx_out.clone();
        let wake_exp = wake.clone();
        let _ = std::thread::Builder::new().name("suite-export".into()).spawn(move || {
            for (job, timeline, config, at_secs, cancel) in queued {
                let res = if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                    Err("Export cancelled.".to_owned())
                } else {
                    let _ = tx_exp.send(SuiteFound::JobProgress(job, 0.0));
                    export_timeline(
                        &timeline,
                        &config,
                        at_secs,
                        |p| {
                            let _ = tx_exp.send(SuiteFound::JobProgress(job, p));
                            wake_exp();
                        },
                        cancel,
                    )
                };
                let _ = tx_exp.send(SuiteFound::JobDone(job, res));
                wake_exp();
            }
        });
    }

    let (strip_tx, strip_rx) = channel::<StripAsk>();
    {
        let tx_strip = tx_out.clone();
        let wake_strip = wake.clone();
        let _ = std::thread::Builder::new().name("suite-strip".into()).spawn(move || {
            for StripAsk { path, decode_from, len_secs } in strip_rx {
                let (every, count) = strip_plan(len_secs);
                let mut pictures = Vec::new();
                let mut first = 0;
                let send = |first: usize, pictures: Vec<Picture>| {
                    let sent = tx_strip.send(SuiteFound::StripFrames { path: path.clone(), every, count, first, pictures }).is_ok();
                    wake_strip();
                    sent
                };
                filmstrip(&decode_from, every, count, STRIP_CELL, |i, picture| {
                    if pictures.is_empty() {
                        first = i;
                    }
                    pictures.push(picture);
                    pictures.len() < STRIP_BATCH || send(first, std::mem::take(&mut pictures))
                });
                if !pictures.is_empty() {
                    send(first, pictures);
                }
            }
        });
    }

    let audio_tx_bg = audio_tx.clone();
    std::thread::Builder::new()
        .name("suite-media".into())
        .spawn(move || {
            let _ = tx_out.send(SuiteFound::Codecs(kaleido_engine::codecs()));
            wake();
            let mut renderer = Renderer::default();
            let mut waiting = VecDeque::new();
            loop {
                if waiting.is_empty() {
                    match rx_in.recv() {
                        Ok(ask) => waiting.push_back(ask),
                        Err(_) => break,
                    }
                }
                waiting.extend(rx_in.try_iter());
                let Some(ask) = waiting.pop_front() else { continue };
                if matches!(ask, SuiteAsk::RenderPreview { .. })
                    && waiting.iter().any(|later| matches!(later, SuiteAsk::RenderPreview { .. }))
                {
                    continue;
                }
                match ask {
                    SuiteAsk::LoadAsset(path) => {
                        let kind = MediaKind::from_path(&path);
                        let (found, duration, size, fps, audio_tracks, thumb) = match kind {
                            MediaKind::Photo => {
                                let loaded = load_photo(&path, Some((320, 180))).ok();
                                let full_size = load_photo(&path, None).map(|(w, h, _)| (w as u32, h as u32)).ok();
                                (full_size.is_some(), Some(5.0), full_size.unwrap_or((0, 0)), 0.0, 0, loaded)
                            }
                            MediaKind::Audio => {
                                let samples = kaleido_engine::decode_full(&path, 0).ok().filter(|s| !s.is_empty()).or_else(|| kaleido_suite_media::ffmpeg::decode_audio(&path, 0)).unwrap_or_default();
                                let dur = if samples.is_empty() {
                                    None
                                } else {
                                    Some((samples.len() as f32 / 48_000.0).max(0.25))
                                };
                                let _ = audio_tx_bg.send(AudioAsk::Predecode(path.clone(), 1));
                                (dur.is_some(), dur, (0, 0), 0.0, 1, None)
                            }
                            MediaKind::Video => {
                                let info = kaleido_engine::probe(&path).map(|i| (i.length.as_secs_f32(), i.size, i.fps as f32, i.audio_tracks)).or_else(|| kaleido_suite_media::ffmpeg::probe(&path).map(|p| (p.duration, p.size, p.fps, p.audio_tracks)));
                                let thumb = win::thumbnail(&path, 320, 180).or_else(|| kaleido_suite_media::ffmpeg::thumbnail(&path, (320, 180)));
                                let tracks = info.map_or(1, |i| i.3) as usize;
                                if tracks > 0 {
                                    let _ = audio_tx_bg.send(AudioAsk::Predecode(path.clone(), tracks));
                                }
                                match info {
                                    Some((length, size, fps, audio_tracks)) => (true, Some(length.max(0.5)), size, fps, audio_tracks, thumb),
                                    None => (false, None, (0, 0), 0.0, 1, thumb),
                                }
                            }
                        };
                        let _ = tx_out.send(SuiteFound::AssetLoaded { path, found, duration, size, fps, audio_tracks, thumb });
                        wake();
                    }
                    SuiteAsk::RenderPreview { t, exact, timeline, size: (pw, ph), scopes, before, source } => {
                        let (rgba, undecodable) = renderer.render(&timeline, t, pw, ph, exact).unwrap_or_else(|why| (vec![0; pw * ph * 4], Some(PathBuf::from(why))));
                        let scopes = scopes.then(|| [waveform(&rgba, pw, ph), vectorscope(&rgba), histogram(&rgba)]);
                        let before = before.and_then(|spec| renderer.render(&spec, t, pw, ph, exact).ok()).map(|(pixels, _)| (pw, ph, pixels));
                        let source = source.and_then(|(spec, at, (sw, sh))| renderer.render(&spec, at, sw, sh, exact).ok().map(|(pixels, _)| (sw, sh, pixels)));
                        let _ = tx_out.send(SuiteFound::Preview { picture: (pw, ph, rgba), undecodable: undecodable.is_some(), scopes, before, source });
                        wake();
                    }
                    SuiteAsk::Export { job, timeline, config, at_secs, cancel } => {
                        let _ = exports.send((job, timeline, config, at_secs, cancel));
                    }
                    SuiteAsk::ExportFrame { timeline, at_secs, width, height, output, jpeg } => {
                        let tx_exp = tx_out.clone();
                        let wake_exp = wake.clone();
                        let _ = std::thread::Builder::new().name("suite-frame-export".into()).spawn(move || {
                            let res = export_still_frame(&timeline, at_secs, width, height, &output, jpeg);
                            let _ = tx_exp.send(SuiteFound::FrameDone(res));
                            wake_exp();
                        });
                    }
                    SuiteAsk::Fetch(file, url) => {
                        let tx_fetch = tx_out.clone();
                        let wake_fetch = wake.clone();
                        let _ = std::thread::Builder::new().name("suite-fetch".into()).spawn(move || {
                            let folder = file.parent().map(std::path::Path::to_path_buf).unwrap_or_default();
                            let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                            let _ = tx_fetch.send(SuiteFound::Fetched(kaleido_suite_media::downloads::fetch(&folder, &name, &url)));
                            wake_fetch();
                        });
                    }
                    SuiteAsk::Captions(timeline, models) => {
                        let tx_words = tx_out.clone();
                        let wake_words = wake.clone();
                        let _ = std::thread::Builder::new().name("suite-captions".into()).spawn(move || {
                            use kaleido_suite_media::{downloads::fetch as model, whisper::{MODEL, transcribe}};
                            let heard = kaleido_suite_media::export::mix_timeline_audio(&timeline).and_then(|sound| {
                                if sound.is_empty() {
                                    return Err("There is no sound to listen to".to_owned());
                                }
                                transcribe(&sound, &model(&models, MODEL.0, MODEL.1)?, "auto")
                            });
                            let _ = tx_words.send(SuiteFound::Captions(heard));
                            wake_words();
                        });
                    }
                    SuiteAsk::LoadFilter(ask) => {
                        let tx_filter = tx_out.clone();
                        let wake_filter = wake.clone();
                        let _ = std::thread::Builder::new().name("suite-filter".into()).spawn(move || {
                            let loaded = slot_for(&ask.path, &ask.id);
                            let _ = tx_filter.send(SuiteFound::FilterLoaded(ask, loaded));
                            wake_filter();
                        });
                    }
                    SuiteAsk::LoadPlugin(path, place) => {
                        let tx_plugin = tx_out.clone();
                        let wake_plugin = wake.clone();
                        let _ = std::thread::Builder::new().name("suite-plugin".into()).spawn(move || {
                            let loaded = describe(&path).and_then(|(format, listed)| {
                                let (id, name) = listed.into_iter().next().ok_or_else(|| "The file holds no plugins".to_owned())?;
                                let params = open_plugin(format, &path, &id, 48_000.0)?.params();
                                Ok(PluginSlot { path, format, id, name, enabled: true, params, state: None, keys: Vec::new() })
                            });
                            let _ = tx_plugin.send(SuiteFound::PluginLoaded(place, loaded));
                            wake_plugin();
                        });
                    }
                    SuiteAsk::MeasureFootage { clip, file, start, end, fps } => {
                        let tx_measure = tx_out.clone();
                        let wake_measure = wake.clone();
                        let _ = std::thread::Builder::new().name("suite-measure".into()).spawn(move || {
                            let footage = kaleido_suite_media::steady::measure_file(&file, start, end, fps);
                            let _ = tx_measure.send(SuiteFound::FootageMeasured { clip, footage });
                            wake_measure();
                        });
                    }
                    SuiteAsk::TrackWindow(ask) => {
                        let tx_track = tx_out.clone();
                        let wake_track = wake.clone();
                        let _ = std::thread::Builder::new().name("suite-track".into()).spawn(move || {
                            let path = kaleido_suite_media::track::track_window(&ask.file, ask.start, ask.from, ask.end, ask.fps, ask.centre, ask.size);
                            let _ = tx_track.send(SuiteFound::Tracked { clip: ask.clip, node: ask.node, path });
                            wake_track();
                        });
                    }
                }
            }
        })
        .ok();
    SuiteWorker { tx, strip_tx, audio_tx, audio_clock, rx }
}

/// Applies results from `SuiteWorker` into `State` and schedules preview frames when dirty.
pub fn take(worker: &mut SuiteWorker, s: &mut State, ctx: &Context) {
    if !s.suite.editors.is_empty() {
        s.suite.tend_editors(s.t);
        ctx.request_repaint_after(std::time::Duration::from_millis(50));
    }
    let make_tex = |name: &str, (w, h, rgba): Picture| {
        ctx.load_texture(name, ColorImage::from_rgba_unmultiplied([w, h], &rgba), TextureOptions::LINEAR)
    };
    for found in worker.rx.try_iter() {
        match found {
            SuiteFound::Peaks { path, stream, peaks } => {
                s.suite.waveforms.insert((path, stream), peaks);
            }
            SuiteFound::Measured(fingerprint, found) => match s.suite.normalized(fingerprint, found) {
                Some(said) => s.say(said, false),
                None => s.suite.measured = Some((fingerprint, found)),
            },
            SuiteFound::Beats { path, beats } => {
                if s.suite.finding_beats.as_ref() == Some(&path) {
                    s.suite.finding_beats = None;
                }
                let marks: Vec<Ticks> = beats.iter().map(|b| ticks(*b as f64)).collect();
                for proj in &mut s.suite.projects {
                    proj.learn(|doc| doc.media.iter_mut().filter(|m| m.path == path).for_each(|m| m.beats = marks.clone()));
                }
                if marks.is_empty() {
                    s.say("No steady beat found in this sound", true);
                } else {
                    s.say(format!("Found {} beats; clips snap to them", marks.len()), false);
                }
                s.suite.mark_dirty();
            }
            SuiteFound::AssetLoaded { path, found, duration, size, fps, audio_tracks, thumb } => {
                if let Some(pic) = thumb {
                    s.suite.thumbs.insert(path.clone(), make_tex("suite-thumb", pic));
                }
                if !found {
                    s.suite.forget_strip(&path);
                    s.suite.missing.insert(path);
                    continue;
                }
                s.suite.missing.remove(&path);
                let length = duration.map(|d| ticks(d as f64));
                if length.is_some_and(|length| s.suite.projects.iter().flat_map(|p| &p.doc.media).any(|m| m.path == path && m.duration != length)) {
                    s.suite.forget_strip(&path);
                }
                for proj in &mut s.suite.projects {
                    proj.learn_file(&path, length, size, fps, audio_tracks);
                }
            }
            SuiteFound::Preview { picture, undecodable, scopes, before, source } => {
                s.suite.source_preview = source.map(|picture| make_tex("suite-source", picture));
                s.suite.preview_undecodable = undecodable;
                if let Some(pictures) = scopes {
                    s.suite.scopes = Some(pictures.map(|picture| make_tex("suite-scope", picture)));
                }
                s.suite.before = before.map(|picture| make_tex("suite-before", picture));
                let image = ColorImage::from_rgba_unmultiplied([picture.0, picture.1], &picture.2);
                match &mut s.suite.preview {
                    Some(tex) if tex.size() == image.size => tex.set_partial([0, 0], image, TextureOptions::LINEAR),
                    Some(tex) => tex.set(image, TextureOptions::LINEAR),
                    None => s.suite.preview = Some(ctx.load_texture("suite-preview", image, TextureOptions::LINEAR)),
                }
                s.suite.shown = Some(picture);
            }
            SuiteFound::Codecs(codecs) => s.codecs = codecs,
            SuiteFound::StripFrames { path, every, count, first, pictures } => {
                let len = s.suite.projects.iter().flat_map(|p| &p.doc.media).find(|m| m.path == path).map(|m| secs(m.duration));
                let Some(&(w, h, _)) = pictures.first() else { continue };
                let side = ctx.input(|i| i.max_texture_side);
                if !s.suite.strips_asked.contains(&path) || len.map(strip_plan) != Some((every, count)) || STRIP_COLUMNS * w > side || count.div_ceil(STRIP_COLUMNS) * h > side {
                    continue;
                }
                let strip = s.suite.strips.entry(path).or_insert_with(|| {
                    let atlas = ColorImage::filled([STRIP_COLUMNS * w, count.div_ceil(STRIP_COLUMNS) * h], Color32::TRANSPARENT);
                    Strip { every, count, cell: [w, h], atlas: ctx.load_texture("suite-strip", atlas, TextureOptions::LINEAR), have: vec![false; count] }
                });
                for (i, (pw, ph, rgba)) in (first..).zip(pictures) {
                    if [pw, ph] == strip.cell && i < strip.count {
                        strip.atlas.set_partial([i % STRIP_COLUMNS * pw, i / STRIP_COLUMNS * ph], ColorImage::from_rgba_unmultiplied([pw, ph], &rgba), TextureOptions::LINEAR);
                        strip.have[i] = true;
                    }
                }
            }
            SuiteFound::JobProgress(id, p) => {
                if let Some(job) = s.suite.jobs.iter_mut().find(|j| j.id == id) {
                    job.state = JobState::Running(p);
                }
            }
            SuiteFound::JobDone(id, res) => {
                let Some(job) = s.suite.jobs.iter_mut().find(|j| j.id == id) else { continue };
                if let (Some(original), Ok(made)) = (job.proxy_of.clone(), &res) {
                    job.state = JobState::Done;
                    let made = made.clone();
                    for proj in &mut s.suite.projects {
                        proj.learn(|doc| doc.media.iter_mut().filter(|m| m.path == original).for_each(|m| m.proxy = Some(made.clone())));
                    }
                    s.suite.mark_dirty();
                    continue;
                }
                let name = job.output.file_name().unwrap_or_default().to_string_lossy().into_owned();
                job.state = match res {
                    Ok(_) => JobState::Done,
                    Err(_) if job.cancel.load(std::sync::atomic::Ordering::Relaxed) => JobState::Cancelled,
                    Err(why) => JobState::Failed(why),
                };
                match &job.state {
                    JobState::Done => s.say(format!("Exported {name}"), false),
                    JobState::Failed(why) => {
                        let why = format!("{name}: {why}");
                        s.say(why, true);
                    }
                    _ => {}
                }
            }
            SuiteFound::Fetched(got) => match got {
                Ok(_) => {
                    s.say("Ready: the background goes from the clips set to lose it", false);
                    s.suite.mark_dirty();
                }
                Err(why) => s.say(why, true),
            },
            SuiteFound::Captions(heard) => {
                s.suite.captioning = false;
                match heard {
                    Ok(lines) if lines.is_empty() => s.say("No speech was heard", true),
                    Ok(lines) => {
                        let placed = s.suite.add_captions(&lines);
                        s.say(format!("{placed} captions on a new text track"), false);
                    }
                    Err(why) => s.say(why, true),
                }
            }
            SuiteFound::FilterLoaded(ask, loaded) => match loaded {
                Ok(slot) => {
                    let name = slot.name.clone();
                    if s.suite.add_filter(ask.clip, slot, ask.replace) {
                        s.say(format!("{name} added to the clip"), false);
                    }
                }
                Err(why) => s.say(why, true),
            },
            SuiteFound::PluginLoaded(place, loaded) => match loaded {
                Ok(slot) => {
                    let name = slot.name.clone();
                    if let Some(effects) = s.suite.project_mut().doc.effects_mut(place) {
                        effects.push(slot);
                        s.say(format!("{name} added"), false);
                        s.suite.mark_dirty();
                    }
                }
                Err(why) => s.say(why, true),
            },
            SuiteFound::FootageMeasured { clip, footage } => match footage {
                Ok(footage) => {
                    let seconds = footage.drift.len() as f32 * footage.step;
                    if let Some(video) = s.suite.project_mut().doc.video_clip_mut(clip) {
                        video.footage = Some(footage);
                        if video.stabilise <= 0.0 && !video.deflicker {
                            video.stabilise = 0.5;
                        }
                    }
                    s.suite.mark_dirty();
                    s.say(format!("Motion and light measured over {seconds:.1} s"), false);
                }
                Err(why) => s.say(why, true),
            },
            SuiteFound::Tracked { clip, node, path } => match path {
                Ok(path) if s.suite.tracked(clip, node, path.clone()) => s.say(format!("Window tracked over {:.1} s", path.last().map_or(0.0, |p| p[0]) - path.first().map_or(0.0, |p| p[0])), false),
                Ok(_) => {}
                Err(why) => s.say(why, true),
            },
            SuiteFound::FrameDone(res) => match res {
                Ok(path) => {
                    s.say(format!("Saved {}", path.file_name().unwrap_or_default().to_string_lossy()), false);
                    win::reveal(&path);
                }
                Err(why) => s.say(why, true),
            },
        }
    }

    if s.suite.playing {
        let dt = if s.suite.last_tick > 0.0 { ticks((s.t - s.suite.last_tick).clamp(0.0, 0.1)) } else { 0 };
        s.suite.last_tick = s.t;
        let total = s.suite.duration();
        let shuttle = s.suite.shuttle as Ticks;
        if total <= 0 {
            s.suite.playing = false;
            s.suite.playing_audio_fp = None;
            let _ = worker.audio_tx.send(AudioAsk::Pause);
        } else if shuttle != 1 {
            let proj = s.suite.project_mut();
            let to = proj.playhead + dt * shuttle;
            proj.playhead = to.clamp(0, total);
            if to <= 0 || to >= total {
                s.suite.playing = false;
                s.suite.shuttle = 1;
                s.suite.mark_dirty();
            } else {
                s.suite.mark_scrub_dirty();
            }
        } else {
            let fp = s.suite.project().audio_fingerprint();
            if s.suite.playing_audio_fp != Some(fp) {
                let sounding = s.suite.playing_audio_fp.is_some() && matches!(worker.audio_clock.state(s.suite.play_gen), AudioClockState::Playing(_) | AudioClockState::Pending);
                s.suite.playing_audio_fp = Some(fp);
                if sounding {
                    let _ = worker.audio_tx.send(AudioAsk::Remix { timeline: s.suite.to_timeline_spec() });
                } else {
                    s.suite.play_gen = s.suite.play_gen.wrapping_add(1).max(1);
                    let _ = worker.audio_tx.send(AudioAsk::Play {
                        token: s.suite.play_gen,
                        timeline: s.suite.to_timeline_spec(),
                        start_secs: secs(s.suite.project().playhead),
                    });
                }
            }

            let mut stop_at_end = false;
            let mut moved = false;
            match worker.audio_clock.state(s.suite.play_gen) {
                AudioClockState::Pending => {
                }
                AudioClockState::Playing(heard) => {
                    let proj = s.suite.project_mut();
                    let next = ticks(heard as f64).clamp(0, total);
                    if next != proj.playhead {
                        proj.playhead = next;
                        moved = true;
                    }
                    if proj.playhead >= total {
                        stop_at_end = true;
                    }
                }
                AudioClockState::Finished => {
                    let proj = s.suite.project_mut();
                    if proj.playhead < total - ticks(0.05) {
                        proj.playhead += dt;
                        moved = true;
                        if proj.playhead >= total {
                            stop_at_end = true;
                        }
                    } else {
                        stop_at_end = true;
                    }
                }
                AudioClockState::NoAudio => {
                    let proj = s.suite.project_mut();
                    proj.playhead += dt;
                    moved = true;
                    if proj.playhead >= total {
                        stop_at_end = true;
                    }
                }
            }
            let range = play_range(&s.suite.project().doc);
            let wrap_to = if s.suite.looping { looped(s.suite.project().playhead, range).or(stop_at_end.then_some(range.0)) } else { None };
            if let Some(start) = wrap_to {
                s.suite.project_mut().playhead = start;
                s.suite.play_gen = s.suite.play_gen.wrapping_add(1).max(1);
                s.suite.playing_audio_fp = None;
                s.suite.mark_dirty();
            } else if stop_at_end {
                s.suite.project_mut().playhead = 0;
                s.suite.playing = false;
                s.suite.playing_audio_fp = None;
                let _ = worker.audio_tx.send(AudioAsk::Pause);
                s.suite.mark_dirty();
            } else if moved {
                s.suite.mark_dirty();
            }
        }
    } else {
        s.suite.playing_audio_fp = None;
        s.suite.last_tick = s.t;
    }

    let long = program_long_side(s);
    if long.abs_diff(s.suite.preview_long) > 2 {
        s.suite.preview_dirty = true;
    }
    if s.suite.preview_dirty {
        s.suite.preview_dirty = false;
        s.suite.preview_long = long;
        let fitted = |(w, h): (u32, u32)| {
            let fit = 800.0 / w.max(h).max(1) as f32;
            (((w as f32 * fit) as usize).max(2), ((h as f32 * fit) as usize).max(2))
        };
        let (w, h) = s.suite.canvas_size();
        let source_size = s.suite.source.and_then(|view| s.suite.project().doc.media.iter().find(|m| m.id == view.asset)).map(|m| m.size).filter(|size| size.0 > 1 && size.1 > 1).unwrap_or((w, h));
        let fit = long as f32 / w.max(h) as f32;
        let selected = s.suite.project().selected();
        let mask = s.suite.mask_shown.filter(|(id, _)| selected == Some(Selection::Video(*id)));
        let matte = s.suite.matte_shown.filter(|id| selected == Some(Selection::Video(*id)));
        let (timeline, t) = (s.suite.project().preview_spec_showing(mask, matte), secs(s.suite.project().playhead));
        let source = s.suite.source_spec().filter(|_| s.page == Page::Studio).map(|(spec, at)| (spec, at, fitted(source_size)));
        let before = (s.page == Page::Spectrum && s.suite.compare == Compare::Before).then(|| ungraded(timeline.clone()));
        let _ = worker.tx.send(SuiteAsk::RenderPreview {
            t,
            exact: s.suite.preview_exact,
            timeline,
            size: (((w as f32 * fit) as usize).max(2), ((h as f32 * fit) as usize).max(2)),
            scopes: s.suite.scopes_open || s.page == Page::Spectrum,
            before,
            source,
        });
    }
}

fn program_long_side(s: &State) -> usize {
    let suite = &s.suite;
    if s.page == Page::Studio && suite.preview_exact && !suite.playing && suite.source.is_none() { picture_long_side(suite.viewer_px, suite.canvas_size()) } else { 800 }
}

/// Main Suite workspace layout.
pub fn show(ui: &mut Ui, area: Rect, s: &mut State) {
    set_skin(ui.ctx(), Skin::Wall);
    let typing_id = Id::unique("suite-typing");
    let escaped_a_field = ui.data(|d| d.get_temp::<bool>(typing_id)).unwrap_or(false) && ui.input(|i| i.key_pressed(Key::Escape));
    if !s.suite.export_open && s.suite.projects_list.is_none() && !s.shortcuts_open && !ui.ctx().egui_wants_keyboard_input() && !escaped_a_field {
        let hits: Vec<Command> = Command::ALL.into_iter().filter(|c| ui.input(|i| s.keys.pressed(*c, i))).collect();
        let hit = |c: Command| hits.contains(&c);
        if hit(Command::Play) {
            toggle_playback(s);
        }
        if hit(Command::Split) && s.suite.split_at_playhead() {
            s.say("Clip split at playhead", false);
        }
        if hit(Command::Delete) {
            s.suite.delete_selected(false);
        }
        if hit(Command::RippleDelete) {
            s.suite.delete_selected(true);
        }
        if hit(Command::SelectAll) {
            s.suite.project_mut().select_all();
        }
        if hit(Command::StepBack) {
            s.suite.step(-1);
        }
        if hit(Command::StepForward) {
            s.suite.step(1);
        }
        if hit(Command::GoToStart) {
            go_to(s, false);
        }
        if hit(Command::GoToEnd) {
            go_to(s, true);
        }
        if hit(Command::Import) {
            s.actions.push(Action::ImportMedia);
        }
        if hit(Command::Loop) {
            s.suite.looping ^= true;
        }
        if hit(Command::MarkIn) {
            mark(s, false);
        }
        if hit(Command::MarkOut) {
            mark(s, true);
        }
        let popup_open = Popup::is_any_open(ui.ctx()) || kit::popup_list_open(ui.ctx());
        let escaped = s.suite.viewer_full && !popup_open && ui.input(|i| i.key_pressed(Key::Escape));
        if escaped {
            s.suite.viewer_full = false;
        } else if hit(Command::Fullscreen) && s.page == Page::Studio {
            s.suite.viewer_full ^= true;
        }
        if s.suite.source.is_some() {
            if hit(Command::Insert) && s.suite.edit_from_source(true, false) {
                s.say("Inserted at the playhead", false);
            }
            if hit(Command::Overwrite) && s.suite.edit_from_source(false, false) {
                s.say("Put over what was at the playhead", false);
            }
            if hit(Command::CloseSource) && !escaped && !popup_open {
                s.suite.source = None;
                s.suite.mark_dirty();
            }
        }
        if hit(Command::PreviousEdit) {
            s.suite.jump_to_edit(false);
        }
        if hit(Command::NextEdit) {
            s.suite.jump_to_edit(true);
        }
        if hit(Command::Marker) {
            s.suite.toggle_marker();
        }
        if hit(Command::ShuttleBack) {
            shuttle(s, -1);
        }
        if hit(Command::Stop) {
            stop_playing(s);
            s.suite.shuttle = 0;
        }
        if hit(Command::ShuttleForward) {
            shuttle(s, 1);
        }
        if hit(Command::ZoomIn) {
            zoom_to(s, s.suite.project().zoom * 1.2);
        }
        if hit(Command::ZoomOut) {
            zoom_to(s, s.suite.project().zoom / 1.2);
        }
        if hit(Command::Undo) {
            undo(s);
        }
        if hit(Command::Redo) {
            redo(s);
        }
        if let Some(Command::Angle(n)) = hits.iter().copied().find(|c| matches!(c, Command::Angle(_))) {
            s.suite.switch_angle(usize::from(n));
        }
        if let Some(Command::Tool(n)) = hits.iter().copied().find(|c| matches!(c, Command::Tool(_)))
            && let Some(tool) = EditTool::ALL.get(usize::from(n).wrapping_sub(1))
        {
            s.suite.tool = *tool;
        }
        if let Some(Command::Page(n)) = hits.iter().copied().find(|c| matches!(c, Command::Page(_)))
            && let Some(page) = Page::ALL.get(usize::from(n).wrapping_sub(1))
        {
            s.page = *page;
        }
        if s.page == Page::Studio {
            studio_inspector_keys(ui, s, &hits);
        }
    }

    if s.page != Page::Studio {
        s.suite.viewer_full = false;
    }
    let bar = Rect::from_min_size(area.min, vec2(area.width(), crate::shell::BAR_HEIGHT));
    if !s.suite.viewer_full {
        if s.page == Page::Studio {
            set_skin(ui.ctx(), Skin::Studio);
            let full = ui.ctx().content_rect();
            ui.painter().rect_filled(Rect::from_min_max(full.min, pos2(full.right(), bar.bottom() + GAP * 2.0)), 0.0, kit::studio::CHROME);
        }
        crate::shell::top_bar(ui, bar, s);
    }
    let work = Rect::from_min_max(pos2(area.left(), bar.bottom() + GAP * 2.0), area.max);
    match s.page {
        Page::Home => crate::shell::home_page(ui, work, s),
        Page::Media => crate::media::media_page(ui, work, s),
        Page::Studio if s.suite.viewer_full => {
            set_skin(ui.ctx(), Skin::Studio);
            let (viewer, transport) = studio::full_screen_frame(ui, ui.ctx().content_rect());
            studio::studio_viewer(ui, viewer, transport, s);
            studio::studio_transport(ui, transport, s);
        }
        Page::Studio => {
            set_skin(ui.ctx(), Skin::Studio);
            let full = ui.ctx().content_rect();
            let frame = studio::studio_frame(ui, Rect::from_min_max(pos2(full.left(), work.top()), full.max), s);
            if s.suite.media_panel_open || s.suite.mixer_open {
                studio::studio_left(ui, frame.left, s);
            } else {
                studio::left_rail(ui, frame.left, s);
            }
            studio::studio_viewer(ui, frame.viewer, frame.transport, s);
            studio::master_meter(ui, frame.meter, s);
            studio::studio_transport(ui, frame.transport, s);
            inspector::studio_inspector(ui, frame.inspector, frame.rail, s);
            timeline_panel(ui, frame.timeline, s);
            studio::status_bar(ui, frame.status, s);
            studio::left_status(ui, frame.left_status, s);
            studio::right_status(ui, frame.right_status, frame.rail, s);
        }
        Page::Spectrum => {
            let panes = panes(ui, work, s, Some((work.width() * 0.24).clamp(260.0, 360.0)), Some((work.width() * 0.28).clamp(300.0, 400.0)), 132.0);
            if let Some(left) = panes.left {
                scopes_panel(ui, left, s, false);
            }
            preview_panel(ui, panes.centre, s);
            inspector_panel(ui, panes.right, s, &[InspectorTab::Color]);
            clip_strip(ui, panes.bottom, s);
        }
        Page::Fx => {
            let panes = panes(ui, work, s, Some((work.width() * 0.17).clamp(210.0, 280.0)), Some((work.width() * 0.25).clamp(300.0, 380.0)), (work.height() * 0.34).clamp(200.0, 265.0));
            if let Some(left) = panes.left {
                effects_library(ui, left, s);
            }
            preview_panel(ui, panes.centre, s);
            inspector_panel(ui, panes.right, s, &[InspectorTab::Effects, InspectorTab::Layer, InspectorTab::Graph]);
            if s.suite.board_open {
                node_board(ui, panes.bottom, s);
            } else {
                timeline_panel(ui, panes.bottom, s);
            }
        }
        Page::Focus => {
            let panes = panes(ui, work, s, None, Some((work.width() * 0.26).clamp(300.0, 380.0)), 132.0);
            preview_panel(ui, panes.centre, s);
            inspector_panel(ui, panes.right, s, &[InspectorTab::Focus]);
            clip_strip(ui, panes.bottom, s);
        }
    }
    set_skin(ui.ctx(), Skin::Wall);
    let full_id = Id::unique("studio-full-screen");
    if ui.data(|d| d.get_temp::<bool>(full_id)).unwrap_or(false) != s.suite.viewer_full {
        ui.data_mut(|d| d.insert_temp(full_id, s.suite.viewer_full));
        ui.ctx().send_viewport_cmd(ViewportCommand::Fullscreen(s.suite.viewer_full));
    }

    if let Some(asset_id) = s.suite.dragging_asset {
        if let Some(pos) = ui.input(|i| i.pointer.hover_pos()) {
            let label = s.suite.project().doc.media.iter().find(|m| m.id == asset_id).map(|m| m.name.as_str()).unwrap_or("Media");
            let w = (text_w(ui, label, sb(12.0)) + 24.0).min(220.0);
            let ghost = Rect::from_min_size(pos + vec2(12.0, 12.0), vec2(w, 28.0));
            let layer = ui.ctx().layer_painter(LayerId::new(Order::Tooltip, ui.scope_id().with("suite-drag-ghost")));
            layer.rect(ghost, R, RAISED, Stroke::new(1.0, LIT), StrokeKind::Inside);
            layer.text(ghost.center(), Align2::CENTER_CENTER, elide(ui, label, sb(12.0), w - 16.0), sb(12.0), TEXT);
        }
        if !ui.input(|i| i.pointer.primary_down()) {
            s.suite.dragging_asset = None;
        }
    }

    if let Some(item) = &s.suite.treating {
        if let Some(pos) = ui.input(|i| i.pointer.hover_pos()) {
            let label = item.name(&s.suite.presets);
            let w = (text_w(ui, &label, sb(12.0)) + 24.0).min(240.0);
            let ghost = Rect::from_min_size(pos + vec2(12.0, 12.0), vec2(w, 28.0));
            let layer = ui.ctx().layer_painter(LayerId::new(Order::Tooltip, ui.scope_id().with("suite-treat-ghost")));
            layer.rect(ghost, R, RAISED, Stroke::new(1.0, LIT), StrokeKind::Inside);
            layer.text(ghost.center(), Align2::CENTER_CENTER, elide(ui, &label, sb(12.0), w - 16.0), sb(12.0), TEXT);
        }
        if !ui.input(|i| i.pointer.primary_down()) {
            s.suite.treating = None;
        }
    }

    if s.suite.export_open {
        export_modal(ui, area, s);
    }
    if s.suite.projects_list.is_some() {
        projects_modal(ui, area, s);
    }
    if s.suite.jobs_open && !s.suite.jobs.is_empty() {
        jobs_list(ui, s);
    }
    if s.shortcuts_open {
        shortcuts_modal(ui, area, s);
    }
    take_dropped_files(ui, area, s);
    let typing = ui.ctx().egui_wants_keyboard_input();
    ui.data_mut(|d| d.insert_temp(typing_id, typing));
}

/// Studio's inspector keys: the one that goes to Find a control, and those that go to
/// its first nine sections.
fn studio_inspector_keys(ui: &Ui, s: &mut State, hits: &[Command]) {
    let Some(sel) = s.suite.project().selected() else { return };
    if hits.contains(&Command::FindControl) {
        s.suite.inspector_panel_open = true;
        s.suite.scopes_open = false;
        ui.memory_mut(|m| m.request_focus(Id::unique(inspector::FIND)));
        ui.input_mut(|i| i.events.retain(|e| !matches!(e, Event::Text(_))));
    }
    if let Some(Command::Section(n)) = hits.iter().copied().find(|c| matches!(c, Command::Section(_))) {
        let shown: Vec<inspector::Section> = inspector::sections(&s.suite.project().doc, sel).into_iter().filter(|x| inspector::section_matches(*x, &s.suite.inspector_find)).collect();
        if let Some(section) = shown.get(usize::from(n).wrapping_sub(1)) {
            s.suite.inspector_jump = Some(*section);
            s.suite.inspector_folded.remove(section);
            s.suite.inspector_panel_open = true;
            s.suite.scopes_open = false;
        }
    }
}

/// Where a page's panels go: an optional left one, the centre, the right one and the
/// bottom one.
struct Panes {
    left: Option<Rect>,
    centre: Rect,
    right: Rect,
    bottom: Rect,
}

/// Splits `work` into the open page's panels, at the sizes its user dragged them to or
/// these, with the gaps between them to drag (a double-click puts one back).
fn panes(ui: &mut Ui, work: Rect, s: &mut State, left: Option<f32>, right: Option<f32>, bottom: f32) -> Panes {
    let page = s.page.index();
    let [left_set, right_set, bottom_set] = s.layouts[page];
    let bottom_h = bottom_set.unwrap_or(bottom).clamp(100.0, (work.height() - 280.0).max(100.0));
    let top = Rect::from_min_max(work.min, pos2(work.right(), work.bottom() - bottom_h - GAP));
    let bottom_rect = Rect::from_min_max(pos2(work.left(), top.bottom() + GAP), work.max);
    let left_w = left.map(|l| left_set.unwrap_or(l).clamp(200.0, (work.width() * 0.35).max(200.0)));
    let right_w = right.map_or(0.0, |r| right_set.unwrap_or(r).clamp(260.0, (work.width() * 0.45).max(260.0)));
    let left_rect = left_w.map(|w| Rect::from_min_size(top.min, vec2(w, top.height())));
    let right_rect = Rect::from_min_max(pos2(top.right() - right_w, top.top()), top.max);
    let centre = Rect::from_min_max(pos2(left_rect.map_or(top.left(), |l| l.right() + GAP), top.top()), pos2(if right.is_some() { right_rect.left() - GAP } else { top.right() }, top.bottom()));
    let mut dividers = vec![(Rect::from_min_max(pos2(work.left(), top.bottom()), pos2(work.right(), bottom_rect.top())), 2, bottom_h, -1.0)];
    if right.is_some() {
        dividers.push((Rect::from_min_max(pos2(centre.right(), top.top()), pos2(right_rect.left(), top.bottom())), 1, right_w, -1.0));
    }
    if let (Some(l), Some(w)) = (left_rect, left_w) {
        dividers.push((Rect::from_min_max(pos2(l.right(), top.top()), pos2(centre.left(), top.bottom())), 0, w, 1.0));
    }
    for (gap, slot, size, way) in dividers {
        let across = slot == 2;
        let handle = ui.interact(gap.expand2(if across { vec2(0.0, 3.0) } else { vec2(3.0, 0.0) }), ui.scope_id().with(("suite-divider", page, slot)), Sense::click_and_drag());
        if handle.hovered() || handle.dragged() {
            ui.ctx().set_cursor_icon(if across { CursorIcon::ResizeVertical } else { CursorIcon::ResizeHorizontal });
        }
        let moved = if across { handle.drag_delta().y } else { handle.drag_delta().x };
        if moved != 0.0 {
            s.layouts[page][slot] = Some(size + moved * way);
        }
        if handle.double_clicked() {
            s.layouts[page][slot] = None;
        }
    }
    Panes { left: left_rect, centre, right: right_rect, bottom: bottom_rect }
}

/// The timeline's video and photo clips in order, as thumbnails: a click picks one and
/// takes the playhead to its start.
fn clip_strip(ui: &mut Ui, r: Rect, s: &mut State) {
    let inner = tile(ui, r, "Clips", "", false);
    if s.page == Page::Spectrum {
        grade_buttons(ui, r, s);
    }
    let mut clips: Vec<(u64, Ticks, String, PathBuf, bool)> = s.suite.project().doc.video_clips().filter(|c| c.sequence.is_none() || c.angle.is_some()).map(|c| (c.id, c.timeline_start, c.name.clone(), c.path.clone(), GradeCopy::of(c).changes())).collect();
    clips.sort_by_key(|c| c.1);
    let stills = if s.page == Page::Spectrum { still_textures(ui.ctx(), s) } else { Vec::new() };
    let adding = ui.input(|i| i.modifiers.ctrl || i.modifiers.shift);
    let mut pick = None;
    let mut compare = None;
    let mut forget = None;
    let mut strip_menu: Option<(u64, StripMenu)> = None;
    let mut child = ui.new_child(UiBuilder::new().max_rect(inner));
    ScrollArea::horizontal().id_salt("suite-clip-strip").auto_shrink(false).show(&mut child, |ui| {
        ui.horizontal(|ui| {
            for (n, (id, start, name, path, graded)) in clips.iter().enumerate() {
                let (cell, resp) = ui.allocate_exact_size(vec2(132.0, inner.height() - 4.0), Sense::click());
                let chosen = s.suite.project().is_selected(Selection::Video(*id));
                card(ui, cell, if chosen { LIFTED } else if resp.hovered() { RAISED } else { INSET });
                let thumb = Rect::from_min_max(cell.min + vec2(6.0, 6.0), pos2(cell.right() - 6.0, cell.bottom() - 22.0));
                match s.suite.thumbs.get(path) {
                    Some(texture) => {
                        picture(ui, thumb, texture, R - 3.0);
                    }
                    None => {
                        ui.painter().rect_filled(thumb, R - 3.0, SUNK);
                    }
                }
                if *graded {
                    ui.painter().circle_filled(thumb.right_top() + vec2(-8.0, 8.0), 4.0, LIT);
                }
                if chosen {
                    outline(ui.painter(), cell, R, 1.5, LIT);
                }
                let label = format!("{}  {}", n + 1, name);
                resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, &label));
                ui.painter().text(pos2(cell.left() + 8.0, cell.bottom() - 11.0), Align2::LEFT_CENTER, elide(ui, &label, f(11.5), cell.width() - 14.0), f(11.5), if chosen { TEXT } else { DIM });
                if resp.clicked() {
                    pick = Some((*id, *start));
                }
                resp.context_menu(|ui| {
                    for (label, choice) in [("Copy grade", StripMenu::Copy), ("Paste grade", StripMenu::Paste), ("Open in Studio", StripMenu::Page(Page::Studio)), ("Open in FX", StripMenu::Page(Page::Fx)), ("Open in Focus", StripMenu::Page(Page::Focus)), ("Show in Media", StripMenu::Media)] {
                        if ui.button(label).clicked() {
                            strip_menu = Some((*id, choice));
                            ui.close();
                        }
                    }
                });
            }
            if clips.is_empty() {
                ui.label(eframe::egui::RichText::new("The timeline has no video or photo clips yet").color(FAINT));
            }
            if !stills.is_empty() {
                let (gap, _) = ui.allocate_exact_size(vec2(17.0, inner.height() - 4.0), Sense::hover());
                ui.painter().line_segment([gap.center_top() + vec2(0.0, 6.0), gap.center_bottom() - vec2(0.0, 6.0)], Stroke::new(1.0, LINE));
            }
            for (n, texture) in stills.iter().enumerate() {
                let (cell, resp) = ui.allocate_exact_size(vec2(132.0, inner.height() - 4.0), Sense::click());
                let chosen = s.suite.compare == Compare::Still(n);
                card(ui, cell, if chosen { LIFTED } else if resp.hovered() { RAISED } else { INSET });
                let thumb = Rect::from_min_max(cell.min + vec2(6.0, 6.0), pos2(cell.right() - 6.0, cell.bottom() - 22.0));
                picture(ui, thumb, texture, R - 3.0);
                if chosen {
                    outline(ui.painter(), cell, R, 1.5, LIT);
                }
                let label = format!("Still {}", n + 1);
                resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, &label));
                ui.painter().text(pos2(cell.left() + 8.0, cell.bottom() - 11.0), Align2::LEFT_CENTER, &label, f(11.5), if chosen { TEXT } else { DIM });
                if resp.hovered() && icon_button(ui, Rect::from_min_size(pos2(cell.right() - 30.0, cell.bottom() - 24.0), vec2(26.0, 22.0)), ("suite-still-forget", n), ico::DELETE).on_hover_text("Forget this still").clicked() {
                    forget = Some(n);
                } else if resp.clicked() {
                    compare = Some(n);
                }
            }
        });
    });
    if let Some((id, start)) = pick {
        let proj = s.suite.project_mut();
        if adding {
            proj.toggle_selected(Selection::Video(id));
        } else {
            proj.select(Selection::Video(id));
            proj.set_playhead(start);
        }
        s.suite.mark_dirty();
    }
    if let Some(n) = compare {
        s.suite.compare = if s.suite.compare == Compare::Still(n) { Compare::Off } else { Compare::Still(n) };
    }
    if let Some((id, choice)) = strip_menu {
        s.suite.project_mut().select(Selection::Video(id));
        match choice {
            StripMenu::Copy => {
                s.suite.copy_grade();
                s.say("Grade copied", false);
            }
            StripMenu::Paste => {
                let n = s.suite.paste_grade(false);
                s.say(if n > 0 { "Grade pasted" } else { "Copy a grade first" }, n == 0);
            }
            StripMenu::Page(page) => s.page = page,
            StripMenu::Media => {
                let asset = s.suite.project().doc.video_clips().find(|c| c.id == id).map(|c| c.asset_id);
                s.suite.media_chosen = asset.into_iter().collect();
                s.page = Page::Media;
            }
        }
        s.suite.mark_dirty();
    }
    if let Some(n) = forget {
        s.suite.project_mut().remove_still(n);
        s.suite.compare = Compare::Off;
    }
}

#[derive(Clone, Copy)]
enum StripMenu {
    Copy,
    Paste,
    Page(Page),
    Media,
}

/// Copying the selected clip's grade, and pasting it onto the chosen clips or all.
fn grade_buttons(ui: &mut Ui, r: Rect, s: &mut State) {
    let mut row = Row(Rect::from_min_max(pos2(r.left() + 120.0, r.top() + 6.0), pos2(r.right() - 10.0, r.top() + 36.0)));
    let all_w = button_w(ui, "", "Paste to all", false);
    let pasting = s.suite.copied_grade.is_some();
    if pasting && button(ui, row.right(all_w), "suite-paste-all", "", "Paste to all", false, Kind::Ghost).on_hover_text("Give every clip of the sequence the copied grade").clicked() {
        let n = s.suite.paste_grade(true);
        s.say(format!("Grade pasted onto {n} clips"), false);
    }
    let paste_w = button_w(ui, "", "Paste grade", false);
    if pasting && button(ui, row.right(paste_w), "suite-paste-grade", "", "Paste grade", false, Kind::Ghost).on_hover_text("Give the chosen clips the copied grade (Ctrl+click clips to choose more)").clicked() {
        let n = s.suite.paste_grade(false);
        s.say(if n == 1 { "Grade pasted".to_owned() } else { format!("Grade pasted onto {n} clips") }, n == 0);
    }
    let copy_w = button_w(ui, "", "Copy grade", false);
    if button(ui, row.right(copy_w), "suite-copy-grade", "", "Copy grade", false, Kind::Ghost).on_hover_text("Copy this clip's grade, tables and nodes").clicked() {
        if s.suite.copy_grade() {
            s.say("Grade copied", false);
        } else {
            s.say("Pick a video or photo clip to copy its grade", true);
        }
    }
}

/// Queues what a treatment needs done after it: plugin effects to load, and the
/// background removal model. Says how many clips took it.
fn follow_treatment(actions: &mut Vec<Action>, treated: Treated) -> usize {
    for (clip, path) in treated.filters {
        actions.push(Action::AddFilter(FilterAsk { clip, path, id: String::new(), replace: None }));
    }
    if treated.cutout {
        actions.push(Action::GetCutoutModel);
    }
    treated.clips
}

fn apply_treatment(s: &mut State, item: &Treatment, targets: &[Selection]) {
    let treated = s.suite.treat(item, targets);
    if follow_treatment(&mut s.actions, treated) == 0 {
        let what = if matches!(item, Treatment::Motion(_)) { "text clips" } else { "video or photo clips" };
        s.say(format!("Pick {what} on the timeline first, or drag it onto one"), true);
    }
}

/// The FX page's library: every look, effect, transition, text motion, plugin effect
/// and preset, given to the chosen clips by a click or to one clip by a drag.
fn effects_library(ui: &mut Ui, r: Rect, s: &mut State) {
    let inner = tile(ui, r, "Library", "", false);
    library_list(ui, inner, s, "", None);
}

fn library_items(s: &mut State) -> Vec<(LibSection, Treatment)> {
    let installed = s.suite.installed_filters.get_or_insert_with(|| installed_filters(&filter_folders())).clone();
    let items: [(LibSection, Vec<Treatment>); 6] = [
        (LibSection::Presets, (0..s.suite.presets.len()).map(Treatment::Preset).collect()),
        (LibSection::Looks, (0..FILTERS.len()).map(Treatment::Look).collect()),
        (LibSection::Effects, Treatment::EFFECTS.to_vec()),
        (LibSection::Transitions, TransitionKind::ALL.map(Treatment::Transition).to_vec()),
        (LibSection::TextMotion, TextMotion::ALL.into_iter().filter(|m| *m != TextMotion::None).map(Treatment::Motion).collect()),
        (LibSection::Plugins, installed.into_iter().map(Treatment::Plugin).collect()),
    ];
    items.into_iter().flat_map(|(section, treatments)| treatments.into_iter().map(move |t| (section, t))).collect()
}

#[derive(Default)]
struct LibraryHits {
    picked: Option<Treatment>,
    dragged: Option<Treatment>,
    forget: Option<usize>,
}

impl LibraryHits {
    fn read(&mut self, ui: &Ui, resp: &Response, row: Rect, item: &Treatment, name: &str) {
        let forgetting = matches!(item, Treatment::Preset(_)) && resp.hovered() && icon_button(ui, Rect::from_min_size(pos2(row.right() - 30.0, row.top()), vec2(28.0, row.height())), ("lib-forget", name), ico::CLOSE).on_hover_text("Forget this preset").clicked();
        if forgetting && let Treatment::Preset(i) = item {
            self.forget = Some(*i);
        } else if resp.clicked() {
            self.picked = Some(item.clone());
        }
        if resp.drag_started() {
            self.dragged = Some(item.clone());
        }
        resp.context_menu(|ui| {
            if ui.button("Give it to the chosen clips").clicked() {
                self.picked = Some(item.clone());
                ui.close();
            }
            if let Treatment::Preset(i) = item
                && ui.button("Forget this preset").clicked()
            {
                self.forget = Some(*i);
                ui.close();
            }
        });
    }
}

fn library_list(ui: &mut Ui, r: Rect, s: &mut State, query: &str, only: Option<LibSection>) {
    let flat = kit::skin(ui) == Skin::Studio;
    let query = query.trim().to_lowercase();
    let items: Vec<(LibSection, Treatment)> = library_items(s).into_iter().filter(|(section, item)| only.is_none_or(|o| o == *section) && (query.is_empty() || item.name(&s.suite.presets).to_lowercase().contains(&query))).collect();
    let mut hits = LibraryHits::default();
    let mut save = false;
    let mut child = ui.new_child(UiBuilder::new().max_rect(r));
    if flat {
        kit::studio::scroll_style(&mut child);
        child.spacing_mut().item_spacing = Vec2::ZERO;
    } else {
        child.spacing_mut().item_spacing.y = 2.0;
    }
    let presets = &s.suite.presets;
    let faded = ScrollArea::vertical().id_salt("suite-library").auto_shrink(false).show(&mut child, |ui| {
        if flat {
            let w = ui.available_width();
            for (section, item) in &items {
                let name = item.name(presets);
                let (row, _) = ui.allocate_exact_size(vec2(w, 30.0), Sense::hover());
                let resp = ui.interact(row, ui.scope_id().with(("studio-library-row", format!("{item:?}"))), Sense::click_and_drag());
                resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, &name));
                let p = ui.painter();
                if resp.hovered() || resp.dragged() {
                    p.rect_filled(row, 0.0, kit::studio::HOVER);
                }
                let forget_shown = matches!(item, Treatment::Preset(_)) && resp.hovered();
                let name_end = if forget_shown { row.right() - 30.0 } else { p.text(pos2(row.right() - 10.0, row.center().y - 1.0), Align2::RIGHT_CENTER, section.short(), f(11.0), kit::studio::FAINT).left() };
                p.text(pos2(row.left() + 10.0, row.center().y - 1.0), Align2::LEFT_CENTER, elide(ui, &name, f(12.5), (name_end - 8.0 - row.left() - 10.0).max(0.0)), f(12.5), kit::studio::TEXT);
                hits.read(ui, &resp.on_hover_text("Click to give it to the chosen clips, or drag it onto a clip"), row, item, &name);
            }
            if items.is_empty() {
                let (row, _) = ui.allocate_exact_size(vec2(w, 30.0), Sense::hover());
                ui.painter().text(pos2(row.left() + 10.0, row.center().y - 1.0), Align2::LEFT_CENTER, "Nothing matches", f(12.0), kit::studio::FAINT);
            }
            return;
        }
        ui.set_max_width((r.width() - 10.0).max(120.0));
        for heading in LibSection::ALL {
            ui.add_space(4.0);
            let (head, _) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::hover());
            ui.painter().text(head.left_center(), Align2::LEFT_CENTER, heading.name().to_uppercase(), sb(10.5), FAINT);
            let mut none = true;
            for (_, item) in items.iter().filter(|(section, _)| *section == heading) {
                none = false;
                let name = item.name(presets);
                let (row, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::click_and_drag());
                if resp.hovered() || resp.dragged() {
                    ui.painter().rect_filled(row, R - 2.0, RAISED);
                }
                resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, &name));
                ui.painter().text(row.left_center() + vec2(10.0, 0.0), Align2::LEFT_CENTER, elide(ui, &name, f(12.5), row.width() - 44.0), f(12.5), TEXT);
                hits.read(ui, &resp, row, item, &name);
            }
            if none {
                let none = if heading == LibSection::Presets { "None yet" } else { "None found on this PC" };
                let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
                ui.painter().text(row.left_center() + vec2(10.0, 0.0), Align2::LEFT_CENTER, none, f(12.0), FAINT);
            }
            if heading == LibSection::Presets {
                let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
                save = button(ui, row, "lib-save-preset", ico::PLUS, "Keep the clip's effects", false, Kind::Ghost).on_hover_text(KEEP_EFFECTS_HINT).clicked();
            }
        }
    });
    fade_scroll(child.painter(), &faded, PANEL);
    if let Some(item) = hits.picked {
        let targets = s.suite.project().selection.clone();
        apply_treatment(s, &item, &targets);
    }
    if hits.dragged.is_some() {
        s.suite.treating = hits.dragged;
    }
    if save {
        keep_effects(s);
    }
    if let Some(i) = hits.forget {
        s.suite.remove_preset(i);
    }
}

const KEEP_EFFECTS_HINT: &str = "Keep the selected clip's effects, plugin effects, key and mask as a preset";

fn keep_effects(s: &mut State) {
    match s.suite.save_preset() {
        Some(name) => s.say(format!("Preset \u{201c}{name}\u{201d} kept"), false),
        None => s.say("Pick a video or photo clip to keep its effects", true),
    }
}

/// The selected clip's node board, as wide as the timeline it takes the place of.
fn node_board(ui: &mut Ui, r: Rect, s: &mut State) {
    let selected = match s.suite.project().selected() {
        Some(Selection::Video(id)) => s.suite.project().doc.video_clips().find(|c| c.id == id).map(|c| (id, c.name.clone())),
        _ => None,
    };
    let inner = tile(ui, r, "Node board", selected.as_ref().map_or("", |(_, name)| name.as_str()), false);
    let Some((id, _)) = selected else {
        ui.painter().text(inner.center(), Align2::CENTER_CENTER, "Pick a video or photo clip to composite it with nodes", f(12.5), FAINT);
        return;
    };
    let mut child = ui.new_child(UiBuilder::new().max_rect(inner));
    let Some(clip) = s.suite.project_mut().doc.video_clip_mut(id) else { return };
    let (edited, media) = graph_rows(&mut child, id, &mut clip.graph, Some((inner.height() - 72.0).max(120.0)), false);
    if edited {
        s.suite.mark_dirty();
    }
    if media {
        s.actions.push(Action::AddGraphMedia(id));
    }
}

/// Files dragged in from Explorer: a hint while they hover, and the media among them
/// added when they are let go.
fn take_dropped_files(ui: &mut Ui, area: Rect, s: &mut State) {
    let (hovering, dropped): (bool, Vec<PathBuf>) = ui.input(|i| (!i.raw.hovered_files.is_empty(), i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect()));
    if hovering {
        let p = ui.ctx().layer_painter(eframe::egui::LayerId::new(Order::Foreground, ui.scope_id().with("suite-drop")));
        p.rect_filled(area, 0.0, Color32::from_black_alpha(150));
        outline(&p, area.shrink(12.0), R, 2.0, ACCENT);
        p.text(area.center(), Align2::CENTER_CENTER, "Drop to add to Media", sb(18.0), TEXT);
    }
    if dropped.is_empty() {
        return;
    }
    let media = crate::doc::media_in(&dropped);
    if media.is_empty() {
        s.say("Nothing to add: drop videos, photos, sound, or a folder of them", true);
    } else {
        s.actions.push(Action::AddFiles(media));
    }
}

fn shortcuts_modal(ui: &mut Ui, full: Rect, s: &mut State) {
    let mut close = false;
    if let Some(command) = s.capturing {
        let pressed = ui.input(|i| {
            i.events.iter().find_map(|e| match e {
                Event::Key { key, pressed: true, modifiers, .. } if !matches!(key, Key::Escape) => Some(Chord { ctrl: modifiers.ctrl, shift: modifiers.shift, alt: modifiers.alt, key: *key }),
                _ => None,
            })
        });
        if let Some(chord) = pressed {
            s.keys.bind(command, chord);
            s.capturing = None;
        } else if ui.input(|i| i.key_pressed(Key::Escape)) {
            s.capturing = None;
        }
    }
    Area::new(ui.scope_id().with("suite-shortcuts-modal")).order(Order::Foreground).fixed_pos(full.min).show(ui.ctx(), |ui| {
        ui.painter().rect_filled(ui.ctx().content_rect(), 0.0, Color32::from_black_alpha(170));
        let modal = Rect::from_center_size(full.center(), vec2(520.0, 640.0f32.min(full.height() - 24.0)));
        card(ui, modal, MODAL);
        outline(ui.painter(), modal, R, 1.0, BORDER_HI);
        let inner = modal.shrink(18.0);
        let head = Rect::from_min_size(inner.min, vec2(inner.width(), 28.0));
        ui.painter().text(head.left_center(), Align2::LEFT_CENTER, "Shortcuts", sb(16.0), TEXT);
        if icon_button(ui, Rect::from_min_size(pos2(head.right() - 28.0, head.top()), vec2(28.0, 28.0)), "shortcuts-close", ico::CLOSE).clicked() || (s.capturing.is_none() && ui.input(|i| i.key_pressed(Key::Escape))) {
            close = true;
        }
        let reset_w = button_w(ui, "", "Reset all", false);
        if button(ui, Rect::from_min_size(pos2(head.right() - 36.0 - reset_w, head.top()), vec2(reset_w, 28.0)), "shortcuts-reset", "", "Reset all", false, Kind::Ghost).clicked() {
            s.keys.reset();
        }
        let body = Rect::from_min_max(pos2(inner.left(), head.bottom() + 12.0), inner.max);
        let mut child = ui.new_child(UiBuilder::new().max_rect(body));
        child.spacing_mut().item_spacing.y = 3.0;
        let faded = ScrollArea::vertical().id_salt("suite-shortcuts-scroll").auto_shrink(false).show(&mut child, |ui| {
            for command in Command::ALL {
                let (row, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::click());
                let waiting = s.capturing == Some(command);
                card(ui, row, if waiting { LIFTED } else if resp.hovered() { RAISED } else { INSET });
                ui.painter().text(row.left_center() + vec2(12.0, 0.0), Align2::LEFT_CENTER, command.name(), f(12.5), TEXT);
                let keys = if waiting { "Press a key… (Esc: leave it)".to_owned() } else { s.keys.chords(command).iter().map(|c| c.text()).collect::<Vec<_>>().join("  ·  ") };
                let keys = if keys.is_empty() { "none".to_owned() } else { keys };
                ui.painter().text(row.right_center() - vec2(12.0, 0.0), Align2::RIGHT_CENTER, keys, mono(12.0), if waiting { TEXT } else { DIM });
                if resp.on_hover_text("Click, then press the keys to use").clicked() {
                    s.capturing = Some(command);
                }
            }
        });
        fade_scroll(child.painter(), &faded, MODAL);
    });
    if close {
        s.shortcuts_open = false;
        s.capturing = None;
    }
}

pub(crate) fn stop_playing(s: &mut State) {
    if s.suite.playing {
        s.suite.playing = false;
        s.actions.push(Action::StopAudio);
        let proj = s.suite.project_mut();
        proj.set_playhead(proj.playhead);
    }
}

fn go_to(s: &mut State, end: bool) {
    stop_playing(s);
    s.suite.go_to(end);
}

/// Marks the In, or the Out when `out`: of the Source monitor's file where it is while it
/// is open, else of the program at the playhead.
fn mark(s: &mut State, out: bool) {
    match s.suite.source {
        Some(view) => {
            s.suite.source = Some(if out { SourceView { mark_out: Some(view.at), ..view } } else { SourceView { mark_in: Some(view.at), ..view } });
            s.suite.mark_dirty();
        }
        None if matches!(s.page, Page::Studio | Page::Fx) => s.suite.mark_program(out),
        None => {}
    }
}

pub(crate) fn undo(s: &mut State) {
    stop_playing(s);
    if !s.suite.undo() {
        s.say("Nothing to undo", false);
    }
}

pub(crate) fn redo(s: &mut State) {
    stop_playing(s);
    if !s.suite.redo() {
        s.say("Nothing to redo", false);
    }
}

fn jobs_list(ui: &mut Ui, s: &mut State) {
    let width = 380.0;
    let at = s.suite.jobs_anchor + vec2(-width, 6.0);
    let mut cancel = None;
    let mut forget = None;
    let area = Area::new(ui.scope_id().with("suite-jobs-list")).order(Order::Foreground).fixed_pos(at).show(ui.ctx(), |ui| {
        Frame::new().fill(FLOAT).stroke(Stroke::new(1.0, BORDER_HI)).corner_radius(R).inner_margin(8.0).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            for job in s.suite.jobs.iter().rev() {
                let (row, _) = ui.allocate_exact_size(vec2(width - 16.0, 46.0), Sense::hover());
                card(ui, row, RAISED);
                let p = ui.painter();
                let name = job.output.file_name().unwrap_or_default().to_string_lossy().into_owned();
                p.text(row.left_top() + vec2(10.0, 12.0), Align2::LEFT_CENTER, elide(ui, &name, sb(12.5), row.width() - 60.0), sb(12.5), TEXT);
                let (note, colour) = match &job.state {
                    JobState::Waiting => ("Waiting".to_owned(), DIM),
                    JobState::Running(p) => (format!("{:.0}%", p * 100.0), DIM),
                    JobState::Done => ("Done".to_owned(), DIM),
                    JobState::Cancelled => ("Cancelled".to_owned(), FAINT),
                    JobState::Failed(why) => (why.clone(), ACCENT),
                };
                if let JobState::Running(done) = job.state {
                    let bar = Rect::from_min_max(pos2(row.left() + 10.0, row.bottom() - 14.0), pos2(row.right() - 84.0, row.bottom() - 10.0));
                    p.rect_filled(bar, 2.0, SUNK);
                    p.rect_filled(Rect::from_min_size(bar.min, vec2(bar.width() * done.clamp(0.0, 1.0), bar.height())), 2.0, LIT);
                    p.text(pos2(bar.right() + 6.0, bar.center().y), Align2::LEFT_CENTER, note, f(11.0), colour);
                } else {
                    p.text(row.left_top() + vec2(10.0, 32.0), Align2::LEFT_CENTER, elide(ui, &note, f(11.5), row.width() - 60.0), f(11.5), colour);
                }
                let slot = Rect::from_min_size(pos2(row.right() - 36.0, row.center().y - 14.0), vec2(28.0, 28.0));
                if !job.finished() {
                    if icon_button(ui, slot, ("job-cancel", job.id), ico::CLOSE).on_hover_text("Cancel this export").clicked() {
                        cancel = Some(job.id);
                    }
                } else if job.state == JobState::Done {
                    if icon_button(ui, slot, ("job-show", job.id), ico::FOLDER).on_hover_text("Show the file").clicked() {
                        win::reveal(&job.output);
                    }
                } else if icon_button(ui, slot, ("job-forget", job.id), ico::CLOSE).on_hover_text("Take it off the list").clicked() {
                    forget = Some(job.id);
                }
            }
            if s.suite.jobs.iter().any(|j| j.finished()) {
                let (row, _) = ui.allocate_exact_size(vec2(width - 16.0, 30.0), Sense::hover());
                if button(ui, row, "jobs-clear", "", "Clear finished", false, Kind::Ghost).clicked() {
                    s.suite.jobs.retain(|j| !j.finished());
                }
            }
        });
    });
    if let Some(job) = cancel {
        s.actions.push(Action::CancelExport(job));
    }
    if let Some(job) = forget {
        s.suite.jobs.retain(|j| j.id != job);
    }
    let elsewhere = ui.input(|i| i.pointer.any_click()) && !area.response.contains_pointer() && !ui.rect_contains_pointer(Rect::from_center_size(s.suite.jobs_anchor - vec2(60.0, 14.0), vec2(160.0, 30.0)));
    if elsewhere || ui.input(|i| i.key_pressed(Key::Escape)) {
        s.suite.jobs_open = false;
    }
}

/// Opens the export dialog for the open project.
pub(crate) fn export_now(s: &mut State) {
    stop_playing(s);
    let src = s.suite.canvas_size();
    s.suite.project_mut().export.sync_preset_bitrate(src);
    s.suite.export_open = true;
}

/// Opens the saved project in `file`, or switches to it when it is open, and says
/// whether that worked.
pub(crate) fn open_saved(s: &mut State, file: &std::path::Path) -> bool {
    stop_playing(s);
    match s.suite.open_project(file) {
        Ok(_) => {
            let paths: Vec<PathBuf> = s.suite.project().doc.media.iter().map(|m| m.path.clone()).collect();
            s.actions.extend(paths.into_iter().map(Action::LoadMedia));
            true
        }
        Err(why) => {
            s.say(why, true);
            false
        }
    }
}

/// Moves a saved project and its stills to the Recycle Bin, closing it first when open.
pub(crate) fn recycle_project(s: &mut State, file: &std::path::Path) {
    if let Some(idx) = s.suite.projects.iter().position(|p| p.file.as_deref() == Some(file)) {
        stop_playing(s);
        if s.suite.projects.len() == 1 {
            let taken: Vec<String> = saved_projects(&s.projects_folder).into_iter().map(|p| p.name).collect();
            s.suite.new_project(&taken);
        }
        s.suite.close_project(idx);
    }
    if win::recycle(file) {
        let stills = file.with_extension("stills");
        if stills.is_dir() {
            win::recycle(&stills);
        }
        s.suite.saved = None;
        s.say("Project moved to the Recycle Bin", false);
    } else {
        s.say("Could not move the project to the Recycle Bin", true);
    }
}

pub(crate) fn ago(modified: std::time::SystemTime) -> String {
    let minutes = modified.elapsed().map_or(0, |d| d.as_secs() / 60);
    match minutes {
        0 => "just now".to_owned(),
        1..60 => format!("{minutes} min ago"),
        60..1440 => format!("{} h ago", minutes / 60),
        _ => format!("{} days ago", minutes / 1440),
    }
}

fn projects_modal(ui: &mut Ui, full: Rect, s: &mut State) {
    let mut open = None;
    let mut recycle = None;
    let mut close = false;
    Area::new(ui.scope_id().with("suite-projects-modal")).order(Order::Foreground).fixed_pos(full.min).show(ui.ctx(), |ui| {
        ui.painter().rect_filled(ui.ctx().content_rect(), 0.0, Color32::from_black_alpha(170));
        let modal = Rect::from_center_size(full.center(), vec2(520.0, 560.0f32.min(full.height() - 24.0)));
        card(ui, modal, MODAL);
        outline(ui.painter(), modal, R, 1.0, BORDER_HI);
        let inner = modal.shrink(18.0);
        let head = Rect::from_min_size(inner.min, vec2(inner.width(), 28.0));
        ui.painter().text(head.left_center(), Align2::LEFT_CENTER, "Projects", sb(16.0), TEXT);
        if icon_button(ui, Rect::from_min_size(pos2(head.right() - 28.0, head.top()), vec2(28.0, 28.0)), "projects-close", ico::CLOSE).clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
            close = true;
        }
        let body = Rect::from_min_max(pos2(inner.left(), head.bottom() + 12.0), inner.max);
        let list = s.suite.projects_list.as_deref().unwrap_or_default();
        if list.is_empty() {
            ui.painter().text(body.center(), Align2::CENTER_CENTER, "No saved projects yet. Projects save themselves as you edit.", f(12.5), FAINT);
            return;
        }
        let mut child = ui.new_child(UiBuilder::new().max_rect(body));
        child.spacing_mut().item_spacing.y = 4.0;
        let faded = ScrollArea::vertical().id_salt("suite-projects-scroll").auto_shrink(false).show(&mut child, |ui| {
            for project in list {
                let (row, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 50.0), Sense::click());
                let is_open = s.suite.projects.iter().any(|p| p.file.as_deref() == Some(project.file.as_path()));
                card(ui, row, if ui.rect_contains_pointer(row) { RAISED } else { INSET });
                let p = ui.painter();
                p.text(pos2(row.left() + 12.0, row.top() + 17.0), Align2::LEFT_CENTER, elide(ui, &project.name, sb(13.0), row.width() - 80.0), sb(13.0), TEXT);
                let clips = if project.clips == 1 { "1 clip".to_owned() } else { format!("{} clips", project.clips) };
                let note = format!("{clips} · changed {}{}", ago(project.modified), if is_open { " · open" } else { "" });
                p.text(pos2(row.left() + 12.0, row.top() + 35.0), Align2::LEFT_CENTER, note, f(11.5), DIM);
                let bin = Rect::from_min_size(pos2(row.right() - 36.0, row.center().y - 14.0), vec2(28.0, 28.0));
                if icon_button(ui, bin, ("project-recycle", project.file.as_path()), ico::DELETE).on_hover_text("Move to the Recycle Bin").clicked() {
                    recycle = Some(project.file.clone());
                } else if resp.clicked() {
                    open = Some(project.file.clone());
                }
            }
        });
        fade_scroll(child.painter(), &faded, MODAL);
    });
    if let Some(file) = open
        && open_saved(s, &file)
    {
        close = true;
    }
    if let Some(file) = recycle {
        recycle_project(s, &file);
        s.suite.projects_list = Some(saved_projects(&s.projects_folder));
    }
    if close {
        s.suite.projects_list = None;
    }
}

/// Top strip of Suite: switch between open projects, rename one (double-click), close
/// tabs, start a new project, or open a saved one.
/// J and L: play backwards or forwards, faster with each press the same way (1, 2, 4,
/// 8 times). Only forward at normal speed is heard.
fn shuttle(s: &mut State, way: i8) {
    let now = s.suite.shuttle;
    let next = if now.signum() == way && s.suite.playing { (now * 2).clamp(-8, 8) } else { way };
    stop_playing(s);
    s.suite.shuttle = next;
    if next == 1 {
        toggle_playback(s);
    } else {
        s.suite.playing = true;
    }
}

fn toggle_playback(s: &mut State) {
    if s.suite.duration() <= 0 {
        return;
    }
    if s.suite.playing {
        stop_playing(s);
    } else {
        s.suite.playing = true;
        s.suite.shuttle = 1;
        let (start, stop) = if s.suite.looping { play_range(&s.suite.project().doc) } else { (0, s.suite.duration()) };
        let at = s.suite.project().playhead;
        if at < start || at >= stop - ticks(0.05) {
            s.suite.project_mut().playhead = start;
        }
        s.suite.play_gen = s.suite.play_gen.wrapping_add(1).max(1);
        s.actions.push(Action::PlayAudio);
    }
}

fn clock(t: Ticks) -> String {
    let tenths = (secs(t).max(0.0) * 10.0).round() as u32;
    format!("{}:{:02}.{}", tenths / 600, (tenths / 10) % 60, tenths % 10)
}

/// The viewer of Spectrum, FX and Focus: the picture over the transport and the page's
/// controls.
fn preview_panel(ui: &mut Ui, r: Rect, s: &mut State) {
    card(ui, r, PANEL);
    let inner = r.shrink(8.0);
    let bar = Rect::from_min_max(pos2(inner.left(), inner.bottom() - 34.0), inner.max);
    let view = Rect::from_min_max(inner.min, pos2(inner.right(), bar.top() - 6.0));
    ui.painter().rect_filled(view, R - 2.0, Color32::BLACK);
    viewer_picture(ui, view.shrink(2.0), s);

    let mut row = Row(bar);
    let play_glyph = if s.suite.playing { ico::PAUSE } else { ico::PLAY };
    if icon_button(ui, row.left(34.0), "suite-play", play_glyph).on_hover_text("Play / Pause (Space)").clicked() {
        toggle_playback(s);
    }
    let rate = s.suite.project().doc.rate;
    let time_str = timecode(s.suite.project().playhead, rate);
    let shown = digits(ui, row.left(132.0).left_center() + vec2(4.0, 0.0), Align2::LEFT_CENTER, &time_str, 1.8, TEXT);
    ui.interact(shown, ui.scope_id().with("suite-timecode"), Sense::hover()).on_hover_text(format!("Length {} · {} fps", timecode(s.suite.duration(), rate), trim_number(rate.fps() as f32)));
    if s.suite.shuttle != 0 && s.suite.shuttle != 1 {
        ui.painter().text(row.left(40.0).left_center(), Align2::LEFT_CENTER, format!("{}×", s.suite.shuttle), f(12.0), DIM);
    }

    if s.page != Page::Spectrum && row.0.width() >= 34.0 && icon_button(ui, row.right(34.0), "suite-scopes", ico::SCOPES).on_hover_text("Scopes: waveform, vectorscope and histogram").clicked() {
        s.suite.scopes_open ^= true;
        s.suite.mixer_open = false;
        s.suite.mark_dirty();
    }
    if !matches!(s.page, Page::Spectrum | Page::Fx) && row.0.width() >= 34.0 && icon_button(ui, row.right(34.0), "suite-mixer", ico::SOUND).on_hover_text("Mixer: track levels, buses and the master").clicked() {
        s.suite.mixer_open ^= true;
        s.suite.scopes_open = false;
    }
    if row.0.width() >= 34.0 && icon_button(ui, row.right(34.0), "suite-export-frame", ico::CAMERA).on_hover_text("Save the picture under the playhead as a PNG").clicked() {
        s.actions.push(Action::ExportFrame);
    }
    row.right(6.0);
    if s.page == Page::Spectrum {
        return compare_controls(ui, &mut row, s);
    }
    if s.page == Page::Fx {
        let label = if s.suite.board_open { "Timeline" } else { "Node board" };
        if button(ui, row.right(button_w(ui, "", label, false)), "suite-board", "", label, false, Kind::Plain).on_hover_text("Show the selected clip's node board where the timeline is, or the timeline again").clicked() {
            s.suite.board_open ^= true;
        }
        row.right(6.0);
    }
    let canvas = s.suite.project().doc.canvas;
    let backgrounds = [Background::Black, Background::White, Background::Blur];
    let back_at = backgrounds.iter().position(|b| *b == canvas.background).unwrap_or(0);
    let back_r = row.right(104.0);
    let back = dropdown(ui, back_r.shrink2(vec2(0.0, 1.0)), "suite-background", &["Black", "White", "Blurred"], back_at);
    row.right(6.0);
    let shape_at = Aspect::ALL.iter().position(|a| *a == canvas.aspect).unwrap_or(0);
    let shape = dropdown(ui, row.right(96.0).shrink2(vec2(0.0, 1.0)), "suite-aspect", &Aspect::ALL.map(Aspect::name), shape_at);
    if let Some(pick) = back {
        s.suite.project_mut().doc.canvas.background = backgrounds[pick];
        s.suite.mark_dirty();
    }
    if let Some(pick) = shape {
        s.suite.project_mut().doc.canvas.aspect = Aspect::ALL[pick];
        s.suite.mark_dirty();
    }
}

/// What the viewer's right-click menu asked for.
enum ViewerPick {
    Frame,
    Still,
    Scopes,
    Mixer,
    Shape(Aspect),
    Background(Background),
    Export,
}

/// The program picture fitted into `well`, or what stands in for it, with what the
/// pointer does on it: the right-click menu, moving the chosen clip or text, Focus's
/// spots and Spectrum's wipe. Returns where the picture is shown.
fn viewer_picture(ui: &mut Ui, well: Rect, s: &mut State) -> Option<Rect> {
    let (faint, dim) = if skin(ui) == Skin::Studio { (kit::studio::FAINT, kit::studio::DIM) } else { (FAINT, DIM) };
    let p = ui.painter().clone();
    let proj_empty = s.suite.project().doc.video_clips().next().is_none() && s.suite.project().doc.text_clips().next().is_none();
    let audio_only = proj_empty && s.suite.project().doc.audio_clips().next().is_some();
    if proj_empty && !audio_only {
        p.text(well.center(), Align2::CENTER_CENTER, "Drag media onto the timeline to begin editing", f(13.5), faint);
        return None;
    }
    if audio_only {
        p.text(well.center(), Align2::CENTER_CENTER, "Audio-only timeline", f(13.5), dim);
        return None;
    }
    let Some(tex) = &s.suite.preview else {
        p.text(well.center(), Align2::CENTER_CENTER, "Rendering preview…", f(13.0), faint);
        return None;
    };
    let shown = match studio::picture_points(ui, s).filter(|_| s.page == Page::Studio) {
        Some(full) => studio::picture_zoomed(ui, well, tex, full, s.suite.viewer_zoom, s.suite.viewer_pan),
        None => picture(ui, well, tex, 0.0),
    };
    let drag = ui.interact(shown.intersect(well), ui.scope_id().with("suite-preview-drag"), Sense::click_and_drag());
    let mut viewer_pick = None;
    drag.context_menu(|ui| {
        let mut pick = |ui: &mut Ui, label: &str, what: ViewerPick| {
            if ui.button(label).clicked() {
                viewer_pick = Some(what);
                ui.close();
            }
        };
        pick(ui, "Save this frame as a PNG", ViewerPick::Frame);
        if s.page == Page::Spectrum {
            pick(ui, "Keep it as a still", ViewerPick::Still);
        }
        if s.page == Page::Studio {
            pick(ui, if s.suite.scopes_open { "Hide the scopes" } else { "Show the scopes" }, ViewerPick::Scopes);
            pick(ui, if s.suite.mixer_open { "Hide the mixer" } else { "Show the mixer" }, ViewerPick::Mixer);
            canvas_menus(ui, s.suite.project().doc.canvas, &mut viewer_pick);
        }
        if ui.button("Export…").clicked() {
            viewer_pick = Some(ViewerPick::Export);
            ui.close();
        }
    });
    if let Some(pick) = viewer_pick {
        apply_viewer_pick(s, pick);
    }
    let mend_on = match s.suite.project().selected() {
        Some(Selection::Video(vid)) if s.page == Page::Focus => Some(vid),
        _ => None,
    };
    if let Some(vid) = mend_on {
        mend_in_viewer(ui, shown, s, vid);
    }
    match s.suite.project().selected().filter(|_| mend_on.is_none() || !s.suite.mending) {
        Some(Selection::Text(tid)) => {
            if let (true, Some(pos)) = (drag.dragged_by(PointerButton::Primary), drag.interact_pointer_pos())
                && let Some(tc) = s.suite.project_mut().doc.text_clip_mut(tid)
            {
                tc.overlay.x = ((pos.x - shown.left()) / shown.width().max(1.0)).clamp(0.05, 0.95);
                tc.overlay.y = ((pos.y - shown.top()) / shown.height().max(1.0)).clamp(0.05, 0.95);
                s.suite.mark_dirty();
            }
        }
        Some(Selection::Video(vid)) => {
            let moved = drag.drag_delta() / shown.size().max(vec2(1.0, 1.0));
            let playhead = s.suite.project().playhead;
            if drag.dragged_by(PointerButton::Primary)
                && moved != Vec2::ZERO
                && let Some(clip) = s.suite.project_mut().doc.video_clip_mut(vid)
            {
                let source = clip.source_at(playhead);
                let mut place = clip.transform_at(source);
                place.x = (place.x + moved.x).clamp(-0.5, 1.5);
                place.y = (place.y + moved.y).clamp(-0.5, 1.5);
                clip.set_transform_at(source, place);
                s.suite.mark_dirty();
            }
            if drag.dragged_by(PointerButton::Primary) || (drag.hovered() && !drag.dragged()) {
                ui.ctx().set_cursor_icon(CursorIcon::Move);
            }
        }
        _ => {}
    }
    if s.page == Page::Spectrum {
        compare_wipe(ui, shown, s);
    }
    if s.suite.preview_undecodable {
        let why = "A clip here cannot be shown: its file is missing, or Windows has no decoder for its codec (HEVC and AV1 need the Windows Video Extensions).";
        let seen = shown.intersect(well);
        let text = p.layout(why.to_owned(), f(12.0), TEXT, seen.width() - 24.0);
        let note = Rect::from_min_size(pos2(seen.left() + 8.0, seen.bottom() - text.size().y - 18.0), vec2(seen.width() - 16.0, text.size().y + 10.0));
        p.rect_filled(note, R - 2.0, Color32::from_black_alpha(200));
        p.galley(note.min + vec2(4.0, 5.0), text, TEXT);
    }
    Some(shown)
}

fn canvas_menus(ui: &mut Ui, canvas: crate::doc::Canvas, pick: &mut Option<ViewerPick>) {
    ui.menu_button("Shape", |ui| {
        for aspect in Aspect::ALL {
            if ui.radio(aspect == canvas.aspect, aspect.name()).clicked() {
                *pick = Some(ViewerPick::Shape(aspect));
                ui.close();
            }
        }
    });
    ui.menu_button("Background", |ui| {
        for (background, name) in [(Background::Black, "Black"), (Background::White, "White"), (Background::Blur, "Blurred")] {
            if ui.radio(background == canvas.background, name).clicked() {
                *pick = Some(ViewerPick::Background(background));
                ui.close();
            }
        }
    });
}

fn apply_viewer_pick(s: &mut State, pick: ViewerPick) {
    match pick {
        ViewerPick::Frame => s.actions.push(Action::ExportFrame),
        ViewerPick::Still => {
            if let Some(picture) = s.suite.shown.clone() {
                s.suite.project_mut().grab_still(picture);
                s.say("Still kept", false);
            }
        }
        ViewerPick::Scopes => {
            s.suite.scopes_open ^= true;
            s.suite.mark_dirty();
        }
        ViewerPick::Mixer => s.suite.mixer_open ^= true,
        ViewerPick::Shape(aspect) => {
            s.suite.project_mut().doc.canvas.aspect = aspect;
            s.suite.mark_dirty();
        }
        ViewerPick::Background(background) => {
            s.suite.project_mut().doc.canvas.background = background;
            s.suite.mark_dirty();
        }
        ViewerPick::Export => export_now(s),
    }
}

fn still_textures(ctx: &Context, s: &mut State) -> Vec<TextureHandle> {
    s.suite
        .project_mut()
        .stills()
        .iter_mut()
        .enumerate()
        .map(|(n, still)| {
            let (w, h, rgba) = &still.picture;
            still.texture.get_or_insert_with(|| ctx.load_texture(format!("suite-still-{n}"), ColorImage::from_rgba_unmultiplied([*w, *h], rgba), TextureOptions::LINEAR)).clone()
        })
        .collect()
}

fn section_label(ui: &mut Ui, text: &str) {
    if !inspector::found(ui, text) {
        return;
    }
    if skin(ui) == Skin::Studio {
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
        ui.painter().text(pos2(row.left(), row.top() + 14.0), Align2::LEFT_CENTER, text, sb(11.5), kit::studio::TEXT);
        return;
    }
    ui.add_space(4.0);
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::hover());
    ui.painter().text(row.left_center(), Align2::LEFT_CENTER, text.to_uppercase(), sb(10.5), FAINT);
}

fn media_size(doc: &Doc, clip: &crate::doc::VideoClip) -> Option<(u32, u32)> {
    doc.media.iter().find(|m| m.id == clip.asset_id).map(|m| m.size).filter(|s| s.0 > 1 && s.1 > 1)
}

fn layer_place(shown: Rect, clip: &crate::doc::VideoClip, size: (u32, u32), playhead: Ticks) -> (Rect, f32) {
    let (cw, ch) = clip.correction.shaped_size(size.0 as usize, size.1 as usize);
    let place = clip.transform_at(clip.source_at(playhead));
    let fit = (shown.width() / cw as f32).min(shown.height() / ch as f32) * place.scale;
    (Rect::from_center_size(pos2(shown.left() + shown.width() * place.x, shown.top() + shown.height() * place.y), vec2(cw as f32 * fit, ch as f32 * fit)), place.rotation)
}

fn layer_quad(shown: Rect, clip: &crate::doc::VideoClip, size: (u32, u32), playhead: Ticks) -> ([Pos2; 4], Pos2) {
    let (picture, rotation) = layer_place(shown, clip, size, playhead);
    let centre = picture.center();
    let (sin, cos) = rotation.to_radians().sin_cos();
    let turned = |at: Pos2| {
        let d = at - centre;
        centre + vec2(d.x * cos - d.y * sin, d.x * sin + d.y * cos)
    };
    ([picture.left_top(), picture.right_top(), picture.right_bottom(), picture.left_bottom()].map(turned), centre)
}

fn corner_scale(from: f32, grab: Pos2, at: Pos2, centre: Pos2, snap: bool) -> f32 {
    let scale = from * (at - centre).length() / (grab - centre).length().max(1.0);
    let scale = if snap { (scale / 0.05).round() * 0.05 } else { scale };
    scale.clamp(0.1, 4.0)
}

/// The selected clip's spots over the viewer, their sources dragged into place, and a
/// new spot where the viewer is clicked while mending.
fn mend_in_viewer(ui: &Ui, shown: Rect, s: &mut State, vid: u64) {
    let proj = s.suite.project();
    let Some(clip) = proj.doc.video_clips().find(|c| c.id == vid) else { return };
    let Some(size) = media_size(&proj.doc, clip) else { return };
    let (picture, _) = layer_place(shown, clip, size, proj.playhead);
    let to_screen = |at: [f32; 2]| pos2(picture.left() + at[0] * picture.width(), picture.top() + at[1] * picture.height());
    let spots = clip.correction.spots.clone();
    let p = ui.painter().with_clip_rect(shown);
    let mut moved = None;
    for (i, spot) in spots.iter().enumerate() {
        let r = spot.radius * picture.width();
        let (at, from) = (to_screen(spot.at), to_screen(spot.from));
        p.line_segment([at, from], Stroke::new(1.0, Color32::from_white_alpha(90)));
        p.circle_stroke(from, r, Stroke::new(1.0, DIM));
        p.circle_stroke(at, r, Stroke::new(1.5, LIT));
        if s.suite.mending {
            let handle = ui.interact(Rect::from_center_size(from, Vec2::splat((r * 2.0).max(14.0))), ui.scope_id().with(("suite-spot-from", i)), Sense::drag());
            if handle.hovered() || handle.dragged() {
                ui.ctx().set_cursor_icon(CursorIcon::Grab);
            }
            if handle.dragged() {
                let d = handle.drag_delta() / picture.size().max(vec2(1.0, 1.0));
                moved = Some((i, [(spot.from[0] + d.x).clamp(0.0, 1.0), (spot.from[1] + d.y).clamp(0.0, 1.0)]));
            }
        }
    }
    let mut added = None;
    if s.suite.mending {
        let click = ui.interact(picture.intersect(shown), ui.scope_id().with("suite-mend"), Sense::click());
        click.widget_info(|| WidgetInfo::labeled(Role::Image, true, "Click a spot to mend it"));
        if click.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
        }
        if let (true, Some(pos)) = (click.clicked(), click.interact_pointer_pos()) {
            let at = [((pos.x - picture.left()) / picture.width()).clamp(0.0, 1.0), ((pos.y - picture.top()) / picture.height()).clamp(0.0, 1.0)];
            let radius = s.suite.spot_radius;
            let step = radius * 2.5;
            let across = if at[0] + step + radius <= 1.0 { at[0] + step } else { (at[0] - step).max(0.0) };
            added = Some(Spot { at, from: [across, at[1]], radius, heal: s.suite.spot_heal });
        }
    }
    if moved.is_some() || added.is_some() {
        if let Some(clip) = s.suite.project_mut().doc.video_clip_mut(vid) {
            if let Some((i, from)) = moved
                && let Some(spot) = clip.correction.spots.get_mut(i)
            {
                spot.from = from;
            }
            clip.correction.spots.extend(added);
        }
        s.suite.mark_dirty();
    }
}

/// The comparison left of the wipe, over the picture `shown`, and the wipe's handle.
fn compare_wipe(ui: &Ui, shown: Rect, s: &mut State) {
    let (reference, name) = match s.suite.compare {
        Compare::Off => return,
        Compare::Before => (s.suite.before.clone(), "Before".to_owned()),
        Compare::Still(n) => (still_textures(ui.ctx(), s).get(n).cloned(), format!("Still {}", n + 1)),
    };
    let Some(reference) = reference else { return };
    let x = shown.left() + shown.width() * s.suite.wipe.clamp(0.0, 1.0);
    let left = Rect::from_min_max(shown.min, pos2(x, shown.bottom()));
    let p = ui.painter();
    p.add(epaint::RectShape::filled(left, 0.0, Color32::WHITE).with_texture(reference.id(), Rect::from_min_max(pos2(0.0, 0.0), pos2(s.suite.wipe.clamp(0.0, 1.0), 1.0))));
    p.line_segment([pos2(x, shown.top()), pos2(x, shown.bottom())], Stroke::new(1.5, LIT));
    let label = |at: Pos2, align: Align2, text: &str| {
        let galley = p.layout_no_wrap(text.to_owned(), f(11.5), TEXT);
        let back = align.anchor_size(at, galley.size() + vec2(12.0, 6.0));
        p.rect_filled(back, R - 3.0, Color32::from_black_alpha(170));
        p.galley(back.min + vec2(6.0, 3.0), galley, TEXT);
    };
    label(shown.left_top() + vec2(8.0, 8.0), Align2::LEFT_TOP, &name);
    label(shown.right_top() + vec2(-8.0, 8.0), Align2::RIGHT_TOP, "Now");
    let grip = Rect::from_center_size(pos2(x, shown.center().y), vec2(16.0, shown.height()));
    let handle = ui.interact(grip, ui.scope_id().with("suite-wipe"), Sense::drag());
    handle.widget_info(|| WidgetInfo::labeled(Role::Slider, true, "Wipe"));
    if handle.hovered() || handle.dragged() {
        ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
    }
    if let (true, Some(pos)) = (handle.dragged(), handle.interact_pointer_pos()) {
        s.suite.wipe = ((pos.x - shown.left()) / shown.width().max(1.0)).clamp(0.0, 1.0);
    }
    ui.painter().circle_filled(pos2(x, shown.center().y), 6.0, LIT);
}

/// The Spectrum page's viewer controls: what to compare with, and a still to keep.
fn compare_controls(ui: &mut Ui, row: &mut Row, s: &mut State) {
    let still_w = button_w(ui, ico::PLUS, "Still", false);
    if button(ui, row.right(still_w), "suite-grab-still", ico::PLUS, "Still", false, Kind::Plain).on_hover_text("Keep this picture as a still, to compare grades against").clicked() {
        if let Some(picture) = s.suite.shown.clone() {
            s.suite.project_mut().grab_still(picture);
            let count = s.suite.project_mut().stills().len();
            s.suite.compare = Compare::Still(count - 1);
            s.say(&format!("Still {count} kept"), false);
        }
    }
    row.right(6.0);
    let count = s.suite.project_mut().stills().len();
    let mut names = vec!["No comparison".to_owned(), "Before the grade".to_owned()];
    names.extend((1..=count).map(|n| format!("Still {n}")));
    let at = match s.suite.compare {
        Compare::Off => 0,
        Compare::Before => 1,
        Compare::Still(n) if n < count => n + 2,
        Compare::Still(_) => 0,
    };
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    if let Some(pick) = dropdown(ui, row.right(176.0).shrink2(vec2(0.0, 1.0)), "suite-compare", &names, at) {
        s.suite.compare = match pick {
            0 => Compare::Off,
            1 => Compare::Before,
            n => Compare::Still(n - 2),
        };
        s.suite.mark_dirty();
    }
}

/// Top-right tile: Inspector for the selected Video/Photo, Text, or Audio clip.
fn scopes_panel(ui: &mut Ui, r: Rect, s: &mut State, closable: bool) {
    let studio = skin(ui) == Skin::Studio;
    let inner = if studio { kit::studio::panel(ui.painter(), r, false) } else { tile(ui, r, "Scopes", "", false) };
    let close = if studio { Rect::from_center_size(pos2(inner.right() - 9.0, inner.top() + 9.0), vec2(20.0, 20.0)) } else { Rect::from_min_size(pos2(inner.right() - 28.0, r.top() + 6.0), vec2(28.0, 28.0)) };
    if closable && icon_button(ui, close, "scopes-close", ico::CLOSE).on_hover_text("Back to the inspector").clicked() {
        s.suite.scopes_open = false;
        return;
    }
    let Some(scopes) = &s.suite.scopes else {
        ui.painter().text(inner.center(), Align2::CENTER_CENTER, "The scopes show once the preview draws", f(12.5), FAINT);
        return;
    };
    let names = ["Waveform", "Vectorscope", "Histogram"];
    let mut y = inner.top();
    let tall = (inner.height() - 3.0 * 22.0) / 3.0;
    for (texture, name) in scopes.iter().zip(names) {
        ui.painter().text(pos2(inner.left(), y + 9.0), Align2::LEFT_CENTER, name, f(11.5), DIM);
        let well = Rect::from_min_size(pos2(inner.left(), y + 18.0), vec2(inner.width(), tall - 4.0));
        ui.painter().rect_filled(well, R - 4.0, SUNK);
        picture(ui, well.shrink(4.0), texture, 0.0);
        y = well.bottom() + 4.0;
    }
}

fn meter(ui: &Ui, r: Rect, level: f32) {
    ui.painter().rect_filled(r, 2.0, SUNK);
    let db = if level > 1e-5 { 20.0 * level.log10() } else { -60.0 };
    let lit = ((db + 60.0) / 60.0).clamp(0.0, 1.0);
    let colour = if db > -1.0 { ACCENT } else { LIT };
    ui.painter().rect_filled(Rect::from_min_size(r.min, vec2(r.width() * lit, r.height())), 2.0, colour);
}

fn mixer_panel(ui: &mut Ui, r: Rect, s: &mut State) {
    let inner = kit::studio::panel(ui.painter(), r, true);
    let installed = s.suite.installed_plugins.get_or_insert_with(|| installed(&plugin_folders())).clone();
    let mut want_plugin = None;
    let mut want_window = None;
    let playhead_at = f64::from(secs(s.suite.project().playhead));
    let near = f64::from(secs(s.suite.project().doc.rate.frame())) / 2.0;
    let doc = &s.suite.project().doc;
    let tracks: Vec<TrackRef> = (0..doc.video.len()).map(|index| TrackRef { kind: TrackKind::Video, index }).chain((0..doc.audio.len()).map(|index| TrackRef { kind: TrackKind::Audio, index })).collect();
    let levels: Vec<f32> = tracks.iter().map(|t| s.suite.level(*t)).collect();
    let mut changed = false;
    let mut child = ui.new_child(UiBuilder::new().max_rect(inner));
    kit::studio::scroll_style(&mut child);
    child.spacing_mut().item_spacing.y = 6.0;
    let faded = ScrollArea::vertical().id_salt("suite-mixer").auto_shrink(false).show(&mut child, |ui| {
        ui.set_max_width((inner.width() - 12.0).max(120.0));
        let doc = &mut s.suite.project_mut().doc;
        let mut bus_names: Vec<String> = vec!["Master".to_owned()];
        bus_names.extend(doc.buses.iter().map(|b| b.name.clone()));
        let bus_ids: Vec<Option<u64>> = [None].into_iter().chain(doc.buses.iter().map(|b| Some(b.id))).collect();
        for (track, level) in tracks.iter().zip(&levels) {
            let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 54.0), Sense::hover());
            card(ui, row, INSET);
            let name = if track.kind == TrackKind::Video { format!("{} sound", track.name()) } else { track.name() };
            ui.painter().text(row.left_top() + vec2(10.0, 13.0), Align2::LEFT_CENTER, name, sb(11.5), TEXT);
            meter(ui, Rect::from_min_max(pos2(row.left() + 90.0, row.top() + 9.0), pos2(row.right() - 10.0, row.top() + 17.0)), *level);
            let count = effects_count(doc, PluginTarget::Track(*track));
            let (volume, muted, bus) = match track.kind {
                TrackKind::Video => {
                    let on = &mut doc.video[track.index];
                    (&mut on.volume, &mut on.muted, &mut on.bus)
                }
                _ => {
                    let on = &mut doc.audio[track.index];
                    (&mut on.volume, &mut on.muted, &mut on.bus)
                }
            };
            let lower = Rect::from_min_max(pos2(row.left() + 10.0, row.top() + 26.0), pos2(row.right() - 10.0, row.bottom() - 4.0));
            let mut parts = Row(lower);
            if icon_button(ui, parts.left(26.0), ("mix-mute", track.kind, track.index), if *muted { ico::MUTED } else { ico::SOUND }).on_hover_text("Mute the track").clicked() {
                *muted ^= true;
                changed = true;
            }
            let routing = parts.right(110.0);
            let place = PluginTarget::Track(*track);
            let effects_open = effects_button(ui, parts.right(48.0), place, count);
            let at = bus_ids.iter().position(|b| b == bus).unwrap_or(0);
            let names: Vec<&str> = bus_names.iter().map(String::as_str).collect();
            if let Some(pick) = dropdown(ui, routing.shrink2(vec2(0.0, 1.0)), ("mix-bus", track.kind, track.index), &names, at) {
                *bus = bus_ids[pick];
                changed = true;
            }
            let fader = parts.left(parts.0.width());
            if let Some(v) = slider(ui, Rect::from_center_size(fader.center(), vec2(fader.width() - 8.0, 18.0)), ("mix-vol", track.kind, track.index), *volume, 0.0, 2.0) {
                *volume = v;
                changed = true;
            }
            if effects_open && let Some(effects) = doc.effects_mut(place) {
                let (edited, add) = effects_rows(ui, place, effects, &installed, &mut want_window, playhead_at, near);
                changed |= edited;
                if let Some(path) = add {
                    want_plugin = Some((path, place));
                }
            }
        }
        let (label, _) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::hover());
        ui.painter().text(label.left_center(), Align2::LEFT_CENTER, "Buses", f(12.0), DIM);
        let mut gone = None;
        for bus in &mut doc.buses {
            let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
            card(ui, row, INSET);
            let mut parts = Row(row.shrink2(vec2(10.0, 4.0)));
            ui.painter().text(parts.left(80.0).left_center(), Align2::LEFT_CENTER, elide(ui, &bus.name, sb(11.5), 80.0), sb(11.5), TEXT);
            if icon_button(ui, parts.right(26.0), ("bus-remove", bus.id), ico::CLOSE).on_hover_text("Remove the bus; its tracks go to the master").clicked() {
                gone = Some(bus.id);
            }
            if icon_button(ui, parts.right(26.0), ("bus-mute", bus.id), if bus.muted { ico::MUTED } else { ico::SOUND }).clicked() {
                bus.muted ^= true;
                changed = true;
            }
            let place = PluginTarget::Bus(bus.id);
            let effects_open = effects_button(ui, parts.right(48.0), place, bus.effects.len());
            let fader = parts.left(parts.0.width());
            if let Some(v) = slider(ui, Rect::from_center_size(fader.center(), vec2(fader.width() - 8.0, 18.0)), ("bus-vol", bus.id), bus.volume, 0.0, 2.0) {
                bus.volume = v;
                changed = true;
            }
            if effects_open {
                let (edited, add) = effects_rows(ui, place, &mut bus.effects, &installed, &mut want_window, playhead_at, near);
                changed |= edited;
                if let Some(path) = add {
                    want_plugin = Some((path, place));
                }
            }
        }
        if let Some(id) = gone {
            doc.remove_bus(id);
            changed = true;
        }
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
        if button(ui, row, "bus-add", ico::PLUS, "Add a bus", false, Kind::Ghost).clicked() {
            let name = ["Dialogue", "Music", "Effects"].get(doc.buses.len()).map_or_else(|| format!("Bus {}", doc.buses.len() + 1), |n| (*n).to_owned());
            doc.add_bus(&name);
            changed = true;
        }
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
        card(ui, row, RAISED);
        let mut parts = Row(row.shrink2(vec2(10.0, 4.0)));
        ui.painter().text(parts.left(80.0).left_center(), Align2::LEFT_CENTER, "Master", sb(11.5), TEXT);
        let fader = parts.left(parts.0.width());
        if let Some(v) = slider(ui, Rect::from_center_size(fader.center(), vec2(fader.width() - 8.0, 18.0)), "master-vol", doc.master, 0.0, 2.0) {
            doc.master = v;
            changed = true;
        }
        let (label, _) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::hover());
        ui.painter().text(label.left_center(), Align2::LEFT_CENTER, "Master effects", f(12.0), DIM);
        let (edited, add) = effects_rows(ui, PluginTarget::Master, &mut doc.effects, &installed, &mut want_window, playhead_at, near);
        changed |= edited;
        if let Some(path) = add {
            want_plugin = Some((path, PluginTarget::Master));
        }
    });
    fade_scroll(child.painter(), &faded, PANEL);
    if changed {
        s.suite.mark_dirty();
    }
    if let Some((path, place)) = want_plugin {
        s.actions.push(Action::AddPlugin(path, place));
    }
    if let Some((place, index)) = want_window {
        s.actions.push(Action::OpenEditor(place, index));
    }
}

fn effects_count(doc: &mut Doc, place: PluginTarget) -> usize {
    doc.effects_mut(place).map_or(0, |e| e.len())
}

/// The button that shows or hides the effects of a track or bus; whether they show.
fn effects_button(ui: &Ui, r: Rect, place: PluginTarget, count: usize) -> bool {
    let open_id = ui.scope_id().with(("fx-place-open", place));
    let open = ui.data(|d| d.get_temp::<bool>(open_id)).unwrap_or(false);
    let label = if count > 0 { format!("FX {count}") } else { "FX".to_owned() };
    if button(ui, r.shrink2(vec2(0.0, 1.0)), ("fx-place", place), "", &label, false, if open { Kind::Plain } else { Kind::Ghost }).on_hover_text("Plugins on this sound").clicked() {
        ui.data_mut(|d| d.insert_temp(open_id, !open));
        return !open;
    }
    open
}

const NODE_SIZE: Vec2 = vec2(96.0, 30.0);

fn node_ports(node: &GraphNode, origin: Pos2) -> (Vec<Pos2>, Pos2) {
    let top = origin + vec2(node.pos[0], node.pos[1]);
    let n = node.kind.inputs();
    let inputs = (0..n).map(|i| top + vec2(0.0, NODE_SIZE.y * (i as f32 + 1.0) / (n as f32 + 1.0))).collect();
    (inputs, top + vec2(NODE_SIZE.x, NODE_SIZE.y / 2.0))
}

/// A clip's compositing graph: the nodes on a board, dragged by their bodies, wired by
/// dragging from an output (on the right) to an input (on the left), an input let go by
/// a click on it; the picked node's settings below, a node to add, and which node is
/// the output. Whether the graph changed, and whether a media file is wanted.
fn graph_rows(ui: &mut Ui, clip: u64, graph: &mut Option<Graph>, board_h: Option<f32>, settings: bool) -> (bool, bool) {
    let Some(g) = graph else {
        if inspector::button_row(ui, "gr-make", ico::PLUS, "Composite this clip with nodes", Kind::Plain, 32.0, "A graph of nodes whose output becomes the clip's picture") {
            *graph = Some(Graph::default());
            return (true, false);
        }
        return (false, false);
    };
    let mut changed = false;
    let mut want_media = false;
    let picked_id = Id::unique(("gr-picked", clip));
    let wire_id = Id::unique(("gr-wire", clip));
    let mut picked = ui.data(|d| d.get_temp::<u32>(picked_id)).unwrap_or(g.output);
    let mut node_menu: Option<(u32, bool)> = None;
    if let Some(board_h) = board_h {
        let (board, _) = ui.allocate_exact_size(vec2(ui.available_width(), board_h), Sense::hover());
        if skin(ui) == Skin::Studio {
            ui.painter().rect_filled(board, 3.0, kit::studio::WELL);
            outline(ui.painter(), board, 3.0, 1.0, kit::studio::RULE);
        } else {
            card(ui, board, SUNK);
        }
        let origin = board.min;
        let pointer = ui.input(|i| i.pointer.interact_pos());
        for node in &g.nodes {
            let (inputs, _) = node_ports(node, origin);
            for (port, from) in inputs.iter().zip(&node.inputs) {
                if let Some(source) = from.and_then(|f| g.node(f)) {
                    let (_, out) = node_ports(source, origin);
                    let bend = vec2(((port.x - out.x).abs() * 0.5).max(20.0), 0.0);
                    let curve = eframe::egui::epaint::CubicBezierShape::from_points_stroke([out, out + bend, *port - bend, *port], false, Color32::TRANSPARENT, Stroke::new(1.5, DIM));
                    ui.painter().add(curve);
                }
            }
        }
        let mut moved: Option<(u32, Vec2)> = None;
        let mut wire_from: Option<u32> = ui.data(|d| d.get_temp::<u32>(wire_id));
        let mut connect: Option<(u32, u32, usize)> = None;
        let mut cut: Option<(u32, usize)> = None;
        for node in &g.nodes {
            let rect = Rect::from_min_size(origin + vec2(node.pos[0], node.pos[1]), NODE_SIZE);
            let body = ui.interact(rect, ui.scope_id().with(("gr-node", clip, node.id)), Sense::click_and_drag());
            if body.clicked() || body.drag_started() {
                picked = node.id;
            }
            body.context_menu(|ui| {
                if node.id != g.output && ui.button("Make it the output").clicked() {
                    node_menu = Some((node.id, true));
                    ui.close();
                }
                if node.id != 0 && ui.button("Take this node away").clicked() {
                    node_menu = Some((node.id, false));
                    ui.close();
                }
            });
            if body.dragged() {
                moved = Some((node.id, body.drag_delta()));
            }
            let fill = if node.id == picked { LIFTED } else { RAISED };
            card(ui, rect, fill);
            if node.id == g.output {
                outline(ui.painter(), rect, R, 1.5, LIT);
            }
            ui.painter().text(rect.center(), Align2::CENTER_CENTER, node.kind.name(), sb(11.5), TEXT);
            let (inputs, out) = node_ports(node, origin);
            for (i, port) in inputs.iter().enumerate() {
                ui.painter().circle_filled(*port, 4.5, if node.inputs.get(i).copied().flatten().is_some() { TEXT } else { FAINT });
                let hit = ui.interact(Rect::from_center_size(*port, vec2(12.0, 12.0)), ui.scope_id().with(("gr-in", clip, node.id, i)), Sense::click());
                if hit.clicked() {
                    cut = Some((node.id, i));
                }
            }
            ui.painter().circle_filled(out, 4.5, ACCENT);
            let drag = ui.interact(Rect::from_center_size(out, vec2(14.0, 14.0)), ui.scope_id().with(("gr-out", clip, node.id)), Sense::drag());
            if drag.drag_started() {
                wire_from = Some(node.id);
            }
        }
        if let (Some(from), Some(at)) = (wire_from, pointer) {
            if let Some(source) = g.node(from) {
                ui.painter().line_segment([node_ports(source, origin).1, at], Stroke::new(1.5, ACCENT));
            }
            if ui.input(|i| i.pointer.any_released()) {
                for node in &g.nodes {
                    let (inputs, _) = node_ports(node, origin);
                    if let Some(i) = inputs.iter().position(|p| p.distance(at) < 10.0) {
                        connect = Some((from, node.id, i));
                    }
                }
                wire_from = None;
            }
        }
        ui.data_mut(|d| match wire_from {
            Some(from) => {
                d.insert_temp(wire_id, from);
            }
            None => d.remove::<u32>(wire_id),
        });
        if let Some((id, delta)) = moved
            && let Some(node) = g.nodes.iter_mut().find(|n| n.id == id)
        {
            node.pos = [(node.pos[0] + delta.x).clamp(0.0, board.width() - NODE_SIZE.x), (node.pos[1] + delta.y).clamp(0.0, board.height() - NODE_SIZE.y)];
            changed = true;
        }
        if let Some((from, to, i)) = connect
            && from != to
            && !g.would_loop(from, to)
            && let Some(node) = g.nodes.iter_mut().find(|n| n.id == to)
        {
            node.inputs.resize(node.kind.inputs(), None);
            node.inputs[i] = Some(from);
            changed = true;
        }
        if let Some((id, i)) = cut
            && let Some(slot) = g.nodes.iter_mut().find(|n| n.id == id).and_then(|n| n.inputs.get_mut(i))
        {
            *slot = None;
            changed = true;
        }
    }
    let studio = skin(ui) == Skin::Studio;
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), if studio { 32.0 } else { 30.0 }), Sense::hover());
    let mut buttons = Row(if studio { Rect::from_min_size(row.min + vec2(0.0, 4.0), vec2(row.width(), kit::studio::CONTROL_H)) } else { row });
    let add_r = buttons.left(button_w(ui, ico::PLUS, "Node", true));
    let add = button(ui, add_r, ("gr-add", clip), ico::PLUS, "Node", true, Kind::Plain);
    let mut names: Vec<&str> = NodeKind::palette().iter().map(|k| k.name()).collect();
    names.push("Media…");
    if let Some(pick) = popup(ui, &add, add_r, &names, usize::MAX) {
        match NodeKind::palette().into_iter().nth(pick) {
            Some(kind) => {
                let id = g.next_id();
                let n = kind.inputs();
                g.nodes.push(GraphNode { id, kind, inputs: vec![None; n], pos: [140.0, 20.0 + (id % 6) as f32 * 36.0] });
                picked = id;
                changed = true;
            }
            None => want_media = true,
        }
    }
    let (menu_output, menu_remove) = match node_menu {
        Some((id, output)) => {
            picked = id;
            (output, !output)
        }
        None => (false, false),
    };
    if menu_output || (picked != g.output && button(ui, buttons.left(button_w(ui, "", "Make it the output", false)), ("gr-output", clip), "", "Make it the output", false, Kind::Ghost).clicked()) {
        g.output = picked;
        changed = true;
    }
    if picked != 0 && (menu_remove || icon_button(ui, buttons.right(if studio { kit::studio::CONTROL_H } else { 28.0 }), ("gr-remove", clip), ico::CLOSE).on_hover_text("Take this node away").clicked()) {
        g.nodes.retain(|n| n.id != picked);
        g.nodes.iter_mut().flat_map(|n| n.inputs.iter_mut()).filter(|i| **i == Some(picked)).for_each(|i| *i = None);
        if g.output == picked {
            g.output = 0;
        }
        picked = g.output;
        changed = true;
    }
    if settings && let Some(node) = g.nodes.iter_mut().find(|n| n.id == picked) {
        changed |= node_settings(ui, clip, &mut node.kind);
    }
    if inspector::button_row(ui, ("gr-drop", clip), "", "Stop compositing with nodes", Kind::Ghost, 30.0, "") {
        *graph = None;
        return (true, false);
    }
    ui.data_mut(|d| d.insert_temp(picked_id, picked));
    (changed, want_media)
}

fn node_settings(ui: &mut Ui, clip: u64, kind: &mut NodeKind) -> bool {
    let mut changed = false;
    let pct = |v: f32| format!("{:.0}%", v * 100.0);
    match kind {
        NodeKind::Clip => {
            let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
            ui.painter().text(row.left_center(), Align2::LEFT_CENTER, "The clip's own picture", f(12.0), DIM);
        }
        NodeKind::Media { path } => {
            let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
            let name = path.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
            ui.painter().text(row.left_center(), Align2::LEFT_CENTER, elide(ui, &name, f(12.0), row.width()), f(12.0), DIM);
        }
        NodeKind::Solid { colour } => {
            for (i, name) in ["Red", "Green", "Blue", "Opacity"].into_iter().enumerate() {
                changed |= slider_row(ui, ("gn-solid", clip, i), name, &mut colour[i], 0.0, 1.0, pct);
            }
        }
        NodeKind::Transform { x, y, scale, rotation } => {
            changed |= slider_row(ui, ("gn-x", clip), "Across", x, -1.0, 1.0, |v| format!("{:+.0}%", v * 100.0));
            changed |= slider_row(ui, ("gn-y", clip), "Down", y, -1.0, 1.0, |v| format!("{:+.0}%", v * 100.0));
            changed |= slider_row(ui, ("gn-scale", clip), "Scale", scale, 0.1, 4.0, pct);
            changed |= slider_row(ui, ("gn-turn", clip), "Rotation", rotation, -180.0, 180.0, |v| format!("{v:+.0}°"));
        }
        NodeKind::Blur { radius } => changed |= slider_row(ui, ("gn-blur", clip), "Radius", radius, 0.0, 50.0, |v| format!("{v:.0} px")),
        NodeKind::Glow { radius, strength } => {
            changed |= slider_row(ui, ("gn-glow-r", clip), "Radius", radius, 1.0, 50.0, |v| format!("{v:.0} px"));
            changed |= slider_row(ui, ("gn-glow-s", clip), "Strength", strength, 0.0, 2.0, pct);
        }
        NodeKind::Grade(g) => {
            changed |= slider_row(ui, ("gn-exp", clip), "Exposure", &mut g.exposure, -2.0, 2.0, |v| format!("{v:+.2} EV"));
            changed |= slider_row(ui, ("gn-con", clip), "Contrast", &mut g.contrast, -1.0, 1.0, |v| format!("{:+.0}", v * 100.0));
            changed |= slider_row(ui, ("gn-sat", clip), "Saturation", &mut g.saturation, -1.0, 1.0, |v| format!("{:+.0}", v * 100.0));
            changed |= slider_row(ui, ("gn-bri", clip), "Brightness", &mut g.brightness, -1.0, 1.0, |v| format!("{:+.0}", v * 100.0));
            changed |= slider_row(ui, ("gn-tmp", clip), "Temperature", &mut g.temperature, -1.0, 1.0, |v| format!("{:+.0}", v * 100.0));
        }
        NodeKind::Key(k) => {
            let screens = [("Green screen", [0.1, 0.75, 0.2]), ("Blue screen", [0.1, 0.2, 0.8])];
            let at = screens.iter().position(|(_, c)| *c == k.colour).unwrap_or(0);
            if let Some(pick) = choice_row(ui, ("gn-screen", clip), "Screen", &["Green screen", "Blue screen"], at) {
                k.colour = screens[pick].1;
                changed = true;
            }
            changed |= slider_row(ui, ("gn-tol", clip), "Tolerance", &mut k.tolerance, 0.0, 0.5, |v| format!("{:.0}%", v * 200.0));
            changed |= slider_row(ui, ("gn-soft", clip), "Softness", &mut k.soft, 0.0, 0.3, |v| format!("{:.0}%", v * 100.0 / 0.3));
        }
        NodeKind::Mask(w) => changed |= window_rows(ui, "gn-mask", w),
        NodeKind::Merge { blend, opacity } => {
            let at = Blend::ALL.iter().position(|b| b == blend).unwrap_or(0);
            if let Some(pick) = choice_row(ui, ("gn-blend", clip), "Blend", &Blend::ALL.map(Blend::name), at) {
                *blend = Blend::ALL[pick];
                changed = true;
            }
            changed |= slider_row(ui, ("gn-op", clip), "Opacity", opacity, 0.0, 1.0, pct);
            let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::hover());
            ui.painter().text(row.left_center(), Align2::LEFT_CENTER, "The upper input goes over the lower", f(11.5), FAINT);
        }
    }
    changed
}

/// A clip's video effects from plugins: each switched on or off, taken out, its
/// settings shown by a click on its name; and the PC's effect plugins to add one from.
fn filter_rows(ui: &mut Ui, filters: &mut Vec<FilterSlot>, installed: &[PathBuf], at: f64, near: f64) -> (bool, Option<(PathBuf, String, Option<usize>)>) {
    let mut wanted = None;
    let mut changed = false;
    ui.add_space(6.0);
    let (label, _) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::hover());
    ui.painter().text(label.left_center(), Align2::LEFT_CENTER, "Plugin effects", f(12.0), DIM);
    let mut gone = None;
    for (i, slot) in filters.iter_mut().enumerate() {
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
        card(ui, row, INSET);
        let mut parts = Row(row.shrink2(vec2(10.0, 4.0)));
        let open_id = ui.scope_id().with(("vf-open", i));
        let open = ui.data(|d| d.get_temp::<bool>(open_id)).unwrap_or(false);
        if toggle(ui, Rect::from_center_size(parts.left(40.0).center(), vec2(40.0, 20.0)), ("vf-on", i), slot.enabled) {
            slot.enabled ^= true;
            changed = true;
        }
        parts.left(6.0);
        if icon_button(ui, parts.right(26.0), ("vf-remove", i), ico::CLOSE).on_hover_text("Take the effect off").clicked() {
            gone = Some(i);
        }
        let name_r = parts.left(parts.0.width());
        let label = format!("{}  ·  {}  ·  {} settings", slot.name, slot.format.name(), slot.params.len());
        if ui.interact(name_r, ui.scope_id().with(("vf-name", i)), Sense::click()).on_hover_text("Show or hide its settings").clicked() {
            ui.data_mut(|d| d.insert_temp(open_id, !open));
        }
        ui.painter().text(name_r.left_center(), Align2::LEFT_CENTER, elide(ui, &label, sb(11.5), name_r.width()), sb(11.5), TEXT);
        if slot.variants.len() > 1 {
            let short: Vec<&str> = slot.variants.iter().map(|v| v.rsplit('.').next().unwrap_or(v)).collect();
            let at = slot.variants.iter().position(|v| *v == slot.id).unwrap_or(0);
            if let Some(pick) = choice_row(ui, ("vf-variant", i), "Effect", &short, at) {
                wanted = Some((slot.path.clone(), slot.variants[pick].clone(), Some(i)));
            }
        }
        if open {
            for param in &mut slot.params {
                if keyed_param_row(ui, ("vf-param", i, param.id), param, &mut slot.keys, at, near) {
                    changed = true;
                }
            }
        }
    }
    if let Some(i) = gone {
        filters.remove(i);
        changed = true;
    }
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
    let add = button(ui, row, "vf-add", ico::PLUS, "Add a plugin effect", true, Kind::Ghost);
    let names: Vec<String> = installed
        .iter()
        .map(|p| format!("{}  ·  {}", p.file_stem().map_or_else(String::new, |n| n.to_string_lossy().into_owned()), FilterFormat::of(p).map_or("", FilterFormat::name)))
        .collect();
    let options: Vec<&str> = if names.is_empty() { vec!["No effect plugins found"] } else { names.iter().map(String::as_str).collect() };
    let picked = popup(ui, &add, row, &options, usize::MAX).and_then(|pick| installed.get(pick).cloned()).map(|path| (path, String::new(), None));
    (changed, picked.or(wanted))
}

/// The effects at one place in the mix: each switched on or off, taken out, its
/// settings shown by a click on its name; and the PC's CLAP plugins to add one from.
/// Whether any changed, and the plugin file picked to add.
fn effects_rows(ui: &mut Ui, place: PluginTarget, effects: &mut Vec<PluginSlot>, installed: &[PathBuf], opened: &mut Option<(PluginTarget, usize)>, at: f64, near: f64) -> (bool, Option<PathBuf>) {
    let mut changed = false;
    let mut gone = None;
    for (i, slot) in effects.iter_mut().enumerate() {
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
        card(ui, row, INSET);
        let mut parts = Row(row.shrink2(vec2(10.0, 4.0)));
        let open_id = ui.scope_id().with(("fx-open", place, i));
        let open = ui.data(|d| d.get_temp::<bool>(open_id)).unwrap_or(false);
        if toggle(ui, Rect::from_center_size(parts.left(40.0).center(), vec2(40.0, 20.0)), ("fx-on", place, i), slot.enabled) {
            slot.enabled ^= true;
            changed = true;
        }
        parts.left(6.0);
        if icon_button(ui, parts.right(26.0), ("fx-remove", place, i), ico::CLOSE).on_hover_text("Take the effect out").clicked() {
            gone = Some(i);
        }
        if button(ui, parts.right(52.0).shrink2(vec2(0.0, 2.0)), ("fx-window", place, i), "", "Open", false, Kind::Ghost).on_hover_text("Its own window; what you change there is kept").clicked() {
            *opened = Some((place, i));
        }
        let name_r = parts.left(parts.0.width());
        let label = format!("{}  ·  {}  ·  {} settings", slot.name, slot.format.name(), slot.params.len());
        if ui.interact(name_r, ui.scope_id().with(("fx-name", place, i)), Sense::click()).on_hover_text("Show or hide its settings").clicked() {
            ui.data_mut(|d| d.insert_temp(open_id, !open));
        }
        ui.painter().text(name_r.left_center(), Align2::LEFT_CENTER, elide(ui, &label, sb(11.5), name_r.width()), sb(11.5), TEXT);
        if open {
            for param in &mut slot.params {
                if keyed_param_row(ui, ("fx-param", place, i, param.id), param, &mut slot.keys, at, near) {
                    changed = true;
                }
            }
        }
    }
    if let Some(i) = gone {
        effects.remove(i);
        changed = true;
    }
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
    let add = button(ui, row, ("fx-add", place), ico::PLUS, "Add an effect", true, Kind::Ghost);
    let names: Vec<String> = installed
        .iter()
        .map(|p| format!("{}  ·  {}", p.file_stem().map_or_else(String::new, |n| n.to_string_lossy().into_owned()), PluginFormat::of(p).map_or("", PluginFormat::name)))
        .collect();
    let options: Vec<&str> = if names.is_empty() { vec!["No plugins found"] } else { names.iter().map(String::as_str).collect() };
    let picked = popup(ui, &add, row, &options, usize::MAX).and_then(|pick| installed.get(pick).cloned());
    (changed, picked)
}

fn inspector_panel(ui: &mut Ui, r: Rect, s: &mut State, tabs: &[InspectorTab]) {
    let sel = s.suite.project().selected();
    let page_title = match s.page {
        Page::Spectrum => Some("Colour"),
        Page::Fx => Some("Effects"),
        Page::Focus => Some("Focus"),
        Page::Studio | Page::Home | Page::Media => None,
    };
    let title = match sel {
        _ if page_title.is_some() => page_title.unwrap_or_default(),
        Some(Selection::Video(_)) => "Clip Inspector",
        Some(Selection::Text(_)) => "Text Inspector",
        Some(Selection::Audio(_)) => "Audio Inspector",
        None => "Inspector",
    };
    let inner = tile(ui, r, title, "", false);

    let Some(sel) = sel else {
        let p = ui.painter();
        let text = p.layout("Select a clip on the timeline to adjust Color Correction, Effects, Text, or Audio.".to_owned(), f(12.5), FAINT, inner.width() - 16.0);
        p.galley(inner.center() - text.size() / 2.0, text, FAINT);
        return;
    };

    match sel {
        Selection::Video(id) => video_inspector(ui, inner, s, id, tabs),
        Selection::Text(_) | Selection::Audio(_) => {
            let p = ui.painter();
            let text = p.layout("This page works on video and photo clips; text and sound are in Studio.".to_owned(), f(12.5), FAINT, inner.width() - 16.0);
            p.galley(inner.center() - text.size() / 2.0, text, FAINT);
        }
    }
}

fn slider_row(ui: &mut Ui, salt: impl Salt, label: &str, value: &mut f32, lo: f32, hi: f32, fmt: impl FnOnce(f32) -> String) -> bool {
    if !inspector::found(ui, label) {
        return false;
    }
    let track = if skin(ui) == Skin::Studio {
        let row = studio_slider_row(ui, 0.0, label, &fmt(*value));
        studio_slider_track(row)
    } else {
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::hover());
        let p = ui.painter();
        p.text(row.left_top() + vec2(0.0, 2.0), Align2::LEFT_TOP, label, f(12.0), DIM);
        p.text(row.right_top() + vec2(0.0, 2.0), Align2::RIGHT_TOP, fmt(*value), mono(11.5), TEXT);
        Rect::from_min_max(pos2(row.left(), row.top() + 22.0), pos2(row.right(), row.bottom()))
    };
    if let Some(nv) = slider(ui, track, salt, *value, lo, hi) {
        if (nv - *value).abs() > 1e-4 {
            *value = nv;
            return true;
        }
    }
    false
}

/// A plugin parameter's slider with a key button before its name: filled where a key
/// is at `at`, outlined where the parameter has keys elsewhere. Moving it sets the key
/// at `at` when the parameter has keys, else its one value; the button adds or takes
/// away the key there. Whether anything changed.
fn keyed_param_row(ui: &mut Ui, salt: impl Salt, param: &mut kaleido_suite_media::plugins::Param, keys: &mut Vec<kaleido_suite_media::plugins::ParamKey>, at: f64, near: f64) -> bool {
    use kaleido_suite_media::plugins::{set_key, value_at};
    if !inspector::found(ui, &param.name) {
        return false;
    }
    let here = keys.iter().any(|k| k.id == param.id && (k.at - at).abs() <= near);
    let animated = keys.iter().any(|k| k.id == param.id);
    let mut value = value_at(keys, param.id, at, param.value) as f32;
    let studio = skin(ui) == Skin::Studio;
    let (row, diamond) = if studio {
        let row = studio_slider_row(ui, 20.0, &param.name, &format!("{value:.2}"));
        (row, Rect::from_center_size(pos2(row.left() + 7.0, row.top() + 7.0), vec2(14.0, 14.0)))
    } else {
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::hover());
        (row, Rect::from_center_size(pos2(row.left() + 7.0, row.top() + 9.0), vec2(14.0, 14.0)))
    };
    let pressed = ui.interact(diamond, ui.scope_id().with((salt, "key")), Sense::click()).on_hover_text(if here { "Take away the key here" } else { "Add a key here" }).clicked();
    let corners = vec![diamond.center_top(), diamond.right_center(), diamond.center_bottom(), diamond.left_center()];
    let (lit, unlit) = if studio { (kit::studio::TEAL, kit::studio::FAINT) } else { (ACCENT, FAINT) };
    let shape = if here { eframe::egui::Shape::convex_polygon(corners, lit, Stroke::NONE) } else { eframe::egui::Shape::closed_line(corners, Stroke::new(1.2, if animated { lit } else { unlit })) };
    ui.painter().add(shape);
    let track = if studio {
        studio_slider_track(row)
    } else {
        let p = ui.painter();
        p.text(row.left_top() + vec2(20.0, 2.0), Align2::LEFT_TOP, &param.name, f(12.0), DIM);
        p.text(row.right_top() + vec2(0.0, 2.0), Align2::RIGHT_TOP, format!("{value:.2}"), mono(11.5), TEXT);
        Rect::from_min_max(pos2(row.left(), row.top() + 22.0), pos2(row.right(), row.bottom()))
    };
    let mut changed = false;
    if let Some(nv) = slider(ui, track, salt, value, param.min as f32, param.max as f32)
        && (nv - value).abs() > 1e-4
    {
        value = nv;
        if animated {
            set_key(keys, param.id, at, f64::from(value), near, false);
        } else {
            param.value = f64::from(value);
        }
        changed = true;
    }
    if pressed {
        set_key(keys, param.id, at, f64::from(value), near, here);
        changed = true;
    }
    changed
}

/// Studio's 41-tall slider row: `label` at `indent` and `value` on the right, both
/// centred 7 down. Returns the row.
fn studio_slider_row(ui: &mut Ui, indent: f32, label: &str, value: &str) -> Rect {
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 41.0), Sense::hover());
    let p = ui.painter();
    p.text(row.left_top() + vec2(indent, 7.0), Align2::LEFT_CENTER, label, f(12.0), kit::studio::DIM);
    p.text(row.right_top() + vec2(0.0, 7.0), Align2::RIGHT_CENTER, value, mono(11.5), kit::studio::TEXT);
    row
}

fn studio_slider_track(row: Rect) -> Rect {
    Rect::from_center_size(pos2(row.center().x, row.top() + 24.0), vec2(row.width(), 18.0))
}

fn choice_row(ui: &mut Ui, salt: impl Salt, label: &str, options: &[&str], at: usize) -> Option<usize> {
    if !inspector::found(ui, label) {
        return None;
    }
    if skin(ui) == Skin::Studio {
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 29.0), Sense::hover());
        let from = (text_w(ui, label, f(12.0)) + 12.0).max(66.0);
        let well = Rect::from_min_max(pos2(row.left() + from, row.top()), pos2(row.right(), row.top() + kit::studio::CONTROL_H));
        ui.painter().text(pos2(row.left(), well.center().y - 1.0), Align2::LEFT_CENTER, label, f(12.0), kit::studio::DIM);
        return dropdown(ui, well, salt, options, at);
    }
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
    ui.painter().text(row.left_center(), Align2::LEFT_CENTER, label, f(12.0), DIM);
    dropdown(ui, Rect::from_min_max(pos2(row.right() - 170.0, row.top() + 2.0), pos2(row.right(), row.bottom() - 2.0)), salt, options, at)
}

fn swatch_row(ui: &mut Ui, salt: &str, label: &str, color: &mut [u8; 4]) -> bool {
    const SWATCHES: [[u8; 4]; 6] = [[255, 255, 255, 255], [20, 20, 20, 255], [237, 58, 12, 255], [250, 204, 21, 255], [56, 189, 248, 255], [74, 222, 128, 255]];
    if !inspector::found(ui, label) {
        return false;
    }
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
    ui.painter().text(row.left_center(), Align2::LEFT_CENTER, label, f(12.0), DIM);
    let mut changed = false;
    for (i, swatch) in SWATCHES.iter().enumerate() {
        let r = Rect::from_min_size(pos2(row.right() - (SWATCHES.len() - i) as f32 * 26.0, row.center().y - 10.0), vec2(20.0, 20.0));
        let resp = ui.interact(r, ui.scope_id().with((salt, i)), Sense::click());
        ui.painter().rect_filled(r, 3.0, Color32::from_rgb(swatch[0], swatch[1], swatch[2]));
        if color == swatch {
            ui.painter().rect_stroke(r, 3.0, Stroke::new(1.5, LIT), StrokeKind::Outside);
        }
        if resp.clicked() {
            *color = *swatch;
            changed = true;
        }
    }
    changed
}

fn toggle_row(ui: &mut Ui, salt: impl Salt, label: &str, on: &mut bool) -> bool {
    if !inspector::found(ui, label) {
        return false;
    }
    if skin(ui) == Skin::Studio {
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 25.0), Sense::hover());
        if kit::studio::checkbox(ui, Rect::from_min_size(row.min, vec2(row.width(), 17.0)), salt, *on, label) {
            *on = !*on;
            return true;
        }
        return false;
    }
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
    ui.painter().text(row.left_center(), Align2::LEFT_CENTER, label, f(12.5), TEXT);
    let sw = Rect::from_min_size(pos2(row.right() - 40.0, row.center().y - 10.0), vec2(40.0, 20.0));
    if toggle(ui, sw, salt, *on) {
        *on = !*on;
        return true;
    }
    false
}

const WHEEL_HUES: [f32; 3] = [-std::f32::consts::FRAC_PI_2, std::f32::consts::FRAC_PI_6, 5.0 * std::f32::consts::FRAC_PI_6];

fn within_disc(v: Vec2) -> Vec2 {
    if v.length() > 1.0 { v.normalized() } else { v }
}

fn hue_direction(channel: usize) -> Vec2 {
    Vec2::angled(WHEEL_HUES[channel])
}

/// A colour wheel for one of lift, gamma and gain: the puck pushes the channels toward
/// the colour under it (a drag moves it, a double-click centres it) and the slider
/// below moves all three together.
fn color_wheel(ui: &Ui, r: Rect, salt: &str, push: &mut [f32; 3], reach: f32) -> bool {
    let size = r.width().min(r.height() - 22.0);
    let center = pos2(r.center().x, r.top() + size / 2.0);
    let radius = size / 2.0 - 3.0;
    let p = ui.painter();
    let steps = 60;
    for i in 0..steps {
        let (a, b) = ((i as f32 / steps as f32) * std::f32::consts::TAU, ((i + 1) as f32 / steps as f32) * std::f32::consts::TAU);
        let mid = Vec2::angled((a + b) / 2.0);
        let [red, green, blue] = [0, 1, 2].map(|k| (110.0 + 120.0 * mid.dot(hue_direction(k))).clamp(0.0, 255.0) as u8);
        p.line_segment([center + Vec2::angled(a) * radius, center + Vec2::angled(b) * radius], Stroke::new(3.0, Color32::from_rgb(red, green, blue)));
    }
    p.circle_filled(center, radius - 3.0, SUNK);
    p.hline((center.x - 4.0)..=(center.x + 4.0), center.y, Stroke::new(1.0, FAINT));
    p.vline(center.x, (center.y - 4.0)..=(center.y + 4.0), Stroke::new(1.0, FAINT));
    let master = push.iter().sum::<f32>() / 3.0;
    let spread: Vec2 = (0..3).map(|k| hue_direction(k) * (push[k] - master)).fold(Vec2::ZERO, |a, b| a + b) * (2.0 / 3.0) / reach;
    let puck = center + within_disc(spread) * (radius - 6.0);
    let disc = Rect::from_center_size(center, Vec2::splat(radius * 2.0));
    let resp = ui.interact(disc, ui.scope_id().with((salt, "wheel")), Sense::click_and_drag());
    p.circle_stroke(puck, if resp.hovered() || resp.dragged() { 6.0 } else { 5.0 }, Stroke::new(1.5, TEXT));
    let mut changed = false;
    let mut place = |at: Vec2, push: &mut [f32; 3]| {
        let at = within_disc(at);
        for k in 0..3 {
            push[k] = master + reach * at.dot(hue_direction(k));
        }
        changed = true;
    };
    if resp.double_clicked() {
        place(Vec2::ZERO, push);
    } else if resp.dragged() && resp.drag_delta() != Vec2::ZERO {
        place(spread + resp.drag_delta() / (radius - 6.0) * 0.5, push);
    }
    let bar = Rect::from_min_max(pos2(r.left() + 6.0, r.bottom() - 16.0), pos2(r.right() - 6.0, r.bottom() - 4.0));
    if let Some(level) = slider(ui, bar, (salt, "master"), master, -reach, reach) {
        push.iter_mut().for_each(|v| *v += level - master);
        changed = true;
    }
    changed
}

/// A tone curve to shape by hand: a click adds a point, a drag moves one, a
/// double-click on one takes it away.
fn curve_editor(ui: &Ui, r: Rect, salt: &str, curve: &mut Curve, color: Color32) -> bool {
    card(ui, r, SUNK);
    let inner = r.shrink(8.0);
    let p = ui.painter();
    let to_screen = |[x, y]: [f32; 2]| pos2(inner.left() + x * inner.width(), inner.bottom() - y * inner.height());
    let to_unit = |at: Pos2| [((at.x - inner.left()) / inner.width()).clamp(0.0, 1.0), ((inner.bottom() - at.y) / inner.height()).clamp(0.0, 1.0)];
    for q in 1..4 {
        let t = q as f32 / 4.0;
        p.vline(inner.left() + t * inner.width(), inner.y_range(), Stroke::new(1.0, LINE));
        p.hline(inner.x_range(), inner.bottom() - t * inner.height(), Stroke::new(1.0, LINE));
    }
    p.line_segment([to_screen([0.0, 0.0]), to_screen([1.0, 1.0])], Stroke::new(1.0, FAINT));
    let line: Vec<Pos2> = (0..=64).map(|i| i as f32 / 64.0).map(|x| to_screen([x, curve.at(x)])).collect();
    p.add(eframe::egui::Shape::line(line, Stroke::new(1.5, color)));
    let id = ui.scope_id().with((salt, "curve"));
    let resp = ui.interact(inner.expand(6.0), id, Sense::click_and_drag());
    let near = |at: Pos2, points: &[[f32; 2]]| points.iter().position(|pt| to_screen(*pt).distance(at) < 9.0);
    let mut changed = false;
    if resp.double_clicked()
        && let Some(at) = resp.interact_pointer_pos()
        && let Some(i) = near(at, &curve.0)
    {
        curve.0.remove(i);
        changed = true;
    } else if resp.drag_started() || resp.clicked() {
        if let Some(at) = resp.interact_pointer_pos() {
            let i = near(at, &curve.0).unwrap_or_else(|| {
                let x = to_unit(at)[0];
                curve.0.push([x, curve.at(x)]);
                curve.0.len() - 1
            });
            ui.data_mut(|d| d.insert_temp(id, i));
            changed = true;
        }
    } else if resp.dragged()
        && let Some(at) = resp.interact_pointer_pos()
        && let Some(i) = ui.data(|d| d.get_temp::<usize>(id))
        && let Some(point) = curve.0.get_mut(i)
    {
        *point = to_unit(at);
        changed = true;
    }
    for point in &curve.0 {
        p.circle_filled(to_screen(*point), 4.0, color);
    }
    changed
}

/// The clip's colour nodes: a strip to pick one (the clip's own grade first), add one or
/// take the picked one away, and the picked one's settings.
fn node_rows(ui: &mut Ui, clip: &mut crate::doc::VideoClip, picked: &mut usize, mask_shown: &mut Option<(u64, usize)>, track: &mut Option<usize>) -> bool {
    let mut dirty = false;
    ui.add_space(6.0);
    let current = (*picked).min(clip.nodes.len());
    let names: Vec<String> = std::iter::once("Clip".to_owned()).chain((0..clip.nodes.len()).map(|i| format!("Node {}", i + 2))).collect();
    let options: Vec<&str> = names.iter().map(String::as_str).collect();
    let studio = skin(ui) == Skin::Studio;
    let strip_shown = inspector::found_any(ui, &["Node", "Clip", "Add a node", "Remove this node"]);
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), if !strip_shown { 0.0 } else if studio { 29.0 } else { 28.0 }), Sense::hover());
    let mut strip = Row(if studio { Rect::from_min_size(row.min, vec2(row.width(), kit::studio::CONTROL_H)) } else { row });
    let cell = if studio { kit::studio::CONTROL_H } else { 28.0 };
    if strip_shown && current > 0 && icon_button(ui, strip.right(cell), "cc-node-remove", ico::CLOSE).on_hover_text("Remove this node").clicked() {
        clip.nodes.remove(current - 1);
        *picked = current - 1;
        *mask_shown = None;
        return true;
    }
    if strip_shown && clip.nodes.len() < MAX_NODES && icon_button(ui, strip.right(cell), "cc-node-add", ico::PLUS).on_hover_text("Add a node after the others: its own wheels and curves, limited by a qualifier or a window").clicked() {
        clip.nodes.push(Node::default());
        *picked = clip.nodes.len();
        return true;
    }
    let width = strip.0.width();
    if strip_shown && let Some(pick) = segmented(ui, Rect::from_min_size(strip.0.min, vec2(width, strip.0.height())), "cc-node-strip", &options, current) {
        *picked = pick;
        if mask_shown.is_some() {
            *mask_shown = (pick > 0).then_some((clip.id, pick - 1));
        }
    }
    if current == 0 {
        return tone_rows(ui, &mut clip.tone);
    }
    let index = current - 1;
    let id = clip.id;
    let node = &mut clip.nodes[index];
    dirty |= toggle_row(ui, "nd-on", "On", &mut node.enabled);
    dirty |= toggle_row(ui, "nd-parallel", "Parallel to the node before", &mut node.parallel);
    let mut showing = *mask_shown == Some((id, index));
    if toggle_row(ui, "nd-mask", "Show its mask in the viewer", &mut showing) {
        *mask_shown = showing.then_some((id, index));
    }
    let mut qualified = node.qualifier.is_some();
    if toggle_row(ui, "nd-qualify", "Qualifier: only some colours", &mut qualified) {
        node.qualifier = qualified.then(Qualifier::default);
        dirty = true;
    }
    if let Some(q) = &mut node.qualifier {
        dirty |= slider_row(ui, "nd-hue", "Hue", &mut q.hue, 0.0, 1.0, |v| format!("{:.0}°", v * 360.0));
        dirty |= slider_row(ui, "nd-hue-width", "Hue width", &mut q.hue_width, 0.0, 0.5, |v| if v >= 0.5 { "all".to_owned() } else { format!("±{:.0}°", v * 360.0) });
        dirty |= slider_row(ui, "nd-sat-lo", "Saturation from", &mut q.saturation[0], 0.0, 1.0, |v| format!("{:.0}%", v * 100.0));
        dirty |= slider_row(ui, "nd-sat-hi", "Saturation to", &mut q.saturation[1], 0.0, 1.0, |v| format!("{:.0}%", v * 100.0));
        dirty |= slider_row(ui, "nd-luma-lo", "Luma from", &mut q.luma[0], 0.0, 1.0, |v| format!("{:.0}%", v * 100.0));
        dirty |= slider_row(ui, "nd-luma-hi", "Luma to", &mut q.luma[1], 0.0, 1.0, |v| format!("{:.0}%", v * 100.0));
        dirty |= slider_row(ui, "nd-soft", "Softness", &mut q.soft, 0.0, 0.3, |v| format!("{:.0}%", v * 100.0));
    }
    let mut windowed = node.window.is_some();
    if toggle_row(ui, "nd-window", "Window: only part of the picture", &mut windowed) {
        node.window = windowed.then(Window::default);
        dirty = true;
    }
    if let Some(w) = &mut node.window {
        dirty |= window_rows(ui, "nd", w);
    }
    if node.window.is_some() && inspector::found_any(ui, &["Track it through the clip", "Track again", "Stop following"]) {
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), if studio { 32.0 } else { 30.0 }), Sense::hover());
        let mut buttons = Row(if studio { Rect::from_min_size(row.min + vec2(0.0, 4.0), vec2(row.width(), kit::studio::CONTROL_H)) } else { row });
        let label = if node.tracked.is_empty() { "Track it through the clip" } else { "Track again" };
        if button(ui, buttons.left(button_w(ui, "", label, false)), "nd-track", "", label, false, Kind::Plain).on_hover_text("Place the window on something at the playhead; it follows that thing forwards and back").clicked() && !clip.is_photo {
            *track = Some(index);
        }
        if !node.tracked.is_empty() && button(ui, buttons.left(button_w(ui, "", "Stop following", false)), "nd-untrack", "", "Stop following", false, Kind::Ghost).clicked() {
            node.tracked.clear();
            dirty = true;
        }
    }
    dirty | tone_rows(ui, &mut node.tone)
}

/// A window's or a matte's shape, place, size, turn, edge and side.
fn window_rows(ui: &mut Ui, salt: &'static str, w: &mut Window) -> bool {
    let mut dirty = false;
    let shapes = [WindowShape::Circle, WindowShape::Rectangle];
    let at = shapes.iter().position(|s| *s == w.shape).unwrap_or(0);
    if let Some(pick) = choice_row(ui, (salt, "shape"), "Shape", &["Circle", "Rectangle"], at) {
        w.shape = shapes[pick];
        dirty = true;
    }
    dirty |= slider_row(ui, (salt, "x"), "Across", &mut w.x, 0.0, 1.0, |v| format!("{:.0}%", v * 100.0));
    dirty |= slider_row(ui, (salt, "y"), "Down", &mut w.y, 0.0, 1.0, |v| format!("{:.0}%", v * 100.0));
    dirty |= slider_row(ui, (salt, "w"), "Width", &mut w.width, 0.02, 1.0, |v| format!("{:.0}%", v * 200.0));
    dirty |= slider_row(ui, (salt, "h"), "Height", &mut w.height, 0.02, 1.0, |v| format!("{:.0}%", v * 200.0));
    dirty |= slider_row(ui, (salt, "turn"), "Rotation", &mut w.rotation, -180.0, 180.0, |v| format!("{v:+.0}°"));
    dirty |= slider_row(ui, (salt, "edge"), "Soft edge", &mut w.soft, 0.0, 1.0, |v| format!("{:.0}%", v * 100.0));
    dirty |= toggle_row(ui, (salt, "invert"), "Outside it instead", &mut w.invert);
    dirty
}

/// The keyer and the matte of a layer, and whether the viewer shows what they leave.
fn key_rows(ui: &mut Ui, clip: &mut crate::doc::VideoClip, matte_shown: &mut Option<u64>) -> bool {
    let mut dirty = false;
    if inspector::found(ui, "Compositing") {
        if skin(ui) == Skin::Studio {
            section_label(ui, "Compositing");
        } else {
            ui.add_space(6.0);
            let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::hover());
            ui.painter().text(row.left_center(), Align2::LEFT_CENTER, "Compositing", f(12.0), DIM);
        }
    }
    const SCREENS: [(&str, [f32; 3]); 2] = [("Green screen", [0.1, 0.75, 0.2]), ("Blue screen", [0.1, 0.2, 0.8])];
    let kinds = ["No key", "Green screen", "Blue screen", "Other colour", "Dark parts (luma)"];
    let at = match clip.keyer {
        None => 0,
        Some(k) if k.kind == KeyKind::Luma => 4,
        Some(k) => SCREENS.iter().position(|(_, c)| *c == k.colour).map_or(3, |i| i + 1),
    };
    if let Some(pick) = choice_row(ui, "ky-kind", "Key", &kinds, at) {
        clip.keyer = match pick {
            0 => None,
            1 | 2 => Some(Keyer { kind: KeyKind::Chroma, colour: SCREENS[pick - 1].1, ..clip.keyer.unwrap_or_default() }),
            3 => Some(Keyer { kind: KeyKind::Chroma, colour: [0.8, 0.2, 0.8], ..clip.keyer.unwrap_or_default() }),
            _ => Some(Keyer { kind: KeyKind::Luma, tolerance: 0.2, ..Keyer::default() }),
        };
        dirty = true;
    }
    if let Some(key) = &mut clip.keyer {
        if key.kind == KeyKind::Chroma {
            if at == 3 {
                for (i, name) in ["Red", "Green", "Blue"].into_iter().enumerate() {
                    dirty |= slider_row(ui, ("ky-colour", i), name, &mut key.colour[i], 0.0, 1.0, |v| format!("{:.0}", v * 255.0));
                }
            }
            dirty |= slider_row(ui, "ky-tolerance", "Tolerance", &mut key.tolerance, 0.0, 0.5, |v| format!("{:.0}%", v * 200.0));
            dirty |= slider_row(ui, "ky-soft", "Softness", &mut key.soft, 0.0, 0.3, |v| format!("{:.0}%", v * 100.0 / 0.3));
            dirty |= slider_row(ui, "ky-spill", "Spill removal", &mut key.spill, 0.0, 1.0, |v| format!("{:.0}%", v * 100.0));
        } else {
            dirty |= slider_row(ui, "ky-tolerance", "Threshold", &mut key.tolerance, 0.0, 1.0, |v| format!("{:.0}%", v * 100.0));
            dirty |= slider_row(ui, "ky-soft", "Softness", &mut key.soft, 0.0, 0.3, |v| format!("{:.0}%", v * 100.0 / 0.3));
            dirty |= toggle_row(ui, "ky-invert", "Drop the bright parts instead", &mut key.invert);
        }
    }
    let mut cut = clip.cutout;
    if toggle_row(ui, "ky-cutout", "Remove the background (keep people)", &mut cut) {
        clip.cutout = cut;
        dirty = true;
    }
    let mut masked = clip.matte.is_some();
    if toggle_row(ui, "mt-on", "Mask: show only a shape", &mut masked) {
        clip.matte = masked.then(Window::default);
        dirty = true;
    }
    if let Some(matte) = &mut clip.matte {
        dirty |= window_rows(ui, "mt", matte);
    }
    if clip.keyer.is_some() || clip.matte.is_some() {
        let mut showing = *matte_shown == Some(clip.id);
        if toggle_row(ui, "ky-show", "Show what is kept, in grey", &mut showing) {
            *matte_shown = showing.then_some(clip.id);
        }
    }
    dirty
}

/// The wheels and the curves of a clip's grade, with a reset for both.
fn tone_rows(ui: &mut Ui, tone: &mut Tone) -> bool {
    let mut dirty = false;
    let width = ui.available_width();
    let dim = if skin(ui) == Skin::Studio { kit::studio::DIM } else { DIM };
    if inspector::found_any(ui, &["Wheels", "Lift", "Gamma", "Gain"]) {
        ui.add_space(6.0);
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::hover());
        ui.painter().text(row.left_center(), Align2::LEFT_CENTER, "Wheels", f(12.0), dim);
        let wheel_w = ((width - 12.0) / 3.0).min(120.0);
        let (row, _) = ui.allocate_exact_size(vec2(width, wheel_w + 40.0), Sense::hover());
        let wheels = &mut tone.wheels;
        for (i, (name, push, reach)) in [("Lift", &mut wheels.lift, 0.5), ("Gamma", &mut wheels.gamma, 1.0), ("Gain", &mut wheels.gain, 1.0)].into_iter().enumerate() {
            let cell = Rect::from_min_size(pos2(row.left() + i as f32 * (width / 3.0) + (width / 3.0 - wheel_w) / 2.0, row.top()), vec2(wheel_w, wheel_w + 40.0));
            ui.painter().text(pos2(cell.center().x, cell.top() + 6.0), Align2::CENTER_CENTER, name, f(11.5), dim);
            dirty |= color_wheel(ui, Rect::from_min_max(pos2(cell.left(), cell.top() + 16.0), cell.max), name, push, reach);
        }
    }
    if inspector::found_any(ui, &["Curves", "Master", "Red", "Green", "Blue"]) {
        dirty |= curve_rows(ui, &mut tone.curves, width, dim);
    }
    if inspector::found(ui, "Reset wheels and curves") {
        let (br, _) = ui.allocate_exact_size(vec2(width, 30.0), Sense::hover());
        let br = if skin(ui) == Skin::Studio { Rect::from_min_size(br.min + vec2(-kit::studio::PAD, 3.0), vec2(button_w(ui, "", "Reset wheels and curves", false), kit::studio::CONTROL_H)) } else { br };
        if button(ui, br, "cc-tone-reset", "", "Reset wheels and curves", false, Kind::Ghost).clicked() {
            *tone = Tone::default();
            dirty = true;
        }
    }
    dirty
}

fn curve_rows(ui: &mut Ui, curves: &mut kaleido_suite_media::fx::Curves, width: f32, dim: Color32) -> bool {
    let (row, _) = ui.allocate_exact_size(vec2(width, 24.0), Sense::hover());
    ui.painter().text(row.left_center(), Align2::LEFT_CENTER, "Curves", f(12.0), dim);
    let pick_id = ui.scope_id().with("cc-curve-channel");
    let channel = ui.data(|d| d.get_temp::<usize>(pick_id)).unwrap_or(0);
    let studio = skin(ui) == Skin::Studio;
    let (row, _) = ui.allocate_exact_size(vec2(width, if studio { 29.0 } else { 28.0 }), Sense::hover());
    let row = if studio { Rect::from_min_size(row.min, vec2(width, kit::studio::CONTROL_H)) } else { row };
    if let Some(pick) = segmented(ui, row, "cc-curve-channel", &["Master", "Red", "Green", "Blue"], channel) {
        ui.data_mut(|d| d.insert_temp(pick_id, pick));
    }
    let (row, _) = ui.allocate_exact_size(vec2(width, (width * 0.8).min(240.0)), Sense::hover());
    let (curve, color) = match channel {
        1 => (&mut curves.red, Color32::from_rgb(235, 90, 90)),
        2 => (&mut curves.green, Color32::from_rgb(110, 210, 120)),
        3 => (&mut curves.blue, Color32::from_rgb(100, 150, 245)),
        _ => (&mut curves.master, TEXT),
    };
    curve_editor(ui, row, ["master", "red", "green", "blue"][channel.min(3)], curve, color)
}

fn video_inspector(ui: &mut Ui, inner: Rect, s: &mut State, id: u64, tabs: &[InspectorTab]) {
    let tab_idx = tabs.iter().position(|t| *t == s.suite.project().inspector_tab).unwrap_or(0);
    let tab = tabs.get(tab_idx).copied().unwrap_or(InspectorTab::Color);
    let mut top = inner.top();
    if tabs.len() > 1 {
        let rows: Vec<&[InspectorTab]> = if tabs.len() > 4 { tabs.chunks(tabs.len().div_ceil(2)).collect() } else { vec![tabs] };
        let mut first = 0;
        for (n, part) in rows.iter().enumerate() {
            let tab_r = Rect::from_min_size(pos2(inner.left(), top), vec2(inner.width(), 28.0));
            let labels: Vec<&str> = part.iter().map(|t| t.label()).collect();
            let chosen = tab_idx.checked_sub(first).filter(|i| *i < part.len()).unwrap_or(usize::MAX);
            if let Some(pick) = segmented(ui, tab_r, ("suite-insp-tabs", n), &labels, chosen) {
                s.suite.project_mut().inspector_tab = part[pick];
            }
            first += part.len();
            top = tab_r.bottom() + 4.0;
        }
        top += 4.0;
    }

    let body = Rect::from_min_max(pos2(inner.left(), top), pos2(inner.right() - 6.0, inner.bottom()));
    let mut wants = inspector::Wants::new(s, Selection::Video(id));
    let Some(clip) = s.suite.project_mut().doc.video_clip_mut(id) else { return };
    let mut child = ui.new_child(UiBuilder::new().max_rect(body));
    child.spacing_mut().item_spacing.y = 4.0;
    let faded = ScrollArea::vertical().id_salt("suite-insp-scroll").auto_shrink(false).show(&mut child, |ui| {
        ui.set_max_width((body.width() - 12.0).max(120.0));
        inspector::angle_rows(ui, clip, &mut wants);
        for section in inspector::tab_sections(tab) {
            inspector::video_section(ui, *section, clip, &mut wants);
        }
    });
    fade_scroll(child.painter(), &faded, PANEL);
    inspector::apply(s, Selection::Video(id), wants);
}

const TRACK_H: f32 = 55.0;
const TRACK_GAP: f32 = 1.0;
const GRAPH_H: f32 = 96.0;
const HEAD_W: f32 = 112.0;
const SNAP_PX: f32 = 8.0;
pub(crate) const ZOOM_MIN: f32 = 2.0;
pub(crate) const ZOOM_MAX: f32 = 240.0;
const RULER_STEPS: [f32; 12] = [0.25, 0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0, 600.0];

fn ruler_step(zoom: f32) -> f32 {
    RULER_STEPS.into_iter().find(|step| step * zoom >= 110.0).unwrap_or(RULER_STEPS[RULER_STEPS.len() - 1])
}

fn ruler_label(at: f32) -> String {
    let whole = at.floor();
    if at - whole < 1e-3 {
        mmss(whole as u32)
    } else {
        format!("{}.{}", mmss(whole as u32), trim_number(at - whole).trim_start_matches("0."))
    }
}

fn pace_note(pace: Pace) -> String {
    let mut note = String::new();
    if pace.frozen() {
        return " · held frame".to_owned();
    }
    if pace.rate != 1.0 {
        note += &format!(" · {}×", trim_number(pace.rate));
    }
    if let Some(curve) = pace.curve {
        note += &format!(" · {}", curve.name());
    }
    if pace.reverse {
        note += " · reversed";
    }
    note
}

fn trim_number(value: f32) -> String {
    let text = format!("{value:.2}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// The speed, reverse and curve rows of the inspector. Returns the pace it was set to.
fn pace_rows(ui: &mut Ui, salt: &str, pace: Pace) -> Option<Pace> {
    let mut next = pace;
    if pace.frozen() {
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
        ui.painter().text(row.left_center(), Align2::LEFT_CENTER, "A held frame: it shows one picture for as long as it lasts", f(12.0), DIM);
        return None;
    }
    let mut rate = pace.rate;
    if slider_row(ui, (salt, "speed"), "Speed", &mut rate, 0.1, 8.0, |v| format!("{}×", trim_number(v))) {
        next.rate = (rate * 20.0).round() / 20.0;
    }
    toggle_row(ui, (salt, "reverse"), "Play backwards", &mut next.reverse);
    let names: Vec<&str> = ["Steady"].into_iter().chain(SpeedCurve::ALL.map(SpeedCurve::name)).collect();
    let at = pace.curve.and_then(|c| SpeedCurve::ALL.iter().position(|k| *k == c)).map_or(0, |i| i + 1);
    if let Some(pick) = choice_row(ui, (salt, "curve"), "Speed curve", &names, at) {
        next.curve = pick.checked_sub(1).map(|i| SpeedCurve::ALL[i]);
    }
    (next != pace).then_some(next)
}

fn lane_order(doc: &Doc) -> Vec<TrackRef> {
    let refs = |kind, count: usize| (0..count).map(move |index| TrackRef { kind, index });
    refs(TrackKind::Text, doc.text.len()).rev().chain(refs(TrackKind::Video, doc.video.len()).rev()).chain(refs(TrackKind::Audio, doc.audio.len())).collect()
}

fn lane_tops(order: &[TrackRef], grown: Option<TrackRef>) -> Vec<(f32, f32)> {
    let mut top = 0.0;
    order
        .iter()
        .map(|lane| {
            let h = if grown == Some(*lane) { TRACK_H + GRAPH_H } else { TRACK_H };
            let at = (top, h);
            top += h + TRACK_GAP;
            at
        })
        .collect()
}

fn lanes_h(tops: &[(f32, f32)]) -> f32 {
    tops.last().map_or(0.0, |(top, h)| top + h + TRACK_GAP)
}

fn lane_at(tops: &[(f32, f32)], y: f32) -> Option<usize> {
    tops.iter().position(|(top, h)| y >= *top && y < top + h + TRACK_GAP)
}

fn curve_clip(suite: &SuiteState) -> Option<(TrackRef, u64)> {
    let proj = suite.project();
    match proj.selected() {
        Some(sel @ Selection::Video(id)) if suite.curves_open => Some((proj.doc.track_of(sel)?, id)),
        _ => None,
    }
}

#[derive(Clone, PartialEq)]
enum ClipFace {
    Film { path: PathBuf, photo: bool },
    Nest,
    Sound,
    Title,
}

struct ClipView {
    face: ClipFace,
    sel: Selection,
    span: Span,
    pace: Pace,
    label: String,
    muted: bool,
    missing: bool,
    locked: bool,
    keys: Vec<Ticks>,
    joined: bool,
    wave: Option<Arc<[f32]>>,
    beats: Vec<Ticks>,
    nest: Option<u64>,
}

fn clip_views(doc: &Doc, lane: TrackRef, missing: &HashSet<PathBuf>, waveforms: &HashMap<(PathBuf, usize), Arc<[f32]>>, shown: impl Fn(Span, u64) -> bool) -> Vec<ClipView> {
    let locked = doc.track_locked(lane);
    match lane.kind {
        TrackKind::Video => doc.video[lane.index]
            .clips
            .iter()
            .filter(|c| shown(c.span(), c.id))
            .map(|c| ClipView {
                face: if c.sequence.is_some() { ClipFace::Nest } else { ClipFace::Film { path: c.path.clone(), photo: c.is_photo } },
                sel: Selection::Video(c.id),
                span: c.span(),
                pace: c.pace,
                label: format!("{}{}{}{}", c.name, match (c.sequence, c.angle) {
                    (Some(_), Some(angle)) => format!(" · angle {angle}"),
                    (Some(_), None) => " · sequence".to_owned(),
                    _ => String::new(),
                }, pace_note(c.pace), if !c.is_photo && !c.audio_linked && !c.pace.frozen() { " · no sound" } else { "" }),
                muted: c.muted,
                missing: missing.contains(&c.path),
                locked,
                keys: c.keys.iter().filter_map(|k| Some(c.timeline_start + c.pace.local(k.at - c.source_start, c.duration)?)).filter(|t| *t >= c.timeline_start && *t <= c.timeline_start + c.duration).collect(),
                joined: c.transition.is_some(),
                wave: waveforms.get(&(c.path.clone(), 0)).filter(|_| c.sequence.is_none() && !c.is_photo && c.audio_linked && !c.pace.frozen()).cloned(),
                beats: doc.video_beats(c),
                nest: c.sequence,
            })
            .collect(),
        TrackKind::Audio => doc.audio[lane.index]
            .clips
            .iter()
            .filter(|c| shown(c.span(), c.id))
            .map(|c| ClipView {
                face: ClipFace::Sound,
                sel: Selection::Audio(c.id),
                span: c.span(),
                pace: c.pace,
                label: format!("{}{}", c.name, pace_note(c.pace)),
                muted: c.muted,
                missing: missing.contains(&c.path),
                locked,
                keys: Vec::new(),
                joined: false,
                wave: waveforms.get(&(c.path.clone(), c.stream)).cloned(),
                beats: doc.beats_in(&c.path, c.span(), c.pace),
                nest: None,
            })
            .collect(),
        TrackKind::Text => doc.text[lane.index]
            .clips
            .iter()
            .filter(|c| shown(c.span(), c.id))
            .map(|c| ClipView { face: ClipFace::Title, sel: Selection::Text(c.id), span: c.span(), pace: Pace::default(), label: format!("T: {}", c.overlay.text.lines().next().unwrap_or("Text")), muted: false, missing: false, locked, keys: Vec::new(), joined: false, wave: None, beats: Vec::new(), nest: None })
            .collect(),
    }
}

fn ruler_head(ui: &Ui, cell: Rect, s: &mut State) {
    let plus = Rect::from_center_size(pos2(cell.left() + 74.0, cell.center().y), vec2(20.0, 20.0));
    let add = kit::studio::icon_button_labeled(ui, plus, "tl-add-track", ico::PLUS, false, "Add a track").on_hover_text("Add a video, audio or text track");
    if let Some(pick) = kit::studio::popup(ui, &add, plus, &["Video track", "Audio track", "Text track"], usize::MAX) {
        s.suite.add_track([TrackKind::Video, TrackKind::Audio, TrackKind::Text][pick]);
    }
    let sequences = s.suite.project().sequence_names();
    let open = s.suite.project().sequence;
    let mut names: Vec<String> = sequences.iter().map(|(_, n)| n.clone()).collect();
    names.extend(["New sequence".to_owned(), "Nest selected clips".to_owned(), "Make multicam of selected".to_owned()]);
    let current = sequences.iter().position(|(id, _)| *id == open).unwrap_or(0);
    let options: Vec<&str> = names.iter().map(String::as_str).collect();
    let list = Rect::from_center_size(pos2(cell.left() + 97.0, cell.center().y), vec2(20.0, 20.0));
    let shown = kit::studio::icon_button_labeled(ui, list, "tl-sequence", ico::LIST, false, "Sequences").on_hover_text("Sequences");
    if let Some(pick) = kit::studio::popup(ui, &shown, list, &options, current) {
        match pick.checked_sub(sequences.len()) {
            None => s.suite.open_sequence(sequences[pick].0),
            Some(0) => s.suite.new_sequence(),
            Some(2) => {
                if s.suite.make_multicam() {
                    s.say("Multicam made: press 1 to 9 while playing to cut between angles", false);
                } else {
                    s.say("Select two or more video clips to make a multicam", true);
                }
            }
            _ => {
                if s.suite.nest_selection() {
                    s.say("Nested: double-click the clip to open its sequence", false);
                } else {
                    s.say("Select the clips to nest first", true);
                }
            }
        }
    }
}

fn tool_glyph(tool: EditTool) -> &'static str {
    match tool {
        EditTool::Select => ico::SELECT,
        EditTool::Blade => ico::CUT,
        EditTool::Roll => ico::ROLL,
        EditTool::Slip => ico::SLIP,
        EditTool::Slide => ico::SLIDE,
        EditTool::Text => ico::TEXT,
    }
}

fn zoom_slider_at(zoom: f32) -> f32 {
    ((zoom / ZOOM_MIN).ln() / (ZOOM_MAX / ZOOM_MIN).ln()).clamp(0.0, 1.0)
}

/// Zooms the timeline to `zoom`, keeping the playhead where it is on screen.
fn zoom_to(s: &mut State, zoom: f32) {
    let zoom = zoom.clamp(ZOOM_MIN, ZOOM_MAX);
    let (was, at) = (s.suite.project().zoom, secs(s.suite.project().playhead));
    s.suite.tl_scroll_to = Some((s.suite.tl_scroll + at * (zoom - was)).max(0.0));
    s.suite.project_mut().zoom = zoom;
}

fn beat_source(proj: &SuiteProject) -> Option<PathBuf> {
    let doc = &proj.doc;
    let hears = |c: &&VideoClip| !c.is_photo && c.audio_linked && c.sequence.is_none();
    let chosen = match proj.selected() {
        Some(Selection::Audio(id)) => doc.audio_clips().find(|c| c.id == id).map(|c| c.path.clone()),
        Some(Selection::Video(id)) => doc.video_clips().filter(hears).find(|c| c.id == id).map(|c| c.path.clone()),
        _ => None,
    };
    chosen.or_else(|| doc.audio_clips().next().map(|c| c.path.clone())).or_else(|| doc.video[0].clips.iter().find(hears).map(|c| c.path.clone()))
}

fn timeline_bar(ui: &mut Ui, bar: Rect, s: &mut State) {
    use kit::studio::{self as st, glyph};
    let (x0, xr, cy) = (bar.left(), bar.right(), bar.top() + 17.0);
    let from = |left: f32, w: f32| Rect::from_min_size(pos2(left, cy - 12.0), vec2(w, 24.0));
    let around = |x: f32, w: f32| Rect::from_center_size(pos2(x, cy), vec2(w, 24.0));
    let rule = Rangef::new(bar.top() + 8.0, bar.top() + 26.0);
    let room = xr - 290.0;

    ui.painter().rect_filled(Rect::from_x_y_ranges(x0 + 5.0..=x0 + 62.0, bar.top() + 3.0..=bar.top() + 31.0), 6.0, st::TOOL_GROUP);
    let tool = s.suite.tool;
    let shown = if tool == EditTool::Blade { EditTool::Select } else { tool };
    let select = st::tool_cell(ui, from(x0 + 7.0, 26.0), "tl-tool-select", glyph::mdl2(tool_glyph(shown)), tool != EditTool::Blade, "Select tool")
        .on_hover_text(format!("{}: {}. Right-click for the roll, slip, slide and text tools", shown.name(), shown.hint()));
    if select.clicked() {
        s.suite.tool = EditTool::Select;
    }
    select.context_menu(|ui| {
        for other in [EditTool::Roll, EditTool::Slip, EditTool::Slide, EditTool::Text] {
            if ui.selectable_label(s.suite.tool == other, format!("{} tool", other.name())).on_hover_text(other.hint()).clicked() {
                s.suite.tool = other;
                ui.close();
            }
        }
    });
    let blade = EditTool::Blade;
    if st::tool_cell(ui, from(x0 + 35.0, 26.0), "tl-tool-blade", glyph::mdl2(tool_glyph(blade)), tool == blade, "Blade tool").on_hover_text(format!("{}: {}", blade.name(), blade.hint())).clicked() {
        s.suite.tool = blade;
    }

    if st::tool_cell(ui, from(x0 + 66.0, 26.0), "tl-snap", glyph::magnet, s.suite.snapping, "Snap").on_hover_text("Snap: moved clips catch on what is near them").clicked() {
        s.suite.snapping ^= true;
    }
    let chevron_r = around(x0 + 99.0, 12.0);
    let chevron = ui.interact(chevron_r, ui.scope_id().with("tl-snap-options"), Sense::click());
    chevron.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Snap options"));
    ui.painter().text(chevron_r.center(), Align2::CENTER_CENTER, ico::DOWN, icon(8.0), if chevron.hovered() { st::TEXT } else { st::DIM });
    let to = &mut s.suite.snap_to;
    let anchor = Rect::from_x_y_ranges(x0 + 66.0..=chevron_r.right(), chevron_r.y_range());
    match st::check_popup(ui, &chevron.on_hover_text("What clips snap to"), anchor, &["Clip edges", "Playhead", "Markers", "Beats"], &[to.edges, to.playhead, to.markers, to.beats]) {
        Some(0) => to.edges ^= true,
        Some(1) => to.playhead ^= true,
        Some(2) => to.markers ^= true,
        Some(3) => to.beats ^= true,
        _ => {}
    }

    st::divider(ui.painter(), x0 + 116.0, rule);
    if st::tool_cell(ui, around(x0 + 139.0, 26.0), "tl-split", glyph::split, false, "Split at the playhead (S)").on_hover_text("Split at the playhead (S)").clicked() {
        if s.suite.split_at_playhead() {
            s.say("Clip split at playhead", false);
        } else {
            s.say("Move the playhead inside a clip to split it", true);
        }
    }
    if st::tool_cell(ui, around(x0 + 169.0, 26.0), "tl-join", glyph::join, false, "Join a cut that changes nothing").on_hover_text("Join the chosen clip with the next one, where a cut changes nothing").clicked() {
        if s.suite.join_selected() {
            s.say("Clips joined", false);
        } else {
            s.say("Choose a clip whose cut after it changes nothing to join it", true);
        }
    }
    if st::tool_cell(ui, around(x0 + 199.0, 26.0), "tl-marker", glyph::marker, false, "Add or remove a marker (M)").on_hover_text("Add or remove a marker (M)").clicked() {
        s.suite.toggle_marker();
    }

    let add_text_w = (text_w(ui, "Add text", f(12.5)) + 46.0).clamp(88.0, 100.0);
    if x0 + 237.0 + add_text_w < room {
        st::divider(ui.painter(), x0 + 221.0, rule);
        let text_r = from(x0 + 237.0, add_text_w);
        if st::button_painted(ui, text_r, "tl-add-text", glyph::text, "Add text", true, Kind::Ghost).on_hover_text("Add a title at the playhead").clicked() {
            s.suite.add_text_clip(TextPreset::Title);
        }
        let more = ui.interact(Rect::from_x_y_ranges(text_r.right() - 22.0..=text_r.right(), text_r.y_range()), ui.scope_id().with("tl-add-text-more"), Sense::click());
        more.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Add text options"));
        Popup::menu(&more).show(|ui| {
            for preset in TextPreset::ALL {
                if ui.button(preset.name()).clicked() {
                    s.suite.add_text_clip(preset);
                }
            }
            ui.separator();
            if ui.button("Place text with a click (T)").clicked() {
                s.suite.tool = EditTool::Text;
            }
            if ui.button("Captions from speech…").on_hover_text("Captions from what is said in the timeline, on this PC, on a text track of their own").clicked() {
                s.actions.push(Action::MakeCaptions(None));
            }
        });
    }

    let finding = s.suite.finding_beats.is_some();
    let find_label = if finding { "Finding beats…" } else { "Find beats" };
    let find_w = if finding { (text_w(ui, find_label, f(12.5)) + 35.0).max(83.0) } else { 83.0 };
    let wider = find_w - 83.0;
    if x0 + 357.0 + find_w < room {
        st::divider(ui.painter(), x0 + 341.0, rule);
        let kind = if finding { Kind::Off } else { Kind::Ghost };
        if st::button_painted(ui, from(x0 + 357.0, find_w), "tl-find-beats", glyph::metronome, find_label, false, kind).on_hover_text("Marks the beats of the song, or of a video's sound, on its clips; moved clips snap to them").clicked() {
            match beat_source(s.suite.project()) {
                Some(path) => {
                    s.actions.push(Action::FindBeats(path));
                    s.say("Listening for the beat…", false);
                }
                None => s.say("Nothing on the timeline has sound to find beats in", true),
            }
        }
        st::divider(ui.painter(), x0 + 453.0 + wider, rule);
    }

    let names = BEAT_EVERY.map(|(name, _)| name);
    let every_w = names.iter().map(|name| text_w(ui, name, f(12.5))).fold(0.0, f32::max) + 36.0;
    if x0 + 609.0 + wider + every_w < room {
        let lay_label = "Lay shots on beats";
        let lay_r = Rect::from_center_size(pos2(x0 + 519.0 + wider, cy), vec2((text_w(ui, lay_label, f(12.5)) + 12.0).max(94.0), 24.0));
        if st::button(ui, lay_r, "tl-lay-on-beats", "", lay_label, false, Kind::Ghost).on_hover_text("Lays the chosen shots, or the main track's, end to end on the beat; one chosen shot is cut on every beat").clicked() {
            if s.suite.project().doc.beat_grid(1, &[]).is_empty() {
                s.say("Find beats first", true);
            } else {
                match s.suite.lay_on_beats() {
                    0 => s.say("No shots here to lay on the beat", true),
                    laid => s.say(format!("Laid {laid} shot{} on the beat", if laid == 1 { "" } else { "s" }), false),
                }
            }
        }
        ui.painter().text(pos2(x0 + 581.0 + wider, cy - 1.0), Align2::LEFT_CENTER, "each", f(12.5), st::DIM);
        let sel = BEAT_EVERY.iter().position(|(_, every)| *every == s.suite.beat_every).unwrap_or(0);
        let every_r = Rect::from_x_y_ranges(x0 + 609.0 + wider..=x0 + 609.0 + wider + every_w, bar.top() + 5.0..=bar.top() + 29.0);
        if let Some(pick) = st::dropdown_labeled(ui, every_r, "tl-beat-every", "Beats each", &names, sel) {
            s.suite.beat_every = BEAT_EVERY[pick].1;
        }
    }

    if st::toggle_painted(ui, from(xr - 285.0, (text_w(ui, "Graph", f(12.5)) + 33.0).max(59.0)), "tl-graph", glyph::graph, "Graph", s.suite.curves_open).on_hover_text("Keyframe curves of the chosen video clip, under it on its track").clicked() {
        s.suite.curves_open ^= true;
    }
    st::divider(ui.painter(), xr - 211.0, rule);
    let zoom = s.suite.project().zoom;
    if st::icon_button_labeled(ui, around(xr - 189.0, 24.0), "tl-zoom-out", ico::ZOOM_OUT, false, "Zoom out").on_hover_text("Zoom out (-)").clicked() {
        zoom_to(s, zoom / 1.2);
    }
    if let Some(t) = st::slider(ui, Rect::from_x_y_ranges(xr - 167.0..=xr - 72.0, cy - 8.0..=cy + 8.0), "tl-zoom", zoom_slider_at(zoom), 0.0, 1.0, true) {
        zoom_to(s, ZOOM_MIN * (ZOOM_MAX / ZOOM_MIN).powf(t));
    }
    if st::icon_button_labeled(ui, around(xr - 51.0, 24.0), "tl-zoom-in", ico::ZOOM_IN, false, "Zoom in").on_hover_text("Zoom in (=)").clicked() {
        zoom_to(s, zoom * 1.2);
    }
    if st::tool_cell(ui, around(xr - 20.0, 26.0), "tl-fit", glyph::fit, false, "Fit the timeline").on_hover_text("Fit the whole timeline in view").clicked() {
        let lanes_w = bar.width() - HEAD_W - 1.0;
        s.suite.project_mut().zoom = (lanes_w / secs(s.suite.duration()).max(1.0)).clamp(ZOOM_MIN, ZOOM_MAX);
        s.suite.tl_scroll_to = Some(0.0);
    }
}

fn timeline_panel(ui: &mut Ui, r: Rect, s: &mut State) {
    let ruler_row = Rangef::new(r.top() + kit::studio::TOOLBAR_H + 1.0, r.top() + kit::studio::TOOLBAR_H + 1.0 + kit::studio::RULER_H);
    let body = Rect::from_x_y_ranges(r.x_range(), ruler_row.max + 1.0..=r.bottom() - kit::studio::HSCROLL_H);
    {
        let p = ui.painter();
        p.rect_filled(r, 0.0, kit::studio::CHROME);
        if skin(ui) != Skin::Studio {
            kit::studio::hline(p, r.x_range(), r.top(), kit::studio::RULE);
        }
        kit::studio::hline(p, r.x_range(), r.top() + kit::studio::TOOLBAR_H, kit::studio::RULE);
        kit::studio::hline(p, r.x_range(), ruler_row.max, kit::studio::RULE);
    }
    timeline_bar(ui, Rect::from_min_size(r.min, vec2(r.width(), kit::studio::TOOLBAR_H)), s);

    if ui.rect_contains_pointer(r) {
        let zoom_delta = ui.input(|i| i.zoom_delta());
        if (zoom_delta - 1.0).abs() > 1e-3 {
            let z = (s.suite.project().zoom * zoom_delta).clamp(ZOOM_MIN, ZOOM_MAX);
            s.suite.project_mut().zoom = z;
        }
    }

    let ruler_r = Rect::from_x_y_ranges(r.left() + HEAD_W + 1.0..=r.right(), ruler_row);
    let lanes_r = Rect::from_x_y_ranges(ruler_r.x_range(), body.y_range());
    let heads_r = Rect::from_x_y_ranges(r.left()..=r.left() + HEAD_W, body.y_range());

    let order = lane_order(&s.suite.project().doc);
    let zoom = s.suite.project().zoom;
    let total_secs = (secs(s.suite.duration()) + 10.0).max(20.0);
    let curved = curve_clip(&s.suite);
    let tops = lane_tops(&order, curved.map(|(lane, _)| lane));
    let canvas_size = vec2((total_secs * zoom).max(lanes_r.width()), lanes_h(&tops).max(lanes_r.height()));
    let proj = s.suite.project();
    let lit_lane = proj.selected().and_then(|sel| proj.doc.track_of(sel)).and_then(|track| order.iter().position(|lane| *lane == track));
    let locked: Vec<bool> = order.iter().map(|lane| proj.doc.track_locked(*lane)).collect();
    let sound_from = order.iter().position(|lane| lane.kind == TrackKind::Audio);

    let mut lanes_ui = ui.new_child(UiBuilder::new().max_rect(lanes_r));
    let mut area = ScrollArea::both().id_salt("suite-tl-scroll").auto_shrink(false).scroll_bar_visibility(scroll_area::ScrollBarVisibility::AlwaysHidden);
    if let Some(x) = s.suite.tl_scroll_to.take() {
        area = area.horizontal_scroll_offset(x);
    }
    let scrolled = area.show(&mut lanes_ui, |ui| {
        let (canvas, _) = ui.allocate_exact_size(canvas_size, Sense::hover());
        let p = ui.painter();
        p.rect_filled(canvas, 0.0, kit::studio::LANES);
        for (lane, (top, h)) in tops.iter().enumerate() {
            let y = canvas.top() + top;
            if lit_lane == Some(lane) {
                p.rect_filled(Rect::from_x_y_ranges(canvas.x_range(), y..=y + h), 0.0, kit::studio::LANE_ON);
            }
            if locked[lane] {
                hatch(p, Rect::from_x_y_ranges(canvas.x_range(), y..=y + h), canvas.left());
            }
            kit::studio::hline(p, canvas.x_range(), y + h, kit::studio::LANE_RULE);
        }
        if let Some(lane) = sound_from {
            sound_divider(p, canvas.x_range(), canvas.top() + tops[lane].0);
        }
        let bg = ui.interact(canvas, ui.scope_id().with("tl-bg"), Sense::click_and_drag());
        lane_clips(ui, canvas, &order, &tops, zoom, s);
        if let Some((lane, id)) = curved
            && let Some(i) = order.iter().position(|l| *l == lane)
        {
            curve_band(ui, canvas, tops[i], id, zoom, s);
        }
        (canvas, bg)
    });
    let (canvas, bg) = scrolled.inner;
    let offset = scrolled.state.clamped_offset();
    s.suite.tl_scroll = offset.x;
    track_heads(ui, heads_r, lanes_r.top() - offset.y, &order, &tops, curved.map(|(lane, _)| lane), s);
    let heads_end = (lanes_r.top() - offset.y + lanes_h(&tops)).min(body.bottom());
    kit::studio::vline(ui.painter(), r.left() + HEAD_W, Rangef::new(ruler_row.min, heads_end), kit::studio::RULE);
    let scroll_r = Rect::from_x_y_ranges(r.x_range(), body.bottom()..=r.bottom());
    if let Some(x) = kit::studio::hscroll(ui, scroll_r, "tl-hscroll", offset.x, scrolled.content_size.x, scrolled.inner_rect.width(), "Timeline scroll") {
        s.suite.tl_scroll_to = Some(x);
        ui.ctx().request_repaint();
    }
    ruler_head(ui, Rect::from_x_y_ranges(r.left()..=r.left() + HEAD_W, ruler_row), s);

    let p = ui.painter().with_clip_rect(ruler_r);
    let ppp = ui.pixels_per_point();
    let doc = &s.suite.project().doc;
    let teal = kit::studio::TEAL;
    let marked = (doc.mark_in.is_some() || doc.mark_out.is_some()).then(|| {
        let (start, stop) = play_range(doc);
        [start, stop].map(|t| ((canvas.left() + secs(t) * zoom) * ppp).floor() / ppp)
    });
    if let Some([x0, x1]) = marked {
        p.rect_filled(Rect::from_x_y_ranges(x0..=x1, ruler_r.y_range()), 0.0, Color32::from_rgba_unmultiplied(teal.r(), teal.g(), teal.b(), 40));
    }
    let step = ruler_step(zoom);
    let minor = step / 8.0;
    let mut tick = ((ruler_r.left() - canvas.left()) / zoom / step).floor().max(0.0) as u32 * 8;
    loop {
        let at = tick as f32 * minor;
        let x = ((canvas.left() + at * zoom) * ppp).floor() / ppp;
        if x > ruler_r.right() {
            break;
        }
        if tick % 8 == 0 {
            kit::studio::vline(&p, x, Rangef::new(ruler_r.bottom() - 9.0, ruler_r.bottom()), kit::studio::TICK);
            p.text(pos2(x + 5.0, ruler_r.top() + 6.0), Align2::LEFT_CENTER, ruler_label(at), mono(10.5), kit::studio::DIM);
        } else {
            kit::studio::vline(&p, x, Rangef::new(ruler_r.bottom() - 4.0, ruler_r.bottom()), kit::studio::EDGE);
        }
        tick += 1;
    }
    for x in marked.into_iter().flatten() {
        kit::studio::vline(&p, x, ruler_r.y_range(), teal);
    }
    for marker in &s.suite.project().doc.markers {
        let x = canvas.left() + secs(*marker) * zoom;
        p.add(Shape::convex_polygon(vec![pos2(x - 5.0, ruler_r.top() + 2.0), pos2(x + 5.0, ruler_r.top() + 2.0), pos2(x, ruler_r.top() + 9.0)], kit::studio::DIM, Stroke::NONE));
    }
    let ruler = ui.interact(ruler_r, ui.scope_id().with("tl-ruler"), Sense::click_and_drag());
    let px = canvas.left() + secs(s.suite.project().playhead) * zoom;
    let head_hit = Rect::from_min_max(pos2(px - 8.0, ruler_r.top()), pos2(px + 8.0, ruler_r.bottom())).intersect(ruler_r);
    let head = ui.interact(head_hit, ui.scope_id().with("tl-playhead"), Sense::click_and_drag());
    if head.hovered() || head.dragged() {
        ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
    }
    if bg.clicked() && s.suite.tool == EditTool::Text
        && let Some(pos) = bg.interact_pointer_pos()
    {
        s.suite.project_mut().set_playhead(ticks(((pos.x - canvas.left()) / zoom).max(0.0) as f64));
        s.suite.add_text_clip(TextPreset::Title);
        s.suite.tool = EditTool::Select;
    } else if bg.clicked() && !ui.input(|i| i.modifiers.ctrl || i.modifiers.shift) {
        s.suite.project_mut().selection.clear();
    }
    let scrubbing_now = ruler.dragged() || head.dragged() || bg.dragged();
    let clicked_now = ruler.clicked() || head.clicked() || bg.clicked();
    if let Some(pos) = ruler.interact_pointer_pos().or_else(|| head.interact_pointer_pos()).or_else(|| bg.interact_pointer_pos()) {
        let before = s.suite.project().playhead;
        s.suite.project_mut().set_playhead(ticks(((pos.x - canvas.left()) / zoom).max(0.0) as f64));
        if s.suite.project().playhead != before {
            stop_playing(s);
            if scrubbing_now {
                s.suite.mark_scrub_dirty();
            } else {
                s.suite.mark_dirty();
            }
        }
    }
    if (s.suite.scrubbing && !scrubbing_now) || (clicked_now && !s.suite.preview_exact) {
        s.suite.mark_dirty();
    }
    s.suite.scrubbing = scrubbing_now;

    let w = 1.0 / ppp;
    let line = ((canvas.left() + secs(s.suite.project().playhead) * zoom) * ppp).floor() / ppp;
    let px = line + w / 2.0;
    let p = ui.painter().with_clip_rect(ruler_r.union(lanes_r));
    let down = lanes_r.top()..=lanes_r.bottom();
    p.rect_filled(Rect::from_x_y_ranges(line - w..=line + 2.0 * w, down.clone()), 0.0, kit::studio::SHADOW);
    p.rect_filled(Rect::from_x_y_ranges(line..=line + w, down), 0.0, kit::studio::TEAL);
    let (crown, tip) = (ruler_r.bottom() - 9.0, ruler_r.bottom());
    let pentagon = vec![pos2(px - 6.0, crown), pos2(px + 6.0, crown), pos2(px + 6.0, tip - 4.5), pos2(px, tip), pos2(px - 6.0, tip - 4.5)];
    p.add(Shape::convex_polygon(pentagon, kit::studio::TEAL, Stroke::new(1.0, kit::studio::TEAL_RIM)));

    drop_asset(ui, lanes_r, canvas, &order, &tops, zoom, s);
}

fn drop_asset(ui: &Ui, lanes_r: Rect, canvas: Rect, order: &[TrackRef], tops: &[(f32, f32)], zoom: f32, s: &mut State) {
    let Some(asset_id) = s.suite.dragging_asset else { return };
    let Some(pos) = ui.input(|i| i.pointer.hover_pos()).filter(|pos| lanes_r.contains(*pos)) else { return };
    let Some(kind) = s.suite.project().doc.media.iter().find(|m| m.id == asset_id).map(|m| if m.kind == MediaKind::Audio { TrackKind::Audio } else { TrackKind::Video }) else { return };
    let lane = lane_at(tops, pos.y - canvas.top()).and_then(|i| order.get(i).copied()).filter(|lane| lane.kind == kind);
    if lane.is_some_and(|lane| s.suite.project().doc.track_locked(lane)) {
        ui.ctx().set_cursor_icon(CursorIcon::NotAllowed);
        return;
    }
    let highlight = match lane.and_then(|lane| order.iter().position(|l| *l == lane)) {
        Some(i) => Rect::from_min_size(pos2(lanes_r.left(), canvas.top() + tops[i].0), vec2(lanes_r.width(), tops[i].1)).intersect(lanes_r),
        None => lanes_r,
    };
    ui.painter().rect_stroke(highlight, R, Stroke::new(1.5, LIT), StrokeKind::Inside);
    if ui.input(|i| i.pointer.primary_down()) {
        return;
    }
    let mut at = ticks(((pos.x - canvas.left()) / zoom).max(0.0) as f64);
    if s.suite.snapping {
        let to = s.suite.snap_to;
        let mut targets = s.suite.project().doc.edges_with(&[], to);
        targets.extend(to.playhead.then_some(s.suite.project().playhead));
        at = snap_near(at, &targets, ticks((SNAP_PX / zoom) as f64)).unwrap_or(at);
    }
    s.suite.add_asset(asset_id, lane.map_or(0, |lane| lane.index), Some(at));
    s.suite.dragging_asset = None;
}

fn sound_divider(p: &Painter, x: Rangef, top: f32) {
    p.rect_filled(Rect::from_x_y_ranges(x, top..=top + 2.0), 0.0, kit::studio::EDGE);
}

const HATCH_STEP: f32 = 8.0;

fn hatch(p: &Painter, r: Rect, origin_x: f32) {
    let p = p.with_clip_rect(r.intersect(p.clip_rect()));
    let (shown, h) = (p.clip_rect(), r.height());
    let ink = Stroke::new(1.0, Color32::from_white_alpha(10));
    let mut x = origin_x + ((shown.left() - h - origin_x) / HATCH_STEP).floor() * HATCH_STEP;
    while x < shown.right() {
        p.line_segment([pos2(x, r.bottom()), pos2(x + h, r.top())], ink);
        x += HATCH_STEP;
    }
}

fn head_toggle(ui: &Ui, centre: Pos2, salt: impl Salt, glyph: &str, label: &str, lit: bool) -> bool {
    let resp = ui.interact(Rect::from_center_size(centre, vec2(20.0, 20.0)), ui.scope_id().with(salt), Sense::click());
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, label));
    ui.painter().text(centre, Align2::CENTER_CENTER, glyph, icon(12.0), if resp.hovered() || lit { kit::studio::TEXT } else { kit::studio::QUIET });
    resp.clicked()
}

fn curve_chips(ui: &Ui, r: Rect, s: &mut State) {
    for (i, channel) in KeyChannel::ALL.into_iter().enumerate() {
        let row = Rect::from_min_size(pos2(r.left() + 4.0, r.top() + 3.0 + i as f32 * 18.0), vec2(r.width() - 8.0, 18.0));
        let resp = ui.interact(row, ui.scope_id().with(("tl-curve", i)), Sense::click());
        let on = s.suite.curve == channel;
        resp.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, on, format!("{} curve", channel.name())));
        let p = ui.painter();
        if on {
            p.rect_filled(row, kit::studio::R_CONTROL, kit::studio::ROW_ON);
        } else if resp.hovered() {
            p.rect_filled(row, kit::studio::R_CONTROL, kit::studio::HOVER);
        }
        p.rect_filled(Rect::from_center_size(pos2(row.left() + 8.0, row.center().y), vec2(8.0, 2.0)), 1.0, curve_ink(channel, s.suite.curve));
        p.text(pos2(row.left() + 18.0, row.center().y), Align2::LEFT_CENTER, channel.name(), f(11.5), if on { kit::studio::TEXT_HI } else { kit::studio::FAINT });
        if resp.clicked() {
            s.suite.curve = channel;
        }
    }
}

fn track_heads(ui: &mut Ui, r: Rect, top: f32, order: &[TrackRef], tops: &[(f32, f32)], grown: Option<TrackRef>, s: &mut State) {
    let mut heads = ui.new_child(UiBuilder::new().max_rect(r));
    heads.set_clip_rect(r.intersect(ui.clip_rect()));
    heads.painter().rect_filled(r, 0.0, kit::studio::LANES);
    let sound_from = order.iter().position(|lane| lane.kind == TrackKind::Audio);
    let mut changed = false;
    let mut remove = None;
    for (i, lane) in order.iter().enumerate() {
        let full = Rect::from_min_size(pos2(r.left(), top + tops[i].0), vec2(r.width(), tops[i].1));
        if !full.intersects(r) {
            continue;
        }
        let head = Rect::from_min_size(full.min, vec2(r.width(), TRACK_H));
        let p = heads.painter();
        p.rect_filled(full, 0.0, kit::studio::PANEL);
        kit::studio::hline(p, full.x_range(), full.bottom(), kit::studio::LANE_RULE);
        if sound_from == Some(i) {
            sound_divider(p, head.x_range(), head.top());
        }
        if grown == Some(*lane) {
            curve_chips(&heads, Rect::from_x_y_ranges(full.x_range(), head.bottom()..=full.bottom()), s);
        }
        let name = lane.name();
        heads.painter().text(pos2(head.left() + 8.0, head.center().y), Align2::LEFT_CENTER, &name, sb(12.5), kit::studio::TEXT);
        let doc = &s.suite.project().doc;
        let (hidden, muted, empty) = match lane.kind {
            TrackKind::Video => (doc.video[lane.index].hidden, doc.video[lane.index].muted, doc.video[lane.index].clips.is_empty()),
            TrackKind::Audio => (false, doc.audio[lane.index].muted, doc.audio[lane.index].clips.is_empty()),
            TrackKind::Text => (doc.text[lane.index].hidden, false, doc.text[lane.index].clips.is_empty()),
        };
        let removable = empty && *lane != TrackRef::MAIN && doc.tracks(lane.kind) > 1;
        let locked = doc.track_locked(*lane);
        let menu = heads.interact(head, heads.scope_id().with(("tl-head", lane.kind, lane.index)), Sense::click());
        let toggle_at = pos2(head.left() + 74.0, head.center().y);
        let proj = s.suite.project_mut();
        if lane.kind == TrackKind::Audio {
            if head_toggle(&heads, toggle_at, ("tl-mute", lane.kind, lane.index), if muted { ico::MUTED } else { ico::SOUND }, &format!("{name} sound"), false) {
                proj.doc.audio[lane.index].muted ^= true;
                changed = true;
            }
        } else if head_toggle(&heads, toggle_at, ("tl-hide", lane.kind, lane.index), if hidden { ico::HIDDEN } else { ico::EYE }, &format!("{name} visibility"), false) {
            match lane.kind {
                TrackKind::Video => proj.doc.video[lane.index].hidden ^= true,
                _ => proj.doc.text[lane.index].hidden ^= true,
            }
            changed = true;
        }
        let lock_at = pos2(head.left() + 97.0, head.center().y);
        if head_toggle(&heads, lock_at, ("tl-lock", lane.kind, lane.index), if locked { ico::LOCK } else { ico::UNLOCK }, &format!("{name} lock"), locked) {
            match lane.kind {
                TrackKind::Video => proj.doc.video[lane.index].locked ^= true,
                TrackKind::Audio => proj.doc.audio[lane.index].locked ^= true,
                TrackKind::Text => proj.doc.text[lane.index].locked ^= true,
            }
            changed = true;
        }
        if lane.kind == TrackKind::Text && !removable {
            continue;
        }
        menu.context_menu(|ui| {
            let proj = s.suite.project_mut();
            match lane.kind {
                TrackKind::Video => {
                    let mut muted = muted;
                    if ui.checkbox(&mut muted, "Mute its sound").clicked() {
                        proj.doc.video[lane.index].muted = muted;
                        changed = true;
                    }
                }
                TrackKind::Audio => {
                    ui.label("Volume");
                    let (row, _) = ui.allocate_exact_size(vec2(160.0, 22.0), Sense::hover());
                    if let Some(volume) = kit::studio::slider(ui, row.shrink2(vec2(8.0, 0.0)), ("tl-volume", lane.index), proj.doc.audio[lane.index].volume, 0.0, 2.0, true) {
                        proj.doc.audio[lane.index].volume = volume;
                        changed = true;
                    }
                }
                TrackKind::Text => {}
            }
            if removable {
                if lane.kind != TrackKind::Text {
                    ui.separator();
                }
                if ui.button("Remove track").clicked() {
                    remove = Some(*lane);
                    ui.close();
                }
            }
        });
    }
    if let Some(lane) = remove {
        s.suite.remove_track(lane);
    }
    if changed {
        s.suite.mark_dirty();
    }
}

fn lane_clips(ui: &Ui, canvas: Rect, order: &[TrackRef], tops: &[(f32, f32)], zoom: f32, s: &mut State) {
    let suite = &mut s.suite;
    let visible = ui.clip_rect();
    let time_at = |x: f32| ticks(((x - canvas.left()) / zoom) as f64);
    let (lo, hi) = (time_at(visible.left()), time_at(visible.right()));
    let held: Vec<u64> = suite.drag.iter().flat_map(|d| d.from.iter().map(|(sel, _)| sel.id())).collect();
    let adding = ui.input(|i| i.modifiers.ctrl || i.modifiers.shift || i.modifiers.command);
    let mut clicked = None;
    let mut opened = None;
    let mut began = None;
    let dropping = suite.treating.is_some() && ui.input(|i| i.pointer.primary_released());
    let tool = suite.tool;
    let mut cut_at = None;
    let mut menu = None;
    let pointer = ui.input(|i| i.pointer.hover_pos());
    let mut dropped = None;
    for (i, lane) in order.iter().enumerate() {
        let y = canvas.top() + tops[i].0;
        if y > visible.bottom() || y + tops[i].1 < visible.top() {
            if held.is_empty() {
                continue;
            }
        }
        for view in clip_views(&suite.project().doc, *lane, &suite.missing, &suite.waveforms, |span, id| (span.end() >= lo && span.start <= hi) || held.contains(&id)) {
            let rect = clip_rect(canvas.left(), y, TRACK_H, zoom, view.span.start, view.span.len);
            let frames = match &view.face {
                ClipFace::Film { path, photo } => {
                    if !photo && !view.missing && suite.strips_asked.insert(path.clone()) {
                        s.actions.push(Action::Filmstrip(path.clone()));
                    }
                    (suite.thumbs.get(path), suite.strips.get(path))
                }
                _ => (None, None),
            };
            let hit = clip_ui(ui, rect, ("clip", view.sel.id()), &view, frames, zoom, suite.project().is_selected(view.sel));
            if dropping && pointer.is_some_and(|p| rect.contains(p)) {
                dropped = Some(view.sel);
            }
            if hit.clicked {
                clicked = Some(view.sel);
                cut_at = pointer.filter(|_| tool == EditTool::Blade && !view.locked).map(|p| (view.sel, ticks(((p.x - canvas.left()) / zoom).max(0.0) as f64)));
            }
            hit.body.context_menu(|ui| {
                if let Some(pick) = clip_menu(ui, view.sel) {
                    menu = Some((view.sel, pick));
                    ui.close();
                }
            });
            if hit.opened && view.nest.is_some() {
                opened = view.nest;
            }
            if let Some(edge) = hit.began {
                began = Some((view.sel, edge));
            }
        }
    }
    if let Some(sel) = dropped
        && let Some(item) = suite.treating.take()
    {
        let treated = suite.treat(&item, &[sel]);
        follow_treatment(&mut s.actions, treated);
    }
    if let Some((sel, at)) = cut_at {
        let proj = suite.project_mut();
        proj.select(sel);
        proj.set_playhead(at);
        if suite.split_at_playhead() {
            s.say("Cut where you clicked", false);
        }
        return;
    }
    if let Some((sel, pick)) = menu {
        suite.project_mut().select(sel);
        let said = match pick {
            ClipMenu::Split => (!suite.split_at_playhead()).then_some("Move the playhead inside the clip to split it"),
            ClipMenu::Delete => {
                suite.delete_selected(false);
                None
            }
            ClipMenu::Ripple => {
                suite.delete_selected(true);
                None
            }
            ClipMenu::Detach => (!suite.detach_audio()).then_some("Only a video clip with its own sound can have it detached"),
            ClipMenu::Freeze => (!suite.freeze_frame()).then_some("Move the playhead onto the clip to hold a frame of it"),
            ClipMenu::CopyGrade => (!suite.copy_grade()).then_some("Only a video or photo clip has a grade"),
            ClipMenu::PasteGrade => (suite.paste_grade(false) == 0).then_some("Copy a grade first"),
            ClipMenu::Page(page) => {
                s.page = page;
                None
            }
            ClipMenu::InMedia => {
                let asset = match sel {
                    Selection::Video(id) => suite.project().doc.video_clips().find(|c| c.id == id).map(|c| c.asset_id),
                    Selection::Audio(id) => suite.project().doc.audio_clips().find(|c| c.id == id).and_then(|c| suite.project().doc.media.iter().find(|m| m.path == c.path)).map(|m| m.id),
                    Selection::Text(_) => None,
                };
                suite.media_chosen = asset.into_iter().collect();
                s.page = Page::Media;
                None
            }
        };
        if let Some(why) = said {
            s.say(why, true);
        }
        s.suite.mark_dirty();
        return;
    }
    if let Some(sequence) = opened {
        suite.open_sequence(sequence);
        return;
    }
    let proj = suite.project_mut();
    if let Some(sel) = clicked {
        if adding {
            proj.toggle_selected(sel);
        } else {
            proj.select(sel);
        }
        if sel.kind() == TrackKind::Text {
            proj.inspector_tab = InspectorTab::Text;
        }
    }
    if let Some((sel, edge)) = began {
        if !proj.is_selected(sel) {
            if adding {
                proj.selection.push(sel);
            } else {
                proj.select(sel);
            }
        }
        proj.selection.retain(|s| *s != sel);
        proj.selection.push(sel);
        let (alt, ctrl) = match tool {
            EditTool::Roll if edge != Edge::Body => (true, false),
            EditTool::Slip if edge == Edge::Body => (true, false),
            EditTool::Slide if edge == Edge::Body => (true, true),
            _ => ui.input(|i| (i.modifiers.alt, i.modifiers.ctrl)),
        };
        let (before, after) = proj.doc.neighbours(sel);
        let here = proj.doc.span_of(sel);
        let tool = match (edge, alt, ctrl, here) {
            (Edge::Left, true, _, Some(span)) if before.is_some() => before.map_or(Tool::Move, |b| Tool::Roll { left: b, right: (sel, span) }),
            (Edge::Right, true, _, Some(span)) if after.is_some() => after.map_or(Tool::Move, |a| Tool::Roll { left: (sel, span), right: a }),
            (Edge::Body, true, true, _) => Tool::Slide { before, after },
            (Edge::Body, true, false, _) => Tool::Slip,
            _ => Tool::Move,
        };
        let group = if edge == Edge::Body && tool == Tool::Move { proj.selection.clone() } else { vec![sel] };
        let from = group.iter().filter_map(|g| Some((*g, proj.doc.span_of(*g)?))).collect();
        suite.drag = Some(Drag { held: sel, edge, from, tool });
    }
    let Some(drag) = suite.drag.clone() else { return };
    if ui.input(|i| i.pointer.primary_down()) {
        drag_clips(ui, canvas, order, tops, zoom, suite, &drag);
    } else {
        for (sel, _) in &drag.from {
            suite.project_mut().doc.settle_clip(*sel);
        }
        suite.drag = None;
        suite.mark_dirty();
    }
}

#[derive(Clone, Copy)]
enum ClipMenu {
    Split,
    Delete,
    Ripple,
    Detach,
    Freeze,
    CopyGrade,
    PasteGrade,
    Page(Page),
    InMedia,
}

fn clip_menu(ui: &mut Ui, sel: Selection) -> Option<ClipMenu> {
    let mut pick = None;
    let mut item = |ui: &mut Ui, label: &str, choice: ClipMenu| {
        if ui.button(label).clicked() {
            pick = Some(choice);
        }
    };
    item(ui, "Split at the playhead    S", ClipMenu::Split);
    item(ui, "Delete    Del", ClipMenu::Delete);
    item(ui, "Ripple delete    Shift+Del", ClipMenu::Ripple);
    if let Selection::Video(_) = sel {
        item(ui, "Detach its sound", ClipMenu::Detach);
        item(ui, "Hold the frame at the playhead", ClipMenu::Freeze);
        ui.separator();
        item(ui, "Copy grade", ClipMenu::CopyGrade);
        item(ui, "Paste grade", ClipMenu::PasteGrade);
        ui.separator();
        item(ui, "Open in Spectrum", ClipMenu::Page(Page::Spectrum));
        item(ui, "Open in FX", ClipMenu::Page(Page::Fx));
        item(ui, "Open in Focus", ClipMenu::Page(Page::Focus));
    }
    if !matches!(sel, Selection::Text(_)) {
        ui.separator();
        item(ui, "Show in Media", ClipMenu::InMedia);
    }
    pick
}

fn drag_clips(ui: &Ui, canvas: Rect, order: &[TrackRef], tops: &[(f32, f32)], zoom: f32, suite: &mut SuiteState, drag: &Drag) {
    let delta = drag_delta(ui, zoom);
    let (snapping, snap_to) = (suite.snapping, suite.snap_to);
    let playhead = suite.project().playhead;
    let doc = &mut suite.project_mut().doc;
    let rate = doc.rate;
    let Some(&(_, from)) = drag.from.iter().find(|(sel, _)| *sel == drag.held) else { return };
    match drag.tool {
        Tool::Roll { left, right } => doc.roll(left.0, (left.1, right.1), right.0, delta),
        Tool::Slip => doc.slip(drag.held, from, delta),
        Tool::Slide { before, after } => doc.slide(drag.held, (before, from, after), delta),
        Tool::Move => {}
    }
    if drag.tool != Tool::Move {
        if ui.input(|i| i.pointer.delta() != Vec2::ZERO) {
            suite.mark_dirty();
        }
        return;
    }
    let ids: Vec<u64> = drag.from.iter().map(|(sel, _)| sel.id()).collect();
    let mut targets = doc.edges_with(&ids, snap_to);
    targets.extend(snap_to.playhead.then_some(playhead));
    let reach = ticks((SNAP_PX / zoom) as f64);
    let pull = |edges: &[Ticks]| -> Ticks {
        if !snapping {
            return 0;
        }
        edges.iter().filter_map(|edge| snap_near(*edge, &targets, reach).map(|target| target - edge)).min_by_key(|shift| shift.abs()).unwrap_or(0)
    };
    match drag.edge {
        Edge::Left | Edge::Right => {
            let (source_len, pace) = (doc.source_len_of(drag.held), doc.pace_of(drag.held));
            let rough = paced_drag(drag.edge, from, delta, rate, source_len, pace);
            let edge = if drag.edge == Edge::Left { rough.start } else { rough.end() };
            let to = paced_drag(drag.edge, from, delta + pull(&[edge]), rate, source_len, pace);
            doc.set_span(drag.held, to);
            if doc.track_of(drag.held) == Some(TrackRef::MAIN) {
                doc.video[0].pack();
            }
        }
        Edge::Body => {
            if drag.from.len() == 1
                && let Some(lane) = ui.input(|i| i.pointer.interact_pos()).and_then(|pos| lane_at(tops, pos.y - canvas.top())).and_then(|i| order.get(i))
                && lane.kind == drag.held.kind()
            {
                doc.move_to_track(drag.held, lane.index);
            }
            if doc.track_of(drag.held) == Some(TrackRef::MAIN) {
                doc.video[0].move_packed(drag.held.id(), from.start + delta + from.len / 2);
            } else {
                let lowest = -drag.from.iter().map(|(_, span)| span.start).min().unwrap_or(0);
                let start = from.start + delta.max(lowest);
                let delta = (delta + pull(&[start, start + from.len])).max(lowest);
                for (sel, span) in &drag.from {
                    if doc.track_of(*sel) != Some(TrackRef::MAIN) {
                        doc.set_span(*sel, Span { start: rate.snap(span.start + delta).max(0), ..*span });
                    }
                }
            }
        }
    }
    if ui.input(|i| i.pointer.delta() != Vec2::ZERO) {
        suite.mark_dirty();
    }
}

struct ClipUi {
    clicked: bool,
    opened: bool,
    began: Option<Edge>,
    body: Response,
}

const LOCKED_OPACITY: f32 = 0.6;
const TITLE_FACE: Color32 = Color32::from_rgb(0x3b, 0x33, 0x50);
const NEST_FACE: Color32 = Color32::from_rgb(0x2c, 0x2c, 0x3a);
const PLATE_INK: Color32 = Color32::from_rgb(0xf0, 0xf0, 0xf0);
const FILM_H: f32 = 29.0;
const WAVE_H: f32 = 15.0;

fn source_at(span: Span, pace: Pace, t: Ticks) -> Ticks {
    let local = (t - span.start).clamp(0, (span.len - 1).max(0));
    span.source + pace.offset(local, span.len)
}

fn peak_at(span: Span, pace: Pace, t: Ticks) -> usize {
    (secs(source_at(span, pace, t)) * 100.0).max(0.0) as usize
}

fn paint_film(p: &Painter, band: Rect, view: &ClipView, zoom: f32, thumb: Option<&TextureHandle>, strip: Option<&Strip>) {
    let cell_w = band.height() * 16.0 / 9.0;
    let shown = band.intersect(p.clip_rect());
    if cell_w <= 0.0 || shown.width() <= 0.0 {
        return;
    }
    let first = ((shown.left() - band.left()) / cell_w).floor().max(0.0) as usize;
    let last = ((shown.right() - band.left()) / cell_w).ceil().max(0.0) as usize;
    for i in first..last {
        let cell = Rect::from_min_size(pos2(band.left() + i as f32 * cell_w, band.top()), vec2(cell_w, band.height()));
        let at = secs(source_at(view.span, view.pace, view.span.start + ticks(((cell.left() - band.left()) / zoom) as f64)));
        match (strip.and_then(|strip| Some((strip, strip.part(at)?))), thumb) {
            (Some((strip, part)), _) => kit::cover_part(p, cell, &strip.atlas, part, 0.0),
            (None, Some(texture)) => kit::cover(p, cell, texture, 0.0),
            (None, None) => {}
        }
    }
}

fn paint_wave(p: &Painter, band: Rect, clip: Rect, view: &ClipView, zoom: f32, ink: Color32) {
    let Some(peaks) = &view.wave else { return };
    let half = band.height() / 2.0 - 2.0;
    let shown = band.intersect(p.clip_rect());
    if half <= 0.0 || shown.width() <= 0.0 {
        return;
    }
    let at = |x: f32| peak_at(view.span, view.pace, view.span.start + ticks(((x - clip.left()) / zoom).max(0.0) as f64));
    let mut x = clip.left() + ((shown.left() - clip.left()) / 2.0).floor() * 2.0;
    while x < shown.right() {
        let (a, b) = (at(x), at(x + 2.0));
        let loud = peaks.get(a.min(b)..a.max(b).max(a.min(b) + 1).min(peaks.len())).map_or(0.0, |part| part.iter().copied().fold(0.0, f32::max)).min(1.0);
        if loud > 0.0 {
            p.rect_filled(Rect::from_min_max(pos2(x, band.center().y - loud * half), pos2(x + 2.0, band.center().y + loud * half)), 0.0, ink);
        }
        x += 2.0;
    }
}

fn paint_clip(ui: &Ui, r: Rect, view: &ClipView, frames: (Option<&TextureHandle>, Option<&Strip>), zoom: f32, selected: bool, hovered: bool) {
    let mut p = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
    if view.locked {
        p.multiply_opacity(LOCKED_OPACITY);
    }
    let (wave_bg, wave_ink) = if view.muted { (kit::studio::CONTROL, kit::studio::TICK) } else { (kit::studio::WAVE_BG, kit::studio::WAVE) };
    let mut keys_y = r.bottom() - 7.0;
    match view.face {
        ClipFace::Film { .. } => {
            p.rect_filled(r, 3.0, kit::studio::SHADOW);
            let film_bottom = if view.wave.is_some() { r.top() + 1.0 + FILM_H } else { r.bottom() - 1.0 };
            paint_film(&p, Rect::from_min_max(pos2(r.left(), r.top() + 1.0), pos2(r.right(), film_bottom)), view, zoom, frames.0, frames.1);
            if view.wave.is_some() {
                let band = Rect::from_min_size(pos2(r.left(), film_bottom), vec2(r.width(), WAVE_H));
                p.rect_filled(Rect::from_min_max(band.min, r.max), CornerRadius { nw: 0, ne: 0, sw: 3, se: 3 }, wave_bg);
                paint_wave(&p, band, r, view, zoom, wave_ink);
                keys_y = band.center().y;
            }
        }
        ClipFace::Sound => {
            p.rect_filled(r, 3.0, wave_bg);
            paint_wave(&p, r, r, view, zoom, wave_ink);
        }
        ClipFace::Title => drop(p.rect_filled(r, 3.0, TITLE_FACE)),
        ClipFace::Nest => drop(p.rect_filled(r, 3.0, NEST_FACE)),
    }
    let x_at = |t: Ticks| r.left() + secs(t - view.span.start) * zoom;
    for beat in &view.beats {
        p.vline(x_at(*beat), (r.top() + 1.0)..=(r.top() + 4.0), Stroke::new(1.5, kit::studio::TEAL));
    }
    for key in &view.keys {
        let at = pos2(x_at(*key), keys_y);
        p.add(Shape::convex_polygon(vec![at - vec2(0.0, 3.0), at + vec2(3.0, 0.0), at + vec2(0.0, 3.0), at - vec2(3.0, 0.0)], kit::studio::TEAL_GLYPH, Stroke::NONE));
    }
    if view.joined {
        let at = r.left_center();
        for side in [-1.0, 1.0] {
            p.add(Shape::convex_polygon(vec![at + vec2(side * 6.0, -6.0), at, at + vec2(side * 6.0, 6.0)], kit::studio::TEAL, Stroke::NONE));
        }
    }
    if r.width() >= 24.0 {
        let name = if view.face == ClipFace::Title { view.label.strip_prefix("T: ").unwrap_or(&view.label) } else { &view.label };
        let name = if view.missing { format!("Missing · {name}") } else { name.to_owned() };
        let room = r.width() - 6.0;
        let text = elide(ui, &name, f(12.0), room - 10.0);
        let plate = Rect::from_min_size(r.min + vec2(3.0, 3.0), vec2((text_w(ui, &text, f(12.0)) + 10.0).min(room), 16.0));
        p.rect_filled(plate, 2.0, Color32::from_black_alpha(215));
        p.text(plate.left_center() + vec2(5.0, 0.0), Align2::LEFT_CENTER, text, f(12.0), PLATE_INK);
    }
    let edge = if view.missing {
        Some(Stroke::new(1.5, ACCENT))
    } else if selected {
        Some(Stroke::new(1.0, kit::studio::TEAL))
    } else {
        hovered.then_some(Stroke::new(1.0, kit::studio::TICK))
    };
    if let Some(edge) = edge {
        p.rect_stroke(r, 3.0, edge, StrokeKind::Inside);
    }
}

fn clip_ui(ui: &Ui, rect: Rect, salt: (&str, u64), view: &ClipView, frames: (Option<&TextureHandle>, Option<&Strip>), zoom: f32, selected: bool) -> ClipUi {
    let label = &view.label;
    let hw = (rect.width() * 0.25).clamp(4.0, 10.0);
    let sense = if view.locked { Sense::click() } else { Sense::click_and_drag() };
    let body = ui.interact(Rect::from_min_max(pos2(rect.left() + hw, rect.top()), pos2(rect.right() - hw, rect.bottom())), ui.scope_id().with((salt, "body")), sense);
    let left = ui.interact(Rect::from_min_size(rect.min, vec2(hw, rect.height())), ui.scope_id().with((salt, "left")), sense);
    let right = ui.interact(Rect::from_min_size(pos2(rect.right() - hw, rect.top()), vec2(hw, rect.height())), ui.scope_id().with((salt, "right")), sense);
    body.widget_info(|| WidgetInfo::labeled(Role::Button, true, label));
    let body = body.on_hover_text(if view.locked { "Its track is locked: unlock it to move, trim or cut this clip." } else { "Drag to move it. Alt: slip its source. Ctrl+Alt: slide it between its neighbours. Alt on an edge: roll the cut." });
    left.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("{label} start")));
    right.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("{label} end")));
    let all = [(&body, Edge::Body), (&left, Edge::Left), (&right, Edge::Right)];
    if !view.locked && (left.hovered() || left.dragged() || right.hovered() || right.dragged()) {
        ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
    }
    paint_clip(ui, rect, view, frames, zoom, selected, all.iter().any(|(r, _)| r.hovered()));
    ClipUi { clicked: all.iter().any(|(r, _)| r.clicked()), opened: body.double_clicked(), began: all.iter().find(|(r, _)| r.drag_started()).map(|(_, edge)| *edge), body: body.clone() }
}

fn drag_delta(ui: &Ui, zoom: f32) -> Ticks {
    let moved = ui.input(|i| Some(i.pointer.interact_pos()?.x - i.pointer.press_origin()?.x)).unwrap_or(0.0);
    ticks((moved / zoom) as f64)
}

fn clip_rect(origin_x: f32, y: f32, h: f32, zoom: f32, start: Ticks, len: Ticks) -> Rect {
    Rect::from_min_size(pos2(origin_x + secs(start) * zoom, y + 4.0), vec2((secs(len) * zoom).max(16.0), h - 8.0))
}

const CURVE_INK: [Color32; 5] = [Color32::from_rgb(0xa0, 0x74, 0x74), Color32::from_rgb(0x74, 0x98, 0x80), Color32::from_rgb(0x74, 0x86, 0xa8), Color32::from_rgb(0xa8, 0x92, 0x62), Color32::from_rgb(0x92, 0x7e, 0xa8)];
const KEY_REACH: f32 = 7.0;
const KEY_SLACK: f32 = 4.0;

fn curve_ink(channel: KeyChannel, chosen: KeyChannel) -> Color32 {
    if channel == chosen { kit::studio::TEAL } else { CURVE_INK[channel as usize] }
}

enum KeyPick {
    Ease(Ease),
    Remove,
    Add,
}

fn curve_band(ui: &Ui, canvas: Rect, (top, h): (f32, f32), id: u64, zoom: f32, s: &mut State) {
    let rate = s.suite.project().doc.rate;
    let Some(clip) = s.suite.project().doc.video_clips().find(|c| c.id == id).cloned() else { return };
    let chosen = s.suite.curve;
    let x0 = canvas.left() + secs(clip.timeline_start) * zoom;
    let band = Rect::from_x_y_ranges(x0..=x0 + (secs(clip.duration) * zoom).max(16.0), canvas.top() + top + TRACK_H..=canvas.top() + top + h - 4.0);
    let shown = band.intersect(ui.clip_rect());
    if shown.width() <= 0.0 || shown.height() <= 0.0 {
        return;
    }
    let inner = band.shrink2(vec2(0.0, 7.0));
    let y_of = |share: f32| inner.bottom() - share * inner.height();
    let value_at = |y: f32| {
        let (lo, hi) = chosen.range();
        lo + ((inner.bottom() - y) / inner.height()).clamp(0.0, 1.0) * (hi - lo)
    };
    let time_at = |x: f32| clip.timeline_start + ticks(((x - x0) / zoom).max(0.0) as f64);
    let p = ui.painter().with_clip_rect(shown);
    p.rect_filled(band, 3.0, kit::studio::TOOL_GROUP);
    for share in [0.0, 0.5, 1.0] {
        kit::studio::hline(&p, band.x_range(), y_of(share).round(), kit::studio::HOVER);
    }
    p.rect_stroke(band, 3.0, Stroke::new(1.0, kit::studio::RULE), StrokeKind::Inside);
    let mut samples = Vec::new();
    let mut x = x0 + ((shown.left() - x0) / 2.0).floor() * 2.0;
    loop {
        let at = x.min(band.right());
        samples.push((at, clip.transform_at(clip.source_at(time_at(at)))));
        if at >= shown.right() || at >= band.right() {
            break;
        }
        x += 2.0;
    }
    for channel in KeyChannel::ALL.into_iter().filter(|c| *c != chosen).chain([chosen]) {
        let points = samples.iter().map(|(x, t)| pos2(*x, y_of(channel.share(channel.get(t))))).collect();
        p.add(Shape::line(points, Stroke::new(if channel == chosen { 1.5 } else { 1.0 }, curve_ink(channel, chosen))));
    }
    let keys: Vec<(Ticks, Pos2)> = clip
        .keys
        .iter()
        .filter_map(|k| {
            let local = clip.pace.local(k.at - clip.source_start, clip.duration)?;
            (0..=clip.duration).contains(&local).then(|| (k.at, pos2(x0 + secs(local) * zoom, y_of(chosen.share(chosen.get(&k.transform))))))
        })
        .collect();
    let near = |pos: Pos2| keys.iter().filter(|(_, at)| at.distance(pos) <= KEY_REACH).min_by(|a, b| a.1.distance(pos).total_cmp(&b.1.distance(pos))).copied();

    let resp = ui.interact(shown, ui.scope_id().with(("tl-curves", id)), Sense::click_and_drag());
    resp.widget_info(|| WidgetInfo::labeled(Role::Canvas, true, "Keyframe curves"));
    let grab = resp.id.with("grab");
    if resp.drag_started() {
        match ui.input(|i| i.pointer.press_origin()).and_then(|origin| Some((near(origin)?, origin))) {
            Some(((key, at), origin)) => drop(ui.data_mut(|d| d.insert_temp(grab, (key, at - origin, [false; 2])))),
            None => drop(ui.data_mut(|d| d.remove_temp::<(Ticks, Vec2, [bool; 2])>(grab))),
        }
    }
    let held = ui.data(|d| d.get_temp::<(Ticks, Vec2, [bool; 2])>(grab));
    let pointer = resp.interact_pointer_pos().or_else(|| resp.hover_pos());
    let mut readout = None;
    if resp.dragged()
        && let (Some((from, offset, moved)), Some(pos)) = (held, pointer)
        && let Some(c) = s.suite.project_mut().doc.video_clip_mut(id)
        && c.key_at(from).is_some()
    {
        let travel = ui.input(|i| i.pointer.press_origin()).map_or(Vec2::ZERO, |origin| pos - origin);
        let [retimed, revalued] = [moved[0] || travel.x.abs() > KEY_SLACK, moved[1] || travel.y.abs() > KEY_SLACK];
        let target = pos + offset;
        let to = c.source_at(rate.snap(time_at(target.x)));
        let at = if retimed && to != from && c.key_at(to).is_none() {
            let i = c.key_at(from).unwrap_or_default();
            c.keys[i].at = to;
            c.keys.sort_by_key(|k| k.at);
            to
        } else {
            from
        };
        if let Some(i) = c.key_at(at) {
            if revalued {
                chosen.set(&mut c.keys[i].transform, value_at(target.y));
            }
            readout = Some((chosen.text(chosen.get(&c.keys[i].transform)), target));
        }
        ui.data_mut(|d| d.insert_temp(grab, (at, offset, [retimed, revalued])));
        s.suite.mark_scrub_dirty();
    } else if held.is_none()
        && (resp.clicked() || resp.dragged())
        && let Some(pos) = pointer
    {
        let to = match near(pos).filter(|_| resp.clicked()) {
            Some((key, _)) => clip.pace.local(key - clip.source_start, clip.duration).map_or(time_at(pos.x), |local| clip.timeline_start + local),
            None => rate.snap(time_at(pos.x)),
        };
        if to != s.suite.project().playhead {
            stop_playing(s);
            s.suite.project_mut().set_playhead(to);
            if resp.dragged() {
                s.suite.mark_scrub_dirty();
            } else {
                s.suite.mark_dirty();
            }
        }
    }
    if resp.drag_stopped() {
        ui.data_mut(|d| d.remove_temp::<(Ticks, Vec2, [bool; 2])>(grab));
        s.suite.mark_dirty();
    }

    let menu_at = resp.id.with("menu");
    if resp.secondary_clicked()
        && let Some(pos) = pointer
    {
        ui.data_mut(|d| d.insert_temp(menu_at, (near(pos).map(|(key, _)| key), clip.source_at(rate.snap(time_at(pos.x))))));
    }
    let mut pick = None;
    resp.context_menu(|ui| {
        let Some((key, here)) = ui.data(|d| d.get_temp::<(Option<Ticks>, Ticks)>(menu_at)) else { return };
        match key.and_then(|key| clip.keys.iter().find(|k| k.at == key)) {
            Some(k) => {
                for (ease, name) in [(Ease::Linear, "Linear"), (Ease::Smooth, "Smooth")] {
                    if ui.radio(k.ease == ease, name).clicked() {
                        pick = Some((k.at, KeyPick::Ease(ease)));
                        ui.close();
                    }
                }
                ui.separator();
                if ui.button("Remove").clicked() {
                    pick = Some((k.at, KeyPick::Remove));
                    ui.close();
                }
            }
            None => {
                if ui.button("Add a keyframe here").clicked() {
                    pick = Some((here, KeyPick::Add));
                    ui.close();
                }
            }
        }
    });
    if let Some((at, pick)) = pick
        && let Some(c) = s.suite.project_mut().doc.video_clip_mut(id)
    {
        match pick {
            KeyPick::Ease(ease) => {
                if let Some(i) = c.key_at(at) {
                    c.keys[i].ease = ease;
                }
            }
            KeyPick::Remove => c.remove_key(at),
            KeyPick::Add => c.add_key(at),
        }
        s.suite.mark_dirty();
    }

    let hot = held.map(|(key, ..)| key).or_else(|| pointer.filter(|_| resp.hovered()).and_then(near).map(|(key, _)| key));
    for (key, at) in &keys {
        let lit = hot == Some(*key);
        p.circle(*at, if lit { 4.5 } else { 3.5 }, kit::studio::TEAL, Stroke::new(1.0, if lit { kit::studio::TEXT_HI } else { kit::studio::SHADOW }));
    }
    if hot.is_some() {
        ui.ctx().set_cursor_icon(if held.is_some() { CursorIcon::Grabbing } else { CursorIcon::Grab });
    }
    if let Some((text, at)) = readout {
        let canvas_p = ui.painter();
        let galley = canvas_p.layout_no_wrap(text, mono(10.5), kit::studio::TEXT_HI);
        let room = canvas_p.clip_rect().shrink(2.0);
        let right = at.x + 8.0 + galley.size().x <= room.right();
        let above = at.y - 8.0 - galley.size().y >= room.top();
        let r = Align2([if right { Align::Min } else { Align::Max }, if above { Align::Max } else { Align::Min }]).anchor_size(at + vec2(if right { 8.0 } else { -8.0 }, if above { -8.0 } else { 8.0 }), galley.size());
        canvas_p.rect_filled(r.expand(2.0), 2.0, Color32::from_black_alpha(215));
        canvas_p.galley(r.min, galley, kit::studio::TEXT_HI);
    }
}

/// Export modal matching every option from the user's reference export panel.
fn export_modal(ui: &mut Ui, full: Rect, s: &mut State) {
    Area::new(ui.scope_id().with("suite-export-modal")).order(Order::Foreground).fixed_pos(full.min).show(ui.ctx(), |ui| {
        ui.painter().rect_filled(ui.ctx().content_rect(), 0.0, Color32::from_black_alpha(170));
        let modal = Rect::from_center_size(full.center(), vec2(490.0, 640.0f32.min(full.height() - 24.0)));
        card(ui, modal, MODAL);
        outline(ui.painter(), modal, R, 1.0, BORDER_HI);
        let inner = modal.shrink(18.0);

        let head = Rect::from_min_size(inner.min, vec2(inner.width(), 28.0));
        ui.painter().text(head.left_center(), Align2::LEFT_CENTER, "Export", sb(16.0), TEXT);
        if icon_button(ui, Rect::from_min_size(pos2(head.right() - 28.0, head.top()), vec2(28.0, 28.0)), "exp-close", ico::CLOSE).clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
            s.suite.export_open = false;
        }

        let body = Rect::from_min_max(pos2(inner.left(), head.bottom() + 10.0), pos2(inner.right(), inner.bottom() - 48.0));
        let mut child = ui.new_child(UiBuilder::new().max_rect(body));
        child.spacing_mut().item_spacing.y = 8.0;

        let label_w = 132.0;
        let field_x = |row: Rect| row.left() + label_w;
        let field_w = |row: Rect| (row.width() - label_w).max(120.0);
        let src_size = s.suite.canvas_size();

        let faded = ScrollArea::vertical().id_salt("suite-export-scroll").auto_shrink(false).show(&mut child, |ui| {
            let aspect = s.suite.project().doc.canvas.aspect;
            let names: Vec<&str> = PRESETS.iter().map(|p| p.name).chain(["Custom"]).collect();
            let at = s.suite.project().export.preset(&s.codecs, aspect).unwrap_or(PRESETS.len());
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
            ui.painter().text(r.left_center(), Align2::LEFT_CENTER, "Preset", f(13.0), DIM);
            let pick_r = Rect::from_min_max(pos2(field_x(r), r.top() + 1.0), pos2(field_x(r) + field_w(r), r.bottom() - 1.0));
            if let Some(pick) = dropdown(ui, pick_r, "exp-preset", &names, at)
                && let Some(preset) = PRESETS.get(pick)
            {
                let codecs = s.codecs.clone();
                s.suite.project_mut().export.apply(preset, &codecs);
                if let Some(shape) = preset.aspect {
                    s.suite.project_mut().doc.canvas.aspect = shape;
                    s.suite.mark_dirty();
                }
                let canvas = s.suite.canvas_size();
                s.suite.project_mut().export.sync_preset_bitrate(canvas);
            }
            if let Some(shape) = PRESETS.get(at).and_then(|p| p.aspect) {
                let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 18.0), Sense::hover());
                ui.painter().text(pos2(field_x(r), r.center().y), Align2::LEFT_CENTER, format!("The picture is {} for this preset", shape.name()), f(11.5), DIM);
            }
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
            ui.painter().text(r.left_center(), Align2::LEFT_CENTER, "Export timeline", f(13.0), DIM);
            ui.painter().text(pos2(field_x(r), r.center().y), Align2::LEFT_CENTER, &s.suite.project().export.timeline_name, f(13.0), TEXT);

            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
            ui.painter().text(r.left_center(), Align2::LEFT_CENTER, "Name", f(13.0), TEXT);
            let well = Rect::from_min_size(pos2(field_x(r), r.top()), vec2(field_w(r), 32.0));
            card(ui, well, SUNK);
            let mut te = ui.new_child(UiBuilder::new().max_rect(well.shrink2(vec2(10.0, 0.0))).layout(Layout::left_to_right(Align::Center)));
            te.add(TextEdit::singleline(&mut s.suite.project_mut().export.name).hint_text("File name").frame(Frame::NONE).desired_width(well.width() - 20.0).font(f(13.0)).text_color(TEXT));

            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
            ui.painter().text(r.left_center(), Align2::LEFT_CENTER, "Export to", f(13.0), TEXT);
            let pick_r = Rect::from_min_size(pos2(r.right() - 34.0, r.top()), vec2(34.0, 32.0));
            let path_r = Rect::from_min_max(pos2(field_x(r), r.top()), pos2(pick_r.left() - 6.0, r.bottom()));
            card(ui, path_r, SUNK);
            let out_str = free_path(&s.suite.project().export.output_path()).display().to_string().replace('\\', "/");
            ui.painter().text(path_r.left_center() + vec2(10.0, 0.0), Align2::LEFT_CENTER, elide_front(ui, &out_str, f(12.5), path_r.width() - 18.0), f(12.5), TEXT);
            card(ui, pick_r, RAISED);
            if icon_button(ui, pick_r, "exp-folder", ico::FOLDER).on_hover_text("Choose export folder").clicked() {
                s.actions.push(Action::PickExportFolder);
            }

            let (div, _) = ui.allocate_exact_size(vec2(ui.available_width(), 6.0), Sense::hover());
            ui.painter().hline(div.x_range(), div.center().y, Stroke::new(1.0, LINE));

            let (vh, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
            let chk = Rect::from_min_size(pos2(vh.left(), vh.center().y - 9.0), vec2(18.0, 18.0));
            let chk_resp = ui.interact(chk, ui.scope_id().with("exp-vid-chk"), Sense::click());
            let inc_vid = s.suite.project().export.include_video;
            let vid_exp = s.suite.project().export.video_expanded;
            ui.painter().rect_filled(chk, 3.0, if inc_vid { LIT } else { SUNK });
            if inc_vid {
                ui.painter().text(chk.center(), Align2::CENTER_CENTER, ico::CHECK, icon(11.0), BG);
            }
            if chk_resp.clicked() {
                s.suite.project_mut().export.include_video = !inc_vid;
            }
            let exp_hit = ui.interact(Rect::from_min_max(pos2(chk.right() + 8.0, vh.top()), vh.max), ui.scope_id().with("exp-vid-fold"), Sense::click());
            ui.painter().text(pos2(chk.right() + 10.0, vh.center().y), Align2::LEFT_CENTER, "Video", sb(13.5), TEXT);
            ui.painter().text(pos2(chk.right() + 56.0, vh.center().y), Align2::LEFT_CENTER, if vid_exp { ico::UP } else { ico::DOWN }, icon(10.0), DIM);
            if exp_hit.clicked() {
                s.suite.project_mut().export.video_expanded = !vid_exp;
            }

            if s.suite.project().export.include_video && s.suite.project().export.video_expanded {
                let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
                ui.painter().text(r.left_center(), Align2::LEFT_CENTER, "Resolution", f(13.0), TEXT);
                let res_names: Vec<&str> = RESOLUTIONS.iter().map(|(n, ..)| *n).collect();
                if let Some(pick) = dropdown(ui, Rect::from_min_size(pos2(field_x(r), r.top()), vec2(field_w(r), 32.0)), "exp-res", &res_names, s.suite.project().export.resolution) {
                    s.suite.project_mut().export.resolution = pick;
                    s.suite.project_mut().export.sync_preset_bitrate(src_size);
                }

                let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
                ui.painter().text(r.left_center(), Align2::LEFT_CENTER, "Bit rate", f(13.0), TEXT);
                let help_r = Rect::from_min_size(pos2(r.left() + 52.0, r.center().y - 9.0), vec2(18.0, 18.0));
                ui.painter().text(help_r.center(), Align2::CENTER_CENTER, ico::HELP, icon(12.0), DIM);
                ui.interact(help_r, ui.scope_id().with("exp-br-help"), Sense::hover())
                    .on_hover_text("Higher Kbps gives sharper video and larger files. CBR keeps a constant rate; VBR adapts to scene motion.");
                if let Some(pick) = dropdown(ui, Rect::from_min_size(pos2(field_x(r), r.top()), vec2(field_w(r), 32.0)), "exp-br-preset", &BitratePreset::ALL, s.suite.project().export.bitrate_preset.index()) {
                    s.suite.project_mut().export.bitrate_preset = BitratePreset::from_index(pick);
                    s.suite.project_mut().export.sync_preset_bitrate(src_size);
                }

                let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
                let kbps_box = Rect::from_min_size(pos2(field_x(r), r.top()), vec2((field_w(r) - 46.0).max(90.0), 32.0));
                card(ui, kbps_box, SUNK);
                let mut te = ui.new_child(UiBuilder::new().max_rect(kbps_box.shrink2(vec2(10.0, 0.0))).layout(Layout::left_to_right(Align::Center)));
                if te.add(TextEdit::singleline(&mut s.suite.project_mut().export.bitrate_kbps_text).hint_text("Bitrate Kbps").frame(Frame::NONE).desired_width(kbps_box.width() - 20.0).font(mono(13.0)).text_color(TEXT)).changed() {
                    s.suite.project_mut().export.bitrate_preset = BitratePreset::Custom;
                }
                ui.painter().text(pos2(kbps_box.right() + 10.0, r.center().y), Align2::LEFT_CENTER, "Kbps", f(12.5), DIM);

                for (mode, label) in [(RateControl::Cbr, "CBR (Static Bit Rate)"), (RateControl::Vbr, "VBR (Variable Bit Rate)")] {
                    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
                    let hit_r = Rect::from_min_size(pos2(field_x(r), r.top()), vec2(field_w(r), 24.0));
                    let resp = ui.interact(hit_r, ui.scope_id().with(("exp-rc", label)), Sense::click());
                    let c = pos2(hit_r.left() + 8.0, hit_r.center().y);
                    let active = s.suite.project().export.rate_control == mode;
                    ui.painter().circle_stroke(c, 7.0, Stroke::new(1.5, if active { LIT } else { DIM }));
                    if active {
                        ui.painter().circle_filled(c, 3.5, LIT);
                    }
                    ui.painter().text(pos2(c.x + 14.0, c.y), Align2::LEFT_CENTER, label, f(12.5), TEXT);
                    if resp.clicked() {
                        s.suite.project_mut().export.rate_control = mode;
                    }
                }

                let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
                ui.painter().text(r.left_center(), Align2::LEFT_CENTER, "Codec", f(13.0), TEXT);
                let codec_names: Vec<&str> = s
                    .codecs
                    .iter()
                    .map(|c| match c {
                        Codec::H264 => "H.264",
                        Codec::Hevc => "HEVC",
                        Codec::Av1 => "AV1",
                    })
                    .collect();
                let cur_codec = s.suite.project().export.codec.min(codec_names.len().saturating_sub(1));
                if !codec_names.is_empty() {
                    if let Some(pick) = dropdown(ui, Rect::from_min_size(pos2(field_x(r), r.top()), vec2(field_w(r), 32.0)), "exp-codec", &codec_names, cur_codec) {
                        s.suite.project_mut().export.codec = pick;
                    }
                }

                let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
                ui.painter().text(r.left_center(), Align2::LEFT_CENTER, "Format", f(13.0), TEXT);
                let fmt_names: Vec<&str> = FORMATS.iter().map(|(n, _)| *n).collect();
                if let Some(pick) = dropdown(ui, Rect::from_min_size(pos2(field_x(r), r.top()), vec2(field_w(r), 32.0)), "exp-fmt", &fmt_names, s.suite.project().export.format) {
                    s.suite.project_mut().export.format = pick;
                }

                let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
                ui.painter().text(r.left_center(), Align2::LEFT_CENTER, "Frame rate", f(13.0), TEXT);
                let fps_names: Vec<&str> = FRAME_RATES.iter().map(|(n, _)| *n).collect();
                if let Some(pick) = dropdown(ui, Rect::from_min_size(pos2(field_x(r), r.top()), vec2(field_w(r), 32.0)), "exp-fps", &fps_names, s.suite.project().export.fps) {
                    s.suite.project_mut().export.fps = pick;
                    s.suite.project_mut().export.sync_preset_bitrate(src_size);
                }

                let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
                ui.painter().text(r.left_center(), Align2::LEFT_CENTER, "Color space", f(13.0), DIM);
                ui.painter().text(pos2(field_x(r), r.center().y), Align2::LEFT_CENTER, "Rec. 709 SDR", f(13.0), DIM);
            } else if !s.suite.project().export.include_video {
                let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::hover());
                ui.painter().text(r.left_center(), Align2::LEFT_CENTER, "Video disabled — timeline audio will export as 48 kHz stereo WAV.", f(12.0), DIM);
            }
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
            ui.painter().text(r.left_center(), Align2::LEFT_CENTER, "Hand over", f(13.0), TEXT);
            let mut hand = Row(Rect::from_min_max(pos2(field_x(r), r.top()), r.max));
            if button(ui, hand.left(110.0), "exp-edl", "", "Save EDL", false, Kind::Ghost).on_hover_text("A CMX 3600 list of the main track and the first audio track, for any editor").clicked() {
                s.actions.push(Action::HandOver(false));
            }
            if button(ui, hand.left(110.0), "exp-otio", "", "Save OTIO", false, Kind::Ghost).on_hover_text("An OpenTimelineIO file of every track, for Resolve, Premiere and others").clicked() {
                s.actions.push(Action::HandOver(true));
            }
            if !s.suite.project().export.format().is_image() {
                const TARGETS: [(&str, Option<f32>); 4] = [("As mixed", None), ("-14 LUFS · YouTube, Spotify", Some(LOUDNESS_TARGETS[0].1)), ("-16 LUFS · podcasts, Apple", Some(LOUDNESS_TARGETS[1].1)), ("-23 LUFS · broadcast, EBU R128", Some(LOUDNESS_TARGETS[2].1))];
                let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
                ui.painter().text(r.left_center(), Align2::LEFT_CENTER, "Loudness", f(13.0), TEXT);
                let names = TARGETS.map(|t| t.0);
                let at = TARGETS.iter().position(|t| t.1 == s.suite.project().export.loudness).unwrap_or(0);
                if let Some(pick) = dropdown(ui, Rect::from_min_size(pos2(field_x(r), r.top()), vec2(field_w(r), 32.0)), "exp-loud", &names, at) {
                    s.suite.project_mut().export.loudness = TARGETS[pick].1;
                }
                let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
                let now = match s.suite.measured.filter(|(fingerprint, _)| *fingerprint == s.suite.project().audio_fingerprint()) {
                    Some((_, found)) => match found.integrated {
                        Some(lufs) => format!("The mix: {lufs:.1} LUFS, peak {:.1} dBFS", found.peak),
                        None => "The mix is silent".to_owned(),
                    },
                    None => "Not measured as it is now".to_owned(),
                };
                ui.painter().text(pos2(field_x(r), r.center().y), Align2::LEFT_CENTER, now, f(12.0), DIM);
                let measure_r = Rect::from_min_size(pos2(r.right() - 90.0, r.top()), vec2(90.0, 28.0));
                if button(ui, measure_r, "exp-measure", "", "Measure", false, Kind::Ghost).on_hover_text("Measures the whole mix as streaming sites do (EBU R128)").clicked() {
                    s.actions.push(Action::MeasureLoudness);
                }
            }
        });
        fade_scroll(child.painter(), &faded, MODAL);

        let foot = Rect::from_min_max(pos2(inner.left(), inner.bottom() - 36.0), inner.max);
        ui.painter().hline(inner.x_range(), foot.top() - 6.0, Stroke::new(1.0, LINE));
        {
            let est_mb = (s.suite.project().export.bitrate_kbps(src_size) as f32 / 8.0) * secs(s.suite.duration()) / 1024.0;
            let est = if s.suite.project().export.format().is_image() {
                "Still image".to_owned()
            } else {
                format!("Est. {:.1} MB · {}", est_mb, clock(s.suite.duration()))
            };
            ui.painter().text(foot.left_center(), Align2::LEFT_CENTER, est, f(12.0), DIM);
            let exp_w = button_w(ui, ico::SAVE, "Export", false);
            let can_w = button_w(ui, "", "Cancel", false);
            let exp_r = Rect::from_min_size(pos2(foot.right() - exp_w, foot.top() + 2.0), vec2(exp_w, 32.0));
            let can_r = Rect::from_min_size(pos2(exp_r.left() - can_w - 6.0, foot.top() + 2.0), vec2(can_w, 32.0));
            if button(ui, can_r, "exp-cancel", "", "Cancel", false, Kind::Ghost).clicked() {
                s.suite.export_open = false;
            }
            if button(ui, exp_r, "exp-go", ico::SAVE, "Export", false, Kind::Plain).on_hover_text("Exports in the background: keep editing while it runs").clicked() {
                s.actions.push(Action::StartExport);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_measure_waits_out_the_play_and_pause_asked_after_it() {
        let mut asks = AudioQueue::default();
        asks.push(AudioAsk::Measure(TimelineSpec::default()));
        asks.push(AudioAsk::Play { token: 1, timeline: TimelineSpec::default(), start_secs: 0.0 });
        asks.push(AudioAsk::Measure(TimelineSpec::default()));
        asks.push(AudioAsk::Pause);
        asks.push(AudioAsk::Predecode(PathBuf::from("a.wav"), 1));
        assert!(matches!(asks.next(), Some(AudioAsk::Pause)));
        assert!(matches!(asks.next(), Some(AudioAsk::Measure(_))));
        assert!(matches!(asks.next(), Some(AudioAsk::Measure(_))));
        assert!(asks.next().is_none());
        assert!(!asks.is_empty());
    }

    #[test]
    fn finding_beats_waits_out_the_play_remix_and_pause_asked_after_it() {
        let mut asks = AudioQueue::default();
        asks.push(AudioAsk::FindBeats(PathBuf::from("a.wav")));
        asks.push(AudioAsk::Play { token: 1, timeline: TimelineSpec::default(), start_secs: 0.0 });
        asks.push(AudioAsk::Remix { timeline: TimelineSpec::default() });
        asks.push(AudioAsk::Pause);
        assert!(matches!(asks.next(), Some(AudioAsk::Pause)));
        assert!(matches!(asks.next(), Some(AudioAsk::FindBeats(path)) if path == PathBuf::from("a.wav")));
        assert!(asks.next().is_none() && asks.is_empty());
    }

    #[test]
    fn the_ruler_labels_the_first_step_that_leaves_room() {
        assert_eq!([60.0, 25.0, 240.0].map(ruler_step), [2.0, 5.0, 0.5]);
        assert_eq!([0.0, 2.0, 62.0, 1.5].map(ruler_label), ["0:00", "0:02", "1:02", "0:01.5"]);
    }

    #[test]
    fn the_graph_grows_one_lane_and_moves_those_under_it_down() {
        let (v2, v1, a1) = (TrackRef { kind: TrackKind::Video, index: 1 }, TrackRef::MAIN, TrackRef { kind: TrackKind::Audio, index: 0 });
        let order = [v2, v1, a1];
        assert_eq!(lane_tops(&order, None), [(0.0, 55.0), (56.0, 55.0), (112.0, 55.0)]);
        let grown = lane_tops(&order, Some(v1));
        assert_eq!(grown, [(0.0, 55.0), (56.0, 151.0), (208.0, 55.0)]);
        assert_eq!(lanes_h(&grown), 264.0);
        assert_eq!([-1.0, 0.0, 55.5, 56.0, 207.5, 208.0, 263.5, 264.0].map(|y| lane_at(&grown, y)), [None, Some(0), Some(0), Some(1), Some(1), Some(2), Some(2), None]);
        assert_eq!(lane_tops(&order, Some(TrackRef { kind: TrackKind::Text, index: 0 })), lane_tops(&order, None), "a track not shown grows nothing");
    }

    #[test]
    fn a_waveform_is_read_at_the_pace_of_its_clip() {
        let span = Span { start: ticks(10.0), source: ticks(3.0), len: ticks(4.0) };
        let double = Pace { rate: 2.0, ..Pace::default() };
        assert_eq!([0.0, 0.5, 1.5].map(|t| peak_at(span, double, span.start + ticks(t))), [300, 400, 600]);
        assert_eq!(peak_at(span, Pace::default(), span.start + ticks(1.5)), 450);
    }

    #[test]
    fn a_layer_box_is_scaled_about_its_middle_and_turned_clockwise() {
        let shown = Rect::from_min_size(pos2(100.0, 50.0), vec2(160.0, 90.0));
        let mut s = State::new(std::path::PathBuf::new(), std::path::PathBuf::new());
        let one = s.suite.add_media(std::path::PathBuf::from("one.mp4"), Some(4.0), (1920, 1080), 30.0, true);
        s.suite.add_asset_to_timeline(one, None);
        let mut clip = s.suite.project().doc.video[0].clips[0].clone();
        clip.transform.scale = 0.5;
        let near = |a: Pos2, b: Pos2| (a - b).length() < 1e-3;
        let (quad, centre) = layer_quad(shown, &clip, (1920, 1080), 0);
        assert!(near(centre, pos2(180.0, 95.0)));
        assert!(near(quad[0], pos2(140.0, 72.5)) && near(quad[2], pos2(220.0, 117.5)), "half the size, still in the middle: {quad:?}");
        clip.transform = Transform { rotation: 90.0, ..Transform::default() };
        let (quad, _) = layer_quad(shown, &clip, (1920, 1080), 0);
        assert!(near(quad[0], pos2(225.0, 15.0)) && near(quad[1], pos2(225.0, 175.0)), "the top edge turns to the right side: {quad:?}");
    }

    #[test]
    fn a_corner_scales_by_how_far_it_is_pulled_from_the_middle() {
        let centre = pos2(100.0, 100.0);
        assert!((corner_scale(1.0, pos2(140.0, 130.0), pos2(180.0, 160.0), centre, false) - 2.0).abs() < 1e-5);
        assert!((corner_scale(0.8, pos2(140.0, 130.0), pos2(120.0, 115.0), centre, false) - 0.4).abs() < 1e-5);
        assert!((corner_scale(1.0, pos2(140.0, 130.0), pos2(143.0, 132.0), centre, true) - 1.05).abs() < 1e-5, "Shift holds it to steps of 5 %");
        assert_eq!(corner_scale(1.0, pos2(140.0, 130.0), pos2(100.5, 100.0), centre, false), 0.1);
        assert_eq!(corner_scale(3.0, pos2(140.0, 130.0), pos2(500.0, 400.0), centre, false), 4.0);
    }
}
