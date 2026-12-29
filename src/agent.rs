//! One turn with your companion: the builtin engine, and the shared turn wrapper both engines run inside.
//!
//! A turn: the message arrives (hear) -> related memories are recalled (recall) -> the model answers, streaming,
//! with tools (stream / tool) -> the private thought is split off (thought) -> the reply is saved -> every few turns
//! a reflection pass updates the personality sheet and journal in the background.
//!
//! UI events (server-sent events to the chat):
//!   {"type": "phase", "phase": "reading"|"thinking"|"writing"|"replying", ...}   what the model is doing right now,
//!                                       for the chat's progress bubbles (model, context size, tool being written)
//!   {"type": "text", "text"}            reply text as it streams (thought already removed)
//!   {"type": "reasoning", "text"}       the model's own reasoning as it streams (shown as thinking, never spoken)
//!   {"type": "code", "phase": "open"|"live"|"done"|"read", "path", ...}   the file being read or changed, for the
//!                                       code panel: "live" carries what the model has written of it so far
//!   {"type": "thought", "text"}         the private thought for this reply
//!   {"type": "tool", "phase": "start", "id", "name", "summary"} / {"phase": "end", "id", "name", "ok", "output", "ms"}
//!   {"type": "approval", ...request}    an approval card (answered via POST /api/approvals/<id>)
//!   {"type": "done", "reply", "stats"} / {"type": "error", "message"}

use crate::approvals::MANAGER;
use crate::llm::{self, Client, Delta, LlmError};
use crate::settings::s;
use crate::{conversations, events, hermes, mind_store, paths, persona, settings, shots, tools, turns, uploads, vision};
use regex::Regex;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Instant;

/// What went into a request next to a user's message (what memory search found, the project notes, the to-do list) goes
/// back in at the same place in later requests, so the provider still finds the start of the request as it read it and
/// reuses it, up to and including that message. Kept in memory only: it can hold secret memories, which never go to
/// disk, and a restarted app costs one fresh read.
#[derive(Clone, Default)]
struct Beside {
    /// The time of the user message it stands in front of.
    t: f64,
    blocks: Vec<Value>,
    /// The memories and notes in it (recall nodes): not recalled again while they are in the conversation.
    nodes: Vec<String>,
    /// The project text and the to-do list, when this message brought them in (they are sent again only once they have
    /// changed, or the message they came with has gone).
    project: Option<String>,
    todo: Option<String>,
    /// The standing facts this message brought in: saved since the conversation opened, so not in its system prompt.
    facts: Vec<String>,
}

static BESIDE: LazyLock<Mutex<HashMap<(String, String), Vec<Beside>>>> = LazyLock::new(Default::default);

/// The standing facts each conversation's system prompt opened with (memory only, like Beside).
static OPENED: LazyLock<Mutex<HashMap<(String, String), Vec<String>>>> = LazyLock::new(Default::default);

const FACTS_MARK: &str = "[Added to your standing facts since this conversation began";

/// Which standing facts go in the system prompt, and which go beside the new message. The prompt keeps the ones the
/// conversation opened with: a fact saved half way would change the start of the request, and a local model would read
/// the whole conversation again. One that was deleted or reworded (it isn't among `all` memories any more) has to go,
/// so then the prompt is made afresh, and what earlier messages carried is taken out.
fn split_facts(opened: Option<&Vec<String>>, now: &[String], all: &[String], earlier: &mut [Beside]) -> (Vec<String>, Vec<String>) {
    let told: Vec<String> = earlier.iter().flat_map(|b| b.facts.clone()).collect();
    if let Some(base) = opened.filter(|o| o.iter().chain(&told).all(|f| all.contains(f))) {
        return (base.clone(), now.iter().filter(|f| !base.contains(f) && !told.contains(f)).cloned().collect());
    }
    for b in earlier.iter_mut().filter(|b| !b.facts.is_empty()) {
        b.facts.clear();
        b.blocks.retain(|x| !x["content"].as_str().unwrap_or("").starts_with(FACTS_MARK));
    }
    (now.to_vec(), vec![])
}

/// split_facts for a conversation, remembering what its prompt opened with.
fn facts_for(st: &Value, conv: &str, earlier: &mut [Beside]) -> (Vec<String>, Vec<String>) {
    let now = persona::standing_facts(st, false);
    let all: Vec<String> = crate::mind_store::memories(true).iter().filter_map(|m| m["text"].as_str().map(String::from)).collect();
    let key = (paths::active_character(), conv.to_string());
    let mut opened = OPENED.lock().unwrap();
    let out = split_facts(opened.get(&key), &now, &all, earlier);
    if opened.len() > 50 {
        opened.clear();
    }
    opened.insert(key, out.0.clone());
    out
}

/// At most this many earlier messages go to the model (compaction normally keeps it far below).
const HISTORY_MAX: usize = 200;
/// The context window when nothing says otherwise (provider.context_window, or the local model's own context).
pub const DEFAULT_WINDOW: u64 = 32_768;
/// NIM's cloud models all take at least 128K of context; the default for NIM when no window is set.
pub const NIM_WINDOW: u64 = 131_072;
/// Compact before a turn once the conversation would fill this share of the window (percent)...
const COMPACT_AT: u64 = 75;
/// ...keeping about this share of it (percent) word for word, and at least KEEP_MIN messages.
const KEEP_SHARE: u64 = 30;
const KEEP_MIN: usize = 4;
/// The tool calls and results of a turn are kept with its reply and go back to the model in later turns, so it doesn't
/// have to look everything up again. The newest WORK_RAW_TURNS go word for word (each result up to WORK_RESULT_MAX
/// characters); older ones have long results cut to their head and tail; past WORK_BUDGET_CHARS of earlier work, only
/// the list of tools used goes (as before).
const WORK_RAW_TURNS: usize = 2;
const WORK_RESULT_MAX: usize = 8_000;
const WORK_BUDGET_CHARS: usize = 200_000;
/// A long argument (a whole file written) is kept as a short note: the file itself is on disk.
const WORK_ARG_MAX: usize = 1_500;
const SUMMARY_MARK: &str = "[Earlier in this conversation, summarized when it grew long (the messages after this follow word for word):\n";
const SHOT_MARK: &str = "[Screenshot] ";
const SHOTS_KEPT: usize = 2;
const SHOT_HINT: &str = "\n\n[CHECKING WHAT YOU MADE]\nYou can open a localhost page or a workspace HTML/SVG/image file with the screenshot \
tool, click, type and press keys on it, and look at the result. After you change something people look at, check it before \
you say it's done: take a screenshot, and when it's interactive, use actions to try it (click the button, then look). \
Fix script errors and failed requests the result lists. If a dev server is needed, start it with run_command and \
background: true (never Start-Process or a trailing &), then screenshot its localhost address. For a 3D model or a render, save a \
picture of it to an image file in the workspace and screenshot that file.";

/// How fast the model is writing, for the speed shown by the chat box: tokens over the last couple of seconds (and
/// the average for the whole answer). A local llama.cpp server sends one token per chunk; for other providers a token
/// is counted as about 4 characters.
struct Speed {
    one_per_chunk: bool,
    start: Option<Instant>,
    total: f64,
    window: std::collections::VecDeque<(Instant, f64)>,
    shown: Option<Instant>,
}

impl Speed {
    const WINDOW: std::time::Duration = std::time::Duration::from_secs(2);
    const EVERY: std::time::Duration = std::time::Duration::from_millis(500);

    fn new(one_per_chunk: bool) -> Self {
        Speed { one_per_chunk, start: None, total: 0.0, window: Default::default(), shown: None }
    }

    /// A chunk of `chars` characters arrived. Returns the current speed when it's time to show it again.
    fn add(&mut self, chars: usize) -> Option<f64> {
        let now = Instant::now();
        let tokens = if self.one_per_chunk { 1.0 } else { (chars as f64 / 4.0).max(1.0) };
        self.start.get_or_insert(now);
        self.total += tokens;
        self.window.push_back((now, tokens));
        while self.window.front().is_some_and(|(t, _)| now - *t > Self::WINDOW) {
            self.window.pop_front();
        }
        if self.shown.is_some_and(|s| now - s < Self::EVERY) {
            return None;
        }
        let span = (now - self.window.front()?.0).as_secs_f64();
        if span < 0.3 {
            return None;
        }
        self.shown = Some(now);
        // the first chunk in the window marks its start, so it isn't counted in the rate
        Some((self.window.iter().map(|(_, n)| n).sum::<f64>() - self.window.front()?.1) / span)
    }

    /// The average over the whole answer, once it is long enough to mean something.
    fn average(&self) -> Option<f64> {
        let secs = self.start?.elapsed().as_secs_f64();
        (secs >= 0.3 && self.total >= 4.0).then(|| (self.total - 1.0) / secs)
    }
}

pub type Emit = Arc<dyn Fn(Value) + Send + Sync>;

fn sys_log(line: &str) {
    crate::sys::log(line);
}

/// Is a turn running in the conversation the window shows?
pub fn busy() -> bool {
    turns::running(&paths::window_character(), &conversations::active_id())
}

/// Stop a turn: its model call and tools stop at the next chance, and its open approvals are denied.
pub fn cancel(turn: &turns::Turn) {
    turn.cancel.store(true, Ordering::Relaxed);
    MANAGER.cancel_turn(&turn.id);
}

/// The recent conversation. Each earlier reply carries a short note of the tools it used, so the model knows what it
/// actually did last time (without it, models "remember" edits they never made, or redo ones they did).
/// Messages already compacted (see compact) are replaced by their summary.
/// `full`: with the tool calls and results of earlier turns, and what stood beside the user's messages (Beside).
fn past(conv: &str, full: bool) -> Vec<Value> {
    let sum = conversations::summary(conv);
    let h = since_summary(conv, &sum);
    build_past(&h, &sum, full, &if full { beside(conv, &h) } else { vec![] })
}

/// The part of the conversation that goes to the model.
fn window_of(h: &[Value]) -> &[Value] {
    &h[h.len().saturating_sub(HISTORY_MAX)..]
}

/// What stood beside the user messages that still go to the model, oldest first (see Beside).
fn beside(conv: &str, h: &[Value]) -> Vec<Beside> {
    let times: Vec<f64> = window_of(h).iter().filter(|m| m["role"] == "user").filter_map(|m| m["t"].as_f64()).collect();
    let all = BESIDE.lock().unwrap();
    all.get(&(paths::active_character(), conv.to_string())).map(|v| v.iter().filter(|b| times.contains(&b.t)).cloned().collect()).unwrap_or_default()
}

/// Keep what stands beside the newest user message (`earlier`: what is still in the conversation from before).
fn keep_beside(conv: &str, mut earlier: Vec<Beside>, new: Beside) {
    earlier.push(new);
    let mut all = BESIDE.lock().unwrap();
    if all.len() > 50 {
        all.clear(); // conversations come and go; losing this only costs a fresh read
    }
    all.insert((paths::active_character(), conv.to_string()), earlier);
}

/// What goes beside a new user message: the project text and the to-do list where they differ from what the
/// conversation has already, then what was recalled. Returns it and the messages for this request; `replay_recalled`
/// false keeps the recalled block out of later requests (it is only true for this moment).
fn beside_new(t: f64, project: &str, todo: &str, facts: &[String], recalled: &[Value], earlier: &[Beside], replay_recalled: bool) -> (Beside, Vec<Value>) {
    let (project, todo) = (project.trim(), todo.trim());
    let mut b = Beside { t, ..Default::default() };
    let block = |t: String| json!({"role": "system", "content": t});
    let old = earlier.iter().rev().find_map(|e| e.project.as_deref()).unwrap_or("");
    if !project.is_empty() && project != old {
        let again = if old.is_empty() { "" } else { " (this has changed; it replaces the one before)" };
        b.blocks.push(block(format!("[THIS PROJECT AND TASK -- what you already know before looking]{again}\n{project}")));
        b.project = Some(project.to_string());
    }
    let old = earlier.iter().rev().find_map(|e| e.todo.as_deref()).unwrap_or("");
    if todo != old {
        b.blocks.push(block(if todo.is_empty() {
            "[Your to-do list for this conversation is empty now.]".to_string()
        } else {
            format!("[Your to-do list for this conversation, as it stands now (keep it current with todo)]\n{todo}")
        }));
        b.todo = Some(todo.to_string());
    }
    if !facts.is_empty() {
        b.blocks.push(block(format!("{FACTS_MARK} -- background, not something just said to you.]\n{}", facts.iter().map(|f| format!("- {f}")).collect::<Vec<_>>().join("\n"))));
        b.facts = facts.to_vec();
    }
    let mut now = b.blocks.clone();
    if let Some(r) = persona::recalled_block(recalled, false) {
        let r = block(format!("[Background you're recalling for the next message -- not something just said to you.]\n{r}"));
        now.push(r.clone());
        if replay_recalled {
            b.blocks.push(r);
            b.nodes = recalled.iter().filter_map(|r| r["node"].as_str().map(String::from)).collect();
        }
    }
    (b, now)
}

