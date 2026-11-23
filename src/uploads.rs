//! Files the user attaches to a chat message: images and text files.
//!
//! Uploaded one at a time (POST /api/uploads, size-capped while streaming), checked by what the bytes are rather than
//! what the browser says they are, and saved under <data>/uploads/ with a random prefix. A chat message then names
//! them by id. History keeps the ids and names only -- never image bytes.
//!
//! The id format is the whole sandbox: path_for() accepts nothing but "<12 hex>_<safe name>".

use crate::{paths, sys};
use base64::Engine;
use serde_json::{Value, json};
use std::path::PathBuf;

pub const MAX_FILES: usize = 6;
pub const MAX_IMAGE_BYTES: usize = 6 * 1024 * 1024;
pub const MAX_DOC_BYTES: usize = 2 * 1024 * 1024;
const TEXT_CHARS_PER_FILE: usize = 15_000;
const TEXT_CHARS_TOTAL: usize = 30_000;
const TEXT_SUFFIXES: &[&str] = &[
    ".txt", ".md", ".markdown", ".json", ".jsonl", ".csv", ".tsv", ".log", ".py", ".js", ".mjs", ".ts", ".tsx", ".jsx", ".html", ".htm", ".css",
    ".yaml", ".yml", ".toml", ".ini", ".cfg", ".xml", ".sh", ".bat", ".ps1", ".c", ".h", ".cpp", ".hpp", ".cs", ".java", ".go", ".rs", ".rb",
    ".php", ".sql", ".lua", ".kt", ".swift", ".gd", ".glsl", ".env", ".diff", ".patch", ".tex", ".rst",
];

pub fn folder() -> PathBuf {
    paths::sub("uploads")
}

pub fn safe_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or("file");
    let s: String = base.chars().map(|c| if c.is_ascii_alphanumeric() || "_.-".contains(c) { c } else { '_' }).collect();
    let s: String = s.trim_start_matches('.').chars().take(60).collect();
    if s.is_empty() { "file".into() } else { s }
}

pub fn image_mime(data: &[u8]) -> Option<&'static str> {
    if data.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("image/jpeg")
    } else if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if data.len() >= 12 && &data[..4] == b"RIFF" && &data[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

fn suffix(name: &str) -> String {
    name.rfind('.').map(|i| name[i..].to_lowercase()).unwrap_or_default()
}

/// ("image" | "text", mime), decided by the bytes.
pub fn sniff(data: &[u8], name: &str, claimed: &str) -> Result<(&'static str, &'static str), String> {
    if let Some(m) = image_mime(data) {
        return Ok(("image", m));
    }
    let sfx = suffix(name);
    if claimed.starts_with("image/") || [".jpg", ".jpeg", ".png", ".webp", ".gif"].contains(&sfx.as_str()) {
        return Err("That doesn't look like a real image.".into());
    }
    let head = &data[..data.len().min(4096)];
    if !head.contains(&0) && (TEXT_SUFFIXES.contains(&sfx.as_str()) || claimed.starts_with("text/")) {
        if std::str::from_utf8(data).is_ok() || data.starts_with(&[0xff, 0xfe]) || data.starts_with(&[0xfe, 0xff]) {
            return Ok(("text", "text/plain"));
        }
    }
    Err("I can't read that kind of file. Images and text files only.".into())
}

pub fn save(data: &[u8], name: &str, claimed: &str) -> Result<Value, String> {
    if data.is_empty() {
        return Err("That file is empty.".into());
    }
    let (kind, mime) = sniff(data, name, claimed)?;
    if kind == "image" && data.len() > MAX_IMAGE_BYTES {
        return Err("That image is over 6 MB. Shrink it first.".into());
    }
    if kind == "text" && data.len() > MAX_DOC_BYTES {
        return Err("That file is over 2 MB.".into());
    }
    let mut clean = safe_name(name);
    if kind == "image" && ![".jpg", ".jpeg", ".png", ".webp", ".gif"].contains(&suffix(&clean).as_str()) {
        clean.push_str(match mime {
            "image/jpeg" => ".jpg",
            "image/png" => ".png",
            "image/webp" => ".webp",
            _ => ".gif",
        });
    }
    let id = format!("{}_{}", sys::hex_id(12), clean);
    paths::write_atomic_bytes(&folder().join(&id), data).map_err(|e| e.to_string())?;
    Ok(json!({"id": id, "name": clean, "type": mime, "kind": kind, "size": data.len()}))
}

fn valid_id(id: &str) -> bool {
    let b = id.as_bytes();
    b.len() > 13
        && b.len() <= 133
        && b[..12].iter().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(c))
        && b[12] == b'_'
        && id[13..].chars().all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
}

