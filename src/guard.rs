//! Keeps secrets out of anything the companion sends to other people (Discord, other people's companions).
//!
//!   1. exclusion -- secret memories/notes never enter a Discord prompt at all, and Discord turns get no tools, no
//!      workspace and no history from the private chat. Nothing can leak that was never shown.
//!   2. outbound check -- every message is checked before it leaves: stored API keys/tokens, anything that looks like
//!      a credential, and secret memories (verbatim, or a run of their words). A hit is redacted; if anything about
//!      the check fails, the message is blocked rather than sent (fail safe).

use crate::{keystore, mind_store};
use regex::Regex;
use std::collections::HashSet;
use std::sync::LazyLock;

const RUN_WORDS: usize = 5;
const REDACTED: &str = "[redacted]";

static KEY_PATTERNS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        r"nvapi-[A-Za-z0-9_-]{20,}",
        r"\bsk-[A-Za-z0-9_-]{20,}",
        r"\b(gh[pousr]_[A-Za-z0-9]{30,})",
        r"\b[MN][A-Za-z\d_-]{23,25}\.[A-Za-z\d_-]{6}\.[A-Za-z\d_-]{27,}",
        r"\bAKIA[0-9A-Z]{16}\b",
        r"-----BEGIN [A-Z ]*PRIVATE KEY-----",
        r"\bxox[abprs]-[A-Za-z0-9-]{10,}",
        r"(?i)\b(api[_-]?key|token|password|passwd|secret)\b\s*[:=]\s*\S{8,}",
    ]
    .iter()
    .map(|p| Regex::new(p).unwrap())
    .collect()
});
static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[a-z0-9]+").unwrap());

fn words(t: &str) -> Vec<String> {
    WORD.find_iter(&t.to_lowercase()).map(|m| m.as_str().to_string()).collect()
}

fn secret_texts() -> Vec<String> {
    let mut out = vec![];
    for m in mind_store::memories(true) {
        if m["secret"].as_bool().unwrap_or(false) {
            if let Some(t) = m["text"].as_str().filter(|t| !t.is_empty()) {
                out.push(t.to_string());
            }
        }
    }
    for k in mind_store::knowledge(true) {
        if k["secret"].as_bool().unwrap_or(false) {
            if let Some(t) = k["content"].as_str().filter(|t| !t.is_empty()) {
                out.push(t.to_string());
            }
        }
    }
    out
}

/// The message with any secret redacted, or Err(why) when it can't be made safe.
pub fn check(text: &str) -> Result<String, String> {
    check_with(text, &keystore::all_values(&[]), &secret_texts())
}

pub fn check_with(text: &str, keys: &[String], secrets: &[String]) -> Result<String, String> {
    let mut out = text.to_string();
    for v in keys {
        if v.len() >= 6 && out.contains(v.as_str()) {
            out = out.replace(v.as_str(), REDACTED);
        }
    }
    for rx in KEY_PATTERNS.iter() {
        out = rx.replace_all(&out, REDACTED).into_owned();
    }
    let w = words(&out);
    let joined = w.join(" ");
    let grams: HashSet<String> = if w.len() >= RUN_WORDS { (0..=w.len() - RUN_WORDS).map(|i| w[i..i + RUN_WORDS].join(" ")).collect() } else { HashSet::new() };
    let low = out.to_lowercase();
    for secret in secrets {
        let st = secret.trim();
        if !st.is_empty() && low.contains(&st.to_lowercase()) {
            return Err("it repeats something you marked secret".into());
        }
        let sw = words(secret);
        if sw.len() >= RUN_WORDS && (0..=sw.len() - RUN_WORDS).any(|i| grams.contains(&sw[i..i + RUN_WORDS].join(" "))) {
            return Err("it repeats part of something you marked secret".into());
        }
        if !sw.is_empty() && sw.len() < RUN_WORDS && sw.join(" ").len() >= 4 && joined.contains(&sw.join(" ")) {
            return Err("it repeats something you marked secret".into());
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn redacts_and_blocks() {
        let keys = vec!["supersecretvalue123".to_string()];
        assert_eq!(check_with("my key is supersecretvalue123", &keys, &[]).unwrap(), "my key is [redacted]");
        assert!(check_with("here nvapi-abcdefghijklmnopqrstuvwxyz", &[], &[]).unwrap().contains(REDACTED));
        let secrets = vec!["the vault code is behind the blue painting in the hall".to_string()];
        assert!(check_with("well, behind the blue painting in the hall, ha", &[], &secrets).is_err());
        assert!(check_with("nice weather today", &[], &secrets).is_ok());
    }
}
