//! The companion's memory: plain JSON files under <data>/mind/, every one readable and editable by the user
//! (Settings -> Memory).
//!
//!   memories.json    standing memories: short facts ({id, text, pinned, secret, t, source})
//!   knowledge.json   titled notes ({id, title, content, category, secret, t, source})
//!   journal.json     one recap per day, written by the reflection pass
//!   thoughts.json    the private one-line thoughts before each reply (most recent THOUGHTS_KEEP)
//!   conversations/   the conversations, one file each (conversations.rs)
//!
//! Secret entries keep their text in the credential store ("memory.<id>"), never on disk, never in Discord context
//! (guard.rs), and are scrubbed from anything sent out. Locally the companion still knows them.
//! Mind-map node ids: "mem:<id>", "kb:<id>", "journal:<date>", "thought:<id>".

use crate::{embeddings, events, keystore, paths, sys};
use regex::Regex;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex};

pub const THOUGHTS_KEEP: usize = 200;
pub const HISTORY_KEEP: usize = 400;
pub const SECRET_PLACEHOLDER: &str = "(secret -- stored in the credential store)";
static LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));

fn file(name: &str) -> std::path::PathBuf {
    paths::mind_dir().join(name)
}

fn read(name: &str) -> Vec<Value> {
    std::fs::read_to_string(file(name)).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).and_then(|v| v.as_array().cloned()).unwrap_or_default()
}

fn write(name: &str, data: &[Value]) {
    let _ = paths::write_atomic(&file(name), &serde_json::to_string_pretty(&Value::Array(data.to_vec())).unwrap());
}

fn new_id() -> String {
    sys::hex_id(10)
}

fn sv<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}
fn bv(v: &Value, k: &str) -> bool {
    v.get(k).and_then(Value::as_bool).unwrap_or(false)
}

