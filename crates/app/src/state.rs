use crate::{
    doc::{PluginTarget, Selection, SnapTo},
    suite_state::{BEAT_EVERY, GUIDES_SHOWN, LOUDNESS_TARGETS, LeftTab, SuiteState, saved_projects},
    updater::{UpdateInfo, UpdateState},
};
use crate::keys::{Command, Keymap};
use kaleido_engine::Codec;
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
};

const GUIDES: [&str; 3] = ["thirds", "safe", "centre"];

pub enum Action {
    ImportMedia,
    OpenPhoto,
    MeasureFootage(u64),
    AddFiles(Vec<PathBuf>),
    LoadMedia(PathBuf),
    Relink(u64),
    PickLut(u64),
    TrackWindow(u64, usize),
    AddPlugin(PathBuf, PluginTarget),
    /// Makes captions from what is said in one clip, or the whole timeline with none.
    MakeCaptions(Option<Selection>),
    AddGraphMedia(u64),
    GetCutoutModel,
    OpenEditor(PluginTarget, usize),
    AddFilter(crate::suite_state::FilterAsk),
    FindBeats(PathBuf),
    /// Decodes a video's filmstrip for the frames on its clips.
    Filmstrip(PathBuf),
    MeasureLoudness,
    /// Measures one clip at its own loudness to bring it to the clips' loudness target.
    NormalizeClip(Selection),
    MakeProxies,
    /// Saves the edit for another editor: an OpenTimelineIO file when true, an EDL when false.
    HandOver(bool),
    PickExportFolder,
    CheckUpdate,
    StartExport,
    CancelExport(u64),
    ExportFrame,
    PlayAudio,
    StopAudio,
    Open(PathBuf),
    InstallUpdate(UpdateInfo),
}

pub struct State {
    pub suite: SuiteState,
    pub projects_folder: PathBuf,
    /// Projects open at the last close that could not be opened at this start, kept in
    /// the settings so a later start can try them again.
    pub unopened: Vec<PathBuf>,
    pub t: f64,
    pub toast: Option<(String, f64, bool)>,
    /// The last 20 messages, oldest first, each with when it was said and whether it was bad news.
    pub said: VecDeque<(String, f64, bool)>,
    pub codecs: Vec<Codec>,
    pub update: UpdateState,
    pub actions: Vec<Action>,
    pub keys: Keymap,
    /// The command waiting for a key in the Shortcuts window.
    pub capturing: Option<Command>,
    pub shortcuts_open: bool,
    /// For each page, the left panel's and the right panel's widths and the bottom
    /// panel's height, where the user dragged them; none is worked out from the window.
    pub layouts: [[Option<f32>; 3]; 6],
    pub page: Page,
}

/// The pages of the window, each for one kind of work on the same project.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Page {
    Home,
    Media,
    #[default]
    Studio,
    Spectrum,
    Fx,
    Focus,
}

impl Page {
    pub const ALL: [Page; 6] = [Page::Home, Page::Media, Page::Studio, Page::Spectrum, Page::Fx, Page::Focus];

    pub fn name(self) -> &'static str {
        match self {
            Page::Home => "Home",
            Page::Media => "Media",
            Page::Spectrum => "Spectrum",
            Page::Fx => "FX",
            Page::Focus => "Focus",
            Page::Studio => "Studio",
        }
    }

    pub fn index(self) -> usize {
        Page::ALL.iter().position(|p| *p == self).unwrap_or(2)
    }

    fn layout_setting(self) -> String {
        format!("layout.{}=", self.name())
    }
}

impl State {
    pub fn new(export_folder: PathBuf, projects_folder: PathBuf) -> Self {
        Self { suite: SuiteState::new(export_folder), projects_folder, unopened: Vec::new(), t: 0.0, toast: None, said: VecDeque::new(), codecs: vec![Codec::H264], update: UpdateState::default(), actions: Vec::new(), keys: Keymap::default(), capturing: None, shortcuts_open: false, layouts: [[None; 3]; 6], page: Page::Studio }
    }

