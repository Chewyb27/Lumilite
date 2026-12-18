//! Looking at images the user attaches.
//!
//! Two routes, chosen per turn:
//!   * the chat model can see images itself -> the image goes into the user's message as an image part;
//!   * it can't -> a vision model describes the image first, and the description goes into the message as text.
//! If no model can look, the message says so plainly, and the companion is told not to guess.

use crate::llm::{self, Client, LlmError};
use crate::settings::s;
use crate::uploads;
use serde_json::{Value, json};

pub const SENT_NOTE: &str = "\n\n(They attached an image. You are seeing it yourself -- look at it and answer from what is in it.)";
const DESCRIBE_PROMPT: &str = "Describe this image for a developer. Transcribe any visible text exactly. Mention layout, error messages, numbers and colours. Under 300 words.";
const RETRY_STATUS: &[u16] = &[400, 404, 410, 413, 415, 429, 500, 502, 503, 504];

pub fn chat_model_sees(st: &Value) -> bool {
    match s(st, &["vision", "native"]) {
        "yes" => true,
        "no" => false,
        _ => {
            let model = s(st, &["provider", "model"]);
            // the PC's model answering for the Pi (model_share.rs): it sees when the PC started it with its reader
            if s(st, &["provider", "kind"]) == "nim" && crate::model_share::pc_model(st).is_some() {
                return crate::model_share::pc_sees(st);
            }
            // the model Lumilite runs itself: it sees when it was started with its picture reader
            if s(st, &["provider", "kind"]) == "local" {
                return crate::local_server::sees();
            }
            if s(st, &["provider", "kind"]) == "nim" {
                st["vision"]["models"].as_array().is_some_and(|m| m.iter().any(|x| x.as_str() == Some(model))) || looks_like_vision(model)
            } else {
                let local = s(st, &["vision", "local_model"]);
                !local.is_empty() && local == model
            }
        }
    }
}

/// Model names that say they see (-vl, vision, glm-*v). A wrong guess costs nothing: a model that refuses the
/// picture is retried with the vision models, then in words.
fn looks_like_vision(model: &str) -> bool {
    let m = model.to_lowercase();
    m.contains("-vl") || m.contains("vision") || m.contains("glm-5.3") || m.contains("qwen4")
}

/// Vision-capable clients to try, in order.
pub fn clients(st: &Value) -> Vec<Client> {
    let kind = s(st, &["provider", "kind"]);
    let base = s(st, &["provider", "base_url"]);
    if kind == "nim" && crate::model_share::pc_model(st).is_some() {
        // the PC's model is answering: it is the one to look, when it can; NIM's vision models otherwise
        let mut v = if crate::model_share::pc_sees(st) { vec![llm::from_settings(st)] } else { vec![] };
        let base = s(st, &["provider", "base_url"]);
        let key = llm::key_for("nim", base);
        v.extend(st["vision"]["models"].as_array().into_iter().flatten().filter_map(Value::as_str).filter(|m| !m.is_empty()).map(|m| Client::new("nim", base, m, &key)));
        return v;
    }
    if kind == "nim" {
        let key = llm::key_for("nim", base);
        return st["vision"]["models"].as_array().into_iter().flatten().filter_map(Value::as_str).filter(|m| !m.is_empty()).map(|m| Client::new("nim", base, m, &key)).collect();
    }
    if kind == "local" {
        return if crate::local_server::sees() { vec![llm::from_settings(st)] } else { vec![] };
    }
    let local = s(st, &["vision", "local_model"]);
    if !local.is_empty() {
        return vec![Client::new(kind, base, local, &llm::key_for(kind, base))];
    }
    vec![]
}

/// images: [{name, id?|url?}]
pub fn image_parts(images: &[Value]) -> Vec<Value> {
    let mut parts = vec![];
    for i in images {
        parts.push(json!({"type": "text", "text": format!("They sent: {}", i["name"].as_str().unwrap_or(""))}));
        let url = i["url"].as_str().map(String::from).unwrap_or_else(|| uploads::data_url(i["id"].as_str().unwrap_or("")));
        parts.push(json!({"type": "image_url", "image_url": {"url": url}}));
    }
    parts
}

pub fn with_images(text: &str, images: &[Value]) -> Value {
    let mut parts = vec![json!({"type": "text", "text": format!("{text}{SENT_NOTE}")})];
    parts.extend(image_parts(images));
    json!({"role": "user", "content": parts})
}

pub fn could_not(images: &[Value], reason: &str) -> String {
    let names: Vec<&str> = images.iter().map(|i| i["name"].as_str().unwrap_or("")).collect();
    format!(
        "\n\n[They attached an image ({}), but you couldn't look at it this turn: {reason} Tell them that. Do not describe it or guess what is in it.]",
        names.join(", ")
    )
}

pub fn worth_retrying(e: &LlmError) -> bool {
    e.status.is_none_or(|s| RETRY_STATUS.contains(&s))
}

/// (description, model used). Errors when no vision model could look.
pub fn describe(st: &Value, images: &[Value], question: &str) -> Result<(String, String), LlmError> {
    let tried = clients(st);
    if tried.is_empty() {
        return Err(LlmError::new("No vision model is set. Pick one in Settings -> Brain, or use NVIDIA NIM."));
    }
    let mut prompt = DESCRIBE_PROMPT.to_string();
    if !question.trim().is_empty() {
        prompt.push_str(&format!("\n\nThey asked: {}", question.chars().take(1000).collect::<String>()));
    }
    let mut parts = vec![json!({"type": "text", "text": prompt})];
    parts.extend(image_parts(images));
    let max = st["vision"]["describe_max_tokens"].as_u64().unwrap_or(700) as u32;
    let mut last = LlmError::new("No vision model could look.");
    for c in tried {
        match c.complete_parts(json!(parts), max, 0.2) {
            Ok(t) if !t.trim().is_empty() => return Ok((t.trim().to_string(), c.model.clone())),
            Ok(_) => last = LlmError::new("The vision model answered with nothing."),
            Err(e) => {
                let retry = worth_retrying(&e);
                last = e;
                if !retry {
                    break;
                }
            }
        }
    }
    Err(last)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_that_see() {
        assert!(looks_like_vision("z-ai/glm-5.3-flash") && looks_like_vision("nvidia/foo-vl-120b"));
        assert!(!looks_like_vision("meta/llama-3.3-70b-instruct"));
    }

    #[test]
    fn pc_model_sees_only_when_it_says_so() {
        let st = json!({"provider": {"kind": "nim", "model": "plain-model"}, "vision": {"native": "auto", "models": []}});
        assert!(!chat_model_sees(&st));
        assert!(chat_model_sees(&json!({"provider": {"kind": "nim", "model": "x-vl-1"}, "vision": {"native": "auto", "models": []}})));
    }
}
