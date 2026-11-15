"""One turn with your companion: the builtin engine, and the shared turn wrapper both engines run inside.

A turn: the user's message arrives (hear) -> related memories are recalled (recall) -> the model answers, streaming,
with tools (stream / tool) -> the private thought is split off (thought) -> the reply is saved -> every few turns a
reflection pass updates the personality sheet, journal and mood in the background.

UI events (sent to the chat as server-sent events):
  {"type": "text", "text"}                      reply text as it streams (thought already removed)
  {"type": "thought", "text"}                   the private thought for this reply
  {"type": "tool", "phase": "start", "name", "summary"} / {"phase": "end", "name", "ok", "output"}
  {"type": "approval", ...request}              an approval card (answered via POST /api/approvals/<id>)
  {"type": "done", "reply"} / {"type": "error", "message"}
"""

from __future__ import annotations

import json
import threading
import time

from . import approvals, events, inner_state, llm, mind_store, persona, settings, shots, tools, uploads, vision

MAX_TOOL_ROUNDS = 24
HISTORY_TURNS = 30          # messages of past conversation sent each turn
_turn_lock = threading.Lock()
_cancel = threading.Event()
_turns_since_evolve = 0


class Busy(RuntimeError):
    pass


def cancel() -> None:
    _cancel.set()
    approvals.manager.cancel_all()


def _past(limit: int = HISTORY_TURNS) -> list[dict]:
    out = []
    for m in mind_store.history()[-limit:]:
        if m.get("role") in ("user", "assistant") and m.get("content"):
            out.append({"role": m["role"], "content": m["content"]})
    return out


def run_turn(text: str, emit, engine: str | None = None, attachments: list[str] | None = None) -> str:
    """Run one turn, calling emit(event) as things happen. Returns the reply. One turn at a time.
    attachments: ids of uploaded files (uploads.py). Text files go into the message; images are looked at."""
    if not _turn_lock.acquire(blocking=False):
        raise Busy("Still working on the last message.")
    _cancel.clear()
    try:
        s = settings.load()
        engine = engine or s["engine"]
        approvals.manager.on_request = lambda req: emit({"type": "approval", **req})
        events.emit("hear", source="chat")
        inner_state.apply_event("user_message")
        recalled = mind_store.recall(text)
        files = [f for f in (uploads.describe(i) for i in (attachments or [])[:uploads.MAX_FILES]) if f]
        text = text + uploads.build_message_text(files)
        # history keeps names and ids only -- never the image itself
        mind_store.append_history({"role": "user", "content": text, **({"attachments": files} if files else {})})
        images = [f for f in files if f["kind"] == "image"]
        if engine == "hermes":
            from . import hermes
            if images:   # Hermes gets the text; images through it are a later step (docs/remake_plan.md, step 6)
                text += vision.could_not(images, "images can't be passed to Hermes yet. Switch to the built-in "
                                                 "engine in Settings -> Brain to look at images.")
            reply, thought, used = hermes.run(text, s, recalled, emit, _cancel)
        else:
            reply, thought, used = _builtin(text, s, recalled, emit, images)
        if thought:
            mind_store.add_thought(thought)
            emit({"type": "thought", "text": thought})
        mind_store.append_history({"role": "assistant", "content": reply, "thought": thought, "tools": used})
        inner_state.apply_event("reply_sent")
        emit({"type": "done", "reply": reply})
        _maybe_evolve(s)
        return reply
    except llm.LLMError as e:
        emit({"type": "error", "message": str(e)})
        return ""
    except Exception as e:   # noqa: BLE001 -- a turn must always end with done or error
        emit({"type": "error", "message": f"Something broke: {type(e).__name__}: {e}"})
        return ""
    finally:
        approvals.manager.on_request = None
        _turn_lock.release()


