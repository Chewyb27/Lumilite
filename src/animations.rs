//! The avatar's premade animations: Mixamo-style FBX clips ("Without Skin"), named after what they're for --
//! idle, thinking, wave, shrug, stretch, yawn (`<name>.fbx`, plus `<name>_<anything>.fbx` for variants). They live in
//! <data>\animations. If that folder is empty and Lumi is on this PC, the clips Lumi-Nite uses are copied from Lumi's
//! own folder once (a local copy; nothing is downloaded).
//!
//! The window turns each FBX into a clip for the avatar's humanoid bones once and hands the result back here
//! (baked\<file>.json, tagged with the source file's size and time): later launches load that small file and never
//! parse the FBX again.
//!
//!   GET  /api/animations                 {clips: [{file, name, size, baked}], folder, imported_from}
//!   GET  /api/animations/fbx/<file>      the FBX
//!   GET  /api/animations/baked/<file>    the baked clip (404 if missing or stale)
//!   POST /api/animations/baked/<file>    store a baked clip
//!   POST /api/animations/import          {from}: copy the .fbx files in that folder

use crate::paths;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// Lumi's animations folder, if Lumi is installed where it usually is.
const LUMI_DIRS: &[&str] = &[r"C:\Lumi\avatar\animations"];
/// What Lumi-Nite plays, by file name (case-insensitive) when copying from Lumi.
const WANTED: &[&str] = &["idle_2", "locomotionidle", "thinking", "wave", "shrug", "stretch", "yawn"];
/// The largest clip accepted (a Mixamo clip without skin is 0.3-5 MB).
const MAX_FBX: u64 = 30 << 20;

pub fn dir() -> PathBuf {
    paths::sub("animations")
}

fn safe_name(f: &str) -> Option<&str> {
    let ok = !f.is_empty() && f.len() < 100 && !f.starts_with('.') && f.chars().all(|c| c.is_ascii_alphanumeric() || " _-.".contains(c));
    (ok && f.to_lowercase().ends_with(".fbx")).then_some(f)
}

pub fn fbx_path(f: &str) -> Option<PathBuf> {
    let p = dir().join(safe_name(f)?);
    p.is_file().then_some(p)
}

fn signature(p: &Path) -> String {
    let m = std::fs::metadata(p).ok();
    let size = m.as_ref().map(|m| m.len()).unwrap_or(0);
    let t = m.and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0);
    format!("{size}-{t}")
}

fn baked_path(f: &str) -> Option<PathBuf> {
    Some(dir().join("baked").join(format!("{}.json", safe_name(f)?)))
}

/// The baked clip for this file, if it was made from the file as it is now.
pub fn baked(f: &str) -> Option<Value> {
    let src = fbx_path(f)?;
    let v: Value = serde_json::from_str(&std::fs::read_to_string(baked_path(f)?).ok()?).ok()?;
    (v["src"].as_str() == Some(&signature(&src))).then_some(v)
}

pub fn save_baked(f: &str, mut clip: Value) -> Result<(), String> {
    let src = fbx_path(f).ok_or("no such animation")?;
    if !clip.is_object() || !clip["tracks"].is_array() {
        return Err("not a clip".into());
    }
    clip["src"] = json!(signature(&src));
    let p = baked_path(f).ok_or("bad name")?;
    std::fs::create_dir_all(p.parent().unwrap()).map_err(|e| e.to_string())?;
    paths::write_atomic(&p, &clip.to_string()).map_err(|e| e.to_string())
}

fn copy_from(from: &Path, only_wanted: bool) -> Result<usize, String> {
    let rd = std::fs::read_dir(from).map_err(|e| format!("Couldn't open {}: {e}", from.display()))?;
    std::fs::create_dir_all(dir()).map_err(|e| e.to_string())?;
    let mut n = 0;
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let Some(name) = safe_name(&name) else { continue };
        let stem = name[..name.len() - 4].to_lowercase();
        if only_wanted && !WANTED.contains(&stem.as_str()) {
            continue;
        }
        if e.metadata().map(|m| m.len() > MAX_FBX).unwrap_or(true) {
            continue;
        }
        if std::fs::copy(e.path(), dir().join(name)).is_ok() {
            n += 1;
        }
    }
    Ok(n)
}

fn has_clips() -> bool {
    std::fs::read_dir(dir()).map(|rd| rd.flatten().any(|e| safe_name(&e.file_name().to_string_lossy()).is_some())).unwrap_or(false)
}

pub fn list() -> Value {
    let mut imported = Value::Null;
    if !has_clips() && !dir().join(".imported").exists() {
        if let Some(lumi) = LUMI_DIRS.iter().map(Path::new).find(|p| p.is_dir()) {
            if copy_from(lumi, true).unwrap_or(0) > 0 {
                imported = json!(lumi.to_string_lossy());
            }
        }
        // asked once: an emptied folder stays empty
        let _ = std::fs::create_dir_all(dir());
        let _ = std::fs::write(dir().join(".imported"), "");
    }
    let mut clips: Vec<Value> = std::fs::read_dir(dir())
        .map(|rd| {
            rd.flatten()
                .filter_map(|e| {
                    let f = e.file_name().to_string_lossy().to_string();
                    safe_name(&f)?;
                    let stem = f[..f.len() - 4].to_string();
                    let name = stem.split('_').next().unwrap_or(&stem).to_lowercase();
                    Some(json!({"file": f, "name": name, "size": e.metadata().map(|m| m.len()).unwrap_or(0), "baked": baked(&f).is_some()}))
                })
                .collect()
        })
        .unwrap_or_default();
    clips.sort_by(|a, b| a["file"].as_str().cmp(&b["file"].as_str()));
    json!({"clips": clips, "folder": dir().to_string_lossy(), "imported_from": imported,
           "lumi": LUMI_DIRS.iter().find(|p| Path::new(p).is_dir())})
}

pub fn import(from: &str) -> Result<Value, String> {
    let p = Path::new(from.trim());
    if !p.is_dir() {
        return Err("That folder doesn't exist.".into());
    }
    let n = copy_from(p, false)?;
    if n == 0 {
        return Err("No .fbx files there (download them from mixamo.com as FBX, \"Without Skin\").".into());
    }
    Ok(json!({"copied": n, "list": list()}))
}
