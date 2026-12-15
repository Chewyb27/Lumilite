//! Where things go, chosen by the user: the data folder (the companion's settings and memories; small) and the voice
//! folder (voice engines, private Python and models; about 16 GB). First-run setup asks; Settings -> Storage changes
//! it later and moves what is already there.
//!
//! Moving the voice folder: the files are moved (a rename when it is the same drive, otherwise a copy with progress
//! and then the old copy is deleted). Python environments don't survive being moved, so they are reinstalled on the
//! next "Continue" (quick: the download cache and the models moved with them).

use crate::{paths, sys, voice};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

static MOVE: LazyLock<Mutex<Value>> = LazyLock::new(|| Mutex::new(json!({"state": "idle"})));
const GB: f64 = (1u64 << 30) as f64;

fn folder_info(p: &Path, measure: bool) -> Value {
    json!({"path": p, "free_gb": (paths::free_bytes(p) as f64 / GB * 10.0).round() / 10.0,
           "used_gb": if measure && p.exists() { (paths::dir_bytes(p) as f64 / GB * 100.0).round() / 100.0 } else { 0.0 }})
}

pub fn status(measure: bool) -> Value {
    json!({
        "chosen": paths::locations_chosen(),
        "data": folder_info(&paths::data_dir(), false),
        "components": folder_info(&paths::components_dir(), measure),
        "defaults": {"data": paths::default_data(), "components": paths::default_components()},
        "voice_installed": voice::ready() || voice::venv_python("chatterbox").exists(),
        "move": *MOVE.lock().unwrap(),
    })
}

fn check_folder(p: &str, what: &str) -> Result<PathBuf, String> {
    let p = p.trim().trim_matches('"');
    let path = PathBuf::from(p);
    if p.is_empty() || !path.is_absolute() {
        return Err(format!("Choose a full folder path for {what} (for example D:\\LumiNite)."));
    }
    std::fs::create_dir_all(&path).map_err(|e| format!("Can't use {} for {what}: {e}", path.display()))?;
    let probe = path.join(format!(".lumilite-write-test-{}", sys::hex_id(6)));
    std::fs::write(&probe, b"ok").map_err(|_| format!("Lumilite can't write in {}. Choose a folder you own (not inside Program Files).", path.display()))?;
    let _ = std::fs::remove_file(probe);
    Ok(path)
}

/// A path as compared: case-folded on Windows, whose file system ignores case; as it is elsewhere.
fn fold(p: &Path) -> PathBuf {
    if cfg!(windows) { PathBuf::from(p.to_string_lossy().to_lowercase()) } else { p.to_path_buf() }
}

fn nested(a: &Path, b: &Path) -> bool {
    let (a, b) = (fold(a), fold(b));
    a != b && (a.starts_with(&b) || b.starts_with(&a))
}

/// Is `child` strictly inside `parent` (whole path parts; case-insensitive on Windows)?
fn inside(child: &Path, parent: &Path) -> bool {
    let (c, p) = (fold(child), fold(parent));
    c != p && c.starts_with(&p)
}

fn same(a: &Path, b: &Path) -> bool {
    let (a, b) = (a.to_string_lossy(), b.to_string_lossy());
    let (a, b) = (a.trim_end_matches(['\\', '/']), b.trim_end_matches(['\\', '/']));
    if cfg!(windows) { a.eq_ignore_ascii_case(b) } else { a == b }
}

/// Copy a folder's contents into another (existing files of the same size are kept), counting bytes as it goes.
fn copy_tree(from: &Path, to: &Path, skip: &[&str], progress: &dyn Fn(u64)) -> std::io::Result<()> {
    let mut done = 0u64;
    for e in walkdir::WalkDir::new(from).min_depth(1).into_iter().filter_entry(|e| e.depth() > 1 || !skip.contains(&e.file_name().to_string_lossy().as_ref())) {
        let e = e.map_err(std::io::Error::other)?;
        let rel = e.path().strip_prefix(from).unwrap();
        let target = to.join(rel);
        if e.file_type().is_dir() {
            std::fs::create_dir_all(&target)?;
        } else if e.file_type().is_file() {
            let len = e.metadata().map(|m| m.len()).unwrap_or(0);
            if target.metadata().map(|m| m.len() != len).unwrap_or(true) {
                if let Some(p) = target.parent() {
                    std::fs::create_dir_all(p)?;
                }
                std::fs::copy(e.path(), &target)?;
            }
            done += len;
            progress(done);
        }
    }
    Ok(())
}

fn move_tree(from: &Path, to: &Path, skip: &[&str], progress: &dyn Fn(u64)) -> Result<(), String> {
    if !from.exists() {
        return Ok(());
    }
    let empty_target = !to.exists() || std::fs::read_dir(to).map(|mut d| d.next().is_none()).unwrap_or(true);
    if empty_target && skip.is_empty() {
        let _ = std::fs::remove_dir(to);
        if let Some(p) = to.parent() {
            let _ = std::fs::create_dir_all(p);
        }
        if std::fs::rename(from, to).is_ok() {
            return Ok(());
        }
        let _ = std::fs::create_dir_all(to);
    }
    copy_tree(from, to, skip, progress).map_err(|e| format!("Moving the files stopped: {e}. Nothing was deleted from the old folder."))?;
    for e in std::fs::read_dir(from).map_err(|e| e.to_string())?.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if skip.contains(&name.as_str()) {
            continue;
        }
        let p = e.path();
        let _ = if p.is_dir() { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) };
    }
    if skip.is_empty() {
        let _ = std::fs::remove_dir(from);
    }
    Ok(())
}