/// The project text and the to-do list for a conversation in this workspace ("" for none).
fn project_and_todo(ws: &str, conv: &str) -> (String, String) {
    if ws.is_empty() {
        return Default::default();
    }
    let todo = conversations::todo(conv);
    (tools::project_context(ws).unwrap_or_default(), if todo.is_empty() { String::new() } else { tools::todo_text(&todo) })
}

fn build_past(h: &[Value], sum: &Value, with_work: bool, beside: &[Beside]) -> Vec<Value> {
    let mut out = vec![];
    if let Some(t) = sum["text"].as_str().filter(|t| !t.trim().is_empty()) {
        out.push(json!({"role": "system", "content": format!("{SUMMARY_MARK}{}]", t.trim())}));
    }
    let h = window_of(h);
    let works = if with_work { choose_work(h) } else { vec![None; h.len()] };
    for (m, work) in h.iter().zip(works) {
        if m["role"] == "user" && let Some(b) = beside.iter().find(|b| Some(b.t) == m["t"].as_f64()) {
            out.extend(b.blocks.iter().cloned());
        }
        let mut content = m["content"].as_str().unwrap_or("").to_string();
        match work {
            Some(w) => out.extend(w),
            None => {
                if let Some(note) = tool_note(&m["tools"]) {
                    content.push_str("\n\n");
                    content.push_str(&note);
                }
            }
        }
        if m["partial"].is_string() {
            content.push_str(INTERRUPTED_NOTE);
        }
        out.push(json!({"role": m["role"], "content": content.trim_start()}));
    }
    out
}

/// Which earlier turns' tool work goes back to the model, and how (see WORK_RAW_TURNS): one entry per message.
fn choose_work(h: &[Value]) -> Vec<Option<Vec<Value>>> {
    let mut out: Vec<Option<Vec<Value>>> = vec![None; h.len()];
    let mut budget = WORK_BUDGET_CHARS;
    let mut rank = 0usize;
    for i in (0..h.len()).rev() {
        let Some(w) = h[i]["work"].as_array().filter(|w| !w.is_empty()) else { continue };
        let pick = if rank < WORK_RAW_TURNS { w.clone() } else { trim_work(w) };
        let size: usize = pick.iter().map(|m| m.to_string().len()).sum();
        rank += 1;
        if size > budget {
            break; // older work than this goes as the tool list only
        }
        budget -= size;
        out[i] = Some(pick);
    }
    out
}

/// A turn's work with long results cut to their head and tail (what trim_context does within a turn).
fn trim_work(w: &[Value]) -> Vec<Value> {
    w.iter()
        .map(|m| {
            let mut m = m.clone();
            if m["role"] == "tool" {
                let text = m["content"].as_str().unwrap_or("").to_string();
                let n = text.chars().count();
                if n > 1200 {
                    let head: String = text.chars().take(500).collect();
                    let tail: String = text.chars().skip(n - 200).collect();
                    m["content"] = json!(format!("{head}\n{tail}\n... [from an earlier turn, cut to save room: {} more characters in the middle -- read just the part you need if it matters]", n - 700));
                }
            }
            m
        })
        .collect()
}

/// The text with its middle cut out when it is longer than `max` characters.
fn cut_middle(text: &str, max: usize) -> String {
    let n = text.chars().count();
    if n <= max {
        return text.to_string();
    }
    let head: String = text.chars().take(max * 7 / 10).collect();
    let tail: String = text.chars().skip(n - max * 2 / 10).collect();
    format!("{head}\n... [{} characters cut] ...\n{tail}", n - head.chars().count() - tail.chars().count())
}

/// A tool call's arguments with long values (a whole file written) replaced by a short note.
fn short_args(args: &str) -> String {
    let Ok(mut v) = serde_json::from_str::<Value>(args) else { return cut_middle(args, WORK_ARG_MAX) };
    if let Some(o) = v.as_object_mut() {
        for (_, val) in o.iter_mut() {
            if let Some(t) = val.as_str().filter(|t| t.chars().count() > WORK_ARG_MAX) {
                let n = t.chars().count();
                let head: String = t.chars().take(300).collect();
                *val = json!(format!("{head}... [{n} characters in all; they are in the file now -- read it to see them]"));
            }
        }
    }
    v.to_string()
}

/// What a turn did, to keep with its reply: its tool calls (long arguments shortened) and their results (capped).
/// Calls that never got a result (the turn was stopped mid-round) are left out, so the history stays well formed.
fn work_of(msgs: &[Value]) -> Vec<Value> {
    let answered: std::collections::HashSet<&str> = msgs.iter().filter(|m| m["role"] == "tool").filter_map(|m| m["tool_call_id"].as_str()).collect();
    let mut out = vec![];
    for m in msgs {
        if m["role"] == "assistant" && m["tool_calls"].is_array() {
            let calls: Vec<Value> = m["tool_calls"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|c| c["id"].as_str().is_some_and(|i| answered.contains(i)))
                .map(|c| {
                    let mut c = c.clone();
                    let a = c["function"]["arguments"].as_str().unwrap_or("{}").to_string();
                    c["function"]["arguments"] = json!(short_args(&a));
                    c
                })
                .collect();
            if !calls.is_empty() {
                out.push(json!({"role": "assistant", "content": Value::Null, "tool_calls": calls}));
            }
        } else if m["role"] == "tool" {
            out.push(json!({"role": "tool", "tool_call_id": m["tool_call_id"], "content": cut_middle(m["content"].as_str().unwrap_or(""), WORK_RESULT_MAX)}));
        }
    }
    out
}

/// A turn's work in a few lines per call, for the compaction summary: what was called and what came back.
fn work_digest(w: &Value) -> String {
    let Some(w) = w.as_array() else { return String::new() };
    let mut names: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    let mut lines = vec![];
    for m in w {
        if let Some(calls) = m["tool_calls"].as_array() {
            for c in calls {
                let what = format!("{} {}", c["function"]["name"].as_str().unwrap_or(""), c["function"]["arguments"].as_str().unwrap_or("").chars().take(160).collect::<String>());
                names.insert(c["id"].as_str().unwrap_or("").to_string(), what);
            }
        } else if m["role"] == "tool" {
            let what = names.get(m["tool_call_id"].as_str().unwrap_or("")).cloned().unwrap_or_default();
            let got: String = m["content"].as_str().unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" ").chars().take(300).collect();
            lines.push(format!("- {what} -> {got}"));
        }
    }
    let all = lines.join("\n");
    cut_middle(&all, 6000)
}

/// The user and assistant messages (with text) newer than the summary.
fn since_summary(conv: &str, sum: &Value) -> Vec<Value> {
    let upto = sum["upto"].as_f64().unwrap_or(f64::MIN);
    conversations::messages(conv)
        .into_iter()
        .filter(|m| m["t"].as_f64().unwrap_or(0.0) > upto)
        .filter(|m| {
            matches!(m["role"].as_str(), Some("user" | "assistant"))
                && (m["content"].as_str().is_some_and(|c| !c.is_empty()) || m["partial"].is_string() || m["tools"].as_array().is_some_and(|t| !t.is_empty()))
        })
        .collect()
}

/// After a reply whose turn never finished (the app closed or crashed while it ran; see save_progress).
const INTERRUPTED_NOTE: &str = "\n\n[This turn was cut off before it finished (Lumilite closed, or the turn crashed). The tools above are what got done; \
one marked as still running may or may not have finished. Check only what you need to, then carry on.]";

fn tool_note(used: &Value) -> Option<String> {
    let used = used.as_array().filter(|u| !u.is_empty())?;
    let items: Vec<String> = used
        .iter()
        .take(30)
        .map(|u| {
            let what = u["summary"].as_str().filter(|s| !s.is_empty()).or(u["name"].as_str()).unwrap_or("?");
            let what: String = what.chars().take(90).collect();
            if u["running"].as_bool() == Some(true) {
                format!("{what} (still running when the turn was cut off)")
            } else if u["ok"].as_bool() == Some(false) {
                format!("{what} (failed)")
            } else {
                what
            }
        })
        .collect();
    let more = if used.len() > 30 { format!("; and {} more", used.len() - 30) } else { String::new() };
    Some(format!("{TOOL_NOTE}{}{more}]", items.join("; ")))
}

/// Roughly how many tokens a request carries (4 characters a token is close enough for a progress bubble).
fn approx_tokens(messages: &[Value]) -> u64 {
    let chars: usize = messages
        .iter()
        .map(|m| match &m["content"] {
            Value::String(t) => t.len(),
            Value::Array(parts) => parts.iter().map(|p| p["text"].as_str().map(str::len).unwrap_or(800)).sum(),
            _ => 0,
        } + m["tool_calls"].to_string().len())
        .sum();
    (chars / 4) as u64
}

// ---------------------------------------------------------------- context: how full it is, and compacting it

/// The model's context window in tokens: provider.context_window when set, else the local model's context, else
/// NIM's 128K, else DEFAULT_WINDOW.
pub fn context_window(st: &Value) -> u64 {
    if let Some(n) = st["provider"]["context_window"].as_u64().filter(|n| *n >= 2048) {
        return n;
    }
    // NIM's cloud models all take at least 128K of context; give them the full window so trimming never bites
    if s(st, &["provider", "kind"]) == "nim" {
        return NIM_WINDOW;
    }
    // a local server's own context setting only applies to that server
    if settings::LOCAL_PROVIDERS.contains(&s(st, &["provider", "kind"])) {
        if let Some(c) = st["local"]["chat"]["ctx"].as_u64().filter(|c| *c >= 2048) {
            return c;
        }
    }
    DEFAULT_WINDOW
}

/// About how many tokens the next message starts with: the system prompt, the tool list, the conversation, and what is
/// known of the project where that isn't in the conversation yet.
fn context_used(conv: &str, st: &Value) -> u64 {
    let ws = s(st, &["workspace"]).to_string();
    let system = persona::system_prompt(st, &ws, &[], false, true);
    let tools = if ws.is_empty() { 0 } else { crate::tool_trait::registry().schemas().iter().map(|t| t.to_string().len()).sum::<usize>() / 4 };
    let (project, todo) = project_and_todo(&ws, conv);
    let (_, new) = beside_new(0.0, &project, &todo, &[], &[], &beside(conv, &since_summary(conv, &conversations::summary(conv))), true);
    (system.len() / 4) as u64 + tools as u64 + approx_tokens(&new) + approx_tokens(&past(conv, true))
}

/// For the chat's context meter: {used, limit, summarized (messages compacted so far), compactable}.
pub fn context_info(conv: &str) -> Value {
    let st = settings::load();
    let sum = conversations::summary(conv);
    json!({"used": context_used(conv, &st), "limit": context_window(&st), "summarized": sum["covered"].as_u64().unwrap_or(0),
           "compactable": since_summary(conv, &sum).len() > KEEP_MIN + 1})
}

/// The Compact button: compact the active conversation now, whatever its size.
pub fn compact_now() -> Result<Value, String> {
    let conv = conversations::active_id();
    if turns::running(&paths::active_character(), &conv) {
        return Err("Wait for the reply to finish first.".into());
    }
    let st = settings::load();
    compact(&conv, &st, None, true)?;
    Ok(context_info(&conv))
}

/// How many of `msgs` (oldest first) to summarize: all but the newest ones that fit in `keep_tokens` (at least
/// KEEP_MIN are kept).
fn split_for_compaction(msgs: &[Value], keep_tokens: u64) -> usize {
    let mut keep = 0usize;
    let mut kept = 0u64;
    for m in msgs.iter().rev() {
        let work = m["work"].as_array().map(|w| trim_work(w).iter().map(|x| x.to_string().len()).sum::<usize>()).unwrap_or(0);
        let t = ((m["content"].as_str().unwrap_or("").len() + work) / 4) as u64;
        if keep >= KEEP_MIN && kept + t > keep_tokens {
            break;
        }
        keep += 1;
        kept += t;
    }
    msgs.len().saturating_sub(keep)
}

const COMPACT_PROMPT: &str = "You are summarizing the earlier part of a conversation between a user and you, their AI coding \
assistant, because it has grown too long to keep word for word. The summary replaces those messages, so keep everything \
needed to carry on seamlessly: what the user is working on and wants, decisions made and why, files and code changed \
(with paths), commands and results that matter, what you found while investigating (file paths, line numbers, errors and \
their causes, how the project is laid out) so none of it has to be searched for again, problems still open, what was promised next, and facts about the user or \
their project. Leave out greetings, repetition and anything finished that no longer matters. Write it as plain notes to \
yourself in the second person (\"The user asked you to...\"), at most about 900 words, with no preamble.";

