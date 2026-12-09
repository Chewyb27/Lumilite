//! The companion's voice. Optional: text-only is a first-class mode and nothing else depends on this.
//!
//!   chatterbox  Resemble AI's Chatterbox (MIT code and weights), run locally by voice.rs, speaking in the sample
//!               clip designed from the user's written description. Nobody's voice is ever recorded or uploaded.
//!   fish        Fish Audio's cloud API, user-opted. Their weights are CC-BY-NC-SA (non-commercial); the UI says so
//!               at the point of choice and needs an explicit acknowledgement before it is used.
//!   zonos3      ZONOS3-Mini on the processor (zonos.rs), speaking in a voice copied once from a clip: usually the
//!               character's Fish Audio voice reading a script, so it sounds close to Fish but runs here, free.

use crate::net::{self, Profile};
use crate::settings::{b, s};
use crate::{events, keystore, paths, voice, zonos};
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
        "zonos3" => zonos::speak(&text),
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

/// What the voice reads for a Fish Audio reference: plain, varied sentences (a question, an exclamation, a list,
/// numbers), about 40 seconds in all. Fish Audio clones a voice from 10+ seconds of clean speech; more is better.
const FISH_LINES: &[&str] = &[
    "Hi there. This is a short recording of my voice, so it can be used as a reference.",
    "I like quiet mornings, a warm drink, and working through a tricky problem one step at a time.",
    "Did you see that? It actually worked on the first try, which almost never happens!",
    "Here's the plan: first we read the code, then we change one thing, and then we test it properly.",
    "Some days are busy and some are slow, but there is usually something small worth smiling about.",
    "The meeting moved to half past three on Thursday, so we still have two whole days to get ready.",
    "Thanks for listening. That's all for now, and I'll talk to you again soon.",
];

/// A longer clip in the designed voice, for uploading to Fish Audio as a voice reference: the speech engine reads
/// FISH_LINES with the designed sample, and the parts are joined with short pauses into one 16-bit WAV.
pub fn fish_reference_clip(st: &Value) -> Result<Vec<u8>, String> {
    let reference = reference_path(st).ok_or("Design a voice first and keep it (\"Use this voice\"), then save the clip.")?;
    let mut pcm: Vec<u8> = vec![];
    let mut format: Option<(u16, u32, u16)> = None; // channels, rate, bits
    for line in FISH_LINES {
        let (wav, _) = chatterbox(line, Some(reference.clone()))?;
        let (fmt, data) = wav_pcm(&wav).ok_or("The speech engine sent audio this couldn't read.")?;
        if format.is_some_and(|f| f != fmt) {
            return Err("The speech engine changed its audio format mid-way; try again.".into());
        }
        format = Some(fmt);
        let (ch, rate, bits) = fmt;
        if !pcm.is_empty() {
            let pause = (rate as usize * 45 / 100) * ch as usize * (bits as usize / 8); // 0.45 s between sentences
            pcm.extend(std::iter::repeat_n(0u8, pause));
        }
        pcm.extend_from_slice(data);
    }
    let (ch, rate, bits) = format.ok_or("nothing was spoken")?;
    Ok(wav_bytes(ch, rate, bits, &pcm))
}

/// (channels, sample rate, bits per sample) and the PCM data of a plain WAV file.
fn wav_pcm(b: &[u8]) -> Option<((u16, u32, u16), &[u8])> {
    if b.len() < 12 || &b[0..4] != b"RIFF" || &b[8..12] != b"WAVE" {
        return None;
    }
    let (mut i, mut fmt) = (12, None);
    while i + 8 <= b.len() {
        let id = &b[i..i + 4];
        let len = u32::from_le_bytes(b[i + 4..i + 8].try_into().ok()?) as usize;
        let body = b.get(i + 8..(i + 8 + len).min(b.len()))?;
        if id == b"fmt " && body.len() >= 16 {
            if u16::from_le_bytes([body[0], body[1]]) != 1 {
                return None; // only plain PCM
            }
            fmt = Some((u16::from_le_bytes([body[2], body[3]]), u32::from_le_bytes(body[4..8].try_into().ok()?), u16::from_le_bytes([body[14], body[15]])));
        } else if id == b"data" {
            return Some((fmt?, body));
        }
        i += 8 + len + (len & 1);
    }
    None
}

fn wav_bytes(ch: u16, rate: u32, bits: u16, pcm: &[u8]) -> Vec<u8> {
    let align = ch * (bits / 8);
    let mut out = Vec::with_capacity(44 + pcm.len());
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + pcm.len() as u32).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&ch.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * align as u32).to_le_bytes());
    out.extend_from_slice(&align.to_le_bytes());
    out.extend_from_slice(&bits.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(pcm.len() as u32).to_le_bytes());
    out.extend_from_slice(pcm);
    out
}

/// Free within Fish Audio's fair-use limits; the model a voice made on its free tier is for.
const FISH_DEFAULT_MODEL: &str = "s2.1-pro-free";

fn fish(text: &str, st: &Value) -> Result<(Vec<u8>, &'static str), String> {
    fish_as(text, st, "mp3").map(|b| (b, "audio/mpeg"))
}

/// The character's Fish Audio voice reading `text`, as a WAV (for copying the voice to the engine on this PC).
pub fn fish_clip(text: &str, st: &Value) -> Result<Vec<u8>, String> {
    if !b(st, &["voice", "fish_nc_ack"], false) {
        return Err("Fish Audio is non-commercial; confirm that in the Fish Audio section of Settings -> Voice first.".into());
    }
    fish_as(text, st, "wav")
}

