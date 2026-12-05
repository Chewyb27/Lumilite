//! Previous designed voices, kept per character so designing a new one never destroys the old one.
//! The current voice is voices\reference.wav (with voices\reference.json recording the description that
//! made it); older ones live in voices\history\<id>.wav with a matching <id>.json. At most MAX_KEPT are
//! kept; the oldest is dropped when a new one is kept.

use crate::paths;
use serde_json::{Value, json};
use std::path::PathBuf;

const MAX_KEPT: usize = 5;

fn dir() -> PathBuf {
    let d = paths::char_sub("voices").join("history");
    let _ = std::fs::create_dir_all(&d);
    d
}

fn current_wav() -> PathBuf {
    paths::char_sub("voices").join("reference.wav")
}

fn current_json() -> PathBuf {
    paths::char_sub("voices").join("reference.json")
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 40 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

fn entry_path(id: &str) -> PathBuf {
    dir().join(format!("{id}.wav"))
}

fn sidecar_path(id: &str) -> PathBuf {
    dir().join(format!("{id}.json"))
}

fn read_json(p: &PathBuf) -> Value {
    std::fs::read_to_string(p).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(json!({}))
}

fn new_id() -> String {
    let base = chrono::Utc::now().timestamp_millis().to_string();
    let mut id = base.clone();
    let mut n = 2;
    while entry_path(&id).exists() {
        id = format!("{base}-{n}");
        n += 1;
    }
    id
}

/// Move the current reference.wav into history (if any). Called before a newly designed voice takes
/// its place. Prunes to MAX_KEPT.
pub fn keep_current() -> Result<(), String> {
    let cur = current_wav();
    if !cur.is_file() {
        return Ok(());
    }
    let id = new_id();
    std::fs::rename(&cur, entry_path(&id)).map_err(|e| e.to_string())?;
    let side = current_json();
    if side.is_file() {
        let _ = std::fs::rename(&side, sidecar_path(&id));
    } else {
        let meta = json!({"prompt": "", "created": chrono::Utc::now().timestamp_millis()});
        let _ = std::fs::write(sidecar_path(&id), serde_json::to_string_pretty(&meta).unwrap());
    }
    prune();
    Ok(())
}

/// Record the description that made the current reference.wav (called when a designed voice is kept).
pub fn record_current(prompt: &str) {
    let meta = json!({"prompt": prompt, "created": chrono::Utc::now().timestamp_millis()});
    let _ = std::fs::write(current_json(), serde_json::to_string_pretty(&meta).unwrap());
}

fn prune() {
    let mut entries = list_raw();
    entries.sort_by(|a, b| a.0.cmp(&b.0)); // oldest first (ids start with a millisecond timestamp)
    while entries.len() > MAX_KEPT {
        let (id, _) = entries.remove(0);
        let _ = std::fs::remove_file(entry_path(&id));
        let _ = std::fs::remove_file(sidecar_path(&id));
    }
}

fn list_raw() -> Vec<(String, Value)> {
    let mut out = vec![];
    if let Ok(rd) = std::fs::read_dir(dir()) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if let Some(id) = name.strip_suffix(".wav") {
                if valid_id(id) {
                    out.push((id.to_string(), read_json(&sidecar_path(id))));
                }
            }
        }
    }
    out
}

/// Newest first.
pub fn list() -> Value {
    let mut entries = list_raw();
    entries.sort_by(|a, b| b.0.cmp(&a.0));
    let items: Vec<Value> = entries
        .into_iter()
        .map(|(id, meta)| {
            let bytes = std::fs::metadata(entry_path(&id)).map(|m| m.len()).unwrap_or(0);
            json!({"id": id, "prompt": meta["prompt"].as_str().unwrap_or(""),
                   "created": meta["created"].as_i64().unwrap_or(0), "bytes": bytes})
        })
        .collect();
    json!({"voices": items, "max": MAX_KEPT})
}

pub fn path(id: &str) -> Option<PathBuf> {
    if !valid_id(id) {
        return None;
    }
    let p = entry_path(id);
    p.is_file().then_some(p)
}

/// Make a history entry the current voice. The current one (if any) takes its place in history.
pub fn use_entry(id: &str) -> Result<(), String> {
    if !valid_id(id) {
        return Err("No such voice.".into());
    }
    let chosen = entry_path(id);
    if !chosen.is_file() {
        return Err("No such voice.".into());
    }
    let cur = current_wav();
    if cur.is_file() {
        let tmp = dir().join(format!("swap-{}.wav", std::process::id()));
        let tmp_json = dir().join(format!("swap-{}.json", std::process::id()));
        std::fs::rename(&cur, &tmp).map_err(|e| e.to_string())?;
        std::fs::rename(&chosen, &cur).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &chosen).map_err(|e| e.to_string())?;
        // the sidecars describe the voices, so they swap along with the wavs
        let cur_json = current_json();
        let chosen_json = sidecar_path(id);
        if cur_json.is_file() {
            let _ = std::fs::rename(&cur_json, &tmp_json);
        }
        if chosen_json.is_file() {
            let _ = std::fs::rename(&chosen_json, &cur_json);
        }
        if tmp_json.is_file() {
            let _ = std::fs::rename(&tmp_json, &chosen_json);
        }
    } else {
        std::fs::rename(&chosen, &cur).map_err(|e| e.to_string())?;
        let chosen_json = sidecar_path(id);
        if chosen_json.is_file() {
            let _ = std::fs::rename(&chosen_json, current_json());
        }
    }
    Ok(())
}

pub fn delete(id: &str) -> Result<(), String> {
    if !valid_id(id) {
        return Err("No such voice.".into());
    }
    let p = entry_path(id);
    if !p.is_file() {
        return Err("No such voice.".into());
    }
    std::fs::remove_file(&p).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(sidecar_path(id));
    Ok(())
}
