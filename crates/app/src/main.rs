#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
use eframe::egui::*;
use std::{
    path::PathBuf,
    sync::{atomic::Ordering::Relaxed, mpsc::Receiver},
    time::Duration,
};

mod doc;
mod host;
mod interchange;
mod keys;
mod kit;
mod media;
mod shell;
mod state;
mod suite;
mod suite_state;
mod updater;
mod win;

use state::{Action, State};

const DESIGN: Vec2 = vec2(1600.0, 1000.0);
const MARGIN: Vec2 = vec2(20.0, 16.0);
const OFF_EVERY_DISPLAY: Pos2 = pos2(-32000.0, -32000.0);

fn draw(root: &mut Ui, state: &mut State) {
    let full = root.ctx().content_rect();
    let ui = &mut root.new_child(UiBuilder::new().max_rect(full));
    ui.set_clip_rect(full);
    ui.painter().rect_filled(full, 0.0, kit::BG);
    state.t = ui.input(|i| i.time);
    suite::show(ui, Rect::from_min_max(full.min + MARGIN, full.max - MARGIN), state);
    updater::show_modal(ui, full, state);

    let Some((text, since, bad)) = state.toast.as_ref().filter(|_| state.page != state::Page::Studio) else { return };
    if state.t - since > if *bad { 7.0 } else { 3.0 } {
        return;
    }
    let text = kit::elide(ui, text, kit::sb(13.5), full.width() - 200.0);
    let r = Rect::from_center_size(pos2(full.center().x, full.top() + 84.0), vec2(kit::text_w(ui, &text, kit::sb(13.5)) + 52.0, 38.0));
    kit::card(ui, r, kit::RAISED);
    ui.painter().circle_filled(r.left_center() + vec2(18.0, 0.0), 4.0, if *bad { kit::ACCENT } else { kit::TEXT });
    ui.painter().text(r.left_center() + vec2(32.0, -1.0), Align2::LEFT_CENTER, text, kit::sb(13.5), kit::TEXT);
}

struct App {
    state: State,
    worker: suite::SuiteWorker,
    updater: updater::UpdateWorker,
    host: Receiver<host::HostMsg>,
    settings_file: PathBuf,
    started_hidden: bool,
    hide_again: u8,
    occluded: bool,
    occluded_checked: f64,
    saved_at: f64,
    last_open: Vec<Option<PathBuf>>,
}

impl App {
    fn new(ctx: &Context, hidden: bool, paths: Vec<PathBuf>) -> Self {
        kit::install(ctx);
        let settings_file = win::settings_file();
        let state = State::load(&settings_file, win::downloads(), win::projects_folder());
        let (wake_suite, wake_updater) = (ctx.clone(), ctx.clone());
        let worker = suite::worker(move || wake_suite.request_repaint());
        let updater = updater::start(move || wake_updater.request_repaint());
        let host = host::start(ctx.clone());
        let mut app = Self { state, worker, updater, host, settings_file, started_hidden: hidden, hide_again: if hidden { 2 } else { 0 }, occluded: false, occluded_checked: -1.0, saved_at: 0.0, last_open: Vec::new() };
        for path in app.state.suite.projects.iter().flat_map(|p| p.doc.media.iter().map(|m| m.path.clone())).collect::<Vec<_>>() {
            let _ = app.worker.tx.send(suite::SuiteAsk::LoadAsset(path));
        }
        if !paths.is_empty() && app.state.suite.project().file.is_some() {
            let taken: Vec<String> = suite_state::saved_projects(&app.state.projects_folder).into_iter().map(|p| p.name).collect();
            app.state.suite.new_project(&taken);
        }
        app.add_media(paths);
        app
    }

    fn add_media(&mut self, paths: Vec<PathBuf>) {
        let count = paths.len();
        for path in paths {
            self.state.suite.add_media(path.clone(), None, (1920, 1080), 30.0, true);
            let _ = self.worker.tx.send(suite::SuiteAsk::LoadAsset(path));
        }
        if count > 0 {
            self.state.say(format!("Added {count} {} to Media", if count == 1 { "file" } else { "files" }), false);
        }
    }

