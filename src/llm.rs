//! The companion's brain: one OpenAI-compatible chat client for every provider.
//!
//! NVIDIA NIM (default), any OpenAI-compatible endpoint, Ollama, LM Studio and llama.cpp's server all speak
//! POST {base_url}/chat/completions with the same streaming and tool-call shapes, so there is one client.
//!
//! Key isolation: a key only ever goes to the provider it belongs to. The NIM key is sent only to *.nvidia.com hosts
//! (whatever base_url says); the custom-endpoint key only to the host it was saved for; local servers get none.

use crate::net::{self, NetError, Profile};
use crate::settings::s;
use crate::{keystore, local_models, settings, think};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub struct LlmError {
    pub message: String,
    /// The provider's HTTP status, or None when it couldn't be reached at all.
    pub status: Option<u16>,
}

impl std::fmt::Display for LlmError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl LlmError {
    /// A hiccup worth another try: the provider was busy or broke, not us asking wrong.
    pub fn is_transient(&self) -> bool {
        matches!(self.status, Some(429 | 500..=599))
    }
    /// The request didn't fit in the model's context window.
    pub fn is_overflow(&self) -> bool {
        overflows(&self.message)
    }
    pub fn new(m: impl Into<String>) -> Self {
        LlmError { message: m.into(), status: None }
    }
}

/// Does this error text (a provider's, or explain's version of it) say the request is too long for the model?
pub fn overflows(text: &str) -> bool {
    let low = text.to_lowercase();
    (low.contains("context")
        && ["exceed", "too long", "too large", "available context size", "maximum context", "no longer fits", "longer than"].iter().any(|w| low.contains(w)))
        || low.contains("prompt is too long")
        || low.contains("too many tokens")
}

pub fn has_images(messages: &[Value]) -> bool {
    messages.iter().any(|m| m["content"].as_array().is_some_and(|parts| parts.iter().any(|p| p["type"] == "image_url")))
}

#[derive(Debug, Clone, Default)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: String,
}

#[derive(Debug, Default)]
pub struct StreamOut {
    pub content: String,
    pub tool_calls: Vec<ToolCall>,
    pub finish: String,
    /// Tokens the provider says were used, when it says (some do in the last chunk).
    pub usage: Option<Value>,
    /// The model's own reasoning (reasoning_content), when it streams one.
    pub reasoning: String,
    /// The model that answered (a backup when the chosen one was slow or busy).
    pub model: String,
    /// Generation speed the server measured itself, in tokens per second (llama.cpp sends it in its last chunk).
    pub tokens_per_s: Option<f64>,
    /// Reading speed (prompt tokens a second) the server measured, when it says (llama.cpp's timings).
    pub prompt_per_s: Option<f64>,
    /// The request's real size in tokens (tool descriptions and all), and how many of them it had to read anew
    /// (the rest it kept from before), when the server says: llama.cpp's timings, or usage.prompt_tokens.
    pub prompt_total: Option<usize>,
    pub prompt_new: Option<usize>,
}

/// One request in a race between the chosen model and its backups.
struct Racer {
    model: String,
    t0: Instant,
    /// Tells the request's thread to stop reading (it lost the race, or Stop was pressed).
    stop: Arc<AtomicBool>,
    alive: bool,
    effort_retried: bool,
    max_retried: bool,
}

enum Msg {
    Line(String),
    Eof,
    /// The error, and the provider's own words (to tell a refused reasoning_effort from other 400s).
    Fail(LlmError, String),
}

/// Lumi's backups on NIM, from live probes (2026-10/11): Nemotron Ultra started medium-effort replies in ~1 s with
/// working tool calls; Muse Glimmer is a separate pool of capacity (4-9 s); Mistral Large 4 last (1-35 s).
pub const NIM_FALLBACKS: &[&str] = &["nvidia/nemotron-3-ultra-550b-a55b", "meta/muse-glimmer-30b", "mistralai/mistral-large-4-1t-a52b"];
/// How long a reply may take to start before the next model is asked (Lumi's measured default).
pub const FIRST_TOKEN_S: f64 = 60.0; // was 8 until 2026-11-28: too eager, it raced busy models into each other
/// A model that was slow or busy is asked last for this long.
const COOL_FOR: std::time::Duration = std::time::Duration::from_secs(120);
static COOLING: std::sync::Mutex<Vec<(String, std::time::Instant)>> = std::sync::Mutex::new(Vec::new());

fn cool_down(model: &str) {
    let mut c = COOLING.lock().unwrap();
    c.retain(|(m, _)| m != model);
    c.push((model.to_string(), std::time::Instant::now()));
}

pub fn short_name(model: &str) -> &str {
    model.rsplit('/').next().unwrap_or(model)
}

