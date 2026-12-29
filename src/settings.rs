//! The companion's settings: one JSON file, merged over defaults on every read.
//!
//! The staged setup (storage -> name -> avatar -> voice -> personality -> this PC -> keys) is a record of which stages the user
//! has been through; every stage can be revisited, and everything a stage sets can also be changed in settings later.
//! Secrets are never stored here (keystore.rs); a key accidentally sent to update() is refused.

use crate::paths;
use serde_json::{Map, Value, json};
use std::sync::{LazyLock, Mutex};

pub const STAGES: &[&str] = &["storage", "name", "avatar", "voice", "personality", "local", "keys"];
pub const GIT_LEVELS: &[&str] = &["none", "commit", "branch", "full"];
pub const ENGINES: &[&str] = &["builtin", "hermes"];
pub const PROVIDERS: &[&str] = &["nim", "openai", "local", "ollama", "llamacpp", "lmstudio"];
/// "local" is the model Lumilite runs itself (Settings -> This PC, local_server.rs); the others are servers the user runs.
pub const LOCAL_PROVIDERS: &[&str] = &["local", "ollama", "llamacpp", "lmstudio"];
pub const VOICE_ENGINES: &[&str] = &["none", "chatterbox", "zonos3", "fish"];
pub const FALLBACK_NAME: &str = "your AI";

pub fn defaults() -> Value {
    json!({
        "name": "",
        "pronouns": "they/them",
        "user": {"call_me": "", "pronouns": ""},
        "setup_done": [],
        "provider": {"kind": "nim", "base_url": "https://integrate.api.nvidia.com/v1", "model": "z-ai/glm-5.3-flash", "reasoning": ""},
        "openai_key_host": "",
        "engine": "builtin",
        "hermes": {"url": "http://127.0.0.1:9119", "username": "", "login_provider": "", "model": "", "effort": "medium"},
        "git_level": "commit",
        "approvals": {},
        "always_allow": [],
        "approval_mode": "ask",
        "approval_explain": true,
        "workspace": "",
        "recent_workspaces": [],
        "voice": {"engine": "none", "reference": "", "design_prompt": "", "fish_reference_id": "",
                  "fish_model": "s2.1-pro-free", "autoplay": true, "fish_nc_ack": false},
        "avatar": {"file": "", "enabled": false},
        "camera": {"orbit": true, "auto_return": true},
        "ui": {"sessions_open": true, "room_open": true},
        "motion": {"energy": 0.55, "gestures": true, "idle_life": true},
        "performance": {"fps_idle": 30, "fps_active": 60, "pixel_ratio": 1.5},
        "lighting": {"style": "room", "intensity": 1.5, "color": "#ffffff", "azimuth": 45, "elevation": 35, "ambient": 0.0,
                     "shadows": true, "eye_glow": 1.0, "outfit_glow": 1.0, "look": "anime", "look_quality": "auto"},
        "vision": {"enabled": true, "native": "auto",
                   "models": ["z-ai/glm-5.3-flash", "nvidia/nemotron-3.5-super-vl-120b-a12b", "meta/muse-glimmer-30b"],
                   "local_model": "", "describe_max_tokens": 700},
        "palette": "midnight",
        "custom_palettes": {},
        "personality_seed": "",
        "thoughts": true,
        "evolve": {"enabled": true, "every_turns": 8},
        // Settings -> recall: semantic search over memories/KB/journal via a local embedding
        // host (OpenAI-compatible /v1/embeddings, e.g. a llama-server). Off by default -- with no
        // host, recall() keeps its word-overlap scoring. hosts default to the Lumi server's
        // llama-server machines (pi -> laptop -> pc); model must be one those servers serves.
        "embedding": {"enabled": false, "model": "qwen3-embedding:0.6b"},
        "work": {"instructions": "", "narrate": false, "plan_first": false, "test_after": true, "protected": []},
        "discord": {"channel_ids": [], "talk_to_bots": true, "max_bot_turns": 4, "autostart": false},
        // Settings -> Connections: programs whose tools the companion can use (mcp.rs)
        "mcp": {"servers": []},
        // Settings -> This PC: the model Lumilite runs itself and where speech runs (local_plan.rs explains the fields)
        // chat.engine: llama (llama-server) or strata (strata.rs, Qwen4 only); local.strata holds Strata's own options;
        // chat.vision: also load the model's picture reader, if it has one (Qwen4), so images go to it directly
        "local": {"chat": {"model": "", "device": "gpu", "ctx": 16384, "cache": "q4_0", "offload": 0, "load": "auto", "engine": "llama", "vision": false},
                  "speech": {"device": "auto"}, "margin_mb": 400,
                  // stop_on_exit: closing Lumilite also stops Strata (false leaves it serving; the next launch adopts it)
                  "stop_on_exit": true}
    })
}

static LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));
const FORBIDDEN: &[&str] = &["key", "token", "password", "secret"];

fn file() -> std::path::PathBuf {
    paths::data_dir().join("settings.json")
}

/// Deep merge: objects merge key by key, everything else (lists included) is replaced whole.
pub fn merge(base: &Value, over: &Value) -> Value {
    match (base, over) {
        (Value::Object(b), Value::Object(o)) => {
            let mut out = b.clone();
            for (k, v) in o {
                let merged = match out.get(k) {
                    Some(existing) if existing.is_object() && v.is_object() => merge(existing, v),
                    _ => v.clone(),
                };
                out.insert(k.clone(), merged);
            }
            Value::Object(out)
        }
        (_, o) => o.clone(),
    }
}

fn migrate(mut raw: Value) -> Value {
    if !raw.is_object() {
        return json!({});
    }
    if raw.get("palette").and_then(Value::as_str) == Some("lumi") {
        raw["palette"] = json!("midnight");
    }
    if let Some(d) = raw.get_mut("discord").and_then(Value::as_object_mut) {
        for (old, new) in [("talk_to_lumis", "talk_to_bots"), ("max_lumi_turns", "max_bot_turns")] {
            if let Some(v) = d.remove(old) {
                d.entry(new.to_string()).or_insert(v);
            }
        }
    }
    // the old Python app had no storage stage: anyone who finished setup there has, in effect, chosen the defaults
    if let Some(done) = raw.get_mut("setup_done").and_then(Value::as_array_mut) {
        if done.iter().any(|v| v == "keys") && !done.iter().any(|v| v == "storage") {
            done.insert(0, json!("storage"));
        }
    }
    // 1 GB of graphics memory kept free was what Strata's settings started with until there was a choice of drafter, and
    // it was saved with any other change; it now starts at strata::DEFAULT_RESERVE_MIB
    if let Some(s) = raw.pointer_mut("/local/strata").and_then(Value::as_object_mut)
        && !s.contains_key("drafter") && s.get("vram_reserve_mib").and_then(Value::as_u64) == Some(1024)
    {
        s.remove("vram_reserve_mib");
    }
    // a model this edition doesn't have (docs/editions.md): none is chosen, and its files stay where they are
    if raw.pointer("/local/chat/model").and_then(Value::as_str).is_some_and(|m| !m.is_empty() && crate::local_plan::model(m).is_none()) {
        raw["local"]["chat"]["model"] = json!("");
    }
    raw
}

pub fn load() -> Value {
    let raw = {
        let _g = LOCK.lock().unwrap();
        std::fs::read_to_string(file()).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).unwrap_or(json!({}))
    };
    // the active character's own settings (name, look, voice...) over the shared ones
    merge(&merge(&defaults(), &migrate(raw)), &crate::characters::overlay())
}

/// A string at a path, or "" (settings are a loose JSON document; this keeps call sites short).
pub fn s<'a>(v: &'a Value, path: &[&str]) -> &'a str {
    let mut cur = v;
    for p in path {
        match cur.get(p) {
            Some(x) => cur = x,
            None => return "",
        }
    }
    cur.as_str().unwrap_or("")
}