def _look(text: str, s: dict, images: list[dict], emit) -> tuple[dict, list]:
    """The user's message for a turn with images, and the clients that may answer it (in order).
    Returns (message, clients). An empty client list means "the usual chat model"."""
    names = ", ".join(i["name"] for i in images)
    if not s["vision"].get("enabled", True):
        return {"role": "user", "content": text + vision.could_not(images, "vision is switched off in Settings.")}, []
    if vision.chat_model_sees(s):
        # the chat model first, then the other vision models if it refuses the image
        main = llm.from_settings(s)
        others = [c for c in vision.clients(s) if c.model != main.model]
        return vision.with_images(text, images), [main, *others]
    emit({"type": "tool", "phase": "start", "name": "look", "summary": f"Looking at {names}"})
    try:
        seen, model = vision.describe(s, images, text)
        emit({"type": "tool", "phase": "end", "name": "look", "ok": True, "output": f"{model}: {seen}"[:4000]})
        note = f"\n\n[{names}, as seen by a vision model ({model}) -- you did not see it yourself:\n{seen}]"
    except llm.LLMError as e:
        emit({"type": "tool", "phase": "end", "name": "look", "ok": False, "output": str(e)})
        note = vision.could_not(images, f"no vision model could look at it ({e})")
    return {"role": "user", "content": text + note}, []


SHOT_MARK = "[Screenshot] "
SHOTS_KEPT = 2            # older pictures in one turn are dropped from what is sent, to keep requests small
SHOT_HINT = ("\n\nYou can take a screenshot of a localhost page or a workspace HTML/SVG/image file and look at it. "
             "After you change something people look at, take one and check it before you say it's done.")


def _show(img: dict, s: dict, sees: bool) -> dict:
    """The message that puts a screenshot in front of the model (a tool result can only be text, so the picture
    follows as the next message): the picture itself if this model can see, a vision model's description if not."""
    label = SHOT_MARK + img["label"]
    if not s["vision"].get("enabled", True):
        return {"role": "user", "content": f"[{label}: taken, but vision is switched off in Settings, so you can't "
                                           "see it. Say so; do not guess what it shows.]"}
    url = shots.data_url(img["id"])
    if sees:
        return {"role": "user", "content": [{"type": "text", "text": label + " -- this is the picture. Look at it."},
                                            {"type": "image_url", "image_url": {"url": url}}]}
    try:
        seen, model = vision.describe(s, [{"name": img["label"], "url": url}], "What does this screenshot show? "
                                      "Point out anything that looks broken, cut off, overlapping or unreadable.")
        return {"role": "user", "content": f"[{label}, as described by a vision model ({model}) -- you did not see it "
                                           f"yourself:\n{seen}]"}
    except llm.LLMError as e:
        return {"role": "user", "content": f"[{label}: taken, but it could not be looked at ({e}). Say so; do not "
                                           "guess what it shows.]"}


def _keep_latest_shots(messages: list) -> None:
    seen = 0
    for m in reversed(messages):
        c = m.get("content")
        if isinstance(c, list) and c and str(c[0].get("text", "")).startswith(SHOT_MARK):
            seen += 1
            if seen > SHOTS_KEPT:
                m["content"] = "[an earlier screenshot, no longer shown]"


def _in_words(messages: list, reason: str) -> None:
    """Take every picture out of the messages, leaving a note: the model refused them."""
    for m in messages:
        if isinstance(m.get("content"), list):
            m["content"] = "\n".join(p.get("text", "") for p in m["content"] if p.get("type") == "text") + \
                f"\n[The picture could not be shown to you: {reason} Say so; do not guess what it shows.]"


