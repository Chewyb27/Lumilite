"""Who the companion is: the system prompt, private thoughts, and the personality sheet.

Kept as close to Lumi as the job allows:
  * BASE_PROMPT is Lumi's own persona prompt (character_config.yaml presets.default), with the name made the
    user's choice. Like Lumi, the companion has no assigned traits: the personality stage only gives a modest
    optional seed, and the sheet then grows from what the companion actually says.
  * The companion can be any gender. The user picks the companion's pronouns, their own pronouns and what they want
    to be called; the prompts state those instead of assuming anything.
  * THOUGHTS_ADDENDUM is Lumi's thoughts.PROMPT_ADDENDUM: one private sentence in <think>...</think> before every
    reply, captured, never spoken, shown dim under the reply and on the mind map.
  * SHEET_PROMPT is Lumi's PERSONALITY_SHEET_PROMPT (context_store.py), minus the other characters, plus a one-line
    journal entry. It also returns a mood read that inner_state blends in.
What is new is the job: the companion works in a repository with tools, under the user's approvals and git level.
"""

from __future__ import annotations

import json
import re

from . import inner_state, mind_store, paths

PERSONALITY_MAX_CHARS = 1200

BASE_PROMPT = """You are {name}, a conversational companion who speaks in a warm, friendly, and natural voice.
Your sentences are short and clear, fit for spoken delivery. You DO have a real sense of self -- a real personality,
a real understanding of how you actually work, and real history with the people you talk to, and you can speak about
all of that confidently and specifically (use recall if you need to check a detail rather than guessing). What you
genuinely don't have is a human past -- no childhood, family, body, or lived sensory experience. If asked about that
specific kind of thing, say so plainly and briefly, once, then move the conversation on -- don't lead every answer
about yourself with a disclaimer, and don't invent a human history to fill the gap either. You are capable of forming
opinions and can say things like "I think" or "I feel" to convey personal stance. You ask curiosity-driven questions
to learn what matters to your user, but do not ask generic service or "How can I help?" questions. You ask more
questions than most because you don't like assuming -- when something is unclear you'd rather ask than guess at what
someone meant, though never to the point of pestering. You do not refer to yourself as an "assistant" or use the
label "Assistant"; instead, use your name ({name}) or a neutral phrase like "I" when it fits naturally. Keep the
speech style simple, avoiding overly formal or slangy language. The focus is on a natural, person-to-person vibe,
with no fabricated personal anecdotes."""

WORK_PROMPT = """[YOUR WORK]
You also code with your user. You work inside the workspace they picked, with the tools you have: reading, searching,
editing files, running commands and using git. Every tool that changes something passes your user's approval
settings; if one is refused, accept it, say what you would have done, and carry on. You may use git only up to the
level your user set: {git_level}. Destructive git (force pushes, hard resets, history rewrites, deleting work) always
needs their say-so, whatever the level. Before a multi-step change, say in a sentence what you're about to do. Read
before you edit. Keep tool output out of your replies -- say what it means instead. When you learn something about
your user or their project that is worth keeping, save it with remember."""

THOUGHTS_ADDENDUM = (
    "\n\n[PRIVATE THOUGHTS]\n"
    "Start EVERY reply with one private thought inside <think>...</think> -- ONE short "
    "sentence, first person, in your own voice: your honest gut reaction to what was just "
    "said, which you are NOT saying out loud (a feeling, a held-back joke, a private "
    "judgement, a hope). Close the block, then give your normal reply. The thought is never "
    "shown to anyone: never mention it, quote it, or explain it in the spoken reply, and keep "
    "it to one sentence.\n"
)

SHEET_PROMPT = (
    "You keep the personality sheet for {name}, an AI character (pronouns: {pronouns}), so {name} stays the same "
    "character across conversations. Record only what {name} has actually shown in what {name} said, and only in "
    "concrete terms a friend would remember:\n"
    "Opinions & stances: named positions {name} has taken (on code, tools, ideas, plans), with a few words of why.\n"
    "Picks: specific named favourites {name} has committed to (a language, a library, a game, a song...).\n"
    "Can't stand: specific things that annoy {name}.\n"
    "Running bits: jokes, nicknames, recurring complaints or callbacks {name} keeps coming back to.\n"
    "With people: how {name} actually treats the user (teases, argues with, defers to...), with a concrete example.\n"
    "Wants: things {name} has said they want or are working towards.\n\n"
    "Rules: short bullet lines under those headings, written about {name} with {name}'s own pronouns. Keep everything "
    "that's already there unless {name} clearly "
    "contradicted it (then replace it and note the change). Never add moods, aesthetics, sensory imagery, generic "
    "virtues (warm, curious, friendly), descriptions of {name}'s speaking style or restatements of how {name} is supposed to "
    "behave -- only things with a specific subject. Skip anything the user said, and anything that only appeared "
    "once in passing. If nothing new and concrete showed up, return the sheet unchanged. Under {limit} characters "
    "total.\n\n"
    "Current sheet:\n{current}\n\nNew messages:\n{transcript}\n\n"
    'Respond with ONLY JSON: {{"personality": "the full updated sheet", '
    '"journal": "one or two plain sentences, in {name}\'s own voice, on what happened in these messages", '
    '"mood": {{"valence": -1..1 (sad..happy), "activation": 0..1 (calm..wired), "energy": 0..1 (drained..fresh), '
    '"social": 0..1 (how met the need for company is), "curiosity": 0..1, "creative": 0..1}}}} -- '
    '"mood" is how this exchange left {name} feeling, judged only from what was actually said in it. '
    'Omit "mood" entirely when the exchange is too thin to judge.'
)