    /// The settings, and the projects that were open when Suite last closed, in their tabs.
    pub fn load(file: &Path, default_folder: PathBuf, projects_folder: PathBuf) -> Self {
        let text = std::fs::read_to_string(file).unwrap_or_default();
        let setting = |key: &'static str| text.lines().filter_map(move |line| line.strip_prefix(key)).filter(|value| !value.is_empty());
        let folder = setting("export.folder=").next().map_or(default_folder, PathBuf::from);
        let mut state = Self::new(folder, projects_folder);
        let presets = file.with_file_name("effect-presets.json");
        state.suite.presets = crate::suite_state::read_presets(&presets);
        state.suite.presets_file = Some(presets);
        state.suite.snapping = setting("snap=").next() != Some("off");
        state.suite.looping = setting("loop=").next() == Some("on");
        if let Some(to) = text.lines().find_map(|line| line.strip_prefix("snap.to=")) {
            let on = |kind: &str| to.split(',').any(|k| k == kind);
            state.suite.snap_to = SnapTo { edges: on("edges"), playhead: on("playhead"), markers: on("markers"), beats: on("beats") };
        }
        if let Some(open) = text.lines().find_map(|line| line.strip_prefix("studio.panels=")) {
            state.suite.media_panel_open = open.split(',').any(|side| side == "left");
            state.suite.inspector_panel_open = open.split(',').any(|side| side == "right");
        }
        state.suite.media_grid = setting("media.view=").next() == Some("grid");
        if let Some(shown) = text.lines().find_map(|line| line.strip_prefix("guides=")) {
            let on = |kind: &str| shown.split(',').any(|k| k == kind);
            (state.suite.guides_on, state.suite.guides) = (on("on"), GUIDES.map(on));
        }
        if setting("studio.left=").next() == Some("effects") {
            state.suite.left_tab = LeftTab::Effects;
        }
        if let Some(target) = setting("loudness.clip=").next().and_then(|v| v.parse::<f32>().ok()).filter(|t| LOUDNESS_TARGETS.iter().any(|(_, lufs)| lufs == t)) {
            state.suite.clip_loudness = target;
        }
        if let Some(every) = setting("beats.every=").next().and_then(|v| v.parse::<usize>().ok()).filter(|n| BEAT_EVERY.iter().any(|(_, every)| every == n)) {
            state.suite.beat_every = every;
        }
        state.keys = Keymap::read(&text);
        for page in Page::ALL {
            let key = page.layout_setting();
            if let Some(sizes) = text.lines().find_map(|line| line.strip_prefix(key.as_str())) {
                for (slot, value) in state.layouts[page.index()].iter_mut().zip(sizes.split(',')) {
                    *slot = value.parse().ok();
                }
            }
        }
        state.page = setting("page=").next().and_then(|name| Page::ALL.into_iter().find(|p| p.name() == name)).unwrap_or(Page::Home);
        let mut failed = None;
        let active = setting("active=").next().and_then(|n| n.parse().ok()).unwrap_or(0);
        let mut active_tab = 1;
        for (i, project) in setting("project=").enumerate() {
            match state.suite.open_project(Path::new(project)) {
                Ok(tab) if i == active => active_tab = tab,
                Ok(_) => {}
                Err(why) => {
                    failed.get_or_insert(why);
                    if Path::new(project).exists() {
                        state.unopened.push(PathBuf::from(project));
                    }
                }
            }
        }
        if state.suite.projects.len() > 1 {
            state.suite.close_project(0);
            state.suite.switch_project(active_tab - 1);
        } else {
            let taken: Vec<String> = saved_projects(&state.projects_folder).into_iter().map(|p| p.name).collect();
            state.suite.project_mut().name.clear();
            let fresh = state.suite.fresh_name(&taken);
            state.suite.project_mut().name = fresh.clone();
            state.suite.project_mut().export = crate::suite_state::ExportUiState::new(state.suite.default_export_folder.clone(), &fresh);
        }
        if let Some(why) = failed {
            state.say(why, true);
        }
        state
    }