pub fn path_for(id: &str) -> Option<PathBuf> {
    if !valid_id(id) {
        return None;
    }
    let p = folder().join(id);
    p.is_file().then_some(p)
}

pub fn describe(id: &str) -> Option<Value> {
    let p = path_for(id)?;
    let data = std::fs::read(&p).ok()?;
    let mime = image_mime(&data[..data.len().min(16)]);
    Some(json!({"id": id, "name": &id[13..], "type": mime.unwrap_or("text/plain"), "kind": if mime.is_some() { "image" } else { "text" }, "size": data.len()}))
}

pub fn data_url(id: &str) -> String {
    let data = path_for(id).and_then(|p| std::fs::read(p).ok()).unwrap_or_default();
    format!("data:{};base64,{}", image_mime(&data).unwrap_or("application/octet-stream"), base64::engine::general_purpose::STANDARD.encode(&data))
}

pub fn text_of(id: &str) -> String {
    let data = path_for(id).and_then(|p| std::fs::read(p).ok()).unwrap_or_default();
    if data.starts_with(&[0xff, 0xfe]) || data.starts_with(&[0xfe, 0xff]) {
        let le = data.starts_with(&[0xff, 0xfe]);
        let units: Vec<u16> = data[2..].chunks_exact(2).map(|b| if le { u16::from_le_bytes([b[0], b[1]]) } else { u16::from_be_bytes([b[0], b[1]]) }).collect();
        return String::from_utf16_lossy(&units);
    }
    String::from_utf8_lossy(&data).into_owned()
}

/// What is added to the user's message for its attachments: text files inline (capped), images by name.
pub fn build_message_text(items: &[Value]) -> String {
    if items.is_empty() {
        return String::new();
    }
    let names: Vec<&str> = items.iter().map(|i| i["name"].as_str().unwrap_or("")).collect();
    let mut out = vec![format!("\n\n[Attached: {}]", names.join(", "))];
    let mut left = TEXT_CHARS_TOTAL;
    for i in items {
        let name = i["name"].as_str().unwrap_or("");
        if i["kind"] == "image" {
            out.push(format!("[Image: {name}]"));
            continue;
        }
        let id = i["id"].as_str().unwrap_or("");
        let text = text_of(id);
        let n = text.chars().count();
        let take = TEXT_CHARS_PER_FILE.min(left);
        left -= n.min(take);
        let mut block = format!("[File: {name}]\n```\n{}\n```", text.chars().take(take).collect::<String>());
        if n > take {
            block.push_str(&format!("\n[...the rest was cut off. read_upload with id {id} reads more]"));
        }
        out.push(block);
    }
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ids_are_the_sandbox() {
        assert!(valid_id("0123456789ab_photo.png"));
        assert!(!valid_id("../../etc_passwd"));
        assert!(!valid_id("0123456789ab_..\\x"));
        assert!(!valid_id("0123456789AB_x"));
    }
    #[test]
    fn sniffing() {
        assert_eq!(sniff(b"\x89PNG\r\n\x1a\nxxxx", "a.png", "").unwrap().0, "image");
        assert!(sniff(b"hello", "a.png", "").is_err());
        assert_eq!(sniff(b"hello", "a.md", "").unwrap().0, "text");
        assert!(sniff(b"MZ\x00\x00", "a.exe", "").is_err());
    }
}
