//! Checkpoints: before the AI first changes a file during a turn (write_file, edit_file, delete_file), the file as it
//! was is kept. After the turn the chat shows what changed (with diffs), and any of it can be put back: one file, or
//! the whole turn. Only the files the AI changed are kept, never a copy of the whole project (an Unreal project is
//! many gigabytes); changes made by commands it ran (a build, a script, git) aren't covered.
//!
//!   <character>/checkpoints/<turn id>/manifest.json   {turn, conversation, workspace, t, files: [{path, existed, blob}]}
//!   <character>/checkpoints/<turn id>/<n>             the bytes of file n as it was before the turn changed it
//!
//! Putting a turn back also puts back what later turns of the same conversation did to those files (the state before
//! the turn is what "before" means), and first saves the files as they are now as a checkpoint of its own, so a
//! revert can itself be undone.

use crate::{paths, sys, turns};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

static LOCK: Mutex<()> = Mutex::new(());
/// Turns kept per character; older checkpoints are deleted when a new one starts.
const KEEP: usize = 80;
/// Files bigger than this aren't kept (they are almost never source the AI writes).
const MAX_FILE: u64 = 20 << 20;
/// Diffs bigger than this are left out of the review (the file can still be put back).
const MAX_DIFF_BYTES: usize = 400_000;

fn root() -> PathBuf {
    paths::char_sub("checkpoints")
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 40 && id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}

fn manifest(id: &str) -> Option<Value> {
    if !valid_id(id) {
        return None;
    }
    std::fs::read_to_string(root().join(id).join("manifest.json")).ok().and_then(|t| serde_json::from_str(&t).ok())
}

fn write_manifest(id: &str, m: &Value) -> std::io::Result<()> {
    paths::write_atomic(&root().join(id).join("manifest.json"), &serde_json::to_string_pretty(m).unwrap())
}

/// A workspace path in one spelling (forward slashes, no leading ./), for comparing.
fn key(rel: &str) -> String {
    let k = rel.replace('\\', "/").trim_start_matches("./").to_string();
    if cfg!(windows) { k.to_lowercase() } else { k }
}

/// Keep `p` (workspace path `rel`) as it is now, as file number `n` of checkpoint `id`. The entry for its manifest.
fn keep(id: &str, n: usize, rel: &str, p: &Path) -> std::io::Result<Value> {
    match std::fs::metadata(p) {
        Ok(m) if m.is_file() => {
            if m.len() > MAX_FILE {
                return Ok(json!({"path": rel, "existed": true, "too_big": true}));
            }
            std::fs::copy(p, root().join(id).join(n.to_string()))?;
            Ok(json!({"path": rel, "existed": true, "blob": n.to_string()}))
        }
        _ => Ok(json!({"path": rel, "existed": false})),
    }
}

/// Before write_file, edit_file or delete_file changes `p` (workspace path `rel`): keep the file as it is, the first
/// time this turn touches it. Outside a turn (nothing to undo it from) this does nothing.
pub fn before_change(ws: &str, rel: &str, p: &Path) {
    let Some(t) = turns::current() else { return };
    let _g = LOCK.lock().unwrap();
    let fresh = manifest(&t.id).is_none();
    let mut m = manifest(&t.id).unwrap_or_else(|| {
        json!({"turn": t.id, "conversation": t.conversation, "workspace": ws, "t": t.started, "files": []})
    });
    let files = m["files"].as_array().cloned().unwrap_or_default();
    if files.iter().any(|f| key(f["path"].as_str().unwrap_or("")) == key(rel)) {
        return;
    }
    if std::fs::create_dir_all(root().join(&t.id)).is_err() {
        return;
    }
    match keep(&t.id, files.len(), rel, p) {
        Ok(entry) => {
            m["files"].as_array_mut().unwrap().push(entry);
            if let Err(e) = write_manifest(&t.id, &m) {
                sys::log(&format!("checkpoints: couldn't save {rel}: {e}"));
            }
        }
        Err(e) => sys::log(&format!("checkpoints: couldn't keep {rel}: {e}")),
    }
    if fresh {
        prune();
    }
}