    pub fn save(&self, file: &Path) {
        if let Some(folder) = file.parent() {
            let _ = std::fs::create_dir_all(folder);
        }
        let mut text = format!("export.folder={}\n", self.suite.default_export_folder.display());
        if !self.suite.snapping {
            text += "snap=off\n";
        }
        if self.suite.looping {
            text += "loop=on\n";
        }
        let to = self.suite.snap_to;
        if to != SnapTo::default() {
            let on: Vec<&str> = [(to.edges, "edges"), (to.playhead, "playhead"), (to.markers, "markers"), (to.beats, "beats")].into_iter().filter_map(|(on, kind)| on.then_some(kind)).collect();
            text += &format!("snap.to={}\n", on.join(","));
        }
        if !self.suite.media_panel_open || !self.suite.inspector_panel_open {
            let open: Vec<&str> = [(self.suite.media_panel_open, "left"), (self.suite.inspector_panel_open, "right")].into_iter().filter_map(|(open, side)| open.then_some(side)).collect();
            text += &format!("studio.panels={}\n", open.join(","));
        }
        if self.suite.media_grid {
            text += "media.view=grid\n";
        }
        if self.suite.guides_on || self.suite.guides != GUIDES_SHOWN {
            let on: Vec<&str> = std::iter::once((self.suite.guides_on, "on")).chain(self.suite.guides.into_iter().zip(GUIDES)).filter_map(|(on, kind)| on.then_some(kind)).collect();
            text += &format!("guides={}\n", on.join(","));
        }
        if self.suite.left_tab == LeftTab::Effects {
            text += "studio.left=effects\n";
        }
        if self.suite.clip_loudness != LOUDNESS_TARGETS[0].1 {
            text += &format!("loudness.clip={}\n", self.suite.clip_loudness);
        }
        if self.suite.beat_every != 1 {
            text += &format!("beats.every={}\n", self.suite.beat_every);
        }
        text += &self.keys.lines();
        for page in Page::ALL {
            let sizes = self.layouts[page.index()];
            if sizes.iter().any(Option::is_some) {
                text += &format!("{}{}\n", page.layout_setting(), sizes.map(|v| v.map_or_else(String::new, |v| format!("{v:.0}"))).join(","));
            }
        }
        text += &format!("page={}\n", self.page.name());
        let kept: Vec<_> = self.suite.projects.iter().enumerate().filter_map(|(i, p)| Some((i, p.file.as_ref()?))).collect();
        for project in kept.iter().map(|(_, p)| *p).chain(&self.unopened) {
            text += &format!("project={}\n", project.display());
        }
        if let Some(active) = kept.iter().position(|(i, _)| *i == self.suite.active_project) {
            text += &format!("active={active}\n");
        }
        let _ = std::fs::write(file, text);
    }

    /// Writes every open project that changed to its file. Says whether a project got a
    /// file for the first time, which the settings must then list.
    pub fn save_projects(&mut self) -> bool {
        let mut first = false;
        let mut failed = None;
        for project in &mut self.suite.projects {
            let had_file = project.file.is_some();
            match project.save(&self.projects_folder) {
                Ok(saved) => first |= saved && !had_file,
                Err(why) => failed = Some(format!("Could not save {}: {why}", project.name)),
            }
        }
        if let Some(why) = failed {
            self.say(why, true);
        }
        first
    }

