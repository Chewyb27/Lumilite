//! Data for the mind map: the same shapes Lumi's mind_viz serves, so the vendored renderer draws the companion's mind
//! exactly as it draws Lumi's.
//!
//!   GET /api/mind/nodes   every memory as a star: {rev, nodes, links, groups, processes, process_links, services, traits}
//!   GET /api/mind/graph   what is happening now (cheap; polled every 5 s)
//!
//! Where a star sits is the meaning map: every memory's text becomes a TF-IDF vector, each links to the few it is
//! most like, a small 3D force layout turns the links into positions, and the distance from the core is how
//! important it is. Tightly linked groups become named constellations (named by the words they share).

use crate::settings::s;
use crate::{embeddings, events, local_server, mind_layout, mind_store, persona, settings, strata, sys};
use regex::Regex;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex};

const CORE_SPHERE_MAX: usize = 26;
const RECALL_WEIGHT: f64 = 0.3;

const PROCESSES: &[(&str, &str, &str)] = &[
    ("server", "src/server.rs", "the local API: the window, chat, settings"),
    ("agent", "src/agent.rs", "a turn: recall, think, use tools, reply"),
    ("llm", "src/llm.rs", "the model client (NIM, OpenAI-compatible, Ollama, LM Studio, llama.cpp)"),
    ("persona", "src/persona.rs", "who the companion is: prompt, private thoughts, personality sheet"),
    ("mind_store", "src/mind_store.rs", "memories, knowledge, journal, thoughts"),
    ("tools", "src/tools.rs", "coding tools, locked to the workspace"),
    ("approvals", "src/approvals.rs", "the user's say over every tool call"),
    ("gitdrv", "src/gitdrv.rs", "git, within the freedom level"),
    ("hermes", "src/hermes.rs", "the bridge to Hermes, when it is the engine"),
    ("tts", "src/tts.rs", "the voice"),
    ("discord_bot", "src/discord.rs", "Discord, and other people's companions"),
    ("guard", "src/guard.rs", "keeps secrets out of anything sent out"),
    ("events", "src/events.rs", "this map's live event feed"),
];
const PROCESS_LINKS: &[(&str, &str)] = &[
    ("server", "agent"), ("agent", "llm"), ("agent", "persona"), ("agent", "mind_store"), ("agent", "tools"), ("agent", "hermes"),
    ("tools", "approvals"), ("tools", "gitdrv"), ("tools", "mind_store"), ("persona", "mind_store"), ("hermes", "approvals"),
    ("hermes", "persona"), ("server", "tts"), ("server", "discord_bot"), ("discord_bot", "guard"), ("discord_bot", "persona"),
    ("discord_bot", "llm"), ("mind_store", "events"), ("server", "events"),
];