fn collapse(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn cut(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

// ---------------------------------------------------------------- secrets
/// Move a secret entry's text into the key store. Err (and nothing replaced) if the store won't take it, so a secret
/// is never swapped for the placeholder with its text gone (the Pi's store is read-only, for one).
fn hide(mut entry: Value, field: &str) -> Result<Value, String> {
    if bv(&entry, "secret") && !sv(&entry, field).is_empty() && sv(&entry, field) != SECRET_PLACEHOLDER {
        keystore::set_secret(&format!("{}{}", keystore::MEMORY_PREFIX, sv(&entry, "id")), sv(&entry, field))
            .map_err(|e| format!("This can't be kept secret here: {e}"))?;
        entry[field] = json!(SECRET_PLACEHOLDER);
    }
    Ok(entry)
}

fn reveal(entry: &Value, field: &str) -> Value {
    let mut e = entry.clone();
    if bv(entry, "secret") {
        e[field] = json!(keystore::get_secret(&format!("{}{}", keystore::MEMORY_PREFIX, sv(entry, "id"))));
    }
    e
}

// ---------------------------------------------------------------- standing memories
pub fn memories(reveal_secrets: bool) -> Vec<Value> {
    let items = read("memories.json");
    if reveal_secrets { items.iter().map(|m| reveal(m, "text")).collect() } else { items }
}

pub fn add_memory(text: &str, pinned: bool, secret: bool, source: &str) -> Result<Value, String> {
    let text = collapse(text);
    if text.is_empty() {
        return Err("a memory needs some text".into());
    }
    let entry = {
        let _g = LOCK.lock().unwrap();
        let mut items = read("memories.json");
        if let Some(m) = items.iter().find(|m| !bv(m, "secret") && sv(m, "text").to_lowercase() == text.to_lowercase()) {
            return Ok(m.clone());
        }
        let e = hide(
            json!({"id": new_id(), "text": cut(&text, 600), "pinned": pinned, "secret": secret, "t": sys::now(), "source": source}),
            "text",
        )?;
        items.push(e.clone());
        write("memories.json", &items);
        e
    };
    let title = if secret { "(secret)".to_string() } else { cut(&text, 60) };
    events::emit("form", json!({"id": format!("mem:{}", sv(&entry, "id")), "store": "memory", "title": title}));
    Ok(entry)
}

pub fn update_memory(mid: &str, fields: &Value) -> Option<Value> {
    update_entry("memories.json", mid, fields, &["text", "pinned", "secret"], "text")
}

pub fn delete_memory(mid: &str) -> bool {
    delete_entry("memories.json", mid)
}

fn update_entry(store: &str, id: &str, fields: &Value, allowed: &[&str], field: &str) -> Option<Value> {
    let _g = LOCK.lock().unwrap();
    let mut items = read(store);
    let i = items.iter().position(|e| sv(e, "id") == id)?;
    let mut e = items[i].clone();
    let was_secret = bv(&e, "secret");
    let key = format!("{}{}", keystore::MEMORY_PREFIX, id);
    if was_secret && fields.get(field).is_none() {
        e[field] = json!(keystore::get_secret(&key));
    }
    for k in allowed {
        if let Some(v) = fields.get(*k) {
            e[*k] = v.clone();
        }
    }
    // made secret where secrets can't be kept: leave the entry as it was
    let e = hide(e, field).ok()?;
    if was_secret && !bv(&e, "secret") {
        let _ = keystore::set_secret(&key, "");
    }
    items[i] = e;
    write(store, &items);
    Some(items[i].clone())
}

fn delete_entry(store: &str, id: &str) -> bool {
    let _g = LOCK.lock().unwrap();
    let items = read(store);
    let Some(gone) = items.iter().find(|e| sv(e, "id") == id) else { return false };
    if bv(gone, "secret") {
        let _ = keystore::set_secret(&format!("{}{}", keystore::MEMORY_PREFIX, id), "");
    }
    let keep: Vec<Value> = items.iter().filter(|e| sv(e, "id") != id).cloned().collect();
    write(store, &keep);
    true
}

// ---------------------------------------------------------------- knowledge
pub fn knowledge(reveal_secrets: bool) -> Vec<Value> {
    let items = read("knowledge.json");
    if reveal_secrets { items.iter().map(|k| reveal(k, "content")).collect() } else { items }
}

pub fn add_knowledge(title: &str, content: &str, category: &str, secret: bool, source: &str) -> Result<Value, String> {
    let (title, content) = (title.trim(), content.trim());
    if title.is_empty() || content.is_empty() {
        return Err("a note needs a title and some content".into());
    }
    let entry = {
        let _g = LOCK.lock().unwrap();
        let mut items = read("knowledge.json");
        let e = hide(
            json!({"id": new_id(), "title": cut(title, 120), "content": cut(content, 6000), "category": cut(category, 40),
                   "secret": secret, "t": sys::now(), "source": source}),
            "content",
        )?;
        items.push(e.clone());
        write("knowledge.json", &items);
        e
    };
    events::emit("form", json!({"id": format!("kb:{}", sv(&entry, "id")), "store": "kb", "title": cut(title, 60)}));
    Ok(entry)
}

pub fn update_knowledge(kid: &str, fields: &Value) -> Option<Value> {
    update_entry("knowledge.json", kid, fields, &["title", "content", "category", "secret"], "content")
}

pub fn delete_knowledge(kid: &str) -> bool {
    delete_entry("knowledge.json", kid)
}

// ---------------------------------------------------------------- journal & thoughts
pub fn journal() -> Vec<Value> {
    read("journal.json")
}

pub fn write_journal(text: &str) {
    let date = chrono::Local::now().format("%Y-%m-%d").to_string();
    let _g = LOCK.lock().unwrap();
    let mut days = read("journal.json");
    if let Some(d) = days.iter_mut().find(|d| sv(d, "date") == date) {
        let joined = format!("{}\n{}", sv(d, "text"), text);
        let joined = joined.trim();
        let n = joined.chars().count();
        d["text"] = json!(joined.chars().skip(n.saturating_sub(4000)).collect::<String>());
    } else {
        days.push(json!({"date": date, "text": cut(text.trim(), 4000)}));
    }
    write("journal.json", &days);
}

pub fn delete_journal(date: &str) {
    let _g = LOCK.lock().unwrap();
    let days: Vec<Value> = read("journal.json").into_iter().filter(|d| sv(d, "date") != date).collect();
    write("journal.json", &days);
}

pub fn thoughts() -> Vec<Value> {
    read("thoughts.json")
}

pub fn add_thought(text: &str, source: &str) -> Value {
    let entry = json!({"id": new_id(), "text": cut(text.trim(), 300), "t": sys::now(), "source": source});
    {
        let _g = LOCK.lock().unwrap();
        let mut items = read("thoughts.json");
        items.push(entry.clone());
        let n = items.len();
        write("thoughts.json", &items[n.saturating_sub(THOUGHTS_KEEP)..]);
    }
    events::emit("thought", json!({"id": format!("thought:{}", sv(&entry, "id")), "source": source, "text": entry["text"]}));
    entry
}

pub fn delete_thought(id: &str) -> bool {
    delete_entry("thoughts.json", id)
}

pub fn clear_thoughts() {
    let _g = LOCK.lock().unwrap();
    write("thoughts.json", &[]);
}

// ---------------------------------------------------------------- conversation
// Each conversation has its own history (conversations.rs); these read and write the active one.
pub fn history() -> Vec<Value> {
    crate::conversations::messages(&crate::conversations::active_id())
}

pub fn clear_history() {
    crate::conversations::clear(&crate::conversations::active_id());
}

/// The "embedding" section of settings (off by default until a host is chosen), same
/// shape as the Lumi server's own embeddings config: enabled / model / hosts.
fn embed_cfg() -> Value {
    crate::settings::load().get("embedding").cloned().unwrap_or(json!({}))
}

// ---------------------------------------------------------------- recall
pub static STOP: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    "a an the and or but if then so to of in on at by for with from as is are was were be been being it its \
this that these those i you he she we they me my your our their them him his her hers what which who whom how why when where \
do does did done have has had not no yes can could would should will just about into over than too very also there \
here some any all more most much many get got make made like want need know think really one two lot thing things \
please okay ok hey hi"
        .split_whitespace()
        .collect()
});

