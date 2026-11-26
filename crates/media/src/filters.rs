//! Video effects from plugins, of any format, run on a clip's decoded pictures before
//! its grade.
use crate::{frei0r::Frei0r, plugins::Param};
use std::path::{Path, PathBuf};

/// A video effect made from a plugin, run on RGBA pictures of any size.
pub trait Filter {
    /// Its parameters a user may set, at their values now.
    fn params(&mut self) -> Vec<Param>;
    fn set(&mut self, id: u32, value: f64);
    /// Changes the `width` × `height` RGBA picture in place, `time` seconds into its
    /// clip's source.
    fn apply(&mut self, time: f64, rgba: &mut [u8], width: usize, height: usize);
}

/// The kind of plugin a video effect comes from.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, serde::Serialize, serde::Deserialize)]
pub enum FilterFormat {
    #[default]
    Frei0r,
}

impl FilterFormat {
    pub fn of(path: &Path) -> Option<FilterFormat> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        (ext == "dll").then_some(FilterFormat::Frei0r)
    }

    pub fn name(self) -> &'static str {
        match self {
            FilterFormat::Frei0r => "frei0r",
        }
    }
}

/// A video effect on a clip: its file and format, which of the file's effects it is,
/// its name, whether it is on, and the parameters set on it.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct FilterSlot {
    pub path: PathBuf,
    pub format: FilterFormat,
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub params: Vec<Param>,
}

impl Default for FilterSlot {
    fn default() -> Self {
        Self { path: PathBuf::new(), format: FilterFormat::Frei0r, id: String::new(), name: String::new(), enabled: true, params: Vec::new() }
    }
}

/// Makes the effect `id` of the `format` file at `path`, with its name.
pub fn open(format: FilterFormat, path: &Path, _id: &str) -> Result<(Box<dyn Filter>, String), String> {
    match format {
        FilterFormat::Frei0r => Frei0r::open(path).map(|(filter, name)| (Box::new(filter) as Box<dyn Filter>, name)),
    }
}

/// A slot for the plugin file at `path`: its first effect, with its parameters as they
/// start.
pub fn slot_for(path: &Path) -> Result<FilterSlot, String> {
    let format = FilterFormat::of(path).ok_or_else(|| "This is not a video effect plugin".to_owned())?;
    let (mut filter, name) = open(format, path, "")?;
    Ok(FilterSlot { path: path.to_path_buf(), format, id: String::new(), name, enabled: true, params: filter.params() })
}

/// Where video effect plugins are kept: the folders in `FREI0R_PATH`, and frei0r's own
/// folder and those of the editors that ship it.
pub fn folders() -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::env::var_os("FREI0R_PATH").map(|list| std::env::split_paths(&list).collect()).unwrap_or_default();
    for base in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(root) = std::env::var_os(base) {
            let root = PathBuf::from(root);
            found.push(root.join("frei0r-1").join("lib").join("frei0r-1"));
            found.push(root.join("Shotcut").join("lib").join("frei0r-1"));
            found.push(root.join("kdenlive").join("lib").join("frei0r-1"));
        }
    }
    found
}

/// Every video effect plugin file in `folders`, by name.
pub fn installed(folders: &[PathBuf]) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = folders.iter().flat_map(|dir| std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path())).filter(|p| p.is_file() && FilterFormat::of(p).is_some()).collect();
    found.sort_by_key(|p| p.file_name().map(|n| n.to_ascii_lowercase()));
    found.dedup();
    found
}