pub fn b(v: &Value, path: &[&str], default: bool) -> bool {
    let mut cur = v;
    for p in path {
        match cur.get(p) {
            Some(x) => cur = x,
            None => return default,
        }
    }
    cur.as_bool().unwrap_or(default)
}

pub fn display_name(st: &Value) -> String {
    let n = s(st, &["name"]).trim();
    if n.is_empty() { FALLBACK_NAME.to_string() } else { n.to_string() }
}

fn refuse_secrets(d: &Map<String, Value>, where_: &str) -> Result<(), String> {
    for (k, v) in d {
        let low = k.to_lowercase();
        if FORBIDDEN.iter().any(|f| low.contains(f))
            && low != "fish_reference_id"
            && low != "openai_key_host"
            && v.as_str().is_some_and(|s| !s.is_empty())
        {
            return Err(format!("{where_}{k} looks like a secret; secrets go to the credential store, not settings"));
        }
        if let Some(o) = v.as_object() {
            refuse_secrets(o, &format!("{where_}{k}."))?;
        }
    }
    Ok(())
}

fn validate(st: &Value) -> Result<(), String> {
    let one_of = |val: &str, list: &[&str], what: &str| -> Result<(), String> {
        if list.contains(&val) { Ok(()) } else { Err(format!("{what} must be one of {}", list.join(", "))) }
    };
    one_of(s(st, &["git_level"]), GIT_LEVELS, "git_level")?;
    crate::mcp::validate(st)?;
    one_of(s(st, &["engine"]), ENGINES, "engine")?;
    one_of(s(st, &["provider", "kind"]), PROVIDERS, "provider.kind")?;
    // the model's context window in tokens; absent or 0 = automatic (agent::context_window)
    match &st["provider"]["context_window"] {
        Value::Null => {}
        v => match v.as_u64() {
            Some(n) if n == 0 || (2048..=2_000_000).contains(&n) => {}
            _ => return Err("provider.context_window must be 0 (automatic) or between 2048 and 2000000 tokens".into()),
        },
    }
    one_of(s(st, &["voice", "engine"]), VOICE_ENGINES, "voice.engine")?;
    if let Some(a) = st.get("approvals").and_then(Value::as_object) {
        for (tool, pol) in a {
            if !matches!(pol.as_str(), Some("ask" | "allow" | "deny")) {
                return Err(format!("approval policy for {tool} must be ask, allow or deny"));
            }
        }
    }
    one_of(s(st, &["approval_mode"]), &["ask", "auto"], "approval_mode")?;
    one_of(s(st, &["vision", "native"]), &["auto", "yes", "no"], "vision.native")?;
    match st["vision"]["models"].as_array() {
        Some(m) if m.len() <= 6 && m.iter().all(|x| x.as_str().is_some_and(|s| !s.is_empty())) => {}
        _ => return Err("vision.models must be a list of up to 6 model names".into()),
    }
    let l = &st["local"];
    let model = s(st, &["local", "chat", "model"]);
    if !model.is_empty() && crate::local_plan::model(model).is_none() {
        return Err(format!("local.chat.model {model} isn't one Lumilite knows"));
    }
    one_of(s(st, &["local", "chat", "device"]), &["gpu", "split", "cpu"], "local.chat.device")?;
    one_of(s(st, &["local", "chat", "cache"]), &["f16", "q8_0", "q4_0"], "local.chat.cache")?;
    one_of(s(st, &["local", "chat", "load"]), &["auto", "low_ram", "mmap"], "local.chat.load")?;
    one_of(s(st, &["local", "chat", "engine"]), &["llama", "strata"], "local.chat.engine")?;
    if !l["chat"]["vision"].is_boolean() {
        return Err("local.chat.vision must be true or false".into());
    }
    let sw = &l["strata"]["workers"];
    let sv = &l["strata"]["vram_reserve_mib"];
    if !(sw.is_null() || sw.as_u64().is_some_and(|w| (1..=256).contains(&w))) || !(sv.is_null() || sv.as_u64().is_some_and(|v| (512..=4096).contains(&v))) {
        return Err("local.strata.workers must be 1-256 and local.strata.vram_reserve_mib 512-4096".into());
    }
    if let Some(d) = l["strata"]["drafter"].as_str() {
        one_of(d, crate::strata::DRAFTERS, "local.strata.drafter")?;
    } else if !l["strata"]["drafter"].is_null() {
        return Err("local.strata.drafter must be a string".into());
    }
    // which build of Strata's engine (strata_lumi.rs): "" is this edition's own choice
    if !l["strata"]["build"].is_null() {
        one_of(l["strata"]["build"].as_str().unwrap_or("?"), &["", "lumi", "official"], "local.strata.build")?;
    }
    // Strata's kv settings and typed launch line (strata.rs): an empty kv_mode is "Strata's default"
    match l["strata"]["kv_mode"].as_str() {
        None | Some("") => {}
        Some(k) if crate::strata::KV_MODES.contains(&k) => {}
        Some(k) => return Err(format!("local.strata.kv_mode {k} isn't one Strata accepts ({})", crate::strata::KV_MODES.join(", "))),
    }
    if !l["strata"]["kv_grow"].is_null() && !l["strata"]["kv_grow"].is_boolean() {
        return Err("local.strata.kv_grow must be true or false".into());
    }
    if !l["strata"]["one_pass"].is_null() && !l["strata"]["one_pass"].is_boolean() {
        return Err("local.strata.one_pass must be true or false".into());
    }
    if let Some(e) = l["strata"]["extra_args"].as_str() {
        if e.len() > 512 {
            return Err("local.strata.extra_args is too long (512 characters at most)".into());
        }
    } else if !l["strata"]["extra_args"].is_null() {
        return Err("local.strata.extra_args must be a string".into());
    }
    one_of(s(st, &["local", "speech", "device"]), &["auto", "gpu", "cpu", "off"], "local.speech.device")?;
    match l["chat"]["ctx"].as_u64() {
        Some(c) if (2048..=262144).contains(&c) => {}
        _ => return Err("local.chat.ctx must be between 2048 and 262144".into()),
    }
    if !l["chat"]["offload"].as_u64().is_some_and(|o| o <= 128) || !l["margin_mb"].as_f64().is_some_and(|m| (0.0..=4096.0).contains(&m)) {
        return Err("local.chat.offload must be 0-128 and local.margin_mb 0-4096".into());
    }
    if s(st, &["name"]).trim().chars().count() > 40 {
        return Err("the name must be at most 40 characters".into());
    }
    if s(st, &["pronouns"]).chars().count() > 40 || s(st, &["user", "pronouns"]).chars().count() > 40 {
        return Err("pronouns must be at most 40 characters".into());
    }
    if s(st, &["user", "call_me"]).chars().count() > 60 {
        return Err("what to call you must be at most 60 characters".into());
    }
    if s(st, &["voice", "design_prompt"]).chars().count() > 600 {
        return Err("the voice description must be at most 600 characters".into());
    }
    Ok(())
}