    fn bring_up(&self, ctx: &Context) {
        if self.started_hidden {
            return;
        }
        let _ = self.updater.tx.send(updater::UpdateAsk::Check { manual: false });
        ctx.send_viewport_cmd(ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(ViewportCommand::Focus);
    }

    fn hear_host(&mut self, ctx: &Context) {
        while let Ok(said) = self.host.try_recv() {
            match said {
                host::HostMsg::Paths(paths) => {
                    self.add_media(paths);
                    self.bring_up(ctx);
                }
                host::HostMsg::Show => self.bring_up(ctx),
                host::HostMsg::Quit => ctx.send_viewport_cmd(ViewportCommand::Close),
            }
        }
        if updater::take(&self.updater, &mut self.state) {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    }

    fn frame(&mut self, ui: &mut Ui) {
        if self.hide_again > 0 {
            self.hide_again -= 1;
            ui.ctx().send_viewport_cmd(ViewportCommand::Visible(false));
        }
        let state = &mut self.state;
        suite::take(&mut self.worker, state, ui.ctx());
        let focused = ui.ctx().input(|i| i.viewport().focused.unwrap_or(true));
        if focused {
            self.occluded = false;
        } else if state.t - self.occluded_checked > 0.25 {
            self.occluded_checked = state.t;
            self.occluded = win::window_occluded();
        }

        let ctx = ui.ctx().clone();
        let zoom = ctx.zoom_factor();
        let wanted = zoom_for(ctx.content_rect().size() * zoom);
        if (wanted - zoom).abs() > 0.005 {
            ctx.set_zoom_factor(wanted);
        }

        if ui.input(|i| i.pointer.any_pressed()) {
            state.suite.settle(false);
        }
        draw(ui, state);
        let held = ui.input(|i| i.pointer.any_down());
        state.suite.settle(held || ui.ctx().egui_wants_keyboard_input());
        if !held && state.t - self.saved_at > 1.0 {
            self.saved_at = state.t;
            self.save();
        }

        for action in std::mem::take(&mut self.state.actions) {
            match action {
                Action::ImportMedia => self.add_media(win::pick_media_files()),
                Action::OpenPhoto => {
                    if let Some(photo) = win::pick_photo() {
                        self.state.suite.new_photo_project(photo.clone(), (1920, 1080));
                        self.state.page = state::Page::Focus;
                        let _ = self.worker.tx.send(suite::SuiteAsk::LoadAsset(photo));
                    }
                }
                Action::AddFiles(paths) => self.add_media(paths),
                Action::LoadMedia(path) => {
                    let _ = self.worker.tx.send(suite::SuiteAsk::LoadAsset(path));
                }
                Action::Relink(asset_id) => {
                    if let Some(to) = win::pick_media_files().into_iter().next() {
                        for path in self.state.suite.relink(asset_id, to) {
                            let _ = self.worker.tx.send(suite::SuiteAsk::LoadAsset(path));
                        }
                    }
                }
                Action::HandOver(otio) => {
                    let proj = self.state.suite.project();
                    let stem = if proj.export.name.trim().is_empty() { proj.name.clone() } else { proj.export.name.trim().to_owned() };
                    let file = suite_state::free_path(&proj.export.folder.join(format!("{stem}.{}", if otio { "otio" } else { "edl" })));
                    let text = if otio { interchange::otio(&proj.doc, &proj.name) } else { interchange::edl(&proj.doc, &proj.name) };
                    let written = std::fs::create_dir_all(&proj.export.folder).and_then(|_| std::fs::write(&file, text));
                    match written {
                        Ok(()) => {
                            self.state.say(format!("Saved {}", file.file_name().unwrap_or_default().to_string_lossy()), false);
                            win::reveal(&file);
                        }
                        Err(why) => self.state.say(format!("Could not save {}: {why}", file.display()), true),
                    }
                }
                Action::GetCutoutModel => {
                    let model = suite_state::cutout_model_path();
                    if !model.is_file() {
                        let _ = self.worker.tx.send(suite::SuiteAsk::Fetch(model, kaleido_suite_media::cutout::MODEL.1.to_owned()));
                        self.state.say("Getting the background-removal model (25 MB) once…", false);
                    }
                }
                Action::AddGraphMedia(clip) => {
                    if let Some(path) = win::pick_media_files().into_iter().next()
                        && let Some(graph) = self.state.suite.project_mut().doc.video_clip_mut(clip).and_then(|c| c.graph.as_mut())
                    {
                        let id = graph.next_id();
                        graph.nodes.push(kaleido_suite_media::composite::GraphNode { id, kind: kaleido_suite_media::composite::NodeKind::Media { path }, inputs: Vec::new(), pos: [20.0, 120.0] });
                        self.state.suite.mark_dirty();
                    }
                }
                Action::MakeCaptions(clip) => {
                    let models = win::projects_folder().with_file_name("Models");
                    let first = !models.join(kaleido_suite_media::whisper::MODEL.0).is_file();
                    let timeline = match clip {
                        Some(sel) => self.state.suite.project().spec_of_clip(sel, false),
                        None => self.state.suite.to_timeline_spec(),
                    };
                    self.state.suite.captioning = true;
                    let _ = self.worker.tx.send(suite::SuiteAsk::Captions(timeline, models));
                    self.state.say(if first { "Getting the speech model (142 MB) once, then listening…" } else { "Listening for speech…" }, false);
                }
                Action::MakeProxies => {
                    let folder = win::projects_folder().with_file_name("Proxies");
                    let _ = std::fs::create_dir_all(&folder);
                    let codecs = self.state.codecs.clone();
                    let jobs = self.state.suite.queue_proxies(&folder, &codecs);
                    let count = jobs.len();
                    for (job, timeline, config) in jobs {
                        let cancel = self.state.suite.jobs.iter().find(|j| j.id == job).map(|j| j.cancel.clone()).unwrap_or_default();
                        let _ = self.worker.tx.send(suite::SuiteAsk::Export { job, timeline, config, at_secs: 0.0, cancel });
                    }
                    if count == 0 {
                        self.state.say("Every video has a proxy", false);
                    } else {
                        self.state.say(format!("Making {count} {}: see Exports", if count == 1 { "proxy" } else { "proxies" }), false);
                    }
                }
                Action::MeasureLoudness => {
                    let _ = self.worker.audio_tx.send(suite::AudioAsk::Measure(self.state.suite.to_timeline_spec()));
                }
                Action::NormalizeClip(sel) => {
                    let _ = self.worker.audio_tx.send(suite::AudioAsk::Measure(self.state.suite.normalize_clip(sel)));
                    self.state.say("Measuring the clip…", false);
                }
                Action::FindBeats(path) => {
                    self.state.suite.finding_beats = Some(path.clone());
                    let _ = self.worker.audio_tx.send(suite::AudioAsk::FindBeats(path));
                }
                Action::Filmstrip(path) => {
                    if let Some(asset) = self.state.suite.project().doc.media.iter().find(|m| m.path == path) {
                        let decode_from = asset.proxy.clone().filter(|proxy| proxy.is_file()).unwrap_or_else(|| path.clone());
                        let _ = self.worker.strip_tx.send(suite::StripAsk { len_secs: doc::secs(asset.duration), decode_from, path });
                    }
                }
                Action::AddFilter(ask) => {
                    let _ = self.worker.tx.send(suite::SuiteAsk::LoadFilter(ask));
                    self.state.say("Loading the effect…", false);
                }
                Action::OpenEditor(place, index) => {
                    if let Err(why) = self.state.suite.open_editor(place, index) {
                        self.state.say(why, true);
                    }
                }
                Action::AddPlugin(path, place) => {
                    let _ = self.worker.tx.send(suite::SuiteAsk::LoadPlugin(path, place));
                    self.state.say("Loading the plugin…", false);
                }
                Action::MeasureFootage(clip) => match self.state.suite.footage_request(clip) {
                    Some((file, start, end, fps)) => {
                        let _ = self.worker.tx.send(suite::SuiteAsk::MeasureFootage { clip, file, start, end, fps });
                        self.state.say("Measuring the clip's motion and light…", false);
                    }
                    None => self.state.say("Only a video clip's motion can be measured", true),
                },
                Action::TrackWindow(clip, node) => match self.state.suite.track_request(clip, node) {
                    Some(ask) => {
                        let _ = self.worker.tx.send(suite::SuiteAsk::TrackWindow(ask));
                        self.state.say("Tracking the window…", false);
                    }
                    None => self.state.say("Only a window on a video clip can be tracked", true),
                },
                Action::PickLut(clip) => {
                    if let Some(table) = win::pick_lut() {
                        match kaleido_suite_media::fx::Lut::read(&table) {
                            Ok(_) => {
                                if let Some(video) = self.state.suite.project_mut().doc.video_clip_mut(clip) {
                                    video.lut = Some(table);
                                    video.lut_strength = 1.0;
                                }
                                self.state.suite.mark_dirty();
                            }
                            Err(why) => self.state.say(why, true),
                        }
                    }
                }
                Action::CheckUpdate => {
                    let _ = self.updater.tx.send(updater::UpdateAsk::Check { manual: true });
                }
                Action::PickExportFolder => {
                    let state = &mut self.state;
                    if let Some(folder) = win::pick_folder(&state.suite.project().export.folder) {
                        state.suite.project_mut().export.folder = folder.clone();
                        state.suite.default_export_folder = folder;
                        state.save(&self.settings_file);
                    }
                }
                Action::StartExport => {
                    let state = &mut self.state;
                    let src_size = state.suite.canvas_size();
                    let mut config = state.suite.project().export.to_config(&state.codecs, src_size);
                    let timeline = state.suite.to_timeline_spec();
                    let job = state.suite.queue_export(&mut config);
                    let cancel = state.suite.jobs.iter().find(|j| j.id == job).map(|j| j.cancel.clone()).unwrap_or_default();
                    let name = config.output_path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                    let _ = self.worker.tx.send(suite::SuiteAsk::Export { job, timeline, config, at_secs: doc::secs(state.suite.project().playhead), cancel });
                    state.suite.export_open = false;
                    state.say(format!("Exporting {name}: keep editing, it is in Exports"), false);
                }
                Action::CancelExport(job) => {
                    if let Some(job) = self.state.suite.jobs.iter().find(|j| j.id == job) {
                        job.cancel.store(true, Relaxed);
                    }
                }
                Action::ExportFrame => {
                    let suite = &self.state.suite;
                    let (width, height) = suite.project().export.resolved_size(suite.canvas_size());
                    let stem = suite.project().export.name.trim();
                    let stem = if stem.is_empty() { "Frame" } else { stem };
                    let output = suite_state::free_path(&suite.project().export.folder.join(format!("{stem}_frame.png")));
                    let _ = self.worker.tx.send(suite::SuiteAsk::ExportFrame { timeline: suite.to_timeline_spec(), at_secs: doc::secs(suite.project().playhead), width, height, output, jpeg: false });
                }
                Action::PlayAudio => {
                    let suite = &mut self.state.suite;
                    suite.playing_audio_fp = Some(suite.project().audio_fingerprint());
                    let _ = self.worker.audio_tx.send(suite::AudioAsk::Play { token: suite.play_gen, timeline: suite.to_timeline_spec(), start_secs: doc::secs(suite.project().playhead) });
                }
                Action::StopAudio => {
                    self.state.suite.playing_audio_fp = None;
                    let _ = self.worker.audio_tx.send(suite::AudioAsk::Pause);
                }
                Action::Open(path) => win::open(&path),
                Action::InstallUpdate(info) => {
                    let _ = self.updater.tx.send(updater::UpdateAsk::Install(info));
                }
            }
        }

        let wait = if self.occluded {
            Duration::from_millis(500)
        } else if self.state.suite.playing {
            Duration::from_millis(16)
        } else if focused {
            Duration::from_millis(33)
        } else {
            Duration::from_millis(250)
        };
        ui.ctx().request_repaint_after(wait);
    }
}

impl App {
    /// Cancels the exports still queued or running, and waits a little for the running
    /// one to stop, so it can delete what it began.
    fn stop_exports(&mut self) {
        let unfinished = |state: &State| state.suite.jobs.iter().filter(|j| !j.finished()).map(|j| j.id).collect::<Vec<_>>();
        for job in &self.state.suite.jobs {
            job.cancel.store(true, Relaxed);
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !unfinished(&self.state).is_empty() && std::time::Instant::now() < deadline {
            if let Ok(suite::SuiteFound::JobDone(id, _)) = self.worker.rx.recv_timeout(Duration::from_millis(100))
                && let Some(job) = self.state.suite.jobs.iter_mut().find(|j| j.id == id)
            {
                job.state = suite_state::JobState::Cancelled;
            }
        }
    }

    fn save(&mut self) {
        if self.state.save_projects() {
            self.state.save(&self.settings_file);
        }
        let open: Vec<_> = self.state.suite.projects.iter().map(|p| p.file.clone()).collect();
        if open != self.last_open {
            self.state.save(&self.settings_file);
            self.last_open = open;
        }
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        self.hear_host(ctx);
    }

    fn on_exit(&mut self) {
        self.state.suite.settle(false);
        self.save();
        self.state.save(&self.settings_file);
        self.stop_exports();
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        if ui.ctx().input(|i| i.viewport().close_requested()) && self.state.suite.jobs.iter().any(|j| !j.finished()) {
            ui.ctx().send_viewport_cmd(ViewportCommand::CancelClose);
            self.state.suite.jobs_open = true;
            self.state.say("Exports are still running: cancel them in Exports, or wait, then close", true);
        }
        self.frame(ui);
    }
}

fn main() -> eframe::Result {
    let hidden = std::env::args().any(|arg| arg == "--hidden");
    let paths: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).filter(|path| path.is_file()).collect();
    if host::hand_over_to_running(&paths) {
        return Ok(());
    }
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")).expect("the bundled icon is a valid PNG");
    let viewport = ViewportBuilder::default().with_inner_size(DESIGN).with_min_inner_size([960.0, 600.0]).with_icon(icon).with_visible(!hidden).with_drag_and_drop(true);
    let viewport = if hidden { viewport.with_position(OFF_EVERY_DISPLAY).with_taskbar(false) } else { viewport };
    eframe::run_native(concat!("Kaleido Suite v", env!("CARGO_PKG_VERSION")), eframe::NativeOptions { viewport, ..Default::default() }, Box::new(move |cc| Ok(Box::new(App::new(&cc.egui_ctx, hidden, paths)))))
}

fn zoom_for(window: Vec2) -> f32 {
    (window.x / DESIGN.x).min(window.y / DESIGN.y).clamp(0.5, 2.0)
}

#[cfg(test)]
mod shots {
    use super::*;
    use egui_kittest::kittest::Queryable;

    static GPU: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn one_zoom_fits_the_window() {
        assert_eq!(zoom_for(DESIGN), 1.0);
        assert!((zoom_for(vec2(960.0, 600.0)) - 0.6).abs() < 1e-4);
        for window in [vec2(960.0, 600.0), vec2(1280.0, 720.0), vec2(1920.0, 1080.0), vec2(2560.0, 1440.0), vec2(3440.0, 1440.0)] {
            let zoom = zoom_for(window);
            assert!(DESIGN.x * zoom <= window.x + 0.5 && DESIGN.y * zoom <= window.y + 0.5, "the design fits a {window:?} window");
        }
    }

    fn made_up_state() -> State {
        let mut state = State::new(PathBuf::from("D:\\Downloads"), PathBuf::from("D:\\Kaleido Suite\\Projects"));
        state.codecs = vec![kaleido_engine::Codec::H264, kaleido_engine::Codec::Hevc];
        let clip = state.suite.add_media(PathBuf::from("D:\\Videos\\Kaleido\\Starfall Clip.mp4"), Some(12.0), (1920, 1080), 60.0, true);
        let cover = state.suite.add_media(PathBuf::from("D:\\Videos\\Kaleido\\Cover.png"), Some(5.0), (1920, 1080), 0.0, false);
        let song = state.suite.add_media(PathBuf::from("D:\\Music\\Night Drive.mp3"), Some(9.0), (0, 0), 0.0, true);
        state.suite.add_asset_to_timeline(clip, Some(0));
        state.suite.add_asset_to_timeline(cover, None);
        state.suite.add_track(doc::TrackKind::Video);
        state.suite.add_asset(cover, 1, Some(doc::ticks(3.0)));
        state.suite.project_mut().set_playhead(doc::ticks(4.0));
        state.suite.add_text_clip(suite_state::TextPreset::Caption);
        let first = state.suite.project().doc.video[0].clips[0].id;
        state.suite.project_mut().select(doc::Selection::Video(first));
        state.suite.detach_audio();
        state.suite.add_asset(song, 1, Some(doc::ticks(2.0)));
        state.suite.project_mut().select(doc::Selection::Video(first));
        let main = &mut state.suite.project_mut().doc.video[0];
        main.clips[0].add_key(doc::ticks(2.0));
        main.clips[0].set_transform_at(doc::ticks(7.0), kaleido_suite_media::fx::Transform { scale: 1.4, ..Default::default() });
        main.clips[1].transition = Some(doc::Transition { kind: kaleido_suite_media::motion::TransitionKind::Dissolve, len: doc::SECOND });
        state.suite.missing.insert(PathBuf::from("D:\\Videos\\Kaleido\\Cover.png"));
        let beat: std::sync::Arc<[f32]> = (0..900).map(|i| ((i as f32 * 0.21).sin() * (i as f32 * 0.013).cos()).abs() * 0.9).collect();
        state.suite.waveforms.insert((PathBuf::from("D:\\Music\\Night Drive.mp3"), 0), beat);
        let voice: std::sync::Arc<[f32]> = (0..1200).map(|i| if i < 150 { 0.0 } else { 0.3 + 0.5 * ((i as f32 * 0.37).sin() * (i as f32 * 0.051).sin()).abs() }).collect();
        state.suite.waveforms.insert((PathBuf::from("D:\\Videos\\Kaleido\\Starfall Clip.mp4"), 0), voice);
        state.suite.project_mut().doc.video[0].clips[0].audio_linked = true;
        state.suite.project_mut().doc.audio[1].volume = 0.7;
        state.suite.project_mut().doc.media[2].beats = (0..18).map(|i| doc::ticks(i as f64 * 0.5)).collect();
        state
    }

    #[test]
    fn clips_are_moved_between_tracks_reordered_snapped_and_trimmed_with_the_pointer() {
        let mut state = State::new(PathBuf::from("D:\\Downloads"), PathBuf::from("D:\\Projects"));
        let one = state.suite.add_media(PathBuf::from("one.mp4"), Some(4.0), (1920, 1080), 30.0, true);
        let two = state.suite.add_media(PathBuf::from("two.mp4"), Some(2.0), (1920, 1080), 30.0, true);
        state.suite.add_asset_to_timeline(one, None);
        state.suite.add_asset_to_timeline(two, None);
        state.suite.add_track(doc::TrackKind::Video);
        let mut harness = egui_kittest::Harness::builder().with_size(DESIGN).build_ui_state(
            |ui, state: &mut State| {
                kit::install(ui.ctx());
                draw(ui, state);
                state.actions.clear();
            },
            state,
        );
        harness.run_steps(3);
        let drag = |harness: &mut egui_kittest::Harness<State>, label: &str, by: Vec2| {
            let from = harness.get_by_label(label).rect().center();
            harness.hover_at(from);
            harness.run_steps(1);
            harness.drag_at(from);
            harness.run_steps(1);
            for step in 1..=4 {
                harness.hover_at(from + by * step as f32 / 4.0);
                harness.run_steps(1);
            }
            harness.drop_at(from + by);
            harness.run_steps(3);
        };
        let s = doc::ticks;
        let spans = |state: &State, track: usize| state.suite.project().doc.video[track].clips.iter().map(|c| (c.asset_id, c.timeline_start, c.duration)).collect::<Vec<_>>();

        let past_two = harness.get_by_label("two.mp4").rect().center().x + 20.0 - harness.get_by_label("one.mp4").rect().center().x;
        drag(&mut harness, "one.mp4", vec2(past_two, 0.0));
        assert_eq!(spans(harness.state(), 0), [(two, 0, s(2.0)), (one, s(2.0), s(4.0))], "the main track reorders by the middle");

        drag(&mut harness, "two.mp4", vec2(60.0, -40.0));
        assert_eq!(spans(harness.state(), 1), [(two, s(1.0), s(2.0))], "up onto V2, a second later");
        assert_eq!(spans(harness.state(), 0), [(one, 0, s(4.0))], "the main track closes up");

        drag(&mut harness, "two.mp4", vec2(57.0, 0.0));
        assert_eq!(spans(harness.state(), 1), [(two, s(2.0), s(2.0))], "its end snaps to the end of one.mp4");

        drag(&mut harness, "one.mp4 end", vec2(-60.0, 0.0));
        assert_eq!(spans(harness.state(), 0), [(one, 0, s(3.0))]);
        assert!(harness.state().suite.project().can_undo());

        harness.get_by_label("one.mp4").click();
        harness.run_steps(2);
        harness.get_by_label("two.mp4").click_modifiers(Modifiers::CTRL);
        harness.run_steps(2);
        assert_eq!(harness.state().suite.project().selection.len(), 2);
        harness.key_press(Key::Delete);
        harness.run_steps(2);
        assert_eq!(harness.state().suite.project().doc.clip_count(), 0);
    }

    #[test]
    fn alt_and_a_drag_on_a_cut_rolls_it() {
        let mut state = State::new(PathBuf::from("D:\\Downloads"), PathBuf::from("D:\\Projects"));
        let one = state.suite.add_media(PathBuf::from("one.mp4"), Some(10.0), (1920, 1080), 30.0, true);
        let two = state.suite.add_media(PathBuf::from("two.mp4"), Some(10.0), (1920, 1080), 30.0, true);
        state.suite.add_asset_to_timeline(one, None);
        state.suite.add_asset_to_timeline(two, None);
        let s = doc::ticks;
        let main = &mut state.suite.project_mut().doc.video[0];
        main.clips[0].duration = s(4.0);
        (main.clips[1].source_start, main.clips[1].duration) = (s(2.0), s(4.0));
        main.pack();
        let mut harness = egui_kittest::Harness::builder().with_size(DESIGN).build_ui_state(
            |ui, state: &mut State| {
                kit::install(ui.ctx());
                draw(ui, state);
                state.actions.clear();
            },
            state,
        );
        harness.run_steps(3);
        let from = harness.get_by_label("one.mp4 end").rect().center();
        harness.event(Event::ModifiersChanged(Modifiers::ALT));
        harness.hover_at(from);
        harness.run_steps(1);
        harness.drag_at(from);
        harness.run_steps(1);
        for step in 1..=4 {
            harness.hover_at(from + vec2(15.0 * step as f32, 0.0));
            harness.run_steps(1);
        }
        harness.drop_at(from + vec2(60.0, 0.0));
        harness.run_steps(3);
        let clips = &harness.state().suite.project().doc.video[0].clips;
        assert_eq!(clips.iter().map(|c| (c.timeline_start, c.source_start, c.duration)).collect::<Vec<_>>(), [(0, 0, s(5.0)), (s(5.0), s(3.0), s(3.0))]);
    }

    #[test]
    fn a_rebound_shortcut_does_its_command_and_the_old_key_does_not() {
        let mut state = State::new(PathBuf::new(), PathBuf::new());
        let one = state.suite.add_media(PathBuf::from("one.mp4"), Some(4.0), (1920, 1080), 30.0, true);
        state.suite.add_asset_to_timeline(one, None);
        state.suite.project_mut().selection.clear();
        state.suite.project_mut().set_playhead(doc::ticks(2.0));
        state.keys.bind(keys::Command::Split, keys::Chord::parse("Ctrl+K").unwrap());
        let mut harness = egui_kittest::Harness::builder().with_size(DESIGN).build_ui_state(
            |ui, state: &mut State| {
                kit::install(ui.ctx());
                draw(ui, state);
                state.actions.clear();
            },
            state,
        );
        harness.run_steps(2);
        harness.key_press(Key::S);
        harness.run_steps(2);
        assert_eq!(harness.state().suite.project().doc.clip_count(), 1, "S no longer splits");
        harness.key_press_modifiers(Modifiers::CTRL, Key::K);
        harness.run_steps(2);
        assert_eq!(harness.state().suite.project().doc.clip_count(), 2);
    }

    #[test]
    fn shift_and_a_number_open_a_page_whose_clip_strip_picks_clips() {
        let mut state = State::new(PathBuf::new(), PathBuf::new());
        let one = state.suite.add_media(PathBuf::from("one.mp4"), Some(4.0), (1920, 1080), 30.0, true);
        let two = state.suite.add_media(PathBuf::from("two.mp4"), Some(3.0), (1920, 1080), 30.0, true);
        state.suite.add_asset_to_timeline(one, None);
        state.suite.add_asset_to_timeline(two, None);
        state.suite.project_mut().selection.clear();
        let second = state.suite.project().doc.video[0].clips[1].clone();
        let first = state.suite.project().doc.video[0].clips[0].id;
        state.suite.project_mut().doc.video_clip_mut(first).unwrap().grade.saturation = 0.4;
        state.suite.shown = Some((4, 2, vec![90; 32]));
        let mut harness = egui_kittest::Harness::builder().with_size(DESIGN).build_ui_state(
            |ui, state: &mut State| {
                kit::install(ui.ctx());
                draw(ui, state);
                state.actions.clear();
            },
            state,
        );
        harness.run_steps(2);
        harness.key_press_modifiers(Modifiers::SHIFT, Key::Num4);
        harness.run_steps(2);
        assert_eq!(harness.state().page, state::Page::Spectrum);
        harness.get_by_label("2  two.mp4").click();
        harness.run_steps(2);
        let proj = harness.state().suite.project();
        assert_eq!((proj.selected(), proj.playhead), (Some(doc::Selection::Video(second.id)), second.timeline_start), "the strip picks the clip and goes to it");

        harness.get_by_label("1  one.mp4").click();
        harness.run_steps(2);
        harness.get_by_label("Copy grade").click();
        harness.run_steps(2);
        harness.get_by_label("2  two.mp4").click();
        harness.run_steps(2);
        harness.get_by_label("Paste grade").click();
        harness.run_steps(2);
        assert_eq!(harness.state().suite.project().doc.video[0].clips[1].grade.saturation, 0.4, "the first clip's grade is pasted onto the second");
        harness.get_by_label("Still").click();
        harness.run_steps(2);
        assert_eq!(harness.state_mut().suite.project_mut().stills().len(), 1);
        assert_eq!(harness.state().suite.compare, suite_state::Compare::Still(0), "a new still is compared at once");
        harness.get_by_label("Still 1").click();
        harness.run_steps(2);
        assert_eq!(harness.state().suite.compare, suite_state::Compare::Off, "clicking the compared still stops comparing");
        let spec = harness.state().suite.project().to_timeline_spec();
        assert!(suite_state::ungraded(spec).video_clips.iter().all(|c| c.grade.saturation == 0.0));

        harness.key_press_modifiers(Modifiers::SHIFT, Key::Num5);
        harness.run_steps(2);
        harness.get_by_label("Sepia").click();
        harness.run_steps(2);
        let (from, to) = (harness.get_by_label("Blur").rect().center(), harness.get_by_label("one.mp4").rect().center());
        harness.hover_at(from);
        harness.run_steps(1);
        harness.drag_at(from);
        harness.run_steps(1);
        for step in 1..=4 {
            harness.hover_at(from + (to - from) * step as f32 / 4.0);
            harness.run_steps(1);
        }
        harness.drop_at(to);
        harness.run_steps(3);
        assert_eq!(harness.state().suite.project().doc.video[0].clips[0].effects.blur, 3.0, "Blur dragged onto the first clip blurs it");
        assert!(harness.state().suite.project().doc.video[0].clips[1].effects.sepia, "a click in the library gives the chosen clip the effect");
        harness.get_by_label("Keep the clip's effects").click();
        harness.run_steps(2);
        assert_eq!(harness.state().suite.presets.len(), 1);
        harness.state_mut().suite.project_mut().select(doc::Selection::Video(first));
        harness.run_steps(2);
        harness.get_by_label("Node board").click();
        harness.run_steps(2);
        harness.get_by_label("Composite this clip with nodes").click();
        harness.run_steps(2);
        assert!(harness.state().suite.project().doc.video[0].clips[0].graph.is_some(), "the board makes the clip's graph");
        harness.get_by_label("Timeline").click();
        harness.run_steps(2);
        assert!(!harness.state().suite.board_open);

        harness.key_press_modifiers(Modifiers::SHIFT, Key::Num6);
        harness.run_steps(2);
        let texture = harness.ctx.load_texture("test-preview", ColorImage::new([160, 90], vec![Color32::GRAY; 160 * 90]), TextureOptions::LINEAR);
        harness.state_mut().suite.preview = Some(texture);
        harness.state_mut().suite.mending = true;
        harness.run_steps(2);
        harness.get_by_label("Click a spot to mend it").click();
        harness.run_steps(2);
        let spots = harness.state().suite.project().doc.video[0].clips[0].correction.spots.clone();
        assert_eq!(spots.len(), 1, "a click in the viewer mends a spot there");
        assert!((spots[0].at[0] - 0.5).abs() < 0.05 && spots[0].heal);
        harness.key_press_modifiers(Modifiers::SHIFT, Key::Num3);
        harness.run_steps(2);
        assert_eq!(harness.state().page, state::Page::Studio);
        let before = harness.state().suite.project().doc.video[0].clips.len();
        harness.get_by_label("Blade tool").click();
        harness.run_steps(2);
        harness.get_by_label("two.mp4").click();
        harness.run_steps(2);
        assert_eq!(harness.state().suite.project().doc.video[0].clips.len(), before + 1, "the blade cuts the clip where it is clicked");
        harness.key_press(Key::V);
        harness.run_steps(2);
        assert_eq!(harness.state().suite.tool, suite_state::EditTool::Select);

        let three = harness.state_mut().suite.add_media(PathBuf::from("three.mp4"), Some(2.0), (1920, 1080), 30.0, true);
        harness.key_press_modifiers(Modifiers::SHIFT, Key::Num2);
        harness.run_steps(2);
        harness.get_by_label("Not used yet").click();
        harness.run_steps(2);
        harness.get_by_label("three.mp4").click();
        harness.run_steps(2);
        assert_eq!(harness.state().suite.media_chosen, [three]);
        harness.get_by_label("Send to FX").click();
        harness.run_steps(2);
        let proj = harness.state().suite.project();
        let placed = proj.doc.video_clips().find(|c| c.asset_id == three).map(|c| c.id).expect("sent onto the timeline");
        assert_eq!((harness.state().page, proj.selected()), (state::Page::Fx, Some(doc::Selection::Video(placed))), "Send to FX puts the file on the timeline, chooses it and opens FX");
        harness.get_by_label("three.mp4").click_secondary();
        harness.run_steps(2);
        harness.get_by_label("Open in Focus").click();
        harness.run_steps(2);
        assert_eq!(harness.state().page, state::Page::Focus, "a clip's right-click menu opens it in another page");
    }

    #[test]
    fn a_keyframe_is_added_and_removed_from_the_layer_tab() {
        let mut state = State::new(PathBuf::new(), PathBuf::new());
        let one = state.suite.add_media(PathBuf::from("one.mp4"), Some(4.0), (1920, 1080), 30.0, true);
        state.suite.add_asset_to_timeline(one, None);
        let clip = state.suite.project().doc.video[0].clips[0].id;
        state.suite.project_mut().select(doc::Selection::Video(clip));
        state.suite.project_mut().inspector_tab = suite_state::InspectorTab::Layer;
        let mut harness = egui_kittest::Harness::builder().with_size(DESIGN).build_ui_state(
            |ui, state: &mut State| {
                kit::install(ui.ctx());
                draw(ui, state);
                state.actions.clear();
            },
            state,
        );
        harness.run_steps(2);
        harness.get_by_label("Add keyframe").click();
        harness.run_steps(2);
        assert_eq!(harness.state().suite.project().doc.video[0].clips[0].keys.len(), 1);
        harness.get_by_label("Remove keyframe").click();
        harness.run_steps(2);
        assert!(harness.state().suite.project().doc.video[0].clips[0].keys.is_empty(), "removing the only keyframe leaves the clip without one, and the program running");
    }

    fn one_clip_chosen() -> egui_kittest::Harness<'static, State> {
        let mut state = State::new(PathBuf::new(), PathBuf::new());
        let one = state.suite.add_media(PathBuf::from("one.mp4"), Some(4.0), (1920, 1080), 30.0, true);
        state.suite.add_asset_to_timeline(one, None);
        let clip = state.suite.project().doc.video[0].clips[0].id;
        state.suite.project_mut().select(doc::Selection::Video(clip));
        egui_kittest::Harness::builder().with_size(DESIGN).build_ui_state(
            |ui, state: &mut State| {
                kit::install(ui.ctx());
                draw(ui, state);
                state.actions.clear();
            },
            state,
        )
    }

    #[test]
    fn find_a_control_filters_the_inspector() {
        let mut harness = one_clip_chosen();
        let asset = harness.state().suite.project().doc.media[0].id;
        harness.state_mut().suite.source = Some(suite_state::SourceView { asset, at: 0, mark_in: Some(0), mark_out: None });
        harness.run_steps(2);
        harness.get_by_label("Color section");
        harness.get_by_label("Find a control").click();
        harness.run_steps(1);
        harness.get_by_label("Find a control").type_text("fade");
        harness.run_steps(2);
        assert_eq!(harness.state().suite.inspector_find, "fade");
        harness.get_by_label("Transitions section");
        assert!(harness.query_by_label("Color section").is_none(), "a section without a fade is left out");
        harness.key_press(Key::Escape);
        harness.run_steps(2);
        assert!(harness.state().suite.inspector_find.is_empty(), "Esc empties the search");
        assert!(harness.state().suite.source.is_some(), "and leaves the Source monitor open");
        harness.get_by_label("Color section");
    }

    #[test]
    fn fx_keeps_its_clean_up_sliders_on_its_effects_tab() {
        let mut harness = one_clip_chosen();
        harness.state_mut().page = state::Page::Fx;
        harness.state_mut().suite.project_mut().inspector_tab = suite_state::InspectorTab::Effects;
        harness.run_steps(2);
        for label in ["Sharpen", "Noise reduction", "Noise reduction over time"] {
            harness.get_by_label(label);
        }
    }

    #[test]
    fn alt_and_a_number_jumps_to_a_section() {
        let mut harness = one_clip_chosen();
        harness.run_steps(2);
        assert_eq!(harness.state().suite.inspector_active, Some(suite::Section::Transform), "a newly chosen clip opens the inspector at its top");
        harness.key_press_modifiers(Modifiers::ALT, Key::Num9);
        let mut active = Vec::new();
        for _ in 0..3 {
            harness.run_steps(1);
            active.push(harness.state().suite.inspector_active);
        }
        assert!(active.contains(&Some(suite::Section::Transitions)), "{active:?}");
        harness.get_by_label("Go to Speed").click();
        harness.run_steps(2);
        assert_eq!(harness.state().suite.inspector_active, Some(suite::Section::Speed), "a click on the rail goes to its section");
    }

    #[test]
    fn the_end_of_a_clip_dips_to_black_from_its_transitions() {
        let mut harness = one_clip_chosen();
        harness.run_steps(2);
        harness.get_by_label("one.mp4").click();
        harness.run_steps(2);
        harness.get_by_label("Go to Transitions").click();
        harness.run_steps(3);
        harness.get_by_label("Black").click();
        harness.run_steps(2);
        let dip = harness.state().suite.project().doc.video[0].clips[0].effects.dip;
        assert_eq!(dip.map(|d| (d.colour, d.secs)), Some((kaleido_suite_media::fx::DipColour::Black, 0.5)));
        harness.get_by_label("None").click();
        harness.run_steps(2);
        assert_eq!(harness.state().suite.project().doc.video[0].clips[0].effects.dip, None, "None takes the dip away");
    }

    #[test]
    fn separate_audio_puts_a_clip_s_sound_on_an_audio_track_and_finds_it_again() {
        let mut harness = one_clip_chosen();
        harness.run_steps(2);
        harness.get_by_label("one.mp4").click();
        harness.run_steps(2);
        harness.get_by_label("Go to Sound").click();
        harness.run_steps(3);
        harness.get_by_label("Separate audio").click();
        harness.run_steps(2);
        let doc = &harness.state().suite.project().doc;
        let sound: Vec<doc::Selection> = doc.audio_clips().map(|c| doc::Selection::Audio(c.id)).collect();
        assert_eq!(sound.len(), 1, "the clip's sound went onto an audio track");
        assert!(!doc.video[0].clips[0].audio_linked);
        assert_eq!(harness.state().suite.project().selection, sound);
        harness.get_by_label("one.mp4 · no sound").click();
        harness.run_steps(2);
        harness.get_by_label("Go to Sound").click();
        harness.run_steps(3);
        harness.get_by_label("Select its sound").click();
        harness.run_steps(2);
        assert_eq!(harness.state().suite.project().selection, sound, "its sound is chosen again from the video");
    }

    #[test]
    fn normalize_measures_the_chosen_clip_and_waits_for_it() {
        let mut state = State::new(PathBuf::new(), PathBuf::new());
        let one = state.suite.add_media(PathBuf::from("one.mp4"), Some(4.0), (1920, 1080), 30.0, true);
        state.suite.add_asset_to_timeline(one, None);
        let mut harness = egui_kittest::Harness::builder().with_size(DESIGN).build_ui_state(
            |ui, state: &mut State| {
                kit::install(ui.ctx());
                draw(ui, state);
                state.actions.retain(|a| matches!(a, Action::NormalizeClip(_)));
                if let Some(Action::NormalizeClip(sel)) = state.actions.last() {
                    let sel = *sel;
                    state.suite.normalize_clip(sel);
                }
            },
            state,
        );
        harness.run_steps(2);
        harness.get_by_label("one.mp4").click();
        harness.run_steps(2);
        harness.get_by_label("Go to Sound").click();
        harness.run_steps(3);
        harness.get_by_label("Normalize to \u{2212}14 LUFS").click();
        harness.run_steps(2);
        let clip = harness.state().suite.project().doc.video[0].clips[0].id;
        assert_eq!(harness.state().suite.normalizing.map(|(sel, _)| sel), Some(doc::Selection::Video(clip)));
        assert!(matches!(harness.state().actions[..], [Action::NormalizeClip(doc::Selection::Video(id))] if id == clip));
        harness.get_by_label("Normalize to \u{2212}14 LUFS").click();
        harness.run_steps(2);
        assert_eq!(harness.state().actions.len(), 1, "the button waits while the clip is measured");
    }

    #[test]
    fn studio_panels_collapse_and_reopen_by_their_chevrons() {
        let mut state = State::new(PathBuf::new(), PathBuf::new());
        let one = state.suite.add_media(PathBuf::from("one.mp4"), Some(4.0), (1920, 1080), 30.0, true);
        state.suite.add_asset_to_timeline(one, None);
        let mut harness = egui_kittest::Harness::builder().with_size(DESIGN).build_ui_state(
            |ui, state: &mut State| {
                kit::install(ui.ctx());
                draw(ui, state);
                state.actions.clear();
            },
            state,
        );
        harness.run_steps(2);
        let mut open = Vec::new();
        for label in ["Hide the media panel", "Show the media panel", "Hide the inspector", "Show the inspector"] {
            harness.get_by_label(label).click();
            harness.run_steps(2);
            open.push((harness.state().suite.media_panel_open, harness.state().suite.inspector_panel_open));
        }
        assert_eq!(open, [(false, true), (true, true), (true, false), (true, true)]);
    }

    #[test]
    fn a_locked_track_keeps_its_clips_from_drags_the_blade_and_delete() {
        let mut state = State::new(PathBuf::new(), PathBuf::new());
        let one = state.suite.add_media(PathBuf::from("one.mp4"), Some(4.0), (1920, 1080), 30.0, true);
        state.suite.add_asset_to_timeline(one, None);
        state.suite.add_track(doc::TrackKind::Video);
        let mut harness = egui_kittest::Harness::builder().with_size(DESIGN).build_ui_state(
            |ui, state: &mut State| {
                kit::install(ui.ctx());
                draw(ui, state);
                state.actions.clear();
            },
            state,
        );
        harness.run_steps(3);
        let drag = |harness: &mut egui_kittest::Harness<State>, label: &str, by: Vec2| {
            let from = harness.get_by_label(label).rect().center();
            harness.hover_at(from);
            harness.run_steps(1);
            harness.drag_at(from);
            harness.run_steps(1);
            for step in 1..=4 {
                harness.hover_at(from + by * step as f32 / 4.0);
                harness.run_steps(1);
            }
            harness.drop_at(from + by);
            harness.run_steps(3);
        };
        let s = doc::ticks;
        let tracks = |state: &State| state.suite.project().doc.video.iter().map(|t| t.clips.iter().map(|c| (c.timeline_start, c.duration)).collect::<Vec<_>>()).collect::<Vec<_>>();
        let whole = vec![vec![(0, s(4.0))], vec![]];

        harness.get_by_label("V1 lock").click();
        harness.run_steps(2);
        assert!(harness.state().suite.project().doc.video[0].locked);
        drag(&mut harness, "one.mp4", vec2(0.0, -40.0));
        drag(&mut harness, "one.mp4 end", vec2(-60.0, 0.0));
        assert_eq!(tracks(harness.state()), whole, "a locked clip is neither moved nor trimmed");

        harness.get_by_label("Blade tool").click();
        harness.run_steps(2);
        harness.get_by_label("one.mp4").click();
        harness.run_steps(2);
        harness.key_press(Key::Delete);
        harness.run_steps(2);
        assert_eq!(tracks(harness.state()), whole, "nor cut nor deleted");

        harness.get_by_label("V1 lock").click();
        harness.run_steps(2);
        harness.get_by_label("Select tool").click();
        harness.run_steps(2);
        drag(&mut harness, "one.mp4 end", vec2(-60.0, 0.0));
        assert_eq!(tracks(harness.state()), vec![vec![(0, s(3.0))], vec![]], "unlocked, it trims again");
    }

    #[test]
    fn lay_shots_on_beats_puts_the_main_track_s_cuts_on_the_song_s_beats() {
        let mut state = made_up_state();
        state.suite.project_mut().selection.clear();
        let mut harness = egui_kittest::Harness::builder().with_size(DESIGN).build_ui_state(
            |ui, state: &mut State| {
                kit::install(ui.ctx());
                draw(ui, state);
                state.actions.clear();
            },
            state,
        );
        harness.run_steps(2);
        harness.get_by_label("Lay shots on beats").click();
        harness.run_steps(2);
        let doc = &harness.state().suite.project().doc;
        let beats = doc.beat_grid(1, &[]);
        let cuts: Vec<doc::Ticks> = doc.video[0].clips.iter().map(|c| c.timeline_start + c.duration).collect();
        assert_eq!(doc.video[0].clips.len(), 2);
        assert!(doc.video[0].clips[1..].iter().all(|c| beats.contains(&c.timeline_start)) && cuts.iter().all(|t| beats.contains(t)), "clips start and end on the beat: {cuts:?}");
        assert!(harness.state().suite.project().can_undo());
    }

    #[test]
    fn graph_grows_the_chosen_clip_s_track_with_its_keyframe_curves_and_a_key_drags_its_value() {
        let mut state = made_up_state();
        state.layouts[state::Page::Studio.index()][2] = Some(560.0);
        let mut harness = egui_kittest::Harness::builder().with_size(DESIGN).build_ui_state(
            |ui, state: &mut State| {
                kit::install(ui.ctx());
                draw(ui, state);
                state.actions.clear();
            },
            state,
        );
        harness.run_steps(2);
        assert!(harness.query_by_label("Scale curve").is_none());
        let below = harness.get_by_label("A1 sound").rect().top();
        harness.get_by_label("Graph").click();
        harness.run_steps(2);
        assert!(harness.state().suite.curves_open);
        assert!((harness.get_by_label("A1 sound").rect().top() - below - 96.0).abs() < 0.5, "V1's head grows by the graph");
        harness.get_by_label("Opacity curve").click();
        harness.run_steps(2);
        assert_eq!(harness.state().suite.curve, suite_state::KeyChannel::Opacity);
        harness.get_by_label("Scale curve").click();
        harness.run_steps(2);

        let band = harness.get_by_label("Keyframe curves").rect();
        let key = pos2(band.left() + 2.0 * 60.0, band.bottom() - 7.0 - 0.25 * (band.height() - 14.0));
        harness.hover_at(key);
        harness.run_steps(1);
        harness.drag_at(key);
        harness.run_steps(1);
        let up = vec2(0.0, -0.25 * (band.height() - 14.0));
        for step in 1..=4 {
            harness.hover_at(key + up * step as f32 / 4.0);
            harness.run_steps(1);
        }
        harness.drop_at(key + up);
        harness.run_steps(2);
        let clip = &harness.state().suite.project().doc.video[0].clips[0];
        assert_eq!(clip.keys[0].at, doc::ticks(2.0), "dragged straight up, the key stays at its time");
        assert!((clip.keys[0].transform.scale - 2.0).abs() < 0.05, "a quarter of the graph up is 100 % more: {}", clip.keys[0].transform.scale);
        assert!(harness.state().suite.project().can_undo());

        let scale = harness.state().suite.project().doc.video[0].clips[0].keys[0].transform.scale;
        let lifted = key + up;
        harness.drag_at(lifted);
        harness.run_steps(1);
        for step in 1..=4 {
            harness.hover_at(lifted + vec2(15.0 * step as f32, if step % 2 == 0 { 1.0 } else { -1.0 }));
            harness.run_steps(1);
        }
        harness.drop_at(lifted + vec2(60.0, 1.0));
        harness.run_steps(2);
        let clip = &harness.state().suite.project().doc.video[0].clips[0];
        assert_eq!(clip.keys[0].at, doc::ticks(3.0), "dragged sideways, the key moves a second on");
        assert_eq!(clip.keys[0].transform.scale, scale, "a sideways drag keeps the value through a jittery pointer");

        harness.get_by_label("Graph").click();
        harness.run_steps(2);
        assert!((harness.get_by_label("A1 sound").rect().top() - below).abs() < 0.5);
    }

    #[test]
    fn the_magnet_turns_snapping_off() {
        let mut state = State::new(PathBuf::new(), PathBuf::new());
        let one = state.suite.add_media(PathBuf::from("one.mp4"), Some(4.0), (1920, 1080), 30.0, true);
        state.suite.add_asset_to_timeline(one, None);
        let mut harness = egui_kittest::Harness::builder().with_size(DESIGN).build_ui_state(
            |ui, state: &mut State| {
                kit::install(ui.ctx());
                draw(ui, state);
                state.actions.clear();
            },
            state,
        );
        harness.run_steps(2);
        assert!(harness.state().suite.snapping);
        harness.get_by_label("Snap").click();
        harness.run_steps(2);
        assert!(!harness.state().suite.snapping);
    }

    #[test]
    fn the_project_menu_opens_on_every_page() {
        for page in state::Page::ALL {
            let mut state = State::new(PathBuf::new(), PathBuf::new());
            state.page = page;
            state.suite.default_export_folder = PathBuf::from("Exports");
            let mut harness = egui_kittest::Harness::builder().with_size(DESIGN).build_ui_state(
                |ui, state: &mut State| {
                    kit::install(ui.ctx());
                    draw(ui, state);
                    state.actions.clear();
                },
                state,
            );
            harness.run_steps(2);
            let switcher = harness.get_all_by_label("Project 1").min_by(|a, b| a.rect().top().total_cmp(&b.rect().top())).expect("the project switcher");
            switcher.click();
            harness.run_steps(3);
            assert!(harness.query_by_label("New project").is_some(), "the project menu opens on {}", page.name());
        }
    }

    #[test]
    fn the_transport_steps_and_goes_to_the_ends() {
        let mut state = State::new(PathBuf::new(), PathBuf::new());
        let one = state.suite.add_media(PathBuf::from("one.mp4"), Some(4.0), (1920, 1080), 30.0, true);
        state.suite.add_asset_to_timeline(one, None);
        let mut harness = egui_kittest::Harness::builder().with_size(DESIGN).build_ui_state(
            |ui, state: &mut State| {
                kit::install(ui.ctx());
                draw(ui, state);
                state.actions.clear();
            },
            state,
        );
        harness.run_steps(2);
        let frame = harness.state().suite.project().doc.rate.frame();
        let end = harness.state().suite.duration() - frame;
        harness.get_by_label("Go to end").click();
        harness.run_steps(2);
        assert_eq!(harness.state().suite.project().playhead, end);
        harness.get_by_label("Step back").click();
        harness.run_steps(2);
        assert_eq!(harness.state().suite.project().playhead, end - frame);
        harness.key_press(Key::Home);
        harness.run_steps(2);
        assert_eq!(harness.state().suite.project().playhead, 0);
    }

    #[test]
    fn the_clip_lights_stay_on_until_clicked() {
        let mut state = State::new(PathBuf::new(), PathBuf::new());
        state.suite.meter_hold.tend([0.5, 1.0], 0.0);
        let mut harness = egui_kittest::Harness::builder().with_size(DESIGN).build_ui_state(
            |ui, state: &mut State| {
                kit::install(ui.ctx());
                draw(ui, state);
                state.actions.clear();
            },
            state,
        );
        harness.run_steps(2);
        assert_eq!(harness.state().suite.meter_hold.clipped(), [false, true]);
        harness.get_by_label("Clear the clip lights").click();
        harness.run_steps(2);
        assert_eq!(harness.state().suite.meter_hold.clipped(), [false; 2]);
        assert!(harness.query_by_label("Clear the clip lights").is_none());
        assert!(!harness.state().suite.mixer_open, "the click is the lights', not the mixer's");
    }

    #[test]
    fn f_fills_the_screen_with_the_viewer_and_esc_leaves_it_keeping_the_source() {
        let mut harness = one_clip_chosen();
        harness.run_steps(2);
        harness.key_press(Key::F);
        harness.run_steps(2);
        assert!(harness.state().suite.viewer_full);
        assert!(harness.query_by_label("Blade tool").is_none(), "only the viewer and the transport show");
        harness.get_by_label("Leave full screen");
        harness.key_press(Key::Escape);
        harness.run_steps(2);
        assert!(!harness.state().suite.viewer_full);
        harness.get_by_label("Blade tool");

        let one = harness.state().suite.project().doc.media[0].id;
        let source = Some(suite_state::SourceView { asset: one, at: 0, mark_in: None, mark_out: None });
        harness.state_mut().suite.source = source;
        harness.get_by_label("Full screen").click();
        harness.run_steps(2);
        assert!(harness.state().suite.viewer_full);
        harness.key_press(Key::Escape);
        harness.run_steps(2);
        assert!(!harness.state().suite.viewer_full);
        assert_eq!(harness.state().suite.source, source, "Esc leaves full screen before it closes the Source monitor");

        harness.key_press(Key::F);
        harness.run_steps(2);
        harness.state_mut().page = state::Page::Spectrum;
        harness.run_steps(2);
        assert!(!harness.state().suite.viewer_full, "another page leaves full screen");
    }

    #[test]
    fn a_corner_of_the_chosen_clip_scales_it_in_the_viewer() {
        let mut state = State::new(PathBuf::new(), PathBuf::new());
        let one = state.suite.add_media(PathBuf::from("one.mp4"), Some(4.0), (1920, 1080), 30.0, true);
        state.suite.add_asset_to_timeline(one, None);
        state.suite.project_mut().selection.clear();
        state.suite.project_mut().set_playhead(doc::ticks(1.0));
        let mut harness = egui_kittest::Harness::builder().with_size(DESIGN).build_ui_state(
            |ui, state: &mut State| {
                kit::install(ui.ctx());
                draw(ui, state);
                state.actions.clear();
            },
            state,
        );
        let texture = harness.ctx.load_texture("test-preview", ColorImage::new([160, 90], vec![Color32::GRAY; 160 * 90]), TextureOptions::LINEAR);
        harness.state_mut().suite.preview = Some(texture);
        harness.run_steps(2);
        assert!(harness.query_by_label("Scale from bottom-right corner").is_none(), "no box without a chosen clip");
        harness.get_by_label("one.mp4").click();
        harness.run_steps(2);
        harness.state_mut().suite.settle(false);
        let from = harness.get_by_label("Scale from bottom-right corner").rect().center();
        harness.hover_at(from);
        harness.run_steps(1);
        harness.drag_at(from);
        harness.run_steps(1);
        for step in 1..=4 {
            harness.hover_at(from + vec2(80.0, 45.0) * step as f32 / 4.0);
            harness.run_steps(1);
        }
        harness.drop_at(from + vec2(80.0, 45.0));
        harness.run_steps(3);
        let scale = |harness: &egui_kittest::Harness<State>| harness.state().suite.project().doc.video[0].clips[0].transform.scale;
        assert!(scale(&harness) > 1.0, "pulled out from the middle, the clip grows: {}", scale(&harness));
        assert!(harness.state().suite.preview_exact, "the drop asks for an exact render");
        harness.key_press_modifiers(Modifiers::CTRL, Key::Z);
        harness.run_steps(2);
        assert_eq!(scale(&harness), 1.0);
    }

    #[test]
    fn program_marks_and_loop_come_from_the_keys_and_the_transport() {
        let mut state = State::new(PathBuf::new(), PathBuf::new());
        let one = state.suite.add_media(PathBuf::from("one.mp4"), Some(4.0), (1920, 1080), 30.0, true);
        state.suite.add_asset_to_timeline(one, None);
        let mut harness = egui_kittest::Harness::builder().with_size(DESIGN).build_ui_state(
            |ui, state: &mut State| {
                kit::install(ui.ctx());
                draw(ui, state);
                state.actions.clear();
            },
            state,
        );
        harness.run_steps(2);
        let frame = harness.state().suite.project().doc.rate.frame();
        harness.state_mut().suite.project_mut().set_playhead(frame * 10);
        harness.key_press(Key::I);
        harness.run_steps(2);
        harness.state_mut().suite.project_mut().set_playhead(frame * 40);
        harness.get_by_label("Mark Out").click();
        harness.run_steps(2);
        let doc = &harness.state().suite.project().doc;
        assert_eq!((doc.mark_in, doc.mark_out), (Some(frame * 10), Some(frame * 40)));
        harness.key_press(Key::O);
        harness.run_steps(2);
        assert_eq!(harness.state().suite.project().doc.mark_out, None, "the Out again takes it away");

        harness.key_press_modifiers(Modifiers::CTRL, Key::L);
        harness.run_steps(2);
        assert!(harness.state().suite.looping);
        harness.get_by_label("Loop").click();
        harness.run_steps(2);
        assert!(!harness.state().suite.looping);
    }

    #[test]
    fn the_studio_media_list_filters_and_picks() {
        let mut state = State::new(PathBuf::new(), PathBuf::new());
        let one = state.suite.add_media(PathBuf::from("one.mp4"), Some(4.0), (1920, 1080), 30.0, true);
        let two = state.suite.add_media(PathBuf::from("two.mp4"), Some(2.0), (1920, 1080), 30.0, true);
        state.suite.add_media(PathBuf::from("cover.png"), Some(5.0), (1920, 1080), 0.0, false);
        state.suite.add_media(PathBuf::from("song.mp3"), Some(9.0), (0, 0), 0.0, true);
        state.suite.add_asset_to_timeline(one, None);
        state.suite.add_asset_to_timeline(two, None);
        state.suite.missing.insert(PathBuf::from("cover.png"));
        let mut harness = egui_kittest::Harness::builder().with_size(DESIGN).build_ui_state(
            |ui, state: &mut State| {
                kit::install(ui.ctx());
                draw(ui, state);
                state.actions.clear();
            },
            state,
        );
        harness.run_steps(2);
        harness.get_by_label("Missing files").click();
        harness.run_steps(2);
        assert_eq!(harness.state().suite.media_filter, suite_state::MediaFilter::Missing, "Missing keeps its chip when the kinds fill the row");
        harness.get_by_label("cover.png in Media");
        assert!(harness.query_by_label("one.mp4 in Media").is_none(), "only the missing file is listed");
        harness.get_by_label("All files").click();
        harness.run_steps(2);
        harness.get_by_label("Video files").click();
        harness.run_steps(2);
        assert_eq!(harness.state().suite.media_filter, suite_state::MediaFilter::Kind(doc::MediaKind::Video));
        assert!(harness.query_by_label("cover.png in Media").is_none(), "the photo is filtered out");
        harness.get_by_label("two.mp4 in Media").click();
        harness.run_steps(2);
        assert_eq!(harness.state().suite.media_chosen, [two]);
        harness.get_by_label("two.mp4");
        harness.get_by_label("All files").click();
        harness.run_steps(2);
        harness.get_by_label("cover.png in Media");
    }

    #[test]
    fn the_studio_effects_tab_treats_the_chosen_clip_and_the_mixer_opens_as_a_tab() {
        let mut state = State::new(PathBuf::new(), PathBuf::new());
        let one = state.suite.add_media(PathBuf::from("one.mp4"), Some(4.0), (1920, 1080), 30.0, true);
        state.suite.add_asset_to_timeline(one, None);
        let clip = state.suite.project().doc.video[0].clips[0].id;
        state.suite.project_mut().select(doc::Selection::Video(clip));
        let mut harness = egui_kittest::Harness::builder().with_size(DESIGN).build_ui_state(
            |ui, state: &mut State| {
                kit::install(ui.ctx());
                draw(ui, state);
                state.actions.clear();
            },
            state,
        );
        harness.run_steps(2);
        harness.get_by_label("Effects tab").click();
        harness.run_steps(2);
        assert_eq!(harness.state().suite.left_tab, suite_state::LeftTab::Effects);
        harness.get_by_label("Sepia").click();
        harness.run_steps(2);
        assert!(harness.state().suite.project().doc.video[0].clips[0].effects.sepia, "a click in Studio's library gives the chosen clip the effect");
        harness.get_by_label("Looks in the library").click();
        harness.run_steps(2);
        assert_eq!(harness.state().suite.library_section, Some(suite_state::LibSection::Looks));
        assert!(harness.query_by_label("Sepia").is_none(), "the Looks chip leaves the effects out");

        harness.get_by_label("Open the mixer").click();
        harness.run_steps(2);
        harness.get_by_label("Mixer tab");
        harness.get_by_label("Close the mixer").click();
        harness.run_steps(2);
        assert!(!harness.state().suite.mixer_open && harness.query_by_label("Mixer tab").is_none());
        harness.get_by_label("Open the mixer").click();
        harness.run_steps(2);
        harness.get_by_label("Media tab").click();
        harness.run_steps(2);
        assert_eq!((harness.state().suite.mixer_open, harness.state().suite.left_tab), (false, suite_state::LeftTab::Media), "choosing a tab closes the mixer");

        let page = harness.state().page.index();
        harness.state_mut().layouts[page][0] = Some(180.0);
        harness.state_mut().suite.mixer_open = true;
        harness.run_steps(2);
        harness.get_by_label("Mixer tab");
        harness.get_by_label("Close the mixer").click();
        harness.run_steps(2);
        assert!(!harness.state().suite.mixer_open, "the narrowest left panel keeps the Mixer tab and its close button");
    }

    #[test]
    fn render_suite() {
        let _one_at_a_time = GPU.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/shots");
        std::fs::create_dir_all(&out).unwrap();
        let state = std::cell::RefCell::new(made_up_state());
        let shot_at = |size: Vec2, pixels_per_point: f32, name: &str| {
            let mut step = 0;
            let mut harness = egui_kittest::Harness::builder().with_size(size).with_pixels_per_point(pixels_per_point).wgpu().build_ui(|ui| {
                let state = &mut *state.borrow_mut();
                step += 1;
                if step == 1 {
                    state.suite.preview = None;
                    return kit::install(ui.ctx());
                }
                if state.suite.preview.is_none() {
                    let (w, h) = if state.suite.project().doc.canvas.aspect == doc::Aspect::Tall { (180, 320) } else { (320, 180) };
                    let pixels: Vec<Color32> = (0..h).flat_map(|y| (0..w).map(move |x| Color32::from_rgb((40 + x * 320 / w / 3) as u8, (50 + y * 180 / h / 2) as u8, 110))).collect();
                    let rgba: Vec<u8> = pixels.iter().flat_map(|c| c.to_array()).collect();
                    use kaleido_suite_media::scopes::{histogram, vectorscope, waveform};
                    let texture = |(w, h, rgba): (usize, usize, Vec<u8>)| ui.ctx().load_texture("scope", ColorImage::from_rgba_unmultiplied([w, h], &rgba), TextureOptions::LINEAR);
                    state.suite.scopes = Some([texture(waveform(&rgba, w, h)), texture(vectorscope(&rgba)), texture(histogram(&rgba))]);
                    let preview = ui.ctx().load_texture("preview", ColorImage::new([w, h], pixels), TextureOptions::LINEAR);
                    state.suite.thumbs.insert(PathBuf::from("D:\\Videos\\Kaleido\\Starfall Clip.mp4"), preview.clone());
                    state.suite.preview = Some(preview);
                }
                draw(ui, state);
                state.actions.clear();
            });
            harness.run_steps(4);
            harness.render().unwrap().save(out.join(name)).unwrap();
        };
        shot_at(vec2(1280.0, 800.0), 1.5, "suite.png");
        shot_at(DESIGN, 1.5, "suite-view.png");
        shot_at(DESIGN, 0.6, "suite-zoom-small.png");
        state.borrow_mut().suite.project_mut().set_playhead(doc::ticks(1.0));
        shot_at(DESIGN, 1.0, "suite-box.png");
        state.borrow_mut().suite.guides_on = true;
        shot_at(DESIGN, 1.0, "suite-guides.png");
        state.borrow_mut().suite.guides_on = false;
        state.borrow_mut().suite.project_mut().set_playhead(doc::ticks(4.0));
        state.borrow_mut().suite.export_open = true;
        shot_at(vec2(1280.0, 800.0), 1.5, "suite-export.png");
        state.borrow_mut().suite.export_open = false;
        let hours_ago = |h: u64| std::time::SystemTime::now() - Duration::from_secs(h * 3600);
        state.borrow_mut().suite.projects_list = Some(vec![
            suite_state::SavedProject { file: PathBuf::from("D:\\Projects\\1.kproj"), name: "Summer Trip".to_owned(), clips: 14, modified: hours_ago(2), cover: None, photo: false },
            suite_state::SavedProject { file: PathBuf::from("D:\\Projects\\2.kproj"), name: "Ranked Highlights".to_owned(), clips: 1, modified: hours_ago(50), cover: None, photo: false },
        ]);
        shot_at(vec2(1280.0, 800.0), 1.5, "suite-projects.png");
        {
            let suite = &mut state.borrow_mut().suite;
            suite.projects_list = None;
            suite.project_mut().inspector_tab = suite_state::InspectorTab::Layer;
            suite.project_mut().doc.canvas.aspect = doc::Aspect::Tall;
        }
        shot_at(vec2(1280.0, 800.0), 1.5, "suite-layer.png");
        {
            let suite = &mut state.borrow_mut().suite;
            suite.project_mut().inspector_tab = suite_state::InspectorTab::Speed;
            suite.project_mut().doc.canvas.aspect = doc::Aspect::Source;
            let first = suite.project().doc.video[0].clips[0].id;
            suite.set_pace(doc::Selection::Video(first), doc::Pace { rate: 1.5, reverse: true, curve: None });
        }
        shot_at(vec2(1280.0, 800.0), 1.5, "suite-speed.png");
        {
            let suite = &mut state.borrow_mut().suite;
            for (state, name) in [
                (suite_state::JobState::Done, "Summer Trip.mp4"),
                (suite_state::JobState::Failed("Could not decode Cover.png".to_owned()), "Summer Trip (2).mp4"),
                (suite_state::JobState::Running(0.42), "Summer Trip 4K.mp4"),
                (suite_state::JobState::Waiting, "Summer Trip vertical.mp4"),
            ] {
                let mut config = suite.project().export.to_config(&[kaleido_engine::Codec::H264], (1920, 1080));
                let id = suite.queue_export(&mut config);
                let job = suite.jobs.iter_mut().find(|j| j.id == id).unwrap();
                (job.state, job.output) = (state, PathBuf::from(name));
            }
            suite.jobs_open = true;
        }
        shot_at(vec2(1280.0, 800.0), 1.5, "suite-exports.png");
        {
            let suite = &mut state.borrow_mut().suite;
            suite.jobs_open = false;
            suite.scopes_open = true;
        }
        shot_at(vec2(1280.0, 800.0), 1.5, "suite-scopes.png");
        {
            let suite = &mut state.borrow_mut().suite;
            suite.scopes_open = false;
            suite.mixer_open = true;
            let doc = &mut suite.project_mut().doc;
            let music = doc.add_bus("Music");
            doc.add_bus("Dialogue");
            doc.audio[1].bus = Some(music);
            doc.effects.push(kaleido_suite_media::plugins::PluginSlot { path: PathBuf::from(r"C:\Program Files\Common Files\CLAP\Limiter.clap"), id: "limiter".to_owned(), name: "Limiter".to_owned(), ..Default::default() });
            suite.installed_plugins = Some(vec![PathBuf::from(r"C:\Program Files\Common Files\CLAP\Limiter.clap")]);
        }
        shot_at(vec2(1280.0, 1000.0), 1.5, "suite-mixer.png");
        state.borrow_mut().suite.mixer_open = false;
        {
            let state = &mut state.borrow_mut();
            state.shortcuts_open = true;
            state.capturing = Some(keys::Command::Marker);
            state.layouts[state::Page::Studio.index()] = [Some(300.0), Some(300.0), Some(370.0)];
        }
        shot_at(vec2(1280.0, 800.0), 1.5, "suite-shortcuts.png");
        {
            let state = &mut state.borrow_mut();
            state.shortcuts_open = false;
            state.capturing = None;
        }
        {
            let suite = &mut state.borrow_mut().suite;
            suite.scopes_open = false;
            let first = suite.project().doc.media[0].id;
            suite.source = Some(suite_state::SourceView { asset: first, at: doc::ticks(5.0), mark_in: Some(doc::ticks(2.0)), mark_out: Some(doc::ticks(7.5)) });
        }
        shot_at(vec2(1280.0, 800.0), 1.5, "suite-source.png");
        {
            let suite = &mut state.borrow_mut().suite;
            suite.source = None;
            suite.project_mut().inspector_tab = suite_state::InspectorTab::Color;
            let first = suite.project().doc.video[0].clips[0].id;
            suite.project_mut().select(doc::Selection::Video(first));
            let clip = suite.project_mut().doc.video_clip_mut(first).unwrap();
            clip.tone.wheels.gain = [0.25, 0.05, -0.2];
            clip.tone.wheels.lift = [-0.1, -0.1, -0.1];
            clip.tone.curves.master = kaleido_suite_media::fx::Curve(vec![[0.25, 0.18], [0.75, 0.84]]);
        }
        shot_at(vec2(1280.0, 1600.0), 1.0, "suite-tone.png");
        {
            let suite = &mut state.borrow_mut().suite;
            let first = suite.project().doc.video[0].clips[0].id;
            let clip = suite.project_mut().doc.video_clip_mut(first).unwrap();
            clip.nodes = vec![
                kaleido_suite_media::fx::Node::default(),
                kaleido_suite_media::fx::Node { qualifier: Some(kaleido_suite_media::fx::Qualifier { hue: 0.6, hue_width: 0.1, ..Default::default() }), window: Some(Default::default()), ..Default::default() },
            ];
            suite.grade_node = 2;
            suite.mask_shown = Some((first, 1));
            suite.inspector_jump = Some(suite::Section::Color);
        }
        shot_at(vec2(1280.0, 1900.0), 1.0, "suite-node.png");
        {
            let suite = &mut state.borrow_mut().suite;
            let first = suite.project().doc.video[0].clips[0].id;
            suite.project_mut().inspector_tab = suite_state::InspectorTab::Layer;
            let clip = suite.project_mut().doc.video_clip_mut(first).unwrap();
            clip.keyer = Some(kaleido_suite_media::fx::Keyer::default());
            clip.matte = Some(kaleido_suite_media::fx::Window::default());
            suite.matte_shown = Some(first);
        }
        shot_at(vec2(1280.0, 1700.0), 1.0, "suite-key.png");
        {
            use kaleido_suite_media::composite::{Graph, GraphNode, NodeKind};
            let suite = &mut state.borrow_mut().suite;
            let first = suite.project().doc.video[0].clips[0].id;
            suite.project_mut().inspector_tab = suite_state::InspectorTab::Graph;
            suite.matte_shown = None;
            let node = |id: u32, kind: NodeKind, inputs: Vec<Option<u32>>, pos: [f32; 2]| GraphNode { id, kind, inputs, pos };
            let graph = Graph {
                nodes: vec![
                    node(0, NodeKind::Clip, vec![], [10.0, 20.0]),
                    node(1, NodeKind::Key(Default::default()), vec![Some(0)], [10.0, 90.0]),
                    node(2, NodeKind::Solid { colour: [0.1, 0.1, 0.3, 1.0] }, vec![], [10.0, 170.0]),
                    node(3, NodeKind::Glow { radius: 12.0, strength: 0.6 }, vec![Some(1)], [130.0, 60.0]),
                    node(4, NodeKind::Merge { blend: Default::default(), opacity: 1.0 }, vec![Some(3), Some(2)], [150.0, 160.0]),
                ],
                output: 4,
            };
            suite.project_mut().doc.video_clip_mut(first).unwrap().graph = Some(graph);
        }
        shot_at(vec2(1280.0, 1500.0), 1.0, "suite-graph.png");
        {
            let state = &mut *state.borrow_mut();
            let first = state.suite.project().doc.video[0].clips[0].id;
            state.suite.project_mut().doc.video_clip_mut(first).unwrap().graph = None;
            state.suite.project_mut().select(doc::Selection::Video(first));
            state.page = state::Page::Spectrum;
            let gradient: Vec<u8> = (0..320 * 180).flat_map(|i| { let v = (i % 320 * 255 / 320) as u8; [v, v / 2, 255 - v, 255] }).collect();
            state.suite.project_mut().grab_still((320, 180, gradient));
            state.suite.compare = suite_state::Compare::Still(0);
            state.suite.wipe = 0.4;
        }
        shot_at(vec2(1280.0, 800.0), 1.5, "suite-spectrum.png");
        state.borrow_mut().page = state::Page::Fx;
        shot_at(vec2(1280.0, 800.0), 1.5, "suite-fx.png");
        state.borrow_mut().page = state::Page::Focus;
        shot_at(vec2(1280.0, 800.0), 1.5, "suite-focus.png");
        state.borrow_mut().page = state::Page::Home;
        shot_at(vec2(1440.0, 900.0), 1.0, "suite-home.png");
        {
            let state = &mut *state.borrow_mut();
            state.page = state::Page::Media;
            let ids: Vec<u64> = state.suite.project().doc.media.iter().map(|m| m.id).collect();
            state.suite.media_chosen = ids.into_iter().take(2).collect();
        }
        shot_at(vec2(1440.0, 900.0), 1.0, "suite-media.png");
        {
            let state = &mut *state.borrow_mut();
            state.page = state::Page::Studio;
            state.suite.media_grid = true;
            state.layouts[state::Page::Studio.index()][0] = Some(340.0);
            state.suite.looping = true;
            let doc = &mut state.suite.project_mut().doc;
            (doc.mark_in, doc.mark_out) = (Some(doc::ticks(2.0)), Some(doc::ticks(6.0)));
            doc.video[1].locked = true;
        }
        shot_at(vec2(1440.0, 900.0), 1.0, "suite-studio.png");
        {
            let state = &mut *state.borrow_mut();
            state.suite.looping = false;
            let doc = &mut state.suite.project_mut().doc;
            (doc.mark_in, doc.mark_out) = (None, None);
            doc.video[1].locked = false;
            state.suite.media_grid = false;
            state.suite.left_tab = suite_state::LeftTab::Effects;
            state.layouts[state::Page::Studio.index()] = [None; 3];
        }
        shot_at(DESIGN, 1.0, "suite-effects.png");
        {
            let state = &mut *state.borrow_mut();
            state.suite.left_tab = suite_state::LeftTab::Media;
            state.suite.inspector_jump = Some(suite::Section::Transitions);
        }
        shot_at(DESIGN, 1.0, "suite-transitions.png");
        {
            let state = &mut *state.borrow_mut();
            let project = state.suite.project_mut();
            if let Some(doc::Selection::Video(id)) = project.selected() {
                project.doc.video_clip_mut(id).unwrap().duck = kaleido_suite_media::mix::Duck::Medium;
                state.suite.normalizing = Some((doc::Selection::Video(id), 0));
                state.say("Measuring the clip…", false);
            }
            state.suite.inspector_jump = Some(suite::Section::Sound);
        }
        shot_at(DESIGN, 1.0, "suite-sound.png");
        {
            let state = &mut *state.borrow_mut();
            state.suite.normalizing = None;
            state.suite.inspector_find = "fade".to_owned();
            state.suite.beat_every = 2;
        }
        shot_at(DESIGN, 1.0, "suite-find.png");
        {
            let state = &mut *state.borrow_mut();
            state.suite.inspector_find.clear();
            state.suite.beat_every = 1;
            let project = state.suite.project_mut();
            if let Some(doc::Selection::Video(id)) = project.selected() {
                project.doc.video_clip_mut(id).unwrap().effects.dip = Some(kaleido_suite_media::fx::Dip { colour: kaleido_suite_media::fx::DipColour::White, secs: 0.5 });
            }
            state.suite.inspector_jump = Some(suite::Section::Transitions);
        }
        shot_at(DESIGN, 1.0, "suite-dip.png");
        {
            let state = &mut *state.borrow_mut();
            let project = state.suite.project_mut();
            if let Some(doc::Selection::Video(id)) = project.selected() {
                project.doc.video_clip_mut(id).unwrap().effects.dip = None;
            }
            state.suite.curves_open = true;
            let first = state.suite.project().doc.video[0].clips[0].id;
            let clip = state.suite.project_mut().doc.video_clip_mut(first).unwrap();
            clip.pace = doc::Pace::default();
            clip.set_transform_at(doc::ticks(4.5), kaleido_suite_media::fx::Transform { x: 0.7, scale: 1.1, rotation: 25.0, opacity: 0.8, ..Default::default() });
        }
        shot_at(DESIGN, 1.0, "suite-curves.png");
    }
}
