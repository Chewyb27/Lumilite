"""Live mind events: everything the companion thinks or does, as a small rolling feed for the mind map.

The same contract as Lumi's server/process/mind_events.py, so the vendored mind_map.js renders it unchanged:
GET /api/mind/events?since=<id> returns what happened after <id>; the map animates each one.

  svc      an HTTP call to another service, out and back (install() wraps httpx once at startup)
  recall   memories pulled into a reply (ids are mind-map node ids); each is tallied for good (recall_counts)
  form     a new memory / knowledge entry
  thought  the one-line private thought before a reply (source="reply"), or an idle one
  tool     a tool call, start and end
  speak    the voice, start and end;  hear  a chat or Discord message arriving
  stream   the reply streaming in, in batches (how many characters, never the text)
  agent    Hermes' own events

Never carries what anyone SAID: no message or reply text -- only names, ids, sizes and the companion's own thought lines.
"""

from __future__ import annotations

import itertools
import json
import threading
import time
from collections import deque
from urllib.parse import urlsplit

from . import paths

KEEP = 1000
SAVE_EVERY_S = 30
_lock = threading.Lock()
_events: deque = deque(maxlen=KEEP)
_ids = itertools.count(1)
_recalls: dict | None = None
_recalls_saved = 0.0
_installed = False
_listeners: list = []


def _recalls_path():
    return paths.mind_dir() / "recalls.json"


def emit(kind: str, **fields) -> dict:
    """Record one event. A memory's id passed as id= is kept as `node` (`id` is the event's own number)."""
    if "id" in fields:
        fields["node"] = fields.pop("id")
    with _lock:
        ev = {"id": next(_ids), "at": round(time.time(), 3), "kind": kind, **fields}
        _events.append(ev)
    if kind == "recall":
        _count_recalls(fields.get("ids") or [])
    for fn in list(_listeners):
        try:
            fn(ev)
        except Exception:   # noqa: BLE001 -- a listener must never break the thing that emitted
            pass
    return ev


def listen(fn) -> None:
    _listeners.append(fn)


def _load_recalls() -> dict:
    global _recalls
    if _recalls is None:
        try:
            _recalls = json.loads(_recalls_path().read_text(encoding="utf-8"))
        except (OSError, ValueError):
            _recalls = {}
    return _recalls


def _count_recalls(ids: list) -> None:
    global _recalls_saved
    now = time.time()
    with _lock:
        tally = _load_recalls()
        for i in ids:
            entry = tally.setdefault(str(i), [0, now])
            entry[0] += 1
            entry[1] = now
        if now - _recalls_saved < SAVE_EVERY_S:
            return
        _recalls_saved = now
        data = json.dumps(tally)
    try:
        paths.write_atomic(_recalls_path(), data)
    except OSError:
        pass


def recall_counts() -> dict:
    with _lock:
        return {k: (v[0], v[1]) for k, v in _load_recalls().items()}


def since(after: int = 0, limit: int = 200) -> dict:
    with _lock:
        out = [e for e in _events if e["id"] > after]
        last = _events[-1]["id"] if _events else 0
    if after > last:          # a client ahead of us: the app restarted, start over from what's here
        out = list(_events)
    return {"last": last, "events": out[-limit:]}


def reset() -> None:
    """Tests only."""
    global _recalls, _recalls_saved
    with _lock:
        _events.clear()
        _recalls = None
        _recalls_saved = 0.0


# ---------------------------------------------------------------- service calls
# Hosts the companion talks to, by name and category (the map's outer ring). Loopback calls to our own server are skipped.
def _service_for(url: str) -> tuple[str, str] | None:
    host = (urlsplit(url).hostname or "").lower()
    port = urlsplit(url).port
    if "nvidia.com" in host:
        return "NVIDIA NIM", "llm"
    if "fish.audio" in host:
        return "Fish Audio", "voice"
    if "discord" in host:
        return "Discord", "social"
    if host in ("127.0.0.1", "localhost", "::1"):
        known = {11434: ("Ollama", "llm"), 8080: ("llama.cpp", "llm"), 8004: ("Chatterbox", "voice"),
                 9119: ("Hermes", "agent")}
        from . import server_port
        if port == server_port.get():
            return None
        return known.get(port, (f"localhost:{port}", "other"))
    return (host or "service"), "llm" if "/chat/completions" in url else "other"


def install() -> None:
    """Wrap httpx so every outbound call shows on the map as a spark out and an answer back."""
    global _installed
    if _installed:
        return
    _installed = True
    import httpx

    def hooks():
        def on_request(request):
            svc = _service_for(str(request.url))
            if svc:
                request.extensions["luminite_t0"] = time.time()
                emit("svc", dir="out", service=svc[0], cat=svc[1], method=request.method, path=request.url.path[:60])

        def on_response(response):
            svc = _service_for(str(response.request.url))
            if svc:
                t0 = response.request.extensions.get("luminite_t0", time.time())
                emit("svc", dir="in", service=svc[0], cat=svc[1], status=response.status_code,
                     ms=int((time.time() - t0) * 1000))
        return on_request, on_response

    for cls in (httpx.Client, httpx.AsyncClient):
        orig = cls.__init__
        is_async = cls is httpx.AsyncClient

        def __init__(self, *a, _orig=orig, _async=is_async, **kw):
            req, resp = hooks()
            if _async:
                async def areq(r, _f=req):
                    _f(r)

                async def aresp(r, _f=resp):
                    _f(r)
                req, resp = areq, aresp
            ev = dict(kw.pop("event_hooks", None) or {})
            ev["request"] = [*ev.get("request", []), req]
            ev["response"] = [*ev.get("response", []), resp]
            _orig(self, *a, event_hooks=ev, **kw)
        cls.__init__ = __init__