/// Deep-merge patch into the saved settings (lists are replaced whole) and return the result.
pub fn update(patch: &Value) -> Result<Value, String> {
    if let Some(o) = patch.as_object() {
        refuse_secrets(o, "")?;
    }
    let merged = merge(&load(), patch);
    validate(&merged)?;
    // the character's part goes to her own file; settings.json keeps only what's shared
    let mut shared_patch = patch.clone();
    crate::characters::take_own(&mut shared_patch)?;
    let _g = LOCK.lock().unwrap();
    let raw: Value = std::fs::read_to_string(file()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(json!({}));
    let mut shared = merge(&migrate(raw), &shared_patch);
    if let Some(o) = shared.as_object_mut() {
        for k in crate::characters::CHAR_KEYS {
            if !crate::characters::SHARED_DEFAULTS.contains(k) {
                o.remove(*k);
            }
        }
        if let Some(v) = o.get_mut("voice").and_then(Value::as_object_mut) {
            for k in crate::characters::CHAR_VOICE {
                v.remove(*k);
            }
        }
    }
    paths::write_atomic(&file(), &serde_json::to_string_pretty(&shared).unwrap()).map_err(|e| e.to_string())?;
    Ok(merged)
}

pub fn mark_stage(stage: &str) -> Result<Value, String> {
    if !STAGES.contains(&stage) {
        return Err(format!("unknown setup stage: {stage}"));
    }
    let st = load();
    let mut done: Vec<Value> = st["setup_done"].as_array().cloned().unwrap_or_default();
    if !done.iter().any(|v| v == stage) {
        done.push(json!(stage));
    }
    update(&json!({"setup_done": done}))
}

pub fn setup_complete(st: &Value) -> bool {
    let done = st["setup_done"].as_array().cloned().unwrap_or_default();
    !s(st, &["name"]).trim().is_empty() && ["name", "keys"].iter().all(|k| done.iter().any(|v| v == k))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_old_default_reserve_is_let_go_and_a_chosen_one_kept() {
        let st = |s: Value| migrate(json!({"local": {"strata": s}}))["local"]["strata"].clone();
        assert_eq!(st(json!({"vram_reserve_mib": 1024, "workers": 8})), json!({"workers": 8}));
        assert_eq!(st(json!({"vram_reserve_mib": 1536})), json!({"vram_reserve_mib": 1536}));
        assert_eq!(st(json!({"vram_reserve_mib": 1024, "drafter": "dflash2"}))["vram_reserve_mib"], 1024, "picked since");
    }

    #[test]
    fn a_model_this_edition_lacks_is_no_longer_chosen() {
        let st = |m: &str| migrate(json!({"local": {"chat": {"model": m, "ctx": 65536}}}));
        assert_eq!(st("gone-model")["local"]["chat"], json!({"model": "", "ctx": 65536}));
        assert_eq!(st("qwen4-35b-a3b")["local"]["chat"]["model"], "qwen4-35b-a3b");
        // the public edition doesn't offer the uncensored one
        assert_eq!(st("qwen4-35b-a3b-uncensored-q5kxl")["local"]["chat"]["model"] == "", !cfg!(feature = "lumi"));
        assert_eq!(crate::local_plan::CATALOG.iter().any(|m| m.name.contains("Uncensored")), cfg!(feature = "lumi"));
    }

    #[test]
    fn merge_replaces_lists_and_merges_objects() {
        let a = json!({"a": {"x": 1, "y": 2}, "l": [1, 2]});
        let b = json!({"a": {"y": 3}, "l": [9]});
        assert_eq!(merge(&a, &b), json!({"a": {"x": 1, "y": 3}, "l": [9]}));
    }

    #[test]
    fn secrets_are_refused() {
        assert!(refuse_secrets(json!({"provider": {"api_key": "abc"}}).as_object().unwrap(), "").is_err());
        assert!(refuse_secrets(json!({"voice": {"fish_reference_id": "abc"}}).as_object().unwrap(), "").is_ok());
        assert!(refuse_secrets(json!({"token": ""}).as_object().unwrap(), "").is_ok());
    }

    #[test]
    fn validation() {
        let mut d = defaults();
        assert!(validate(&d).is_ok());
        d["git_level"] = json!("everything");
        assert!(validate(&d).is_err());
        let mut d = defaults();
        d["local"]["chat"]["model"] = json!("bonsai25-27b");
        assert!(validate(&d).is_ok());
        d["local"]["chat"]["model"] = json!("some-model");
        assert!(validate(&d).is_err());
        let mut d = defaults();
        d["local"]["chat"]["ctx"] = json!(10_000_000);
        assert!(validate(&d).is_err());
        let mut d = defaults();
        d["local"]["chat"]["vision"] = json!(true);
        assert!(validate(&d).is_ok());
        d["local"]["chat"]["vision"] = json!("yes");
        assert!(validate(&d).is_err());
    }

    #[test]
    fn old_finished_setups_count_as_storage_chosen() {
        let m = migrate(json!({"setup_done": ["name", "keys"]}));
        assert_eq!(m["setup_done"][0], "storage");
    }
}
