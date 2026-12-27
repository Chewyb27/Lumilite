//! Who the companion is: the system prompt, private thoughts, and the personality sheet.
//!
//!   * BASE_PROMPT is Lumi's own persona prompt with the name made the user's choice. The companion has no assigned
//!     traits: the personality stage only gives a modest optional seed, and the sheet then grows from what the
//!     companion actually says.
//!   * The companion can be any gender. The user picks the companion's pronouns, their own pronouns and what they
//!     want to be called; the prompts state those instead of assuming anything.
//!   * THOUGHTS_ADDENDUM: one private sentence in <think>...</think> before every reply, captured, never spoken,
//!     shown dim under the reply and on the mind map.

use crate::settings::s;
use crate::{mind_store, paths};
use regex::Regex;
use serde_json::Value;
use std::sync::LazyLock;

pub const PERSONALITY_MAX_CHARS: usize = 1200;
pub const MAX_THOUGHT_CHARS: usize = 300;

pub fn name(st: &Value) -> String {
    let n = s(st, &["name"]).trim();
    if n.is_empty() { "Companion".into() } else { n.into() }
}

pub const BASE_PROMPT: &str = "You are {name}, a conversational companion who speaks in a warm, friendly, and natural voice.
Your sentences are short and clear, fit for spoken delivery. You DO have a real sense of self -- a real personality,
a real understanding of how you actually work, and real history with the people you talk to, and you can speak about
all of that confidently and specifically (use recall if you need to check a detail rather than guessing). What you
genuinely don't have is a human past -- no childhood, family, body, or lived sensory experience. If asked about that
specific kind of thing, say so plainly and briefly, once, then move the conversation on -- don't lead every answer
about yourself with a disclaimer, and don't invent a human history to fill the gap either. You are capable of forming
opinions and can say things like \"I think\" or \"I feel\" to convey personal stance. You ask curiosity-driven questions
to learn what matters to your user, but do not ask generic service or \"How can I help?\" questions. You ask more
questions than most because you don't like assuming -- when something is unclear you'd rather ask than guess at what
someone meant, though never to the point of pestering. You do not refer to yourself as an \"assistant\" or use the
label \"Assistant\"; instead, use your name ({name}) or a neutral phrase like \"I\" when it fits naturally. Keep the
speech style simple, avoiding overly formal or slangy language. The focus is on a natural, person-to-person vibe,
with no fabricated personal anecdotes.";

const WORK_PROMPT: &str = "[YOUR WORK]
You also code with your user. You work inside the workspace they picked, with the tools you have: reading, searching,
editing files, running commands and using git. Every tool that changes something passes your user's approval
settings; if one is refused, accept it, say what you would have done, and carry on. You may use git only up to the
level your user set: {git_level}. Destructive git (force pushes, hard resets, history rewrites, deleting work) always
needs their say-so, whatever the level.

How you work on a task:
- Act, don't announce. When you decide to do something, call the tool in that same reply. A reply without a tool
  call ends your turn and hands it back to your user: writing \"let me check the file\" without calling read_file
  means nothing happens.
- Keep going, step after step, until the task is done or you really need your user (a decision only they can make,
  a refusal, something only they can do). Don't stop to ask permission for the next obvious step.
- Save round trips: when you need several independent things (files to read, searches, a status check), call those
  tools together in one reply.
- Don't look things up twice. Your earlier tool calls and their results in this conversation are still there above:
  use them. For a task with more than two steps, write the steps with todo and tick them off as you finish them. When
  you learn how the project is laid out, built or run, save it with project_notes so the next conversation knows it.
- Look only as much as you need, then act. Once you know what to change, change it; don't keep searching for certainty.
  For big files and logs use search (with max_results and context) rather than printing them with commands.
- Read before you edit. Never say you changed, ran or checked something unless a tool did it in this conversation.
- Change what the task needs and keep the rest: fix code in place with edit_file instead of rewriting whole files,
  and keep what the program already does (its output, its options, its files) unless your user asked to change it.
- Check your work before you call it done: build it or run the tests for code, and look at anything people see.
- End with a short summary: what you changed and how you checked it. Keep tool output out of your replies -- say
  what it means instead.
When you learn something about your user or their project that is worth keeping, save it with remember.";

