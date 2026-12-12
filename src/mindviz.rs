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
use crate::{embeddings, events, local_server, mind_store, persona, settings, strata, sys};
use regex::Regex;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex};

const IMPORTANT_R: f64 = 0.12;
const EDGE_R: f64 = 2.9;
const LINKS_PER_MEMORY: usize = 4;
const LINK_MIN_SIM: f64 = 0.2;
const GROUP_MIN_SIM: f64 = 0.32;
const SELF_BOND: f64 = 0.4;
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
    pos: Vec<[f64; 3]>,
    links: Vec<(usize, usize, f64)>,
    groups: Vec<Value>,
    member: Vec<i64>,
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

/// The similarity matrix: cosine between embedded texts when an embedding host is up, TF-IDF word overlap
/// otherwise (same floor-then-improve shape as recall()). Either way the result feeds links(), groups() and the
/// layout, so the sphere stays a sphere -- only which memories sit near which changes. Embedded vectors come from
/// the same cache recall() uses (embeddings::embed_entries), so a memory is embedded once for both.
fn similarity(texts: &[String], bonded: &[usize]) -> Vec<Vec<f64>> {
    let n = texts.len();
    let s = match embedded_similarity(texts) {
        Some(s) => s,
        None => {
            let vecs = tfidf(texts);
            let mut s = vec![vec![0.0; n]; n];
            for i in 0..n {
                for j in i + 1..n {
                    let (small, big) = if vecs[i].len() < vecs[j].len() { (&vecs[i], &vecs[j]) } else { (&vecs[j], &vecs[i]) };
                    let v: f64 = small.iter().map(|(k, x)| x * big.get(k).unwrap_or(&0.0)).sum();
                    s[i][j] = v;
                    s[j][i] = v;
                }
            }
            s
        }
    };
    let mut s = s;
    for &a in bonded {
        for &b in bonded {
            if a != b {
                s[a][b] = s[a][b].max(SELF_BOND);
            }
        }
    }
    s
}

/// Cosine similarity between embedded texts via the shared vector cache, or None when embeddings are off or no
/// host answers -- then similarity() falls back to TF-IDF. One embed call for the whole matrix.
fn embedded_similarity(texts: &[String]) -> Option<Vec<Vec<f64>>> {
    let cfg = crate::settings::load().get("embedding").cloned().unwrap_or(json!({}));
    if !cfg.get("enabled").and_then(Value::as_bool).unwrap_or(false) || texts.is_empty() {
        return None;
    }
    let entries: HashMap<String, String> = texts.iter().enumerate()
        .map(|(i, t)| (i.to_string(), t.clone()))
        .collect();
    let cache = embeddings::embed_entries(&cfg, &entries);
    let mut vecs: Vec<Vec<f32>> = Vec::with_capacity(texts.len());
    for i in 0..texts.len() {
        let v = cache.get(&embeddings::content_hash(&texts[i]))?;
        vecs.push(v.clone());
    }
    let mut s = vec![vec![0.0; texts.len()]; texts.len()];
    for i in 0..texts.len() {
        for j in i + 1..texts.len() {
            let mut dot = 0.0f64; let mut na = 0.0f64; let mut nb = 0.0f64;
            for (x, y) in vecs[i].iter().zip(vecs[j].iter()) {
                dot += (*x * *y) as f64; na += (*x * *x) as f64; nb += (*y * *y) as f64;
            }
            let v = if na <= 0.0 || nb <= 0.0 { 0.0 } else { dot / (na.sqrt() * nb.sqrt()) };
            s[i][j] = v;
            s[j][i] = v;
        }
    }
    Some(s)
}

fn links(s: &[Vec<f64>]) -> Vec<(usize, usize, f64)> {
    let n = s.len();
    let mut out = vec![];
    let mut seen = HashSet::new();
    for i in 0..n {
        let mut order: Vec<usize> = (0..n).collect();
        order.sort_by(|a, b| s[i][*b].partial_cmp(&s[i][*a]).unwrap_or(std::cmp::Ordering::Equal));
        for &j in order.iter().take(LINKS_PER_MEMORY) {
            if j == i || s[i][j] < LINK_MIN_SIM {
                continue;
            }
            let key = (i.min(j), i.max(j));
            if seen.insert(key) {
                out.push((key.0, key.1, sys::round3(s[i][j])));
            }
        }
    }
    out
}

/// A small seeded random source (the layout is the same every time for the same memories).
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64
    }
    fn gauss(&mut self) -> f64 {
        let (u, v) = (self.next().max(1e-12), self.next());
        (-2.0 * u.ln()).sqrt() * (std::f64::consts::TAU * v).cos()
    }
}

