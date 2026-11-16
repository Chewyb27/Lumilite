"""Running the brain on this PC: find a local model server, say what is missing, and help get a model.

Three servers are known, all OpenAI-compatible, none needing a key:

    Ollama            http://127.0.0.1:11434/v1   easiest: one installer, models downloaded by name
    LM Studio         http://127.0.0.1:1234/v1    a desktop app with its own model browser
    llama.cpp server  http://127.0.0.1:8080/v1    one exe and a .gguf file, for people who want the controls

scan() only ever talks to those three fixed addresses on this machine. For Ollama the app can also start the
server (when it is installed but not running) and download a model by name, with progress, so a first local reply
needs no terminal. Nothing here sends a key anywhere. See docs/local_models.md for the guide in words.
"""

from __future__ import annotations

import json
import os
import re
import shutil
import subprocess
import threading
import time
from pathlib import Path

import httpx

from . import settings

_NO_WINDOW = getattr(subprocess, "CREATE_NO_WINDOW", 0)
_PROBE = httpx.Timeout(1.5, connect=0.6)

OLLAMA = "http://127.0.0.1:11434"
# An agent turn carries the persona, the tool list and the files being read: far more than Ollama's small default
# window. The app asks for this many tokens when it starts Ollama itself.
OLLAMA_CONTEXT = 16384

SERVERS = (
    {"kind": "ollama", "name": "Ollama", "base_url": f"{OLLAMA}/v1", "get": "https://ollama.com/download"},
    {"kind": "lmstudio", "name": "LM Studio", "base_url": "http://127.0.0.1:1234/v1", "get": "https://lmstudio.ai/download"},
    {"kind": "llamacpp", "name": "llama.cpp server", "base_url": "http://127.0.0.1:8080/v1",
     "get": "https://github.com/ggml-org/llama.cpp/releases"},
)

# Starting points that can call tools, smallest first: (least graphics memory in GB, Ollama name, download in GB).
# They are suggestions, not limits: any tool-calling model works.
SUGGESTIONS = ((0, "qwen3:4b", 2.6), (7, "qwen3:8b", 5.2), (11, "qwen3:14b", 9.3), (22, "qwen3:30b", 19))
_MODEL_NAME = re.compile(r"^[A-Za-z0-9][\w.\-/:]{0,119}$")


# ---------------------------------------------------------------- what this PC has
def hardware() -> dict:
    """The graphics card with the most memory (NVIDIA only: that is all nvidia-smi sees) and the PC's memory."""
    from . import voice_setup
    try:
        cards = voice_setup.gpus()
    except Exception:   # noqa: BLE001 -- a broken driver must not break the settings page
        cards = []
    best = max(cards, key=lambda c: c.get("total_mb", 0), default=None)
    try:
        ram = round(voice_setup.ram_gb(), 1)
    except Exception:   # noqa: BLE001
        ram = 0.0
    return {"gpu": best["name"] if best else "", "vram_gb": round(best["total_mb"] / 1024, 1) if best else 0.0,
            "ram_gb": ram}


def suggest(hw: dict) -> dict:
    """The largest suggestion that fits the card; with no card, the smallest one if there is memory to run it slowly."""
    vram = float(hw.get("vram_gb") or 0)
    name, size = SUGGESTIONS[0][1], SUGGESTIONS[0][2]
    for need, model, gb in SUGGESTIONS:
        if vram >= need:
            name, size = model, gb
    if vram >= 7:
        why = f"fits your {hw.get('gpu') or 'graphics card'} ({vram:g} GB)"
    elif vram:
        why = f"small enough for your {hw.get('gpu') or 'graphics card'} ({vram:g} GB)"
    else:
        why = "small enough to run on the processor (slowly) -- no NVIDIA graphics card was found"
    return {"model": name, "download_gb": size, "why": why}


