//! Conversations ("sessions"): separate chats, each with its own history, listed in the chat's sidebar.
//!
//!   <mind>/conversations/index.json   {"active": id, "items": [{id, title, created_at, updated_at, count, workspace}]}
//!   <mind>/conversations/<id>.json    the messages of one conversation (most recent HISTORY_KEEP)
//!   <mind>/conversations/<id>.summary.json   {text, upto, covered, at}: what compaction (agent::compact) wrote
//!                                     about the messages up to time `upto`, which the model then reads instead
//!
//! Every conversation remembers the folder it was working in; switching back to it restores that folder. A turn
//! always writes to the conversation it started in, even if the user switches mid-turn (turns.rs). The single history of
//! earlier versions becomes the first conversation (nothing is lost). Memories, notes and the personality are
//! shared by all conversations: it is the same companion in each.

use crate::mind_store::HISTORY_KEEP;
use crate::{paths, settings, sys};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Mutex;

static LOCK: Mutex<()> = Mutex::new(());
const TITLE_CHARS: usize = 60;

fn dir() -> PathBuf {
    let d = paths::mind_dir().join("conversations");
    let _ = std::fs::create_dir_all(&d);
    d
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 32 && id.bytes().all(|c| c.is_ascii_alphanumeric())
}

fn read_index() -> Value {
    let raw: Value = std::fs::read_to_string(dir().join("index.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
    if raw.is_object() { raw } else { migrate() }
}

fn write_index(ix: &Value) {
    let _ = paths::write_atomic(&dir().join("index.json"), &serde_json::to_string_pretty(ix).unwrap());
}

fn read_msgs(id: &str) -> Vec<Value> {
    if !valid_id(id) {
        return vec![];
    }
    std::fs::read_to_string(dir().join(format!("{id}.json"))).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).and_then(|v| v.as_array().cloned()).unwrap_or_default()
}

fn write_msgs(id: &str, msgs: &[Value]) {
    let n = msgs.len();
    let _ = paths::write_atomic(&dir().join(format!("{id}.json")), &serde_json::to_string_pretty(&Value::Array(msgs[n.saturating_sub(HISTORY_KEEP)..].to_vec())).unwrap());
}

/// Replies keep their tool transcript ("work", agent.rs) only this many back: later turns replay at most a few, and
/// the whole file is rewritten on every message.
pub const WORK_KEPT: usize = 6;

fn drop_old_work(msgs: &mut [Value]) {
    let mut seen = 0usize;
    for m in msgs.iter_mut().rev() {
        if m.get("work").is_some_and(|w| !w.is_null()) {
            seen += 1;
            if seen > WORK_KEPT {
                if let Some(o) = m.as_object_mut() {
                    o.remove("work");
                }
            }
        }
    }
}

fn todo_file(id: &str) -> PathBuf {
    dir().join(format!("{id}.todo.json"))
}

/// The conversation's to-do list (the todo tool): [{"text", "status": pending|in_progress|done}], or [].
pub fn todo(id: &str) -> Vec<Value> {
    if !valid_id(id) {
        return vec![];
    }
    std::fs::read_to_string(todo_file(id)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

pub fn set_todo(id: &str, items: &[Value]) -> Result<(), String> {
    if !valid_id(id) {
        return Err("no conversation to keep a to-do list in".into());
    }
    paths::write_atomic(&todo_file(id), &serde_json::to_string_pretty(items).unwrap()).map_err(|e| e.to_string())
}

fn summary_file(id: &str) -> PathBuf {
    dir().join(format!("{id}.summary.json"))
}

/// The compacted summary of a conversation's earlier messages, or Null.
pub fn summary(id: &str) -> Value {
    if !valid_id(id) {
        return Value::Null;
    }
    std::fs::read_to_string(summary_file(id)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null)
}

pub fn set_summary(id: &str, v: &Value) {
    if valid_id(id) {
        let _ = paths::write_atomic(&summary_file(id), &serde_json::to_string_pretty(v).unwrap());
    }
}

fn current_workspace() -> String {
    // a turn keeps to its own folder, even if the window has since opened another conversation
    if let Some(t) = crate::turns::current() {
        return t.workspace.clone();
    }
    settings::s(&settings::load(), &["workspace"]).to_string()
}

/// The workspace the window is working in: the active conversation's folder, falling back to settings when it has
/// none of its own yet. Every endpoint that works on "the workspace" goes through here.
pub fn effective() -> String {
    let ws = {
        let _g = LOCK.lock().unwrap();
        let ix = read_index();
        ix["items"].as_array().into_iter().flatten()
            .find(|i| i["id"] == ix["active"].as_str().unwrap_or(""))
            .and_then(|i| i["workspace"].as_str().filter(|w| !w.is_empty()).map(String::from))
            .unwrap_or_default()
    };
    if !ws.is_empty() {
        return ws;
    }
    settings::s(&settings::load(), &["workspace"]).to_string()
}

/// Set the active conversation's folder. Keeps a copy in settings as the fallback for installs and conversations
/// without one of their own.
pub fn set_workspace(path: &str) {
    let _g = LOCK.lock().unwrap();
    let mut ix = read_index();
    let active = ix["active"].as_str().unwrap_or("").to_string();
    if let Some(item) = ix["items"].as_array_mut().and_then(|a| a.iter_mut().find(|i| i["id"] == active)) {
        item["workspace"] = json!(path);
        write_index(&ix);
    }
    let _ = settings::update(&json!({"workspace": path}));
}

fn new_item(title: &str) -> Value {
    let now = sys::now();
    json!({"id": sys::hex_id(10), "title": title, "created_at": now, "updated_at": now, "count": 0, "workspace": current_workspace(), "named": false})
}

/// What the sidebar says for a conversation that has not been named: its first words.
fn title_from(text: &str) -> String {
    let first = text.split("\n\n[Attached: ").next().unwrap_or("");
    let line: String = first.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= TITLE_CHARS { line } else { format!("{}…", line.chars().take(TITLE_CHARS - 1).collect::<String>().trim_end()) }
}

/// First run of this version: the old single history becomes the first conversation.
fn migrate() -> Value {
    let old_path = paths::mind_dir().join("history.json");
    let old: Vec<Value> = std::fs::read_to_string(&old_path).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).and_then(|v| v.as_array().cloned()).unwrap_or_default();
    let mut item = new_item("New conversation");
    if !old.is_empty() {
        let first_user = old.iter().find(|m| m["role"] == "user").and_then(|m| m["content"].as_str()).unwrap_or("");
        item["title"] = json!(if first_user.is_empty() { "Earlier conversation".to_string() } else { title_from(first_user) });
        item["count"] = json!(old.len());
        item["created_at"] = old[0]["t"].clone();
        item["updated_at"] = old[old.len() - 1]["t"].clone();
        write_msgs(item["id"].as_str().unwrap(), &old);
        let _ = std::fs::rename(&old_path, paths::mind_dir().join("history.before-conversations.json"));
    }
    let ix = json!({"active": item["id"], "items": [item]});
    write_index(&ix);
    ix
}

pub fn active_id() -> String {
    let _g = LOCK.lock().unwrap();
    read_index()["active"].as_str().unwrap_or("").to_string()
}

pub fn list() -> Value {
    let _g = LOCK.lock().unwrap();
    let ix = read_index();
    let mut items = ix["items"].as_array().cloned().unwrap_or_default();
    items.sort_by(|a, b| b["updated_at"].as_f64().unwrap_or(0.0).partial_cmp(&a["updated_at"].as_f64().unwrap_or(0.0)).unwrap_or(std::cmp::Ordering::Equal));
    json!({"active": ix["active"], "conversations": items})
}

/// A conversation's title ("" if there is no such conversation).
pub fn title(id: &str) -> String {
    let _g = LOCK.lock().unwrap();
    read_index()["items"].as_array().and_then(|a| a.iter().find(|i| i["id"] == id)).and_then(|i| i["title"].as_str()).unwrap_or("").to_string()
}

/// One index item, or None.
pub fn get_item(id: &str) -> Option<Value> {
    let _g = LOCK.lock().unwrap();
    read_index()["items"].as_array()?.iter().find(|i| i["id"] == id).cloned()
}

#[cfg(feature = "lumi")]
/// A conversation started by a delegation: it lives in the delegating character's list (so it shows in their
/// sidebar, nested under the parent), marked with who delegated it and which character it was delegated to.
pub fn create_delegated(title: &str, parent: &str, by: &str, character: &str) -> Value {
    let _g = LOCK.lock().unwrap();
    let mut ix = read_index();
    let mut item = new_item(title);
    item["named"] = json!(true);
    item["delegated"] = json!({"parent": parent, "by": by, "character": character});
    write_msgs(item["id"].as_str().unwrap(), &[]);
    ix["items"].as_array_mut().unwrap().push(item.clone());
    write_index(&ix);
    item
}
pub fn messages(id: &str) -> Vec<Value> {
    read_msgs(id)
}

/// Add a message to a conversation (the one a turn started in). The first user message names an unnamed one.
pub fn append(id: &str, mut entry: Value) {
    if entry.get("t").and_then(Value::as_f64).is_none() {
        entry["t"] = json!(sys::now());
    }
    let _g = LOCK.lock().unwrap();
    let mut ix = read_index();
    let Some(item) = ix["items"].as_array_mut().and_then(|a| a.iter_mut().find(|i| i["id"] == id)) else { return };
    let mut msgs = read_msgs(id);
    if !item["named"].as_bool().unwrap_or(false) && entry["role"] == "user" && !msgs.iter().any(|m| m["role"] == "user") {
        item["title"] = json!(title_from(entry["content"].as_str().unwrap_or("")));
    }
    let with_work = entry.get("work").is_some_and(|w| !w.is_null());
    msgs.push(entry);
    if with_work {
        drop_old_work(&mut msgs);
    }
    item["count"] = json!(msgs.len());
    item["updated_at"] = json!(sys::now());
    let ws = current_workspace();
    if !ws.is_empty() {
        item["workspace"] = json!(ws);
    }
    write_msgs(id, &msgs);
    write_index(&ix);
}

/// Save how far a running turn has got: its reply so far, the tools it has used and its thinking, as an assistant
/// message marked {"partial": <turn id>}. Each call replaces the last one. When the turn ends, end_partial takes it
/// out before the finished reply goes in; if the app closes first, it stays, so the work isn't lost.
pub fn set_partial(id: &str, turn: &str, mut entry: Value) {
    entry["role"] = json!("assistant");
    entry["partial"] = json!(turn);
    if entry.get("t").and_then(Value::as_f64).is_none() {
        entry["t"] = json!(sys::now());
    }
    let _g = LOCK.lock().unwrap();
    let mut ix = read_index();
    let Some(item) = ix["items"].as_array_mut().and_then(|a| a.iter_mut().find(|i| i["id"] == id)) else { return };
    let mut msgs = read_msgs(id);
    match msgs.iter_mut().rev().find(|m| m["partial"] == turn) {
        Some(m) => *m = entry,
        None => msgs.push(entry),
    }
    item["count"] = json!(msgs.len());
    item["updated_at"] = json!(sys::now());
    write_msgs(id, &msgs);
    write_index(&ix);
}

/// Take a turn's saved progress out (it is about to be replaced by the finished reply). Returns it, if there was one.
pub fn end_partial(id: &str, turn: &str) -> Option<Value> {
    let _g = LOCK.lock().unwrap();
    let mut ix = read_index();
    let item = ix["items"].as_array_mut().and_then(|a| a.iter_mut().find(|i| i["id"] == id))?;
    let mut msgs = read_msgs(id);
    let at = msgs.iter().rposition(|m| m["partial"] == turn)?;
    let mut gone = msgs.remove(at);
    item["count"] = json!(msgs.len());
    write_msgs(id, &msgs);
    write_index(&ix);
    if let Some(o) = gone.as_object_mut() {
        o.remove("partial");
        o.remove("running");
    }
    Some(gone)
}

pub fn clear(id: &str) {
    let _g = LOCK.lock().unwrap();
    let mut ix = read_index();
    if let Some(item) = ix["items"].as_array_mut().and_then(|a| a.iter_mut().find(|i| i["id"] == id)) {
        item["count"] = json!(0);
        write_msgs(id, &[]);
        let _ = std::fs::remove_file(summary_file(id));
    let _ = std::fs::remove_file(todo_file(id));
        write_index(&ix);
    }
}

/// A fresh conversation, made the active one. An empty active conversation is reused rather than piling up.
pub fn create() -> Value {
    let _g = LOCK.lock().unwrap();
    let mut ix = read_index();
    let active = ix["active"].as_str().unwrap_or("").to_string();
    if let Some(item) = ix["items"].as_array_mut().and_then(|a| a.iter_mut().find(|i| i["id"] == active.as_str())) {
        if item["count"].as_u64().unwrap_or(0) == 0 {
            item["workspace"] = json!(current_workspace());
            item["updated_at"] = json!(sys::now());
            let out = item.clone();
            write_index(&ix);
            return out;
        }
    }
    let item = new_item("New conversation");
    write_msgs(item["id"].as_str().unwrap(), &[]);
    ix["items"].as_array_mut().unwrap().push(item.clone());
    ix["active"] = item["id"].clone();
    write_index(&ix);
    item
}

/// Make a conversation the active one. Returns it (with the folder it was working in).
pub fn activate(id: &str) -> Option<Value> {
    let _g = LOCK.lock().unwrap();
    let mut ix = read_index();
    let item = ix["items"].as_array()?.iter().find(|i| i["id"] == id)?.clone();
    ix["active"] = json!(id);
    write_index(&ix);
    Some(item)
}

pub fn rename(id: &str, title: &str) -> Result<Value, String> {
    let title: String = title.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(80).collect();
    if title.is_empty() {
        return Err("Give the conversation a name.".into());
    }
    let _g = LOCK.lock().unwrap();
    let mut ix = read_index();
    let item = ix["items"].as_array_mut().and_then(|a| a.iter_mut().find(|i| i["id"] == id)).ok_or("no such conversation")?;
    item["title"] = json!(title);
    item["named"] = json!(true);
    let out = item.clone();
    write_index(&ix);
    Ok(out)
}

/// Delete for good. Deleting the active one switches to the most recent other one (or a fresh one).
pub fn delete(id: &str) -> Result<Value, String> {
    let _g = LOCK.lock().unwrap();
    let mut ix = read_index();
    let items = ix["items"].as_array_mut().ok_or("no conversations")?;
    let before = items.len();
    items.retain(|i| i["id"] != id);
    if items.len() == before {
        return Err("no such conversation".into());
    }
    let _ = std::fs::remove_file(dir().join(format!("{id}.json")));
    let _ = std::fs::remove_file(summary_file(id));
    let _ = std::fs::remove_file(todo_file(id));
    if ix["active"] == id {
        let next = ix["items"]
            .as_array()
            .unwrap()
            .iter()
            .max_by(|a, b| a["updated_at"].as_f64().unwrap_or(0.0).partial_cmp(&b["updated_at"].as_f64().unwrap_or(0.0)).unwrap_or(std::cmp::Ordering::Equal))
            .map(|i| i["id"].clone());
        match next {
            Some(n) => ix["active"] = n,
            None => {
                let item = new_item("New conversation");
                write_msgs(item["id"].as_str().unwrap(), &[]);
                ix["active"] = item["id"].clone();
                ix["items"].as_array_mut().unwrap().push(item);
            }
        }
    }
    write_index(&ix);
    Ok(json!({"active": ix["active"]}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn titles() {
        assert_eq!(title_from("  fix the   login bug\n\n[Attached: a.png]"), "fix the login bug");
        assert!(title_from(&"word ".repeat(40)).ends_with('…'));
        assert!(valid_id("abc123"));
        assert!(!valid_id("../x"));
    }
}