/// Join WAV clips of the same format into one, with a short pause between them.
pub fn join_wavs(wavs: &[Vec<u8>]) -> Result<Vec<u8>, String> {
    if wavs.len() == 1 {
        return Ok(wavs[0].clone());
    }
    let mut pcm: Vec<u8> = vec![];
    let mut format: Option<(u16, u32, u16)> = None;
    for w in wavs {
        let (fmt, data) = wav_pcm(w).ok_or("The voice sent audio this couldn't read.")?;
        if format.is_some_and(|f| f != fmt) {
            return Err("The voice changed its audio format mid-way; try again.".into());
        }
        format = Some(fmt);
        let (ch, rate, bits) = fmt;
        if !pcm.is_empty() {
            pcm.extend(std::iter::repeat_n(0u8, (rate as usize * 25 / 100) * ch as usize * (bits as usize / 8)));
        }
        pcm.extend_from_slice(data);
    }
    let (ch, rate, bits) = format.ok_or("nothing was spoken")?;
    Ok(wav_bytes(ch, rate, bits, &pcm))
}

fn fish_as(text: &str, st: &Value, format: &str) -> Result<Vec<u8>, String> {
    let key = keystore::get_secret("fish");
    if key.is_empty() {
        return Err("Add your Fish Audio key under Keys.".into());
    }
    let mut body = json!({"text": text, "format": format});
    let rid = s(st, &["voice", "fish_reference_id"]);
    if !rid.is_empty() {
        body["reference_id"] = json!(rid);
    }
    let model = match s(st, &["voice", "fish_model"]).trim() {
        "" => FISH_DEFAULT_MODEL,
        m => m,
    };
    let auth = format!("Bearer {key}");
    let mut r = net::post_json(Profile::Model, "https://api.fish.audio/v1/tts", &[("Authorization", &auth), ("model", model)], &body)
        .map_err(|e| format!("Couldn't reach Fish Audio ({}).", e.kind()))?;
    let code = net::status(&r);
    if code != 200 {
        return Err(fish_error(code, &net::text(&mut r), model));
    }
    net::bytes(&mut r, 64 << 20).map_err(|e| e.to_string())
}

/// What went wrong with Fish Audio, in plain words, with Fish's own message when it sent one.
fn fish_error(code: u16, body: &str, model: &str) -> String {
    let theirs: String = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| ["message", "detail", "error"].iter().find_map(|k| v[*k].as_str().map(String::from)))
        .unwrap_or_else(|| body.trim().to_string())
        .chars()
        .take(200)
        .collect();
    let plain = match code {
        402 if model.ends_with("-free") => format!("Fish Audio wants payment even for the free model {model} (HTTP 402): you may be over its fair-use limit. Wait a while, or add API credit on fish.audio."),
        402 => format!("Fish Audio says the account has no API credit for the model {model} (HTTP 402). Pick a free model in Settings -> Voice, or add API credit on fish.audio (billed separately from the website plan)."),
        401 | 403 => format!("Fish Audio didn't accept the key (HTTP {code}). Check it under Settings -> Brain & engine -> Keys."),
        404 => "Fish Audio couldn't find that voice (HTTP 404). Check the Fish Audio voice ID in Settings -> Voice.".to_string(),
        429 => "Fish Audio is limiting how fast you can ask (HTTP 429). Wait a moment and try again.".to_string(),
        c if c >= 500 => format!("Fish Audio is having trouble on its side (HTTP {c}). Try again in a little while."),
        c => format!("Fish Audio answered HTTP {c}."),
    };
    if theirs.is_empty() { plain } else { format!("{plain} (Fish Audio: {theirs})") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fish_errors_are_explained() {
        let e = fish_error(402, r#"{"status": 402, "message": "Insufficient balance"}"#, "s1");
        assert!(e.contains("no API credit for the model s1") && e.contains("Pick a free model"), "{e}");
        assert!(fish_error(402, "", "s2.1-pro-free").contains("fair-use"));
        assert!(e.contains("(Fish Audio: Insufficient balance)"), "{e}");
        assert!(fish_error(401, "", "s1").contains("didn't accept the key"));
        assert!(!fish_error(401, "", "s1").contains("(Fish Audio:"));
        assert!(fish_error(418, "teapot", "s1").ends_with("(Fish Audio: teapot)"));
    }

    #[test]
    fn wav_round_trip_and_join() {
        let pcm: Vec<u8> = (0..4800u32).flat_map(|i| ((i % 200) as i16 * 50).to_le_bytes()).collect();
        let wav = wav_bytes(1, 24000, 16, &pcm);
        let ((ch, rate, bits), data) = wav_pcm(&wav).unwrap();
        assert_eq!((ch, rate, bits), (1, 24000, 16));
        assert_eq!(data, &pcm[..]);
        // a LIST chunk before the data (as some writers add) is skipped
        let mut odd = wav[..36].to_vec();
        odd.extend_from_slice(b"LIST");
        odd.extend_from_slice(&4u32.to_le_bytes());
        odd.extend_from_slice(b"INFO");
        odd.extend_from_slice(&wav[36..]);
        assert_eq!(wav_pcm(&odd).unwrap().1, &pcm[..]);
        assert!(wav_pcm(b"not a wav").is_none());
    }

    #[test]
    fn the_fish_script_is_long_enough() {
        // Fish Audio wants 10+ seconds; at ~2.6 words a second this is well over 30
        let words: usize = FISH_LINES.iter().map(|l| l.split_whitespace().count()).sum();
        assert!(words > 100, "{words} words");
    }
}
