//! The companion's brain: one OpenAI-compatible chat client for every provider.
//!
//! NVIDIA NIM (default), any OpenAI-compatible endpoint, Ollama, LM Studio and llama.cpp's server all speak
//! POST {base_url}/chat/completions with the same streaming and tool-call shapes, so there is one client.
//!
//! Key isolation: a key only ever goes to the provider it belongs to. The NIM key is sent only to *.nvidia.com hosts
//! (whatever base_url says); the custom-endpoint key only to the host it was saved for; local servers get none.

use crate::net::{self, NetError, Profile};
use crate::settings::s;
use crate::{keystore, local_models, settings};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};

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
    pub fn new(m: impl Into<String>) -> Self {
        LlmError { message: m.into(), status: None }
    }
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
}

/// What arrives while a reply streams in.
pub enum Delta<'a> {
    Text(&'a str),
    /// The model started writing a tool call (its name, as far as it is known yet).
    ToolStart(&'a str),
    /// More of a tool call's arguments arrived (total characters so far).
    ToolArgs(usize),
}

#[derive(Clone)]
pub struct Client {
    pub kind: String,
    pub base_url: String,
    pub model: String,
    key: String,
}

impl Client {
    pub fn new(kind: &str, base_url: &str, model: &str, key: &str) -> Self {
        Client { kind: kind.into(), base_url: base_url.trim_end_matches('/').into(), model: model.into(), key: key.into() }
    }

    fn headers(&self) -> Vec<(String, String)> {
        let mut h = vec![];
        if !self.key.is_empty() {
            h.push(("Authorization".to_string(), format!("Bearer {}", self.key)));
        }
        h
    }

    fn body(&self, messages: &[Value], tools: Option<&[Value]>, stream: bool, max_tokens: u32, temperature: f64) -> Value {
        let mut body = json!({"model": self.model, "messages": messages, "stream": stream, "max_tokens": max_tokens, "temperature": temperature});
        if let Some(t) = tools.filter(|t| !t.is_empty()) {
            body["tools"] = json!(t);
            body["tool_choice"] = json!("auto");
        }
        // The model's own hidden reasoning is switched off: the companion's one-line thought is asked for in the
        // prompt instead, and on a home PC reasoning makes every reply many times slower (measured: 82 s -> 3 s).
        match self.kind.as_str() {
            "nim" | "llamacpp" => body["chat_template_kwargs"] = json!({"thinking": false, "enable_thinking": false}),
            "ollama" => body["reasoning_effort"] = json!("none"),
            _ => {}
        }
        body
    }

    fn post(&self, body: &Value) -> Result<net::Response, LlmError> {
        let h = self.headers();
        let hr: Vec<(&str, &str)> = h.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
        net::post_json(Profile::Model, &format!("{}/chat/completions", self.base_url), &hr, body).map_err(|e| self.unreachable(&e))
    }

    /// Stream one completion; `on` hears text and tool-call progress as it lands.
    pub fn stream(&self, messages: &[Value], tools: Option<&[Value]>, on: &mut dyn FnMut(Delta), cancel: &AtomicBool) -> Result<StreamOut, LlmError> {
        self.stream_max(messages, tools, on, cancel, 4096)
    }

    pub fn stream_max(&self, messages: &[Value], tools: Option<&[Value]>, on: &mut dyn FnMut(Delta), cancel: &AtomicBool, max_tokens: u32) -> Result<StreamOut, LlmError> {
        if self.model.is_empty() {
            return Err(LlmError::new("No model is set -- pick one in Settings -> Brain."));
        }
        let mut r = self.post(&self.body(messages, tools, true, max_tokens, 0.6))?;
        let st = net::status(&r);
        if st >= 400 {
            let text = net::text(&mut r);
            return Err(LlmError { message: explain(st, &text, &self.kind, has_images(messages), &self.model), status: Some(st) });
        }
        let mut out = StreamOut::default();
        let mut calls: BTreeMap<u64, ToolCall> = BTreeMap::new();
        for line in net::lines(r) {
            if cancel.load(Ordering::Relaxed) {
                out.finish = "cancelled".into();
                break;
            }
            let line = match line {
                Ok(l) => l,
                Err(e) => {
                    let ne = if e.kind() == std::io::ErrorKind::TimedOut { NetError::Timeout } else { NetError::Other(e.to_string()) };
                    return Err(self.unreachable(&ne));
                }
            };
            let Some(data) = line.strip_prefix("data:") else { continue };
            let data = data.trim();
            if data == "[DONE]" {
                break;
            }
            let Ok(chunk) = serde_json::from_str::<Value>(data) else { continue };
            if chunk.get("usage").is_some_and(|u| u.is_object()) {
                out.usage = Some(chunk["usage"].clone());
            }
            let choice = &chunk["choices"][0];
            let delta = &choice["delta"];
            if let Some(t) = delta["content"].as_str().filter(|t| !t.is_empty()) {
                out.content.push_str(t);
                on(Delta::Text(t));
            }
            if let Some(tcs) = delta["tool_calls"].as_array() {
                for tc in tcs {
                    let idx = tc["index"].as_u64().unwrap_or(0);
                    let fresh = !calls.contains_key(&idx);
                    let slot = calls.entry(idx).or_default();
                    if let Some(id) = tc["id"].as_str().filter(|i| !i.is_empty()) {
                        slot.id = id.into();
                    }
                    slot.name.push_str(tc["function"]["name"].as_str().unwrap_or(""));
                    slot.arguments.push_str(tc["function"]["arguments"].as_str().unwrap_or(""));
                    if fresh {
                        on(Delta::ToolStart(&slot.name));
                    } else {
                        on(Delta::ToolArgs(slot.arguments.len()));
                    }
                }
            }
            if let Some(f) = choice["finish_reason"].as_str() {
                out.finish = f.into();
            }
        }
        out.tool_calls = calls
            .into_iter()
            .filter(|(_, c)| !c.name.is_empty())
            .map(|(i, mut c)| {
                if c.id.is_empty() {
                    c.id = format!("call_{i}");
                }
                c
            })
            .collect();
        Ok(out)
    }

    /// One non-streamed answer to one user message; content is a string or a list of text / image_url parts.
    pub fn complete_parts(&self, content: Value, max_tokens: u32, temperature: f64) -> Result<String, LlmError> {
        let messages = vec![json!({"role": "user", "content": content})];
        let mut r = self.post(&self.body(&messages, None, false, max_tokens, temperature))?;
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

pub fn explain(status: u16, body: &str, kind: &str, had_images: bool, model: &str) -> String {
    if had_images && status == 400 {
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

pub fn from_settings(st: &Value) -> Client {
    let kind = s(st, &["provider", "kind"]);
    let base = s(st, &["provider", "base_url"]);
    Client::new(kind, base, s(st, &["provider", "model"]), &key_for(kind, base))
}