    pub fn say(&mut self, text: impl Into<String>, bad: bool) {
        let said = (text.into(), self.t, bad);
        self.said.push_back(said.clone());
        if self.said.len() > 20 {
            self.said.pop_front();
        }
        self.toast = Some(said);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_export_folder_and_the_open_projects_are_kept_between_runs() {
        let home = std::env::temp_dir().join(format!("kaleido-suite-settings-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let (file, projects) = (home.join("settings.txt"), home.join("Projects"));
        let missing = State::load(&file, PathBuf::from("C:\\Downloads"), projects.clone());
        assert_eq!(missing.suite.default_export_folder, PathBuf::from("C:\\Downloads"));
        assert_eq!(missing.suite.projects.len(), 1);
        assert_eq!(missing.suite.project().name, "Project 1");

        let mut state = State::new(PathBuf::from("C:\\Downloads"), projects.clone());
        state.suite.default_export_folder = PathBuf::from("D:\\Ünïcode\\Exports");
        state.suite.snapping = false;
        state.suite.snap_to.markers = false;
        state.suite.looping = true;
        state.keys.bind(Command::Split, crate::keys::Chord::parse("Ctrl+K").unwrap());
        state.layouts[Page::Studio.index()] = [Some(260.0), None, Some(300.0)];
        state.layouts[Page::Spectrum.index()] = [Some(320.0), Some(400.0), None];
        state.page = Page::Spectrum;
        state.suite.add_media(PathBuf::from("one.mp4"), Some(4.0), (1920, 1080), 30.0, true);
        state.suite.project_mut().name = "One".to_owned();
        state.suite.new_project(&[]);
        state.suite.new_project(&[]);
        state.suite.add_media(PathBuf::from("three.mp4"), Some(4.0), (1920, 1080), 30.0, true);
        state.suite.project_mut().name = "Three".to_owned();
        assert!(state.save_projects());
        state.save(&file);

        let back = State::load(&file, PathBuf::from("C:\\Downloads"), projects.clone());
        std::fs::remove_dir_all(&home).unwrap();
        assert_eq!(back.suite.default_export_folder, PathBuf::from("D:\\Ünïcode\\Exports"));
        assert_eq!(back.suite.projects.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["One", "Three"]);
        assert_eq!(back.suite.project().name, "Three");
        assert!(back.toast.is_none());
        assert!(missing.suite.snapping && !back.suite.snapping);
        assert!(!missing.suite.looping && back.suite.looping);
        assert_eq!((missing.suite.snap_to, back.suite.snap_to), (SnapTo::default(), SnapTo { markers: false, ..SnapTo::default() }));
        assert_eq!(back.keys.chords(Command::Split)[0].text(), "Ctrl+K");
        assert_eq!(missing.page, Page::Home, "a first start opens on Home");
        assert_eq!((back.layouts[Page::Studio.index()], back.layouts[Page::Spectrum.index()], back.page), ([Some(260.0), None, Some(300.0)], [Some(320.0), Some(400.0), None], Page::Spectrum));
    }

    #[test]
    fn studio_keeps_its_sizes_under_its_own_name_its_open_panels_its_media_view_its_left_tab_and_its_guides() {
        let home = std::env::temp_dir().join(format!("kaleido-suite-panels-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let file = home.join("settings.txt");
        let mut state = State::new(PathBuf::from("C:\\Downloads"), home.join("Projects"));
        assert!(state.suite.media_panel_open && state.suite.inspector_panel_open, "both panels start open");
        state.save(&file);
        assert!(!std::fs::read_to_string(&file).unwrap().contains("studio.panels="), "nothing is written while both are open");
        state.layouts[Page::Studio.index()] = [Some(250.0), None, Some(330.0)];
        state.suite.media_panel_open = false;
        state.save(&file);
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("layout.Studio=250,,330\n") && text.contains("studio.panels=right\n") && !text.contains("media.view=") && !text.contains("studio.left=") && !text.contains("guides=") && !text.contains("loudness.clip=") && !text.contains("beats.every="), "{text}");
        state.suite.media_grid = true;
        state.suite.left_tab = LeftTab::Effects;
        (state.suite.guides_on, state.suite.guides) = (true, [false, true, true]);
        state.suite.clip_loudness = -23.0;
        state.suite.beat_every = 4;
        state.save(&file);
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("studio.left=effects\n") && text.contains("guides=on,safe,centre\n") && text.contains("loudness.clip=-23\n") && text.contains("beats.every=4\n"), "{text}");
        let back = State::load(&file, PathBuf::from("C:\\Downloads"), home.join("Projects"));
        assert_eq!((back.suite.media_panel_open, back.suite.inspector_panel_open, back.suite.media_grid, back.suite.left_tab, back.layouts[Page::Studio.index()]), (false, true, true, LeftTab::Effects, [Some(250.0), None, Some(330.0)]));
        assert_eq!((back.suite.guides_on, back.suite.guides, back.suite.clip_loudness, back.suite.beat_every), (true, [false, true, true], -23.0, 4));
        std::fs::write(&file, "layout=260,300,280\nstudio.panels=\n").unwrap();
        let old = State::load(&file, PathBuf::from("C:\\Downloads"), home.join("Projects"));
        std::fs::remove_dir_all(&home).unwrap();
        assert_eq!((old.suite.media_panel_open, old.suite.inspector_panel_open, old.layouts[Page::Studio.index()]), (false, false, [None; 3]), "6.x drawer sizes are dropped");
    }

    #[test]
    fn the_last_twenty_messages_are_kept() {
        let mut state = State::new(PathBuf::new(), PathBuf::new());
        for n in 0..25 {
            state.say(format!("Message {n}"), n == 24);
        }
        assert_eq!(state.said.len(), 20);
        assert_eq!((state.said[0].0.as_str(), state.said[19].0.as_str(), state.said[19].2), ("Message 5", "Message 24", true));
        assert_eq!(state.toast.as_ref().map(|t| t.0.as_str()), Some("Message 24"));
    }
}
