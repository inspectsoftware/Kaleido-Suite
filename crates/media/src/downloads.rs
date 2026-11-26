//! Models fetched on first use, with Windows' own `curl`, into a folder of the app's.
use std::{
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const NO_WINDOW: u32 = 0x0800_0000;

/// The file `name` in `folder`, downloaded from `url` when it is not there yet; a
/// broken download leaves nothing behind.
pub fn fetch(folder: &Path, name: &str, url: &str) -> Result<PathBuf, String> {
    let file = folder.join(name);
    if file.is_file() {
        return Ok(file);
    }
    std::fs::create_dir_all(folder).map_err(|e| format!("Could not make {}: {e}", folder.display()))?;
    let partial = folder.join(format!("{name}.part"));
    let done = Command::new("curl.exe")
        .creation_flags(NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .args(["-sSL", "--fail", "-o"])
        .arg(&partial)
        .arg(url)
        .status()
        .map_err(|e| format!("Could not start the download: {e}"))?;
    if !done.success() {
        let _ = std::fs::remove_file(&partial);
        return Err(format!("{name} could not be downloaded"));
    }
    std::fs::rename(&partial, &file).map_err(|e| e.to_string())?;
    Ok(file)
}