/// What arrives while a reply streams in.
pub enum Delta<'a> {
    Text(&'a str),
    /// The model's own reasoning, as it streams (shown as thinking text, never spoken).
    Reasoning(&'a str),
    /// The model started writing a tool call (its name, as far as it is known yet).
    ToolStart(&'a str),
    /// More of a tool call's arguments arrived: the tool's name and the arguments so far (partial JSON).
    ToolArgs(&'a str, &'a str),
    /// The chosen model was slow or busy: this backup model is being asked instead (and why).
    Switched(&'a str, &'a str),
    /// One streamed chunk of output arrived (text, reasoning or tool-call arguments): its size in characters. For
    /// measuring speed; a llama.cpp server sends one token per chunk.
    Output(usize),
}

/// Messages this short are small talk: thinking about them gains nothing (Lumi measured GLM 5.3 Flash on NIM:
/// low effort ~1.7 s to the first word, high/max ~3 s on a plain "hey").
const TRIVIAL_CHARS: usize = 24;
/// Some providers reject reasoning_effort (HTTP 400): once one does, it isn't sent to that address again.
static NO_EFFORT: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
/// Some models on some providers write a tool call as text in their own template format instead of a real tool call
/// (GLM and Qwen: <tool_call>, Nemotron: <TOOLCALL>, Mistral: [TOOL_CALLS]). Text from the first of these on is held
/// back from the chat and parsed into tool calls when the reply ends.
const TEXT_TOOL_MARKERS: &[&str] = &["<tool_call>", "<TOOLCALL>", "[TOOL_CALLS]"];
/// Output room for one reply: reasoning and a whole file written in a tool call both come out of it.
pub const MAX_TOKENS: u32 = 8192;
/// Providers that refused MAX_TOKENS for a model (HTTP 400): that model is asked with this instead.
const SMALL_MAX_TOKENS: u32 = 4096;
static SMALL_MAX: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_provider_hiccups_are_transient() {
        assert!(LlmError { message: "busy".into(), status: Some(429) }.is_transient());
        assert!(LlmError { message: "down".into(), status: Some(503) }.is_transient());
        assert!(!LlmError { message: "bad key".into(), status: Some(401) }.is_transient());
        assert!(!LlmError { message: "bad ask".into(), status: Some(400) }.is_transient());
        assert!(!LlmError::new("no status").is_transient());
    }
    #[test]
    fn requests_that_are_too_long_are_recognized() {
        let llama = r#"{"error":{"code":400,"message":"request (20391 tokens) exceeds the available context size (16384 tokens), try increasing it","type":"exceed_context_size_error"}}"#;
        let openai = r#"{"error":{"message":"This model's maximum context length is 131072 tokens. However, your messages resulted in 140000 tokens."}}"#;
        for (kind, body, images) in [("local", llama, false), ("llamacpp", llama, true), ("nim", openai, false), ("openai", openai, true)] {
            let e = LlmError { message: super::explain(400, body, kind, images, "m"), status: Some(400) };
            assert!(e.is_overflow(), "{kind}: {}", e.message);
        }
        for body in ["model not found", "invalid api key", "tool_choice is not supported in this context"] {
            assert!(!LlmError { message: super::explain(400, body, "nim", false, "m"), status: Some(400) }.is_overflow(), "{body}");
        }
    }

    #[test]
    fn text_tool_calls_parse() {
        let (before, calls) = super::text_tool_calls("Let me look. <tool_call>read_file<arg_key>path</arg_key><arg_value>src/a.rs</arg_value><arg_key>start_line</arg_key><arg_value>3</arg_value></tool_call>");
        assert_eq!(before, "Let me look.");
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].name, "read_file");
        let a: serde_json::Value = serde_json::from_str(&calls[0].arguments).unwrap();
        assert_eq!(a["path"], "src/a.rs");
        assert_eq!(a["start_line"], 3);
    }

    /// Against real servers: LUMI_LIVE="kind|base_url|model;..." (cargo test live_think -- --ignored --nocapture).
    /// Reads each model's levels and asks once at every one of them.
    #[test]
    #[ignore]
    fn live_think_levels() {
        let spec = std::env::var("LUMI_LIVE").expect("LUMI_LIVE");
        let q = vec![serde_json::json!({"role": "user", "content": "How many r's are in 'strawberry raspberry'? Answer with a number."})];
        for one in spec.split(';') {
            let p: Vec<&str> = one.split('|').collect();
            let mut c = super::Client::new(p[0], p[1], p[2], "");
            for _ in 0..100 {
                if c.think_caps().known {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            let caps = c.think_caps();
            println!("{} {}: known {}, choices {:?}, wire {:?}", p[0], p[2], caps.known, caps.choices(), caps.wire);
            for (level, _) in c.think_levels() {
                c.reasoning = level.into();
                let t0 = std::time::Instant::now();
                let cancel = std::sync::atomic::AtomicBool::new(false);
                match c.stream_max(&q, None, &mut |_| {}, &cancel, 3000) {
                    Ok(o) => println!("  {level:>7}: {:5.1}s, thought {:5} chars, says {:?}", t0.elapsed().as_secs_f64(), o.reasoning.len(),
                                      o.content.trim().chars().rev().take(60).collect::<String>().chars().rev().collect::<String>()),
                    Err(e) => println!("  {level:>7}: FAILED {}", e.message),
                }
            }
        }
    }

    #[test]
    fn think_levels_follow_the_model() {
        let short = vec![serde_json::json!({"role": "user", "content": "fix it"})];
        let vals = |c: &super::Client| c.think_levels().iter().map(|(v, _)| *v).collect::<Vec<_>>();
        // Qwen4 on this PC: its template's own levels, sent as reasoning_effort
        let mut q4 = super::Client::new("local", "http://127.0.0.1:8090/v1", "qwen4-35b-a3b", "");
        assert_eq!(vals(&q4), ["off", "low", "high", "xhigh"]);
        assert_eq!(q4.think_level(), "off");
        for (saved, want) in [("on", "high"), ("medium", "high"), ("low", "low"), ("xhigh", "xhigh"), ("high", "high")] {
            q4.reasoning = saved.into();
            assert_eq!(q4.think_level(), want, "{saved}");
        }
        q4.reasoning = "low".into();
        let b = q4.body(&short, None, false, 100, 0.7);
        assert_eq!(b["chat_template_kwargs"]["reasoning_effort"], "low");
        assert_eq!(b["chat_template_kwargs"]["enable_thinking"], true);
        q4.reasoning = "off".into();
        assert!(q4.body(&short, None, false, 100, 0.7)["chat_template_kwargs"].get("reasoning_effort").is_none());
        // other models on this PC: on or off, whatever was saved
        let mut q36 = super::Client::new("local", "http://127.0.0.1:8090/v1", "qwen3.6-35b-a3b", "");
        assert_eq!(vals(&q36), ["off", "on"]);
        q36.reasoning = "xhigh".into();
        assert_eq!(q36.think_level(), "on");
        assert!(q36.body(&short, None, false, 100, 0.7)["chat_template_kwargs"].get("reasoning_effort").is_none());
        // Ollama's on is medium on the wire
        let mut o = super::Client::new("ollama", "http://127.0.0.1:11434/v1", "qwen3:8b", "");
        o.reasoning = "high".into();
        assert_eq!(o.body(&short, None, false, 100, 0.7)["reasoning_effort"], "medium");
        // the cloud: four levels; Max saved for Qwen4 reads as high
        let mut n = super::Client::new("nim", "https://example.invalid/v1", "z-ai/glm-5.3-flash", "");
        assert_eq!(vals(&n), ["off", "low", "medium", "high"]);
        assert_eq!(n.think_level(), "medium");
        n.reasoning = "xhigh".into();
        assert_eq!(n.think_level(), "high");
    }

    #[test]
    fn thinking_switch_on_this_pc() {
        let short = vec![serde_json::json!({"role": "user", "content": "fix it"})];
        let mut c = super::Client::new("local", "http://127.0.0.1:8090/v1", "qwen3.6", "");
        // default on this PC: off
        assert_eq!(c.body(&short, None, false, 100, 0.7)["chat_template_kwargs"]["enable_thinking"], false);
        // switched on: on outright, short messages too, and no effort level llama.cpp would ignore
        c.reasoning = "on".into();
        let b = c.body(&short, None, false, 100, 0.7);
        assert_eq!(b["chat_template_kwargs"]["enable_thinking"], true);
        assert!(b.get("reasoning_effort").is_none());
        // Qwen thinking gets Qwen's thinking-mode sampling; off keeps the caller's temperature and the server's rest
        assert_eq!((b["temperature"].as_f64(), b["top_p"].as_f64(), b["presence_penalty"].as_f64()), (Some(1.0), Some(0.95), Some(0.0)));
        c.reasoning = "off".into();
        let b = c.body(&short, None, false, 100, 0.7);
        assert_eq!(b["temperature"], 0.7);
        assert!(b.get("presence_penalty").is_none());
        c.reasoning = "on".into();
        // a level saved before the switch existed still means on
        c.reasoning = "high".into();
        assert_eq!(c.body(&short, None, false, 100, 0.7)["chat_template_kwargs"]["enable_thinking"], true);
        // Ollama keeps its own field
        let mut o = super::Client::new("ollama", "http://127.0.0.1:11434/v1", "qwen3:8b", "");
        assert_eq!(o.body(&short, None, false, 100, 0.7)["reasoning_effort"], "none");
        o.reasoning = "on".into();
        assert_eq!(o.body(&short, None, false, 100, 0.7)["reasoning_effort"], "medium");
        // the cloud: "on" is medium, and short messages still get low
        let mut n = super::Client::new("nim", "https://example.invalid/v1", "z-ai/glm-5.3-flash", "");
        n.reasoning = "on".into();
        assert_eq!(n.body(&short, None, false, 100, 0.7)["reasoning_effort"], "low");
        let long = vec![serde_json::json!({"role": "user", "content": "please look through the parser and fix the bug"})];
        assert_eq!(n.body(&long, None, false, 100, 0.7)["reasoning_effort"], "medium");
    }

    #[test]
    fn host_shapes_her_thinking_level() {
        let msgs = serde_json::json!([{"role": "user", "content": "how does the parser work?"}]);
        let mut q4 = super::Client::new("local", "http://127.0.0.1:8090/v1", "qwen4-35b-a3b", "");
        // her plain "max" becomes Qwen4's nearest template level, with thinking's sampling; the plain field goes
        let mut b = serde_json::json!({"messages": msgs, "reasoning_effort": "max", "temperature": 0.6, "stream": true});
        q4.shape_thinking(&mut b);
        assert!(b.get("reasoning_effort").is_none());
        assert_eq!(b["chat_template_kwargs"]["enable_thinking"], true);
        assert_eq!(b["chat_template_kwargs"]["reasoning_effort"], "xhigh");
        assert_eq!(b["temperature"], 1.0);
        assert_eq!(b["stream"], true);
        // off: switched off outright (llama-server would otherwise think by default), her temperature kept
        let mut b = serde_json::json!({"messages": msgs, "reasoning_effort": "off", "temperature": 0.6});
        q4.shape_thinking(&mut b);
        assert_eq!(b["chat_template_kwargs"]["enable_thinking"], false);
        assert_eq!(b["temperature"], 0.6);
        // an on/off model: any level is on
        let mut q36 = super::Client::new("local", "http://127.0.0.1:8090/v1", "qwen3.6-35b-a3b", "");
        let mut b = serde_json::json!({"messages": msgs, "reasoning_effort": "low"});
        q36.shape_thinking(&mut b);
        assert_eq!(b["chat_template_kwargs"]["enable_thinking"], true);
        assert!(b["chat_template_kwargs"].get("reasoning_effort").is_none());
        // nothing asked: the body is left exactly as it came
        let mut b = serde_json::json!({"messages": msgs, "temperature": 0.6});
        let before = b.clone();
        q36.shape_thinking(&mut b);
        assert_eq!(b, before);
    }

    #[test]
    fn other_text_tool_formats_parse() {
        // Qwen / Hermes
        let (before, calls) = super::text_tool_calls("On it.\n<tool_call>\n{\"name\": \"read_file\", \"arguments\": {\"path\": \"a.js\"}}\n</tool_call>");
        assert_eq!(before, "On it.");
        assert_eq!(calls[0].name, "read_file");
        assert_eq!(serde_json::from_str::<serde_json::Value>(&calls[0].arguments).unwrap()["path"], "a.js");
        // Nemotron, two calls
        let (_, calls) = super::text_tool_calls("<TOOLCALL>[{\"name\": \"read_file\", \"arguments\": {\"path\": \"a.js\"}}, {\"name\": \"git_status\", \"arguments\": {}}]</TOOLCALL>");
        assert_eq!(calls.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["read_file", "git_status"]);
        assert_ne!(calls[0].id, calls[1].id);
        // Mistral, both shapes
        let (_, calls) = super::text_tool_calls("[TOOL_CALLS][{\"name\": \"search\", \"arguments\": {\"pattern\": \"x\"}}]");
        assert_eq!(calls[0].name, "search");
        let (_, calls) = super::text_tool_calls("[TOOL_CALLS]list_dir[ARGS]{\"path\": \"src\"}");
        assert_eq!(calls[0].name, "list_dir");
        assert_eq!(serde_json::from_str::<serde_json::Value>(&calls[0].arguments).unwrap()["path"], "src");
        // no marker: nothing
        assert!(super::text_tool_calls("plain words").1.is_empty());
    }
}

#[derive(Clone)]
pub struct Client {
    pub kind: String,
    pub base_url: String,
    pub model: String,
    key: String,
    /// How hard the model may think before it answers: "off", "low", "medium" or "high" (Settings -> Brain).
    pub reasoning: String,
    /// NIM: the models asked when this one is slow to start or busy, and how long "slow" is (None: wait).
    pub fallbacks: Vec<String>,
    pub first_token_s: Option<f64>,
}

impl Client {
    pub fn new(kind: &str, base_url: &str, model: &str, key: &str) -> Self {
        let reasoning = if local_models::is_local(kind) { "off" } else { "medium" };
        Client { kind: kind.into(), base_url: base_url.trim_end_matches('/').into(), model: model.into(), key: key.into(), reasoning: reasoning.into(), fallbacks: vec![], first_token_s: None }
    }

    /// Does this model reason in a template of its own (GLM, DeepSeek, Qwen3, Kimi, MiniMax)? Asking one of these to
    /// also open its reply with a <think> thought breaks it (Lumi measured up to 38 s before the first word, and
    /// tool calls written as text), so they get no prompted thought: their reasoning is shown instead.
    pub fn thinks_natively(&self) -> bool {
        let m = self.model.to_lowercase();
        ["glm", "deepseek", "qwen3", "qwen4", "kimi", "minimax", "gpt-oss", "nemotron", "nemochonk"].iter().any(|k| m.contains(k))
    }

    /// What this model takes in thinking levels, read from the model where possible (think.rs).
    pub fn think_caps(&self) -> think::Caps {
        let template: Option<fn(&str) -> Option<String>> = if self.kind == "local" { Some(crate::local_server::chat_template) } else { None };
        think::caps(&self.kind, &self.base_url, &self.model, template)
    }

    /// The think picker's choices for this model, lowest first: (value saved in provider.reasoning, label).
    pub fn think_levels(&self) -> Vec<(&'static str, &'static str)> {
        self.think_caps().choices().into_iter().map(|l| (l, think::label(l))).collect()
    }

    /// The saved setting as one of this model's levels. Unset is off on this PC and medium in the cloud.
    pub fn think_level(&self) -> &'static str {
        let saved = match self.reasoning.as_str() {
            "" => if local_models::is_local(&self.kind) { "off" } else { "medium" },
            r => r,
        };
        self.think_caps().level(saved)
    }

    /// Host (lumi_link/host.rs): a request written elsewhere asks for a level in plain words (`reasoning_effort`:
    /// off, low, medium, high, max...). It's replaced by what this model actually takes, the same fields this app's
    /// own requests get: llama.cpp's template switches (and Qwen's thinking sampling), or reasoning_effort.
    pub fn shape_thinking(&mut self, body: &mut Value) {
        let Some(asked) = body.get("reasoning_effort").and_then(Value::as_str).map(str::to_string) else { return };
        if let Some(o) = body.as_object_mut() {
            o.remove("reasoning_effort");
        }
        self.reasoning = asked;
        let messages = body["messages"].as_array().cloned().unwrap_or_default();
        let mine = self.body_with(&messages, None, false, 0, 0.0, true);
        for k in ["chat_template_kwargs", "reasoning_effort", "top_p", "top_k", "presence_penalty"] {
            if let Some(v) = mine.get(k) {
                body[k] = v.clone();
            }
        }
        if mine.get("top_p").is_some() {
            body["temperature"] = mine["temperature"].clone(); // thinking's own sampling came with it
        }
    }

    fn effort_for(&self, messages: &[Value]) -> Option<&'static str> {
        let caps = self.think_caps();
        let level = self.think_level();
        if level == "off" {
            return None;
        }
        if local_models::is_local(&self.kind) {
            // switched on by the user: every message thinks, short ones too
            return Some(level);
        }
        if NO_EFFORT.lock().unwrap().contains(&self.base_url) {
            return None;
        }
        let last_user = messages.iter().rev().find(|m| m["role"] == "user").and_then(|m| m["content"].as_str()).unwrap_or("");
        Some(if !last_user.is_empty() && last_user.trim().chars().count() <= TRIVIAL_CHARS { caps.level("low") } else { level })
    }

    fn headers(&self) -> Vec<(String, String)> {
        let mut h = vec![];
        if !self.key.is_empty() {
            h.push(("Authorization".to_string(), format!("Bearer {}", self.key)));
        }
        h
    }

    fn body(&self, messages: &[Value], tools: Option<&[Value]>, stream: bool, max_tokens: u32, temperature: f64) -> Value {
        self.body_with(messages, tools, stream, max_tokens, temperature, true)
    }

    fn body_with(&self, messages: &[Value], tools: Option<&[Value]>, stream: bool, max_tokens: u32, temperature: f64, effort: bool) -> Value {
        let mut body = json!({"model": self.model, "messages": messages, "stream": stream, "max_tokens": max_tokens, "temperature": temperature});
        if let Some(t) = tools.filter(|t| !t.is_empty()) {
            body["tools"] = json!(t);
            body["tool_choice"] = json!("auto");
        }
        // Thinking is bounded, never left to the provider: GLM 5.3 Flash on NIM thinks at "max" when the field is
        // absent, and that was most of the wait before the first word. Its reasoning streams in and is shown.
        // Off (the default on a home PC, where reasoning made replies many times slower: 82 s -> 3 s): switched off.
        // On, on this PC: llama.cpp and LM Studio have no effort levels (a reasoning_effort was ignored and the
        // template's own default decided), so thinking is switched on outright.
        // How the level travels depends on the model (think.rs): llama.cpp's template switches, or reasoning_effort.
        let caps = self.think_caps();
        match (self.effort_for(messages).filter(|_| effort), &caps.wire) {
            (Some(e), think::Wire::Template { effort: levels }) => {
                body["chat_template_kwargs"] = json!({"thinking": true, "enable_thinking": true});
                if *levels && e != "on" {
                    // a template with levels of its own (Qwen4: low/high/xhigh; Bonsai: low/medium/xhigh)
                    body["chat_template_kwargs"]["reasoning_effort"] = json!(e);
                }
                // The server starts with Qwen's sampling for replies without thinking (0.7 / 0.8 / presence 1.5).
                // Thinking wants its own: 1.0 / 0.95 and no presence penalty, which otherwise pushes a long
                // thought away from words it has used, and that hurts reasoning and code (Qwen's model cards).
                if self.model.to_lowercase().contains("qwen") {
                    body["temperature"] = json!(1.0);
                    body["top_p"] = json!(0.95);
                    body["top_k"] = json!(20);
                    body["presence_penalty"] = json!(0.0);
                }
            }
            (None, think::Wire::Template { .. }) => body["chat_template_kwargs"] = json!({"thinking": false, "enable_thinking": false}),
            // a model that is only on or off: on is medium on the wire
            (Some(e), think::Wire::Effort { .. }) => body["reasoning_effort"] = json!(if e == "on" { "medium" } else { e }),
            (None, think::Wire::Effort { off: Some(off) }) if effort => body["reasoning_effort"] = json!(off),
            (None, _) if self.kind == "nim" => body["chat_template_kwargs"] = json!({"thinking": false, "enable_thinking": false}),
            _ => {}
        }
        body
    }

    fn post(&self, body: &Value) -> Result<net::Response, LlmError> {
        let marked = crate::strata::mark_start(&self.base_url, body);
        let body = marked.as_ref().unwrap_or(body);
        let mut h = self.headers();
        if body["stream"] == true {
            // no compression on a stream: a gzipped event stream can arrive in big lumps (or all at the end)
            h.push(("Accept-Encoding".into(), "identity".into()));
            h.push(("Accept".into(), "text/event-stream".into()));
        }
        let hr: Vec<(&str, &str)> = h.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
        net::post_json(Profile::Model, &format!("{}/chat/completions", self.base_url), &hr, body).map_err(|e| self.unreachable(&e))
    }

    /// Stream one completion; `on` hears text and tool-call progress as it lands.
    pub fn stream(&self, messages: &[Value], tools: Option<&[Value]>, on: &mut dyn FnMut(Delta), cancel: &AtomicBool) -> Result<StreamOut, LlmError> {
        self.stream_max(messages, tools, on, cancel, MAX_TOKENS)
    }

    /// Stream a reply. On NVIDIA NIM, when the model hasn't started (not a thought, a word or a tool call) by the
    /// first-word deadline, the next backup model is asked *as well* and whichever starts first answers; the other
    /// request is dropped. The slow one keeps its place in the provider's queue meanwhile, so a race never costs more
    /// than waiting would have (Lumi's fallback chain abandoned the slow request instead). A model that is busy
    /// (429) or failing hands over at once. Slow or busy models are passed over for a while.
    pub fn stream_max(&self, messages: &[Value], tools: Option<&[Value]>, on: &mut dyn FnMut(Delta), cancel: &AtomicBool, max_tokens: u32) -> Result<StreamOut, LlmError> {
        if self.model.is_empty() {
            // the model Lumilite runs itself has its name only while it runs (from_settings)
            if self.kind == "local" {
                return Err(LlmError::new(&crate::local_server::not_running()));
            }
            return Err(LlmError::new("No model is set -- pick one in Settings -> Brain."));
        }
        let chain = self.model_chain(tools.is_some_and(|t| !t.is_empty()) || has_images(messages));
        let images = has_images(messages);
        let (tx, rx) = std::sync::mpsc::channel::<(usize, Msg)>();
        let mut racers: Vec<Racer> = vec![];
        let start = |i: usize, racers: &mut Vec<Racer>, effort: bool, max: u32| {
            let mut c = self.clone();
            c.model = chain[i].clone();
            let max = if SMALL_MAX.lock().unwrap().contains(&c.model) { max.min(SMALL_MAX_TOKENS) } else { max };
            let stop = Arc::new(AtomicBool::new(false));
            c.spawn_request(c.body_with(messages, tools, true, max, 0.6, effort), images, i, tx.clone(), stop.clone());
            let r = Racer { model: chain[i].clone(), t0: Instant::now(), stop, alive: true, effort_retried: !effort, max_retried: max <= SMALL_MAX_TOKENS };
            if i < racers.len() {
                racers[i].stop.store(true, Ordering::Relaxed);
                racers[i] = r;
            } else {
                racers.push(r);
            }
        };
        start(0, &mut racers, true, max_tokens);
        let mut next = 1usize;
        let mut last_start = Instant::now();
        let mut winner: Option<usize> = None;
        let mut retries = 0u32;
        let mut out = StreamOut::default();
        let mut p = Parse::default();
        let drop_others = |racers: &mut [Racer], keep: usize| {
            for (j, r) in racers.iter_mut().enumerate() {
                if j != keep {
                    r.stop.store(true, Ordering::Relaxed);
                    r.alive = false;
                }
            }
        };
        loop {
            if cancel.load(Ordering::Relaxed) {
                for r in &racers {
                    r.stop.store(true, Ordering::Relaxed);
                }
                out.finish = "cancelled".into();
                break;
            }
            let (i, msg) = match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(m) => m,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    // nobody has started by the deadline: ask the next model too
                    if let (None, Some(limit)) = (winner, self.first_token_s) {
                        if next < chain.len() && last_start.elapsed().as_secs_f64() > limit {
                            let slow = racers.iter().rev().find(|r| r.alive).map(|r| r.model.clone()).unwrap_or_default();
                            cool_down(&slow);
                            let why = format!("{} hadn't started after {limit:.0} s", short_name(&slow));
                            on(Delta::Switched(&chain[next], &why));
                            start(next, &mut racers, true, max_tokens);
                            next += 1;
                            last_start = Instant::now();
                        }
                    }
                    continue;
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            };
            if winner.is_some_and(|w| w != i) || !racers[i].alive {
                continue; // a request that lost the race (its thread is stopping)
            }
            match msg {
                Msg::Line(line) => {
                    let Some(data) = line.strip_prefix("data:").map(str::trim) else { continue };
                    if data == "[DONE]" {
                        if winner.is_none() {
                            winner = Some(i); // finished without a word: that is its answer
                            drop_others(&mut racers, i);
                        }
                        break;
                    }
                    let Ok(chunk) = serde_json::from_str::<Value>(data) else { continue };
                    if winner.is_none() {
                        if !carries_output(&chunk) {
                            continue;
                        }
                        let racing = racers.iter().filter(|r| r.alive).count() > 1;
                        winner = Some(i);
                        drop_others(&mut racers, i);
                        crate::sys::log(&format!("llm: {} started after {:.1}s", racers[i].model, racers[i].t0.elapsed().as_secs_f64()));
                        if racing {
                            on(Delta::Switched(&racers[i].model, "it started first"));
                        }
                    }
                    p.feed(&chunk, &mut out, on);
                }
                Msg::Eof => {
                    if winner.is_none() {
                        winner = Some(i);
                        drop_others(&mut racers, i);
                    }
                    break;
                }
                Msg::Fail(e, raw) => {
                    let low = raw.to_lowercase();
                    let (effort_retried, max_retried, model) = (racers[i].effort_retried, racers[i].max_retried, racers[i].model.clone());
                    // a model that names the levels it takes (a template's "Supported efforts are ..."): ask again
                    // at the nearest of them, once
                    if winner.is_none() && matches!(e.status, Some(400) | Some(500)) && !effort_retried
                        && think::learn_from_error(&self.kind, &self.base_url, &model, &raw) {
                        start(i, &mut racers, true, max_tokens);
                        racers[i].effort_retried = true;
                        continue;
                    }
                    // a provider that doesn't take reasoning_effort: drop it for good and ask again
                    if winner.is_none() && e.status == Some(400) && !effort_retried && low.contains("reasoning") && self.effort_for(messages).is_some() {
                        NO_EFFORT.lock().unwrap().push(self.base_url.clone());
                        start(i, &mut racers, false, max_tokens);
                        continue;
                    }
                    // a model that won't give this much room for the reply: ask with less, and remember
                    if winner.is_none() && e.status == Some(400) && !max_retried && (low.contains("max_tokens") || low.contains("max_completion_tokens") || low.contains("maximum")) {
                        SMALL_MAX.lock().unwrap().push(model.clone());
                        start(i, &mut racers, !effort_retried, SMALL_MAX_TOKENS);
                        continue;
                    }
                    if winner == Some(i) {
                        return Err(e); // it broke off mid-reply
                    }
                    racers[i].alive = false;
                    if matches!(e.status, Some(429 | 404 | 500 | 502 | 503 | 504)) && next < chain.len() {
                        cool_down(&model);
                        let why = format!("{} {}", short_name(&model), if e.status == Some(429) { "is busy (429)" } else { "didn't answer" });
                        on(Delta::Switched(&chain[next], &why));
                        start(next, &mut racers, true, max_tokens);
                        next += 1;
                        last_start = Instant::now();
                        continue;
                    }
                    if racers.iter().any(|r| r.alive) {
                        continue; // another model is still in the race
                    }
                    // everyone died before a word reached the screen: a busy-provider hiccup is worth one more race
                    if e.is_transient() && retries < 3 && out.content.is_empty() {
                        retries += 1;
                        let wait = Duration::from_millis(500 * u64::from(retries));
                        crate::sys::log(&format!("llm: all models failed ({}), retry {} in {:.1}s", e.message, retries, wait.as_secs_f64()));
                        std::thread::sleep(wait);
                        start(0, &mut racers, true, max_tokens);
                        next = 1;
                        last_start = Instant::now();
                        continue;
                    }
                    return Err(e);
                }
            }
        }
        out.model = racers.get(winner.unwrap_or(0)).map(|r| r.model.clone()).unwrap_or_default();
        p.finish(&mut out, on);
        Ok(out)
    }

    /// The model, then its backups (NIM only), with any that were just slow or busy moved to the back.
    fn model_chain(&self, _needs_tools: bool) -> Vec<String> {
        let mut chain = vec![self.model.clone()];
        if self.kind == "nim" {
            for m in &self.fallbacks {
                if !m.is_empty() && !chain.contains(m) {
                    chain.push(m.clone());
                }
            }
        }
        let cooling = COOLING.lock().unwrap();
        let hot = |m: &String| cooling.iter().any(|(x, t)| x == m && t.elapsed() < COOL_FOR);
        let (mut ok, slow): (Vec<String>, Vec<String>) = chain.into_iter().partition(|m| !hot(m));
        ok.extend(slow);
        ok
    }

    /// The request, on a helper thread so the wait for the first word can end on time even while the provider sits
    /// on the request; lines come back over the shared channel, tagged with this request's place in the race.
    fn spawn_request(&self, body: Value, images: bool, idx: usize, tx: std::sync::mpsc::Sender<(usize, Msg)>, stop: Arc<AtomicBool>) {
        let c = self.clone();
        crate::paths::spawn_pinned(move || {
            let mut r = match c.post(&body) {
                Ok(r) => r,
                Err(e) => {
                    let _ = tx.send((idx, Msg::Fail(e, String::new())));
                    return;
                }
            };
            let st = net::status(&r);
            if st >= 400 {
                let text = net::text(&mut r);
                let _ = tx.send((idx, Msg::Fail(LlmError { message: explain(st, &text, &c.kind, images, &c.model), status: Some(st) }, text)));
                return;
            }
            for line in net::lines(r) {
                if stop.load(Ordering::Relaxed) {
                    return; // lost the race, or Stop: dropping the response closes the request
                }
                match line {
                    Ok(l) => {
                        if tx.send((idx, Msg::Line(l))).is_err() {
                            return; // nobody is listening any more
                        }
                    }
                    Err(e) => {
                        let ne = if e.kind() == std::io::ErrorKind::TimedOut { NetError::Timeout } else { NetError::Other(e.to_string()) };
                        let _ = tx.send((idx, Msg::Fail(c.unreachable(&ne), String::new())));
                        return;
                    }
                }
            }
            let _ = tx.send((idx, Msg::Eof));
        });
    }

    /// One non-streamed answer to one user message; content is a string or a list of text / image_url parts.
    pub fn complete_parts(&self, content: Value, max_tokens: u32, temperature: f64) -> Result<String, LlmError> {
        let messages = vec![json!({"role": "user", "content": content})];
        let mut r = Err(LlmError::new("start"));
        let mut st = 0u16;
        for attempt in 0u32..3 {
            let res = self.post(&self.body(&messages, None, false, max_tokens, temperature));
            match res {
                Ok(resp) => {
                    st = net::status(&resp);
                    let transient = st == 429 || (500..=599).contains(&st);
                    r = Ok(resp);
                    if !transient || attempt == 2 { break; }
                    std::thread::sleep(Duration::from_millis(500 * (u64::from(attempt) + 1)));
                }
                Err(e) => {
                    let transient = e.is_transient();
                    r = Err(e);
                    if !transient || attempt == 2 { break; }
                    std::thread::sleep(Duration::from_millis(500 * (u64::from(attempt) + 1)));
                }
            }
        }
        let mut r = r?;
        let st = net::status(&r);
        let text = net::text(&mut r);
        if st >= 400 {
            return Err(LlmError { message: explain(st, &text, &self.kind, has_images(&messages), &self.model), status: Some(st) });
        }
        let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        Ok(v["choices"][0]["message"]["content"].as_str().unwrap_or("").to_string())
    }

    pub fn complete(&self, prompt: &str, max_tokens: u32, temperature: f64) -> Result<String, LlmError> {
        self.complete_parts(json!(prompt), max_tokens, temperature)
    }

    fn unreachable(&self, e: &NetError) -> LlmError {
        let msg = if local_models::is_local(&self.kind) && matches!(e, NetError::Connect(_)) {
            local_models::unreachable(&self.kind, &self.base_url)
        } else if local_models::is_local(&self.kind) && matches!(e, NetError::Timeout) {
            format!(
                "{} took too long to answer. The first reply after a model loads can be slow; if it stays slow, the model is too big for this PC -- try a smaller one.",
                local_models::server_name(&self.kind)
            )
        } else {
            format!("Couldn't reach {} ({}).", self.base_url, e.kind())
        };
        LlmError::new(msg)
    }

    pub fn models(&self) -> Result<Vec<String>, LlmError> {
        let h = self.headers();
        let hr: Vec<(&str, &str)> = h.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
        let mut r = net::get(Profile::Normal, &format!("{}/models", self.base_url), &hr).map_err(|e| self.unreachable(&e))?;
        let st = net::status(&r);
        let text = net::text(&mut r);
        if st >= 400 {
            return Err(LlmError { message: explain(st, &text, &self.kind, false, ""), status: Some(st) });
        }
        let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        let mut out: Vec<String> = v["data"].as_array().map(|a| a.iter().filter_map(|m| m["id"].as_str().map(String::from)).filter(|s| !s.is_empty()).collect()).unwrap_or_default();
        out.sort();
        Ok(out)
    }
}