static WORDS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[a-z][a-z'&\-]{2,}").unwrap());
static SELF_TITLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^(i\b|i'm\b|i've\b|my\b|me\b|how i\b|how my\b|what i\b|where i\b|who i\b|why i\b)").unwrap());
static EXTRA_STOP: &[&str] = &["user", "they", "them", "its", "also", "just", "like", "one", "file", "code"];

struct Cache {
    rev: String,
    basis: &'static str,
    pos: Vec<[f64; 3]>,
    links: Vec<(usize, usize, f64, u8)>,
    groups: Vec<Value>,
    member: Vec<i64>,
    also: HashMap<usize, Vec<usize>>,
    state: mind_layout::State,
}
static CACHE: LazyLock<Mutex<Option<Cache>>> = LazyLock::new(|| Mutex::new(None));

fn words(t: &str) -> Vec<String> {
    WORDS
        .find_iter(&t.to_lowercase())
        .map(|m| m.as_str().to_string())
        .filter(|w| !mind_store::STOP.contains(w.as_str()) && !EXTRA_STOP.contains(&w.as_str()))
        .collect()
}

fn sha(s: &str) -> String {
    sha1_smol::Sha1::from(s).digest().to_string()
}

fn recency(t: Option<f64>, now: f64) -> f64 {
    match t {
        None => 0.4,
        Some(t) => sys::round3(0.5f64.powf((now - t).max(0.0) / 86400.0 / 30.0)),
    }
}

struct Raw {
    node: Value,
    text: String,
    about_self: bool,
    pinned: bool,
}

fn cut(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

fn collect() -> Vec<Raw> {
    let now = sys::now();
    let mut out = vec![];
    for m in mind_store::memories(false) {
        let secret = m["secret"].as_bool().unwrap_or(false);
        let label = if secret { "(a secret)".to_string() } else { m["text"].as_str().unwrap_or("").to_string() };
        out.push(Raw {
            node: json!({"id": format!("mem:{}", m["id"].as_str().unwrap_or("")), "store": "memory", "label": cut(&label, 80), "detail": cut(&label, 320), "t": m["t"], "strength": 1.0}),
            about_self: SELF_TITLE.is_match(&label),
            text: label,
            pinned: m["pinned"].as_bool().unwrap_or(false),
        });
    }
    for k in mind_store::knowledge(false) {
        let body = if k["secret"].as_bool().unwrap_or(false) { "(secret)".to_string() } else { k["content"].as_str().unwrap_or("").to_string() };
        let title = k["title"].as_str().unwrap_or("").to_string();
        out.push(Raw {
            node: json!({"id": format!("kb:{}", k["id"].as_str().unwrap_or("")), "store": "kb", "label": cut(&title, 80), "detail": cut(&body, 320), "t": k["t"], "strength": recency(k["t"].as_f64(), now)}),
            about_self: SELF_TITLE.is_match(&title),
            text: format!("{title} {}", cut(&body, 800)),
            pinned: false,
        });
    }
    let journal = mind_store::journal();
    for d in &journal[journal.len().saturating_sub(60)..] {
        let date = d["date"].as_str().unwrap_or("");
        let t = chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").ok().and_then(|nd| nd.and_hms_opt(0, 0, 0)).map(|dt| dt.and_utc().timestamp() as f64);
        let text = d["text"].as_str().unwrap_or("").to_string();
        out.push(Raw {
            node: json!({"id": format!("journal:{date}"), "store": "journal", "label": date, "detail": cut(&text, 320), "t": t, "strength": recency(t, now)}),
            text,
            about_self: false,
            pinned: false,
        });
    }
    let thoughts = mind_store::thoughts();
    for th in &thoughts[thoughts.len().saturating_sub(80)..] {
        let text = th["text"].as_str().unwrap_or("").to_string();
        out.push(Raw {
            node: json!({"id": format!("thought:{}", th["id"].as_str().unwrap_or("")), "store": "thought", "label": cut(&text, 80), "detail": text, "t": th["t"], "strength": recency(th["t"].as_f64(), now)}),
            text,
            about_self: false,
            pinned: false,
        });
    }
    out
}

fn importance(r: &Raw, recalls: &HashMap<String, (u64, f64)>) -> f64 {
    let store = r.node["store"].as_str().unwrap_or("");
    let kind = if r.about_self && store != "memory" { "self" } else { store };
    let (base, fresh) = match kind {
        "memory" => (0.9, 0.0),
        "self" => (0.8, 0.05),
        "thought" => (0.3, 0.25),
        "journal" => (0.25, 0.25),
        "kb" => (0.3, 0.2),
        _ => (0.2, 0.2),
    };
    let mut score = base + fresh * r.node["strength"].as_f64().unwrap_or(0.4);
    if store == "memory" && r.pinned {
        score = 1.0;
    }
    let times = recalls.get(r.node["id"].as_str().unwrap_or("")).map(|x| x.0).unwrap_or(0) as f64;
    score += RECALL_WEIGHT * (times.ln_1p() / 20f64.ln_1p()).min(1.0);
    sys::round3(score.min(1.0))
}

fn tfidf(texts: &[String]) -> Vec<HashMap<usize, f64>> {
    let docs: Vec<Vec<String>> = texts.iter().map(|t| words(t)).collect();
    let n = docs.len();
    let mut df: HashMap<&str, usize> = HashMap::new();
    for d in &docs {
        for w in d.iter().map(String::as_str).collect::<HashSet<_>>() {
            *df.entry(w).or_insert(0) += 1;
        }
    }
    let maxdf = 2.max((0.6 * n as f64) as usize);
    let mut vocab: Vec<&str> = df.iter().filter(|(_, c)| **c >= 2 && **c <= maxdf).map(|(w, _)| *w).collect();
    vocab.sort();
    let idx: HashMap<&str, usize> = vocab.iter().enumerate().map(|(i, w)| (*w, i)).collect();
    let idf: Vec<f64> = vocab.iter().map(|w| ((1 + n) as f64 / (1 + df[w]) as f64).ln()).collect();
    docs.iter()
        .map(|d| {
            let mut counts: HashMap<usize, f64> = HashMap::new();
            for w in d {
                if let Some(i) = idx.get(w.as_str()) {
                    *counts.entry(*i).or_insert(0.0) += 1.0;
                }
            }
            let v: HashMap<usize, f64> = counts.into_iter().map(|(i, c)| (i, c.ln_1p() * idf[i])).collect();
            let norm = v.values().map(|x| x * x).sum::<f64>().sqrt() + 1e-9;
            v.into_iter().map(|(i, x)| (i, x / norm)).collect()
        })
        .collect()
}

/// One vector per memory for mind_layout::build. Embedded vectors when a host has produced them (read from the cache
/// only: the map never waits on a host, a background warm-up fills the cache and the next rebuild uses it), word
/// overlap (TF-IDF, feature-hashed to 128 dimensions) as the floor. Returns the vectors and which basis they are.
fn vectors(texts: &[String]) -> (Vec<Vec<f32>>, &'static str) {
    let cfg = settings::load().get("embedding").cloned().unwrap_or(json!({}));
    if cfg.get("enabled").and_then(Value::as_bool).unwrap_or(false) && !texts.is_empty() {
        let got = embeddings::cached(texts);
        let have = got.iter().filter(|v| v.is_some()).count();
        if have < texts.len() {
            embeddings::warm_async(&cfg, texts.to_vec());
        }
        // nearly all embedded: the few missing sit at the average, in the middle of whatever they join
        if have as f64 >= 0.97 * texts.len() as f64 && have > 0 {
            let dim = got.iter().flatten().next().map(|v| v.len()).unwrap_or(0);
            let mut mean = vec![0f32; dim];
            for v in got.iter().flatten().filter(|v| v.len() == dim) {
                for (m, x) in mean.iter_mut().zip(v) {
                    *m += x / have as f32;
                }
            }
            return (got.into_iter().map(|v| v.filter(|v| v.len() == dim).unwrap_or_else(|| mean.clone())).collect(), "emb");
        }
    }
    const DIM: usize = 128;
    let out = tfidf(texts)
        .into_iter()
        .map(|sparse| {
            let mut v = vec![0f32; DIM];
            for (w, x) in sparse {
                let h = (w as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ ((w as u64) >> 7);
                let slot = (h >> 8) as usize % DIM;
                v[slot] += if h & 1 == 0 { x as f32 } else { -(x as f32) };
            }
            v
        })
        .collect();
    (out, "tfidf")
}

fn name_group(raw: &[Raw], members: &[usize]) -> String {
    let mut counts: HashMap<String, usize> = HashMap::new();
    for &i in members {
        for w in words(&raw[i].text).into_iter().collect::<HashSet<_>>() {
            *counts.entry(w).or_insert(0) += 1;
        }
    }
    let mut common: Vec<(String, usize)> = counts.into_iter().filter(|(_, c)| *c >= 2).collect();
    common.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    if !common.is_empty() {
        return common.iter().take(2).map(|(w, _)| {
            let mut c = w.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        }).collect::<Vec<_>>().join(" & ");
    }
    let mut kinds: HashMap<&str, usize> = HashMap::new();
    for &i in members {
        *kinds.entry(raw[i].node["store"].as_str().unwrap_or("")).or_insert(0) += 1;
    }
    match kinds.into_iter().max_by_key(|x| x.1).map(|x| x.0) {
        Some("kb") => "Things known",
        Some("memory") => "Standing memories",
        Some("journal") => "Journal days",
        Some("thought") => "Thoughts",
        _ => "Related memories",
    }
    .into()
}

/// Short traits from the personality sheet, a fair share from each heading.
fn traits(limit: usize) -> Vec<Value> {
    let text = {
        let sh = persona::load_sheet();
        if sh.is_empty() { s(&settings::load(), &["personality_seed"]).to_string() } else { sh }
    };
    let mut sections: Vec<(String, Vec<String>)> = vec![];
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with(['-', '*', '•']) {
            let item = line.trim_start_matches(['-', '*', '•', ' ']).trim().trim_end_matches('.').to_string();
            if sections.is_empty() {
                sections.push(("Personality".into(), vec![]));
            }
            if item.chars().count() > 3 {
                sections.last_mut().unwrap().1.push(item);
            }
        } else if line.ends_with(':') && line.chars().count() < 42 {
            sections.push((line.trim_end_matches(':').trim().to_string(), vec![]));
        } else if let Some((head, body)) = line.split_once(':').filter(|(h, _)| h.chars().count() < 40) {
            sections.push((head.trim().to_string(), body.split(';').map(|x| x.trim().to_string()).filter(|x| x.chars().count() > 3).collect()));
        } else {
            if sections.is_empty() {
                sections.push(("Personality".into(), vec![]));
            }
            let sentences: Vec<String> = line.split_inclusive(['.', '!', '?']).map(|x| cut(x.trim().trim_end_matches('.'), 120)).filter(|x| x.chars().count() > 3).collect();
            sections.last_mut().unwrap().1.extend(sentences);
        }
    }
    let mut out = vec![];
    let mut k = 0;
    while out.len() < limit && sections.iter().any(|(_, items)| k < items.len()) {
        for (head, items) in &sections {
            if k < items.len() && out.len() < limit {
                let t = &items[k];
                let label = if t.chars().count() <= 70 { t.clone() } else { format!("{}…", cut(t, 69)) };
                out.push(json!({"id": format!("trait:{}", &sha(&format!("{head}{t}"))[..10]), "section": head, "label": label, "detail": t}));
            }
        }
        k += 1;
    }
    out
}

fn services() -> Vec<Value> {
    let st = settings::load();
    let kind = s(&st, &["provider", "kind"]);
    let where_ = if kind == "nim" || kind == "openai" { "cloud" } else { "PC" };
    // a server at any address that answers like Strata is Strata (another port, another device)
    let at_strata = !matches!(kind, "nim" | "ollama" | "lmstudio") && strata::is_strata_at(&crate::llm::from_settings(&st).base_url);
    let pname = match kind {
        _ if at_strata => "Strata",
        "nim" => "NVIDIA NIM",
        "openai" => "OpenAI-compatible",
        "ollama" => "Ollama",
        "llamacpp" => "llama.cpp",
        "local" => match local_server::status()["state"].as_str() {
            // the model runs on this PC: name the engine actually serving it
            _ if strata::engaged() => "Strata",
            Some("ready") => "this PC",
            _ => "llama.cpp",   // stopped or starting: llama-server is the engine of record
        },
        "lmstudio" => "LM Studio",
        k => k,
    };
    let model = s(&st, &["provider", "model"]);
    let mut out: Vec<(String, &str, &str, &str, String)> =
        vec![(pname.into(), "Thinking models", where_, "llm", format!("the model: {}", if model.is_empty() { "(not set)" } else { model }))];
    match s(&st, &["voice", "engine"]) {
        "chatterbox" => out.push(("Chatterbox".into(), "Voice", "PC", "tts", "the local voice (Chatterbox, MIT)".into())),
        "zonos3" => out.push(("ZONOS3".into(), "Voice", "PC", "tts", "the local voice, copied from a clip (ZONOS3-Mini, MIT / Apache-2.0)".into())),
        "fish" => out.push(("Fish Audio".into(), "Voice", "cloud", "tts", "the voice, from Fish Audio".into())),
        _ => {}
    }
    if s(&st, &["engine"]) == "hermes" {
        out.push(("Hermes".into(), "Agent", "PC", "hermes", "Hermes Agent, doing the work".into()));
    }
    out.push(("Discord".into(), "Media & social", "cloud", "discord_bot", "Discord, and other people's companions".into()));
    out.into_iter()
        .map(|(n, g, w, c, r)| json!({"id": format!("svc:{}", &sha(&n)[..8]), "name": n, "group": g, "where": w, "caller": format!("proc:{c}"), "role": r}))
        .collect()
}

pub fn nodes() -> Value {
    let raw = collect();
    let recalls = events::recall_counts();
    let imps: Vec<f64> = raw.iter().map(|r| importance(r, &recalls)).collect();
    let rev = sha(&raw.iter().zip(&imps).map(|(r, i)| format!("{}{}{}", r.node["id"].as_str().unwrap_or(""), r.node["label"].as_str().unwrap_or(""), (i * 10.0).round())).collect::<Vec<_>>().join("|"));
    let rev = rev[..12].to_string();
    let mut cache = CACHE.lock().unwrap();
    let texts: Vec<String> = raw.iter().map(|r| r.text.clone()).collect();
    // embedded vectors arrive in the background: when they do, the map is laid out again from them (the word-overlap
    // floor never replaces a map that already rests on embeddings)
    let stale_rev = cache.as_ref().map(|c| c.rev != rev).unwrap_or(true);
    let (vecs, basis) = if raw.is_empty() { (vec![], "tfidf") } else if stale_rev || cache.as_ref().map(|c| c.basis != "emb").unwrap_or(true) { vectors(&texts) } else { (vec![], "emb") };
    let upgrade = basis == "emb" && cache.as_ref().map(|c| c.basis != "emb").unwrap_or(false) && !vecs.is_empty();
    if stale_rev || upgrade {
        let bonded: Vec<usize> = raw.iter().enumerate().filter(|(_, r)| r.about_self).map(|(i, _)| i).collect();
        let c = if raw.is_empty() {
            Cache { rev: rev.clone(), basis: "tfidf", pos: vec![], links: vec![], groups: vec![], member: vec![], also: HashMap::new(), state: Default::default() }
        } else {
            let ids: Vec<String> = raw.iter().map(|r| r.node["id"].as_str().unwrap_or("").to_string()).collect();
            // a map on embeddings that loses them for a moment (host down) keeps what it has
            let keep_basis = basis == "tfidf" && cache.as_ref().map(|c| c.basis == "emb").unwrap_or(false);
            // word overlap -> embeddings is a new basis: lay out afresh; otherwise known memories keep their places
            let prev = if upgrade || keep_basis { None } else { cache.as_ref().map(|c| &c.state) };
            let lay = mind_layout::build(&vecs, &ids, &imps, &bonded, prev);
            let mut gs: Vec<Value> = lay.groups.iter().map(|g| json!({"centre": g.centre, "count": g.count})).collect();
            let mut members_of: Vec<Vec<usize>> = vec![vec![]; gs.len()];
            for (i, m) in lay.member.iter().enumerate() {
                if *m >= 0 {
                    members_of[*m as usize].push(i);
                }
            }
            for ((g, lg), members) in gs.iter_mut().zip(&lay.groups).zip(&members_of) {
                g["name"] = json!(if lg.bonded { "Self".to_string() } else { name_group(&raw, members) });
            }
            Cache { rev: rev.clone(), basis, pos: lay.pos, links: lay.links, groups: gs, member: lay.member, also: lay.also, state: lay.state }
        };
        *cache = Some(c);
    }
    let c = cache.as_ref().unwrap();
    let mut nodes: Vec<Value> = raw
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let mut n = r.node.clone();
            n["importance"] = json!(imps[i]);
            n["recalls"] = json!(recalls.get(n["id"].as_str().unwrap_or("")).map(|x| x.0).unwrap_or(0));
            n["pos"] = json!(c.pos.get(i).copied().unwrap_or([0.0, 0.0, 0.0]));
            n["grp"] = json!(c.member.get(i).copied().unwrap_or(-1));
            if let Some(a) = c.also.get(&i) {
                n["also"] = json!(a); // the other constellations it belongs to
            }
            n
        })
        .collect();
    let n_mem = raw.iter().filter(|r| r.node["store"] == "memory").count();
    let tr = traits(6.max(CORE_SPHERE_MAX.saturating_sub(n_mem)));
    let svc = services();
    let full_rev = sha(&format!(
        "{rev}|{}|{}",
        tr.iter().map(|t| t["id"].as_str().unwrap_or("")).collect::<Vec<_>>().join("|"),
        svc.iter().map(|x| x["name"].as_str().unwrap_or("")).collect::<Vec<_>>().join("|")
    ));
    if nodes.is_empty() {
        // the renderer only builds once there is a star: the core sphere of traits is enough of a mind to show
        nodes.push(json!({"id": "self:name", "store": "kb", "label": settings::display_name(&settings::load()),
                          "detail": "Nothing remembered yet -- this fills in as you work together.", "importance": 0.6, "pos": [0.0, 1.6, 0.0], "grp": -1, "recalls": 0}));
    }
    json!({
        "rev": &full_rev[..12],
        "nodes": nodes,
        "links": c.links.iter().map(|(a, b, w, t)| json!([a, b, w, t])).collect::<Vec<_>>(),
        "groups": c.groups,
        "processes": PROCESSES.iter().map(|(k, f, r)| json!({"id": format!("proc:{k}"), "key": k, "file": f, "role": r})).collect::<Vec<_>>(),
        "process_links": PROCESS_LINKS.iter().map(|(a, b)| json!([format!("proc:{a}"), format!("proc:{b}")])).collect::<Vec<_>>(),
        "services": svc,
        "traits": tr,
    })
}

