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
use crate::{conversations, events, hermes, mind_store, persona, settings, shots, tools, uploads, vision};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

pub const MAX_TOOL_ROUNDS: usize = 24;
const HISTORY_TURNS: usize = 30;
const SHOT_MARK: &str = "[Screenshot] ";
const SHOTS_KEPT: usize = 2;
const SHOT_HINT: &str = "\n\nYou can take a screenshot of a localhost page or a workspace HTML/SVG/image file and look at it. \
After you change something people look at, take one and check it before you say it's done.";

static TURN: Mutex<()> = Mutex::new(());
pub static CANCEL: AtomicBool = AtomicBool::new(false);
static SINCE_EVOLVE: AtomicUsize = AtomicUsize::new(0);

pub type Emit = Arc<dyn Fn(Value) + Send + Sync>;

/// Is a turn running right now?
pub fn busy() -> bool {
    TURN.try_lock().is_err()
}

pub fn cancel() {
    CANCEL.store(true, Ordering::Relaxed);
    MANAGER.cancel_all();
}

fn past(conv: &str) -> Vec<Value> {
    let h = conversations::messages(conv);
    h[h.len().saturating_sub(HISTORY_TURNS)..]
        .iter()
        .filter(|m| matches!(m["role"].as_str(), Some("user" | "assistant")) && m["content"].as_str().is_some_and(|c| !c.is_empty()))
        .map(|m| json!({"role": m["role"], "content": m["content"]}))
        .collect()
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

/// Run one turn, calling emit(event) as things happen. Returns the reply. One turn at a time.
pub fn run_turn(text: &str, emit: Emit, attachments: &[String]) -> Result<String, String> {
    let _guard = TURN.try_lock().map_err(|_| "Still working on the last message.".to_string())?;
    CANCEL.store(false, Ordering::Relaxed);
    let st = settings::load();
    let started = Instant::now();
    // the conversation this turn belongs to: its reply goes there even if the user switches mid-turn
    let conv = conversations::active_id();
    {
        let e = emit.clone();
        MANAGER.set_listener(Some(Arc::new(move |req: Value| {
            let mut ev = json!({"type": "approval"});
            if let Some(o) = req.as_object() {
                for (k, v) in o {
                    ev[k] = v.clone();
                }
            }
            e(ev);
        })));
    }
    events::emit("hear", json!({"source": "chat"}));
    let recalled = mind_store::recall(text, 6, true);
    let files: Vec<Value> = attachments.iter().take(uploads::MAX_FILES).filter_map(|i| uploads::describe(i)).collect();
    let mut text = format!("{text}{}", uploads::build_message_text(&files));
    let mut entry = json!({"role": "user", "content": text});
    if !files.is_empty() {
        entry["attachments"] = json!(files);
    }
    conversations::append(&conv, entry);
    let images: Vec<Value> = files.iter().filter(|f| f["kind"] == "image").cloned().collect();

    let result = if s(&st, &["engine"]) == "hermes" {
        if !images.is_empty() {
            text.push_str(&vision::could_not(&images, "images can't be passed to Hermes yet. Switch to the built-in engine in Settings -> Brain to look at images."));
        }
        // Hermes sessions aren't reused between turns, so the recent transcript has to go in with the message
        let hist = past(&conv)
            .iter()
            .filter(|m| m["content"].as_str() != Some(text.as_str())) // the current message is appended below
            .filter_map(|m| {
                let c = m["content"].as_str()?;
                let role = if m["role"] == "user" { "the user" } else { "you" };
                Some(format!("{role}: {}", c.chars().take(2000).collect::<String>()))
            })
            .collect::<Vec<_>>()
            .join("\n\n");
        hermes::run(&text, &hist, &st, &recalled, &emit, &CANCEL).map(|(r, t, u)| (r, t, u, Value::Null))
    } else {
        builtin(&text, &st, &recalled, &emit, &images, &conv)
    };
    MANAGER.set_listener(None);
    match result {
        Ok((reply, thought, used, mut stats)) => {
            let reasoning = stats.as_object_mut().and_then(|o| o.remove("_reasoning"));
            if let Some(t) = &thought {
                mind_store::add_thought(t, "reply");
                emit(json!({"type": "thought", "text": t}));
            }
            conversations::append(&conv, json!({"role": "assistant", "content": reply, "thought": thought, "tools": used, "reasoning": reasoning,
                                              "took": (started.elapsed().as_secs_f64() * 10.0).round() / 10.0}));
            let mut stats = if stats.is_object() { stats } else { json!({}) };
            stats["seconds"] = json!((started.elapsed().as_secs_f64() * 10.0).round() / 10.0);
            stats["tools"] = json!(used.as_array().map(|a| a.len()).unwrap_or(0));
            emit(json!({"type": "done", "reply": reply, "stats": stats}));
            maybe_evolve(&st);
            Ok(reply)
        }
        Err(e) => {
            emit(json!({"type": "error", "message": e}));
            Ok(String::new())
        }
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

/// Follows a write_file / edit_file call while its arguments stream in, for the code panel.
#[derive(Default)]
struct LiveCode {
    path: String,
    opened: bool,
    last: Option<Instant>,
    sent_len: usize,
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
            emit(json!({"type": "code", "phase": "open", "tool": tool, "path": path, "content": file_text(ws, &path)}));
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

fn builtin(text: &str, st: &Value, recalled: &[Value], emit: &Emit, images: &[Value], conv: &str) -> Result<TurnOut, String> {
    let mut client = llm::from_settings(st);
    let main_model = client.model.clone();
    let ws = s(st, &["workspace"]).to_string();
    let mut names: Vec<&str> = if ws.is_empty() { vec!["remember", "recall", "read_upload"] } else { tools::NAMES.to_vec() };
    if names.contains(&"screenshot") && shots::find_browser().is_none() {
        names.retain(|n| *n != "screenshot");
    }
    let schemas = tools::schemas(&names);
    // The system prompt and the history are the same from one turn to the next, so the provider can reuse what it
    // already read of them (prefix caching); what memory search found for this message goes just before it instead.
    let mut system = persona::system_prompt(st, &ws, &[], false, true);
    if client.thinks_natively() {
        // these models reason in their own template; a prompted <think> thought breaks them (see llm.rs)
        system = system.replace(persona::THOUGHTS_ADDENDUM, "");
    }
    if names.contains(&"screenshot") {
        system.push_str(SHOT_HINT);
    }
    let mut messages = vec![json!({"role": "system", "content": system})];
    messages.extend(past(conv));
    if messages.last().map(|m| m["content"].as_str() != Some(text)).unwrap_or(true) {
        messages.push(json!({"role": "user", "content": text}));
    }
    if let Some(r) = persona::recalled_block(recalled, false) {
        let at = messages.len() - 1;
        messages.insert(at, json!({"role": "system", "content": format!("[Background you're recalling for the next message -- not something just said to you.]\n{r}")}));
    }
    let mut seers: Vec<Client> = vec![];
    if !images.is_empty() {
        let (msg, list) = look(text, st, images, emit);
        *messages.last_mut().unwrap() = msg;
        seers = list;
    }
    let mut ctx = tools::Ctx { workspace: ws, settings: st.clone(), images: vec![] };
    let mut said: Vec<String> = vec![];
    let mut thought: Option<String> = None;
    let mut used: Vec<Value> = vec![];
    let mut shown: Vec<Value> = vec![];
    let mut out_chars = 0usize;
    let mut rounds = 0usize;
    let mut reasoning_all = String::new();
    let mut answered = client.model.clone();
    events::emit("step", json!({"step": "think"}));
    let mut hit_limit = true;
    for round in 0..MAX_TOOL_ROUNDS {
        rounds = round + 1;
        let mut ts = persona::ThoughtStream::default();
        let mut streamed = 0usize;
        let mut phase = "reading";
        let mut last_args_note = 0usize;
        let mut live = LiveCode::default();
        let ws_now = ctx.workspace.clone();
        emit(json!({"type": "phase", "phase": "reading", "why": if round == 0 { "message" } else { "result" },
                    "model": client.model, "context_tokens": approx_tokens(&messages)}));
        let mut on = |d: Delta| match d {
            Delta::Text(chunk) => {
                let clean = ts.feed(chunk);
                if clean.is_empty() {
                    if ts.holding() && phase != "thinking" {
                        phase = "thinking";
                        emit(json!({"type": "phase", "phase": "thinking"}));
                    }
                    return;
                }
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
                let n = args.len();
                if n >= last_args_note + 400 {
                    last_args_note = n;
                    emit(json!({"type": "phase", "phase": "writing", "chars": n}));
                }
                live.feed(name, args, &ws_now, emit);
            }
        };
        let tool_list = Some(&schemas[..]);
        let out = if !seers.is_empty() {
            // The first call of an image turn: try each model that may be able to see it. Whichever answers carries
            // the rest of the turn. If none can, say so in words and carry on in text with the usual model.
            let tried = std::mem::take(&mut seers);
            let mut got: Option<llm::StreamOut> = None;
            let mut why = String::new();
            for c in tried {
                match c.stream(&messages, tool_list, &mut on, &CANCEL) {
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
                    client.stream(&messages, tool_list, &mut on, &CANCEL).map_err(|e| e.message)?
                }
            }
        } else {
            match client.stream(&messages, tool_list, &mut on, &CANCEL) {
                Ok(o) => o,
                Err(LlmError { status: Some(400), message }) if llm::has_images(&messages) => {
                    in_words(&mut messages, &message); // this model won't take pictures after all: carry on in words
                    client.stream(&messages, tool_list, &mut on, &CANCEL).map_err(|e| e.message)?
                }
                Err(e) => return Err(e.message),
            }
        };
        if !out.model.is_empty() {
            answered = out.model.clone();
        }
        if !out.reasoning.trim().is_empty() {
            if !reasoning_all.is_empty() {
                reasoning_all.push_str("\n\n");
            }
            reasoning_all.push_str(out.reasoning.trim());
        }
        let tail = ts.flush();
        if !tail.is_empty() {
            emit(json!({"type": "text", "text": tail}));
        }
        if thought.is_none() {
            thought = ts.thought.clone();
        }
        let (visible, _) = persona::extract_thought(&out.content);
        if !visible.trim().is_empty() {
            said.push(visible.trim().to_string());
        }
        if out.finish == "cancelled" || CANCEL.load(Ordering::Relaxed) {
            said.push("(stopped)".into());
            hit_limit = false;
            break;
        }
        if out.tool_calls.is_empty() {
            hit_limit = false;
            break;
        }
        messages.push(json!({"role": "assistant", "content": if out.content.is_empty() { Value::Null } else { json!(out.content) },
            "tool_calls": out.tool_calls.iter().map(|c| json!({"id": c.id, "type": "function", "function": {"name": c.name, "arguments": if c.arguments.is_empty() { "{}" } else { &c.arguments }}})).collect::<Vec<_>>()}));
        let mut stopped = false;
        for c in &out.tool_calls {
            let args: Option<Value> = serde_json::from_str::<Value>(if c.arguments.trim().is_empty() { "{}" } else { &c.arguments }).ok().filter(Value::is_object);
            let t0 = Instant::now();
            let (ok, result) = match &args {
                None => {
                    emit(json!({"type": "tool", "phase": "start", "id": c.id, "name": c.name, "summary": c.name}));
                    (false, "Failed: the arguments weren't valid JSON.".to_string())
                }
                Some(a) => {
                    emit(json!({"type": "tool", "phase": "start", "id": c.id, "name": c.name, "summary": tools::summary(&c.name, a, &ctx)}));
                    // the code panel shows the whole proposed change (also while it waits for your approval)
                    LiveCode::default().feed(&c.name, &c.arguments, &ctx.workspace, emit);
                    events::emit("tool", json!({"phase": "start", "name": c.name}));
                    let r = tools::call(&c.name, a, &mut ctx);
                    events::emit("tool", json!({"phase": "end", "name": c.name, "ok": r.0, "ms": t0.elapsed().as_millis() as u64}));
                    r
                }
            };
            used.push(json!({"name": c.name, "ok": ok}));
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
                                 "output": result.chars().take(4000).collect::<String>(), "ms": t0.elapsed().as_millis() as u64});
            if let Some(last) = new.last() {
                end["image"] = last["id"].clone();
            }
            shown.extend(new);
            emit(end);
            messages.push(json!({"role": "tool", "tool_call_id": c.id, "content": result}));
            if CANCEL.load(Ordering::Relaxed) {
                stopped = true;
                break;
            }
        }
        if stopped {
            said.push("(stopped)".into());
            hit_limit = false;
            break;
        }
        // pictures taken this round go in after all the tool results, as the next messages
        let sees = client.model != main_model || vision::chat_model_sees(st);
        for img in shown.drain(..) {
            messages.push(show(&img, st, sees));
        }
        keep_latest_shots(&mut messages);
    }
    if hit_limit {
        let note = "(I hit my limit of tool steps for one message -- tell me to carry on if you want more.)";
        said.push(note.into());
        emit(json!({"type": "text", "text": format!("\n\n{note}")}));
    }
    let mut stats = json!({"model": answered, "rounds": rounds, "context_tokens": approx_tokens(&messages), "reply_tokens": out_chars / 4});
    if !reasoning_all.is_empty() {
        stats["_reasoning"] = json!(reasoning_all.chars().take(20_000).collect::<String>());
    }
    Ok((said.join("\n\n").trim().to_string(), thought, json!(used), stats))
}

// ---------------------------------------------------------------- reflection
fn maybe_evolve(st: &Value) {
    let n = SINCE_EVOLVE.fetch_add(1, Ordering::Relaxed) + 1;
    let every = st["evolve"]["every_turns"].as_u64().unwrap_or(8) as usize;
    if !settings::b(st, &["evolve", "enabled"], true) || n < every.max(1) {
        return;
    }
    SINCE_EVOLVE.store(0, Ordering::Relaxed);
    let st = st.clone();
    std::thread::spawn(move || {
        let h = mind_store::history();
        let recent = h[h.len().saturating_sub(20)..].to_vec();
        let client = llm::from_settings(&st);
        persona::evolve(&st, &recent, |p| client.complete(p, 3000, 0.6).map_err(|e| e.message));
    });
}

#[cfg(test)]
mod tests {
    use super::partial_json_str;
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
    persona::evolve(&st, &recent, |p| client.complete(p, 3000, 0.6).map_err(|e| e.message))
}