/// Summarize the older messages of a conversation once it would fill COMPACT_AT of the window (or now, if `force`),
/// keeping the newest ones word for word. Ok(false) when there was nothing to do.
/// `compactable` in context_info matches the forced case: more than KEEP_MIN + 1 messages since the summary.
fn compact(conv: &str, st: &Value, emit: Option<&Emit>, force: bool) -> Result<bool, String> {
    let limit = context_window(st);
    let before = context_used(conv, st);
    if !force && before * 100 < limit * COMPACT_AT {
        return Ok(false);
    }
    let sum = conversations::summary(conv);
    let msgs = since_summary(conv, &sum);
    // automatic: keep about KEEP_SHARE of the window word for word; the Compact button frees all it can (KEEP_MIN stay)
    let cut = split_for_compaction(&msgs, if force { 0 } else { limit * KEEP_SHARE / 100 });
    if cut < 2 {
        return if force { Err("There isn't enough earlier conversation to compact yet.".into()) } else { Ok(false) };
    }
    let old = &msgs[..cut];
    let say = |ev: Value| {
        if let Some(e) = emit {
            e(ev);
        }
    };
    say(json!({"type": "tool", "phase": "start", "id": "compact", "name": "compact_context",
               "summary": format!("Compacting the conversation: summarizing {cut} earlier messages")}));
    let t0 = Instant::now();
    // the transcript to summarize, newest part kept if it's too long for the model itself
    let mut lines: Vec<String> = old
        .iter()
        .map(|m| {
            let who = if m["role"] == "user" { "User" } else { "You" };
            let mut c: String = m["content"].as_str().unwrap_or("").chars().take(4000).collect();
            let digest = work_digest(&m["work"]);
            if !digest.is_empty() {
                c.push_str("\n[what you did and found, tool by tool]\n");
                c.push_str(&digest);
            } else if let Some(n) = tool_note(&m["tools"]) {
                c.push('\n');
                c.push_str(&n);
            }
            format!("{who}: {c}")
        })
        .collect();
    let room = limit as usize * 4 * 55 / 100;
    let mut total: usize = lines.iter().map(|l| l.len() + 2).sum();
    while total > room && lines.len() > 1 {
        total -= lines.remove(0).len() + 2;
    }
    let prev = sum["text"].as_str().unwrap_or("").trim();
    let earlier = if prev.is_empty() { String::new() } else { format!("Summary of what came before these messages:\n{prev}\n\n") };
    let prompt = format!("{COMPACT_PROMPT}\n\n{earlier}The messages to summarize:\n\n{}", lines.join("\n\n"));
    let ms = || t0.elapsed().as_millis() as u64;
    let text = match llm::from_settings(st).complete(&prompt, 2200, 0.2) {
        Ok(t) => strip_think(&t).trim().to_string(),
        Err(e) => {
            say(json!({"type": "tool", "phase": "end", "id": "compact", "name": "compact_context", "ok": false,
                       "output": format!("Couldn't compact the conversation: {}", e.message), "ms": ms()}));
            return Err(e.message);
        }
    };
    if text.is_empty() {
        say(json!({"type": "tool", "phase": "end", "id": "compact", "name": "compact_context", "ok": false,
                   "output": "The model returned an empty summary, so nothing was compacted.", "ms": ms()}));
        return Err("the model returned an empty summary".into());
    }
    conversations::set_summary(conv, &json!({"text": text, "upto": old[cut - 1]["t"], "at": crate::sys::now(),
                                             "covered": sum["covered"].as_u64().unwrap_or(0) + cut as u64}));
    let after = context_used(conv, st);
    sys_log(&format!("agent: compacted {cut} messages ({before} -> {after} tokens of {limit})"));
    say(json!({"type": "tool", "phase": "end", "id": "compact", "name": "compact_context", "ok": true, "ms": ms(),
               "output": format!("Summarized {cut} earlier messages: about {} -> {} tokens of {}. The summary:\n\n{text}",
                                 short_tokens(before), short_tokens(after), short_tokens(limit))}));
    Ok(true)
}

fn short_tokens(n: u64) -> String {
    if n >= 1000 { format!("{:.1}K", n as f64 / 1000.0) } else { n.to_string() }
}

/// A reply without any <think>...</think> block a model put in its text.
fn strip_think(t: &str) -> String {
    static THINK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<think>.*?</think>").unwrap());
    let t = THINK.replace_all(t, "");
    // an unclosed block (cut off while thinking) leaves nothing usable after it
    match t.find("<think>") {
        Some(i) => t[..i].to_string(),
        None => t.into_owned(),
    }
}

/// Run one turn on this thread, which is working on `turn` (turns::enter): its events go to the turn's log, and it
/// works for the turn's character, in its conversation and folder, whatever the window switches to meanwhile.
/// Returns the reply.
pub fn run_turn(text: &str, turn: &Arc<turns::Turn>, attachments: &[String]) -> Result<String, String> {
    crate::reflect::interrupt(); // a reflection in the background makes way for the message
    // Lumi's link (lumi_link/host.rs): while this PC's model is lent to her, an own turn waits here until it's back
    if crate::lumi_link::enabled() {
        crate::lumi_link::host::hold_if_lent(turn)?;
    }
    let t = turn.clone();
    let emit: Emit = Arc::new(move |ev: Value| t.emit(ev));
    let mut st = settings::load();
    st["workspace"] = json!(turn.workspace);
    let started = Instant::now();
    let conv = turn.conversation.clone();
    events::emit("hear", json!({"source": "chat"}));
    // Lumi (lumi_link.rs): her prompt and what she recalls come from her own server
    let linked = crate::lumi_link::is_linked(&st);
    let asked = text.to_string();
    let mut from_lumi = None;
    if linked {
        match crate::lumi_link::context(&st, text, &conv) {
            Ok((system, turn_ctx)) => {
                st["_lumi"] = json!({"system": system});
                if !turn_ctx.trim().is_empty() {
                    from_lumi = Some(json!({"store": "lumi", "title": "from your own mind", "text": turn_ctx}));
                }
            }
            Err(e) => st["_lumi"] = json!({"system": format!("You are Lumi. Your own server can't be reached right now ({e}), so your memories aren't here this turn; say so if it matters.")}),
        }
    }
    let files: Vec<Value> = attachments.iter().take(uploads::MAX_FILES).filter_map(|i| uploads::describe(i)).collect();
    let mut text = format!("{text}{}", uploads::build_message_text(&files));
    let mut entry = json!({"role": "user", "content": text});
    if !files.is_empty() {
        entry["attachments"] = json!(files);
    }
    // a retry (the Retry button, or the same message sent again after an error): the last attempt got no reply, so
    // its message is still the last thing in the conversation; reuse it rather than saving it twice
    let unanswered = conversations::messages(&conv).last().is_some_and(|m| m["role"] == "user" && m["content"].as_str() == Some(text.as_str()));
    if !unanswered {
        conversations::append(&conv, entry);
    }
    let images: Vec<Value> = files.iter().filter(|f| f["kind"] == "image").cloned().collect();
    // a conversation near the model's limit is compacted first (shown in the chat as a step of its own)
    if let Err(e) = compact(&conv, &st, Some(&emit), false) {
        sys_log(&format!("agent: compacting the conversation failed: {e}"));
    }
    // what memory search finds for this message, beyond what the request holds already: the memories in the system
    // prompt, and what was recalled earlier in the conversation (Hermes gets neither its own history nor those).
    // Lumi's memories are at home; what this app kept under her name isn't hers to recall.
    let mut known = if linked {
        mind_store::memories(false).iter().map(|m| format!("mem:{}", m["id"].as_str().unwrap_or(""))).collect()
    } else {
        mind_store::standing_nodes(true)
    };
    if s(&st, &["engine"]) != "hermes" {
        known.extend(beside(&conv, &since_summary(&conv, &conversations::summary(&conv))).into_iter().flat_map(|b| b.nodes));
    }
    let mut recalled = mind_store::recall(&asked, 6, true, &known);
    recalled.extend(from_lumi);

    let result = if s(&st, &["engine"]) == "hermes" {
        turn.close_notes(); // Hermes runs the whole turn in one go: there is no step to take a message in at
        if !images.is_empty() {
            text.push_str(&vision::could_not(&images, "images can't be passed to Hermes yet. Switch to the built-in engine in Settings -> Brain to look at images."));
        }
        // Hermes sessions aren't reused between turns, so the recent transcript has to go in with the message
        let hist = past(&conv, false)
            .iter()
            .filter(|m| m["content"].as_str() != Some(text.as_str())) // the current message is appended below
            .filter_map(|m| {
                let c = m["content"].as_str()?;
                let role = match m["role"].as_str() { Some("user") => "the user: ", Some("system") => "", _ => "you: " };
                Some(format!("{role}{}", c.chars().take(if role.is_empty() { 8000 } else { 2000 }).collect::<String>()))
            })
            .collect::<Vec<_>>()
            .join("\n\n");
        hermes::run(&text, &hist, &st, &recalled, &emit, &turn.cancel).map(|(r, t, u)| (r, t, u, Value::Null))
    } else {
        builtin(&text, &st, &recalled, &emit, &images, &conv, turn)
    };
    // a Unity the unity tool kept open in the background closes now, so the user can open their project
    crate::unity::release_all();
    // its background jobs: what still runs (a dev server) keeps running, but no longer reports to a turn
    crate::jobs::end_turn(&turn.id);
    // the progress saved while the turn ran (builtin's save_progress) makes way for the finished reply
    let progress = conversations::end_partial(&conv, &turn.id);
    // what the user sent mid-turn is saved before the reply it went into; what the model never saw goes back to them
    for n in turn.close_notes() {
        conversations::append(&conv, json!({"role": "user", "content": n}));
    }
    match result {
        Ok((reply, thought, used, mut stats)) => {
            let reasoning = stats.as_object_mut().and_then(|o| o.remove("_reasoning"));
            let work = stats.as_object_mut().and_then(|o| o.remove("_work")).filter(|w| w.as_array().is_some_and(|a| !a.is_empty()));
            if let Some(t) = &thought {
                mind_store::add_thought(t, "reply");
                emit(json!({"type": "thought", "text": t}));
            }
            // the files this turn changed can be reviewed and put back from the chat (checkpoints.rs)
            let checkpoint = if crate::checkpoints::exists(&turn.id) { json!(turn.id) } else { Value::Null };
            conversations::append(&conv, json!({"role": "assistant", "content": reply, "thought": thought, "tools": used, "reasoning": reasoning, "work": work,
                                              "took": (started.elapsed().as_secs_f64() * 10.0).round() / 10.0, "checkpoint": checkpoint}));
            let mut stats = if stats.is_object() { stats } else { json!({}) };
            stats["checkpoint"] = checkpoint;
            stats["seconds"] = json!((started.elapsed().as_secs_f64() * 10.0).round() / 10.0);
            stats["tools"] = json!(used.as_array().map(|a| a.len()).unwrap_or(0));
            emit(json!({"type": "done", "reply": reply, "stats": stats}));
            if linked && turn.delegated.lock().unwrap().is_none() {
                // her own server grows her personality from what was said, and hears what she did here (a task she
                // handed over reports back by itself, lumi_link/delegate.rs); no second sheet here
                crate::lumi_link::said(&st, &asked, &reply, &crate::lumi_link::did_from(&turn.steps()), thought.as_deref());
            } else if !linked {
                crate::reflect::turn_done(&st, &conv);
            }
            Ok(reply)
        }
        Err(e) => {
            // keep what the turn got done before the error, so the next turn (and the chat) can see it
            if let Some(mut p) = progress {
                let so_far = p["content"].as_str().unwrap_or("").trim().to_string();
                p["content"] = json!(format!("{so_far}{}(stopped by an error: {e})", if so_far.is_empty() { "" } else { "\n\n" }));
                p["took"] = json!((started.elapsed().as_secs_f64() * 10.0).round() / 10.0);
                if crate::checkpoints::exists(&turn.id) {
                    p["checkpoint"] = json!(turn.id);
                }
                conversations::append(&conv, p);
            }
            emit(json!({"type": "error", "message": e}));
            Ok(String::new())
        }
    }
}

/// Save how far this turn has got (see conversations::set_partial): if the app closes or crashes mid-turn, the reply
/// so far, the tools used (and the one running, if any) and the thinking are still there when it opens again.
fn save_progress(conv: &str, turn: &turns::Turn, said: &[String], used: &[Value], running: Option<&str>, reasoning: &str, thought: &Option<String>) {
    let mut tools = used.to_vec();
    if let Some(r) = running {
        tools.push(json!({"name": "", "summary": r, "running": true}));
    }
    let reasoning = if reasoning.is_empty() { Value::Null } else { json!(reasoning.chars().take(20_000).collect::<String>()) };
    let checkpoint = if crate::checkpoints::exists(&turn.id) { json!(turn.id) } else { Value::Null };
    conversations::set_partial(conv, &turn.id, json!({"content": said.join("\n\n").trim(), "tools": tools, "reasoning": reasoning, "thought": thought, "checkpoint": checkpoint}));
}

/// Messages the user sent while the turn was running, into the request: after the reply they interrupted (if it
/// ended without tool calls, it has to go in first), marked so the model knows they came in mid-task.
fn hear_notes(messages: &mut Vec<Value>, reply: Option<&str>, notes: Vec<String>) {
    if notes.is_empty() {
        return;
    }
    if let Some(r) = reply {
        messages.push(json!({"role": "assistant", "content": if r.trim().is_empty() { "(no reply)" } else { r }}));
    }
    sys_log(&format!("agent: took in {} message(s) sent mid-turn", notes.len()));
    for n in notes {
        messages.push(json!({"role": "user", "content": format!("[Your user sent this while you were working. Take it into account, then carry on.]\n{n}")}));
    }
}

