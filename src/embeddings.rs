//! Embedding-based recall for the mind stores -- the semantic layer measured in the
//! Lumi repo's retrieval bench (tests/retrieval_bench/, 2026-12-12: keyword recall
//! 18/26 -> 25/26 with vectors). Embeddings turn each memory/KB entry/journal day
//! into a vector once; a query is embedded the same way and ranked by cosine.
//!
//! Hosts follow the same failover shape as the Lumi server's own embeddings module
//! (server/process/embeddings.py): a list of OpenAI-compatible /v1/embeddings
//! endpoints, first healthy one wins, a host that fails mid-request is marked down
//! briefly and the next takes over. Defaults are the local llama-server hosts the
//! Lumi server uses (Pi -> laptop -> PC); the embedding model must already be one
//! of those servers serves (e.g. qwen3-embedding:0.6b).
//!
//! With no host up (or embeddings disabled in settings), recall() keeps its word-
//! overlap scoring -- this module never removes a search path, it adds a better one
//! in front. Vector entries are cached by content hash under <data>/mind/embeddings.json,
//! so a new entry pays one embed and everything already seen pays nothing.

use crate::net;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

const HEALTH_TTL: Duration = Duration::from_secs(15);
const DEFAULT_MODEL: &str = "qwen3-embedding:0.6b";

static STATUS: LazyLock<Mutex<HashMap<String, (bool, Instant)>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
static HEALTHY: LazyLock<Mutex<Option<(String, Instant)>>> = LazyLock::new(|| Mutex::new(None));

type CacheMap = HashMap<String, Vec<f32>>;
static CACHE: LazyLock<Mutex<Option<(PathBuf, CacheMap)>>> = LazyLock::new(|| Mutex::new(None));

fn cache_path() -> PathBuf {
    crate::paths::mind_dir().join("embeddings.json")
}

fn hosts(cfg: &Value) -> Vec<(String, String)> {
    let list = cfg.get("hosts").and_then(Value::as_array);
    match list {
        Some(arr) if !arr.is_empty() => arr.iter().filter_map(|h| {
            let name = h.get("name").and_then(Value::as_str).unwrap_or("host").to_string();
            let url = h.get("url").and_then(Value::as_str)?;
            Some((name, url.to_string()))
        }).collect(),
        _ => vec![
            ("pi".into(), "http://172.20.0.1:8094".into()),
            ("laptop".into(), "http://100.83.160.64:8092".into()),
            ("pc".into(), "http://100.67.223.59:8092".into()),
        ],
    }
}

fn model(cfg: &Value) -> String {
    cfg.get("model").and_then(Value::as_str).unwrap_or(DEFAULT_MODEL).to_string()
}

fn healthy(url: &str) -> bool {
    let now = Instant::now();
    if let Some((ok, at)) = STATUS.lock().unwrap().get(url) {
        if now.duration_since(*at) <= HEALTH_TTL {
            return *ok;
        }
    }
    let ok = net::get(net::Profile::Probe, &format!("{}/health", url), &[])
        .map(|mut r| net::status(&mut r) == 200)
        .unwrap_or(false);
    STATUS.lock().unwrap().insert(url.to_string(), (ok, now));
    ok
}

fn mark_down(url: &str) {
    STATUS.lock().unwrap().insert(url.to_string(), (false, Instant::now()));
}

/// The first host that answers /health, cached briefly so recall() doesn't wait on
/// a health check every turn. Returns (url, model) or None when no host is up.
pub fn resolve(cfg: &Value) -> Option<(String, String)> {
    if !cfg.get("enabled").and_then(Value::as_bool).unwrap_or(true) {
        return None;
    }
    if let Some((url, at)) = HEALTHY.lock().unwrap().clone() {
        if at.elapsed() < HEALTH_TTL && healthy(&url) {
            return Some((url, model(cfg)));
        }
    }
    for (_, url) in hosts(cfg) {
        if healthy(&url) {
            *HEALTHY.lock().unwrap() = Some((url.clone(), Instant::now()));
            return Some((url, model(cfg)));
        }
    }
    None
}

/// Embed texts on the first healthy host. Returns vectors or None (no host / failure).
pub fn embed(cfg: &Value, texts: &[String]) -> Option<Vec<Vec<f32>>> {
    if texts.is_empty() {
        return Some(vec![]);
    }
    let (url, model_name) = resolve(cfg)?;
    let body = json!({"model": model_name, "input": texts});
    let resp = net::post_json(net::Profile::Normal, &format!("{}/v1/embeddings", url), &[], &body);
    let mut r = match resp {
        Ok(r) => r,
        Err(_) => { mark_down(&url); return None; }
    };
    if net::status(&mut r) != 200 {
        mark_down(&url);
        return None;
    }
    let v = match net::json(&mut r) {
        Some(v) => v,
        None => { mark_down(&url); return None; }
    };
    let data = match v.get("data").and_then(Value::as_array) {
        Some(d) => d,
        None => { mark_down(&url); return None; }
    };
    let mut out = Vec::with_capacity(texts.len());
    for item in data {
        let emb = match item.get("embedding").and_then(Value::as_array) {
            Some(e) => e,
            None => { mark_down(&url); return None; }
        };
        let vec: Vec<f32> = emb.iter().filter_map(|x| x.as_f64().map(|f| f as f32)).collect();
        if vec.is_empty() { mark_down(&url); return None; }
        out.push(vec);
    }
    if out.len() != texts.len() { mark_down(&url); return None; }
    Some(out)
}