/// Does this streamed chunk carry any of the reply (a word, a thought or a tool call), not just bookkeeping?
fn carries_output(chunk: &Value) -> bool {
    let d = &chunk["choices"][0]["delta"];
    d["content"].as_str().is_some_and(|t| !t.is_empty())
        || d["tool_calls"].as_array().is_some_and(|a| !a.is_empty())
        || d["reasoning_content"].as_str().or(d["reasoning"].as_str()).is_some_and(|t| !t.is_empty())
}

/// Turns the chunks of one streamed reply into a StreamOut, passing text and tool-call progress on as it lands.
#[derive(Default)]
struct Parse {
    calls: BTreeMap<u64, ToolCall>,
    /// How much of the content has been passed on (a tail that could be the start of a text-form tool call waits).
    sent: usize,
    text_tool: bool,
}

impl Parse {
    fn feed(&mut self, chunk: &Value, out: &mut StreamOut, on: &mut dyn FnMut(Delta)) {
        if chunk.get("usage").is_some_and(|u| u.is_object()) {
            out.usage = Some(chunk["usage"].clone());
        }
        if let Some(tps) = chunk["timings"]["predicted_per_second"].as_f64().filter(|v| v.is_finite() && *v > 0.0) {
            out.tokens_per_s = Some(tps);
        }
        if let Some(n) = chunk["timings"]["prompt_n"].as_u64() {
            let cached = chunk["timings"]["cache_n"].as_u64().unwrap_or(0);
            out.prompt_new = Some(n as usize);
            out.prompt_total = Some((n + cached) as usize);
        } else if let Some(t) = chunk["usage"]["prompt_tokens"].as_u64() {
            out.prompt_total = Some(t as usize);
        }
        // only a read of some size says much about the rate (a few cached-around tokens read "instantly")
        if let Some(pps) = chunk["timings"]["prompt_per_second"].as_f64().filter(|v| v.is_finite() && *v > 0.0)
            && chunk["timings"]["prompt_n"].as_f64().unwrap_or(0.0) >= 256.0 {
            out.prompt_per_s = Some(pps);
        }
        if carries_output(chunk) {
            let d = &chunk["choices"][0]["delta"];
            let s = |v: &Value| v.as_str().map(str::len).unwrap_or(0);
            let args: usize = d["tool_calls"].as_array().map(|a| a.iter().map(|tc| s(&tc["function"]["arguments"]).max(1)).sum()).unwrap_or(0);
            on(Delta::Output(s(&d["content"]) + s(&d["reasoning_content"]).max(s(&d["reasoning"])) + args));
        }
        let choice = &chunk["choices"][0];
        let delta = &choice["delta"];
        if let Some(t) = delta["reasoning_content"].as_str().or(delta["reasoning"].as_str()).filter(|t| !t.is_empty()) {
            out.reasoning.push_str(t);
            on(Delta::Reasoning(t));
        }
        if let Some(t) = delta["content"].as_str().filter(|t| !t.is_empty()) {
            out.content.push_str(t);
            if !self.text_tool {
                let sent = self.sent;
                if let Some(at) = first_marker(&out.content[sent..]) {
                    self.text_tool = true;
                    if at > 0 {
                        on(Delta::Text(&out.content[sent..sent + at]));
                    }
                    self.sent = sent + at;
                } else {
                    // hold back a tail that could be the start of a marker
                    let mut upto = out.content.len();
                    for m in TEXT_TOOL_MARKERS {
                        for k in (1..m.len()).rev() {
                            let cut = out.content.len().saturating_sub(k);
                            if cut >= sent && cut < upto && out.content.is_char_boundary(cut) && m.starts_with(&out.content[cut..]) {
                                upto = cut;
                                break;
                            }
                        }
                    }
                    if upto > sent {
                        on(Delta::Text(&out.content[sent..upto]));
                        self.sent = upto;
                    }
                }
            }
        }
        if let Some(tcs) = delta["tool_calls"].as_array() {
            for tc in tcs {
                let idx = tc["index"].as_u64().unwrap_or(0);
                let fresh = !self.calls.contains_key(&idx);
                let slot = self.calls.entry(idx).or_default();
                if let Some(id) = tc["id"].as_str().filter(|i| !i.is_empty()) {
                    slot.id = id.into();
                }
                slot.name.push_str(tc["function"]["name"].as_str().unwrap_or(""));
                // most providers stream the arguments as text; a few send the finished object
                match &tc["function"]["arguments"] {
                    Value::String(a) => slot.arguments.push_str(a),
                    a @ Value::Object(_) => slot.arguments = a.to_string(),
                    _ => {}
                }
                if fresh {
                    on(Delta::ToolStart(&slot.name));
                }
                if !slot.arguments.is_empty() {
                    on(Delta::ToolArgs(&slot.name, &slot.arguments));
                }
            }
        }
        if let Some(f) = choice["finish_reason"].as_str() {
            out.finish = f.into();
        }
    }