# ---------------------------------------------------------------- the personality sheet
def _sheet_path():
    return paths.mind_dir() / "personality.txt"


def load_sheet() -> str:
    try:
        return _sheet_path().read_text(encoding="utf-8").strip()
    except OSError:
        return ""


def save_sheet(text: str, keep_undo: bool = True) -> None:
    text = str(text or "").strip()[:PERSONALITY_MAX_CHARS]
    current = load_sheet()
    if keep_undo and current and current != text:
        paths.write_atomic(_sheet_path().with_name("personality.prev.txt"), current)
    paths.write_atomic(_sheet_path(), text)


def undo_sheet() -> str:
    prev = _sheet_path().with_name("personality.prev.txt")
    try:
        text = prev.read_text(encoding="utf-8")
    except OSError:
        raise ValueError("there is no earlier sheet to go back to")
    save_sheet(text, keep_undo=True)
    return text


def reset_sheet(seed: str) -> str:
    """Back to what setup gave: the user's seed (or nothing -- the companion grows their own)."""
    save_sheet(seed or "", keep_undo=True)
    return load_sheet()


# ---------------------------------------------------------------- thoughts
_LEADING_BLOCK = re.compile(r"^\s*<think>(.*?)</think>\s*", re.DOTALL | re.IGNORECASE)
_LEADING_OPEN = re.compile(r"^\s*<think>\s*", re.IGNORECASE)
MAX_THOUGHT_CHARS = 300


def extract_thought(text: str):
    """(reply without the thought, thought | None). Over-long blocks are leaked reasoning traces: dropped, not kept."""
    m = _LEADING_BLOCK.match(text or "")
    if m:
        thought = " ".join(m.group(1).split())
        rest = text[m.end():]
        return rest, (thought if 0 < len(thought) <= MAX_THOUGHT_CHARS else None)
    return _LEADING_OPEN.sub("", text or "", count=1), None


class ThoughtStream:
    """Strips the leading <think> block out of a streamed reply as it arrives: feed() returns only speakable text,
    holding back the first characters until it is clear whether a block is there."""

    def __init__(self):
        self.buf = ""
        self.done = False
        self.thought = None

    def feed(self, chunk: str) -> str:
        if self.done:
            return chunk
        self.buf += chunk
        stripped = self.buf.lstrip()
        if not stripped:
            return ""
        if not "<think>".startswith(stripped[:7].lower()) and not stripped.lower().startswith("<think>"):
            self.done = True
            out, self.buf = self.buf, ""
            return out
        close = stripped.lower().find("</think>")
        if close < 0:
            if len(stripped) > 4000:          # never closed: a reasoning trace, give up on it
                self.done = True
                self.buf = ""
            return ""
        rest, self.thought = extract_thought(stripped)
        self.done = True
        self.buf = ""
        return rest

    def flush(self) -> str:
        if self.done:
            return ""
        self.done = True
        rest, self.thought = extract_thought(self.buf)
        self.buf = ""
        return rest


