use crate::{
    suite_state::SuiteState,
    updater::{UpdateInfo, UpdateState},
};
use kaleido_engine::Codec;
use std::path::{Path, PathBuf};

pub enum Action {
    ImportMedia,
    PickExportFolder,
    StartExport,
    CancelExport,
    ExportFrame,
    PlayAudio,
    StopAudio,
    Open(PathBuf),
    InstallUpdate(UpdateInfo),
}

pub struct State {
    pub suite: SuiteState,
    pub t: f64,
    pub toast: Option<(String, f64, bool)>,
    pub codecs: Vec<Codec>,
    pub update: UpdateState,
    pub actions: Vec<Action>,
}

impl State {
    pub fn new(export_folder: PathBuf) -> Self {
        Self { suite: SuiteState::new(export_folder), t: 0.0, toast: None, codecs: vec![Codec::H264], update: UpdateState::default(), actions: Vec::new() }
    }

    pub fn load(file: &Path, default_folder: PathBuf) -> Self {
        let text = std::fs::read_to_string(file).unwrap_or_default();
        let folder = text.lines().find_map(|line| line.strip_prefix("export.folder=")).filter(|folder| !folder.is_empty()).map_or(default_folder, PathBuf::from);
        Self::new(folder)
    }

    pub fn save(&self, file: &Path) {
        if let Some(folder) = file.parent() {
            let _ = std::fs::create_dir_all(folder);
        }
        let _ = std::fs::write(file, format!("export.folder={}\n", self.suite.default_export_folder.display()));
    }

    pub fn say(&mut self, text: impl Into<String>, bad: bool) {
        self.toast = Some((text.into(), self.t, bad));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_export_folder_is_kept_between_runs() {
        let file = std::env::temp_dir().join(format!("kaleido-suite-settings-test-{}", std::process::id())).join("settings.txt");
        let missing = State::load(&file, PathBuf::from("C:\\Downloads"));
        assert_eq!(missing.suite.default_export_folder, PathBuf::from("C:\\Downloads"));

        let mut state = State::new(PathBuf::from("C:\\Downloads"));
        state.suite.default_export_folder = PathBuf::from("D:\\Ünïcode\\Exports");
        state.save(&file);
        let back = State::load(&file, PathBuf::from("C:\\Downloads"));
        std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
        assert_eq!(back.suite.default_export_folder, PathBuf::from("D:\\Ünïcode\\Exports"));
        assert_eq!(back.suite.project().export.folder, PathBuf::from("D:\\Ünïcode\\Exports"));
    }
}
