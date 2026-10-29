"""The companion's memory: plain JSON files under <data>/mind/, every one readable and editable by the user (Settings -> Mind).

  memories.json    standing memories: short facts the companion keeps about the user and themselves ({id, text, pinned, secret})
  knowledge.json   the knowledge base: titled notes ({id, title, content, category, secret})
  journal.json     one recap per day, written by the reflection pass
  thoughts.json    the private one-line thoughts before each reply (most recent THOUGHTS_KEEP)
  history.json     the conversation (most recent HISTORY_KEEP turns)

Secret entries: the user can mark a memory or note secret. Its text then lives in the OS credential store
(keystore "memory.<id>"), never on disk, never in Discord / cross-Lumi context (guard.py), and is scrubbed from
anything sent out. Locally the companion still knows it.

Mind-map node ids: "mem:<id>", "kb:<id>", "journal:<date>", "thought:<id>" -- recall events use the same ids.
"""

from __future__ import annotations

import json
import re
import threading
import time
import uuid

from . import events, keystore, paths

THOUGHTS_KEEP = 200
HISTORY_KEEP = 400
_lock = threading.RLock()
SECRET_PLACEHOLDER = "(secret -- stored in the credential store)"


def _file(name):
    return paths.mind_dir() / name


def _read(name, default):
    try:
        return json.loads(_file(name).read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return default


def _write(name, data):
    paths.write_atomic(_file(name), json.dumps(data, indent=1, ensure_ascii=False))


def _new_id() -> str:
    return uuid.uuid4().hex[:10]


# ---------------------------------------------------------------- secrets
def _hide(entry: dict, field: str) -> dict:
    """Move a secret entry's text into the credential store, leaving a placeholder on disk."""
    if entry.get("secret") and entry.get(field) and entry[field] != SECRET_PLACEHOLDER:
        keystore.set_secret(keystore.MEMORY_PREFIX + entry["id"], entry[field])
        entry[field] = SECRET_PLACEHOLDER
    return entry


def _reveal(entry: dict, field: str) -> dict:
    if entry.get("secret"):
        entry = {**entry, field: keystore.get_secret(keystore.MEMORY_PREFIX + entry["id"]) or ""}
    return entry


def secret_names() -> list[str]:
    return [keystore.MEMORY_PREFIX + e["id"] for e in _read("memories.json", []) + _read("knowledge.json", [])
            if e.get("secret")]


# ---------------------------------------------------------------- standing memories
def memories(reveal: bool = True) -> list[dict]:
    items = _read("memories.json", [])
    return [_reveal(m, "text") for m in items] if reveal else items


def add_memory(text: str, pinned: bool = False, secret: bool = False, source: str = "user") -> dict:
    text = " ".join(str(text or "").split())
    if not text:
        raise ValueError("a memory needs some text")
    with _lock:
        items = _read("memories.json", [])
        for m in items:          # the same fact twice is one memory
            if not m.get("secret") and m["text"].lower() == text.lower():
                return m
        entry = _hide({"id": _new_id(), "text": text[:600], "pinned": bool(pinned), "secret": bool(secret),
                       "t": time.time(), "source": source}, "text")
        items.append(entry)
        _write("memories.json", items)
    events.emit("form", id=f"mem:{entry['id']}", store="memory", title=("(secret)" if secret else text[:60]))
    return entry


def update_memory(mid: str, **fields) -> dict:
    with _lock:
        items = _read("memories.json", [])
        for i, m in enumerate(items):
            if m["id"] == mid:
                was_secret = m.get("secret")
                if was_secret and "text" not in fields:
                    fields["text"] = keystore.get_secret(keystore.MEMORY_PREFIX + mid)
                m = {**m, **{k: v for k, v in fields.items() if k in ("text", "pinned", "secret")}}
                if was_secret and not m.get("secret"):
                    keystore.set_secret(keystore.MEMORY_PREFIX + mid, "")
                items[i] = _hide(m, "text")
                _write("memories.json", items)
                return items[i]
    raise KeyError(mid)


def delete_memory(mid: str) -> None:
    with _lock:
        items = _read("memories.json", [])
        keep = [m for m in items if m["id"] != mid]
        if len(keep) == len(items):
            raise KeyError(mid)
        if any(m.get("secret") for m in items if m["id"] == mid):
            keystore.set_secret(keystore.MEMORY_PREFIX + mid, "")
        _write("memories.json", keep)


# ---------------------------------------------------------------- knowledge
def knowledge(reveal: bool = True) -> list[dict]:
    items = _read("knowledge.json", [])
    return [_reveal(k, "content") for k in items] if reveal else items


def add_knowledge(title: str, content: str, category: str = "", secret: bool = False, source: str = "user") -> dict:
    title, content = str(title or "").strip(), str(content or "").strip()
    if not title or not content:
        raise ValueError("a note needs a title and some content")
    with _lock:
        items = _read("knowledge.json", [])
        entry = _hide({"id": _new_id(), "title": title[:120], "content": content[:6000], "category": category[:40],
                       "secret": bool(secret), "t": time.time(), "source": source}, "content")
        items.append(entry)
        _write("knowledge.json", items)
    events.emit("form", id=f"kb:{entry['id']}", store="kb", title=title[:60])
    return entry


def update_knowledge(kid: str, **fields) -> dict:
    with _lock:
        items = _read("knowledge.json", [])
        for i, k in enumerate(items):
            if k["id"] == kid:
                was_secret = k.get("secret")
                if was_secret and "content" not in fields:
                    fields["content"] = keystore.get_secret(keystore.MEMORY_PREFIX + kid)
                k = {**k, **{f: v for f, v in fields.items() if f in ("title", "content", "category", "secret")}}
                if was_secret and not k.get("secret"):
                    keystore.set_secret(keystore.MEMORY_PREFIX + kid, "")
                items[i] = _hide(k, "content")
                _write("knowledge.json", items)
                return items[i]
    raise KeyError(kid)


def delete_knowledge(kid: str) -> None:
    with _lock:
        items = _read("knowledge.json", [])
        keep = [k for k in items if k["id"] != kid]
        if len(keep) == len(items):
            raise KeyError(kid)
        if any(k.get("secret") for k in items if k["id"] == kid):
            keystore.set_secret(keystore.MEMORY_PREFIX + kid, "")
        _write("knowledge.json", keep)


# ---------------------------------------------------------------- journal & thoughts
def journal() -> list[dict]:
    return _read("journal.json", [])


def write_journal(text: str, date: str | None = None) -> dict:
    date = date or time.strftime("%Y-%m-%d")
    with _lock:
        days = _read("journal.json", [])
        for d in days:
            if d["date"] == date:
                d["text"] = (d["text"] + "\n" + text).strip()[-4000:]
                break
        else:
            days.append({"date": date, "text": text.strip()[:4000]})
        _write("journal.json", days)
    return {"date": date}


def delete_journal(date: str) -> None:
    with _lock:
        _write("journal.json", [d for d in _read("journal.json", []) if d["date"] != date])


def thoughts() -> list[dict]:
    return _read("thoughts.json", [])


def add_thought(text: str, source: str = "reply") -> dict:
    entry = {"id": _new_id(), "text": text.strip()[:300], "t": time.time(), "source": source}
    with _lock:
        items = _read("thoughts.json", [])
        items.append(entry)
        _write("thoughts.json", items[-THOUGHTS_KEEP:])
    events.emit("thought", id=f"thought:{entry['id']}", source=source, text=entry["text"])
    return entry


def clear_thoughts() -> None:
    with _lock:
        _write("thoughts.json", [])


# ---------------------------------------------------------------- conversation
def history() -> list[dict]:
    return _read("history.json", [])


def append_history(*entries: dict) -> None:
    with _lock:
        items = _read("history.json", [])
        for e in entries:
            items.append({**e, "t": e.get("t") or time.time()})
        _write("history.json", items[-HISTORY_KEEP:])


def clear_history() -> None:
    with _lock:
        _write("history.json", [])


# ---------------------------------------------------------------- recall
_STOP = set("""a an the and or but if then so to of in on at by for with from as is are was were be been being it its
this that these those i you he she we they me my your our their them him his her hers what which who whom how why when where
do does did done have has had not no yes can could would should will just about into over than too very also there
here some any all more most much many get got make made like want need know think really one two lot thing things
please lumi okay ok hey hi""".split())


def _terms(text: str) -> set:
    return {w for w in re.findall(r"[a-z0-9][a-z0-9_'+#.-]{1,}", str(text).lower()) if w not in _STOP and len(w) > 2}


def recall(query: str, limit: int = 6, include_secret: bool = True) -> list[dict]:
    """The memories and notes most related to query (word overlap, pinned memories always first). Emits one recall
    event per store, so the map lights the stars that were used."""
    q = _terms(query)
    out = []
    mems = memories()
    for m in mems:
        if m.get("secret") and not include_secret:
            continue
        score = (10 if m.get("pinned") else 0) + len(q & _terms(m["text"]))
        if score > 0:
            out.append((score, {"node": f"mem:{m['id']}", "store": "memory", "text": m["text"],
                                "secret": m.get("secret", False)}))
    for k in knowledge():
        if k.get("secret") and not include_secret:
            continue
        t = _terms(k["title"])
        score = 2 * len(q & t) + len(q & _terms(k["content"][:2000]))
        if score > 1:
            out.append((score, {"node": f"kb:{k['id']}", "store": "kb", "title": k["title"],
                                "text": k["content"][:1200], "secret": k.get("secret", False)}))
    for d in journal()[-30:]:
        score = len(q & _terms(d["text"]))
        if score > 1:
            out.append((score - 0.5, {"node": f"journal:{d['date']}", "store": "journal", "title": d["date"],
                                      "text": d["text"][:600]}))
    out.sort(key=lambda x: -x[0])
    picked = [x[1] for x in out[:limit]]
    for store in ("memory", "kb", "journal"):
        ids = [p["node"] for p in picked if p["store"] == store]
        if ids:
            events.emit("recall", store=store, ids=ids,
                        titles=[p.get("title", "") for p in picked if p["store"] == store and not p.get("secret")])
    return picked