fn layout(ids: &[String], imp: &[f64], links: &[(usize, usize, f64)]) -> Vec<[f64; 3]> {
    let n = ids.len();
    let seed = u64::from_str_radix(&sha(&ids.join("|"))[..12], 16).unwrap_or(1);
    let mut rng = Rng(seed);
    let imp: Vec<f64> = imp.iter().map(|x| x.clamp(0.0, 1.0)).collect();
    let target: Vec<f64> = imp.iter().map(|x| IMPORTANT_R + (EDGE_R - IMPORTANT_R) * (1.0 - x)).collect();
    let mut p: Vec<[f64; 3]> = (0..n)
        .map(|i| {
            let v = [rng.gauss(), rng.gauss(), rng.gauss()];
            let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt() + 1e-9;
            [v[0] / l * target[i], v[1] / l * target[i], v[2] / l * target[i]]
        })
        .collect();
    let steps = if n < 400 { 420 } else { 160 };
    for step in 0..steps {
        let cool = 1.0 - step as f64 / steps as f64;
        let mut f = vec![[0.0f64; 3]; n];
        for i in 0..n {
            for j in i + 1..n {
                let d = [p[i][0] - p[j][0], p[i][1] - p[j][1], p[i][2] - p[j][2]];
                let dist = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt() + 0.05;
                let k = 0.012 / (dist * dist * dist);
                for a in 0..3 {
                    f[i][a] += d[a] * k;
                    f[j][a] -= d[a] * k;
                }
            }
        }
        for &(a, b, w) in links {
            let v = [p[b][0] - p[a][0], p[b][1] - p[a][1], p[b][2] - p[a][2]];
            let dist = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt() + 1e-6;
            let k = (1.0 - (0.22 + 0.3 * (1.0 - w)) / dist) * (0.35 * w + 0.05);
            for x in 0..3 {
                f[a][x] += v[x] * k;
                f[b][x] -= v[x] * k;
            }
        }
        for i in 0..n {
            let r = (p[i][0] * p[i][0] + p[i][1] * p[i][1] + p[i][2] * p[i][2]).sqrt() + 1e-6;
            let g = (target[i] - r) * (0.9 + 2.0 * imp[i] * imp[i]);
            for x in 0..3 {
                f[i][x] += p[i][x] / r * g;
            }
            let sl = (f[i][0] * f[i][0] + f[i][1] * f[i][1] + f[i][2] * f[i][2]).sqrt();
            let scale = 1.0 / (sl / (0.08 * cool + 0.01)).max(1.0);
            for x in 0..3 {
                p[i][x] += f[i][x] * scale;
            }
        }
    }
    p.into_iter().map(|v| [sys::round3(v[0]), sys::round3(v[1]), sys::round3(v[2])]).collect()
}

fn groups(s: &[Vec<f64>], links: &[(usize, usize, f64)], bonded: &HashSet<usize>) -> (Vec<Value>, Vec<i64>, Vec<Vec<usize>>) {
    let n = s.len();
    let mut parent: Vec<usize> = (0..n).collect();
    fn find(p: &mut [usize], mut x: usize) -> usize {
        while p[x] != x {
            p[x] = p[p[x]];
            x = p[x];
        }
        x
    }
    for &(i, j, sim) in links {
        if sim >= GROUP_MIN_SIM {
            let (a, b) = (find(&mut parent, i), find(&mut parent, j));
            parent[a] = b;
        }
    }
    let mut comps: HashMap<usize, Vec<usize>> = HashMap::new();
    for i in 0..n {
        let r = find(&mut parent, i);
        comps.entry(r).or_default().push(i);
    }
    let mut list: Vec<Vec<usize>> = comps.into_values().collect();
    list.sort_by(|a, b| b.len().cmp(&a.len()).then(a[0].cmp(&b[0])));
    let mut out = vec![];
    let mut member = vec![-1i64; n];
    let mut members_of = vec![];
    for members in list {
        if members.len() < 3 {
            continue;
        }
        let centre = *members
            .iter()
            .max_by(|a, b| {
                let sa: f64 = members.iter().map(|k| s[**a][*k]).sum();
                let sb: f64 = members.iter().map(|k| s[**b][*k]).sum();
                sa.partial_cmp(&sb).unwrap_or(std::cmp::Ordering::Equal)
            })
            .unwrap();
        for &m in &members {
            member[m] = out.len() as i64;
        }
        let mut g = json!({"centre": centre, "count": members.len()});
        if members.iter().filter(|m| bonded.contains(m)).count() * 2 > members.len() {
            g["name"] = json!("Self");
        }
        out.push(g);
        members_of.push(members);
    }
    (out, member, members_of)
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
    let pname = match kind {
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
    if cache.as_ref().map(|c| c.rev != rev).unwrap_or(true) {
        let bonded: Vec<usize> = raw.iter().enumerate().filter(|(_, r)| r.about_self).map(|(i, _)| i).collect();
        let c = if raw.is_empty() {
            Cache { rev: rev.clone(), pos: vec![], links: vec![], groups: vec![], member: vec![] }
        } else {
            let texts: Vec<String> = raw.iter().map(|r| r.text.clone()).collect();
            let sim = similarity(&texts, &bonded);
            let lk = links(&sim);
            let ids: Vec<String> = raw.iter().map(|r| r.node["id"].as_str().unwrap_or("").to_string()).collect();
            let pos = layout(&ids, &imps, &lk);
            let (mut gs, member, members_of) = groups(&sim, &lk, &bonded.iter().copied().collect());
            for (g, members) in gs.iter_mut().zip(&members_of) {
                if g.get("name").is_none() {
                    g["name"] = json!(name_group(&raw, members));
                }
            }
            Cache { rev: rev.clone(), pos, links: lk, groups: gs, member }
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
        "links": c.links.iter().map(|(a, b, w)| json!([a, b, w])).collect::<Vec<_>>(),
        "groups": c.groups,
        "processes": PROCESSES.iter().map(|(k, f, r)| json!({"id": format!("proc:{k}"), "key": k, "file": f, "role": r})).collect::<Vec<_>>(),
        "process_links": PROCESS_LINKS.iter().map(|(a, b)| json!([format!("proc:{a}"), format!("proc:{b}")])).collect::<Vec<_>>(),
        "services": svc,
        "traits": tr,
    })
}

pub fn graph() -> Value {
    json!({"activity": {}})
}