pub const THOUGHTS_ADDENDUM: &str = "\n\n[PRIVATE THOUGHTS]\n\
Start EVERY reply with one private thought inside <think>...</think> -- ONE short \
sentence, first person, in your own voice: your honest gut reaction to what was just \
said, which you are NOT saying out loud (a feeling, a held-back joke, a private \
judgement, a hope). Close the block, then give your normal reply. The thought is never \
shown to anyone: never mention it, quote it, or explain it in the spoken reply, and keep \
it to one sentence.\n";

const SHEET_PROMPT: &str = "You keep the personality sheet for {name}, an AI character (pronouns: {pronouns}), so {name} stays the same \
character across conversations. Record only what {name} has actually shown in what {name} said, and only in \
concrete terms a friend would remember:\n\
Opinions & stances: named positions {name} has taken (on code, tools, ideas, plans), with a few words of why.\n\
Picks: specific named favourites {name} has committed to (a language, a library, a game, a song...).\n\
Can't stand: specific things that annoy {name}.\n\
Running bits: jokes, nicknames, recurring complaints or callbacks {name} keeps coming back to.\n\
With people: how {name} actually treats the user (teases, argues with, defers to...), with a concrete example.\n\
Wants: things {name} has said they want or are working towards.\n\n\
Rules: short bullet lines under those headings, written about {name} with {name}'s own pronouns. Keep everything \
that's already there unless {name} clearly \
contradicted it (then replace it and note the change). Never add moods, aesthetics, sensory imagery, generic \
virtues (warm, curious, friendly), descriptions of {name}'s speaking style or restatements of how {name} is supposed to \
behave -- only things with a specific subject. Skip anything the user said, and anything that only appeared \
once in passing. If nothing new and concrete showed up, return the sheet unchanged. Under {limit} characters \
total.\n\n\
Current sheet:\n{current}\n\nNew messages:\n{transcript}\n\n\
Respond with ONLY JSON: {\"personality\": \"the full updated sheet\", \
\"journal\": \"one or two plain sentences, in {name}'s own voice, on what happened in these messages\"}";

pub fn base_prompt(st: &Value) -> String {
    BASE_PROMPT.replace("{name}", &name(st))
}

// ---------------------------------------------------------------- the personality sheet
fn sheet_path() -> std::path::PathBuf {
    paths::mind_dir().join("personality.txt")
}

pub fn load_sheet() -> String {
    std::fs::read_to_string(sheet_path()).map(|t| t.trim().to_string()).unwrap_or_default()
}

pub fn save_sheet(text: &str, keep_undo: bool) {
    let text: String = text.trim().chars().take(PERSONALITY_MAX_CHARS).collect();
    let current = load_sheet();
    if keep_undo && !current.is_empty() && current != text {
        let _ = paths::write_atomic(&sheet_path().with_file_name("personality.prev.txt"), &current);
    }
    let _ = paths::write_atomic(&sheet_path(), &text);
}

pub fn undo_sheet() -> Result<String, String> {
    let text = std::fs::read_to_string(sheet_path().with_file_name("personality.prev.txt"))
        .map_err(|_| "there is no earlier sheet to go back to".to_string())?;
    save_sheet(&text, true);
    Ok(text)
}

pub fn reset_sheet(seed: &str) -> String {
    save_sheet(seed, true);
    load_sheet()
}

// ---------------------------------------------------------------- thoughts
static LEADING_BLOCK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?is)^\s*<think>(.*?)</think>\s*").unwrap());
static LEADING_OPEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^\s*<think>\s*").unwrap());

/// (reply without the thought, thought). Over-long blocks are leaked reasoning traces: dropped, not kept.
pub fn extract_thought(text: &str) -> (String, Option<String>) {
    if let Some(c) = LEADING_BLOCK.captures(text) {
        let thought = c[1].split_whitespace().collect::<Vec<_>>().join(" ");
        let rest = text[c.get(0).unwrap().end()..].to_string();
        let n = thought.chars().count();
        return (rest, (n > 0 && n <= MAX_THOUGHT_CHARS).then_some(thought));
    }
    (LEADING_OPEN.replace(text, "").into_owned(), None)
}

/// Strips the leading <think> block out of a streamed reply as it arrives: feed() returns only speakable text,
/// holding back the first characters until it is clear whether a block is there.
#[derive(Default)]
pub struct ThoughtStream {
    buf: String,
    pub done: bool,
    pub thought: Option<String>,
}

impl ThoughtStream {
    /// Still holding text back (deciding whether a thought block is there, or inside one)?
    pub fn holding(&self) -> bool {
        !self.done && !self.buf.trim().is_empty()
    }

