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

from . import approvals, events, inner_state, llm, mind_store, persona, settings, tools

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


def run_turn(text: str, emit, engine: str | None = None) -> str:
    """Run one turn, calling emit(event) as things happen. Returns the reply. One turn at a time."""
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
        mind_store.append_history({"role": "user", "content": text})
        if engine == "hermes":
            from . import hermes
            reply, thought, used = hermes.run(text, s, recalled, emit, _cancel)
        else:
            reply, thought, used = _builtin(text, s, recalled, emit)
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


def _builtin(text: str, s: dict, recalled: list, emit) -> tuple[str, str | None, list]:
    client = llm.from_settings(s)
    ws = s.get("workspace") or ""
    names = list(tools.TOOLS) if ws else ["remember", "recall"]
    messages = [{"role": "system", "content": persona.system_prompt(s, ws, recalled)}, *_past()]
    if not messages[-1:] or messages[-1].get("content") != text:
        messages.append({"role": "user", "content": text})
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
            emit({"type": "tool", "phase": "end", "name": c["name"], "ok": ok, "output": result[:4000]})
            messages.append({"role": "tool", "tool_call_id": c["id"], "content": result})
            if _cancel.is_set():
                break
        else:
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
