//! The companion's voice. Optional: text-only is a first-class mode and nothing else depends on this.
//!
//!   chatterbox  Resemble AI's Chatterbox (MIT code and weights), run locally by voice.rs, speaking in the sample
//!               clip designed from the user's written description. Nobody's voice is ever recorded or uploaded.
//!   fish        Fish Audio's cloud API, user-opted. Their weights are CC-BY-NC-SA (non-commercial); the UI says so
//!               at the point of choice and needs an explicit acknowledgement before it is used.

use crate::net::{self, Profile};
use crate::settings::{b, s};
use crate::{events, keystore, paths, voice};
use base64::Engine;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::time::Duration;

pub fn reference_path(st: &Value) -> Option<PathBuf> {
    let name = s(st, &["voice", "reference"]);
    if name.is_empty() || name.contains(['/', '\\']) || name.contains("..") {
        return None;
    }
    let p = paths::char_sub("voices").join(name);
    p.is_file().then_some(p)
}

/// (audio bytes, mime type).
pub fn synthesize(text: &str, st: &Value) -> Result<(Vec<u8>, &'static str), String> {
    let text: String = text.trim().chars().take(3000).collect();
    if text.is_empty() {
        return Err("nothing to say".into());
    }
    events::emit("speak", json!({"phase": "start", "chars": text.chars().count()}));
    let r = match s(st, &["voice", "engine"]) {
        "chatterbox" => chatterbox(&text, reference_path(st)),
        "fish" if !b(st, &["voice", "fish_nc_ack"], false) => Err("Fish Audio is non-commercial; confirm that in Settings -> Voice first.".into()),
        "fish" => fish(&text, st),
        _ => Err("Voice is off.".into()),
    };
    events::emit("speak", json!({"phase": "end"}));
    r
}

fn chatterbox(text: &str, reference: Option<PathBuf>) -> Result<(Vec<u8>, &'static str), String> {
    let reference = reference.ok_or("Design a voice first (Settings -> Voice): describe it, listen, keep it.")?;
    let ref_b64 = base64::engine::general_purpose::STANDARD.encode(std::fs::read(&reference).map_err(|e| e.to_string())?);
    let body = json!({"text": text, "temperature": 0.8, "reference_b64": ref_b64});
    let mut last = String::new();
    for _ in 0..2 {
        // The speech engine is ours to run: start it if needed, wait until it can speak, and if it dies mid-reply
        // start it again once before telling the user anything.
        let url = voice::ensure_service(Duration::from_secs(300))?;
        let mut r = match net::post_json(Profile::Model, &format!("{url}/tts"), &[], &body) {
            Ok(r) => r,
            Err(e) => {
                last = e.kind().into();
                voice::stop_service();
                continue;
            }
        };
        if net::status(&r) == 200 {
            return net::bytes(&mut r, 64 << 20).map(|b| (b, "audio/wav")).map_err(|e| e.to_string());
        }
        let code = net::status(&r);
        last = net::json(&mut r).and_then(|v| v["error"].as_str().map(|e| e.chars().take(200).collect())).unwrap_or(format!("HTTP {code}"));
        if last.to_lowercase().contains("memory") {
            voice::stop_service();
            return Err("The voice ran out of memory on this reply. Close other heavy programs (games, video editors) and it will speak again on the next reply.".into());
        }
        voice::stop_service();
    }
    Err(format!(
        "The voice engine stopped twice in a row. Open Settings -> Voice and press \"Repair voice\". (Details: {})",
        if last.is_empty() { "no answer".into() } else { last }
    ))
}

fn fish(text: &str, st: &Value) -> Result<(Vec<u8>, &'static str), String> {
    let key = keystore::get_secret("fish");
    if key.is_empty() {
        return Err("Add your Fish Audio key under Keys.".into());
    }
    let mut body = json!({"text": text, "format": "mp3"});
    let rid = s(st, &["voice", "fish_reference_id"]);
    if !rid.is_empty() {
        body["reference_id"] = json!(rid);
    }
    let model = if s(st, &["voice", "fish_model"]).is_empty() { "s1" } else { s(st, &["voice", "fish_model"]) };
    let auth = format!("Bearer {key}");
    let mut r = net::post_json(Profile::Model, "https://api.fish.audio/v1/tts", &[("Authorization", &auth), ("model", model)], &body)
        .map_err(|e| format!("Couldn't reach Fish Audio ({}).", e.kind()))?;
    if net::status(&r) != 200 {
        return Err(format!("Fish Audio answered HTTP {}.", net::status(&r)));
    }
    net::bytes(&mut r, 64 << 20).map(|b| (b, "audio/mpeg")).map_err(|e| e.to_string())
}