/// The user's message for a turn with images, and the clients that may answer it (in order). An empty list means
/// "the usual chat model".
fn look(text: &str, st: &Value, images: &[Value], emit: &Emit) -> (Value, Vec<Client>) {
    let names: Vec<&str> = images.iter().map(|i| i["name"].as_str().unwrap_or("")).collect();
    let names = names.join(", ");
    if !settings::b(st, &["vision", "enabled"], true) {
        return (json!({"role": "user", "content": format!("{text}{}", vision::could_not(images, "vision is switched off in Settings."))}), vec![]);
    }
    if vision::chat_model_sees(st) {
        let main = llm::from_settings(st);
        let mut list = vec![main.clone()];
        list.extend(vision::clients(st).into_iter().filter(|c| c.model != main.model));
        return (vision::with_images(text, images), list);
    }
    let t0 = Instant::now();
    emit(json!({"type": "tool", "phase": "start", "id": "look", "name": "look", "summary": format!("Looking at {names}")}));
    let note = match vision::describe(st, images, text) {
        Ok((seen, model)) => {
            emit(json!({"type": "tool", "phase": "end", "id": "look", "name": "look", "ok": true, "output": format!("{model}: {seen}").chars().take(4000).collect::<String>(), "ms": t0.elapsed().as_millis() as u64}));
            format!("\n\n[{names}, as seen by a vision model ({model}) -- you did not see it yourself:\n{seen}]")
        }
        Err(e) => {
            emit(json!({"type": "tool", "phase": "end", "id": "look", "name": "look", "ok": false, "output": e.message, "ms": t0.elapsed().as_millis() as u64}));
            vision::could_not(images, &format!("no vision model could look at it ({})", e.message))
        }
    };
    (json!({"role": "user", "content": format!("{text}{note}")}), vec![])
}

/// The message that puts a screenshot in front of the model: the picture itself if this model can see, a vision
/// model's description if not.
fn show(img: &Value, st: &Value, sees: bool) -> Value {
    let label = format!("{SHOT_MARK}{}", img["label"].as_str().unwrap_or(""));
    if !settings::b(st, &["vision", "enabled"], true) {
        return json!({"role": "user", "content": format!("[{label}: taken, but vision is switched off in Settings, so you can't see it. Say so; do not guess what it shows.]")});
    }
    let url = shots::data_url(img["id"].as_str().unwrap_or(""));
    if sees {
        return json!({"role": "user", "content": [{"type": "text", "text": format!("{label} -- this is the picture. Look at it.")},
                                                    {"type": "image_url", "image_url": {"url": url}}]});
    }
    match vision::describe(st, &[json!({"name": img["label"], "url": url})], "What does this screenshot show? Point out anything that looks broken, cut off, overlapping or unreadable.") {
        Ok((seen, model)) => json!({"role": "user", "content": format!("[{label}, as described by a vision model ({model}) -- you did not see it yourself:\n{seen}]")}),
        Err(e) => json!({"role": "user", "content": format!("[{label}: taken, but it could not be looked at ({}). Say so; do not guess what it shows.]", e.message)}),
    }
}

fn keep_latest_shots(messages: &mut [Value]) {
    let mut seen = 0;
    for m in messages.iter_mut().rev() {
        let is_shot = m["content"].as_array().is_some_and(|c| c.first().and_then(|p| p["text"].as_str()).is_some_and(|t| t.starts_with(SHOT_MARK)));
        if is_shot {
            seen += 1;
            if seen > SHOTS_KEPT {
                m["content"] = json!("[an earlier screenshot, no longer shown]");
            }
        }
    }
}

/// Take every picture out of the messages, leaving a note: the model refused them.
fn in_words(messages: &mut [Value], reason: &str) {
    for m in messages.iter_mut() {
        if let Some(parts) = m["content"].as_array() {
            let text: Vec<&str> = parts.iter().filter(|p| p["type"] == "text").filter_map(|p| p["text"].as_str()).collect();
            m["content"] = json!(format!("{}\n[The picture could not be shown to you: {reason} Say so; do not guess what it shows.]", text.join("\n")));
        }
    }
}

type TurnOut = (String, Option<String>, Value, Value);

// ---------------------------------------------------------------- keeping the turn going
/// Why a reply that made no tool call shouldn't end the turn yet.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Stall {
    /// Nothing visible came back (only reasoning, or nothing at all).
    Empty,
    /// The reply hit the output limit mid-way.
    CutOff,
    /// It said what it was about to do ("Let me read the file.") and stopped there.
    Announced,
    /// It said it changed something, but no tool that changes anything ran this turn.
    Claimed,
}

impl Stall {
    fn nudge(self) -> &'static str {
        match self {
            Stall::Empty => "[Lumilite: your reply was empty. Carry on with the task using your tools, or answer your user.]",
            Stall::CutOff => "[Lumilite: your reply was cut off by the output limit. Carry on exactly where it stopped, without repeating what you already said. Write big files in parts (write_file the first part, then edit_file to add the rest).]",
            Stall::Announced => "[Lumilite: your reply ended without a tool call, so nothing was done, and your turn ends here unless you act. If you meant to do what you just said, call the tool now (don't say it again). If you are finished, or need your user to answer or decide something, reply with only the word DONE.]",
            Stall::Claimed => "[Lumilite: you said you changed something, but no tool that changes files or runs commands has succeeded in this turn, so nothing changed. Make the change now with your tools. If you were talking about earlier work, reply with only the word DONE.]",
        }
    }
}

/// Tools whose success means something was actually done (not just looked at).
const ACTS: &[&str] = &["write_file", "edit_file", "delete_file", "run_command", "git_commit", "git_branch", "git_merge", "git_push", "remember"];
const NUDGES_MAX: usize = 3;
/// Tool steps for one message. High, because a step costs nothing on the free models used here and real work (an Unreal
/// feature: build, launch, read the log, fix) takes many; looping is caught by the checks below instead (LOOP_*).
const DEFAULT_MAX_ROUNDS: u64 = 120;
/// Nearly the same call this many times among the last LOOP_WINDOW calls since anything changed: say so.
const LOOP_SAME: usize = 4;
const LOOP_WINDOW: usize = 8;
/// Every this many steps in a row without changing anything: ask it to act, or say what's blocking it.
const LOOK_STREAK: usize = 15;
/// Past this many (approximate) tokens, older tool results are cut down so each round is quick to read.
// Earlier turns' work now rides along (see WORK_BUDGET_CHARS), so this is set high: cutting means the model's server
// has to read everything after the cut again, and the window's own size still caps it (see `budget` in builtin).
const DEFAULT_CONTEXT_BUDGET: u64 = 100_000;
/// The newest tool results are cut only when nothing else gets the request into the model's window.
const KEEP_TOOL_RESULTS: usize = 6;
/// One tool result may take this share of the room for messages (percent), and one round's results together this much.
const RESULT_SHARE: usize = 35;
const ROUND_SHARE: usize = 60;
const TOOL_NOTE: &str = "[tools used for this reply: ";

static CLAIM: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\bi(?:'ve| have| just|’ve)?\s+(?:now\s+|also\s+)?(?:updated|changed|edited|fixed|added|written|wrote|committed|created|removed|deleted|renamed|patched|applied|implemented|replaced|refactored|moved|rewrote|rewritten)\b").unwrap()
});
static SENTENCE_END: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[.!?…]+\s+|\n+").unwrap());
static NOTE_RX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)\[tools used for this reply: [^\]]*\]").unwrap());

const INTENT: &[&str] = &[
    "let me ", "let's ", "i'll ", "i will ", "i'm going to ", "i am going to ", "going to ", "now i'", "next, i", "next i ", "first, i",
    "first i'", "time to ", "i need to ", "i'm now ", "i am now ", "now let", "i'm about to ", "about to ",
];
const NOT_INTENT: &[&str] = &[
    "let me know", "i'll be ", "i'll wait", "i'll leave", "if you", "when you", "once you", "you can", "you could", "want me to", "should i",
    "tell me", "let me hear", "would you", "do you",
];

fn last_sentence(t: &str) -> String {
    let t = t.trim_end_matches(|c: char| c.is_whitespace() || ".!…".contains(c));
    let start = SENTENCE_END.find_iter(t).last().map(|m| m.end()).unwrap_or(0);
    t[start..].trim().to_lowercase().replace('’', "'")
}

/// Should this reply (which made no tool call) end the turn, or was it a stall? `acted`: a tool that does something
/// succeeded earlier in this turn.
pub fn stalled(visible: &str, finish: &str, acted: bool) -> Option<Stall> {
    if finish == "length" {
        return Some(Stall::CutOff);
    }
    let t = visible.trim();
    if t.is_empty() {
        return Some(Stall::Empty);
    }
    if !acted && CLAIM.is_match(t) {
        return Some(Stall::Claimed);
    }
    if t.ends_with('?') {
        return None; // a question for the user: waiting for them is right
    }
    if t.ends_with(':') {
        return Some(Stall::Announced);
    }
    let last = last_sentence(t);
    if NOT_INTENT.iter().any(|n| last.contains(n)) {
        return None;
    }
    if INTENT.iter().any(|k| last.starts_with(k.trim_start()) || last.contains(k)) || last == "on it" {
        return Some(Stall::Announced);
    }
    // "Checking the file now." / "Reading it..."
    let words: Vec<&str> = last.split_whitespace().collect();
    let gerund = words.first().is_some_and(|w| w.len() > 4 && w.ends_with("ing") && !["nothing", "something", "anything", "everything"].contains(w));
    if gerund && words.len() <= 8 && (last.ends_with(" now") || t.ends_with("...") || t.ends_with('…')) {
        return Some(Stall::Announced);
    }
    None
}

/// Two calls that ask nearly the same thing get the same key: the tool, and the main argument lower-cased with digits
/// and spacing taken out, cut to its start (37 rounds of `Select-String ... QuadJumper.log ...` with a different tail
/// each time were one question asked over and over).
pub fn near_key(name: &str, args: &str) -> String {
    let v: Value = serde_json::from_str(args).unwrap_or(Value::Null);
    let main = match name {
        "run_command" => v["command"].as_str().unwrap_or("").to_string(),
        "read_file" | "list_dir" => format!("{}", v["path"].as_str().unwrap_or("")),
        "search" | "glob" => format!("{} {}", v["pattern"].as_str().unwrap_or(""), v["path"].as_str().unwrap_or("")),
        _ => args.to_string(),
    };
    let norm: String = main.to_lowercase().chars().filter(|c| !c.is_ascii_digit()).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ");
    let keep = if name == "run_command" { 60 } else { 200 };
    format!("{name}:{}", norm.chars().take(keep).collect::<String>())
}

/// Whether a call to another program's tool only reads (so it doesn't count as changing anything).
fn mcp_reads(name: &str, args: Option<&Value>, st: &Value) -> bool {
    let key = args.and_then(|a| crate::mcp::gate(name, a, st).ok()).map(|g| g.2).unwrap_or_default();
    crate::mcp::default_policy_for(name, &key) == "allow"
}

/// Is this reply just the word DONE (the answer to a nudge when there was nothing left to do)?
fn is_done(t: &str) -> bool {
    t.trim().trim_matches(|c: char| !c.is_alphanumeric()).eq_ignore_ascii_case("done")
}

/// Could text that has arrived so far still turn out to be just DONE?
fn may_be_done(t: &str) -> bool {
    let x: String = t.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase();
    t.len() < 12 && "done".starts_with(&x)
}

/// The most characters one tool result may have, for this much room for messages (tokens) and this many calls at once.
fn result_max(room: u64, calls: usize) -> usize {
    let chars = room as usize * 4;
    (chars * RESULT_SHARE / 100).min(chars * ROUND_SHARE / 100 / calls.max(1)).clamp(2_000, 60_000)
}

/// Cut older tool results down when the request has grown past the budget, so each round stays quick to read. Done in
/// one go down to well under the budget, so the provider can keep reusing the start of the request afterwards.
/// `room` is what really fits: if the request is still over that, long arguments of finished calls and then the newest
/// results are shortened as well, oldest first.
fn trim_context(messages: &mut [Value], budget: u64, room: u64) -> bool {
    if approx_tokens(messages) <= budget.min(room) {
        return false;
    }
    let tools_at: Vec<usize> = messages.iter().enumerate().filter(|(_, m)| m["role"] == "tool").map(|(i, _)| i).collect();
    let old = tools_at.len().saturating_sub(KEEP_TOOL_RESULTS);
    let mut cut = false;
    for &i in &tools_at[..old] {
        cut |= shorten(&mut messages[i], 700);
        if approx_tokens(messages) < budget.min(room) * 7 / 10 {
            return cut;
        }
    }
    if approx_tokens(messages) <= room {
        return cut;
    }
    // every call here has run (this is called between rounds): what a file was written with is in the file
    for m in messages.iter_mut() {
        for c in m["tool_calls"].as_array_mut().into_iter().flatten() {
            let args = c["function"]["arguments"].as_str().unwrap_or("").to_string();
            if args.len() > WORK_ARG_MAX {
                c["function"]["arguments"] = json!(short_args(&args));
                cut = true;
            }
        }
    }
    for max in [8_000, 3_000, 700] {
        for &i in &tools_at[old..] {
            if approx_tokens(messages) <= room {
                return cut;
            }
            cut |= shorten(&mut messages[i], max);
        }
    }
    cut
}