    /// The reply has ended: pass on held-back text, and pick up tool calls written as text (in the reply, or -- when
    /// the reply is empty -- at the end of the model's reasoning, where some models put them by mistake).
    fn finish(&mut self, out: &mut StreamOut, on: &mut dyn FnMut(Delta)) {
        if !self.text_tool && self.sent < out.content.len() {
            on(Delta::Text(&out.content[self.sent..]));
        }
        out.tool_calls = std::mem::take(&mut self.calls)
            .into_iter()
            .filter(|(_, c)| !c.name.is_empty())
            .map(|(i, mut c)| {
                if c.id.is_empty() {
                    c.id = format!("call_{i}");
                }
                c
            })
            .collect();
        if self.text_tool {
            let (before, found) = text_tool_calls(&out.content);
            if out.tool_calls.is_empty() {
                out.tool_calls = found;
            }
            out.content = before;
        }
        if out.tool_calls.is_empty() && out.content.trim().is_empty() {
            if let Some(at) = first_marker(&out.reasoning) {
                let (_, found) = text_tool_calls(&out.reasoning[at..]);
                out.tool_calls = found;
            }
        }
    }
}

/// Where the first text-form tool call starts, if there is one.
fn first_marker(content: &str) -> Option<usize> {
    TEXT_TOOL_MARKERS.iter().filter_map(|m| content.find(m)).min()
}