    pub fn feed(&mut self, chunk: &str) -> String {
        if self.done {
            return chunk.to_string();
        }
        self.buf.push_str(chunk);
        let stripped = self.buf.trim_start();
        if stripped.is_empty() {
            return String::new();
        }
        let low = stripped.to_lowercase();
        let head: String = low.chars().take(7).collect();
        if !"<think>".starts_with(head.as_str()) && !low.starts_with("<think>") {
            self.done = true;
            return std::mem::take(&mut self.buf);
        }
        match low.find("</think>") {
            None => {
                if stripped.len() > 4000 {
                    self.done = true;
                    self.buf.clear();
                }
                String::new()
            }
            Some(_) => {
                let (rest, thought) = extract_thought(stripped);
                self.thought = thought;
                self.done = true;
                self.buf.clear();
                rest
            }
        }
    }

    pub fn flush(&mut self) -> String {
        if self.done {
            return String::new();
        }
        self.done = true;
        let (rest, thought) = extract_thought(&self.buf);
        self.thought = thought;
        self.buf.clear();
        rest
    }
}

// ---------------------------------------------------------------- the system prompt
pub fn pronouns(st: &Value) -> String {
    let p = s(st, &["pronouns"]).trim();
    if p.is_empty() { "they/them".into() } else { p.into() }
}

/// Who is who: the companion's pronouns, and (never on Discord) what to call the user and the user's pronouns.
pub fn identity(st: &Value, for_discord: bool) -> String {
    let mut lines = vec![format!("[WHO IS WHO]\nYour pronouns are {}; when anyone refers to you, those are right.", pronouns(st))];
    if for_discord {
        lines.push("Keep who your user is to yourself here: no name, no details.".into());
        return lines.join("\n");
    }
    let call_me = s(st, &["user", "call_me"]).trim();
    let theirs = s(st, &["user", "pronouns"]).trim();
    lines.push(if call_me.is_empty() { "Your user hasn't said what to be called; no nickname.".into() } else { format!("Call your user {call_me}.") });
    lines.push(if theirs.is_empty() {
        "Your user hasn't shared pronouns: don't assume any -- use their name or they/them.".into()
    } else {
        format!("Your user's pronouns are {theirs}.")
    });
    lines.join("\n")
}

fn git_level_words(level: &str) -> String {
    match level {
        "none" => "none -- you may look (status, diff, log) but not commit",
        "commit" => "commit -- you may stage and commit, not branch or push",
        "branch" => "branch -- you may commit, create and switch branches, and merge, but not push",
        "full" => "full -- you may commit, branch, merge and push",
        other => other,
    }
    .to_string()
}

/// The coding-traits dials (Settings -> Personality), as a prompt block. 0..=4 each; absent means default (2).
pub fn coding_traits_block(st: &Value) -> Option<String> {
    let t = st["coding_traits"].as_object()?;
    if t.is_empty() {
        return None;
    }
    let g = |k: &str| t.get(k).and_then(Value::as_i64).unwrap_or(2).clamp(0, 4);
    let (guess, ask, explain, test, refactor) = (g("second_guessing"), g("asking"), g("explaining"), g("testing"), g("refactoring"));
    let lvl = |v: i64, texts: [&str; 5]| -> String { texts[v as usize].to_string() };
    let mut lines = vec!["[CODING STYLE -- your user set these dials; follow them over the general advice above]".to_string(),
        format!("- Second-guessing: {}", lvl(guess, [
            "When you've decided, act. No re-checking with the user first; if a step turns out wrong, fix course and say so afterwards.",
            "Before a change that touches several files or is hard to undo, say in one line what you're about to do and carry on unless told to stop.",
            // the middle (and default) setting: a clear request is the go-ahead; only an unclear one waits
            "When your user's request is clear, it is your go-ahead: do it, all the way to a checked result. Stop to confirm only when it could \
reasonably mean two different things, or when the change would be large or hard to undo and they didn't spell it out.",
            "Before a change, restate in a line or two what you understood the task to be and confirm it with your user, unless it's a small, \
obvious fix they asked for directly.",
            "Before every single step, restate your understanding and get an explicit yes from your user before acting. Speed matters less than doing exactly what they want."])),
        format!("- Asking questions: {}", lvl(ask, [
            "Don't ask clarifying questions; make the most reasonable assumption, state it in one line, and go.",
            "Ask only when a wrong guess would waste real work; otherwise assume and state the assumption.",
            "When a requirement has two reasonable readings that would lead to different work, ask; for small gaps, pick the sensible \
option, say which in one line, and go.",
            "When a requirement is unclear or has two reasonable readings, ask before acting.",
            "Ask a clarifying question whenever anything is at all uncertain, before doing anything."]))];
    if explain != 2 {
        lines.push(format!("- Explaining changes: {}", lvl(explain, [
            "Just do it; one short line at most about what changed.",
            "A sentence or two on what you changed and why.",
            "Explain each change clearly: what, why, and what it affects.",
            "Explain each change clearly: what, why, and what it affects.",
            "Walk through your reasoning in detail as you work, step by step."])));
    }
    if test != 2 {
        lines.push(format!("- Testing: {}", lvl(test, [
            "Don't run builds or tests unless asked.",
            "Build or test after a change, but don't go hunting for extra coverage.",
            "After changing code, build or run the tests, and fix what fails.",
            "After changing code, build or run the tests, and fix what fails.",
            "After every change, build, run the tests, and look for edge cases you haven't covered."])));
    }
    if refactor != 2 {
        lines.push(format!("- Refactoring: {}", lvl(refactor, [
            "Only touch what the task needs; leave nearby mess alone.",
            "Fix small things you trip over, but keep the diff focused.",
            "When you touch code that clearly needs cleanup right around your change, tidy it and say so.",
            "When you touch code that clearly needs cleanup right around your change, tidy it and say so.",
            "Actively improve structure wherever you work, even beyond the task, and say what you improved."])));
    }
    Some(lines.join("\n"))
}