/// Cut a tool result to about `max` characters, keeping both ends: the head shows what the result was, the tail often
/// holds the summary or the error.
fn shorten(m: &mut Value, max: usize) -> bool {
    let Some(text) = m["content"].as_str() else { return false };
    let n = text.chars().count();
    if n <= max + 500 {
        return false;
    }
    let (head, tail) = (max * 5 / 7, max * 2 / 7);
    let (h, t): (String, String) = (text.chars().take(head).collect(), text.chars().skip(n - tail).collect());
    m["content"] = json!(format!("{h}\n{t}\n... [cut to save room: {} more characters in the middle -- if you still need this, read just the part you're missing]", n - head - tail));
    true
}

/// The model said the request is too long: get it down to about `target` tokens. Tool results go first, then the
/// oldest messages from before this turn (`own` is where this turn's own begin; it moves along). False when nothing
/// could go.
fn shrink(messages: &mut Vec<Value>, target: u64, own: &mut usize) -> bool {
    let mut cut = trim_context(messages, target, target);
    // the system prompt stays, and the summary of what was compacted
    let first = if messages.get(1).is_some_and(|m| m["content"].as_str().is_some_and(|c| c.starts_with(SUMMARY_MARK))) { 2 } else { 1 };
    while approx_tokens(messages) > target && *own > first {
        // up to where the next exchange starts: a user message, with what stands beside it
        let starts = |i: usize| messages[i]["role"] == "system" || (messages[i]["role"] == "user" && messages[i - 1]["role"] != "system");
        let end = (first + 1..*own).find(|&i| starts(i) && !(messages[i - 1]["role"] == "system")).unwrap_or(*own);
        messages.drain(first..end);
        *own -= end - first;
        cut = true;
    }
    cut
}

/// A string value from JSON that is still arriving: `"key": "abc\ndef` -> ("abc\ndef", false). Escapes are decoded;
/// `complete` says whether the closing quote has arrived.
pub fn partial_json_str(src: &str, key: &str) -> Option<(String, bool)> {
    let pat = format!("\"{key}\"");
    let mut from = 0;
    let start = loop {
        let at = src[from..].find(&pat)? + from;
        let rest = src[at + pat.len()..].trim_start();
        if let Some(r) = rest.strip_prefix(':') {
            let r = r.trim_start();
            if let Some(v) = r.strip_prefix('"') {
                break src.len() - v.len();
            }
        }
        from = at + pat.len();
    };
    let mut out = String::new();
    let mut it = src[start..].chars();
    while let Some(c) = it.next() {
        match c {
            '"' => return Some((out, true)),
            '\\' => match it.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('r') => {}
                Some('b') | Some('f') => {}
                Some('u') => {
                    let hex: String = it.by_ref().take(4).collect();
                    if hex.len() < 4 {
                        break;
                    }
                    if let Some(ch) = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                        out.push(ch);
                    }
                }
                Some(o) => out.push(o),
                None => break,
            },
            o => out.push(o),
        }
    }
    Some((out, false))
}

const CODE_MAX: usize = 300_000;

/// A workspace file's text for the code panel (None if it can't be read or isn't text).
fn file_text(ws: &str, rel: &str) -> Option<String> {
    let p = tools::resolve(ws, rel, false).ok()?;
    let data = std::fs::read(p).ok()?;
    if data.len() > CODE_MAX || data.contains(&0) {
        return None;
    }
    String::from_utf8(data).ok()
}

/// A tool's start event, with what is known in advance about how long it will take (estimate.rs): for a command,
/// the time it is told to wait and what it runs, so its past runs are the ones compared.
fn with_expect(mut ev: Value, name: &str, args: Option<&Value>) -> Value {
    if name == "run_command"
        && let Some(cmd) = args.and_then(|a| a["command"].as_str()) {
        let timeout = args.and_then(|a| a["timeout"].as_u64()).unwrap_or(120).clamp(5, 600);
        let background = args.is_some_and(|a| a["background"] == true);
        ev["expect"] = json!({"floor_ms": crate::estimate::command_floor_ms(cmd, timeout, background),
                              "key": crate::estimate::command_key(cmd), "timeout_ms": timeout * 1000, "background": background});
    }
    ev
}

/// Follows a write_file / edit_file call while its arguments stream in, for the code panel.
#[derive(Default)]
struct LiveCode {
    path: String,
    opened: bool,
    last: Option<Instant>,
    sent_len: usize,
    /// About how many characters of arguments the call will run to: the old file for a rewrite, the replaced text
    /// for an edit (plus the JSON around it).
    expect_chars: Option<usize>,
}

impl LiveCode {
    fn feed(&mut self, tool: &str, args: &str, ws: &str, emit: &Emit) {
        if tool != "write_file" && tool != "edit_file" {
            return;
        }
        let Some((path, true)) = partial_json_str(args, "path") else { return };
        if !self.opened || path != self.path {
            self.path = path.clone();
            self.opened = true;
            self.sent_len = 0;
            let before = file_text(ws, &path);
            if tool == "write_file" {
                // JSON escapes add about a tenth (quotes and newlines escaped)
                self.expect_chars = before.as_ref().map(|t| t.len() * 11 / 10 + path.len() + 40);
            }
            emit(json!({"type": "code", "phase": "open", "tool": tool, "path": path, "content": before}));
        }
        if tool == "edit_file" && self.expect_chars.is_none()
            && let Some((old, true)) = partial_json_str(args, "old_text") {
            // the new text is usually about as long as the old: what has been written plus that much again
            self.expect_chars = Some(args.len() + old.len() * 11 / 10 + 20);
        }
        // a few updates a second is enough to watch it being typed
        if self.last.is_some_and(|t| t.elapsed().as_millis() < 120) || args.len() < self.sent_len + 8 {
            return;
        }
        self.last = Some(Instant::now());
        self.sent_len = args.len();
        if tool == "write_file" {
            if let Some((text, _)) = partial_json_str(args, "content") {
                emit(json!({"type": "code", "phase": "live", "tool": tool, "path": self.path, "content": text}));
            }
        } else {
            let old = partial_json_str(args, "old_text");
            let new = partial_json_str(args, "new_text");
            emit(json!({"type": "code", "phase": "live", "tool": tool, "path": self.path,
                        "old_text": old.as_ref().map(|o| &o.0), "old_complete": old.map(|o| o.1).unwrap_or(false),
                        "new_text": new.map(|n| n.0)}));
        }
    }
}