def _builtin(text: str, s: dict, recalled: list, emit, images: list | None = None) -> tuple[str, str | None, list]:
    client = llm.from_settings(s)
    main_model = client.model
    ws = s.get("workspace") or ""
    names = list(tools.TOOLS) if ws else ["remember", "recall", "read_upload"]
    if "screenshot" in names and not shots.find_browser():
        names.remove("screenshot")              # no Edge or Chrome on this PC: don't offer what can't work
    messages = [{"role": "system", "content": persona.system_prompt(s, ws, recalled)
                 + (SHOT_HINT if "screenshot" in names else "")}, *_past()]
    shown: list = []
    if not messages[-1:] or messages[-1].get("content") != text:
        messages.append({"role": "user", "content": text})
    seers: list = []
    if images:
        messages[-1], seers = _look(text, s, images, emit)
    ctx = {"workspace": ws, "settings": s}
    said, thought, used = [], None, []
    events.emit("step", step="think")
    for _round in range(MAX_TOOL_ROUNDS):
        ts = persona.ThoughtStream()
        streamed = [0]

        def on_text(chunk, ts=ts):
            clean = ts.feed(chunk)
            if clean:
                emit({"type": "text", "text": clean})
                streamed[0] += len(clean)
                if streamed[0] >= 40:
                    events.emit("stream", chars=streamed[0])
                    streamed[0] = 0

        if seers:
            # The first call of an image turn: try each model that may be able to see it. Whichever answers
            # carries the rest of the turn (the image stays in this turn's messages). If none can, say so in
            # words and carry on in text with the usual model.
            out, tried = None, seers
            seers = []
            for c in tried:
                try:
                    out = c.stream(messages, tools.schemas(names), on_text=on_text, cancel=_cancel)
                    client = c
                    break
                except llm.LLMError as e:
                    if not vision.worth_retrying(e):
                        raise
                    why = str(e)
            if out is None:
                messages[-1] = {"role": "user", "content": text + vision.could_not(
                    images, f"no vision model could look at it ({why})")}
                out = client.stream(messages, tools.schemas(names), on_text=on_text, cancel=_cancel)
        else:
            try:
                out = client.stream(messages, tools.schemas(names), on_text=on_text, cancel=_cancel)
            except llm.LLMError as e:
                if e.status != 400 or not llm._has_images(messages):
                    raise
                _in_words(messages, str(e))     # this model won't take pictures after all: carry on in words
                out = client.stream(messages, tools.schemas(names), on_text=on_text, cancel=_cancel)
        tail = ts.flush()
        if tail:
            emit({"type": "text", "text": tail})
        if thought is None and ts.thought:
            thought = ts.thought
        visible, _ = persona.extract_thought(out["content"])
        if visible.strip():
            said.append(visible.strip())
        if out["finish"] == "cancelled" or _cancel.is_set():
            said.append("(stopped)")
            break
        if not out["tool_calls"]:
            break
        messages.append({"role": "assistant", "content": out["content"] or None, "tool_calls": [
            {"id": c["id"], "type": "function", "function": {"name": c["name"], "arguments": c["arguments"] or "{}"}}
            for c in out["tool_calls"]]})
        for c in out["tool_calls"]:
            try:
                args = json.loads(c["arguments"] or "{}")
                if not isinstance(args, dict):
                    raise ValueError
            except ValueError:
                ok, result = False, "Failed: the arguments weren't valid JSON."
                args = {}
            else:
                summary = tools.TOOLS[c["name"]][2](args, ctx).get("summary", c["name"]) if _gate_ok(c["name"], args, ctx) else c["name"]
                emit({"type": "tool", "phase": "start", "name": c["name"], "summary": summary})
                events.emit("tool", phase="start", name=c["name"])
                t0 = time.time()
                ok, result = tools.call(c["name"], args, ctx)
                events.emit("tool", phase="end", name=c["name"], ok=ok, ms=int((time.time() - t0) * 1000))
                inner_state.apply_event("tool_work" if ok else "tool_failed")
            used.append({"name": c["name"], "ok": ok})
            new = ctx.pop("images", [])
            shown += new
            emit({"type": "tool", "phase": "end", "name": c["name"], "ok": ok, "output": result[:4000],
                  **({"image": new[-1]["id"]} if new else {})})
            messages.append({"role": "tool", "tool_call_id": c["id"], "content": result})
            if _cancel.is_set():
                break
        else:
            # pictures taken this round go in after all the tool results, as the next messages
            sees = client.model != main_model or vision.chat_model_sees(s)
            messages += [_show(img, s, sees) for img in shown]
            shown.clear()
            _keep_latest_shots(messages)
            continue
        said.append("(stopped)")
        break
    else:
        said.append("(I hit my limit of tool steps for one message -- tell me to carry on if you want more.)")
        emit({"type": "text", "text": "\n\n" + said[-1]})
    return "\n\n".join(said).strip(), thought, used


def _gate_ok(name, args, ctx) -> bool:
    if name not in tools.TOOLS:
        return False
    try:
        tools.TOOLS[name][2](args, ctx)
        return True
    except Exception:   # noqa: BLE001 -- the real call reports the problem
        return False


# ---------------------------------------------------------------- reflection
def _maybe_evolve(s: dict) -> None:
    global _turns_since_evolve
    _turns_since_evolve += 1
    ev = s.get("evolve") or {}
    if not ev.get("enabled", True) or _turns_since_evolve < int(ev.get("every_turns") or 8):
        return
    _turns_since_evolve = 0
    recent = mind_store.history()[-20:]
    client = llm.from_settings(s)
    threading.Thread(target=lambda: persona.evolve(s, recent, client.complete), daemon=True,
                     name="evolve").start()


def reflect_now() -> dict:
    s = settings.load()
    return persona.evolve(s, mind_store.history()[-20:], llm.from_settings(s).complete)