pub fn content_hash(text: &str) -> String {
    let d = sha1_smol::Sha1::from(text).digest();
    d.to_string()
}

fn cache() -> CacheMap {
    let path = cache_path();
    let mut guard = CACHE.lock().unwrap();
    if let Some((p, map)) = guard.as_ref() {
        if *p == path {
            return map.clone();
        }
    }
    let map: CacheMap = std::fs::read_to_string(&path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    *guard = Some((path, map.clone()));
    map
}

fn cache_put(entries: &CacheMap) {
    let mut guard = CACHE.lock().unwrap();
    if let Some((path, _)) = guard.as_mut() {
        let _ = crate::paths::write_atomic(path, &serde_json::to_string(entries).unwrap_or_else(|_| "{}".into()));
    }
}

/// Ensure every (key, text) has a vector; returns the vectors that could be embedded.
/// Entries missing from the result simply have no vector -- callers skip them.
pub fn embed_entries(cfg: &Value, entries: &HashMap<String, String>) -> CacheMap {
    let cached = cache();
    let todo: Vec<(String, String)> = entries.iter()
        .filter(|(_, t)| !cached.contains_key(&content_hash(t)))
        .map(|(k, t)| (k.clone(), t.clone()))
        .collect();
    if !todo.is_empty() {
        let texts: Vec<String> = todo.iter().map(|(_, t)| t.clone()).collect();
        if let Some(vectors) = embed(cfg, &texts) {
            let mut map = cached.clone();
            for ((_key, text), vec) in todo.iter().zip(vectors) {
                map.insert(content_hash(text), vec);
            }
            cache_put(&map);
            return map;
        }
    }
    cached
}

fn cosine(a: &[f32], b: &[f32]) -> f32 {
    let mut dot = 0.0f32; let mut na = 0.0f32; let mut nb = 0.0f32;
    for (x, y) in a.iter().zip(b) {
        dot += x * y; na += x * x; nb += y * y;
    }
    if na <= 0.0 || nb <= 0.0 { 0.0 } else { dot / (na.sqrt() * nb.sqrt()) }
}

/// Rank `entries` by cosine similarity to the query. Returns the top-k keys
/// best-first, or None when embeddings are unavailable.
pub fn rank(cfg: &Value, query: &str, entries: &HashMap<String, String>, k: usize) -> Option<Vec<String>> {
    if query.trim().is_empty() || entries.is_empty() {
        return None;
    }
    let vectors = embed_entries(cfg, entries);
    if vectors.is_empty() {
        return None;
    }
    let qvec = embed(cfg, &[query.to_string()])?.pop()?;
    let mut scored: Vec<(f32, String)> = vectors.iter()
        .filter_map(|(key, vec)| Some((cosine(&qvec, vec), key.clone())))
        .collect();
    scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    Some(scored.into_iter().take(k).map(|(_, key)| key).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cosine_identical_and_opposite() {
        let v = vec![1.0, 2.0, 3.0];
        assert!((cosine(&v, &v) - 1.0).abs() < 1e-5);
        assert!((cosine(&v, &[-1.0, -2.0, -3.0]) + 1.0).abs() < 1e-5);
        assert_eq!(cosine(&[], &[1.0]), 0.0);
    }

    #[test]
    fn hosts_default_when_unset() {
        let cfg = json!({});
        let h = hosts(&cfg);
        assert_eq!(h.len(), 3);
        assert_eq!(h[0].0, "pi");
    }

    #[test]
    fn hosts_from_config() {
        let cfg = json!({"hosts": [{"name": "a", "url": "http://x:1"}]});
        let h = hosts(&cfg);
        assert_eq!(h.len(), 1);
        assert_eq!(h[0].1, "http://x:1");
    }

    #[test]
    fn model_default_when_unset() {
        assert_eq!(model(&json!({})), DEFAULT_MODEL);
        assert_eq!(model(&json!({"model": "m"})), "m");
    }

    #[test]
    fn rank_none_on_empty_query() {
        let mut entries = HashMap::new();
        entries.insert("a".to_string(), "toyota".to_string());
        assert!(rank(&json!({"enabled": false}), "", &entries, 3).is_none());
    }
}