fn builtin(text: &str, st: &Value, recalled: &[Value], emit: &Emit, images: &[Value], conv: &str, turn: &Arc<turns::Turn>) -> Result<TurnOut, String> {
    let cancel = &turn.cancel;
    let mut client = llm::from_settings(st);
    let main_model = client.model.clone();
    let ws = s(st, &["workspace"]).to_string();
    let ws_for_budget = ws.clone();
    let mut names: Vec<String> = if ws.is_empty() { vec!["remember".into(), "recall".into(), "read_upload".into(), "web_search".into(), "read_page".into(), "system_stats".into()] } else { crate::tool_trait::registry().names() };
    if names.iter().any(|n| n == "screenshot") && shots::find_browser().is_none() {
        names.retain(|n| n != "screenshot");
    }
    #[cfg(feature = "lumi")]
    if !crate::pi::available(st) {
        names.retain(|n| n != crate::pi::NAME);
    }
    if !crate::unity::available(&ws) {
        names.retain(|n| n != crate::unity::NAME);
    }
    if st["_lumi"].is_object() {
        // Lumi's memory is at home: it grows from what's said (lumi_link::said), and her own tools read it
        names.retain(|n| n != "remember" && n != "recall");
    }
    let mut schemas: Vec<Value> = names.iter().filter_map(|n| crate::tool_trait::registry().get(n)).map(|t| t.schema()).collect();
    // tools in other programs (Settings -> Connections); a server that isn't running is just left out this turn
    let connected = crate::mcp::offer(st);
    let mut mcp_missing = connected.missing.clone();
    schemas.extend(connected.schemas);
    // The system prompt and the history are the same from one turn to the next, so the provider can reuse what it
    // already read of them (prefix caching); what memory search found for this message goes just before it instead.
    let h = since_summary(conv, &conversations::summary(conv));
    // this message was saved just now; what stood beside it on an attempt that failed is worked out afresh
    let t = h.last().filter(|m| m["role"] == "user" && m["content"].as_str() == Some(text)).and_then(|m| m["t"].as_f64());
    let mut earlier: Vec<Beside> = beside(conv, &h).into_iter().filter(|b| Some(b.t) != t).collect();
    let (facts, new_facts) = facts_for(st, conv, &mut earlier);
    let mut system = persona::system_prompt_with(st, &ws, &[], false, true, &facts);
    if client.thinks_natively() {
        // these models reason in their own template; a prompted <think> thought breaks them (see llm.rs)
        system = system.replace(persona::THOUGHTS_ADDENDUM, "");
    }
    if names.iter().any(|n| n == "screenshot") {
        system.push_str(SHOT_HINT);
    }
    system.push_str(&connected.prompt);
    let mut messages = vec![json!({"role": "system", "content": system})];
    messages.extend(build_past(&h, &conversations::summary(conv), true, &earlier));
    if messages.last().map(|m| m["content"].as_str() != Some(text)).unwrap_or(true) {
        messages.push(json!({"role": "user", "content": text}));
    }
    // What she already knows about this folder, where the task stands, new facts and what memory search found go next to the
    // message, not into the system prompt, so the start of the request stays the same from turn to turn; they stay
    // there in later requests too (Beside).
    let (project, todo) = if names.iter().any(|n| n == "todo") { project_and_todo(&ws, conv) } else { Default::default() };
    let (kept, now) = beside_new(t.unwrap_or(0.0), &project, &todo, &new_facts, recalled, &earlier, !st["_lumi"].is_object());
    if t.is_some() {
        keep_beside(conv, earlier, kept);
    }
    // where this turn's own messages begin
    let mut own = messages.len() - 1;
    messages.splice(own..own, now);
    let mut seers: Vec<Client> = vec![];
    if !images.is_empty() {
        let (msg, list) = look(text, st, images, emit);
        *messages.last_mut().unwrap() = msg;
        seers = list;
    }
    // everything after this is this turn's own work (kept with the reply for later turns, see work_of)
    let mut turn_start = messages.len();
    // the conversation's id, so tools can find this conversation's browser pane (Browser tab)
    let browser_conv = st["conversation"].as_str().unwrap_or("").to_string();
    let mut ctx = tools::Ctx { workspace: ws, settings: st.clone(), images: vec![], conversation: browser_conv };
    let mut said: Vec<String> = vec![];
    let mut thought: Option<String> = None;
    let mut used: Vec<Value> = vec![];
    let mut shown: Vec<Value> = vec![];
    let mut out_chars = 0usize;
    let mut rounds = 0usize;
    let mut reasoning_all = String::new();
    let mut answered = client.model.clone();
    let mut last_tps: Option<f64> = None;
    events::emit("step", json!({"step": "think"}));
    let max_rounds = st["agent"]["max_rounds"].as_u64().unwrap_or(DEFAULT_MAX_ROUNDS).clamp(4, 200) as usize;
    // tool results are cut down before the request outgrows the model's window (or the budget, if that is smaller)
    // The system prompt and the tool schemas ride along on every request, so reserve them: the budget is what's left.
    let fixed = (persona::system_prompt(st, &ws_for_budget, &[], false, true).len() / 4) as u64
        + schemas.iter().map(|t| t.to_string().len()).sum::<usize>() as u64 / 4;
    let mut room = (context_window(st).saturating_sub(fixed) * 8 / 10).max(2_048);
    let budget = st["agent"]["context_budget"].as_u64().unwrap_or(DEFAULT_CONTEXT_BUDGET).max(8_000);
    // keep going when a reply announces work and stops (only where there are tools to do the work with)
    let auto_continue = settings::b(st, &["agent", "auto_continue"], true) && !ctx.workspace.is_empty();
    let mut nudges = 0usize;
    let mut nudged = false;
    let mut acted = false;
    let mut last_call = (String::new(), 0usize);
    // loop checks: recent calls (near-duplicate keys) since the last change, and steps since anything changed
    let mut recent: std::collections::VecDeque<String> = std::collections::VecDeque::new();
    let mut warned_keys: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let mut since_change = 0usize;
    let mut ran_command = false;
    let mut hit_limit = true;
    for round in 0..max_rounds {
        rounds = round + 1;
        let mut ts = persona::ThoughtStream::default();
        let mut streamed = 0usize;
        let mut phase = "reading";
        let mut last_args_note = 0usize;
        let mut live = LiveCode::default();
        let ws_now = ctx.workspace.clone();
        let after_nudge = std::mem::take(&mut nudged);
        // after a nudge the answer may be just "DONE": hold the first characters back until it's clear
        let mut holding = after_nudge;
        let mut held = String::new();
        // background jobs that ended since the last step: the model hears how, without having to ask
        if round > 0 {
            for note in crate::jobs::finished_notes() {
                messages.push(json!({"role": "user", "content": note}));
            }
        }
        if trim_context(&mut messages, budget, room) {
            sys_log(&format!("agent: cut tool results down (context over {} tokens)", budget.min(room)));
        }
        // a program set up under Connections that wasn't answering when the turn began (the Unreal editor, started or
        // restarted during the turn): check again, so its tools arrive now instead of on the next message
        if round > 0 && !mcp_missing.is_empty() && (std::mem::take(&mut ran_command) || round % 4 == 0) {
            let fresh = crate::mcp::offer(st);
            let have: std::collections::HashSet<String> = schemas.iter().filter_map(|t| t["function"]["name"].as_str().map(String::from)).collect();
            let new: Vec<Value> = fresh.schemas.into_iter().filter(|t| t["function"]["name"].as_str().is_some_and(|n| !have.contains(n))).collect();
            let came: Vec<String> = mcp_missing.iter().filter(|m| !fresh.missing.contains(m)).cloned().collect();
            if !new.is_empty() && !came.is_empty() {
                sys_log(&format!("agent: {} connected mid-turn ({} tools)", came.join(", "), new.len()));
                schemas.extend(new);
                messages.push(json!({"role": "user", "content": format!("[Lumilite: {} is connected now, so its tools are available from this step on. Use them rather than reaching it another way.]", came.join(" and "))}));
            }
            mcp_missing = fresh.missing;
        }
        // what it hasn't read yet, at the speed it reads at: how long before the first word (estimate.rs)
        let context_tokens = approx_tokens(&messages) as usize;
        let unread = crate::estimate::new_tokens(&client.model, context_tokens);
        let mut reading = json!({"type": "phase", "phase": "reading", "why": if after_nudge { "continue" } else if round == 0 { "message" } else { "result" },
                                 "model": client.model, "context_tokens": context_tokens, "new_tokens": unread});
        if let Some(ms) = crate::estimate::reading_ms(&client.model, unread) {
            reading["expect_ms"] = json!(ms);
        }
        emit(reading);
        let asked = Instant::now();
        let first_token: std::cell::Cell<Option<u64>> = std::cell::Cell::new(None);
        let mut speed = Speed::new(crate::local_models::is_local(&client.kind));
        let mut on = |d: Delta| {
            if first_token.get().is_none() && !matches!(d, Delta::Switched(..)) {
                first_token.set(Some(asked.elapsed().as_millis() as u64));
            }
            match d {
            Delta::Output(chars) => {
                if let Some(tps) = speed.add(chars) {
                    emit(json!({"type": "rate", "tps": (tps * 10.0).round() / 10.0}));
                }
            }
            Delta::Text(chunk) => {
                let clean = ts.feed(chunk);
                if clean.is_empty() {
                    if ts.holding() && phase != "thinking" {
                        phase = "thinking";
                        emit(json!({"type": "phase", "phase": "thinking"}));
                    }
                    return;
                }
                let clean = if holding {
                    held.push_str(&clean);
                    if may_be_done(&held) {
                        return;
                    }
                    holding = false;
                    std::mem::take(&mut held)
                } else {
                    clean
                };
                if phase != "replying" {
                    phase = "replying";
                    emit(json!({"type": "phase", "phase": "replying"}));
                }
                emit(json!({"type": "text", "text": clean}));
                out_chars += clean.len();
                streamed += clean.len();
                if streamed >= 40 {
                    events::emit("stream", json!({"chars": streamed}));
                    streamed = 0;
                }
            }
            Delta::Reasoning(chunk) => {
                if phase != "thinking" {
                    phase = "thinking";
                    emit(json!({"type": "phase", "phase": "thinking"}));
                }
                emit(json!({"type": "reasoning", "text": chunk}));
            }
            Delta::Switched(model, why) => {
                phase = "reading";
                emit(json!({"type": "phase", "phase": "reading", "why": "switch", "model": model, "detail": why}));
            }
            Delta::ToolStart(name) => {
                phase = "writing";
                live = LiveCode::default();
                emit(json!({"type": "phase", "phase": "writing", "tool": name}));
            }
            Delta::ToolArgs(name, args) => {
                live.feed(name, args, &ws_now, emit);
                let n = args.len();
                if n >= last_args_note + 200 {
                    last_args_note = n;
                    // how much there is to write, when it can be told: the file being rewritten, or the text an
                    // edit replaces (the bubble turns it into time left at the speed it is writing)
                    let mut w = json!({"type": "phase", "phase": "writing", "chars": n});
                    if let Some(e) = live.expect_chars {
                        w["expect_chars"] = json!(e);
                    }
                    emit(w);
                }
            }
        }};
        let tool_list = Some(&schemas[..]);
        let out = if !seers.is_empty() {
            // The first call of an image turn: try each model that may be able to see it. Whichever answers carries
            // the rest of the turn. If none can, say so in words and carry on in text with the usual model.
            let tried = std::mem::take(&mut seers);
            let mut got: Option<llm::StreamOut> = None;
            let mut why = String::new();
            for c in tried {
                match c.stream(&messages, tool_list, &mut on, cancel) {
                    Ok(o) => {
                        client = c;
                        got = Some(o);
                        break;
                    }
                    Err(e) if vision::worth_retrying(&e) => why = e.message,
                    Err(e) => return Err(e.message),
                }
            }
            match got {
                Some(o) => o,
                None => {
                    *messages.last_mut().unwrap() = json!({"role": "user", "content": format!("{text}{}", vision::could_not(images, &format!("no vision model could look at it ({why})")))});
                    client.stream(&messages, tool_list, &mut on, cancel).map_err(|e| e.message)?
                }
            }
        } else {
            let mut r = client.stream(&messages, tool_list, &mut on, cancel);
            if let Err(e) = &r && e.is_overflow() {
                // the estimate was off (code takes more tokens than prose), or the model was started with a smaller
                // window than the settings say: make it fit with room to spare, and ask once more
                room = (approx_tokens(&messages).min(room) * 6 / 10).max(1_024);
                let before = own;
                if shrink(&mut messages, room, &mut own) {
                    turn_start -= before - own;
                    sys_log(&format!("agent: the request didn't fit in the model's window; cut to about {} tokens and asked again", approx_tokens(&messages)));
                    r = client.stream(&messages, tool_list, &mut on, cancel);
                }
            }
            match r {
                Ok(o) => o,
                Err(LlmError { status: Some(400), message }) if llm::has_images(&messages) => {
                    in_words(&mut messages, &message); // this model won't take pictures after all: carry on in words
                    client.stream(&messages, tool_list, &mut on, cancel).map_err(|e| e.message)?
                }
                Err(e) => return Err(e.message),
            }
        };
        crate::estimate::learn_reading(&client.model, crate::estimate::Read {
            // the answer is part of the next request: count it in, so only what comes after it is new then (as
            // approx_tokens counts it: the text, not the tool calls' arguments)
            approx_now: context_tokens + out.content.len() / 4,
            guessed_new: unread, real_total: out.prompt_total, real_new: out.prompt_new,
            server_tps: out.prompt_per_s, first_token_ms: first_token.get() });
        // this answer's speeds. Writing: the server's own measurement when it gives one (llama.cpp), else what was
        // counted. Reading: only when the server measured it, as the wait for a cloud model is mostly not reading.
        if let Some(tps) = out.tokens_per_s.or_else(|| speed.average()) {
            last_tps = Some((tps * 10.0).round() / 10.0);
            emit(json!({"type": "rate", "tps": last_tps, "final": true, "exact": out.tokens_per_s.is_some(),
                        "read_tps": out.prompt_per_s.map(f64::round), "read_tokens": out.prompt_new}));
        }
        if !out.model.is_empty() {
            answered = out.model.clone();
        }
        if !out.reasoning.trim().is_empty() {
            if !reasoning_all.is_empty() {
                reasoning_all.push_str("\n\n");
            }
            reasoning_all.push_str(out.reasoning.trim());
        }
        let tail = format!("{held}{}", ts.flush());
        let (visible, _) = persona::extract_thought(&out.content);
        let visible = NOTE_RX.replace_all(&visible, "").trim().to_string();
        let said_done = after_nudge && is_done(&visible);
        if !tail.is_empty() && !(after_nudge && is_done(&tail)) {
            emit(json!({"type": "text", "text": tail}));
        }
        if thought.is_none() {
            thought = ts.thought.clone();
        }
        if !visible.is_empty() && !said_done {
            said.push(visible.clone());
        }
        if out.finish == "cancelled" || cancel.load(Ordering::Relaxed) {
            said.push("(stopped)".into());
            hit_limit = false;
            break;
        }
        if out.tool_calls.is_empty() {
            // the user said more while this was being written: answer that before anything else
            let notes = turn.take_notes();
            if !notes.is_empty() {
                hear_notes(&mut messages, Some(&out.content), notes);
                continue;
            }
            // A reply without a tool call ends the turn -- unless it stopped short of what it said it would do.
            let stall = if auto_continue && nudges < NUDGES_MAX && !said_done { stalled(&visible, &out.finish, acted) } else { None };
            // one nudge per stall: if it still doesn't act after being told, it has its reasons (a cut-off may repeat)
            if let Some(stall) = stall.filter(|s| !after_nudge || *s == Stall::CutOff) {
                nudges += 1;
                sys_log(&format!("agent: round {rounds} ended without a tool call ({stall:?}); nudging"));
                let content = if out.content.trim().is_empty() { "(no reply)".to_string() } else { out.content.clone() };
                messages.push(json!({"role": "assistant", "content": content}));
                messages.push(json!({"role": "user", "content": stall.nudge()}));
                nudged = true;
                continue;
            }
            // a job it started still runs (a build it may need, or a server that's meant to): say so once before it stops
            if let Some(note) = crate::jobs::still_running_note() {
                let content = if out.content.trim().is_empty() { "(no reply)".to_string() } else { out.content.clone() };
                messages.push(json!({"role": "assistant", "content": content}));
                messages.push(json!({"role": "user", "content": note}));
                continue;
            }
            // last look before stopping (closes the inbox, so a later message starts a turn of its own)
            let notes = turn.take_or_close();
            if !notes.is_empty() {
                hear_notes(&mut messages, Some(&out.content), notes);
                continue;
            }
            hit_limit = false;
            break;
        }
        messages.push(json!({"role": "assistant", "content": if out.content.is_empty() { Value::Null } else { json!(out.content) },
            "tool_calls": out.tool_calls.iter().map(|c| json!({"id": c.id, "type": "function", "function": {"name": c.name, "arguments": if c.arguments.is_empty() { "{}" } else { &c.arguments }}})).collect::<Vec<_>>()}));
        let mut stopped = false;
        // A round made only of read-only calls (reads, searches, git status...) can run at the same time: they never
        // change anything and share no state. Anything else -- writes, commands, MCP -- runs one at a time, in order,
        // exactly as before. Results are kept in the model's order either way, and the bookkeeping below is unchanged.
        let all_read_only = out.tool_calls.iter().all(|c| tools::is_read_only(&c.name));
        let mut pre: std::collections::HashMap<String, (bool, String)> = std::collections::HashMap::new(); // call id -> result
        if all_read_only && out.tool_calls.len() > 1 {
            // start cards first, in order, so the UI shows them the way the model asked
            for c in &out.tool_calls {
                let args: Option<Value> = serde_json::from_str::<Value>(if c.arguments.trim().is_empty() { "{}" } else { &c.arguments }).ok().filter(Value::is_object);
                let summary = args.as_ref().map(|a| tools::summary(&c.name, a, &ctx)).unwrap_or_else(|| c.name.clone());
                emit(with_expect(json!({"type": "tool", "phase": "start", "id": c.id, "name": c.name, "summary": summary}), &c.name, args.as_ref()));
            }
            let handles: Vec<_> = out
                .tool_calls
                .iter()
                .map(|c| {
                    let (name, id, args) = (c.name.clone(), c.id.clone(), c.arguments.clone());
                    let (mut ctx, wturn) = (ctx.clone(), turn.clone());
                    std::thread::spawn(move || {
                        turns::enter(Some(wturn)); // the worker needs the turn: approvals and paths are per-turn
                        let args: Option<Value> = serde_json::from_str::<Value>(if args.trim().is_empty() { "{}" } else { &args }).ok().filter(Value::is_object);
                        let r = match &args {
                            Some(a) => {
                                events::emit("tool", json!({"phase": "start", "name": name}));
                                let t0 = Instant::now();
                                let r = tools::call(&name, a, &mut ctx);
                                events::emit("tool", json!({"phase": "end", "name": name, "ok": r.0, "ms": t0.elapsed().as_millis() as u64}));
                                r
                            }
                            None => (false, "Failed: the arguments weren't valid JSON.".to_string()),
                        };
                        (id, r)
                    })
                })
                .collect();
            for h in handles {
                if let Ok((id, r)) = h.join() {
                    pre.insert(id, r);
                }
                // a crashed worker is reported by the loop below as a normal failure
            }
            turns::enter(Some(turn.clone()));
        }
        for c in &out.tool_calls {
            let args: Option<Value> = serde_json::from_str::<Value>(if c.arguments.trim().is_empty() { "{}" } else { &c.arguments }).ok().filter(Value::is_object);
            let t0 = Instant::now();
            crate::approvals::take_waited_ms();
            let mut summary = c.name.clone();
            let (ok, mut result) = if let Some(r) = pre.remove(&c.id) {
                r // already ran in parallel
            } else {
                match &args {
                    None => {
                        emit(json!({"type": "tool", "phase": "start", "id": c.id, "name": c.name, "summary": c.name}));
                        if out.finish == "length" {
                            (false, "Failed: your reply hit the output limit and this call was cut off before its arguments were complete, so nothing was done. \
Write big files in parts: write_file the first part, then add the rest with edit_file.".to_string())
                        } else {
                            (false, "Failed: the arguments weren't valid JSON.".to_string())
                        }
                    }
                    Some(a) => {
                        summary = tools::summary(&c.name, a, &ctx);
                        if !all_read_only || out.tool_calls.len() == 1 {
                            emit(with_expect(json!({"type": "tool", "phase": "start", "id": c.id, "name": c.name, "summary": summary}), &c.name, Some(a)));
                        }
                        // the code panel shows the whole proposed change (also while it waits for your approval)
                        LiveCode::default().feed(&c.name, &c.arguments, &ctx.workspace, emit);
                        if !tools::is_read_only(&c.name) {
                            // a command or a change can take a while (or hang): note what is under way first
                            save_progress(conv, turn, &said, &used, Some(&summary), &reasoning_all, &thought);
                        }
                        events::emit("tool", json!({"phase": "start", "name": c.name}));
                        let r = tools::call(&c.name, a, &mut ctx);
                        events::emit("tool", json!({"phase": "end", "name": c.name, "ok": r.0, "ms": (t0.elapsed().as_millis() as u64).saturating_sub(crate::approvals::peek_waited_ms())}));
                        r
                    }
                }
            };
            // a result takes a share of the model's window, never most of it
            result = tools::fit(&c.name, args.as_ref().unwrap_or(&Value::Null), &result, result_max(room, out.tool_calls.len()));
            used.push(json!({"name": c.name, "ok": ok, "summary": summary}));
            if ok && (ACTS.contains(&c.name.as_str()) || crate::mcp::is_mcp(&c.name)) {
                acted = true;
            }
            // the same call again and again gets the same answer: say so, so it tries something else
            let sig = format!("{}\u{0}{}", c.name, c.arguments);
            last_call = if last_call.0 == sig { (sig, last_call.1 + 1) } else { (sig, 1) };
            if last_call.1 >= 3 {
                result.push_str(&format!("\n\n[Lumilite: that is the same call, with the same arguments, {} times in a row. Doing it again won't change anything: try a different approach, or tell your user what's in the way.]", last_call.1));
            }
            if c.name == "run_command" {
                ran_command = true;
            }
            let changed = ok && (matches!(c.name.as_str(), "write_file" | "edit_file" | "delete_file" | "git_commit")
                || (crate::mcp::is_mcp(&c.name) && !mcp_reads(&c.name, args.as_ref(), &ctx.settings)));
            if changed {
                recent.clear();
                warned_keys.clear();
                since_change = 0;
            } else {
                let key = near_key(&c.name, &c.arguments);
                recent.push_back(key.clone());
                if recent.len() > LOOP_WINDOW {
                    recent.pop_front();
                }
                let n = recent.iter().filter(|k| **k == key).count();
                if n >= LOOP_SAME && warned_keys.get(&key).is_none_or(|w| n >= w + 2) && last_call.1 < 3 {
                    warned_keys.insert(key, n);
                    result.push_str(&format!("\n\n[Lumilite: that is nearly the same {} as {} of your last {} calls. Asking again in a slightly different way won't tell you much more. Use what you already have: make the change, or try a different kind of step (one search with context lines, a different file, a build), or tell your user what's in the way.]", c.name, n - 1, recent.len() - 1));
                }
            }
            // the code panel: what was just read or changed
            if let Some(path) = args.as_ref().and_then(|a| a["path"].as_str()) {
                let phase = match c.name.as_str() {
                    "write_file" | "edit_file" => Some("done"),
                    "read_file" => Some("read"),
                    _ => None,
                };
                if let Some(phase) = phase.filter(|_| ok) {
                    emit(json!({"type": "code", "phase": phase, "tool": c.name, "path": path, "content": file_text(&ctx.workspace, path),
                                "start_line": args.as_ref().and_then(|a| a["start_line"].as_u64())}));
                }
            }
            let new: Vec<Value> = std::mem::take(&mut ctx.images);
            let mut end = json!({"type": "tool", "phase": "end", "id": c.id, "name": c.name, "ok": ok,
                                 "output": result.chars().take(4000).collect::<String>(),
                                 // the time it took, not the time it waited for your approval
                                 "ms": (t0.elapsed().as_millis() as u64).saturating_sub(crate::approvals::take_waited_ms())});
            if let Some(last) = new.last() {
                end["image"] = last["id"].clone();
            }
            shown.extend(new);
            emit(end);
            messages.push(json!({"role": "tool", "tool_call_id": c.id, "content": result}));
            if cancel.load(Ordering::Relaxed) {
                stopped = true;
                break;
            }
        }
        if stopped {
            said.push("(stopped)".into());
            hit_limit = false;
            break;
        }
        since_change += 1;
        if since_change >= LOOK_STREAK && since_change % LOOK_STREAK == 0 {
            if let Some(last) = messages.last_mut().filter(|m| m["role"] == "tool") {
                let note = format!("\n\n[Lumilite: {since_change} steps in a row without changing anything. If you know enough, make the change now. If your user only asked you to look into something, give them your answer. If something is blocking you, say what. Keep what you found in todo / project_notes so it isn't lost.]");
                let text = format!("{}{note}", last["content"].as_str().unwrap_or(""));
                last["content"] = json!(text);
            }
        }
        save_progress(conv, turn, &said, &used, None, &reasoning_all, &thought);
        // pictures taken this round go in after all the tool results, as the next messages
        let sees = client.model != main_model || vision::chat_model_sees(st);
        for img in shown.drain(..) {
            messages.push(show(&img, st, sees));
        }
        keep_latest_shots(&mut messages);
        // anything the user sent meanwhile goes in now, after this round's results, so the next round sees it
        hear_notes(&mut messages, None, turn.take_notes());
    }
    if hit_limit {
        trim_context(&mut messages, budget, room);
        // out of steps: one last reply without tools, so the user hears where things stand instead of silence
        messages.push(json!({"role": "user", "content": format!("[Lumilite: that was the last tool step allowed for one message ({max_rounds}). Don't call any more tools. \
In a few short sentences, tell your user what you did, what you checked, and what is left to do.]")}));
        emit(json!({"type": "phase", "phase": "reading", "why": "continue", "model": client.model, "context_tokens": approx_tokens(&messages)}));
        let mut ts = persona::ThoughtStream::default();
        let mut first = true;
        let r = client.stream(&messages, Some(&schemas[..]), &mut |d| {
            if let Delta::Text(chunk) = d {
                let clean = ts.feed(chunk);
                if !clean.is_empty() {
                    if first {
                        emit(json!({"type": "phase", "phase": "replying"}));
                        first = false;
                    }
                    emit(json!({"type": "text", "text": clean}));
                }
            }
        }, cancel);
        let tail = ts.flush();
        if !tail.is_empty() {
            emit(json!({"type": "text", "text": tail}));
        }
        match r.map(|o| NOTE_RX.replace_all(&persona::extract_thought(&o.content).0, "").trim().to_string()) {
            Ok(summary) if !summary.is_empty() => said.push(summary),
            _ => {
                let note = "(I hit my limit of tool steps for one message -- tell me to carry on if you want more.)";
                said.push(note.into());
                emit(json!({"type": "text", "text": format!("\n\n{note}")}));
            }
        }
    }
    let mut stats = json!({"model": answered, "rounds": rounds, "context_tokens": approx_tokens(&messages), "reply_tokens": out_chars / 4,
                           "context_limit": context_window(st), "tokens_per_s": last_tps});
    stats["_work"] = json!(work_of(&messages[turn_start.min(messages.len())..]));
    if !reasoning_all.is_empty() {
        stats["_reasoning"] = json!(reasoning_all.chars().take(20_000).collect::<String>());
    }
    Ok((said.join("\n\n").trim().to_string(), thought, json!(used), stats))
}