def ollama_exe() -> str:
    exe = shutil.which("ollama")
    if exe:
        return exe
    local = os.environ.get("LOCALAPPDATA")
    cand = Path(local) / "Programs" / "Ollama" / "ollama.exe" if local else None
    return str(cand) if cand and cand.is_file() else ""


def _models(server: dict) -> list[str] | None:
    """The server's model names, or None when nothing answers there."""
    try:
        with httpx.Client(timeout=_PROBE) as http:
            if server["kind"] == "ollama":
                r = http.get(f"{OLLAMA}/api/tags")
                if r.status_code == 200:
                    return sorted(m.get("name", "") for m in r.json().get("models", []) if m.get("name"))
                return None
            r = http.get(f"{server['base_url']}/models")
            if r.status_code == 200:
                return sorted(m.get("id", "") for m in r.json().get("data", []) if m.get("id"))
    except (httpx.HTTPError, ValueError):
        pass
    return None


def scan() -> dict:
    hw = hardware()
    out = []
    for srv in SERVERS:
        models = _models(srv)
        row = {**srv, "running": models is not None, "models": models or []}
        if srv["kind"] == "ollama":
            row["installed"] = bool(ollama_exe()) or row["running"]
        out.append(row)
    return {"hardware": hw, "suggestion": suggest(hw), "servers": out, "pull": pull_status()}


# ---------------------------------------------------------------- Ollama: start it, download a model
def start_ollama(wait_s: float = 20) -> dict:
    """Start Ollama's server if it is installed and not answering. It keeps running after the app closes, like the
    Ollama app would."""
    if _models(SERVERS[0]) is not None:
        return {"ok": True, "started": False}
    exe = ollama_exe()
    if not exe:
        return {"ok": False, "error": "Ollama isn't installed on this PC yet. Get it from ollama.com/download, "
                                      "run the installer, then press Check again."}
    env = dict(os.environ)
    env.setdefault("OLLAMA_CONTEXT_LENGTH", str(OLLAMA_CONTEXT))
    # no DETACHED_PROCESS: without any console at all Ollama accepts connections but never answers them
    flags = _NO_WINDOW | getattr(subprocess, "CREATE_NEW_PROCESS_GROUP", 0)
    try:
        subprocess.Popen([exe, "serve"], env=env, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                         stderr=subprocess.DEVNULL, creationflags=flags, close_fds=True)
    except OSError as e:
        return {"ok": False, "error": f"Ollama wouldn't start ({type(e).__name__}). Open the Ollama app from the "
                                      "Start menu instead, then press Check again."}
    deadline = time.time() + wait_s
    while time.time() < deadline:
        if _models(SERVERS[0]) is not None:
            return {"ok": True, "started": True}
        time.sleep(0.4)
    return {"ok": False, "error": "Ollama was started but isn't answering yet. Give it a few seconds and press "
                                  "Check again."}


_pull = {"state": "idle", "model": "", "status": "", "done": 0, "total": 0, "error": ""}
_pull_lock = threading.Lock()
_pull_cancel = threading.Event()


def pull_status() -> dict:
    with _pull_lock:
        return dict(_pull)


def _set(**kw) -> None:
    with _pull_lock:
        _pull.update(kw)


def pull(model: str) -> dict:
    """Download a model into Ollama in the background. One at a time; poll pull_status() for progress."""
    model = str(model or "").strip()
    if not _MODEL_NAME.match(model):
        raise ValueError("that doesn't look like a model name (for example qwen3:8b)")
    with _pull_lock:
        if _pull["state"] == "running":
            raise ValueError(f"Still downloading {_pull['model']}.")
        _pull.update(state="running", model=model, status="starting", done=0, total=0, error="")
    _pull_cancel.clear()
    threading.Thread(target=_pull_work, args=(model,), daemon=True, name="ollama-pull").start()
    return pull_status()


def cancel_pull() -> dict:
    _pull_cancel.set()
    return pull_status()


