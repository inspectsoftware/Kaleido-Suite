//! Video effects from plugins, of any format, run on a clip's decoded pictures before
//! its grade.
use crate::{frei0r::Frei0r, ofx::Ofx, plugins::Param};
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
    Ofx,
}

impl FilterFormat {
    pub fn of(path: &Path) -> Option<FilterFormat> {
        let name = path.file_name()?.to_str()?.to_ascii_lowercase();
        if name.ends_with(".ofx.bundle") || name.ends_with(".ofx") {
            Some(FilterFormat::Ofx)
        } else if name.ends_with(".dll") {
            Some(FilterFormat::Frei0r)
        } else {
            None
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            FilterFormat::Frei0r => "frei0r",
            FilterFormat::Ofx => "OpenFX",
        }
    }
}

/// A video effect on a clip: its file and format, which of the file's effects it is
/// (and which others the file holds), its name, whether it is on, and the parameters
/// set on it.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct FilterSlot {
    pub path: PathBuf,
    pub format: FilterFormat,
    pub id: String,
    pub variants: Vec<String>,
    pub name: String,
    pub enabled: bool,
    pub params: Vec<Param>,
    /// Its parameters' keys, at seconds of the clip's source.
    pub keys: Vec<crate::plugins::ParamKey>,
}

impl Default for FilterSlot {
    fn default() -> Self {
        Self { path: PathBuf::new(), format: FilterFormat::Frei0r, id: String::new(), variants: Vec::new(), name: String::new(), enabled: true, params: Vec::new(), keys: Vec::new() }
    }
}

/// Makes the effect `id` (empty for the first) of the `format` file at `path`, with
/// its name.
pub fn open(format: FilterFormat, path: &Path, id: &str) -> Result<(Box<dyn Filter>, String), String> {
    match format {
        FilterFormat::Frei0r => Frei0r::open(path).map(|(filter, name)| (Box::new(filter) as Box<dyn Filter>, name)),
        FilterFormat::Ofx => Ofx::open(path, id).map(|(filter, name)| (Box::new(filter) as Box<dyn Filter>, name)),
    }
}

/// A slot for effect `id` (empty for the first) of the plugin file at `path`, with its
/// parameters as they start.
pub fn slot_for(path: &Path, id: &str) -> Result<FilterSlot, String> {
    let format = FilterFormat::of(path).ok_or_else(|| "This is not a video effect plugin".to_owned())?;
    let variants = if format == FilterFormat::Ofx { crate::ofx::identifiers(path)? } else { Vec::new() };
    let id = if id.is_empty() { variants.first().cloned().unwrap_or_default() } else { id.to_owned() };
    let (mut filter, name) = open(format, path, &id)?;
    Ok(FilterSlot { path: path.to_path_buf(), format, id, variants, name, enabled: true, params: filter.params(), keys: Vec::new() })
}

/// Where video effect plugins are kept: OpenFX's folder, the folders in `FREI0R_PATH`,
/// and frei0r's own folder and those of the editors that ship it.
pub fn folders() -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::env::var_os("FREI0R_PATH").map(|list| std::env::split_paths(&list).collect()).unwrap_or_default();
    if let Some(root) = std::env::var_os("CommonProgramFiles") {
        found.push(PathBuf::from(root).join("OFX").join("Plugins"));
    }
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

/// Every video effect plugin in `folders` (frei0r files, OpenFX bundles, a level of
/// vendor folders down), by name.
pub fn installed(folders: &[PathBuf]) -> Vec<PathBuf> {
    fn walk(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
        for path in std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()) {
            match FilterFormat::of(&path) {
                Some(FilterFormat::Ofx) => out.push(path),
                Some(FilterFormat::Frei0r) if path.is_file() => out.push(path),
                _ if path.is_dir() && depth < 1 => walk(&path, depth + 1, out),
                _ => {}
            }
        }
    }
    let mut found = Vec::new();
    for folder in folders {
        walk(folder, 0, &mut found);
    }
    found.sort_by_key(|p| p.file_name().map(|n| n.to_ascii_lowercase()));
    found.dedup();
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slot_for_an_openfx_bundle_knows_the_other_effects_in_it() {
        let file = Path::new("built-in/slot.ofx.bundle");
        crate::ofx::invert::install(file);
        let slot = slot_for(file, "").unwrap();
        assert_eq!((slot.format, slot.id.as_str(), slot.name.as_str(), slot.variants.len(), slot.params.len()), (FilterFormat::Ofx, "com.kaleido.test.invert", "Test Invert", 1, 1));
        assert_eq!([FilterFormat::of(Path::new("a/Glow.ofx.bundle")), FilterFormat::of(Path::new("b/glow.dll")), FilterFormat::of(Path::new("c.txt"))], [Some(FilterFormat::Ofx), Some(FilterFormat::Frei0r), None]);
    }
}