/// A tool call written as a JSON object: {"name", "arguments"|"parameters"} or {"function": {...}}.
fn json_call(v: &Value) -> Option<ToolCall> {
    let f = if v["function"].is_object() { &v["function"] } else { v };
    let name = f["name"].as_str().filter(|n| !n.is_empty())?;
    let args = match f.get("arguments").or_else(|| f.get("parameters")) {
        Some(Value::String(s)) => s.clone(),
        Some(a @ Value::Object(_)) => a.to_string(),
        _ => "{}".into(),
    };
    Some(ToolCall { id: String::new(), name: name.to_string(), arguments: args })
}

fn numbered_calls(mut calls: Vec<ToolCall>) -> Vec<ToolCall> {
    for (i, c) in calls.iter_mut().enumerate() {
        c.id = format!("text_call_{i}");
    }
    calls
}

/// Every JSON value written one after another from the start of `s` (stops at the first thing that isn't one).
fn json_values(s: &str) -> Vec<Value> {
    serde_json::Deserializer::from_str(s.trim_start()).into_iter::<Value>().map_while(Result::ok).collect()
}

/// The text before the first text-form tool call, and the calls themselves. Models whose provider didn't turn their
/// tool-call template into real tool calls write them as text, in one of these shapes:
///   GLM:      `<tool_call>name<arg_key>k</arg_key><arg_value>v</arg_value>...</tool_call>`
///   Qwen/Hermes: `<tool_call>{"name": ..., "arguments": {...}}</tool_call>`
///   Nemotron: `<TOOLCALL>[{"name": ..., "arguments": {...}}]</TOOLCALL>`
///   Mistral:  `[TOOL_CALLS][{"name": ..., "arguments": {...}}]` or `[TOOL_CALLS]name[ARGS]{...}`
pub fn text_tool_calls(content: &str) -> (String, Vec<ToolCall>) {
    let Some(at) = first_marker(content) else { return (content.to_string(), vec![]) };
    let rest = &content[at..];
    let mut calls: Vec<ToolCall> = vec![];
    // Qwen / Hermes and Nemotron: JSON inside the markers
    for (open, close) in [("<tool_call>", "</tool_call>"), ("<TOOLCALL>", "</TOOLCALL>")] {
        for chunk in rest.split(open).skip(1) {
            let body = chunk.split(close).next().unwrap_or("");
            for v in json_values(body) {
                let items = if let Value::Array(a) = v { a } else { vec![v] };
                calls.extend(items.iter().filter_map(json_call));
            }
        }
        if !calls.is_empty() {
            return (content[..at].trim_end().to_string(), numbered_calls(calls));
        }
    }
    // Mistral
    for chunk in rest.split("[TOOL_CALLS]").skip(1) {
        let body = chunk.trim_start();
        if body.starts_with('[') || body.starts_with('{') {
            for v in json_values(body) {
                let items = if let Value::Array(a) = v { a } else { vec![v] };
                calls.extend(items.iter().filter_map(json_call));
            }
        } else if let Some((name, args)) = body.split_once("[ARGS]") {
            let args = json_values(args).into_iter().next().unwrap_or(json!({}));
            calls.push(ToolCall { id: String::new(), name: name.trim().to_string(), arguments: args.to_string() });
        }
    }
    if !calls.is_empty() {
        return (content[..at].trim_end().to_string(), numbered_calls(calls));
    }
    // GLM's own format
    let re = regex::Regex::new(r"(?s)<tool_call>\s*([A-Za-z0-9_.\-]+)\s*((?:<arg_key>.*?</arg_key>\s*<arg_value>.*?</arg_value>\s*)*)(?:</tool_call>|$)").unwrap();
    let arg = regex::Regex::new(r"(?s)<arg_key>(.*?)</arg_key>\s*<arg_value>(.*?)</arg_value>").unwrap();
    let calls = re
        .captures_iter(rest)
        .enumerate()
        .map(|(i, c)| {
            let mut args = serde_json::Map::new();
            for a in arg.captures_iter(&c[2]) {
                let v = a[2].trim();
                // numbers, booleans and JSON values stay what they are; anything else is a string
                let parsed = serde_json::from_str::<Value>(v).ok().filter(|x| !x.is_string());
                args.insert(a[1].trim().to_string(), parsed.unwrap_or_else(|| json!(v)));
            }
            ToolCall { id: format!("text_call_{i}"), name: c[1].to_string(), arguments: Value::Object(args).to_string() }
        })
        .collect();
    (content[..at].trim_end().to_string(), calls)
}