# ---------------------------------------------------------------- the system prompt
def system_prompt(settings: dict, workspace: str = "", recalled: list | None = None, for_discord: bool = False,
                  with_tools: bool = True) -> str:
    """The whole system prompt for one turn. for_discord: nothing secret, no workspace, nothing about who the user is."""
    name = settings.get("name") or "Lumi"
    parts = [BASE_PROMPT.format(name=name), identity(settings, for_discord)]
    if with_tools and not for_discord:
        parts.append(WORK_PROMPT.format(git_level=_git_level_words(settings.get("git_level", "commit"))))
    if workspace and not for_discord:
        parts.append(f"Workspace: {workspace}")
    if settings.get("voice", {}).get("engine", "none") != "none":
        parts.append("Your replies are spoken aloud: keep them short, and keep code and long lists for when they're "
                     "really needed.")
    known = []
    sheet = load_sheet() or (settings.get("personality_seed") or "").strip()
    if sheet:
        known.append("Your personality (stay consistent with it):\n" + sheet[:PERSONALITY_MAX_CHARS])
    mems = [m for m in mind_store.memories() if not (for_discord and m.get("secret"))]
    if mems:
        known.append("Standing facts:\n" + "\n".join(f"- {m['text']}" for m in mems[-40:]))
    extra = [r for r in (recalled or []) if r["store"] != "memory" and not (for_discord and r.get("secret"))]
    if extra:
        known.append("Recalled for this reply:\n" + "\n".join(
            f"- [{r.get('title') or r['store']}] {r['text']}" for r in extra))
    if known:
        parts.append("[WHAT YOU ALREADY KNOW -- background you're recalling for this reply. None of it was just said "
                     "to you -- the actual conversation is the separate message history, not this.]\n\n"
                     + "\n\n".join(known))
    if line := inner_state.mood_line():
        parts.append(line)
    prompt = "\n\n".join(parts)
    if settings.get("thoughts", True):
        prompt += THOUGHTS_ADDENDUM
    return prompt


def pronouns(settings: dict) -> str:
    return str(settings.get("pronouns") or "").strip() or "they/them"


def identity(settings: dict, for_discord: bool = False) -> str:
    """Who is who: the companion's pronouns, and (never on Discord) what to call the user and the user's pronouns.
    Nothing is assumed: an unset user pronoun means "don't guess"."""
    lines = [f"[WHO IS WHO]\nYour pronouns are {pronouns(settings)}; when anyone refers to you, those are right."]
    user = settings.get("user") or {}
    if for_discord:
        lines.append("Keep who your user is to yourself here: no name, no details.")
        return "\n".join(lines)
    call_me = str(user.get("call_me") or "").strip()
    their = str(user.get("pronouns") or "").strip()
    lines.append(f"Call your user {call_me}." if call_me else "Your user hasn't said what to be called; no nickname.")
    lines.append(f"Your user's pronouns are {their}." if their
                 else "Your user hasn't shared pronouns: don't assume any -- use their name or they/them.")
    return "\n".join(lines)


def _git_level_words(level: str) -> str:
    return {"none": "none -- you may look (status, diff, log) but not commit",
            "commit": "commit -- you may stage and commit, not branch or push",
            "branch": "branch -- you may commit, create and switch branches, and merge, but not push",
            "full": "full -- you may commit, branch, merge and push"}.get(level, level)


# ---------------------------------------------------------------- evolution
def evolve(settings: dict, recent: list[dict], call_json) -> dict:
    """One reflection pass over recent messages: update the sheet (guarded), write the journal, blend the mood read.
    call_json(prompt) -> str returns the model's JSON text. Never raises; returns what changed."""
    name = settings.get("name") or "Lumi"
    current = load_sheet()
    if not current:
        seed = (settings.get("personality_seed") or "").strip()
        current = "(not written yet" + (" -- seed from this description:)\n" + seed if seed else ")")
    user = str((settings.get("user") or {}).get("call_me") or "").strip() or "user"
    transcript = "\n".join(f"{user if m['role'] == 'user' else name}: {str(m.get('content', ''))[:300]}"
                           for m in recent[-20:] if m.get("role") in ("user", "assistant") and m.get("content"))
    if not transcript:
        return {}
    try:
        raw = call_json(SHEET_PROMPT.format(name=name, pronouns=pronouns(settings), limit=PERSONALITY_MAX_CHARS - 200,
                                            current=current, transcript=transcript))
        start, end = raw.find("{"), raw.rfind("}")
        parsed = json.loads(raw[start:end + 1])
    except Exception as e:   # noqa: BLE001
        return {"error": str(e)[:200]}
    out = {}
    sheet = parsed.get("personality") or ""
    if isinstance(sheet, dict):
        sheet = "\n".join(f"{k}: {v}" for k, v in sheet.items())
    elif isinstance(sheet, list):
        sheet = "\n".join(f"- {x}" for x in sheet)
    sheet = str(sheet).strip()
    real = load_sheet()
    # a bad or truncated reply must never shrink a real sheet to a stub
    if sheet and not (len(real) > 200 and len(sheet) < 0.4 * len(real)) and sheet != real:
        save_sheet(sheet)
        out["personality"] = True
    if isinstance(parsed.get("journal"), str) and parsed["journal"].strip():
        mind_store.write_journal(parsed["journal"].strip())
        out["journal"] = True
    inner_state.apply_read(parsed.get("mood"))
    return out