// at most this many, this alike, this close to the best (Lumi's mind_viz.search)
const MEANING_MAX: usize = 30;
const MEANING_FLOOR: f32 = 0.42;
const MEANING_SPREAD: f32 = 0.16;

/// The mind map's search (static/mind_search.js): {"words": ids whose whole text has every word of the query, best
/// first, "meaning": ids that are about the same thing by the embeddings, best first, or null while those can't be
/// asked}. The ids are the stars' own (nodes).
pub fn search(query: &str) -> Value {
    let q = cut(&query.to_lowercase().split_whitespace().collect::<Vec<_>>().join(" "), 300);
    if q.is_empty() {
        return json!({"words": [], "meaning": []});
    }
    let raw = collect();
    // a note's star carries only the start of it (a secret one's stays out of the search)
    let notes: HashMap<String, String> = mind_store::knowledge(false)
        .iter()
        .filter(|k| !k["secret"].as_bool().unwrap_or(false))
        .map(|k| (format!("kb:{}", k["id"].as_str().unwrap_or("")), k["content"].as_str().unwrap_or("").to_string()))
        .collect();
    let terms: Vec<&str> = q.split(' ').collect();
    let mut hits: Vec<(usize, f64, String)> = vec![];
    for r in &raw {
        let id = r.node["id"].as_str().unwrap_or("");
        let label = r.node["label"].as_str().unwrap_or("").to_lowercase();
        let text = format!("{label} {} {}", r.text, notes.get(id).map(String::as_str).unwrap_or("")).to_lowercase();
        if terms.iter().all(|t| text.contains(t)) {
            let score = 4 * label.contains(&q) as usize + 2 * text.contains(&q) as usize + terms.iter().filter(|t| label.contains(**t)).count();
            hits.push((score, r.node["t"].as_f64().unwrap_or(0.0), id.to_string()));
        }
    }
    hits.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.total_cmp(&a.1)));
    json!({"words": hits.into_iter().map(|h| h.2).collect::<Vec<_>>(), "meaning": by_meaning(&q, &raw)})
}

/// The stars nearest the query, from the vectors the map already has cached. None: embeddings are off or no host is up.
fn by_meaning(q: &str, raw: &[Raw]) -> Option<Vec<String>> {
    let cfg = settings::load().get("embedding").cloned().unwrap_or(json!({}));
    if !cfg.get("enabled").and_then(Value::as_bool).unwrap_or(false) {
        return None;
    }
    let texts: Vec<String> = raw.iter().map(|r| r.text.clone()).collect();
    let vectors = embeddings::cached(&texts);
    if vectors.iter().all(Option::is_none) {
        return None;
    }
    let asked = embeddings::embed(&cfg, &[q.to_string()])?.pop()?;
    let mut scored: Vec<(f32, &str)> = raw
        .iter()
        .zip(&vectors)
        .filter_map(|(r, v)| Some((embeddings::cosine(&asked, v.as_ref()?), r.node["id"].as_str()?)))
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    let best = scored.first()?.0;
    Some(scored.iter().take(MEANING_MAX).filter(|(s, _)| *s >= MEANING_FLOOR && *s >= best - MEANING_SPREAD).map(|(_, i)| i.to_string()).collect())
}

pub fn graph() -> Value {
    json!({"activity": {}})
}
