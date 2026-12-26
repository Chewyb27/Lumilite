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
const EMBED_BATCH: usize = 12;
const EMBED_CHARS: usize = 1500;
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
    // A dozen texts a request, each cut short: one request for a whole mind outlasted every timeout and never
    // finished, so the host looked down. Any batch failing fails the call.
    let mut out = Vec::with_capacity(texts.len());
    for chunk in texts.chunks(EMBED_BATCH) {
        let cut: Vec<String> = chunk.iter().map(|t| t.chars().take(EMBED_CHARS).collect()).collect();
        out.extend(embed_batch(cfg, &cut)?);
    }
    Some(out)
}

fn embed_batch(cfg: &Value, texts: &[String]) -> Option<Vec<Vec<f32>>> {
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

/// Add vectors to the cache, in memory and on disk. (It used to write the file only, so the in-memory copy stayed
/// stale and everything was embedded again on the next call.)
fn cache_insert(items: Vec<(String, Vec<f32>)>) {
    let path = cache_path();
    let mut guard = CACHE.lock().unwrap();
    let fresh = !matches!(guard.as_ref(), Some((p, _)) if *p == path);
    if fresh {
        let map: CacheMap = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        *guard = Some((path.clone(), map));
    }
    if let Some((p, map)) = guard.as_mut() {
        for (k, v) in items {
            map.insert(k, v.iter().map(|x| (x * 1e5).round() / 1e5).collect());
        }
        let _ = crate::paths::write_atomic(p, &serde_json::to_string(&*map).unwrap_or_else(|_| "{}".into()));
    }
}

/// The vector of each text if it is already in the cache. Never touches the network, so a screen can ask on every
/// refresh.
pub fn cached(texts: &[String]) -> Vec<Option<Vec<f32>>> {
    let c = cache();
    texts.iter().map(|t| c.get(&content_hash(t)).cloned()).collect()
}

static WARMING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Embed what is missing in the background, a few dozen at a time, saving as it goes, so a first run on a big mind
/// finishes on its own while the map is drawn from what it has. One warm-up at a time.
pub fn warm_async(cfg: &Value, texts: Vec<String>) {
    use std::sync::atomic::Ordering;
    let have = cache();
    let todo: Vec<String> = texts.into_iter().filter(|t| !have.contains_key(&content_hash(t))).collect();
    drop(have);
    if todo.is_empty() || WARMING.swap(true, Ordering::SeqCst) {
        return;
    }
    let cfg = cfg.clone();
    std::thread::spawn(move || {
        for chunk in todo.chunks(60) {
            match embed(&cfg, chunk) {
                Some(vs) => cache_insert(chunk.iter().map(|t| content_hash(t)).zip(vs).collect()),
                None => break,
            }
        }
        WARMING.store(false, Ordering::SeqCst);
    });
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
            cache_insert(todo.iter().map(|(_, t)| content_hash(t)).zip(vectors).collect());
            return cache();
        }
    }
    cached
}

pub fn cosine(a: &[f32], b: &[f32]) -> f32 {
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