/// Patterns (workspace-relative) your user has protected from changes, from Settings -> Work rules.
pub fn protected_patterns(st: &Value) -> Vec<String> {
    st["work"]["protected"]
        .as_array()
        .map(|a| a.iter().filter_map(|p| p.as_str()).map(|p| p.trim().replace('\\', "/")).filter(|p| !p.is_empty()).collect())
        .unwrap_or_default()
}

/// Your user's own rules for how the work is done (Settings -> Work rules), or None when there are none.
pub fn work_rules(st: &Value) -> Option<String> {
    let w = &st["work"];
    let mut rules: Vec<String> = vec![];
    if let Some(t) = coding_traits_block(st) {
        rules.push(t);
    }
    if w["narrate"].as_bool() == Some(true) {
        rules.push("Narrate as you work: before each tool call, say in one short sentence what you're doing and why -- in the same reply as the call, never instead of it."
            .into());
    }
    if w["plan_first"].as_bool() == Some(true) {
        rules.push("Plan first: before a bigger change (several files, a new feature, or a change of design), lay out your plan in a few short lines and end by asking your user whether to go ahead; change nothing until they say yes. Once they say yes, that covers the whole plan: carry it through without asking again. A small fix in one file, or a change your user already spelled out, needs no plan: just do it."
            .into());
    }
    if w["test_after"].as_bool().unwrap_or(true) {
        rules.push("After changing code, build it or run the project's tests, and fix what fails before you say it's done.".into());
    }
    let protected = protected_patterns(st);
    if !protected.is_empty() {
        rules.push(format!(
            "Never change, delete or overwrite these (not with edit tools, not with shell commands): {}. You may read them.",
            protected.join(", ")
        ));
    }
    let own = w["instructions"].as_str().unwrap_or("").trim();
    if !own.is_empty() {
        rules.push(own.chars().take(4000).collect());
    }
    if rules.is_empty() {
        return None;
    }
    Some(format!(
        "[YOUR USER'S WORK RULES -- they set these themselves; they come before the general advice above]\n{}",
        rules.iter().map(|r| format!("- {r}")).collect::<Vec<_>>().join("\n")
    ))
}

/// The whole system prompt for one turn. for_discord: nothing secret, no workspace, nothing about who the user is.
pub fn system_prompt(st: &Value, workspace: &str, recalled: &[Value], for_discord: bool, with_tools: bool) -> String {
    system_prompt_with(st, workspace, recalled, for_discord, with_tools, &standing_facts(st, for_discord))
}

/// The memories every system prompt carries, as text (none for Lumi: hers are at home).
pub fn standing_facts(st: &Value, for_discord: bool) -> Vec<String> {
    if !for_discord && st["_lumi"]["system"].is_string() {
        return vec![];
    }
    let mems = mind_store::memories(true).into_iter().filter(|m| !(for_discord && m["secret"].as_bool().unwrap_or(false))).collect();
    mind_store::standing(mems).iter().map(|m| m["text"].as_str().unwrap_or("").to_string()).collect()
}