static TERM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[a-z0-9][a-z0-9_'+#.\-]{1,}").unwrap());

pub fn terms(text: &str) -> HashSet<String> {
    let low = text.to_lowercase();
    TERM.find_iter(&low).map(|m| m.as_str().to_string()).filter(|w| !STOP.contains(w.as_str()) && w.chars().count() > 2).collect()
}

/// How often a node has been recalled before, as a small ranking bonus (same shape as the mind map's importance weight).
fn recall_boost(node_id: &str) -> f64 {
    let counts = events::recall_counts();
    let times = counts.get(node_id).map(|x| x.0).unwrap_or(0) as f64;
    0.5 * (times.ln_1p() / 20f64.ln_1p()).min(1.0)
}

/// How many of the newest unpinned memories every system prompt carries (pinned ones are always in it).
pub const STANDING_KEEP: usize = 40;

/// The memories every system prompt carries word for word: all pinned ones and the newest STANDING_KEEP of the rest,
/// in the order they were saved. The others are only seen when recall finds them.
pub fn standing(items: Vec<Value>) -> Vec<Value> {
    let mut old = items.iter().filter(|m| !bv(m, "pinned")).count().saturating_sub(STANDING_KEEP);
    items
        .into_iter()
        .filter(|m| {
            if bv(m, "pinned") {
                return true;
            }
            if old > 0 {
                old -= 1;
                return false;
            }
            true
        })
        .collect()
}

/// The recall nodes ("mem:<id>") of the memories that are in the system prompt already.
pub fn standing_nodes(include_secret: bool) -> HashSet<String> {
    let items = memories(false).into_iter().filter(|m| include_secret || !bv(m, "secret")).collect();
    standing(items).iter().map(|m| format!("mem:{}", sv(m, "id"))).collect()
}

/// The memories, notes and journal days most related to `query`. Emits one recall event per store, so the map lights
/// the stars that were used. `skip`: nodes the model has in front of it already (standing_nodes, or recalled earlier
/// in the conversation); they take none of the `limit` places.
pub fn recall(query: &str, limit: usize, include_secret: bool, skip: &HashSet<String>) -> Vec<Value> {
    // Vector path first when an embedding host is up (bench: word overlap missed
    // most journal queries the vectors caught); the overlap scoring below stays as
    // the floor -- no host, no change in behaviour.
    if let Some(picked) = recall_by_embedding(query, limit, include_secret, skip) {
        return picked;
    }
    let q = terms(query);
    let overlap = |t: &str| q.intersection(&terms(t)).count() as f64;
    let mut out: Vec<(f64, Value)> = vec![];
    for m in memories(true) {
        if bv(&m, "secret") && !include_secret {
            continue;
        }
        let node = format!("mem:{}", sv(&m, "id"));
        // the boosts only rank what matches: having been recalled before (or pinned) isn't being related to this
        let related = overlap(sv(&m, "text"));
        if related > 0.0 && !skip.contains(&node) {
            let score = related + if bv(&m, "pinned") { 0.5 } else { 0.0 } + recall_boost(&node);
            out.push((score, json!({"node": node, "store": "memory", "text": sv(&m, "text"), "secret": bv(&m, "secret")})));
        }
    }
    for k in knowledge(true) {
        if bv(&k, "secret") && !include_secret {
            continue;
        }
        let node = format!("kb:{}", sv(&k, "id"));
        let content = sv(&k, "content");
        let score = 2.0 * overlap(sv(&k, "title")) + overlap(&cut(content, 2000)) + recall_boost(&node);
        if score > 1.0 && !skip.contains(&node) {
            out.push((score, json!({"node": node, "store": "kb", "title": sv(&k, "title"),
                                    "text": cut(content, 1200), "secret": bv(&k, "secret")})));
        }
    }
    let j = journal();
    for d in &j[j.len().saturating_sub(30)..] {
        let score = overlap(sv(d, "text"));
        let node = format!("journal:{}", sv(d, "date"));
        if score > 1.0 && !skip.contains(&node) {
            out.push((score - 0.5, json!({"node": node, "store": "journal", "title": sv(d, "date"), "text": cut(sv(d, "text"), 600)})));
        }
    }
    out.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    let picked: Vec<Value> = out.into_iter().take(limit).map(|x| x.1).collect();
    for store in ["memory", "kb", "journal"] {
        let ids: Vec<&Value> = picked.iter().filter(|p| p["store"] == store).map(|p| &p["node"]).collect();
        if !ids.is_empty() {
            let titles: Vec<&str> = picked.iter().filter(|p| p["store"] == store && !bv(p, "secret")).map(|p| sv(p, "title")).collect();
            events::emit("recall", json!({"store": store, "ids": ids, "titles": titles}));
        }
    }
    picked
}

/// The embedding-first path for recall(): rank memories/KB/journal by cosine
/// similarity and build the same result shape the overlap path returns (same store
/// tags, same node ids for the mind map, same recall events so the map lights the
/// stars that were used). Returns None when embeddings are unavailable so the
/// overlap path takes over.
fn recall_by_embedding(query: &str, limit: usize, include_secret: bool, skip: &HashSet<String>) -> Option<Vec<Value>> {
    let cfg = embed_cfg();
    if !cfg.get("enabled").and_then(Value::as_bool).unwrap_or(false) {
        return None;
    }
    let mut texts: HashMap<String, String> = HashMap::new();
    let mut secret: HashSet<String> = HashSet::new();
    let mut add = |node: String, text: String, hidden: bool| {
        if skip.contains(&node) || (hidden && !include_secret) {
            return;
        }
        if hidden {
            secret.insert(node.clone());
        }
        texts.insert(node, text);
    };
    for m in memories(include_secret) {
        add(format!("mem:{}", sv(&m, "id")), sv(&m, "text").to_string(), bv(&m, "secret"));
    }
    for k in knowledge(include_secret) {
        add(format!("kb:{}", sv(&k, "id")), format!("{}\n{}", sv(&k, "title"), cut(sv(&k, "content"), 2000)), bv(&k, "secret"));
    }
    for d in journal().iter().rev().take(30) {
        add(format!("journal:{}", sv(d, "date")), sv(d, "text").to_string(), false);
    }
    let ranked = embeddings::rank(&cfg, query, &texts, limit.max(1))?;
    let mut picked: Vec<Value> = vec![];
    for node in ranked {
        if picked.len() >= limit { break; }
        let text = texts.get(&node).cloned().unwrap_or_default();
        let (store, title) = match node.split_once(':') {
            Some(("mem", _)) => ("memory", ""),
            Some(("kb", _)) => ("kb", text.lines().next().unwrap_or("")),
            Some(("journal", _)) => ("journal", text.lines().next().unwrap_or("")),
            _ => continue,
        };
        let entry = if store == "memory" {
            json!({"node": node, "store": store, "text": text, "secret": secret.contains(&node)})
        } else {
            json!({"node": node, "store": store, "title": title, "text": cut(&text, 1200), "secret": secret.contains(&node)})
        };
        picked.push(entry);
    }
    for store in ["memory", "kb", "journal"] {
        let ids: Vec<&Value> = picked.iter().filter(|p| p["store"] == store).map(|p| &p["node"]).collect();
        if !ids.is_empty() {
            let titles: Vec<&str> = picked.iter().filter(|p| p["store"] == store && !bv(p, "secret")).map(|p| sv(p, "title")).collect();
            events::emit("recall", json!({"store": store, "ids": ids, "titles": titles}));
        }
    }
    Some(picked)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mem(i: usize, pinned: bool) -> Value {
        json!({"id": format!("m{i}"), "text": format!("fact number {i}"), "pinned": pinned})
    }

    #[test]
    fn pinned_memories_always_stand_and_the_newest_of_the_rest() {
        // two pinned ones at the very start, then 60 others
        let items: Vec<Value> = (0..62).map(|i| mem(i, i < 2)).collect();
        let ids: Vec<String> = standing(items).iter().map(|m| sv(m, "id").to_string()).collect();
        assert_eq!(ids.len(), 2 + STANDING_KEEP);
        assert_eq!(&ids[..3], ["m0", "m1", "m22"], "pinned kept, in the order they were saved");
        assert_eq!(ids.last().unwrap(), "m61");
        assert_eq!(standing((0..5).map(|i| mem(i, false)).collect()).len(), 5);
    }

    #[test]
    fn recall_reaches_old_memories_and_spends_no_place_on_ones_already_known() {
        // a character of its own, so nothing else reads or writes these files
        let who = format!("t-recall-{}", sys::hex_id(6));
        paths::pin_character(Some(who));
        write("memories.json", &(0..60).map(|i| {
            let text = if i == 3 { "the telescope is stored in the garage".to_string() } else { format!("telescope note {i}") };
            json!({"id": format!("m{i}"), "text": text, "pinned": i < 2})
        }).collect::<Vec<_>>());
        let known = standing_nodes(true);
        assert!(known.contains("mem:m0") && known.contains("mem:m59") && !known.contains("mem:m3"));
        let got = recall("where is the telescope stored? garage?", 6, true, &known);
        assert_eq!(got.len(), 6, "every place goes to something the prompt doesn't have");
        assert_eq!(got[0]["node"], "mem:m3");
        assert!(got.iter().all(|r| !known.contains(sv(r, "node"))));
        // nothing related is nothing, whatever is pinned
        assert!(recall("completely unrelated words", 6, true, &HashSet::new()).is_empty());
        let _ = std::fs::remove_dir_all(paths::mind_dir());
        paths::pin_character(None);
    }
}