pub fn explain(status: u16, body: &str, kind: &str, had_images: bool, model: &str) -> String {
    if had_images && status == 400 && !overflows(body) {
        return "That model can't take images (HTTP 400).".into();
    }
    if had_images && status == 413 {
        return "The provider says the image is too big (HTTP 413). Try a smaller one.".into();
    }
    if local_models::is_local(kind) {
        if let Some(said) = local_models::explain(kind, status, body, model) {
            return said;
        }
    }
    match status {
        401 | 403 => format!("The {kind} provider refused the API key (HTTP {status}). Check it in Settings -> Keys."),
        404 => "The model or endpoint wasn't found (HTTP 404). Check the model name in Settings -> Brain.".into(),
        429 => "The provider is rate-limiting us (HTTP 429). Give it a moment.".into(),
        _ => {
            let snippet: String = body.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(200).collect();
            format!("The provider answered HTTP {status}: {snippet}")
        }
    }
}

pub fn host_of(url: &str) -> String {
    url::Url::parse(url).ok().and_then(|u| u.host_str().map(|h| h.to_lowercase())).unwrap_or_default()
}

pub fn key_for(kind: &str, base_url: &str) -> String {
    let host = host_of(base_url);
    match kind {
        "nim" if host == "nvidia.com" || host.ends_with(".nvidia.com") => keystore::get_secret("nim"),
        "openai" => {
            // pinned to the host it was saved for: changing the address later never sends this key somewhere new
            let saved_for = s(&settings::load(), &["openai_key_host"]).to_string();
            if !saved_for.is_empty() && saved_for == host { keystore::get_secret("openai_compat") } else { String::new() }
        }
        _ => String::new(),
    }
}