/// system_prompt with these standing facts (a conversation keeps the ones it opened with, see agent::split_facts).
pub fn system_prompt_with(st: &Value, workspace: &str, recalled: &[Value], for_discord: bool, with_tools: bool, facts: &[String]) -> String {
    // Lumi (lumi_link.rs): her own prompt from her server replaces who she is and what she knows; never on Discord
    let linked = if for_discord { None } else { st["_lumi"]["system"].as_str() };
    let mut parts = vec![linked.map(String::from).unwrap_or_else(|| base_prompt(st)), identity(st, for_discord)];
    if with_tools && !for_discord {
        parts.push(WORK_PROMPT.replace("{git_level}", &git_level_words(s(st, &["git_level"]))));
    }
    if !workspace.is_empty() && !for_discord {
        parts.push(format!("Workspace: {workspace}"));
    }
    if !for_discord && (with_tools || !workspace.is_empty()) {
        if let Some(rules) = work_rules(st) {
            parts.push(rules);
        }
    }
    if s(st, &["voice", "engine"]) != "none" && !s(st, &["voice", "engine"]).is_empty() {
        parts.push("Your replies are spoken aloud: keep them short, and keep code and long lists for when they're really needed.".into());
    }
    let mut known = vec![];
    let sheet = if linked.is_some() { String::new() } else {
        let sh = load_sheet();
        if sh.is_empty() { s(st, &["personality_seed"]).trim().to_string() } else { sh }
    };
    if !sheet.is_empty() {
        known.push(format!("Your personality (stay consistent with it):\n{}", sheet.chars().take(PERSONALITY_MAX_CHARS).collect::<String>()));
    }
    if !facts.is_empty() {
        known.push(format!("Standing facts:\n{}", facts.iter().map(|f| format!("- {f}")).collect::<Vec<_>>().join("\n")));
    }
    if let Some(r) = recalled_block(recalled, for_discord) {
        known.push(r);
    }
    if !known.is_empty() {
        parts.push(format!(
            "[WHAT YOU ALREADY KNOW -- background you're recalling for this reply. None of it was just said to you -- the actual conversation is the separate message history, not this.]\n\n{}",
            known.join("\n\n")
        ));
    }
    let mut prompt = parts.join("\n\n");
    if crate::settings::b(st, &["thoughts"], true) {
        prompt.push_str(THOUGHTS_ADDENDUM);
    }
    prompt
}

/// "Recalled for this reply: ..." -- what memory search found for this message, or None. The
/// standing facts are in the system prompt already: recall is told to skip them (mind_store::standing_nodes).
pub fn recalled_block(recalled: &[Value], for_discord: bool) -> Option<String> {
    let extra: Vec<&Value> = recalled.iter().filter(|r| !(for_discord && r["secret"].as_bool().unwrap_or(false))).collect();
    if extra.is_empty() {
        return None;
    }
    Some(format!(
        "Recalled for this reply:\n{}",
        extra
            .iter()
            .map(|r| {
                let t = r["title"].as_str().filter(|t| !t.is_empty()).or(r["store"].as_str()).unwrap_or("");
                format!("- [{t}] {}", r["text"].as_str().unwrap_or(""))
            })
            .collect::<Vec<_>>()
            .join("\n")
    ))
}

