"""The companion's settings: one JSON file, merged over defaults on every read.

The staged setup (name -> avatar -> voice -> personality -> keys) is just a record of which stages the user has
been through; every stage can be revisited, and everything a stage sets can also be changed in settings later.
Secrets are never stored here (keystore.py); a key accidentally sent to update() is refused.
"""

from __future__ import annotations

import copy
import json
import threading

from . import paths

STAGES = ("name", "avatar", "voice", "personality", "keys")
GIT_LEVELS = ("none", "commit", "branch", "full")
ENGINES = ("builtin", "hermes")
PROVIDERS = ("nim", "openai", "ollama", "llamacpp")
VOICE_ENGINES = ("none", "chatterbox", "fish")

PROVIDER_DEFAULTS = {
    "nim": {"base_url": "https://integrate.api.nvidia.com/v1", "model": "z-ai/glm-5.3-flash"},
    "openai": {"base_url": "https://api.openai.com/v1", "model": ""},
    "ollama": {"base_url": "http://127.0.0.1:11434/v1", "model": "qwen3:8b"},
    "llamacpp": {"base_url": "http://127.0.0.1:8080/v1", "model": "local"},
}

DEFAULTS = {
    "name": "Lumi",
    "pronouns": "they/them",                # the companion's pronouns: she/her, he/him, they/them, or anything else
    "user": {"call_me": "", "pronouns": ""},  # what the companion calls the user, and the user's pronouns
    "setup_done": [],                       # stages the user has been through
    "provider": {"kind": "nim", **PROVIDER_DEFAULTS["nim"]},
    "openai_key_host": "",                  # the host the OpenAI-compatible key was saved for (llm.key_for)
    "engine": "builtin",
    "hermes": {"url": "http://127.0.0.1:9119", "username": "", "login_provider": "", "model": "", "effort": "medium"},
    "git_level": "commit",
    # Per-tool policies: ask | allow | deny. Missing tools fall back to approvals.DEFAULT_POLICY.
    "approvals": {},
    "always_allow": [],                     # exact "tool:pattern" keys the user said "always" to
    "workspace": "",
    "recent_workspaces": [],
    "voice": {"engine": "none", "chatterbox_url": "http://127.0.0.1:8004", "reference": "", "design_prompt": "",
              "fish_reference_id": "", "fish_model": "s1", "autoplay": True, "fish_nc_ack": False},
    "avatar": {"file": "", "enabled": False},
    # Looking at attached images (vision.py). native: can the chat model take images itself? auto = yes when it is
    # one of `models` on NIM, or equals local_model on your own endpoint. models: free NIM vision models, tried in order.
    "vision": {"enabled": True, "native": "auto",
               "models": ["z-ai/glm-5.3-flash", "nvidia/nemotron-3.5-super-vl-120b-a12b", "meta/muse-glimmer-30b"],
               "local_model": "", "describe_max_tokens": 700},
    "palette": "lumi",
    "custom_palettes": {},
    "personality_seed": "",                 # what the user wrote at the personality stage (may be empty)
    "thoughts": True,                       # the private one-line thought before each reply
    "evolve": {"enabled": True, "every_turns": 8},
    "discord": {"channel_ids": [], "talk_to_lumis": True, "max_lumi_turns": 4, "autostart": False},
}

_lock = threading.Lock()
_FORBIDDEN = ("key", "token", "password", "secret")


def _path():
    return paths.data_dir() / "settings.json"


def _merge(base: dict, over: dict) -> dict:
    out = copy.deepcopy(base)
    for k, v in (over or {}).items():
        if isinstance(v, dict) and isinstance(out.get(k), dict):
            out[k] = _merge(out[k], v)
        else:
            out[k] = v
    return out


def load() -> dict:
    with _lock:
        try:
            raw = json.loads(_path().read_text(encoding="utf-8"))
        except (OSError, ValueError):
            raw = {}
    return _merge(DEFAULTS, raw)


def _refuse_secrets(d: dict, where: str = "") -> None:
    for k, v in d.items():
        low = k.lower()
        if any(f in low for f in _FORBIDDEN) and low not in ("fish_reference_id", "openai_key_host") and isinstance(v, str) and v:
            raise ValueError(f"{where}{k} looks like a secret; secrets go to the credential store, not settings")
        if isinstance(v, dict):
            _refuse_secrets(v, f"{where}{k}.")


def _validate(s: dict) -> None:
    if s["git_level"] not in GIT_LEVELS:
        raise ValueError(f"git_level must be one of {GIT_LEVELS}")
    if s["engine"] not in ENGINES:
        raise ValueError(f"engine must be one of {ENGINES}")
    if s["provider"].get("kind") not in PROVIDERS:
        raise ValueError(f"provider.kind must be one of {PROVIDERS}")
    if s["voice"].get("engine") not in VOICE_ENGINES:
        raise ValueError(f"voice.engine must be one of {VOICE_ENGINES}")
    for tool, pol in (s.get("approvals") or {}).items():
        if pol not in ("ask", "allow", "deny"):
            raise ValueError(f"approval policy for {tool} must be ask, allow or deny")
    v = s.get("vision") or {}
    if v.get("native") not in ("auto", "yes", "no"):
        raise ValueError("vision.native must be auto, yes or no")
    if not isinstance(v.get("models"), list) or len(v["models"]) > 6 or not all(isinstance(m, str) and m for m in v["models"]):
        raise ValueError("vision.models must be a list of up to 6 model names")
    name = str(s.get("name") or "").strip()
    if not name or len(name) > 40:
        raise ValueError("name must be 1-40 characters")
    if len(str(s.get("pronouns") or "")) > 40 or len(str(s["user"].get("pronouns") or "")) > 40:
        raise ValueError("pronouns must be at most 40 characters")
    if len(str(s["user"].get("call_me") or "")) > 60:
        raise ValueError("what to call you must be at most 60 characters")
    if len(str(s["voice"].get("design_prompt") or "")) > 600:
        raise ValueError("the voice description must be at most 600 characters")


def update(patch: dict) -> dict:
    """Deep-merge patch into the saved settings (lists are replaced whole) and return the result."""
    _refuse_secrets(patch or {})
    merged = _merge(load(), patch or {})
    _validate(merged)
    with _lock:
        paths.write_atomic(_path(), json.dumps(merged, indent=2))
    return merged


def mark_stage(stage: str) -> dict:
    if stage not in STAGES:
        raise ValueError(f"unknown setup stage: {stage}")
    s = load()
    done = list(dict.fromkeys([*s["setup_done"], stage]))
    return update({"setup_done": done})


def setup_complete(s: dict | None = None) -> bool:
    s = s or load()
    return all(st in s["setup_done"] for st in ("name", "keys"))   # the rest are optional stages
