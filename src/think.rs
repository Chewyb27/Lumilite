//! How hard a model may think before answering: which levels it takes, and how to ask for one.
//!
//! The levels are read from the model itself wherever that is possible, so the think picker under the chat always
//! offers what the running model understands:
//!   - a GGUF model (Lumilite's own server, or the user's llama-server): its chat template. Qwen4 lists
//!     xhigh/high/low/off, Bonsai 2.5 xhigh/medium/low; a template that only knows enable_thinking is on or off.
//!     Sending a level the template doesn't list makes it throw, so this matters.
//!   - Ollama: the model's capabilities (/api/show); gpt-oss takes low/medium/high, other thinking models on/off.
//!   - OpenRouter: its model list gives each model's supported efforts and whether thinking can be switched off.
//!   - anything else in the cloud: off to high, sent as reasoning_effort (llm.rs stops sending it to a service
//!     that refuses it).
//!
//! Looking a model up can take a moment (a file read, a request), so it happens on a thread and is remembered;
//! until it is known, the provider's usual levels stand in.

use crate::net::{self, Profile};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

/// The levels, lowest first. "on" is the one level of a model that only thinks or doesn't.
pub const ORDER: &[&str] = &["off", "minimal", "low", "on", "medium", "high", "xhigh", "max"];

pub fn label(level: &str) -> &'static str {
    match level {
        "off" => "Off",
        "minimal" => "Minimal",
        "low" => "Low",
        "on" => "On",
        "medium" => "Medium",
        "high" => "High",
        "xhigh" => "Extra high",
        "max" => "Max",
        _ => "On",
    }
}

fn rank(level: &str) -> i32 {
    match level {
        "none" | "off" => 0,
        "minimal" => 1,
        "low" => 2,
        "on" | "medium" => 3,
        "high" => 4,
        "xhigh" => 5,
        "max" => 6,
        _ => 3,
    }
}

fn canon(level: &str) -> Option<&'static str> {
    let l = level.trim().to_lowercase();
    let l = if l == "none" { "off".to_string() } else { l };
    ORDER.iter().find(|o| **o == l).copied()
}

/// How a level travels in the request.
#[derive(Clone, Debug, PartialEq)]
pub enum Wire {
    /// llama.cpp's chat_template_kwargs: enable_thinking, plus reasoning_effort when the template takes one.
    Template { effort: bool },
    /// The OpenAI field reasoning_effort; off is `off` when the service takes one, else the field is left out.
    Effort { off: Option<&'static str> },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Caps {
    /// The levels it thinks at, lowest first (never "off").
    pub levels: Vec<&'static str>,
    /// Whether thinking can be switched off.
    pub can_off: bool,
    pub wire: Wire,
    /// Read from the model (not the provider's usual levels standing in).
    pub known: bool,
}

impl Caps {
    /// Every choice for the picker, off first when there is one.
    pub fn choices(&self) -> Vec<&'static str> {
        let mut v = if self.can_off { vec!["off"] } else { vec![] };
        v.extend(self.levels.iter().copied());
        v
    }

    /// The saved setting as one of these levels: the nearest (a tie goes up). Off where off isn't possible is the
    /// lowest level.
    pub fn level(&self, saved: &str) -> &'static str {
        let want = rank(saved);
        if want == 0 && self.can_off {
            return "off";
        }
        if self.levels.is_empty() {
            return "off";
        }
        if want == 0 {
            return self.levels[0];
        }
        self.levels.iter().min_by_key(|l| ((rank(l) - want).abs(), rank(l) < want)).copied().unwrap()
    }
}

