use crate::{
    doc::PluginTarget,
    suite_state::{SuiteState, saved_projects},
    updater::{UpdateInfo, UpdateState},
};
use crate::keys::{Command, Keymap};
use kaleido_engine::Codec;
use std::path::{Path, PathBuf};

pub enum Action {
    ImportMedia,
    AddFiles(Vec<PathBuf>),
    LoadMedia(PathBuf),
    Relink(u64),
    PickLut(u64),
    TrackWindow(u64, usize),
    AddPlugin(PathBuf, PluginTarget),
    MakeCaptions,
    AddGraphMedia(u64),
    GetCutoutModel,
    OpenEditor(PluginTarget, usize),
    AddFilter(crate::suite_state::FilterAsk),
    FindBeats(PathBuf),
    MeasureLoudness,
    MakeProxies,
    /// Saves the edit for another editor: an OpenTimelineIO file when true, an EDL when false.
    HandOver(bool),
    PickExportFolder,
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
    pub codecs: Vec<Codec>,
    pub update: UpdateState,
    pub actions: Vec<Action>,
    pub keys: Keymap,
    /// The command waiting for a key in the Shortcuts window.
    pub capturing: Option<Command>,
    pub shortcuts_open: bool,
    /// The media bin's and the inspector's widths and the timeline's height, where the
    /// user dragged them; none is worked out from the window.
    pub layout: [Option<f32>; 3],
}

impl State {
    pub fn new(export_folder: PathBuf, projects_folder: PathBuf) -> Self {
        Self { suite: SuiteState::new(export_folder), projects_folder, unopened: Vec::new(), t: 0.0, toast: None, codecs: vec![Codec::H264], update: UpdateState::default(), actions: Vec::new(), keys: Keymap::default(), capturing: None, shortcuts_open: false, layout: [None; 3] }
    }

    /// The settings, and the projects that were open when Suite last closed, in their tabs.
    pub fn load(file: &Path, default_folder: PathBuf, projects_folder: PathBuf) -> Self {
        let text = std::fs::read_to_string(file).unwrap_or_default();
        let setting = |key: &'static str| text.lines().filter_map(move |line| line.strip_prefix(key)).filter(|value| !value.is_empty());
        let folder = setting("export.folder=").next().map_or(default_folder, PathBuf::from);
        let mut state = Self::new(folder, projects_folder);
        state.suite.snapping = setting("snap=").next() != Some("off");
        state.keys = Keymap::read(&text);
        if let Some(sizes) = setting("layout=").next() {
            for (slot, value) in state.layout.iter_mut().zip(sizes.split(',')) {
                *slot = value.parse().ok();
            }
        }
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
        text += &self.keys.lines();
        if self.layout.iter().any(Option::is_some) {
            text += &format!("layout={}\n", self.layout.map(|v| v.map_or_else(String::new, |v| format!("{v:.0}"))).join(","));
        }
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
        self.toast = Some((text.into(), self.t, bad));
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
        state.keys.bind(Command::Split, crate::keys::Chord::parse("Ctrl+K").unwrap());
        state.layout = [Some(260.0), None, Some(300.0)];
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
        assert_eq!(back.keys.chords(Command::Split)[0].text(), "Ctrl+K");
        assert_eq!(back.layout, [Some(260.0), None, Some(300.0)]);
    }
}