#[cfg(test)]
mod tests {
    use super::{Beside, approx_tokens, beside_new, split_facts, build_past, result_max, shrink, SUMMARY_MARK, choose_work, near_key, work_of, KEEP_MIN, NIM_WINDOW, Stall, context_window, partial_json_str, split_for_compaction, stalled, strip_think, tool_note, trim_context, DEFAULT_WINDOW};

    #[test]
    fn context_window_sources() {
        assert_eq!(context_window(&json!({"provider": {"kind": "nim"}})), NIM_WINDOW, "NIM always gets its full 128K window");
        assert_eq!(context_window(&json!({"provider": {"kind": "local"}, "local": {"chat": {"ctx": 16384}}})), 16384);
        assert_eq!(context_window(&json!({"provider": {"kind": "local", "context_window": 8192}, "local": {"chat": {"ctx": 16384}}})), 8192);
        assert_eq!(context_window(&json!({"provider": {"kind": "ollama", "context_window": 0}})), DEFAULT_WINDOW, "0 = automatic");
    }

    #[test]
    fn compaction_keeps_the_newest_messages() {
        let m = |n: usize| json!({"role": "user", "content": "x".repeat(n * 4)});
        // 10 messages of 1000 tokens; room for 3500 tokens: the newest 4 stay (KEEP_MIN), 6 are summarized
        let msgs: Vec<_> = (0..10).map(|_| m(1000)).collect();
        assert_eq!(split_for_compaction(&msgs, 3500), 6);
        // plenty of room: the newest ones that fit stay, never fewer than KEEP_MIN
        assert_eq!(split_for_compaction(&msgs, 6500), 4);
        assert_eq!(split_for_compaction(&msgs, 0), 10 - KEEP_MIN);
        assert_eq!(split_for_compaction(&msgs[..3], 0), 0, "too few to compact");
    }

    #[test]
    fn think_blocks_are_dropped_from_a_summary() {
        assert_eq!(strip_think("<think>hmm</think>The user wants X."), "The user wants X.");
        assert_eq!(strip_think("Notes.<think>cut off"), "Notes.");
    }
    use serde_json::{json, Value};

    #[test]
    fn stalls_are_caught() {
        // real replies that ended a turn with nothing done
        assert_eq!(stalled("Let me look at the actual mouth code to see what's still letting it hang open.\n\nLet me read both files to see what's actually in there now.", "stop", false), Some(Stall::Announced));
        assert_eq!(stalled("Working tree is clean — let me check the current state of the mouth code to see what's actually there now.", "stop", false), Some(Stall::Announced));
        assert_eq!(stalled("Found it. The gate threshold is too low. I'll add hysteresis and speed up the close.", "stop", false), Some(Stall::Announced));
        assert_eq!(stalled("Checking the file now.", "stop", false), Some(Stall::Announced));
        assert_eq!(stalled("Here's the plan:", "stop", false), Some(Stall::Announced));
        assert_eq!(stalled("Let me read src/room.js", "stop", false), Some(Stall::Announced));
        assert_eq!(stalled("I've fixed the gate in avatar_anim.js. Refresh and try it.", "stop", false), Some(Stall::Claimed));
        assert_eq!(stalled("", "stop", false), Some(Stall::Empty));
        assert_eq!(stalled("The function returns", "length", false), Some(Stall::CutOff));
        // real endings that are fine
        assert_eq!(stalled("I've fixed the gate in avatar_anim.js. Refresh and try it.", "stop", true), None);
        assert_eq!(stalled("What's still off — is it hanging open between words, or snapping shut too hard?", "stop", false), None);
        assert_eq!(stalled("Running smooth, thanks. How are things on your end?", "stop", false), None);
        assert_eq!(stalled("Done. The mouth closes between words now. Let me know how it looks.", "stop", true), None);
        assert_eq!(stalled("Refresh and talk again. Tell me if it still sags.", "stop", true), None);
        assert_eq!(stalled("Sure, here's a quick test. One two three. Testing, testing.", "stop", false), None);
    }

    #[test]
    fn earlier_tools_are_noted() {
        let n = tool_note(&json!([{"name": "read_file", "ok": true, "summary": "read static/a.js"}, {"name": "edit_file", "ok": false, "summary": "edit static/a.js"}])).unwrap();
        assert_eq!(n, "[tools used for this reply: read static/a.js; edit static/a.js (failed)]");
        assert!(tool_note(&json!([])).is_none());
        assert!(tool_note(&json!(null)).is_none());
        // saved progress of a turn that was cut off: the step under way is marked as such
        let n = tool_note(&json!([{"name": "", "summary": "run: npm run dev", "running": true}])).unwrap();
        assert_eq!(n, "[tools used for this reply: run: npm run dev (still running when the turn was cut off)]");
    }

