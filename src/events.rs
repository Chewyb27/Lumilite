//! Live mind events: everything the companion thinks or does, as a small rolling feed for the mind map.
//!
//! GET /api/mind/events?since=<id> returns what happened after <id>; the map animates each one.
//!   svc      an HTTP call to another service, out and back (net.rs emits these)
//!   recall   memories pulled into a reply (ids are mind-map node ids); each is tallied for good
//!   form     a new memory / knowledge entry
//!   thought  the one-line private thought before a reply
//!   tool     a tool call, start and end
//!   speak    the voice, start and end;  hear  a chat or Discord message arriving
//!   stream   the reply streaming in, in batches (how many characters, never the text)
//!   agent    Hermes' own events
//! Never carries what anyone SAID: only names, ids, sizes and the companion's own thought lines.

use crate::{paths, sys};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, VecDeque};
use std::sync::{LazyLock, Mutex};

const KEEP: usize = 1000;
const SAVE_EVERY_S: f64 = 30.0;

struct State {
    events: VecDeque<Value>,
    next: u64,
    recalls: Option<HashMap<String, (u64, f64)>>,
    recalls_saved: f64,
}

static STATE: LazyLock<Mutex<State>> =
    LazyLock::new(|| Mutex::new(State { events: VecDeque::new(), next: 1, recalls: None, recalls_saved: 0.0 }));

/// Another character is up: her recall counts are read from her own folder next time.
pub fn reset_character() {
    let mut st = STATE.lock().unwrap();
    st.recalls = None;
    st.events.clear();
}

fn recalls_path() -> std::path::PathBuf {
    paths::mind_dir().join("recalls.json")
}

fn load_recalls(st: &mut State) -> &mut HashMap<String, (u64, f64)> {
    if st.recalls.is_none() {
        let raw: Value = std::fs::read_to_string(recalls_path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(json!({}));
        let mut m = HashMap::new();
        if let Some(o) = raw.as_object() {
            for (k, v) in o {
                let n = v.get(0).and_then(Value::as_u64).unwrap_or(0);
                let t = v.get(1).and_then(Value::as_f64).unwrap_or(0.0);
                m.insert(k.clone(), (n, t));
            }
        }
        st.recalls = Some(m);
    }
    st.recalls.as_mut().unwrap()
}

/// Record one event. A memory's id passed as "id" is kept as "node" ("id" is the event's own number).
pub fn emit(kind: &str, fields: Value) -> Value {
    let mut f: Map<String, Value> = fields.as_object().cloned().unwrap_or_default();
    if let Some(id) = f.remove("id") {
        f.insert("node".into(), id);
    }
    let ids: Vec<String> = if kind == "recall" {
        f.get("ids").and_then(Value::as_array).map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default()
    } else {
        vec![]
    };
    let mut st = STATE.lock().unwrap();
    let mut ev = Map::new();
    ev.insert("id".into(), json!(st.next));
    ev.insert("at".into(), json!(sys::round3(sys::now())));
    ev.insert("kind".into(), json!(kind));
    ev.extend(f);
    st.next += 1;
    let ev = Value::Object(ev);
    st.events.push_back(ev.clone());
    while st.events.len() > KEEP {
        st.events.pop_front();
    }
    if !ids.is_empty() {
        let now = sys::now();
        let tally = load_recalls(&mut st);
        for i in ids {
            let e = tally.entry(i).or_insert((0, now));
            e.0 += 1;
            e.1 = now;
        }
        if now - st.recalls_saved >= SAVE_EVERY_S {
            st.recalls_saved = now;
            let data: Map<String, Value> =
                st.recalls.as_ref().unwrap().iter().map(|(k, (n, t))| (k.clone(), json!([n, t]))).collect();
            let _ = paths::write_atomic(&recalls_path(), &Value::Object(data).to_string());
        }
    }
    ev
}

pub fn recall_counts() -> HashMap<String, (u64, f64)> {
    let mut st = STATE.lock().unwrap();
    load_recalls(&mut st).clone()
}

pub fn since(after: u64, limit: usize) -> Value {
    let st = STATE.lock().unwrap();
    let last = st.events.back().and_then(|e| e["id"].as_u64()).unwrap_or(0);
    let mut out: Vec<Value> = if after > last {
        // a client ahead of us: the app restarted, start over from what's here
        st.events.iter().cloned().collect()
    } else {
        st.events.iter().filter(|e| e["id"].as_u64().unwrap_or(0) > after).cloned().collect()
    };
    if out.len() > limit {
        out = out.split_off(out.len() - limit);
    }
    json!({"last": last, "events": out})
}

/// Hosts the companion talks to, by name and category (the map's outer ring). Our own server is skipped.
pub fn service_for(url: &str) -> Option<(String, &'static str)> {
    if crate::strata::PROBING.with(|p| p.get()) {
        return None;
    }
    let u = url::Url::parse(url).ok()?;
    let host = u.host_str().unwrap_or("").to_lowercase();
    let host = host.trim_matches(['[', ']']).to_string();
    if host.contains("nvidia.com") {
        return Some(("NVIDIA NIM".into(), "llm"));
    }
    if host.contains("fish.audio") {
        return Some(("Fish Audio".into(), "voice"));
    }
    if host.contains("discord") {
        return Some(("Discord".into(), "social"));
    }
    if host.ends_with("duckduckgo.com") {
        return Some(("DuckDuckGo".into(), "other"));
    }
    if host.contains("huggingface") || host.contains("hf.co") {
        return Some(("Hugging Face".into(), "other"));
    }
    let local = matches!(host.as_str(), "127.0.0.1" | "localhost" | "::1");
    let port = u.port_or_known_default().unwrap_or(0);
    if local && port == crate::server::port() {
        return None;
    }
    // Strata, on any port and any device: it answers /metrics in its own shape (probed once, remembered)
    if (local || url.contains("/v1/")) && crate::strata::is_strata_at(&format!("{}://{}", u.scheme(), u.host_str().map(|h| match u.port() { Some(p) => format!("{h}:{p}"), None => h.to_string() }).unwrap_or_default())) {
        return Some(("Strata".into(), "llm"));
    }
    if local {
        return Some(match port {
            11434 => ("Ollama".into(), "llm"),
            8080 => ("llama.cpp".into(), "llm"),
            1234 => ("LM Studio".into(), "llm"),
            9119 => ("Hermes".into(), "agent"),
            p if p == crate::voice::service_port() => ("Chatterbox".into(), "voice"),
            p => (format!("localhost:{p}"), "other"),
        });
    }
    let cat = if url.contains("/chat/completions") { "llm" } else { "other" };
    Some((if host.is_empty() { "service".into() } else { host }, cat))
}

#[cfg(test)]
pub fn reset() {
    let mut st = STATE.lock().unwrap();
    st.events.clear();
    st.recalls = None;
    st.recalls_saved = 0.0;
}