/// Did this turn change any files (is there a checkpoint for it)?
pub fn exists(id: &str) -> bool {
    manifest(id).is_some_and(|m| m["files"].as_array().is_some_and(|f| !f.is_empty()))
}

fn all() -> Vec<(String, Value)> {
    std::fs::read_dir(root())
        .map(|d| d.flatten().filter_map(|e| {
            let id = e.file_name().to_string_lossy().into_owned();
            manifest(&id).map(|m| (id, m))
        }).collect())
        .unwrap_or_default()
}

fn prune() {
    let mut list = all();
    if list.len() <= KEEP {
        return;
    }
    list.sort_by(|a, b| a.1["t"].as_f64().unwrap_or(0.0).partial_cmp(&b.1["t"].as_f64().unwrap_or(0.0)).unwrap_or(std::cmp::Ordering::Equal));
    for (id, _) in &list[..list.len() - KEEP] {
        let _ = std::fs::remove_dir_all(root().join(id));
    }
}

fn before_bytes(id: &str, f: &Value) -> Option<Vec<u8>> {
    if f["existed"] != true {
        return None;
    }
    f["blob"].as_str().and_then(|b| std::fs::read(root().join(id).join(b)).ok())
}

fn diff_text(path: &str, before: &[u8], after: &[u8]) -> (usize, usize, Option<String>) {
    let (a, b) = (String::from_utf8_lossy(before), String::from_utf8_lossy(after));
    let d = similar::TextDiff::from_lines(a.as_ref(), b.as_ref());
    let (mut plus, mut minus) = (0, 0);
    for c in d.iter_all_changes() {
        match c.tag() {
            similar::ChangeTag::Insert => plus += 1,
            similar::ChangeTag::Delete => minus += 1,
            similar::ChangeTag::Equal => {}
        }
    }
    let binary = before.iter().chain(after).take(16_000).any(|&c| c == 0);
    let text = if binary || before.len() + after.len() > MAX_DIFF_BYTES * 4 {
        None
    } else {
        let u = d.unified_diff().context_radius(3).header(path, path).to_string();
        if u.len() > MAX_DIFF_BYTES { None } else { Some(u) }
    };
    (plus, minus, text)
}

/// What a turn changed, file by file, compared with the files as they are now: {turn, reverted, files: [{path,
/// status: added|modified|deleted|unchanged, plus, minus, diff}]}.
pub fn changes(id: &str) -> Result<Value, String> {
    let m = manifest(id).ok_or("That checkpoint is no longer kept.")?;
    let ws = m["workspace"].as_str().unwrap_or("");
    let mut out = vec![];
    for f in m["files"].as_array().into_iter().flatten() {
        let rel = f["path"].as_str().unwrap_or("");
        let before = before_bytes(id, f);
        let now = std::fs::read(Path::new(ws).join(rel)).ok();
        let status = match (&before, &now, f["existed"] == true) {
            (_, _, true) if f["too_big"] == true => "too_big",
            (None, Some(_), false) => "added",
            (None, None, false) => "unchanged",
            (Some(_), None, _) => "deleted",
            (Some(a), Some(b), _) if a == b => "unchanged",
            _ => "modified",
        };
        let (plus, minus, diff) = diff_text(rel, before.as_deref().unwrap_or(&[]), now.as_deref().unwrap_or(&[]));
        out.push(json!({"path": rel, "status": status, "plus": plus, "minus": minus, "diff": diff}));
    }
    Ok(json!({"turn": id, "workspace": ws, "reverted": m["reverted_at"].is_number(), "revert_of": m["revert_of"], "files": out}))
}