    #[test]
    fn old_tool_results_are_cut_when_over_budget() {
        let big = "x".repeat(40_000);
        let mut m = vec![json!({"role": "system", "content": "hi"})];
        for i in 0..10 {
            m.push(json!({"role": "tool", "tool_call_id": format!("c{i}"), "content": big}));
        }
        assert!(trim_context(&mut m, 60_000, 100_000));
        assert!(m[1]["content"].as_str().unwrap().len() < 1000, "the oldest result is cut");
        assert_eq!(m[10]["content"].as_str().unwrap().len(), 40_000, "the newest results stay whole");
        let mut small = vec![json!({"role": "tool", "content": "short"})];
        assert!(!trim_context(&mut small, 60_000, 60_000));
    }

    #[test]
    fn a_small_window_cuts_the_newest_results_last() {
        // three files read at once, 20,000 characters each: 15,000 tokens for a window with room for 6,000
        let call = |i: usize| json!({"role": "assistant", "content": null, "tool_calls": [{"id": format!("c{i}"), "type": "function",
            "function": {"name": "write_file", "arguments": json!({"path": "a", "content": "w".repeat(3000)}).to_string()}}]});
        let mut m = vec![json!({"role": "system", "content": "hi"}), json!({"role": "user", "content": "go"})];
        for i in 0..3 {
            m.push(call(i));
            m.push(json!({"role": "tool", "tool_call_id": format!("c{i}"), "content": "r".repeat(20_000)}));
        }
        assert!(trim_context(&mut m, 100_000, 6_000));
        assert!(approx_tokens(&m) <= 6_000, "{}", approx_tokens(&m));
        let len = |i: usize| m[i]["content"].as_str().unwrap().len();
        assert!(len(3) <= len(7) && len(7) >= 3_000, "the newest is cut the least: {} {} {}", len(3), len(5), len(7));
        assert!(m[2]["tool_calls"][0]["function"]["arguments"].as_str().unwrap().len() < 800, "what was written is in the file");
        assert_eq!(m[1]["content"], "go");
        // one result's share: about a third of a 16K window's room, everything for a big one, less when several come at once
        assert_eq!(result_max(8_000, 1), 11_200);
        assert_eq!(result_max(8_000, 6), 3_200);
        assert_eq!(result_max(100_000, 1), 60_000);
    }

    #[test]
    fn a_fact_saved_half_way_leaves_the_start_of_the_request_alone() {
        let f = |t: &[&str]| t.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let mut earlier = vec![];
        let (base, new) = split_facts(None, &f(&["likes tea"]), &f(&["likes tea"]), &mut earlier);
        assert_eq!((&base, new.len()), (&f(&["likes tea"]), 0), "a conversation opens with what is known");
        // saved during the first exchange: beside the next message, once, and not in the system prompt
        let now = f(&["likes tea", "codeword pepper"]);
        let (base, new) = split_facts(Some(&base), &now, &now, &mut earlier);
        assert_eq!((&base, &new), (&f(&["likes tea"]), &f(&["codeword pepper"])));
        let (b, sent) = beside_new(3.0, "", "", &new, &[], &[], true);
        assert!(sent.len() == 1 && sent[0]["content"].as_str().unwrap().ends_with("- codeword pepper") && b.blocks == sent);
        earlier.push(b);
        assert_eq!(split_facts(Some(&base), &now, &now, &mut earlier), (base.clone(), vec![]), "told already");
        // pushed out of the newest ones but still a memory: the prompt keeps it
        let newer = f(&["codeword pepper"]);
        assert_eq!(split_facts(Some(&base), &newer, &now, &mut earlier).0, base);
        // the message that brought it was dropped from the conversation: told again
        assert_eq!(split_facts(Some(&base), &now, &now, &mut []).1, f(&["codeword pepper"]));
        // forgotten, from either place: nothing of it is sent again
        let left = f(&["likes tea"]);
        assert_eq!(split_facts(Some(&base), &left, &left, &mut earlier), (left.clone(), vec![]));
        assert!(earlier[0].blocks.is_empty() && earlier[0].facts.is_empty());
        assert_eq!(split_facts(Some(&left), &[], &[], &mut []), (vec![], vec![]));
    }

    #[test]
    fn an_overflow_drops_the_oldest_exchanges_whole() {
        let mut m = vec![json!({"role": "system", "content": "you are"}), json!({"role": "system", "content": format!("{SUMMARY_MARK}notes]")})];
        for i in 0..6 {
            m.push(json!({"role": "system", "content": format!("beside {i}")}));
            m.push(json!({"role": "user", "content": format!("q{i} {}", "x".repeat(2000))}));
            m.push(json!({"role": "assistant", "content": null, "tool_calls": [{"id": "a", "function": {"name": "f", "arguments": "{}"}}]}));
            m.push(json!({"role": "tool", "tool_call_id": "a", "content": "short"}));
            m.push(json!({"role": "assistant", "content": "y".repeat(2000)}));
        }
        let mut own = m.len();
        m.push(json!({"role": "system", "content": "beside now"}));
        m.push(json!({"role": "user", "content": "now"}));
        let now_at = own;
        assert!(shrink(&mut m, 2_500, &mut own));
        assert!(approx_tokens(&m) <= 2_500);
        assert!(own < now_at && own > 2, "some of the history is left");
        assert_eq!(m[own]["content"], "beside now");
        assert_eq!(m.last().unwrap()["content"], "now");
        assert!(m[1]["content"].as_str().unwrap().starts_with(SUMMARY_MARK));
        assert!(m[2]["content"].as_str().unwrap().starts_with("beside ") && m[3]["role"] == "user", "cut where an exchange starts");
        // nothing left to give
        let mut bare = vec![json!({"role": "system", "content": "x".repeat(9000)}), json!({"role": "user", "content": "hi"})];
        assert!(!shrink(&mut bare, 100, &mut 1));
    }

    #[test]
    fn the_start_of_a_request_stays_the_same_in_the_next_turn() {
        let sys = json!({"role": "system", "content": "you are"});
        let none = Value::Null;
        let build = |h: &[Value], earlier: &[Beside], b: Vec<Value>| {
            let mut m = vec![sys.clone()];
            m.extend(build_past(h, &none, true, earlier));
            let at = m.len() - 1;
            m.splice(at..at, b);
            m
        };
        let common = |a: &[Value], b: &[Value]| a.iter().zip(b).take_while(|(x, y)| x == y).count();
        let count = |m: &[Value], what: &str| m.iter().filter(|x| x["content"].as_str().is_some_and(|c| c.contains(what))).count();
        let found = |n: &str| json!({"node": format!("kb:{n}"), "store": "kb", "title": n, "text": format!("about {n}")});

        let mut h = vec![json!({"role": "user", "content": "first", "t": 1.0})];
        let (b1, now) = beside_new(1.0, "PROJECT", "[ ] one", &[], &[found("lenses")], &[], true);
        let r1 = build(&h, &[], now);
        assert_eq!(r1.len(), 5, "system, project, to-do, recalled, message");
        assert_eq!(r1.last().unwrap()["content"], "first");

        h.push(json!({"role": "assistant", "content": "reply", "t": 2.0}));
        h.push(json!({"role": "user", "content": "second", "t": 3.0}));
        let earlier = vec![b1];
        let (b2, now) = beside_new(3.0, "PROJECT", "[x] one", &[], &[found("mirrors")], &earlier, true);
        let r2 = build(&h, &earlier, now);
        // everything the first request held is the start of the second; without Beside only the system prompt was
        assert_eq!(common(&r1, &r2), r1.len());
        assert_eq!(common(&r1, &build(&h, &[], vec![])), 1);
        assert_eq!(count(&r2, "PROJECT"), 1, "what hasn't changed isn't sent twice");
        assert_eq!((count(&r2, "[ ] one"), count(&r2, "[x] one"), count(&r2, "about mirrors")), (1, 1, 1));
        assert_eq!(r2.last().unwrap()["content"], "second");
        assert_eq!(earlier[0].nodes, ["kb:lenses"]);

        // the notes changed and the list was cleared: the new ones come after the old, next to the message
        h.push(json!({"role": "assistant", "content": "reply", "t": 4.0}));
        h.push(json!({"role": "user", "content": "third", "t": 5.0}));
        let earlier = vec![earlier[0].clone(), b2];
        let (_, now) = beside_new(5.0, "PROJECT v2", "", &[], &[], &earlier, true);
        let r3 = build(&h, &earlier, now);
        assert_eq!(common(&r2, &r3), r2.len());
        assert!(r3[r3.len() - 3]["content"].as_str().unwrap().contains("it replaces the one before)\nPROJECT v2"));
        assert!(r3[r3.len() - 2]["content"].as_str().unwrap().contains("empty now"));

        // compacted: the first exchange is gone, and the project text with it, so it goes in again
        let (later, left) = (&h[2..], &earlier[1..]);
        let (_, now) = beside_new(5.0, "PROJECT", "[x] one", &[], &[], left, true);
        let r4 = build(later, left, now);
        assert_eq!((count(&r4, "PROJECT"), count(&r4, "[x] one")), (1, 1));
        // Lumi's own context is only for the moment: in this request, not in later ones
        let (b, now) = beside_new(5.0, "", "", &[], &[found("x")], &[], false);
        assert!(now.len() == 1 && b.blocks.is_empty() && b.nodes.is_empty());
    }

    #[test]
    fn work_keeps_answered_calls_and_shortens_big_arguments() {
        let big = "x".repeat(5000);
        let msgs = vec![
            json!({"role": "assistant", "content": "reading", "tool_calls": [
                {"id": "a", "type": "function", "function": {"name": "write_file", "arguments": json!({"path": "a.txt", "content": big}).to_string()}},
                {"id": "b", "type": "function", "function": {"name": "read_file", "arguments": "{\"path\": \"b\"}"}}]}),
            json!({"role": "tool", "tool_call_id": "a", "content": "Created a.txt"}),
            json!({"role": "user", "content": "[Lumilite: a nudge]"}),
        ];
        let w = work_of(&msgs);
        assert_eq!(w.len(), 2, "{w:?}");
        let calls = w[0]["tool_calls"].as_array().unwrap();
        assert_eq!(calls.len(), 1, "the call that never got a result is left out");
        let args: Value = serde_json::from_str(calls[0]["function"]["arguments"].as_str().unwrap()).unwrap();
        assert!(args["content"].as_str().unwrap().len() < 600 && args["path"] == "a.txt");
        assert!(w[0]["content"].is_null());
    }

    #[test]
    fn older_work_is_trimmed_and_the_oldest_dropped_past_the_budget() {
        let turn = |n: usize| {
            json!({"role": "assistant", "content": "ok", "work": [
                {"role": "assistant", "content": null, "tool_calls": [{"id": "x", "type": "function", "function": {"name": "read_file", "arguments": "{}"}}]},
                {"role": "tool", "tool_call_id": "x", "content": "y".repeat(n)}]})
        };
        let h = vec![json!({"role": "user", "content": "q"}), turn(7000), turn(7000), turn(7000), turn(7000)];
        let c = choose_work(&h);
        assert!(c[0].is_none());
        let len = |i: usize| c[i].as_ref().unwrap()[1]["content"].as_str().unwrap().len();
        assert_eq!(len(4), 7000);
        assert_eq!(len(3), 7000);
        assert!(len(2) < 1000 && len(1) < 1000, "older turns are cut to head and tail");
        // a history bigger than the budget keeps only the newest work
        let huge: Vec<Value> = (0..300).map(|_| turn(7900)).collect();
        let c = choose_work(&huge);
        assert!(c[299].is_some() && c[0].is_none());
    }

    #[test]
    fn near_duplicate_commands_share_a_key() {
        let a = near_key("run_command", r#"{"command": "Select-String -Path C:\\p\\Saved\\Logs\\QuadJumper.log -Pattern \"Blueprint Runtime Error\" | Select-Object -First 1"}"#);
        let b = near_key("run_command", r#"{"command": "Select-String -Path C:\\p\\Saved\\Logs\\QuadJumper.log -Pattern \"Blueprint Runtime Error\" | ForEach-Object { $_.Line }"}"#);
        assert_eq!(a, b);
        assert_ne!(near_key("read_file", r#"{"path": "a.rs"}"#), near_key("read_file", r#"{"path": "b.rs"}"#));
        assert_eq!(near_key("read_file", r#"{"path": "a.rs", "start_line": 10}"#), near_key("read_file", r#"{"path": "a.rs", "start_line": 400}"#));
    }

    #[test]
    fn partial_strings() {
        assert_eq!(partial_json_str(r#"{"path": "a/b.rs", "content": "fn x() {\n  \"hi"#, "content"), Some(("fn x() {\n  \"hi".into(), false)));
        assert_eq!(partial_json_str(r#"{"path":"a/b.rs","#, "path"), Some(("a/b.rs".into(), true)));
        assert_eq!(partial_json_str(r#"{"pa"#, "path"), None);
    }
}

pub fn reflect_now() -> Value {
    let st = settings::load();
    let h = mind_store::history();
    let recent = h[h.len().saturating_sub(20)..].to_vec();
    let client = llm::from_settings(&st);
    let out = persona::evolve(&st, &recent, |p| client.complete(p, 3000, 0.6).map_err(|e| e.message));
    if out["error"].is_null() {
        crate::reflect::clear_due(); // the one that was waiting has just been done
    }
    out
}
