//! The recordings in the folder.

use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::Serialize;
use windows::Win32::UI::Shell::{FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FOF_WANTNUKEWARNING, SHFILEOPSTRUCTW, SHFileOperationW};
use windows::core::PCWSTR;

const ENDINGS: [&str; 5] = ["mp4", "mkv", "wav", "flac", "mp3"];

#[derive(Serialize)]
pub struct Item {
    name: String,
    size: u64,
    /// Milliseconds since 1970.
    modified: u64,
}

pub fn list(folder: &Path) -> Vec<Item> {
    let mut all: Vec<Item> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|f| {
            let name = f.file_name().into_string().ok()?;
            let m = f.metadata().ok().filter(|m| m.is_file())?;
            let ending = Path::new(&name).extension()?.to_str()?.to_lowercase();
            ENDINGS.contains(&ending.as_str()).then_some(())?;
            Some(Item { size: m.len(), modified: m.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_millis() as u64, name })
        })
        .collect();
    all.sort_by_key(|i| std::cmp::Reverse(i.modified));
    all
}

/// A recording's path. Only names straight inside the folder count.
pub fn path(folder: &Path, name: &str) -> Result<PathBuf, String> {
    if name.is_empty() || name.contains(['/', '\\', ':']) {
        return Err("That isn't a recording.".into());
    }
    let p = folder.join(name);
    if p.is_file() { Ok(p) } else { Err("That recording isn't there any more.".into()) }
}

/// Gives a recording a new name; its ending stays.
pub fn rename(folder: &Path, name: &str, to: &str) -> Result<(), String> {
    let from = path(folder, name)?;
    let to = to.trim().trim_end_matches('.');
    if to.is_empty() || to.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|']) || to.chars().any(char::is_control) {
        return Err("A name can't be empty or have any of these in it: \\ / : * ? \" < > |".into());
    }
    let target = folder.join(format!("{to}.{}", from.extension().and_then(|e| e.to_str()).unwrap_or_default()));
    if target == from {
        return Ok(());
    }
    if target.exists() {
        return Err("There's already a recording with that name.".into());
    }
    std::fs::rename(&from, &target).map_err(|e| format!("Couldn't rename it: {e}"))
}

/// Copies the part between two moments (in seconds) into a new recording, without losing quality.
pub fn trim(folder: &Path, name: &str, from: f64, to: f64) -> Result<PathBuf, String> {
    let p = path(folder, name)?;
    if !(from >= 0.0 && to - from >= 0.1) {
        return Err("The end has to come after the start.".into());
    }
    let stem = p.file_stem().unwrap_or_default().to_string_lossy();
    let ext = p.extension().unwrap_or_default().to_string_lossy();
    let out = crate::recorder::free(folder, &format!("{stem} trimmed"), &ext);
    let args = ["-ss", &format!("{from:.3}"), "-to", &format!("{to:.3}"), "-i", &p.to_string_lossy(), "-map", "0", "-c", "copy", &out.to_string_lossy()].map(String::from);
    crate::ffmpeg::run(&args, folder).inspect_err(|_| drop(std::fs::remove_file(&out)))?;
    Ok(out)
}

/// Moves a recording to the Recycle Bin.
pub fn delete(folder: &Path, name: &str) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    let from: Vec<u16> = path(folder, name)?.as_os_str().encode_wide().chain([0, 0]).collect();
    let flags = FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT | FOF_WANTNUKEWARNING;
    let mut op = SHFILEOPSTRUCTW { wFunc: FO_DELETE, pFrom: PCWSTR(from.as_ptr()), fFlags: flags.0 as u16, ..Default::default() };
    let failed = unsafe { SHFileOperationW(&mut op) };
    if failed != 0 || op.fAnyOperationsAborted.as_bool() { Err("Couldn't delete it. It may be open in another program.".into()) } else { Ok(()) }
}

/// How long a recording is, in seconds.
pub fn length(folder: &Path, name: &str) -> Result<f64, String> {
    let mut c = crate::ffmpeg::command("ffprobe")?;
    c.args(["-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0"]).arg(path(folder, name)?).stdout(std::process::Stdio::piped());
    let out = c.output().map_err(|e| e.to_string())?;
    String::from_utf8_lossy(&out.stdout).trim().parse().map_err(|_| "unknown".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renames_only_inside_the_folder() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.mp4"), "").unwrap();
        std::fs::write(d.path().join("b.mp4"), "").unwrap();
        assert!(rename(d.path(), "a.mp4", "b").is_err());
        assert!(rename(d.path(), "a.mp4", "..\\c").is_err());
        assert!(path(d.path(), "..\\a.mp4").is_err());
        rename(d.path(), "a.mp4", "My clip").unwrap();
        assert_eq!(list(d.path()).len(), 2);
        assert!(path(d.path(), "My clip.mp4").is_ok());
    }
}