/// Put files back as they were before turn `id` (only `only`, if given; else every file it changed). Later turns of
/// the same conversation in the same folder are put back too, for those files. Returns {restored, backup}: backup is
/// a checkpoint of the files as they were just before, so this can be undone the same way.
pub fn revert(id: &str, only: Option<&[String]>) -> Result<Value, String> {
    let _g = LOCK.lock().unwrap();
    let m = manifest(id).ok_or("That checkpoint is no longer kept.")?;
    let ws = m["workspace"].as_str().unwrap_or("").to_string();
    if ws.is_empty() || !Path::new(&ws).is_dir() {
        return Err("The folder that turn worked in isn't there any more.".into());
    }
    let (conv, t0) = (m["conversation"].clone(), m["t"].as_f64().unwrap_or(0.0));
    // this turn and the later ones that worked on the same conversation and folder, oldest first: for each file, the
    // earliest kept state is the one from before this turn
    let mut turns: Vec<(String, Value)> = all()
        .into_iter()
        .filter(|(_, o)| o["conversation"] == conv && o["workspace"].as_str() == Some(ws.as_str()) && o["t"].as_f64().unwrap_or(0.0) >= t0)
        .collect();
    turns.sort_by(|a, b| a.1["t"].as_f64().unwrap_or(0.0).partial_cmp(&b.1["t"].as_f64().unwrap_or(0.0)).unwrap_or(std::cmp::Ordering::Equal));
    let wanted = |rel: &str| only.is_none_or(|o| o.iter().any(|p| key(p) == key(rel)));
    let mut plan: Vec<(String, String, Value)> = vec![]; // (key, checkpoint id, file entry)
    for (tid, o) in &turns {
        for f in o["files"].as_array().into_iter().flatten() {
            let rel = f["path"].as_str().unwrap_or("");
            if wanted(rel) && !plan.iter().any(|(k, _, _)| *k == key(rel)) {
                plan.push((key(rel), tid.clone(), f.clone()));
            }
        }
    }
    if plan.is_empty() {
        return Err("Nothing to put back.".into());
    }
    if let Some((_, _, f)) = plan.iter().find(|(_, _, f)| f["too_big"] == true) {
        return Err(format!("{} was too big to keep, so it can't be put back.", f["path"].as_str().unwrap_or("?")));
    }
    // the files as they are now, so this can be undone
    let backup = format!("r{}", sys::hex_id(10));
    std::fs::create_dir_all(root().join(&backup)).map_err(|e| e.to_string())?;
    let mut kept = vec![];
    for (i, (_, _, f)) in plan.iter().enumerate() {
        let rel = f["path"].as_str().unwrap_or("");
        kept.push(keep(&backup, i, rel, &Path::new(&ws).join(rel)).map_err(|e| format!("Couldn't save {rel} before putting it back: {e}"))?);
    }
    write_manifest(&backup, &json!({"turn": backup, "conversation": conv, "workspace": ws, "t": sys::now(), "files": kept, "revert_of": id}))
        .map_err(|e| e.to_string())?;
    let mut restored = vec![];
    let mut failed = vec![];
    for (_, tid, f) in &plan {
        let rel = f["path"].as_str().unwrap_or("");
        let p = Path::new(&ws).join(rel);
        let r = match before_bytes(tid, f) {
            Some(bytes) => p.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| std::fs::write(&p, bytes)),
            None if f["existed"] == true => Err(std::io::Error::other("its kept copy is missing")),
            None => match std::fs::remove_file(&p) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            },
        };
        match r {
            Ok(()) => restored.push(rel.to_string()),
            Err(e) => failed.push(format!("{rel}: {e}")),
        }
    }
    if only.is_none() {
        let mut m = m;
        m["reverted_at"] = json!(sys::now());
        let _ = write_manifest(id, &m);
    }
    sys::log(&format!("checkpoints: put back {} file(s) from before turn {id}", restored.len()));
    if !failed.is_empty() {
        return Err(format!("Some files couldn't be put back: {}. The others were. (Undo is checkpoint {backup}.)", failed.join("; ")));
    }
    Ok(json!({"restored": restored, "backup": backup}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keys_and_ids() {
        if cfg!(windows) {
            assert_eq!(key(".\\Source\\A.cpp"), key("source/a.cpp"));
        } else {
            assert_eq!(key("./src/a.cpp"), key("src/a.cpp"));
            assert_ne!(key("Source/A.cpp"), key("source/a.cpp"));
        }
        assert!(valid_id("abc_12-3"));
        assert!(!valid_id("../x"));
        let (p, m, d) = diff_text("a.txt", b"one\ntwo\n", b"one\n2\nthree\n");
        assert_eq!((p, m), (2, 1));
        assert!(d.unwrap().contains("+three"));
    }
}