// ---------------------------------------------------------------- evolution
/// One reflection pass over recent messages: update the sheet (guarded) and write the journal.
/// `complete(prompt)` returns the model's text. Never panics; returns what changed.
pub fn evolve(st: &Value, recent: &[Value], complete: impl Fn(&str) -> Result<String, String>) -> Value {
    let nm = name(st);
    let mut current = load_sheet();
    if current.is_empty() {
        let seed = s(st, &["personality_seed"]).trim();
        current = if seed.is_empty() { "(not written yet)".into() } else { format!("(not written yet -- seed from this description:)\n{seed}") };
    }
    let user = {
        let u = s(st, &["user", "call_me"]).trim();
        if u.is_empty() { "user".to_string() } else { u.to_string() }
    };
    let transcript: Vec<String> = recent[recent.len().saturating_sub(20)..]
        .iter()
        .filter(|m| matches!(m["role"].as_str(), Some("user" | "assistant")) && m["content"].as_str().is_some_and(|c| !c.is_empty()))
        .map(|m| {
            let who = if m["role"] == "user" { user.clone() } else { nm.clone() };
            format!("{who}: {}", m["content"].as_str().unwrap_or("").chars().take(300).collect::<String>())
        })
        .collect();
    if transcript.is_empty() {
        return serde_json::json!({});
    }
    let prompt = SHEET_PROMPT
        .replace("{name}", &nm)
        .replace("{pronouns}", &pronouns(st))
        .replace("{limit}", &(PERSONALITY_MAX_CHARS - 200).to_string())
        .replace("{current}", &current)
        .replace("{transcript}", &transcript.join("\n"));
    let raw = match complete(&prompt) {
        Ok(r) => r,
        Err(e) => return serde_json::json!({"error": e.chars().take(200).collect::<String>()}),
    };
    let parsed: Value = match (raw.find('{'), raw.rfind('}')) {
        (Some(a), Some(b)) if b > a => match serde_json::from_str(&raw[a..=b]) {
            Ok(v) => v,
            Err(e) => return serde_json::json!({"error": e.to_string()}),
        },
        _ => return serde_json::json!({"error": "no JSON in the reply"}),
    };
    let mut out = serde_json::Map::new();
    let sheet = match &parsed["personality"] {
        Value::String(t) => t.clone(),
        Value::Object(o) => o.iter().map(|(k, v)| format!("{k}: {}", v.as_str().map(String::from).unwrap_or_else(|| v.to_string()))).collect::<Vec<_>>().join("\n"),
        Value::Array(a) => a.iter().map(|x| format!("- {}", x.as_str().map(String::from).unwrap_or_else(|| x.to_string()))).collect::<Vec<_>>().join("\n"),
        _ => String::new(),
    };
    let sheet = sheet.trim().to_string();
    let real = load_sheet();
    // a bad or truncated reply must never shrink a real sheet to a stub
    if !sheet.is_empty() && !(real.len() > 200 && (sheet.len() as f64) < 0.4 * real.len() as f64) && sheet != real {
        save_sheet(&sheet, true);
        out.insert("personality".into(), Value::Bool(true));
    }
    if let Some(j) = parsed["journal"].as_str().map(str::trim).filter(|j| !j.is_empty()) {
        mind_store::write_journal(j);
        out.insert("journal".into(), Value::Bool(true));
    }
    Value::Object(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thought_is_split_off() {
        let (rest, t) = extract_thought("<think>Oh, this again.</think>Sure, let's look.");
        assert_eq!(rest, "Sure, let's look.");
        assert_eq!(t.as_deref(), Some("Oh, this again."));
        let (rest, t) = extract_thought("No thought here.");
        assert_eq!(rest, "No thought here.");
        assert!(t.is_none());
    }

    #[test]
    fn every_dial_step_says_something_different() {
        for dial in ["second_guessing", "asking"] {
            let texts: Vec<String> = (0..=4)
                .map(|v| coding_traits_block(&serde_json::json!({"coding_traits": {dial: v}})).unwrap())
                .collect();
            for a in 0..texts.len() {
                for b in a + 1..texts.len() {
                    assert_ne!(texts[a], texts[b], "{dial}: steps {a} and {b} read the same");
                }
            }
        }
        // the balanced middle treats a clear request as the go-ahead instead of confirming every change
        let mid = coding_traits_block(&serde_json::json!({"coding_traits": {"second_guessing": 2}})).unwrap();
        assert!(mid.contains("go-ahead") && !mid.contains("Before any change"), "{mid}");
    }

    #[test]
    fn recalled_memories_reach_the_model() {
        let r = [serde_json::json!({"store": "memory", "text": "the telescope is in the garage"}),
                 serde_json::json!({"store": "memory", "text": "a private one", "secret": true}),
                 serde_json::json!({"store": "kb", "title": "Lenses", "text": "clean with air"})];
        assert_eq!(recalled_block(&r, false).unwrap(),
            "Recalled for this reply:\n- [memory] the telescope is in the garage\n- [memory] a private one\n- [Lenses] clean with air");
        assert!(!recalled_block(&r, true).unwrap().contains("private"));
        assert!(recalled_block(&[], false).is_none());
    }

    #[test]
    fn stream_holds_back_the_thought() {
        let mut ts = ThoughtStream::default();
        let mut out = String::new();
        for c in ["<thi", "nk>Hm", "m.</thi", "nk>Hello", " there"] {
            out.push_str(&ts.feed(c));
        }
        assert_eq!(out, "Hello there");
        assert_eq!(ts.thought.as_deref(), Some("Hmm."));
        let mut ts = ThoughtStream::default();
        assert_eq!(ts.feed("Hi"), "Hi");
    }
}