def _pull_work(model: str) -> None:
    layers: dict[str, tuple[int, int]] = {}
    try:
        timeout = httpx.Timeout(connect=5, read=120, write=30, pool=5)
        with httpx.Client(timeout=timeout) as http:
            with http.stream("POST", f"{OLLAMA}/api/pull", json={"model": model, "stream": True}) as r:
                if r.status_code >= 400:
                    r.read()
                    raise RuntimeError(_pull_error(r.text, model))
                for line in r.iter_lines():
                    if _pull_cancel.is_set():
                        _set(state="idle", status="stopped")      # Ollama keeps what it has and resumes next time
                        return
                    if not line.strip():
                        continue
                    try:
                        ev = json.loads(line)
                    except ValueError:
                        continue
                    if ev.get("error"):
                        raise RuntimeError(_pull_error(str(ev["error"]), model))
                    if ev.get("digest") and ev.get("total"):
                        layers[ev["digest"]] = (int(ev.get("completed") or 0), int(ev["total"]))
                    _set(status=str(ev.get("status") or "")[:80], done=sum(d for d, _ in layers.values()),
                         total=sum(t for _, t in layers.values()))
                    if ev.get("status") == "success":
                        _set(state="done", status="ready")
                        return
        _set(state="failed", error="The download stopped before it finished. Press Download again: it carries on "
                                   "from where it stopped.")
    except httpx.HTTPError as e:
        _set(state="failed", error=f"Lost the connection to Ollama ({type(e).__name__}). Press Download again: it "
                                   "carries on from where it stopped.")
    except RuntimeError as e:
        _set(state="failed", error=str(e)[:300])


def _pull_error(text: str, model: str) -> str:
    low = text.lower()
    if "not found" in low or "manifest" in low:
        return (f"Ollama's library has no model called {model}. Check the spelling at ollama.com/search "
                "(the name and the part after the colon both matter).")
    if "no space" in low:
        return "The disk is full. Free some space and press Download again."
    return "Ollama couldn't download it: " + " ".join(text.split())[:200]


# ---------------------------------------------------------------- plain-words errors for local servers
def is_local(kind: str) -> bool:
    return kind in settings.LOCAL_PROVIDERS


def server_name(kind: str) -> str:
    return next((s["name"] for s in SERVERS if s["kind"] == kind), kind)


def unreachable(kind: str, base_url: str) -> str:
    name = server_name(kind)
    if kind == "ollama":
        return (f"Ollama isn't answering at {base_url}. Start it (Settings -> Brain -> Start Ollama, or open the "
                "Ollama app), then try again.")
    if kind == "lmstudio":
        return (f"LM Studio's server isn't answering at {base_url}. In LM Studio open the Developer tab, load a "
                "model and switch the server on.")
    return (f"The {name} isn't answering at {base_url}. Start llama-server (see docs/local_models.md) or check the "
            "address in Settings -> Brain.")


def explain(kind: str, status: int, body: str, model: str) -> str | None:
    """A local server's error in plain words, or None to fall back to the general message."""
    low = (body or "").lower()
    if "does not support tools" in low:
        return (f"{model} can't use tools, so it can't work in your files. Pick a model that can "
                "(Settings -> Brain shows a suggestion for this PC).")
    if "jinja" in low:
        return ("llama-server was started without --jinja, which tool calling needs. Start it again with --jinja "
                "(see docs/local_models.md).")
    if kind == "ollama" and status == 404:
        return (f"Ollama doesn't have a model called {model or '(none set)'} yet. Download it in Settings -> Brain, "
                f"or run: ollama pull {model or '<name>'}")
    if kind == "lmstudio" and (status == 404 or "no models loaded" in low or "model_not_found" in low):
        return "LM Studio has no model loaded. Load one in LM Studio, then press Check again in Settings -> Brain."
    if "context" in low and ("exceed" in low or "too long" in low or "too large" in low or "available context size" in low):
        return ("The conversation no longer fits in the model's context window. Give the model a larger one "
                "(16,000 tokens or more -- see docs/local_models.md), or clear the conversation in Settings -> About.")
    return None