/// `Lumilite.exe --bench-llm`: time to the first reasoning, the first word and the end, for each reasoning level,
/// with the configured model and a short coding question. Prints timings only (never the key).
pub fn bench(st: &Value) {
    let base = from_settings(st);
    let messages = vec![
        json!({"role": "system", "content": "You are a helpful coding companion. Keep replies short."}),
        json!({"role": "user", "content": "In two sentences: what does a Python function that returns 'hi ' + name do, and one thing you'd improve?"}),
    ];
    println!("model {} on {} ({})", base.model, base.base_url, base.kind);
    for (level, _) in base.think_levels() {
        let mut c = base.clone();
        c.reasoning = level.into();
        let t0 = std::time::Instant::now();
        let (mut first_think, mut first_word) = (None, None);
        let cancel = AtomicBool::new(false);
        let r = c.stream_max(&messages, None, &mut |d| match d {
            Delta::Reasoning(_) => { first_think.get_or_insert(t0.elapsed()); }
            Delta::Text(_) => { first_word.get_or_insert(t0.elapsed()); }
            _ => {}
        }, &cancel, 600);
        let f = |d: Option<std::time::Duration>| d.map(|d| format!("{:.1}s", d.as_secs_f64())).unwrap_or("-".into());
        match r {
            Ok(o) => println!("reasoning {level:>6}: first thought {}, first word {}, done {:.1}s ({} reasoning chars, {} reply chars)",
                f(first_think), f(first_word), t0.elapsed().as_secs_f64(), o.reasoning.len(), o.content.len()),
            Err(e) => println!("reasoning {level:>6}: failed after {:.1}s: {}", t0.elapsed().as_secs_f64(), e.message),
        }
    }
}

