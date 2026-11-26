//! Kaleido Suite: non-destructive photo, video & audio editor with multi-project tabs,
//! Media bin, live Preview, Inspector (Color, Effects, Text, Audio), multi-track Timeline,
//! and Export dialog.
use crate::{
    keys::{Chord, Command},
    doc::{Aspect, Clip, Doc, PluginTarget, Edge, MediaKind, Pace, SECOND, Transition, paced_drag, timecode, Selection, Span, Ticks, TrackKind, TrackRef, secs, snap_near, ticks},
    kit::*,
    state::{Action, Page, State},
    suite_state::{BitratePreset, Compare, Drag, EditTool, FilterAsk, GradeCopy, SourceView, Treated, Treatment, ungraded, Tool, TrackRequest, FORMATS, FRAME_RATES, InspectorTab, JobState, PRESETS, RESOLUTIONS, SuiteState, free_path, saved_projects},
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

type Picture = (usize, usize, Vec<u8>);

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
}

pub struct SuiteWorker {
    pub tx: Sender<SuiteAsk>,
    pub audio_tx: Sender<AudioAsk>,
    pub audio_clock: Arc<AudioClock>,
    pub rx: Receiver<SuiteFound>,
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
                let mut predecodes: VecDeque<(PathBuf, usize)> = VecDeque::new();
                let mut pending: Option<AudioAsk> = None;
                let enqueue = |msg: AudioAsk, predecodes: &mut VecDeque<(PathBuf, usize)>, pending: &mut Option<AudioAsk>| match (msg, pending.take()) {
                    (AudioAsk::Predecode(path, streams), before) => {
                        *pending = before;
                        for stream in 0..streams.max(1) {
                            if !predecodes.iter().any(|(p, s)| *p == path && *s == stream) {
                                predecodes.push_back((path.clone(), stream));
                            }
                        }
                    }
                    (AudioAsk::Remix { timeline }, Some(AudioAsk::Play { token, start_secs, .. })) => *pending = Some(AudioAsk::Play { token, timeline, start_secs }),
                    (ctrl, _) => *pending = Some(ctrl),
                };
                let frames = |secs: f32| ((secs.max(0.0) as f64) * 48_000.0).round() as usize;
                loop {
                    if pending.is_none() && predecodes.is_empty() {
                        match audio_rx.recv() {
                            Ok(msg) => enqueue(msg, &mut predecodes, &mut pending),
                            Err(_) => break,
                        }
                    }
                    for msg in audio_rx.try_iter() {
                        enqueue(msg, &mut predecodes, &mut pending);
                    }
                    if !player.as_ref().is_some_and(AudioPlayer::is_alive) {
                        player = Some(AudioPlayer::new(clock.clone()));
                    }
                    let live = player.as_ref().filter(|p| p.is_alive());
                    match pending.take() {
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
                            if let Some((path, stream)) = predecodes.pop_front()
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
    SuiteWorker { tx, audio_tx, audio_clock, rx }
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
            SuiteFound::Measured(fingerprint, found) => s.suite.measured = Some((fingerprint, found)),
            SuiteFound::Beats { path, beats } => {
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
                    s.suite.missing.insert(path);
                    continue;
                }
                s.suite.missing.remove(&path);
                let length = duration.map(|d| ticks(d as f64));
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
            SuiteFound::Captions(heard) => match heard {
                Ok(lines) if lines.is_empty() => s.say("No speech was heard", true),
                Ok(lines) => {
                    let placed = s.suite.add_captions(&lines);
                    s.say(format!("{placed} captions on a new text track"), false);
                }
                Err(why) => s.say(why, true),
            },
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
            if stop_at_end {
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

    if s.suite.preview_dirty {
        s.suite.preview_dirty = false;
        let fitted = |(w, h): (u32, u32)| {
            let fit = 800.0 / w.max(h).max(1) as f32;
            (((w as f32 * fit) as usize).max(2), ((h as f32 * fit) as usize).max(2))
        };
        let (w, h) = s.suite.canvas_size();
        let source_size = s.suite.source.and_then(|view| s.suite.project().doc.media.iter().find(|m| m.id == view.asset)).map(|m| m.size).filter(|size| size.0 > 1 && size.1 > 1).unwrap_or((w, h));
        let fit = 800.0 / w.max(h) as f32;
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

/// Main Suite workspace layout.
pub fn show(ui: &mut Ui, area: Rect, s: &mut State) {
    if !s.suite.export_open && s.suite.projects_list.is_none() && !s.shortcuts_open && !ui.ctx().egui_wants_keyboard_input() {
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
        if let Some(view) = s.suite.source {
            let frame = s.suite.project().doc.rate.frame();
            let length = s.suite.project().doc.media.iter().find(|m| m.id == view.asset).map_or(0, |m| m.duration);
            let moved = |by: Ticks| (view.at + by).clamp(0, (length - frame).max(0));
            let next = match () {
                _ if hit(Command::MarkIn) => SourceView { mark_in: Some(view.at), ..view },
                _ if hit(Command::MarkOut) => SourceView { mark_out: Some(view.at), ..view },
                _ if hit(Command::StepBack) => SourceView { at: moved(-frame), ..view },
                _ if hit(Command::StepForward) => SourceView { at: moved(frame), ..view },
                _ => view,
            };
            if next != view {
                s.suite.source = Some(next);
                s.suite.mark_dirty();
            }
            if hit(Command::Insert) && s.suite.edit_from_source(true, false) {
                s.say("Inserted at the playhead", false);
            }
            if hit(Command::Overwrite) && s.suite.edit_from_source(false, false) {
                s.say("Put over what was at the playhead", false);
            }
            if hit(Command::CloseSource) {
                s.suite.source = None;
                s.suite.mark_dirty();
            }
        } else {
            if hit(Command::StepBack) {
                s.suite.step(-1);
            }
            if hit(Command::StepForward) {
                s.suite.step(1);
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
            let z = (s.suite.project().zoom * 1.2).clamp(20.0, 240.0);
            s.suite.project_mut().zoom = z;
        }
        if hit(Command::ZoomOut) {
            let z = (s.suite.project().zoom / 1.2).clamp(20.0, 240.0);
            s.suite.project_mut().zoom = z;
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
    }

    let bar = Rect::from_min_size(area.min, vec2(area.width(), crate::shell::BAR_HEIGHT));
    crate::shell::top_bar(ui, bar, s);
    let work = Rect::from_min_max(pos2(area.left(), bar.bottom() + GAP * 2.0), area.max);
    match s.page {
        Page::Home => crate::shell::home_page(ui, work, s),
        Page::Media => crate::media::media_page(ui, work, s),
        Page::Studio => {
            let left_open = s.suite.media_drawer || s.suite.mixer_open;
            let right_open = s.suite.inspector_drawer || s.suite.scopes_open;
            let panes = panes(ui, work, s, left_open.then_some((work.width() * 0.2).clamp(240.0, 300.0)), right_open.then_some((work.width() * 0.23).clamp(300.0, 350.0)), (work.height() * 0.42).clamp(240.0, 380.0));
            let mut centre = panes.centre;
            if !left_open {
                let tab = Rect::from_min_size(centre.min, vec2(28.0, centre.height()));
                if drawer_tab(ui, tab, "Media", true) {
                    s.suite.media_drawer = true;
                }
                centre.min.x = tab.right() + GAP;
            }
            if !right_open {
                let tab = Rect::from_min_max(pos2(centre.right() - 28.0, centre.top()), centre.max);
                if drawer_tab(ui, tab, "Inspector", false) {
                    s.suite.inspector_drawer = true;
                }
                centre.max.x = tab.left() - GAP;
            }
            if let Some(left) = panes.left {
                if s.suite.mixer_open {
                    mixer_panel(ui, left, s);
                } else {
                    media_bin(ui, left, s);
                }
            }
            viewer_panel(ui, centre, s);
            if right_open {
                inspector_panel(ui, panes.right, s, &[InspectorTab::Layer, InspectorTab::Speed, InspectorTab::Sound, InspectorTab::Color, InspectorTab::Effects, InspectorTab::Graph], true);
            }
            timeline_panel(ui, panes.bottom, s);
        }
        Page::Spectrum => {
            let panes = panes(ui, work, s, Some((work.width() * 0.24).clamp(260.0, 360.0)), Some((work.width() * 0.28).clamp(300.0, 400.0)), 132.0);
            if let Some(left) = panes.left {
                scopes_panel(ui, left, s, false);
            }
            preview_panel(ui, panes.centre, s);
            inspector_panel(ui, panes.right, s, &[InspectorTab::Color], false);
            clip_strip(ui, panes.bottom, s);
        }
        Page::Fx => {
            let panes = panes(ui, work, s, Some((work.width() * 0.17).clamp(210.0, 280.0)), Some((work.width() * 0.25).clamp(300.0, 380.0)), (work.height() * 0.34).clamp(200.0, 265.0));
            if let Some(left) = panes.left {
                effects_library(ui, left, s);
            }
            preview_panel(ui, panes.centre, s);
            inspector_panel(ui, panes.right, s, &[InspectorTab::Effects, InspectorTab::Layer, InspectorTab::Graph], false);
            if s.suite.board_open {
                node_board(ui, panes.bottom, s);
            } else {
                timeline_panel(ui, panes.bottom, s);
            }
        }
        Page::Focus => {
            let panes = panes(ui, work, s, None, Some((work.width() * 0.26).clamp(300.0, 380.0)), 132.0);
            preview_panel(ui, panes.centre, s);
            inspector_panel(ui, panes.right, s, &[InspectorTab::Focus], false);
            clip_strip(ui, panes.bottom, s);
        }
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

/// A closed drawer's tab along the side of the viewer: its name, turned, and a click
/// that opens it.
fn drawer_tab(ui: &Ui, r: Rect, name: &str, left: bool) -> bool {
    let resp = ui.interact(r, ui.scope_id().with(("drawer-tab", name)), Sense::click());
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("Open the {name} drawer")));
    card(ui, r, if resp.hovered() { RAISED } else { PANEL });
    let p = ui.painter();
    p.text(pos2(r.center().x, r.top() + 18.0), Align2::CENTER_CENTER, if left { ico::RIGHT } else { ico::LEFT }, icon(10.0), DIM);
    let galley = p.layout_no_wrap(name.to_owned(), sb(12.0), DIM);
    let at = pos2(r.center().x - galley.size().y / 2.0, r.top() + 36.0 + galley.size().x);
    p.add(epaint::TextShape::new(at, galley, DIM).with_angle(-std::f32::consts::FRAC_PI_2));
    resp.on_hover_text(format!("Open the {name} drawer")).clicked()
}

/// Studio's one viewer: Source or Program, switched in its header, over the picture
/// and its controls.
fn viewer_panel(ui: &mut Ui, r: Rect, s: &mut State) {
    card(ui, r, PANEL);
    let head = Rect::from_min_size(r.min + vec2(10.0, 8.0), vec2(r.width() - 20.0, 30.0));
    let showing_source = s.suite.source.is_some();
    let seg = Rect::from_min_size(head.min, vec2(text_w(ui, "Source", f(13.0)) + text_w(ui, "Program", f(13.0)) + 50.0, 30.0));
    if let Some(pick) = segmented(ui, seg, "viewer-mode", &["Source", "Program"], if showing_source { 0 } else { 1 }) {
        match (pick, showing_source) {
            (0, false) => match s.suite.parked_source.take() {
                Some(view) => {
                    s.suite.source = Some(view);
                    s.suite.mark_dirty();
                }
                None => s.say("Double-click a file in Media to see it here and mark the part you want", false),
            },
            (1, true) => {
                s.suite.parked_source = s.suite.source.take();
                s.suite.mark_dirty();
            }
            _ => {}
        }
    }
    let title = match s.suite.source.and_then(|view| s.suite.project().doc.media.iter().find(|m| m.id == view.asset)) {
        Some(asset) => asset.name.clone(),
        None => format!("{}, {}", s.suite.project().name, s.suite.project().sequence_name),
    };
    ui.painter().text(pos2(seg.right() + 14.0, head.center().y - 1.0), Align2::LEFT_CENTER, elide(ui, &title, sb(13.5), head.right() - seg.right() - 30.0), sb(13.5), TEXT);
    let body = Rect::from_min_max(pos2(r.left(), head.bottom()), r.max);
    match s.suite.source {
        Some(view) => source_panel(ui, body, s, view),
        None => preview_panel(ui, body, s),
    }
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
    let installed = s.suite.installed_filters.get_or_insert_with(|| installed_filters(&filter_folders())).clone();
    let sections: [(&str, Vec<Treatment>); 6] = [
        ("Presets", (0..s.suite.presets.len()).map(Treatment::Preset).collect()),
        ("Looks", (0..FILTERS.len()).map(Treatment::Look).collect()),
        ("Effects", Treatment::EFFECTS.to_vec()),
        ("Transitions", TransitionKind::ALL.map(Treatment::Transition).to_vec()),
        ("Text motion", TextMotion::ALL.into_iter().filter(|m| *m != TextMotion::None).map(Treatment::Motion).collect()),
        ("Plugin effects", installed.into_iter().map(Treatment::Plugin).collect()),
    ];
    let mut picked = None;
    let mut dragged = None;
    let mut save = false;
    let mut forget = None;
    let mut child = ui.new_child(UiBuilder::new().max_rect(inner));
    child.spacing_mut().item_spacing.y = 2.0;
    let presets = &s.suite.presets;
    let faded = ScrollArea::vertical().id_salt("suite-library").auto_shrink(false).show(&mut child, |ui| {
        ui.set_max_width((inner.width() - 10.0).max(120.0));
        for (heading, items) in &sections {
            ui.add_space(4.0);
            let (head, _) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::hover());
            ui.painter().text(head.left_center(), Align2::LEFT_CENTER, heading.to_uppercase(), sb(10.5), FAINT);
            for item in items {
                let name = item.name(presets);
                let (row, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::click_and_drag());
                if resp.hovered() || resp.dragged() {
                    ui.painter().rect_filled(row, R - 2.0, RAISED);
                }
                resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, &name));
                ui.painter().text(row.left_center() + vec2(10.0, 0.0), Align2::LEFT_CENTER, elide(ui, &name, f(12.5), row.width() - 44.0), f(12.5), TEXT);
                let forgetting = matches!(item, Treatment::Preset(_)) && resp.hovered() && icon_button(ui, Rect::from_min_size(pos2(row.right() - 30.0, row.top()), vec2(28.0, 28.0)), ("lib-forget", name.as_str()), ico::CLOSE).on_hover_text("Forget this preset").clicked();
                if forgetting && let Treatment::Preset(i) = item {
                    forget = Some(*i);
                } else if resp.clicked() {
                    picked = Some(item.clone());
                }
                if resp.drag_started() {
                    dragged = Some(item.clone());
                }
                resp.context_menu(|ui| {
                    if ui.button("Give it to the chosen clips").clicked() {
                        picked = Some(item.clone());
                        ui.close();
                    }
                    if let Treatment::Preset(i) = item
                        && ui.button("Forget this preset").clicked()
                    {
                        forget = Some(*i);
                        ui.close();
                    }
                });
            }
            if items.is_empty() {
                let none = if *heading == "Presets" { "None yet" } else { "None found on this PC" };
                let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
                ui.painter().text(row.left_center() + vec2(10.0, 0.0), Align2::LEFT_CENTER, none, f(12.0), FAINT);
            }
            if *heading == "Presets" {
                let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
                save = button(ui, row, "lib-save-preset", ico::PLUS, "Keep the clip's effects", false, Kind::Ghost).on_hover_text("Keep the selected clip's effects, plugin effects, key and mask as a preset").clicked();
            }
        }
    });
    fade_scroll(child.painter(), &faded, PANEL);
    if let Some(item) = picked {
        let targets = s.suite.project().selection.clone();
        apply_treatment(s, &item, &targets);
    }
    if dragged.is_some() {
        s.suite.treating = dragged;
    }
    if save {
        match s.suite.save_preset() {
            Some(name) => s.say(format!("Preset \u{201c}{name}\u{201d} kept"), false),
            None => s.say("Pick a video or photo clip to keep its effects", true),
        }
    }
    if let Some(i) = forget {
        s.suite.remove_preset(i);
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
        ui.painter().rect_filled(full, 0.0, Color32::from_black_alpha(170));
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
        ui.painter().rect_filled(full, 0.0, Color32::from_black_alpha(170));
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
        if s.suite.project().playhead >= s.suite.duration() - ticks(0.05) {
            s.suite.project_mut().playhead = 0;
        }
        s.suite.play_gen = s.suite.play_gen.wrapping_add(1).max(1);
        s.actions.push(Action::PlayAudio);
    }
}

fn clock(t: Ticks) -> String {
    let tenths = (secs(t).max(0.0) * 10.0).round() as u32;
    format!("{}:{:02}.{}", tenths / 600, (tenths / 10) % 60, tenths % 10)
}

/// Top-left tile: Media bin with Import from PC and draggable items.
fn media_bin(ui: &mut Ui, r: Rect, s: &mut State) {
    let note = format!("{} items", s.suite.project().doc.media.len());
    let in_drawer = s.page == Page::Studio;
    let inner = tile(ui, r, "Media", if in_drawer { "" } else { &note }, false);
    if in_drawer && icon_button(ui, Rect::from_min_size(pos2(inner.right() - 28.0, r.top() + 6.0), vec2(28.0, 28.0)), "media-drawer-close", ico::LEFT).on_hover_text("Close the drawer").clicked() {
        s.suite.media_drawer = false;
    }
    let bar = Rect::from_min_size(inner.min, vec2(inner.width(), 30.0));
    if button(ui, bar, "suite-import-pc", ico::PLUS, "Import from PC", false, Kind::Plain)
        .on_hover_text("Browse videos, photos, or audio from your PC")
        .clicked()
    {
        s.actions.push(Action::ImportMedia);
    }

    let tools = Rect::from_min_size(pos2(inner.left(), bar.bottom() + 6.0), vec2(inner.width(), 28.0));
    let mut tools_row = Row(tools);
    if button(ui, tools_row.left(button_w(ui, "", "Make proxies", false)), "suite-proxies", "", "Make proxies", false, Kind::Ghost).on_hover_text("Lighter copies of the videos for a smooth preview; exports still use the files themselves").clicked() {
        s.actions.push(Action::MakeProxies);
    }
    let switch = tools_row.right(40.0);
    let mut using = s.suite.project().use_proxies;
    if toggle(ui, Rect::from_center_size(switch.center(), vec2(40.0, 20.0)), "suite-use-proxies", using) {
        using = !using;
        s.suite.project_mut().use_proxies = using;
        s.suite.mark_dirty();
    }
    ui.painter().text(tools_row.right(80.0).right_center(), Align2::RIGHT_CENTER, "Use proxies", f(12.0), DIM);
    let list_r = Rect::from_min_max(pos2(inner.left(), tools.bottom() + 6.0), inner.max);
    if s.suite.project().doc.media.is_empty() {
        let p = ui.painter();
        let text = p.layout("Import videos, photos or audio from the PC, or send them here with Open in Kaleido Suite in Kaleido's Library, then drag them to the timeline.".to_owned(), f(12.5), FAINT, list_r.width() - 16.0);
        p.galley(list_r.center() - text.size() / 2.0, text, FAINT);
        return;
    }

    let mut child = ui.new_child(UiBuilder::new().max_rect(list_r));
    child.spacing_mut().item_spacing.y = 4.0;
    let mut remove_id = None;
    let mut relink_id = None;
    let mut double_clicked_id = None;
    let mut drag_started_id = None;
    let faded = ScrollArea::vertical().id_salt("suite-media-scroll").auto_shrink(false).show(&mut child, |ui| {
        for asset in &s.suite.project().doc.media {
            let (row_r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 54.0), Sense::click_and_drag());
            let over = ui.rect_contains_pointer(row_r);
            card(ui, row_r, if over { RAISED } else { INSET });
            let p = ui.painter();

            let thumb_r = Rect::from_min_size(row_r.min + vec2(4.0, 4.0), vec2(74.0, 46.0));
            p.rect_filled(thumb_r, 3.0, if asset.kind == MediaKind::Audio { Color32::from_rgb(28, 48, 44) } else { Color32::BLACK });
            match s.suite.thumbs.get(&asset.path) {
                Some(tex) => drop(picture(ui, thumb_r, tex, 3.0)),
                None => {
                    let glyph = match asset.kind {
                        MediaKind::Photo => ico::CAMERA,
                        MediaKind::Audio => ico::MUSIC,
                        MediaKind::Video => ico::VIDEO,
                    };
                    p.text(thumb_r.center(), Align2::CENTER_CENTER, glyph, icon(16.0), if asset.kind == MediaKind::Audio { TEXT } else { FAINT });
                }
            }

            let close_r = Rect::from_min_size(pos2(row_r.right() - 24.0, row_r.top() + 4.0), vec2(20.0, 20.0));
            if over {
                let close_hit = ui.interact(close_r, ui.scope_id().with(("rm-asset", asset.id)), Sense::click());
                p.text(close_r.center(), Align2::CENTER_CENTER, ico::CLOSE, icon(10.0), if close_hit.hovered() { TEXT } else { DIM });
                if close_hit.clicked() {
                    remove_id = Some(asset.id);
                }
            }

            let text_x = thumb_r.right() + 8.0;
            let text_w_avail = (row_r.right() - text_x - 24.0).max(20.0);
            p.text(pos2(text_x, row_r.top() + 18.0), Align2::LEFT_CENTER, elide(ui, &asset.name, sb(12.5), text_w_avail), sb(12.5), TEXT);
            let missing = s.suite.missing.contains(&asset.path);
            let meta = match asset.kind {
                _ if missing => "Missing: relink it".to_owned(),
                MediaKind::Photo => format!("Photo · {}×{}", asset.size.0, asset.size.1),
                MediaKind::Video => format!("Video · {}{}", clock(asset.duration), if asset.proxy.is_some() { " · proxy" } else { "" }),
                MediaKind::Audio => format!("Audio · {}", clock(asset.duration)),
            };
            p.text(pos2(text_x, row_r.top() + 37.0), Align2::LEFT_CENTER, elide(ui, &meta, f(11.5), text_w_avail), f(11.5), if missing { ACCENT } else { DIM });
            if missing {
                let link_r = Rect::from_min_size(pos2(row_r.right() - 28.0, row_r.bottom() - 28.0), vec2(24.0, 24.0));
                if icon_button(ui, link_r, ("relink", asset.id), ico::LINK).on_hover_text("Find this file where it is now").clicked() {
                    relink_id = Some(asset.id);
                }
            }

            if resp.drag_started() {
                drag_started_id = Some(asset.id);
            }
            if resp.double_clicked() {
                double_clicked_id = Some(asset.id);
            }
        }
    });
    fade_scroll(child.painter(), &faded, PANEL);
    if let Some(id) = drag_started_id {
        s.suite.dragging_asset = Some(id);
    }
    if let Some(id) = remove_id {
        s.suite.remove_media(id);
    }
    if let Some(id) = relink_id {
        s.actions.push(Action::Relink(id));
    }
    if let Some(id) = double_clicked_id {
        s.suite.source = Some(SourceView { asset: id, at: 0, mark_in: None, mark_out: None });
        s.suite.mark_dirty();
    }
}

/// Top-center tile: live composited preview canvas + transport bar + Export buttons.
fn source_panel(ui: &mut Ui, r: Rect, s: &mut State, view: SourceView) {
    card(ui, r, PANEL);
    let inner = r.shrink(8.0);
    let bar = Rect::from_min_max(pos2(inner.left(), inner.bottom() - 34.0), inner.max);
    let strip = Rect::from_min_max(pos2(inner.left(), bar.top() - 28.0), pos2(inner.right(), bar.top() - 6.0));
    let picture_r = Rect::from_min_max(inner.min, pos2(inner.right(), strip.top() - 6.0));
    let p = ui.painter();
    p.rect_filled(picture_r, R - 2.0, Color32::BLACK);
    let Some(asset) = s.suite.project().doc.media.iter().find(|m| m.id == view.asset).cloned() else {
        s.suite.source = None;
        return;
    };
    let rate = s.suite.project().doc.rate;
    if asset.kind == MediaKind::Audio {
        p.text(picture_r.center(), Align2::CENTER_CENTER, format!("Sound: {}", asset.name), f(13.5), DIM);
    } else if let Some(texture) = &s.suite.source_preview {
        picture(ui, picture_r.shrink(2.0), texture, 0.0);
    }

    let length = asset.duration.max(1);
    let x_of = |t: Ticks| strip.left() + strip.width() * (t as f32 / length as f32);
    p.rect_filled(strip, 4.0, SUNK);
    let (from, to) = (view.mark_in.unwrap_or(0), view.mark_out.unwrap_or(length));
    if view.mark_in.is_some() || view.mark_out.is_some() {
        p.rect_filled(Rect::from_min_max(pos2(x_of(from), strip.top()), pos2(x_of(to), strip.bottom())), 4.0, RAISED);
    }
    p.vline(x_of(view.at), strip.y_range(), Stroke::new(2.0, LIT));
    let scrub = ui.interact(strip, ui.scope_id().with("source-scrub"), Sense::click_and_drag());
    if let Some(pos) = scrub.interact_pointer_pos() {
        let at = rate.snap(((pos.x - strip.left()) / strip.width() * length as f32) as Ticks).clamp(0, (length - rate.frame()).max(0));
        if at != view.at {
            s.suite.source = Some(SourceView { at, ..view });
            if scrub.dragged() {
                s.suite.mark_scrub_dirty();
            } else {
                s.suite.mark_dirty();
            }
        }
    }
    if scrub.drag_stopped() {
        s.suite.mark_dirty();
    }

    let mut row = Row(bar);
    if bar.width() >= 560.0 {
        digits(ui, row.left(132.0).left_center() + vec2(4.0, 0.0), Align2::LEFT_CENTER, &timecode(view.at, rate), 1.8, TEXT);
    } else {
        ui.painter().text(picture_r.right_top() + vec2(-12.0, 14.0), Align2::RIGHT_CENTER, timecode(view.at, rate), mono(12.0), TEXT);
    }
    if bar.width() > 700.0 {
        let marked = format!("{} long", timecode(to - from, rate));
        ui.painter().text(row.left(130.0).left_center(), Align2::LEFT_CENTER, marked, f(12.0), DIM);
    }
    if icon_button(ui, row.right(34.0), "source-close", ico::CLOSE).on_hover_text("Back to the timeline (Esc)").clicked() {
        s.suite.source = None;
        s.suite.mark_dirty();
        return;
    }
    let act = |ui: &Ui, row: &mut Row, salt: &str, label: &str, hint: &str, kind: Kind| button(ui, row.right(button_w(ui, "", label, false)), salt, "", label, false, kind).on_hover_text(hint).clicked();
    let room = row.0.width();
    let need = |labels: &[&str]| labels.iter().map(|l| button_w(ui, "", l, false)).sum::<f32>();
    let append = room >= need(&["Append", "Overwrite", "Insert", "Out", "In"]) && act(ui, &mut row, "source-append", "Append", "Put it after the last clip of the target track", Kind::Ghost);
    let over = act(ui, &mut row, "source-over", "Overwrite", "Put it at the playhead over what is there (.)", Kind::Plain);
    let insert = act(ui, &mut row, "source-insert", "Insert", "Put it at the playhead, moving what follows later (,)", Kind::Plain);
    let out = row.0.width() >= need(&["Out", "In"]) && act(ui, &mut row, "source-out", "Out", "Mark where the part ends (O)", Kind::Ghost);
    let inn = row.0.width() >= need(&["In"]) && act(ui, &mut row, "source-in", "In", "Mark where the part starts (I)", Kind::Ghost);
    if inn || out {
        s.suite.source = Some(SourceView { mark_in: if inn { Some(view.at) } else { view.mark_in }, mark_out: if out { Some(view.at) } else { view.mark_out }, ..view });
    }
    if (insert || over || append) && !s.suite.edit_from_source(insert, append) {
        s.say("Mark an In before the Out", true);
    }
}

fn preview_panel(ui: &mut Ui, r: Rect, s: &mut State) {
    card(ui, r, PANEL);
    let inner = r.shrink(8.0);
    let bar = Rect::from_min_max(pos2(inner.left(), inner.bottom() - 34.0), inner.max);
    let view = Rect::from_min_max(inner.min, pos2(inner.right(), bar.top() - 6.0));
    let p = ui.painter();
    p.rect_filled(view, R - 2.0, Color32::BLACK);

    let proj_empty = s.suite.project().doc.video_clips().next().is_none() && s.suite.project().doc.text_clips().next().is_none();
    let audio_only = proj_empty && s.suite.project().doc.audio_clips().next().is_some();

    if proj_empty && !audio_only {
        p.text(view.center(), Align2::CENTER_CENTER, "Drag media onto the timeline to begin editing", f(13.5), FAINT);
    } else if audio_only {
        p.text(view.center(), Align2::CENTER_CENTER, "Audio-only timeline", f(13.5), DIM);
    } else if let Some(tex) = &s.suite.preview {
        let shown = picture(ui, view.shrink(2.0), tex, 0.0);
        let drag = ui.interact(shown, ui.scope_id().with("suite-preview-drag"), Sense::click_and_drag());
        let mut viewer_pick = None;
        drag.context_menu(|ui| {
            let mut items = vec![("Save this frame as a PNG", 0u8)];
            if s.page == Page::Spectrum {
                items.push(("Keep it as a still", 1));
            }
            if s.page == Page::Studio {
                items.push((if s.suite.scopes_open { "Hide the scopes" } else { "Show the scopes" }, 2));
            }
            items.push(("Export…", 3));
            for (label, n) in items {
                if ui.button(label).clicked() {
                    viewer_pick = Some(n);
                    ui.close();
                }
            }
        });
        match viewer_pick {
            Some(0) => s.actions.push(Action::ExportFrame),
            Some(1) => {
                if let Some(picture) = s.suite.shown.clone() {
                    s.suite.project_mut().grab_still(picture);
                    s.say("Still kept", false);
                }
            }
            Some(2) => {
                s.suite.scopes_open ^= true;
                s.suite.mark_dirty();
            }
            Some(3) => export_now(s),
            _ => {}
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
                if let (true, Some(pos)) = (drag.dragged(), drag.interact_pointer_pos())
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
                if drag.dragged()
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
                if drag.hovered() || drag.dragged() {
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
            let text = p.layout(why.to_owned(), f(12.0), TEXT, shown.width() - 24.0);
            let note = Rect::from_min_size(pos2(shown.left() + 8.0, shown.bottom() - text.size().y - 18.0), vec2(shown.width() - 16.0, text.size().y + 10.0));
            p.rect_filled(note, R - 2.0, Color32::from_black_alpha(200));
            p.galley(note.min + vec2(4.0, 5.0), text, TEXT);
        }
    } else {
        p.text(view.center(), Align2::CENTER_CENTER, "Rendering preview…", f(13.0), FAINT);
    }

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
    if s.page == Page::Studio && s.suite.source.is_some() {
        return;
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
    ui.add_space(4.0);
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::hover());
    ui.painter().text(row.left_center(), Align2::LEFT_CENTER, text.to_uppercase(), sb(10.5), FAINT);
}

/// The selected clip's spots over the viewer, their sources dragged into place, and a
/// new spot where the viewer is clicked while mending.
fn mend_in_viewer(ui: &Ui, shown: Rect, s: &mut State, vid: u64) {
    let proj = s.suite.project();
    let Some(clip) = proj.doc.video_clips().find(|c| c.id == vid) else { return };
    let Some(size) = proj.doc.media.iter().find(|m| m.id == clip.asset_id).map(|m| m.size).filter(|s| s.0 > 1 && s.1 > 1) else { return };
    let (cw, ch) = clip.correction.shaped_size(size.0 as usize, size.1 as usize);
    let place = clip.transform_at(clip.source_at(proj.playhead));
    let fit = (shown.width() / cw as f32).min(shown.height() / ch as f32) * place.scale;
    let picture = Rect::from_center_size(pos2(shown.left() + shown.width() * place.x, shown.top() + shown.height() * place.y), vec2(cw as f32 * fit, ch as f32 * fit));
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
    let inner = tile(ui, r, "Scopes", "", false);
    if closable && icon_button(ui, Rect::from_min_size(pos2(inner.right() - 28.0, r.top() + 6.0), vec2(28.0, 28.0)), "scopes-close", ico::CLOSE).on_hover_text("Back to the inspector").clicked() {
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
    let inner = tile(ui, r, "Mixer", "", false);
    if icon_button(ui, Rect::from_min_size(pos2(inner.right() - 28.0, r.top() + 6.0), vec2(28.0, 28.0)), "mixer-close", ico::CLOSE).on_hover_text("Back to the media").clicked() {
        s.suite.mixer_open = false;
        return;
    }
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
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
        if button(ui, row, "gr-make", ico::PLUS, "Composite this clip with nodes", false, Kind::Plain).on_hover_text("A graph of nodes whose output becomes the clip's picture").clicked() {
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
        card(ui, board, SUNK);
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
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
    let mut buttons = Row(row);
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
    if picked != 0 && (menu_remove || icon_button(ui, buttons.right(28.0), ("gr-remove", clip), ico::CLOSE).on_hover_text("Take this node away").clicked()) {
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
    let (drop_r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
    if button(ui, drop_r, ("gr-drop", clip), "", "Stop compositing with nodes", false, Kind::Ghost).clicked() {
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

fn inspector_panel(ui: &mut Ui, r: Rect, s: &mut State, tabs: &[InspectorTab], studio: bool) {
    if studio && s.suite.scopes_open {
        return scopes_panel(ui, r, s, true);
    }
    let sel = s.suite.project().selected();
    let page_title = match s.page {
        Page::Spectrum => Some("Colour"),
        Page::Fx => Some("Effects"),
        Page::Focus => Some("Focus"),
        Page::Studio | Page::Home | Page::Media => None,
    };
    let title = match sel {
        _ if !studio && page_title.is_some() => page_title.unwrap_or_default(),
        Some(Selection::Video(_)) => "Clip Inspector",
        Some(Selection::Text(_)) => "Text Inspector",
        Some(Selection::Audio(_)) => "Audio Inspector",
        None => "Inspector",
    };
    let inner = tile(ui, r, title, "", false);
    if studio && s.page == Page::Studio && icon_button(ui, Rect::from_min_size(pos2(inner.right() - 28.0, r.top() + 6.0), vec2(28.0, 28.0)), "inspector-drawer-close", ico::RIGHT).on_hover_text("Close the drawer").clicked() {
        s.suite.inspector_drawer = false;
    }

    let Some(sel) = sel else {
        let p = ui.painter();
        let text = p.layout("Select a clip on the timeline to adjust Color Correction, Effects, Text, or Audio.".to_owned(), f(12.5), FAINT, inner.width() - 16.0);
        p.galley(inner.center() - text.size() / 2.0, text, FAINT);
        return;
    };

    match sel {
        Selection::Video(id) => video_inspector(ui, inner, s, id, tabs),
        Selection::Text(id) if studio => text_inspector(ui, inner, s, id),
        Selection::Audio(id) if studio => audio_inspector(ui, inner, s, id),
        _ => {
            let p = ui.painter();
            let text = p.layout("This page works on video and photo clips; text and sound are in Studio.".to_owned(), f(12.5), FAINT, inner.width() - 16.0);
            p.galley(inner.center() - text.size() / 2.0, text, FAINT);
        }
    }
}

fn slider_row(ui: &mut Ui, salt: impl Salt, label: &str, value: &mut f32, lo: f32, hi: f32, fmt: impl FnOnce(f32) -> String) -> bool {
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::hover());
    let p = ui.painter();
    p.text(row.left_top() + vec2(0.0, 2.0), Align2::LEFT_TOP, label, f(12.0), DIM);
    p.text(row.right_top() + vec2(0.0, 2.0), Align2::RIGHT_TOP, fmt(*value), mono(11.5), TEXT);
    let track = Rect::from_min_max(pos2(row.left(), row.top() + 22.0), pos2(row.right(), row.bottom()));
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
    let here = keys.iter().any(|k| k.id == param.id && (k.at - at).abs() <= near);
    let animated = keys.iter().any(|k| k.id == param.id);
    let mut value = value_at(keys, param.id, at, param.value) as f32;
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::hover());
    let diamond = Rect::from_center_size(pos2(row.left() + 7.0, row.top() + 9.0), vec2(14.0, 14.0));
    let pressed = ui.interact(diamond, ui.scope_id().with((salt, "key")), Sense::click()).on_hover_text(if here { "Take away the key here" } else { "Add a key here" }).clicked();
    let corners = vec![diamond.center_top(), diamond.right_center(), diamond.center_bottom(), diamond.left_center()];
    let shape = if here { eframe::egui::Shape::convex_polygon(corners, ACCENT, Stroke::NONE) } else { eframe::egui::Shape::closed_line(corners, Stroke::new(1.2, if animated { ACCENT } else { FAINT })) };
    ui.painter().add(shape);
    let p = ui.painter();
    p.text(row.left_top() + vec2(20.0, 2.0), Align2::LEFT_TOP, &param.name, f(12.0), DIM);
    p.text(row.right_top() + vec2(0.0, 2.0), Align2::RIGHT_TOP, format!("{value:.2}"), mono(11.5), TEXT);
    let track = Rect::from_min_max(pos2(row.left(), row.top() + 22.0), pos2(row.right(), row.bottom()));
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

fn choice_row(ui: &mut Ui, salt: impl Salt, label: &str, options: &[&str], at: usize) -> Option<usize> {
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
    ui.painter().text(row.left_center(), Align2::LEFT_CENTER, label, f(12.0), DIM);
    dropdown(ui, Rect::from_min_max(pos2(row.right() - 170.0, row.top() + 2.0), pos2(row.right(), row.bottom() - 2.0)), salt, options, at)
}

fn swatch_row(ui: &mut Ui, salt: &str, label: &str, color: &mut [u8; 4]) -> bool {
    const SWATCHES: [[u8; 4]; 6] = [[255, 255, 255, 255], [20, 20, 20, 255], [237, 58, 12, 255], [250, 204, 21, 255], [56, 189, 248, 255], [74, 222, 128, 255]];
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
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
    let mut strip = Row(row);
    if current > 0 && icon_button(ui, strip.right(28.0), "cc-node-remove", ico::CLOSE).on_hover_text("Remove this node").clicked() {
        clip.nodes.remove(current - 1);
        *picked = current - 1;
        *mask_shown = None;
        return true;
    }
    if clip.nodes.len() < MAX_NODES && icon_button(ui, strip.right(28.0), "cc-node-add", ico::PLUS).on_hover_text("Add a node after the others: its own wheels and curves, limited by a qualifier or a window").clicked() {
        clip.nodes.push(Node::default());
        *picked = clip.nodes.len();
        return true;
    }
    let width = strip.0.width();
    if let Some(pick) = segmented(ui, Rect::from_min_size(strip.0.min, vec2(width, 28.0)), "cc-node-strip", &options, current) {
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
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
        let mut buttons = Row(row);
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
    ui.add_space(6.0);
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::hover());
    ui.painter().text(row.left_center(), Align2::LEFT_CENTER, "Compositing", f(12.0), DIM);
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
    ui.add_space(6.0);
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::hover());
    ui.painter().text(row.left_center(), Align2::LEFT_CENTER, "Wheels", f(12.0), DIM);
    let width = ui.available_width();
    let wheel_w = ((width - 12.0) / 3.0).min(120.0);
    let (row, _) = ui.allocate_exact_size(vec2(width, wheel_w + 40.0), Sense::hover());
    let wheels = &mut tone.wheels;
    for (i, (name, push, reach)) in [("Lift", &mut wheels.lift, 0.5), ("Gamma", &mut wheels.gamma, 1.0), ("Gain", &mut wheels.gain, 1.0)].into_iter().enumerate() {
        let cell = Rect::from_min_size(pos2(row.left() + i as f32 * (width / 3.0) + (width / 3.0 - wheel_w) / 2.0, row.top()), vec2(wheel_w, wheel_w + 40.0));
        ui.painter().text(pos2(cell.center().x, cell.top() + 6.0), Align2::CENTER_CENTER, name, f(11.5), DIM);
        dirty |= color_wheel(ui, Rect::from_min_max(pos2(cell.left(), cell.top() + 16.0), cell.max), name, push, reach);
    }
    let (row, _) = ui.allocate_exact_size(vec2(width, 24.0), Sense::hover());
    ui.painter().text(row.left_center(), Align2::LEFT_CENTER, "Curves", f(12.0), DIM);
    let pick_id = ui.scope_id().with("cc-curve-channel");
    let channel = ui.data(|d| d.get_temp::<usize>(pick_id)).unwrap_or(0);
    let (row, _) = ui.allocate_exact_size(vec2(width, 28.0), Sense::hover());
    if let Some(pick) = segmented(ui, row, "cc-curve-channel", &["Master", "Red", "Green", "Blue"], channel) {
        ui.data_mut(|d| d.insert_temp(pick_id, pick));
    }
    let (row, _) = ui.allocate_exact_size(vec2(width, (width * 0.8).min(240.0)), Sense::hover());
    let curves = &mut tone.curves;
    let (curve, color) = match channel {
        1 => (&mut curves.red, Color32::from_rgb(235, 90, 90)),
        2 => (&mut curves.green, Color32::from_rgb(110, 210, 120)),
        3 => (&mut curves.blue, Color32::from_rgb(100, 150, 245)),
        _ => (&mut curves.master, TEXT),
    };
    dirty |= curve_editor(ui, row, ["master", "red", "green", "blue"][channel.min(3)], curve, color);
    let (br, _) = ui.allocate_exact_size(vec2(width, 30.0), Sense::hover());
    if button(ui, br, "cc-tone-reset", "", "Reset wheels and curves", false, Kind::Ghost).clicked() {
        *tone = Tone::default();
        dirty = true;
    }
    dirty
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
    let mut dirty = false;
    let mut want_detach = false;
    let mut want_lut = false;
    let mut want_freeze = false;
    let mut want_angle = None;
    let mut paced = None;
    let angles = s.suite.project().angles(id);
    let mut mask_shown = s.suite.mask_shown;
    let mut grade_node = s.suite.grade_node;
    let mut matte_shown = s.suite.matte_shown;
    let mut want_track = None;
    let mut want_cutout_model = false;
    let mut want_graph_media = false;
    let mut want_auto = false;
    let mut want_measure = false;
    let (mut mending, mut spot_heal, mut spot_radius) = (s.suite.mending, s.suite.spot_heal, s.suite.spot_radius);
    let board_elsewhere = s.page == Page::Fx && s.suite.board_open;
    let mut aces_project = s.suite.project().doc.aces;
    let installed_filters = s.suite.installed_filters.get_or_insert_with(|| installed_filters(&filter_folders())).clone();
    let mut want_filter = None;
    let near = f64::from(secs(s.suite.project().doc.rate.frame())) / 2.0;

    let playhead = s.suite.project().playhead;
    let mut jump = None;
    let Some(clip) = s.suite.project_mut().doc.video_clip_mut(id) else { return };
    let mut child = ui.new_child(UiBuilder::new().max_rect(body));
    child.spacing_mut().item_spacing.y = 4.0;
    let faded = ScrollArea::vertical().id_salt("suite-insp-scroll").auto_shrink(false).show(&mut child, |ui| {
        ui.set_max_width((body.width() - 12.0).max(120.0));
        if let Some(shown) = clip.angle.filter(|_| !angles.is_empty()) {
            let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::hover());
            let name = angles.get(shown - 1).map_or("", String::as_str);
            ui.painter().text(row.left_center(), Align2::LEFT_CENTER, format!("Angle {shown}: {name}"), f(12.0), DIM);
            let numbers: Vec<String> = (1..=angles.len()).map(|n| n.to_string()).collect();
            let options: Vec<&str> = numbers.iter().map(String::as_str).collect();
            let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
            if let Some(pick) = segmented(ui, row, "v-angle", &options, shown - 1) {
                want_angle = Some(pick + 1);
            }
            ui.add_space(6.0);
        }
        if tab == InspectorTab::Sound {
        } else if tab == InspectorTab::Focus {
            let pct = |v: f32| format!("{:.0}%", v * 100.0);
            let signed = |v: f32| format!("{:+.0}", v * 100.0);
            let fixed = &mut clip.correction;
            section_label(ui, "Shape");
            let [mut left, mut top, right, bottom] = fixed.crop;
            let (mut right_in, mut bottom_in) = (1.0 - right, 1.0 - bottom);
            let mut cropped = slider_row(ui, "fo-crop-l", "Crop left", &mut left, 0.0, 0.45, pct);
            cropped |= slider_row(ui, "fo-crop-t", "Crop top", &mut top, 0.0, 0.45, pct);
            cropped |= slider_row(ui, "fo-crop-r", "Crop right", &mut right_in, 0.0, 0.45, pct);
            cropped |= slider_row(ui, "fo-crop-b", "Crop bottom", &mut bottom_in, 0.0, 0.45, pct);
            if cropped {
                fixed.crop = [left, top, 1.0 - right_in, 1.0 - bottom_in];
                dirty = true;
            }
            dirty |= slider_row(ui, "fo-straighten", "Straighten", &mut fixed.straighten, -45.0, 45.0, |v| format!("{v:+.1}°"));
            dirty |= slider_row(ui, "fo-upright", "Upright", &mut fixed.vertical, -1.0, 1.0, signed);
            dirty |= slider_row(ui, "fo-level", "Level across", &mut fixed.horizontal, -1.0, 1.0, signed);
            dirty |= slider_row(ui, "fo-lens", "Lens", &mut fixed.lens, -1.0, 1.0, signed);
            section_label(ui, "Light and detail");
            let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
            if button(ui, row, "fo-auto", "", "Auto enhance", false, Kind::Plain).on_hover_text("Sets the levels, contrast and white balance from the picture").clicked() {
                want_auto = true;
            }
            dirty |= slider_row(ui, "fo-clarity", "Clarity", &mut fixed.clarity, -1.0, 1.0, signed);
            dirty |= slider_row(ui, "fo-dehaze", "Dehaze", &mut fixed.dehaze, 0.0, 1.0, pct);
            section_label(ui, "Spots");
            toggle_row(ui, "fo-mending", "Mend spots with a click in the viewer", &mut mending);
            let ways = ["Heal", "Clone"];
            if let Some(pick) = choice_row(ui, "fo-spot-kind", "Mend by", &ways, if spot_heal { 0 } else { 1 }) {
                spot_heal = pick == 0;
            }
            slider_row(ui, "fo-spot-size", "Spot size", &mut spot_radius, 0.005, 0.15, pct);
            if !fixed.spots.is_empty() {
                let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
                let label = format!("Clear {} spot{}", fixed.spots.len(), if fixed.spots.len() == 1 { "" } else { "s" });
                if button(ui, row, "fo-spots-clear", "", &label, false, Kind::Ghost).clicked() {
                    fixed.spots.clear();
                    dirty = true;
                }
            }
            let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
            if !fixed.is_neutral() && button(ui, row, "fo-reset", "", "Reset corrections", false, Kind::Ghost).clicked() {
                *fixed = Default::default();
                dirty = true;
            }
            if !clip.is_photo && clip.sequence.is_none() {
                section_label(ui, "Steady and even");
                if clip.footage.is_some() {
                    dirty |= slider_row(ui, "fo-stabilise", "Stabilise", &mut clip.stabilise, 0.0, 1.0, pct);
                    dirty |= toggle_row(ui, "fo-deflicker", "Deflicker", &mut clip.deflicker);
                }
                let label = if clip.footage.is_some() { "Measure again" } else { "Measure the clip's motion and light" };
                let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
                if button(ui, row, "fo-measure", "", label, false, if clip.footage.is_some() { Kind::Ghost } else { Kind::Plain }).on_hover_text("Reads the clip once to find how its picture shakes and its light flickers").clicked() {
                    want_measure = true;
                }
            }
            section_label(ui, "Clean-up");
            dirty |= slider_row(ui, "fo-sharp", "Sharpen", &mut clip.effects.sharpen, 0.0, 1.0, |v| format!("{:.0}%", v * 100.0));
            dirty |= slider_row(ui, "fo-denoise", "Noise reduction", &mut clip.effects.denoise, 0.0, 1.0, |v| format!("{:.0}%", v * 100.0));
            if !clip.is_photo {
                dirty |= slider_row(ui, "fo-denoise-time", "Noise reduction over time", &mut clip.effects.denoise_time, 0.0, 1.0, |v| format!("{:.0}%", v * 100.0));
                let at = Retime::ALL.iter().position(|r| *r == clip.retime).unwrap_or(0);
                if let Some(pick) = choice_row(ui, "fo-retime", "Between frames", &Retime::ALL.map(Retime::name), at) {
                    clip.retime = Retime::ALL[pick];
                    dirty = true;
                }
            }
            let cut_before = clip.cutout;
            let mut cut = clip.cutout;
            if toggle_row(ui, "fo-cutout", "Remove the background (keep people)", &mut cut) {
                clip.cutout = cut;
                dirty = true;
            }
            want_cutout_model |= clip.cutout && !cut_before;
        } else if tab == InspectorTab::Graph {
            let (edited, media) = graph_rows(ui, clip.id, &mut clip.graph, (!board_elsewhere).then_some(260.0), true);
            dirty |= edited;
            want_graph_media |= media;
        } else if tab == InspectorTab::Speed {
            if clip.is_photo {
                let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
                ui.painter().text(row.left_center(), Align2::LEFT_CENTER, "A photo has no speed: trim it to change how long it shows", f(12.0), DIM);
            } else {
                paced = pace_rows(ui, "v-pace", clip.pace);
                let at = Retime::ALL.iter().position(|r| *r == clip.retime).unwrap_or(0);
                if let Some(pick) = choice_row(ui, "v-retime", "Between frames", &Retime::ALL.map(Retime::name), at) {
                    clip.retime = Retime::ALL[pick];
                    dirty = true;
                }
                let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
                if button(ui, row, "v-freeze", "", "Hold the frame at the playhead", false, Kind::Plain).on_hover_text("Splits the clip at the playhead and holds that picture for two seconds").clicked() {
                    want_freeze = true;
                }
            }
        } else if tab == InspectorTab::Layer {
            let source = clip.source_at(playhead);
            let on_key = clip.key_at(source);
            let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
            let mut keys_row = Row(row);
            let label = if on_key.is_some() { "Remove keyframe" } else { "Add keyframe" };
            if button(ui, keys_row.left(button_w(ui, "", label, false)), "ly-key", "", label, false, Kind::Plain).on_hover_text("Keyframes animate the layer: set it differently at two times and it moves between them").clicked() {
                if on_key.is_some() {
                    clip.remove_key(source);
                } else {
                    clip.add_key(source);
                }
                dirty = true;
            }
            let to_timeline = |at: Ticks| clip.timeline_start + at - clip.source_start;
            let next = clip.keys.iter().map(|k| to_timeline(k.at)).find(|t| *t > playhead);
            let before = clip.keys.iter().map(|k| to_timeline(k.at)).rfind(|t| *t < playhead);
            if icon_button(ui, keys_row.right(30.0), "ly-next", ico::NEXT).on_hover_text("Next keyframe").clicked() {
                jump = next;
            }
            if icon_button(ui, keys_row.right(30.0), "ly-before", ico::PREVIOUS).on_hover_text("Keyframe before").clicked() {
                jump = before;
            }
            if let Some(i) = clip.key_at(source) {
                let mut smooth = clip.keys[i].ease == Ease::Smooth;
                if toggle_row(ui, "ly-ease", "Ease out of this keyframe", &mut smooth) {
                    clip.keys[i].ease = if smooth { Ease::Smooth } else { Ease::Linear };
                    dirty = true;
                }
            }
            let shown = clip.transform_at(source);
            let place = &mut shown.clone();
            dirty |= slider_row(ui, "ly-x", "Position Across", &mut place.x, -0.5, 1.5, |v| format!("{:+.0}%", (v - 0.5) * 100.0));
            dirty |= slider_row(ui, "ly-y", "Position Down", &mut place.y, -0.5, 1.5, |v| format!("{:+.0}%", (v - 0.5) * 100.0));
            dirty |= slider_row(ui, "ly-scale", "Scale", &mut place.scale, 0.1, 4.0, |v| format!("{:.0}%", v * 100.0));
            dirty |= slider_row(ui, "ly-turn", "Rotation", &mut place.rotation, -180.0, 180.0, |v| format!("{v:+.0}°"));
            dirty |= slider_row(ui, "ly-opacity", "Opacity", &mut place.opacity, 0.0, 1.0, |v| format!("{:.0}%", v * 100.0));
            let at = Blend::ALL.iter().position(|b| *b == place.blend).unwrap_or(0);
            if let Some(pick) = choice_row(ui, "ly-blend", "Blend", &Blend::ALL.map(Blend::name), at) {
                place.blend = Blend::ALL[pick];
                dirty = true;
            }
            if *place != shown {
                clip.set_transform_at(source, *place);
            }
            let cut_before = clip.cutout;
            dirty |= key_rows(ui, clip, &mut matte_shown);
            want_cutout_model |= clip.cutout && !cut_before;
            let (br, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
            if button(ui, br, "ly-reset", "", "Reset layer", false, Kind::Ghost).clicked() {
                clip.transform = Transform::default();
                clip.keys.clear();
                dirty = true;
            }
        } else if tab == InspectorTab::Effects {
            dirty |= toggle_row(ui, "fx-gray", "Grayscale (B&W)", &mut clip.effects.grayscale);
            dirty |= toggle_row(ui, "fx-sepia", "Sepia", &mut clip.effects.sepia);
            dirty |= slider_row(ui, "fx-vig", "Vignette", &mut clip.effects.vignette, 0.0, 1.0, |v| format!("{:.0}%", v * 100.0));
            dirty |= slider_row(ui, "fx-blur", "Blur", &mut clip.effects.blur, 0.0, 10.0, |v| format!("{:.1} px", v));
            dirty |= slider_row(ui, "fx-sharp", "Sharpen", &mut clip.effects.sharpen, 0.0, 1.0, |v| format!("{:.0}%", v * 100.0));
            dirty |= slider_row(ui, "fx-denoise", "Noise reduction", &mut clip.effects.denoise, 0.0, 1.0, |v| format!("{:.0}%", v * 100.0));
            if !clip.is_photo {
                dirty |= slider_row(ui, "fx-denoise-time", "Noise reduction over time", &mut clip.effects.denoise_time, 0.0, 1.0, |v| format!("{:.0}%", v * 100.0));
            }
            dirty |= slider_row(ui, "fx-fi", "Fade In", &mut clip.effects.fade_in, 0.0, 3.0, |v| format!("{:.1} s", v));
            dirty |= slider_row(ui, "fx-fo", "Fade Out", &mut clip.effects.fade_out, 0.0, 3.0, |v| format!("{:.1} s", v));
            let (br, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
            if button(ui, br, "fx-reset", "", "Reset effects", false, Kind::Ghost).clicked() {
                clip.effects = Effects::default();
                dirty = true;
            }
            let kinds: Vec<&str> = ["None"].into_iter().chain(TransitionKind::ALL.map(TransitionKind::name)).collect();
            let at = clip.transition.and_then(|t| TransitionKind::ALL.iter().position(|k| *k == t.kind)).map_or(0, |i| i + 1);
            if let Some(pick) = choice_row(ui, "fx-transition", "Transition in", &kinds, at) {
                clip.transition = pick.checked_sub(1).map(|i| Transition { kind: TransitionKind::ALL[i], len: clip.transition.map_or(SECOND / 2, |t| t.len) });
                dirty = true;
            }
            if let Some(transition) = &mut clip.transition {
                let mut len = secs(transition.len);
                if slider_row(ui, "fx-transition-len", "Transition length", &mut len, 0.1, 3.0, |v| format!("{v:.1} s")) {
                    transition.len = ticks(len as f64);
                    dirty = true;
                }
            }
            let source_at = f64::from(secs(clip.source_at(playhead)));
            let (edited, add) = filter_rows(ui, &mut clip.filters, &installed_filters, source_at, near);
            dirty |= edited;
            want_filter = add;
        } else {
            let mut aces = aces_project;
            if toggle_row(ui, "cc-aces", "Grade this sequence in ACES", &mut aces) {
                aces_project = aces;
            }
            let spaces = SourceColour::ALL.map(SourceColour::name);
            let at = SourceColour::ALL.iter().position(|c| *c == clip.source_colour).unwrap_or(0);
            if let Some(pick) = choice_row(ui, "cc-source", "Source colour", &spaces, at) {
                clip.source_colour = SourceColour::ALL[pick];
                dirty = true;
            }
            let names: Vec<&str> = FILTERS.iter().map(|f| f.0).chain(["Custom"]).collect();
            let fx = &clip.effects;
            let current = FILTERS.iter().position(|f| f.1 == clip.grade && f.2 == fx.grayscale && f.3 == fx.sepia && f.4 == fx.vignette).unwrap_or(FILTERS.len());
            if let Some(pick) = choice_row(ui, "cc-filter", "Filter", &names, current)
                && let Some((_, grade, grey, sepia, vignette)) = FILTERS.get(pick)
            {
                clip.grade = *grade;
                (clip.effects.grayscale, clip.effects.sepia, clip.effects.vignette) = (*grey, *sepia, *vignette);
                dirty = true;
            }
            dirty |= slider_row(ui, "cc-bright", "Brightness", &mut clip.grade.brightness, -1.0, 1.0, |v| format!("{:+.0}", v * 100.0));
            dirty |= slider_row(ui, "cc-cont", "Contrast", &mut clip.grade.contrast, -1.0, 1.0, |v| format!("{:+.0}", v * 100.0));
            dirty |= slider_row(ui, "cc-sat", "Saturation", &mut clip.grade.saturation, -1.0, 1.0, |v| format!("{:+.0}", v * 100.0));
            dirty |= slider_row(ui, "cc-temp", "Temperature", &mut clip.grade.temperature, -1.0, 1.0, |v| format!("{:+.0}", v * 100.0));
            dirty |= slider_row(ui, "cc-exp", "Exposure", &mut clip.grade.exposure, -2.0, 2.0, |v| format!("{:+.2} EV", v));
            let (br, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
            if button(ui, br, "cc-reset", "", "Reset color", false, Kind::Ghost).clicked() {
                clip.grade = ColorGrade::default();
                dirty = true;
            }
            let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
            ui.painter().text(row.left_center(), Align2::LEFT_CENTER, "Look-up table", f(12.0), DIM);
            let name = clip.lut.as_ref().and_then(|file| file.file_name()).map(|n| n.to_string_lossy().into_owned());
            let label = name.as_deref().unwrap_or("Load a table");
            let pick_r = Rect::from_min_max(pos2(row.right() - 170.0, row.top() + 1.0), pos2(row.right() - if name.is_some() { 32.0 } else { 0.0 }, row.bottom() - 1.0));
            if button(ui, pick_r, "cc-lut", "", &elide(ui, label, f(13.5), pick_r.width() - 24.0), false, Kind::Plain).on_hover_text("A .cube (3D or 1D), .3dl, .csp, .spi3d or .spi1d table, as Resolve, Nuke and most colour tools write").clicked() {
                want_lut = true;
            }
            if name.is_some() {
                if icon_button(ui, Rect::from_min_max(pos2(row.right() - 28.0, row.top()), row.max), "cc-lut-off", ico::CLOSE).on_hover_text("Remove the table").clicked() {
                    clip.lut = None;
                    dirty = true;
                }
                dirty |= slider_row(ui, "cc-lut-strength", "Table strength", &mut clip.lut_strength, 0.0, 1.0, |v| format!("{:.0}%", v * 100.0));
            }
            dirty |= node_rows(ui, clip, &mut grade_node, &mut mask_shown, &mut want_track);
        }

        if tab == InspectorTab::Sound {
            if clip.is_photo {
                let (nr, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
                ui.painter().text(nr.left_center(), Align2::LEFT_CENTER, "A photo has no sound", f(12.0), DIM);
            } else if clip.audio_linked {
                dirty |= slider_row(ui, "v-vol", "Audio Volume", &mut clip.volume, 0.0, 2.0, |v| format!("{:.0}%", v * 100.0));
                dirty |= toggle_row(ui, "v-mute", "Mute Audio", &mut clip.muted);
                let (dr, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
                if button(ui, dr, "v-detach", ico::MUSIC, "Detach Audio to Track", false, Kind::Plain).clicked() {
                    want_detach = true;
                }
            } else {
                let (nr, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
                ui.painter().text(nr.left_center(), Align2::LEFT_CENTER, "Its sound is on an audio track", f(12.0), DIM);
            }
        }
    });
    fade_scroll(child.painter(), &faded, PANEL);

    if let Some(t) = jump {
        s.suite.project_mut().set_playhead(t);
        dirty = true;
    }
    if dirty {
        s.suite.mark_dirty();
    }
    if want_lut {
        s.actions.push(Action::PickLut(id));
    }
    if aces_project != s.suite.project().doc.aces {
        s.suite.project_mut().doc.aces = aces_project;
        s.suite.mark_dirty();
    }
    if want_graph_media {
        s.actions.push(Action::AddGraphMedia(id));
    }
    (s.suite.mending, s.suite.spot_heal, s.suite.spot_radius) = (mending, spot_heal, spot_radius);
    if want_auto {
        let shown = s.suite.shown.take();
        if let (Some(picture), Some(clip)) = (&shown, s.suite.project_mut().doc.video_clip_mut(id)) {
            clip.grade = auto_grade(&picture.2, clip.grade);
            s.suite.mark_dirty();
        }
        s.suite.shown = shown;
    }
    if want_cutout_model {
        s.actions.push(Action::GetCutoutModel);
    }
    if want_measure {
        s.actions.push(Action::MeasureFootage(id));
    }
    if let Some(node) = want_track {
        s.actions.push(Action::TrackWindow(id, node));
    }
    if let Some((path, effect, replace)) = want_filter {
        s.actions.push(Action::AddFilter(FilterAsk { clip: id, path, id: effect, replace }));
    }
    if let Some(pace) = paced {
        s.suite.set_pace(Selection::Video(id), pace);
    }
    s.suite.grade_node = grade_node;
    if matte_shown != s.suite.matte_shown {
        s.suite.matte_shown = matte_shown;
        s.suite.mark_dirty();
    }
    if mask_shown != s.suite.mask_shown {
        s.suite.mask_shown = mask_shown;
        s.suite.mark_dirty();
    }
    if let Some(angle) = want_angle
        && !s.suite.switch_angle(angle)
    {
        s.say("Move the playhead onto the multicam clip to cut there", true);
    }
    if want_freeze && !s.suite.freeze_frame() {
        s.say("Move the playhead onto the video clip to hold a frame of it", true);
    }
    if want_detach && s.suite.detach_audio() {
        s.say("Sound detached onto an audio track", false);
    }
}

fn text_inspector(ui: &mut Ui, inner: Rect, s: &mut State, id: u64) {
    let mut dirty = false;
    let body = Rect::from_min_max(inner.min, pos2(inner.right() - 6.0, inner.bottom()));
    let Some(tc) = s.suite.project_mut().doc.text_clip_mut(id) else { return };
    let mut child = ui.new_child(UiBuilder::new().max_rect(body));
    child.spacing_mut().item_spacing.y = 6.0;
    let faded = ScrollArea::vertical().id_salt("suite-text-insp").auto_shrink(false).show(&mut child, |ui| {
        ui.set_max_width((body.width() - 12.0).max(120.0));
        let (lbl, _) = ui.allocate_exact_size(vec2(ui.available_width(), 18.0), Sense::hover());
        ui.painter().text(lbl.left_center(), Align2::LEFT_CENTER, "Text", f(12.0), DIM);

        let (well, _) = ui.allocate_exact_size(vec2(ui.available_width(), 72.0), Sense::hover());
        card(ui, well, SUNK);
        let edit_rect = well.shrink(6.0);
        let mut te_ui = ui.new_child(UiBuilder::new().max_rect(edit_rect));
        ScrollArea::vertical().id_salt(("tx-edit-scroll", id)).auto_shrink(false).show(&mut te_ui, |ui| {
            let wrap_w = (edit_rect.width() - 14.0).max(80.0);
            ui.set_max_width(wrap_w);
            if ui
                .add(
                    TextEdit::multiline(&mut tc.overlay.text)
                        .hint_text("Overlay text")
                        .frame(Frame::NONE)
                        .desired_width(wrap_w)
                        .desired_rows(3)
                        .font(f(13.0))
                        .text_color(TEXT),
                )
                .changed()
            {
                dirty = true;
            }
        });

        dirty |= slider_row(ui, "tx-size", "Font Size", &mut tc.overlay.font_size, 18.0, 160.0, |v| format!("{:.0} px", v));
        dirty |= toggle_row(ui, "tx-bold", "Bold", &mut tc.overlay.bold);
        let font_at = FONTS.iter().position(|f| *f == tc.overlay.font).unwrap_or(0);
        if let Some(pick) = choice_row(ui, "tx-font", "Font", &FONTS, font_at) {
            tc.overlay.font = FONTS[pick].to_owned();
            dirty = true;
        }

        let (ar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
        let cur_align = match tc.overlay.align {
            TextAlign::Left => 0,
            TextAlign::Center => 1,
            TextAlign::Right => 2,
        };
        if let Some(pick) = segmented(ui, ar, "tx-align", &["Left", "Center", "Right"], cur_align) {
            tc.overlay.align = match pick {
                0 => TextAlign::Left,
                2 => TextAlign::Right,
                _ => TextAlign::Center,
            };
            dirty = true;
        }

        dirty |= swatch_row(ui, "tx-sw", "Color", &mut tc.overlay.color);
        let mut outlined = tc.overlay.outline.is_some();
        if toggle_row(ui, "tx-outline", "Outline", &mut outlined) {
            tc.overlay.outline = outlined.then_some([20, 20, 20, 255]);
            dirty = true;
        }
        if let Some(color) = &mut tc.overlay.outline {
            dirty |= swatch_row(ui, "tx-outline-sw", "Outline Color", color);
            dirty |= slider_row(ui, "tx-outline-w", "Outline Width", &mut tc.overlay.outline_width, 1.0, 12.0, |v| format!("{v:.0} px"));
        }
        dirty |= toggle_row(ui, "tx-shadow", "Shadow", &mut tc.overlay.shadow);
        let motions = TextMotion::ALL.map(TextMotion::name);
        let in_at = TextMotion::ALL.iter().position(|m| *m == tc.overlay.motion_in).unwrap_or(0);
        if let Some(pick) = choice_row(ui, "tx-in", "Comes on", &motions, in_at) {
            tc.overlay.motion_in = TextMotion::ALL[pick];
            dirty = true;
        }
        let out_at = TextMotion::ALL.iter().position(|m| *m == tc.overlay.motion_out).unwrap_or(0);
        if let Some(pick) = choice_row(ui, "tx-out", "Goes off", &motions, out_at) {
            tc.overlay.motion_out = TextMotion::ALL[pick];
            dirty = true;
        }
        if tc.overlay.motion_in != TextMotion::None || tc.overlay.motion_out != TextMotion::None {
            dirty |= slider_row(ui, "tx-motion", "Motion length", &mut tc.overlay.motion_secs, 0.1, 3.0, |v| format!("{v:.1} s"));
        }

        let mut has_bg = tc.overlay.bg_color.is_some();
        if toggle_row(ui, "tx-bg", "Background Box", &mut has_bg) {
            tc.overlay.bg_color = if has_bg { Some([0, 0, 0, 150]) } else { None };
            dirty = true;
        }
        dirty |= slider_row(ui, "tx-op", "Opacity", &mut tc.overlay.opacity, 0.0, 1.0, |v| format!("{:.0}%", v * 100.0));
        dirty |= slider_row(ui, "tx-x", "Position X", &mut tc.overlay.x, 0.05, 0.95, |v| format!("{:.0}%", v * 100.0));
        dirty |= slider_row(ui, "tx-y", "Position Y", &mut tc.overlay.y, 0.05, 0.95, |v| format!("{:.0}%", v * 100.0));
    });
    fade_scroll(child.painter(), &faded, PANEL);
    if dirty {
        s.suite.mark_dirty();
    }
}

fn audio_inspector(ui: &mut Ui, inner: Rect, s: &mut State, id: u64) {
    let mut dirty = false;
    let Some(ac) = s.suite.project_mut().doc.audio_clip_mut(id) else { return };
    let mut child = ui.new_child(UiBuilder::new().max_rect(inner));
    child.spacing_mut().item_spacing.y = 6.0;
    dirty |= slider_row(&mut child, "a-vol", "Volume", &mut ac.volume, 0.0, 2.0, |v| format!("{:.0}%", v * 100.0));
    dirty |= toggle_row(&mut child, "a-mute", "Mute", &mut ac.muted);
    dirty |= slider_row(&mut child, "a-fi", "Fade In", &mut ac.fade_in, 0.0, 3.0, |v| format!("{:.1} s", v));
    dirty |= slider_row(&mut child, "a-fo", "Fade Out", &mut ac.fade_out, 0.0, 3.0, |v| format!("{:.1} s", v));
    let paced = pace_rows(&mut child, "a-pace", ac.pace);
    if dirty {
        s.suite.mark_dirty();
    }
    if let Some(pace) = paced {
        s.suite.set_pace(Selection::Audio(id), pace);
    }
    let Some(path) = s.suite.project().doc.audio_clips().find(|c| c.id == id).map(|c| c.path.clone()) else { return };
    let found = s.suite.project().doc.media.iter().find(|m| m.path == path).map_or(0, |m| m.beats.len());
    let (row, _) = child.allocate_exact_size(vec2(child.available_width(), 32.0), Sense::hover());
    let label = if found > 0 { format!("{found} beats marked") } else { "Find the beats".to_owned() };
    if button(&child, row, "a-beats", "", &label, false, Kind::Plain).on_hover_text("Marks the beats of the song on its clips; moved clips snap to them").clicked() {
        s.actions.push(Action::FindBeats(path));
        s.say("Listening for the beat…", false);
    }
}

const TRACK_H: f32 = 56.0;
const TRACK_GAP: f32 = 2.0;
const HEAD_W: f32 = 144.0;
const RULER_H: f32 = 22.0;
const SNAP_PX: f32 = 8.0;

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

fn lane_y(top: f32, lane: usize) -> f32 {
    top + lane as f32 * (TRACK_H + TRACK_GAP)
}

fn lane_at(top: f32, y: f32) -> Option<usize> {
    let lane = ((y - top) / (TRACK_H + TRACK_GAP)).floor();
    (lane >= 0.0).then_some(lane as usize)
}

/// The shell a clip is drawn in on the timeline: a video tape, a sound cassette, a
/// photo's case, a title's sticker, or a plain block for a nested sequence.
#[derive(Clone, PartialEq)]
enum Shell {
    Tape,
    Cassette,
    Case(PathBuf),
    Sticker,
    Nest,
}

struct ClipView {
    shell: Shell,
    sel: Selection,
    span: Span,
    label: String,
    fill: Color32,
    missing: bool,
    keys: Vec<Ticks>,
    joined: bool,
    wave: Option<(Arc<[f32]>, Ticks)>,
    beats: Vec<Ticks>,
    nest: Option<u64>,
}

fn clip_views(doc: &Doc, lane: TrackRef, missing: &HashSet<PathBuf>, waveforms: &HashMap<(PathBuf, usize), Arc<[f32]>>, shown: impl Fn(Span, u64) -> bool) -> Vec<ClipView> {
    match lane.kind {
        TrackKind::Video => doc.video[lane.index]
            .clips
            .iter()
            .filter(|c| shown(c.span(), c.id))
            .map(|c| ClipView {
                shell: if c.sequence.is_some() {
                    Shell::Nest
                } else if c.is_photo {
                    Shell::Case(c.path.clone())
                } else {
                    Shell::Tape
                },
                sel: Selection::Video(c.id),
                span: c.span(),
                label: format!("{}{}{}{}", c.name, match (c.sequence, c.angle) {
                    (Some(_), Some(angle)) => format!(" · angle {angle}"),
                    (Some(_), None) => " · sequence".to_owned(),
                    _ => String::new(),
                }, pace_note(c.pace), if !c.is_photo && !c.audio_linked && !c.pace.frozen() { " · no sound" } else { "" }),
                fill: if c.sequence.is_some() { Color32::from_rgb(66, 58, 80) } else if c.is_photo { Color32::from_rgb(52, 64, 82) } else { Color32::from_rgb(56, 56, 62) },
                missing: missing.contains(&c.path),
                keys: c.keys.iter().filter_map(|k| Some(c.timeline_start + c.pace.local(k.at - c.source_start, c.duration)?)).filter(|t| *t >= c.timeline_start && *t <= c.timeline_start + c.duration).collect(),
                joined: c.transition.is_some(),
                wave: None,
                beats: Vec::new(),
                nest: c.sequence,
            })
            .collect(),
        TrackKind::Audio => doc.audio[lane.index]
            .clips
            .iter()
            .filter(|c| shown(c.span(), c.id))
            .map(|c| ClipView {
                shell: Shell::Cassette,
                sel: Selection::Audio(c.id),
                span: c.span(),
                label: format!("{}{}", c.name, pace_note(c.pace)),
                fill: if c.muted { Color32::from_rgb(44, 44, 44) } else { Color32::from_rgb(36, 74, 68) },
                missing: missing.contains(&c.path),
                keys: Vec::new(),
                joined: false,
                wave: waveforms.get(&(c.path.clone(), c.stream)).map(|peaks| (peaks.clone(), c.source_start)),
                beats: doc.beats_of(c),
                nest: None,
            })
            .collect(),
        TrackKind::Text => doc.text[lane.index]
            .clips
            .iter()
            .filter(|c| shown(c.span(), c.id))
            .map(|c| ClipView { shell: Shell::Sticker, sel: Selection::Text(c.id), span: c.span(), label: format!("T: {}", c.overlay.text.lines().next().unwrap_or("Text")), fill: Color32::from_rgb(88, 56, 46), missing: false, keys: Vec::new(), joined: false, wave: None, beats: Vec::new(), nest: None })
            .collect(),
    }
}

fn timeline_bar(ui: &mut Ui, bar: Rect, s: &mut State) {
    let mut row = Row(bar);
    let sequences = s.suite.project().sequence_names();
    let open = s.suite.project().sequence;
    let mut names: Vec<String> = sequences.iter().map(|(_, n)| n.clone()).collect();
    names.extend(["New sequence".to_owned(), "Nest selected clips".to_owned(), "Make multicam of selected".to_owned()]);
    let current = sequences.iter().position(|(id, _)| *id == open).unwrap_or(0);
    let seq_r = row.left(170.0);
    let options: Vec<&str> = names.iter().map(String::as_str).collect();
    if let Some(pick) = dropdown(ui, seq_r.shrink2(vec2(0.0, 1.0)), "tl-sequence", &options, current) {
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
    row.left(10.0);
    let glyphs = [ico::SELECT, ico::CUT, ico::ROLL, ico::SLIP, ico::SLIDE, ico::TEXT];
    let tools = row.left(6.0 + 32.0 * EditTool::ALL.len() as f32);
    ui.painter().rect_filled(tools, R, INSET);
    for (i, (tool, glyph)) in EditTool::ALL.into_iter().zip(glyphs).enumerate() {
        let cell = Rect::from_min_size(pos2(tools.left() + 3.0 + i as f32 * 32.0, tools.top() + 1.0), vec2(32.0, tools.height() - 2.0));
        let resp = ui.interact(cell, ui.scope_id().with(("tl-tool", tool.name())), Sense::click());
        resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("{} tool", tool.name())));
        let on = s.suite.tool == tool;
        if on || resp.hovered() {
            ui.painter().rect_filled(cell, R - 3.0, RAISED);
        }
        if on {
            outline(ui.painter(), cell, R - 3.0, 1.5, LIT);
        }
        ui.painter().text(cell.center(), Align2::CENTER_CENTER, glyph, icon(14.0), if on { TEXT } else { DIM });
        if resp.on_hover_text(format!("{}: {}", tool.name(), tool.hint())).clicked() {
            s.suite.tool = tool;
        }
    }
    row.left(12.0);
    let doc = &s.suite.project().doc;
    let count = doc.video_clips().count() + doc.audio_clips().count() + doc.text_clips().count();
    let summary = format!("{count} clip{}, {} long", if count == 1 { "" } else { "s" }, mmss(secs(s.suite.duration()).round() as u32));

    let zoom_r = row.right(120.0);
    ui.painter().text(row.right(38.0).right_center(), Align2::RIGHT_CENTER, "Zoom", f(12.0), DIM);
    if let Some(z) = slider(ui, zoom_r, "tl-zoom", s.suite.project().zoom, 20.0, 240.0) {
        s.suite.project_mut().zoom = z;
    }
    row.right(10.0);
    let snap_r = row.right(40.0);
    let snap_r = Rect::from_center_size(snap_r.center(), vec2(40.0, 20.0));
    if toggle(ui, snap_r, "tl-snap", s.suite.snapping) {
        s.suite.snapping = !s.suite.snapping;
    }
    ui.painter().text(row.right(40.0).right_center(), Align2::RIGHT_CENTER, "Snap", f(12.0), DIM);
    row.right(6.0);
    let captions_w = button_w(ui, "", "Captions", false);
    if button(ui, row.right(captions_w), "tl-captions", "", "Captions", false, Kind::Plain)
        .on_hover_text("Captions from what is said in the timeline, on this PC, on a text track of their own")
        .clicked()
    {
        s.actions.push(Action::MakeCaptions);
    }
    row.right(6.0);
    let track_r = row.right(button_w(ui, ico::PLUS, "Track", true));
    let add = button(ui, track_r, "tl-add-track", ico::PLUS, "Track", true, Kind::Plain).on_hover_text("Add a video, audio or text track");
    if let Some(pick) = popup(ui, &add, track_r, &["Video track", "Audio track", "Text track"], usize::MAX) {
        s.suite.add_track([TrackKind::Video, TrackKind::Audio, TrackKind::Text][pick]);
    }
    if row.0.width() > 60.0 {
        ui.painter().text(row.0.left_center(), Align2::LEFT_CENTER, elide(ui, &summary, f(12.5), row.0.width()), f(12.5), FAINT);
    }
}

fn timeline_panel(ui: &mut Ui, r: Rect, s: &mut State) {
    card(ui, r, PANEL);
    let inner = r.shrink(8.0);
    let bar = Rect::from_min_size(inner.min, vec2(inner.width(), 30.0));
    timeline_bar(ui, bar, s);

    if ui.rect_contains_pointer(r) {
        let zoom_delta = ui.input(|i| i.zoom_delta());
        if (zoom_delta - 1.0).abs() > 1e-3 {
            let z = (s.suite.project().zoom * zoom_delta).clamp(20.0, 240.0);
            s.suite.project_mut().zoom = z;
        }
    }

    let body = Rect::from_min_max(pos2(inner.left(), bar.bottom() + 6.0), inner.max);
    let ruler_r = Rect::from_min_max(pos2(body.left() + HEAD_W, body.top()), pos2(body.right(), body.top() + RULER_H));
    let lanes_r = Rect::from_min_max(pos2(ruler_r.left(), ruler_r.bottom() + 4.0), body.max);
    let heads_r = Rect::from_min_max(pos2(body.left(), lanes_r.top()), pos2(body.left() + HEAD_W - 4.0, body.bottom()));

    let order = lane_order(&s.suite.project().doc);
    let zoom = s.suite.project().zoom;
    let total_secs = (secs(s.suite.duration()) + 10.0).max(20.0);
    let canvas_size = vec2((total_secs * zoom).max(lanes_r.width()), (lane_y(0.0, order.len()) - TRACK_GAP).max(lanes_r.height()));

    let mut lanes_ui = ui.new_child(UiBuilder::new().max_rect(lanes_r));
    let scrolled = ScrollArea::both().id_salt("suite-tl-scroll").auto_shrink(false).show(&mut lanes_ui, |ui| {
        let (canvas, _) = ui.allocate_exact_size(canvas_size, Sense::hover());
        ui.painter().rect_filled(canvas, 0.0, SUNK);
        let bg = ui.interact(canvas, ui.scope_id().with("tl-bg"), Sense::click_and_drag());
        for lane in 0..order.len() {
            let y = lane_y(canvas.top(), lane);
            ui.painter().rect_filled(Rect::from_min_size(pos2(canvas.left(), y), vec2(canvas.width(), TRACK_H)), 2.0, Color32::from_rgb(24, 24, 26));
        }
        lane_clips(ui, canvas, &order, zoom, s);
        (canvas, bg)
    });
    fade_scroll(lanes_ui.painter(), &scrolled, PANEL);
    let (canvas, bg) = scrolled.inner;
    track_heads(ui, heads_r, lane_y(lanes_r.top(), 0) - scrolled.state.clamped_offset().y, &order, s);

    let p = ui.painter().with_clip_rect(ruler_r);
    p.rect_filled(ruler_r, 0.0, INSET);
    let step_secs = if zoom >= 100.0 { 1.0 } else if zoom >= 45.0 { 2.0 } else { 5.0 };
    let first = ((ruler_r.left() - canvas.left()) / zoom / step_secs).floor().max(0.0) * step_secs;
    let mut sec = first;
    while canvas.left() + sec * zoom <= ruler_r.right() {
        let x = canvas.left() + sec * zoom;
        p.vline(x, (ruler_r.bottom() - 6.0)..=ruler_r.bottom(), Stroke::new(1.0, LINE));
        p.text(pos2(x + 3.0, ruler_r.center().y - 1.0), Align2::LEFT_CENTER, mmss(sec as u32), f(10.5), DIM);
        sec += step_secs;
    }
    for marker in &s.suite.project().doc.markers {
        let x = canvas.left() + secs(*marker) * zoom;
        p.add(Shape::convex_polygon(vec![pos2(x - 5.0, ruler_r.top() + 2.0), pos2(x + 5.0, ruler_r.top() + 2.0), pos2(x, ruler_r.top() + 9.0)], LIT, Stroke::NONE));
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
        s.suite.add_text_clip();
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

    let px = canvas.left() + secs(s.suite.project().playhead) * zoom;
    let p = ui.painter().with_clip_rect(ruler_r.union(lanes_r));
    p.vline(px, ruler_r.top()..=lanes_r.bottom(), Stroke::new(1.5, LIT));
    p.rect_filled(Rect::from_center_size(pos2(px, ruler_r.bottom() - 3.0), vec2(14.0, 14.0)), 3.0, LIT);

    drop_asset(ui, lanes_r, canvas, &order, zoom, s);
}

fn drop_asset(ui: &Ui, lanes_r: Rect, canvas: Rect, order: &[TrackRef], zoom: f32, s: &mut State) {
    let Some(asset_id) = s.suite.dragging_asset else { return };
    let Some(pos) = ui.input(|i| i.pointer.hover_pos()).filter(|pos| lanes_r.contains(*pos)) else { return };
    let Some(kind) = s.suite.project().doc.media.iter().find(|m| m.id == asset_id).map(|m| if m.kind == MediaKind::Audio { TrackKind::Audio } else { TrackKind::Video }) else { return };
    let lane = lane_at(canvas.top(), pos.y).and_then(|i| order.get(i).copied()).filter(|lane| lane.kind == kind);
    let highlight = match lane.and_then(|lane| order.iter().position(|l| *l == lane)) {
        Some(i) => Rect::from_min_size(pos2(lanes_r.left(), lane_y(canvas.top(), i)), vec2(lanes_r.width(), TRACK_H)).intersect(lanes_r),
        None => lanes_r,
    };
    ui.painter().rect_stroke(highlight, R, Stroke::new(1.5, LIT), StrokeKind::Inside);
    if ui.input(|i| i.pointer.primary_down()) {
        return;
    }
    let mut at = ticks(((pos.x - canvas.left()) / zoom).max(0.0) as f64);
    if s.suite.snapping {
        let mut targets = s.suite.project().doc.edges(&[]);
        targets.push(s.suite.project().playhead);
        at = snap_near(at, &targets, ticks((SNAP_PX / zoom) as f64)).unwrap_or(at);
    }
    s.suite.add_asset(asset_id, lane.map_or(0, |lane| lane.index), Some(at));
    s.suite.dragging_asset = None;
}

fn track_heads(ui: &mut Ui, r: Rect, top: f32, order: &[TrackRef], s: &mut State) {
    let mut heads = ui.new_child(UiBuilder::new().max_rect(r));
    heads.set_clip_rect(r.intersect(ui.clip_rect()));
    let mut changed = false;
    let mut remove = None;
    for (i, lane) in order.iter().enumerate() {
        let head = Rect::from_min_size(pos2(r.left(), lane_y(top, i)), vec2(r.width(), TRACK_H));
        if !head.intersects(r) {
            continue;
        }
        card(&heads, head, INSET);
        let p = heads.painter();
        let doc = &s.suite.project().doc;
        let (hidden, muted, empty) = match lane.kind {
            TrackKind::Video => (Some(doc.video[lane.index].hidden), Some(doc.video[lane.index].muted), doc.video[lane.index].clips.is_empty()),
            TrackKind::Audio => (None, Some(doc.audio[lane.index].muted), doc.audio[lane.index].clips.is_empty()),
            TrackKind::Text => (Some(doc.text[lane.index].hidden), None, doc.text[lane.index].clips.is_empty()),
        };
        let removable = empty && *lane != TrackRef::MAIN && doc.tracks(lane.kind) > 1;
        p.text(head.left_center() + vec2(10.0, if *lane == TrackRef::MAIN { -7.0 } else { 0.0 }), Align2::LEFT_CENTER, lane.name(), sb(11.5), TEXT);
        if *lane == TrackRef::MAIN {
            p.text(head.left_center() + vec2(10.0, 8.0), Align2::LEFT_CENTER, "Main", f(10.0), DIM);
        }
        let icons_left = head.right() - 2.0 - 24.0 * (1 + muted.is_some() as usize + hidden.is_some() as usize) as f32;
        let mut x = head.right() - 2.0;
        let mut slot = |glyph: &str, salt: &str| {
            x -= 24.0;
            icon_button(&heads, Rect::from_min_size(pos2(x, head.top() + 5.0), vec2(24.0, TRACK_H - 10.0)), (salt, lane.kind, lane.index), glyph).clicked()
        };
        let proj = s.suite.project_mut();
        if let Some(muted) = muted
            && slot(if muted { ico::MUTED } else { ico::SOUND }, "tl-mute")
        {
            match lane.kind {
                TrackKind::Video => proj.doc.video[lane.index].muted ^= true,
                _ => proj.doc.audio[lane.index].muted ^= true,
            }
            changed = true;
        }
        if let Some(hidden) = hidden
            && slot(if hidden { ico::HIDDEN } else { ico::EYE }, "tl-hide")
        {
            match lane.kind {
                TrackKind::Video => proj.doc.video[lane.index].hidden ^= true,
                _ => proj.doc.text[lane.index].hidden ^= true,
            }
            changed = true;
        }
        if removable && heads.rect_contains_pointer(head) && slot(ico::CLOSE, "tl-remove") {
            remove = Some(*lane);
        }
        let level = Rect::from_min_max(pos2(head.left() + 34.0, head.center().y - 7.0), pos2(icons_left - 4.0, head.center().y + 7.0));
        if lane.kind == TrackKind::Audio
            && level.width() > 12.0
            && let Some(volume) = slider(&heads, level, ("tl-volume", lane.index), proj.doc.audio[lane.index].volume, 0.0, 2.0)
        {
            proj.doc.audio[lane.index].volume = volume;
            changed = true;
        }
    }
    if let Some(lane) = remove {
        s.suite.remove_track(lane);
    }
    if changed {
        s.suite.mark_dirty();
    }
}

fn lane_clips(ui: &Ui, canvas: Rect, order: &[TrackRef], zoom: f32, s: &mut State) {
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
        let y = lane_y(canvas.top(), i);
        if y > visible.bottom() || y + TRACK_H < visible.top() {
            if held.is_empty() {
                continue;
            }
        }
        for view in clip_views(&suite.project().doc, *lane, &suite.missing, &suite.waveforms, |span, id| (span.end() >= lo && span.start <= hi) || held.contains(&id)) {
            let rect = clip_rect(canvas.left(), y, TRACK_H, zoom, view.span.start, view.span.len);
            let thumb = match &view.shell {
                Shell::Case(path) => suite.thumbs.get(path),
                _ => None,
            };
            let hit = clip_ui(ui, rect, ("clip", view.sel.id()), &view.shell, thumb, view.fill, suite.project().is_selected(view.sel), view.missing, &view.label);
            if dropping && pointer.is_some_and(|p| rect.contains(p)) {
                dropped = Some(view.sel);
            }
            if let Some((peaks, from)) = &view.wave {
                let shown = cassette_label(rect).shrink2(vec2(2.0, 0.0)).intersect(ui.clip_rect());
                let shown = Rect::from_min_max(pos2(shown.left(), shown.top() + 14.0), shown.max);
                let painter = ui.painter().with_clip_rect(shown);
                let half = shown.height() / 2.0;
                let mut x = shown.left().floor();
                while x < shown.right() {
                    let at = |x: f32| ((secs(*from) + (x - rect.left()) / zoom) * 100.0).max(0.0) as usize;
                    let (first, last) = (at(x), at(x + 2.0).max(at(x) + 1));
                    let loud = peaks.get(first..last.min(peaks.len())).map_or(0.0, |part| part.iter().copied().fold(0.0, f32::max));
                    painter.vline(x, (shown.center().y - loud.min(1.0) * half)..=(shown.center().y + loud.min(1.0) * half), Stroke::new(1.0, Color32::from_rgb(92, 90, 84)));
                    x += 2.0;
                }
            }
            for beat in &view.beats {
                let x = canvas.left() + secs(*beat) * zoom;
                ui.painter().vline(x, (rect.top() + 2.0)..=(rect.top() + 9.0), Stroke::new(1.5, LIT));
            }
            for key in &view.keys {
                let at = pos2(canvas.left() + secs(*key) * zoom, rect.bottom() - 7.0);
                ui.painter().add(Shape::convex_polygon(vec![at - vec2(0.0, 4.0), at + vec2(4.0, 0.0), at + vec2(0.0, 4.0), at - vec2(4.0, 0.0)], LIT, Stroke::NONE));
            }
            if view.joined {
                let at = rect.left_center();
                for side in [-1.0, 1.0] {
                    ui.painter().add(Shape::convex_polygon(vec![at + vec2(side * 7.0, -7.0), at, at + vec2(side * 7.0, 7.0)], LIT, Stroke::NONE));
                }
            }
            if hit.clicked {
                clicked = Some(view.sel);
                cut_at = pointer.filter(|_| tool == EditTool::Blade).map(|p| (view.sel, ticks(((p.x - canvas.left()) / zoom).max(0.0) as f64)));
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
            s.toast = Some(("Cut where you clicked".to_owned(), s.t, false));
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
            s.toast = Some((why.to_owned(), s.t, true));
        }
        suite.mark_dirty();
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
        drag_clips(ui, canvas, order, zoom, suite, &drag);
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

fn drag_clips(ui: &Ui, canvas: Rect, order: &[TrackRef], zoom: f32, suite: &mut SuiteState, drag: &Drag) {
    let delta = drag_delta(ui, zoom);
    let snapping = suite.snapping;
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
    let mut targets = doc.edges(&ids);
    targets.push(playhead);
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
                && let Some(lane) = ui.input(|i| i.pointer.interact_pos()).and_then(|pos| lane_at(canvas.top(), pos.y)).and_then(|i| order.get(i))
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

const PAPER: Color32 = Color32::from_rgb(236, 234, 228);
const PAPER_INK: Color32 = Color32::from_rgb(26, 26, 26);

fn reel(p: &Painter, c: Pos2, r: f32) {
    p.circle_filled(c, r, Color32::from_rgb(232, 230, 224));
    p.circle_stroke(c, r, Stroke::new((r * 0.45).max(2.0), Color32::from_rgb(43, 36, 32)));
    p.circle_filled(c, r * 0.28, Color32::from_rgb(43, 36, 32));
}

fn cassette_label(r: Rect) -> Rect {
    Rect::from_min_max(r.min + vec2(6.0, 5.0), r.max - vec2(6.0, 9.0))
}

/// Draws a clip's shell: its look follows what the clip is, simpler as it gets short.
fn draw_shell(ui: &Ui, r: Rect, shell: &Shell, thumb: Option<&TextureHandle>, fill: Color32, label: &str) {
    let p = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
    let wide = r.width() >= 46.0;
    match shell {
        Shell::Tape => {
            p.rect_filled(r, 6.0, Color32::from_rgb(28, 28, 30));
            if wide {
                let strip = Rect::from_min_max(r.min + vec2(6.0, 5.0), pos2(r.right() - 6.0, r.top() + 21.0));
                p.rect_filled(strip, 2.0, PAPER);
                p.text(strip.left_center() + vec2(6.0, 0.0), Align2::LEFT_CENTER, elide(ui, label, sb(11.0), strip.width() - 10.0), sb(11.0), PAPER_INK);
            }
            let window = Rect::from_min_max(pos2(r.left() + r.width() * 0.24, r.bottom() - 24.0), pos2(r.right() - r.width() * 0.24, r.bottom() - 7.0));
            if window.width() >= 44.0 {
                p.rect_filled(window, 4.0, Color32::from_rgb(8, 8, 9));
                p.line_segment([window.left_center() + vec2(14.0, 0.0), window.right_center() - vec2(14.0, 0.0)], Stroke::new(4.0, Color32::from_rgb(30, 23, 18)));
                reel(&p, window.left_center() + vec2(10.0, 0.0), 6.0);
                reel(&p, window.right_center() - vec2(10.0, 0.0), 6.0);
            } else {
                reel(&p, pos2(r.center().x, r.bottom() - 15.0), 6.0);
            }
        }
        Shell::Cassette => {
            p.rect_filled(r, 5.0, if fill == Color32::from_rgb(44, 44, 44) { Color32::from_rgb(40, 40, 42) } else { Color32::from_rgb(54, 54, 58) });
            let paper = cassette_label(r);
            if paper.width() > 10.0 {
                p.rect_filled(paper, 3.0, Color32::from_rgb(217, 214, 204));
                if wide {
                    p.text(paper.left_top() + vec2(6.0, 7.0), Align2::LEFT_CENTER, elide(ui, label, sb(10.5), paper.width() - 12.0), sb(10.5), PAPER_INK);
                }
                let window_w = (paper.width() - 24.0).min(72.0);
                if window_w >= 30.0 {
                    let window = Rect::from_center_size(pos2(paper.center().x, paper.top() + paper.height() * 0.62), vec2(window_w, 14.0));
                    p.rect_filled(window, 7.0, Color32::from_rgb(20, 20, 22));
                    reel(&p, window.left_center() + vec2(9.0, 0.0), 4.5);
                    reel(&p, window.right_center() - vec2(9.0, 0.0), 4.5);
                }
            }
        }
        Shell::Case(_) => {
            p.rect_filled(r, 4.0, Color32::from_rgb(18, 18, 20));
            let mut y = r.top() + 3.0;
            while y < r.bottom() - 2.0 {
                p.hline((r.left() + 2.0)..=(r.left() + 8.0), y, Stroke::new(1.0, Color32::from_rgb(44, 44, 48)));
                y += 3.0;
            }
            let cover = Rect::from_min_max(pos2(r.left() + 11.0, r.top() + 3.0), r.max - vec2(3.0, 3.0));
            match thumb {
                Some(texture) if cover.width() > 4.0 => {
                    let size = texture.size_vec2();
                    let scale = (cover.width() / size.x).max(cover.height() / size.y);
                    let uv = Rect::from_center_size(pos2(0.5, 0.5), vec2(cover.width() / (size.x * scale), cover.height() / (size.y * scale)));
                    p.add(epaint::RectShape::filled(cover, 2.0, Color32::WHITE).with_texture(texture.id(), uv));
                }
                _ => drop(p.rect_filled(cover, 2.0, Color32::from_rgb(52, 64, 82))),
            }
            if wide {
                let text = elide(ui, label, sb(11.0), cover.width() - 16.0);
                let plate = Rect::from_min_size(pos2(cover.left() + 4.0, cover.bottom() - 20.0), vec2(text_w(ui, &text, sb(11.0)) + 10.0, 16.0));
                p.rect_filled(plate, 3.0, Color32::from_black_alpha(170));
                p.text(plate.left_center() + vec2(5.0, 0.0), Align2::LEFT_CENTER, text, sb(11.0), TEXT);
            }
        }
        Shell::Sticker => {
            p.rect_filled(r, 3.0, Color32::from_rgb(241, 239, 232));
            let words = label.strip_prefix("T: ").unwrap_or(label);
            p.text(r.left_center() + vec2(10.0, 0.0), Align2::LEFT_CENTER, elide(ui, words, sb(12.5), r.width() - 24.0), sb(12.5), PAPER_INK);
            let corner = r.right_bottom();
            p.add(Shape::convex_polygon(vec![corner - vec2(11.0, 0.0), corner, corner - vec2(0.0, 11.0)], Color32::from_rgb(24, 24, 26), Stroke::NONE));
            p.add(Shape::convex_polygon(vec![corner - vec2(11.0, 0.0), corner - vec2(0.0, 11.0), corner - vec2(11.0, 11.0)], Color32::from_rgb(214, 211, 200), Stroke::NONE));
        }
        Shell::Nest => {
            p.rect_filled(r, 4.0, fill);
            p.text(r.left_center() + vec2(8.0, 0.0), Align2::LEFT_CENTER, elide(ui, label, sb(11.5), (r.width() - 14.0).max(10.0)), sb(11.5), TEXT);
        }
    }
}

fn clip_ui(ui: &Ui, rect: Rect, salt: (&str, u64), shell: &Shell, thumb: Option<&TextureHandle>, fill: Color32, selected: bool, missing: bool, label: &str) -> ClipUi {
    let shown_label = if missing { format!("Missing · {label}") } else { label.to_owned() };
    draw_shell(ui, rect, shell, thumb, fill, &shown_label);
    if missing || selected {
        let edge = if missing { ACCENT } else { LIT };
        ui.painter().rect_stroke(rect.expand(1.0), 6.0, Stroke::new(1.5, edge), StrokeKind::Outside);
    }
    let hw = (rect.width() * 0.25).clamp(4.0, 10.0);
    let body = ui.interact(Rect::from_min_max(pos2(rect.left() + hw, rect.top()), pos2(rect.right() - hw, rect.bottom())), ui.scope_id().with((salt, "body")), Sense::click_and_drag());
    let left = ui.interact(Rect::from_min_size(rect.min, vec2(hw, rect.height())), ui.scope_id().with((salt, "left")), Sense::click_and_drag());
    let right = ui.interact(Rect::from_min_size(pos2(rect.right() - hw, rect.top()), vec2(hw, rect.height())), ui.scope_id().with((salt, "right")), Sense::click_and_drag());
    body.widget_info(|| WidgetInfo::labeled(Role::Button, true, label));
    let body = body.on_hover_text("Drag to move it. Alt: slip its source. Ctrl+Alt: slide it between its neighbours. Alt on an edge: roll the cut.");
    left.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("{label} start")));
    right.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("{label} end")));
    let all = [(&body, Edge::Body), (&left, Edge::Left), (&right, Edge::Right)];
    if left.hovered() || left.dragged() || right.hovered() || right.dragged() {
        ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
    }
    if all.iter().any(|(r, _)| r.hovered()) && !selected {
        ui.painter().rect_stroke(rect.expand(1.0), 6.0, Stroke::new(1.0, BORDER_HOT), StrokeKind::Outside);
    }
    ClipUi { clicked: all.iter().any(|(r, _)| r.clicked()), opened: body.double_clicked(), began: all.iter().find(|(r, _)| r.drag_started()).map(|(_, edge)| *edge), body: body.clone() }
}

fn drag_delta(ui: &Ui, zoom: f32) -> Ticks {
    let moved = ui.input(|i| Some(i.pointer.interact_pos()?.x - i.pointer.press_origin()?.x)).unwrap_or(0.0);
    ticks((moved / zoom) as f64)
}

fn clip_rect(origin_x: f32, y: f32, h: f32, zoom: f32, start: Ticks, len: Ticks) -> Rect {
    Rect::from_min_size(pos2(origin_x + secs(start) * zoom, y + 2.0), vec2((secs(len) * zoom).max(16.0), h - 4.0))
}

/// Export modal matching every option from the user's reference export panel.
fn export_modal(ui: &mut Ui, full: Rect, s: &mut State) {
    Area::new(ui.scope_id().with("suite-export-modal")).order(Order::Foreground).fixed_pos(full.min).show(ui.ctx(), |ui| {
        ui.painter().rect_filled(full, 0.0, Color32::from_black_alpha(170));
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
                const TARGETS: [(&str, Option<f32>); 4] = [("As mixed", None), ("-14 LUFS · YouTube, Spotify", Some(-14.0)), ("-16 LUFS · podcasts, Apple", Some(-16.0)), ("-23 LUFS · broadcast, EBU R128", Some(-23.0))];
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