/// Set where things go. `data` and `components` are optional (only what changes). Moves what is already there.
pub fn set(data: Option<&str>, components: Option<&str>) -> Result<Value, String> {
    if MOVE.lock().unwrap()["state"] == "running" {
        return Err("Still moving files from the last change. Give it a moment.".into());
    }
    let (old_data, old_comp) = (paths::data_dir(), paths::components_dir());
    let new_data = match data.filter(|d| !d.trim().is_empty()) {
        Some(d) => check_folder(d, "your companion's data")?,
        None => old_data.clone(),
    };
    let new_comp = match components.filter(|c| !c.trim().is_empty()) {
        Some(c) => check_folder(c, "voice")?,
        None => old_comp.clone(),
    };
    // voice may live inside the data folder (the old layout did), but not the other way round
    if same(&new_data, &new_comp) || (nested(&new_data, &new_comp) && !inside(&new_comp, &new_data)) {
        return Err("Use two separate folders: one for your companion's data and one for voice (the data folder can't be inside the voice folder).".into());
    }
    let comp_changes = !same(&new_comp, &old_comp);
    if comp_changes && voice::busy() {
        return Err("Voice is busy (setting up or designing a voice). Pause it or let it finish, then change the folder.".into());
    }
    // the data folder: small, moved right away. locations.json and the log stay in the fixed folder.
    if !same(&new_data, &old_data) {
        if nested(&new_data, &old_data) {
            return Err("The new data folder can't be inside the old one (or the other way round).".into());
        }
        let mut skip: Vec<String> = vec![];
        if same(&old_data, &paths::anchor()) {
            skip.extend(["locations.json".to_string(), "lumilite.log".to_string()]);
        }
        // a voice folder inside the old data folder stays where it is (it moves only when its own folder changes)
        if inside(&old_comp, &old_data) {
            if let Some(first) = old_comp.strip_prefix(&old_data).ok().and_then(|r| r.components().next()) {
                skip.push(first.as_os_str().to_string_lossy().into_owned());
            }
        }
        let skip: Vec<&str> = skip.iter().map(String::as_str).collect();
        move_tree(&old_data, &new_data, &skip, &|_| {})?;
    }
    paths::save_locations(&new_data, &if comp_changes { old_comp.clone() } else { new_comp.clone() }).map_err(|e| e.to_string())?;
    if comp_changes {
        let installed_anything = old_comp.exists() && std::fs::read_dir(&old_comp).map(|mut d| d.next().is_some()).unwrap_or(false);
        if !installed_anything {
            paths::save_locations(&new_data, &new_comp).map_err(|e| e.to_string())?;
        } else {
            voice::stop_service();
            let total = paths::dir_bytes(&old_comp);
            *MOVE.lock().unwrap() = json!({"state": "running", "done": 0, "total": total, "from": old_comp, "to": new_comp, "error": ""});
            let nd = new_data.clone();
            std::thread::spawn(move || {
                let r = move_tree(&old_comp, &new_comp, &[], &|n| {
                    MOVE.lock().unwrap()["done"] = json!(n);
                });
                let mut m = MOVE.lock().unwrap();
                match r {
                    Ok(()) => {
                        let _ = paths::save_locations(&nd, &new_comp);
                        voice::forget_environments();
                        m["state"] = json!("done");
                        m["done"] = json!(total);
                    }
                    Err(e) => {
                        m["state"] = json!("failed");
                        m["error"] = json!(e);
                    }
                }
            });
        }
    }
    Ok(status(false))
}

/// First-run setup: the user accepted these folders (perhaps the defaults).
pub fn confirm(data: &str, components: &str) -> Result<Value, String> {
    let r = set(Some(data), Some(components))?;
    if !paths::locations_chosen() {
        paths::save_locations(&paths::data_dir(), &paths::components_dir()).map_err(|e| e.to_string())?;
    }
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(not(windows))]
    #[test]
    fn nesting_case_sensitive() {
        assert!(nested(Path::new("/a"), Path::new("/a/b")));
        assert!(!nested(Path::new("/a"), Path::new("/ab")));
        assert!(!nested(Path::new("/A"), Path::new("/a/b")));
        assert!(same(Path::new("/a/"), Path::new("/a")) && !same(Path::new("/A"), Path::new("/a")));
        assert!(inside(Path::new("/a/b"), Path::new("/a")) && !inside(Path::new("/a/b"), Path::new("/A")));
    }

    #[cfg(windows)]
    #[test]
    fn nesting() {
        assert!(nested(Path::new(r"C:\a"), Path::new(r"C:\a\b")));
        assert!(!nested(Path::new(r"C:\a"), Path::new(r"C:\ab")));
        assert!(same(Path::new(r"C:\A\"), Path::new(r"c:\a")));
        assert!(inside(Path::new(r"C:\a\voice"), Path::new(r"c:\A")));
        assert!(!inside(Path::new(r"C:\a"), Path::new(r"C:\a\voice")));
    }
}