/// The think picker under the chat: the levels the chosen model takes and the one the setting means for it. A model
/// on this PC that isn't running yet is judged by the one set up to run.
pub fn think_choices(st: &Value) -> Value {
    let mut c = from_settings(st);
    if c.kind == "local" && c.model.is_empty() {
        let cfg = crate::local_plan::Config::from_settings(st);
        c.model = crate::local_plan::model(&cfg.model).map(|m| m.api_name.to_string()).unwrap_or_default();
    }
    let levels: Vec<Value> = c.think_levels().iter().map(|(v, l)| json!({"value": v, "label": l})).collect();
    json!({"levels": levels, "level": c.think_level(), "known": c.think_caps().known || c.model.is_empty()})
}

pub fn from_settings(st: &Value) -> Client {
    let kind = s(st, &["provider", "kind"]);
    // the Pi: the PC's model while it's there (model_share.rs), NIM as set otherwise
    if kind == "nim" {
        if let Some((base, model, token)) = crate::model_share::pc_model(st) {
            let mut c = Client::new("openai", &base, &model, &token);
            let r = s(st, &["provider", "reasoning"]);
            if matches!(r, "off" | "on" | "low" | "medium" | "high" | "xhigh") {
                c.reasoning = r.into();
            }
            return c;
        }
    }
    let mut c = if kind == "local" {
        // the model Lumilite runs itself: its address is chosen at start, its name comes from the catalog
        let (base, model) = crate::local_server::endpoint().unwrap_or_else(|| ("http://127.0.0.1:9/v1".into(), String::new()));
        Client::new(kind, &base, &model, "")
    } else {
        let base = s(st, &["provider", "base_url"]);
        Client::new(kind, base, s(st, &["provider", "model"]), &key_for(kind, base))
    };
    let r = s(st, &["provider", "reasoning"]);
    if matches!(r, "off" | "on" | "low" | "medium" | "high" | "xhigh") {
        c.reasoning = r.into();
    }
    if kind == "nim" {
        c.fallbacks = match st["provider"]["fallback_models"].as_array() {
            Some(list) => list.iter().filter_map(|m| m.as_str().map(|m| m.trim().to_string())).filter(|m| !m.is_empty()).collect(),
            None => NIM_FALLBACKS.iter().map(|m| m.to_string()).collect(),
        };
        let secs = st["provider"]["first_token_s"].as_f64().unwrap_or(FIRST_TOKEN_S);
        c.first_token_s = (secs > 0.0).then_some(secs);
    }
    c
}
