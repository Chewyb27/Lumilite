"""Keeps secrets out of anything the companion sends to other people (Discord, other people's companions).

Two layers:
  1. exclusion -- secret memories/notes never enter a Discord prompt at all (persona.system_prompt(for_discord=True),
     mind_store.recall(include_secret=False)), and Discord turns get no tools, no workspace and no history from the
     private chat. Nothing can leak that was never shown.
  2. outbound check -- every message is checked before it leaves: stored API keys/tokens, anything that looks like a
     credential, and secret memories (verbatim, or a run of their words). A hit is redacted; if anything about the
     check fails, the message is blocked rather than sent (fail safe).
"""

from __future__ import annotations

import re

from . import keystore, mind_store

KEY_PATTERNS = [
    re.compile(r"nvapi-[A-Za-z0-9_-]{20,}"),
    re.compile(r"\bsk-[A-Za-z0-9_-]{20,}"),
    re.compile(r"\b(gh[pousr]_[A-Za-z0-9]{30,})"),
    re.compile(r"\b[MN][A-Za-z\d_-]{23,25}\.[A-Za-z\d_-]{6}\.[A-Za-z\d_-]{27,}"),   # Discord bot token shape
    re.compile(r"\bAKIA[0-9A-Z]{16}\b"),
    re.compile(r"-----BEGIN [A-Z ]*PRIVATE KEY-----"),
    re.compile(r"\bxox[abprs]-[A-Za-z0-9-]{10,}"),
    re.compile(r"(?i)\b(api[_-]?key|token|password|passwd|secret)\b\s*[:=]\s*\S{8,}"),
]
RUN_WORDS = 5            # this many consecutive words of a secret memory = a leak
REDACTED = "[redacted]"


class Blocked(RuntimeError):
    pass


def _secret_texts() -> list[str]:
    out = []
    for m in mind_store.memories():
        if m.get("secret") and m.get("text"):
            out.append(m["text"])
    for k in mind_store.knowledge():
        if k.get("secret") and k.get("content"):
            out.append(k["content"])
    return out


def _words(t: str) -> list[str]:
    return re.findall(r"[a-z0-9]+", t.lower())


def check(text: str) -> str:
    """The message with any secret redacted. Raises Blocked when it can't be made safe (or the check itself fails)."""
    try:
        out = str(text or "")
        for value in keystore.all_values():
            if len(value) >= 6 and value in out:
                out = out.replace(value, REDACTED)
        for rx in KEY_PATTERNS:
            out = rx.sub(REDACTED, out)
        words = _words(out)
        grams = {" ".join(words[i:i + RUN_WORDS]) for i in range(max(0, len(words) - RUN_WORDS + 1))}
        for secret in _secret_texts():
            if secret.strip() and secret.strip().lower() in out.lower():
                raise Blocked("it repeats something you marked secret")
            sw = _words(secret)
            if len(sw) >= RUN_WORDS and any(" ".join(sw[i:i + RUN_WORDS]) in grams
                                            for i in range(len(sw) - RUN_WORDS + 1)):
                raise Blocked("it repeats part of something you marked secret")
            if 0 < len(sw) < RUN_WORDS and len(" ".join(sw)) >= 4 and " ".join(sw) in " ".join(words):
                raise Blocked("it repeats something you marked secret")
        return out
    except Blocked:
        raise
    except Exception as e:   # noqa: BLE001 -- fail safe: unsure means it doesn't go out
        raise Blocked(f"the secret check failed ({type(e).__name__})")