fn sorted(mut v: Vec<&'static str>) -> Vec<&'static str> {
    v.sort_by_key(|l| rank(l));
    v.dedup();
    v
}

/// What a provider usually takes, before (or instead of) asking the model.
pub fn usual(kind: &str, model: &str) -> Caps {
    let m = model.to_lowercase();
    match kind {
        // the known catalog models, so the picker is right before the first look-up finishes
        "local" | "llamacpp" if m.contains("qwen4") => Caps { levels: vec!["low", "high", "xhigh"], can_off: true, wire: Wire::Template { effort: true }, known: false },
        "local" | "llamacpp" => Caps { levels: vec!["on"], can_off: true, wire: Wire::Template { effort: false }, known: false },
        "lmstudio" => Caps { levels: vec!["on"], can_off: true, wire: Wire::Template { effort: false }, known: false },
        "ollama" if m.contains("gpt-oss") => Caps { levels: vec!["low", "medium", "high"], can_off: false, wire: Wire::Effort { off: None }, known: false },
        "ollama" => Caps { levels: vec!["on"], can_off: true, wire: Wire::Effort { off: Some("none") }, known: false },
        _ => Caps { levels: vec!["low", "medium", "high"], can_off: true, wire: Wire::Effort { off: None }, known: false },
    }
}

/// The levels a chat template takes. Templates name theirs in a check like
/// `reasoning_effort not in ('xhigh', 'high', 'low', 'off')`; one that only has enable_thinking is on or off; one that
/// takes reasoning_effort with no list (gpt-oss) gets low/medium/high; one with no thinking at all, none.
pub fn from_template(t: &str) -> Caps {
    let mut levels: Vec<&'static str> = vec![];
    let mut off_listed = false;
    for line in t.lines().filter(|l| l.contains("effort")) {
        for marker in ["not in (", "not in [", " in (", " in ["] {
            if let Some(at) = line.find(marker) {
                let rest = &line[at + marker.len()..];
                let end = rest.find([')', ']']).unwrap_or(rest.len());
                for q in rest[..end].split(',') {
                    match canon(q.trim().trim_matches(['\'', '"'])) {
                        Some("off") => off_listed = true,
                        Some(l) => levels.push(l),
                        None => {}
                    }
                }
                break;
            }
        }
        if !levels.is_empty() {
            break;
        }
    }
    let switch = t.contains("enable_thinking") || t.contains("thinking is defined") || t.contains("if thinking");
    if !levels.is_empty() {
        return Caps { levels: sorted(levels), can_off: off_listed || switch, wire: Wire::Template { effort: true }, known: true };
    }
    if t.contains("reasoning_effort") {
        return Caps { levels: vec!["low", "medium", "high"], can_off: switch, wire: Wire::Template { effort: true }, known: true };
    }
    if switch {
        return Caps { levels: vec!["on"], can_off: true, wire: Wire::Template { effort: false }, known: true };
    }
    if t.contains("<think>") {
        // it thinks, and its template has no way to say not to (Ollama's copy of Qwen3's, say): offering Off would
        // change nothing, so there is nothing to choose
        return Caps { levels: vec!["on"], can_off: false, wire: Wire::Template { effort: false }, known: true };
    }
    Caps { levels: vec![], can_off: true, wire: Wire::Template { effort: false }, known: true }
}

/// One OpenRouter model-list entry: `reasoning.supported_efforts` and `reasoning.mandatory`.
pub fn from_openrouter(entry: &Value) -> Caps {
    let r = &entry["reasoning"];
    let params = entry["supported_parameters"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>()).unwrap_or_default();
    if r.is_null() && !params.contains(&"reasoning") {
        return Caps { levels: vec![], can_off: true, wire: Wire::Effort { off: None }, known: true };
    }
    let efforts: Vec<&str> = r["supported_efforts"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
    let mandatory = r["mandatory"].as_bool().unwrap_or(false);
    let mut levels: Vec<&'static str> = efforts.iter().filter_map(|e| canon(e)).filter(|l| *l != "off").collect();
    if levels.is_empty() {
        // it reasons, but OpenRouter lists no levels for it: on (and off unless it always reasons)
        levels = vec!["on"];
    }
    let can_off = !mandatory;
    Caps { levels: sorted(levels), can_off, wire: Wire::Effort { off: can_off.then_some("none") }, known: true }
}

/// An Ollama /api/show answer.
pub fn from_ollama(show: &Value, model: &str) -> Caps {
    let caps: Vec<&str> = show["capabilities"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
    if !caps.contains(&"thinking") {
        return Caps { levels: vec![], can_off: true, wire: Wire::Effort { off: None }, known: true };
    }
    // gpt-oss always reasons and takes a level; Ollama's other thinking models are on or off
    let mut c = usual("ollama", if model.to_lowercase().contains("gpt-oss") { "gpt-oss" } else { "" });
    c.known = true;
    c
}

// ---------------------------------------------------------------- looking models up (remembered)

struct Seen {
    caps: Option<Caps>,
    at: Instant,
}

static SEEN: LazyLock<Mutex<HashMap<String, Seen>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
/// How long a look-up stands: a llama-server or Ollama can be given another model under the same name.
const KEEP: Duration = Duration::from_secs(300);
/// A look-up that failed (server not up yet) is tried again after this long.
const RETRY: Duration = Duration::from_secs(20);

/// What the model takes: remembered, or looked up on a thread (the provider's usual levels meanwhile).
/// `template` reads a GGUF model's chat template from disk, for Lumilite's own server (local_server passes it in).
pub fn caps(kind: &str, base_url: &str, model: &str, template: Option<fn(&str) -> Option<String>>) -> Caps {
    if model.is_empty() {
        return usual(kind, model);
    }
    let key = format!("{kind}|{base_url}|{model}");
    {
        let mut seen = SEEN.lock().unwrap();
        if let Some(s) = seen.get(&key) {
            let fresh = s.at.elapsed() < if s.caps.is_some() { KEEP } else { RETRY };
            if fresh || s.at.elapsed() < Duration::from_secs(2) {
                return s.caps.clone().unwrap_or_else(|| usual(kind, model));
            }
            // stale: keep answering with it while it's looked up again
            let old = s.caps.clone();
            seen.insert(key.clone(), Seen { caps: old, at: Instant::now() - KEEP + Duration::from_secs(10) });
        } else {
            seen.insert(key.clone(), Seen { caps: None, at: Instant::now() - RETRY + Duration::from_secs(10) });
        }
    }
    let (kind2, base2, model2) = (kind.to_string(), base_url.to_string(), model.to_string());
    std::thread::spawn(move || {
        let found = look_up(&kind2, &base2, &model2, template);
        let mut seen = SEEN.lock().unwrap();
        let prev = seen.get(&key).and_then(|s| s.caps.clone());
        seen.insert(key, Seen { caps: found.or(prev), at: Instant::now() });
    });
    usual(kind, model)
}

fn look_up(kind: &str, base_url: &str, model: &str, template: Option<fn(&str) -> Option<String>>) -> Option<Caps> {
    let root = base_url.trim_end_matches('/').trim_end_matches("/v1");
    match kind {
        "local" => template.and_then(|f| f(model)).map(|t| from_template(&t)),
        "llamacpp" => {
            let mut r = net::get(Profile::Normal, &format!("{root}/props"), &[]).ok()?;
            let v = net::json(&mut r)?;
            v["chat_template"].as_str().filter(|t| !t.is_empty()).map(from_template)
        }
        "ollama" => {
            let mut r = net::post_json(Profile::Normal, &format!("{root}/api/show"), &[], &json!({"model": model})).ok()?;
            (net::status(&r) == 200).then_some(())?;
            Some(from_ollama(&net::json(&mut r)?, model))
        }
        _ if base_url.contains("openrouter.ai") => {
            // public: no key needed (the user's base URL is https://openrouter.ai/api/v1)
            let mut r = net::get(Profile::Normal, "https://openrouter.ai/api/v1/models", &[]).ok()?;
            let v = net::json(&mut r)?;
            v["data"].as_array()?.iter().find(|m| m["id"] == model || m["canonical_slug"] == model).map(from_openrouter)
        }
        _ => None,
    }
}

/// Learn from a refusal: a template or service that names what it takes ("Supported efforts are xhigh, high, low
/// and off.") is believed from then on.
pub fn learn_from_error(kind: &str, base_url: &str, model: &str, message: &str) -> bool {
    let lower = message.to_lowercase();
    let Some(at) = lower.find("supported").filter(|_| lower.contains("effort")) else { return false };
    let mut levels = vec![];
    let mut off = false;
    for w in lower[at..].split(|c: char| !c.is_ascii_alphanumeric()).take(30) {
        match canon(w) {
            Some("off") => off = true,
            Some(l) if l != "on" => levels.push(l),
            _ => {}
        }
    }
    if levels.is_empty() {
        return false;
    }
    let mut c = usual(kind, model);
    c.levels = sorted(levels);
    c.can_off = c.can_off || off;
    c.known = true;
    if let Wire::Template { .. } = c.wire {
        c.wire = Wire::Template { effort: true };
    }
    SEEN.lock().unwrap().insert(format!("{kind}|{base_url}|{model}"), Seen { caps: Some(c), at: Instant::now() + Duration::from_secs(3600) });
    true
}

/// The chat template stored in a GGUF file (its tokenizer.chat_template entry), read from the header only.
pub fn gguf_template(path: &std::path::Path) -> Option<String> {
    use std::io::Read;
    let mut f = std::fs::File::open(path).ok()?;
    let mut buf = vec![0u8; 64 << 20];
    let mut n = 0;
    while n < buf.len() {
        match f.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(_) => return None,
        }
    }
    let data = &buf[..n];
    let key = b"tokenizer.chat_template";
    let mut from = 0;
    while let Some(i) = data[from..].windows(key.len()).position(|w| w == key) {
        let at = from + i + key.len();
        // a GGUF string value: type 8 (u32), then length (u64), then the bytes. "tokenizer.chat_template.rag" and
        // the like are other keys: the next byte would be '.', not the type.
        if data.len() >= at + 12 && u32::from_le_bytes(data[at..at + 4].try_into().ok()?) == 8 {
            let len = u64::from_le_bytes(data[at + 4..at + 12].try_into().ok()?) as usize;
            let s = data.get(at + 12..at + 12 + len)?;
            return Some(String::from_utf8_lossy(s).into_owned());
        }
        from = at;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const QWEN4: &str = "{%- if reasoning_effort is not none and reasoning_effort not in ('xhigh', 'high', 'low', 'off') -%}\n{%- set enable_thinking = enable_thinking | default(none) -%}";
    const BONSAI: &str = "{%- if enable_thinking is undefined or enable_thinking is true %}\n    {%- if resolved_reasoning_effort not in ('xhigh', 'medium', 'low') %}";

    #[test]
    fn templates() {
        let q = from_template(QWEN4);
        assert_eq!((q.levels.clone(), q.can_off, q.wire.clone()), (vec!["low", "high", "xhigh"], true, Wire::Template { effort: true }));
        let b = from_template(BONSAI);
        assert_eq!((b.levels.clone(), b.can_off), (vec!["low", "medium", "xhigh"], true));
        let qwen3 = from_template("{%- if enable_thinking is defined and enable_thinking is false %}<think>\n\n</think>");
        assert_eq!((qwen3.levels, qwen3.can_off, qwen3.wire), (vec!["on"], true, Wire::Template { effort: false }));
        let oss = from_template("{%- if reasoning_effort is defined %}Reasoning: {{ reasoning_effort }}{%- else %}Reasoning: medium");
        assert_eq!((oss.levels, oss.can_off), (vec!["low", "medium", "high"], false));
        assert!(from_template("{{ messages }}").levels.is_empty());
        // thinks, but nothing in the template switches it off: no choice to offer
        assert_eq!(from_template("{%- if message.role == 'assistant' %}<think>
{{ reasoning }}</think>").choices(), ["on"]);
    }

    #[test]
    fn nearest_level() {
        let q = from_template(QWEN4);
        for (saved, want) in [("off", "off"), ("on", "high"), ("medium", "high"), ("low", "low"), ("minimal", "low"), ("max", "xhigh"), ("xhigh", "xhigh")] {
            assert_eq!(q.level(saved), want, "{saved}");
        }
        let b = from_template(BONSAI);
        assert_eq!((b.level("high"), b.level("on"), b.level("max")), ("xhigh", "medium", "xhigh")); // a tie goes up
        // always reasons: off is its lowest level
        let oss = usual("ollama", "gpt-oss:20b");
        assert_eq!(oss.level("off"), "low");
        assert_eq!(oss.choices(), ["low", "medium", "high"]);
        let binary = usual("ollama", "qwen3:8b");
        assert_eq!((binary.level("xhigh"), binary.level("off")), ("on", "off"));
    }

    #[test]
    fn openrouter() {
        let e = json!({"id": "qwen/qwen4-35b-a3b", "supported_parameters": ["reasoning", "reasoning_effort"],
                       "reasoning": {"mandatory": false, "supported_efforts": ["xhigh", "high", "low", "none"], "default_effort": "high"}});
        let c = from_openrouter(&e);
        assert_eq!((c.choices(), c.wire), (vec!["off", "low", "high", "xhigh"], Wire::Effort { off: Some("none") }));
        let glm = from_openrouter(&json!({"reasoning": {"mandatory": true, "supported_efforts": ["max", "high", "low"]}}));
        assert_eq!((glm.choices(), glm.level("off")), (vec!["low", "high", "max"], "low"));
        let plain = from_openrouter(&json!({"id": "x", "supported_parameters": ["tools"]}));
        assert!(plain.choices().len() < 2);
        let flint = from_openrouter(&json!({"supported_parameters": ["reasoning"], "reasoning": {"mandatory": true}}));
        assert_eq!(flint.choices(), ["on"]);
    }

    #[test]
    fn ollama() {
        assert!(from_ollama(&json!({"capabilities": ["completion", "tools"]}), "llama3.2").choices().len() < 2);
        assert_eq!(from_ollama(&json!({"capabilities": ["completion", "thinking"]}), "qwen3:8b").choices(), ["off", "on"]);
        assert_eq!(from_ollama(&json!({"capabilities": ["thinking"]}), "gpt-oss:20b").choices(), ["low", "medium", "high"]);
    }

    /// The real OpenRouter list (cargo test openrouter_live -- --ignored).
    #[test]
    #[ignore]
    fn openrouter_live() {
        let url = "https://openrouter.ai/api/v1";
        let mut c = caps("openai", url, "qwen/qwen4-35b-a3b", None);
        for _ in 0..100 {
            if c.known {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
            c = caps("openai", url, "qwen/qwen4-35b-a3b", None);
        }
        assert_eq!(c.choices(), ["off", "low", "high", "xhigh"]);
    }

    #[test]
    fn learns_from_a_refusal() {
        let msg = "Unexpected reasoning effort medium. Supported efforts are xhigh, high, low and off.";
        assert!(learn_from_error("llamacpp", "http://x/v1", "m-test", msg));
        let c = caps("llamacpp", "http://x/v1", "m-test", None);
        assert_eq!(c.choices(), ["off", "low", "high", "xhigh"]);
        assert!(!learn_from_error("llamacpp", "http://x/v1", "m2", "context too long"));
    }
}
