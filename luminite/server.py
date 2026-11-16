"""The local API the window talks to.

Security model (the server can touch the user's files, so it is locked to this one window):
  * binds 127.0.0.1 only, on a random free port
  * every /api call needs X-LumiNite-Token: a random per-launch token handed to the window in the URL fragment (which
    browsers never send anywhere). Other web pages can't read it, and the custom header means a cross-site request
    can't even be sent without a CORS preflight, which this server never approves (no CORS headers at all).
  * the Host header must be our own loopback address (stops DNS-rebinding)
  * secrets go in through /api/keys and never come back out; uploads are size-capped and saved under fixed names
"""

from __future__ import annotations

import hmac
import json
import queue
import re
import secrets as pysecrets
import threading
import time
from pathlib import Path

from fastapi import FastAPI, HTTPException, Request
from fastapi.responses import FileResponse, JSONResponse, Response, StreamingResponse
from fastapi.staticfiles import StaticFiles
from starlette.concurrency import run_in_threadpool

from . import (APP_NAME, __version__, agent, approvals, components, discord_bot, events, gitdrv, hermes,
               keystore, llm, local_models, mind_store, mindviz, paths, persona, settings, shots, tts, uploads, voice_setup)

TOKEN = pysecrets.token_urlsafe(32)
MAX_AVATAR = 100 * 1024 * 1024

app = FastAPI(title=APP_NAME, docs_url=None, redoc_url=None, openapi_url=None)
_allowed_hosts: set[str] = set()


def allow_port(port: int) -> None:
    _allowed_hosts.update({f"127.0.0.1:{port}", f"localhost:{port}"})


@app.middleware("http")
async def lock(request: Request, call_next):
    host = request.headers.get("host", "")
    if _allowed_hosts and host not in _allowed_hosts:
        return JSONResponse({"error": "wrong host"}, status_code=403)
    if request.url.path.startswith("/api/"):
        given = request.headers.get("x-luminite-token", "")
        if not hmac.compare_digest(given.encode(), TOKEN.encode()):
            return JSONResponse({"error": "not this window"}, status_code=401)
    response = await call_next(request)
    response.headers["X-Content-Type-Options"] = "nosniff"
    response.headers["Referrer-Policy"] = "no-referrer"
    response.headers["Cache-Control"] = "no-store"
    # Only the head-tracking worker may compile WebAssembly; a worker has its own CSP, so the page stays without it.
    wasm = " 'wasm-unsafe-eval'" if request.url.path == "/headtrack_worker.js" else ""
    response.headers["Content-Security-Policy"] = (
        f"default-src 'self'; script-src 'self'{wasm} {_importmap_hash()}; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; "
        "media-src 'self' blob:; connect-src 'self' blob:; worker-src 'self' blob:; frame-ancestors 'none'; "
        "object-src 'none'; base-uri 'none'; form-action 'none'")
    return response


_hash_cache: dict = {}


def _importmap_hash() -> str:
    """CSP allows no inline script except the page's import map, by its exact sha256."""
    if "v" not in _hash_cache:
        import base64
        import hashlib
        try:
            html = (paths.static_dir() / "index.html").read_text(encoding="utf-8")
        except OSError:
            return ""
        m = re.search(r'<script type="importmap">(.*?)</script>', html, re.DOTALL)
        _hash_cache["v"] = (f"'sha256-{base64.b64encode(hashlib.sha256(m.group(1).encode()).digest()).decode()}'"
                            if m else "")
    return _hash_cache["v"]


def _bad(msg: str, code: int = 400):
    raise HTTPException(code, msg)


async def _json(request: Request) -> dict:
    try:
        body = await request.json()
    except ValueError:
        _bad("expected JSON")
    if not isinstance(body, dict):
        _bad("expected a JSON object")
    return body


# ---------------------------------------------------------------- state & settings
def _public_settings(s: dict) -> dict:
    return s   # settings never hold secrets (settings.update refuses them); kept as a seam


@app.get("/api/state")
def state():
    s = settings.load()
    ws = s.get("workspace") or ""
    is_repo = bool(ws) and Path(ws).is_dir() and gitdrv.is_repo(ws)
    return {"version": __version__, "settings": _public_settings(s), "keys": keystore.status(),
            "setup_complete": settings.setup_complete(s), "stages": settings.STAGES,
            "workspace": {"path": ws, "exists": bool(ws) and Path(ws).is_dir(),
                          "git": is_repo, "branch": gitdrv.current_branch(ws) if is_repo else ""},
            "git_installed": gitdrv.available()}


@app.post("/api/settings")
async def update_settings(request: Request):
    try:
        return {"settings": settings.update(await _json(request))}
    except ValueError as e:
        _bad(str(e))


@app.post("/api/setup/stage")
async def setup_stage(request: Request):
    body = await _json(request)
    try:
        s = settings.mark_stage(str(body.get("stage")))
    except ValueError as e:
        _bad(str(e))
    if body.get("stage") == "personality" and not persona.load_sheet() and s.get("personality_seed"):
        persona.save_sheet(s["personality_seed"], keep_undo=False)
    return {"settings": s, "setup_complete": settings.setup_complete(s)}


@app.post("/api/keys")
async def set_key(request: Request):
    body = await _json(request)
    name = str(body.get("name") or "")
    if name not in keystore.NAMES:
        _bad("unknown key name")
    try:
        keystore.set_secret(name, str(body.get("value") or ""))
    except keystore.SecretStoreError as e:
        _bad(str(e), 500)
    if name == "openai_compat":
        from urllib.parse import urlsplit
        settings.update({"openai_key_host": (urlsplit(settings.load()["provider"]["base_url"]).hostname or "").lower()})
    return {"keys": keystore.status()}


@app.post("/api/provider/test")
def provider_test():
    """Can the brain be reached? For a model on this PC the test goes all the way: the model has to be there and
    answer one short message, so "Working" means a reply will really come."""
    s = settings.load()
    p = s["provider"]
    try:
        client = llm.from_settings(s)
        models = client.models()
        out = {"ok": True, "models": models[:500]}
        if not local_models.is_local(p["kind"]):
            return out
        model = p.get("model") or ""
        if not model:
            return {"ok": False, "error": "Connected, but no model is chosen yet. Pick one above."}
        if p["kind"] != "llamacpp" and models and model not in models and f"{model}:latest" not in models:
            return {"ok": False, "error": f"Connected, but {model} isn't there. "
                                          + ("Download it above, or pick one that is." if p["kind"] == "ollama"
                                             else "Load it in LM Studio, or pick one that is.")}
        t0 = time.time()
        said = client.complete("Reply with the single word: ready", max_tokens=200, temperature=0)
        return {**out, "said": said.strip()[:80] or "(an empty reply)", "model": model, "seconds": round(time.time() - t0, 1)}
    except (llm.LLMError, Exception) as e:   # noqa: BLE001
        return {"ok": False, "error": str(e)[:300] if isinstance(e, llm.LLMError) else f"{type(e).__name__}"}


# ---------------------------------------------------------------- local models (local_models.py)
@app.get("/api/local/scan")
def local_scan():
    return local_models.scan()


@app.post("/api/local/ollama/start")
def local_ollama_start():
    return local_models.start_ollama()


@app.post("/api/local/ollama/pull")
async def local_ollama_pull(request: Request):
    body = await _json(request)
    if body.get("cancel"):
        return local_models.cancel_pull()
    try:
        return local_models.pull(str(body.get("model") or ""))
    except ValueError as e:
        _bad(str(e))


@app.get("/api/local/ollama/pull")
def local_ollama_pull_status():
    return local_models.pull_status()


@app.post("/api/workspace")
async def set_workspace(request: Request):
    path = str((await _json(request)).get("path") or "").strip().strip('"')
    if path and not Path(path).is_dir():
        _bad("That folder doesn't exist.")
    s = settings.load()
    path = str(Path(path).resolve()) if path else ""
    recent = [p for p in [path, *s.get("recent_workspaces", [])] if p][:8]
    settings.update({"workspace": path, "recent_workspaces": list(dict.fromkeys(recent))})
    return state()


@app.get("/api/git/status")
def git_status():
    ws = settings.load().get("workspace") or ""
    if not ws or not gitdrv.is_repo(ws):
        return {"repo": False}
    try:
        return {"repo": True, "status": gitdrv.status(ws), "log": gitdrv.log(ws, 8)}
    except gitdrv.GitError as e:
        return {"repo": True, "error": str(e)[:300]}


# ---------------------------------------------------------------- chat
@app.post("/api/chat")
async def chat(request: Request):
    body = await _json(request)
    text = str(body.get("text") or "").strip()
    ids = body.get("attachments") or []
    if not isinstance(ids, list) or len(ids) > uploads.MAX_FILES:
        _bad(f"You can attach up to {uploads.MAX_FILES} files.")
    if any(uploads.path_for(i) is None for i in ids):
        _bad("unknown attachment")
    if not text and ids:
        text = "Have a look at this." if len(ids) == 1 else "Have a look at these."
    if not text:
        _bad("say something")
    if len(text) > 20000:
        _bad("that message is too long")
    q: queue.Queue = queue.Queue()

    def work():
        try:
            agent.run_turn(text, q.put, attachments=ids)
        except agent.Busy as e:
            q.put({"type": "error", "message": str(e)})
        finally:
            q.put(None)

    threading.Thread(target=work, daemon=True, name="turn").start()

    def stream():
        while True:
            ev = q.get()
            if ev is None:
                break
            yield f"data: {json.dumps(ev)}\n\n"

    return StreamingResponse(stream(), media_type="text/event-stream")


@app.post("/api/chat/stop")
def chat_stop():
    agent.cancel()
    return {"ok": True}


@app.get("/api/history")
def get_history():
    return {"history": mind_store.history()[-200:]}


@app.post("/api/history/clear")
def clear_history():
    mind_store.clear_history()
    return {"ok": True}


@app.get("/api/approvals")
def list_approvals():
    return {"pending": approvals.manager.pending()}


@app.post("/api/approvals/{rid}")
async def answer_approval(rid: str, request: Request):
    choice = str((await _json(request)).get("choice") or "")
    try:
        ok = approvals.manager.answer(rid, choice)
    except ValueError as e:
        _bad(str(e))
    return {"ok": ok}


@app.post("/api/approvals/always/remove")
async def remove_always(request: Request):
    key = str((await _json(request)).get("key") or "")
    s = settings.load()
    return {"settings": settings.update({"always_allow": [k for k in s["always_allow"] if k != key]})}


# ---------------------------------------------------------------- the mind map
@app.get("/api/mind/nodes")
def mind_nodes():
    return mindviz.nodes()


@app.get("/api/mind/graph")
def mind_graph():
    return mindviz.graph()


@app.get("/api/mind/events")
def mind_events(since: int = 0):
    return events.since(since)


# ---------------------------------------------------------------- memory management
@app.get("/api/mind/all")
def mind_all():
    return {"memories": mind_store.memories(), "knowledge": mind_store.knowledge(), "journal": mind_store.journal(),
            "thoughts": mind_store.thoughts()[-100:], "personality": persona.load_sheet(),
            "seed": settings.load().get("personality_seed", "")}


@app.post("/api/memories")
async def add_memory(request: Request):
    b = await _json(request)
    try:
        return mind_store.add_memory(str(b.get("text") or ""), bool(b.get("pinned")), bool(b.get("secret")))
    except ValueError as e:
        _bad(str(e))


@app.patch("/api/memories/{mid}")
async def edit_memory(mid: str, request: Request):
    b = await _json(request)
    try:
        return mind_store.update_memory(mid, **{k: b[k] for k in ("text", "pinned", "secret") if k in b})
    except KeyError:
        _bad("no such memory", 404)


@app.delete("/api/memories/{mid}")
def remove_memory(mid: str):
    try:
        mind_store.delete_memory(mid)
    except KeyError:
        _bad("no such memory", 404)
    return {"ok": True}


@app.post("/api/knowledge")
async def add_note(request: Request):
    b = await _json(request)
    try:
        return mind_store.add_knowledge(str(b.get("title") or ""), str(b.get("content") or ""),
                                        str(b.get("category") or ""), bool(b.get("secret")))
    except ValueError as e:
        _bad(str(e))


@app.patch("/api/knowledge/{kid}")
async def edit_note(kid: str, request: Request):
    b = await _json(request)
    try:
        return mind_store.update_knowledge(kid, **{k: b[k] for k in ("title", "content", "category", "secret") if k in b})
    except KeyError:
        _bad("no such note", 404)


@app.delete("/api/knowledge/{kid}")
def remove_note(kid: str):
    try:
        mind_store.delete_knowledge(kid)
    except KeyError:
        _bad("no such note", 404)
    return {"ok": True}


@app.delete("/api/journal/{date}")
def remove_journal(date: str):
    mind_store.delete_journal(date)
    return {"ok": True}


@app.post("/api/thoughts/clear")
def clear_thoughts():
    mind_store.clear_thoughts()
    return {"ok": True}


@app.put("/api/personality")
async def put_personality(request: Request):
    persona.save_sheet(str((await _json(request)).get("text") or ""))
    return {"personality": persona.load_sheet()}


@app.post("/api/personality/undo")
def undo_personality():
    try:
        return {"personality": persona.undo_sheet()}
    except ValueError as e:
        _bad(str(e))


@app.post("/api/personality/reset")
def reset_personality():
    return {"personality": persona.reset_sheet(settings.load().get("personality_seed", ""))}


@app.post("/api/personality/reflect")
def reflect():
    return {"result": agent.reflect_now(), "personality": persona.load_sheet()}


@app.post("/api/personality/preview")
async def preview_personality(request: Request):
    """Setup's personality stage: let the companion say hello in the personality being designed (no history, no tools)."""
    b = await _json(request)
    s = {**settings.load(), "personality_seed": str(b.get("seed") or "")[:1200]}
    system = persona.BASE_PROMPT.format(name=persona._name(s)) + "\n\n" + persona.identity(s) + (
        "\n\nYour personality (stay consistent with it):\n" + s["personality_seed"] if s["personality_seed"] else "")
    try:
        out = llm.from_settings(s).stream([{"role": "system", "content": system},
                                           {"role": "user", "content": "Hi! Introduce yourself in two or three sentences."}],
                                          max_tokens=300)
        return {"text": persona.extract_thought(out["content"])[0].strip()}
    except llm.LLMError as e:
        return {"error": str(e)}


# ---------------------------------------------------------------- avatar & voice
def _safe_name(name: str, exts: tuple) -> str:
    stem = re.sub(r"[^A-Za-z0-9_.-]", "_", Path(name or "file").name)[:60]
    if not stem.lower().endswith(exts):
        _bad(f"expected a {' or '.join(exts)} file")
    return stem


async def _read_capped(request: Request, cap: int) -> bytes:
    data = bytearray()
    async for chunk in request.stream():
        data.extend(chunk)
        if len(data) > cap:
            _bad(f"file is larger than {cap // (1024 * 1024)} MB", 413)
    return bytes(data)


@app.post("/api/avatar")
async def upload_avatar(request: Request, name: str = "avatar.vrm"):
    _safe_name(name, (".vrm",))
    data = await _read_capped(request, MAX_AVATAR)
    if data[:4] != b"glTF":
        _bad("that doesn't look like a VRM (glTF binary) file")
    target = paths.sub("avatars") / "avatar.vrm"
    tmp = target.with_suffix(".tmp")
    tmp.write_bytes(data)
    tmp.replace(target)
    settings.update({"avatar": {"file": "avatar.vrm", "enabled": True}})
    return {"ok": True}


@app.get("/api/avatar")
def get_avatar():
    p = paths.sub("avatars") / "avatar.vrm"
    if not p.is_file():
        _bad("no avatar", 404)
    return FileResponse(p, media_type="model/gltf-binary")


@app.delete("/api/avatar")
def delete_avatar():
    (paths.sub("avatars") / "avatar.vrm").unlink(missing_ok=True)
    settings.update({"avatar": {"file": "", "enabled": False}})
    return {"ok": True}


# ---- chat attachments: images and text files (uploads.py). One file per request, raw bytes, capped while streaming.
@app.post("/api/uploads")
async def upload_file(request: Request, name: str = "file", type: str = ""):
    data = await _read_capped(request, uploads.MAX_IMAGE_BYTES)
    try:
        return uploads.save(data, name, type)
    except uploads.UploadError as e:
        _bad(str(e), 415)


@app.get("/api/uploads/{file_id}")
def get_upload(file_id: str):
    info = uploads.describe(file_id)
    if not info:
        _bad("no such file", 404)
    return FileResponse(uploads.path_for(file_id), media_type=info["type"], headers={"Content-Disposition": "inline"})


@app.get("/api/shots/{shot_id}")
def get_shot(shot_id: str):
    """A screenshot the companion took (shots.py), for the thumbnail in the chat."""
    p = shots.path_for(shot_id)
    if not p:
        _bad("no such screenshot", 404)
    return FileResponse(p, media_type="image/jpeg", headers={"Content-Disposition": "inline"})


# ---- voice design: a written description -> one sample clip (voice_design.py) -> Chatterbox's reference
SAMPLE_TEXT = ("Hi, it's {name}. I'm really looking forward to working on your code with you. "
               "Let's see what we can build together today.")


def _candidate() -> Path:
    return paths.sub("voices") / "candidate.wav"


@app.post("/api/voice/design")
async def design_voice(request: Request):
    prompt = " ".join(str((await _json(request)).get("prompt") or "").split())
    if not 8 <= len(prompt) <= 600:
        _bad("Describe the voice in a sentence or two (8-600 characters).")
    s = settings.update({"voice": {"design_prompt": prompt}})
    try:
        voice_setup.design_voice(prompt, SAMPLE_TEXT.format(name=settings.display_name(s)), _candidate())
    except RuntimeError as e:
        _bad(str(e))
    return {"design": voice_setup.design_status()}


@app.get("/api/voice/design")
def design_status():
    return {"design": voice_setup.design_status(), "candidate": _candidate().is_file(),
            "reference": bool(tts.reference_path(settings.load()))}


# ---- voice setup: everything voice needs, installed from inside the app (voice_setup.py)
@app.get("/api/voice/setup")
def voice_setup_status(hardware: bool = False):
    out = voice_setup.status()
    if hardware:
        out["hardware"] = voice_setup.hardware()
    return out


@app.post("/api/voice/setup/{action}")
def voice_setup_action(action: str):
    try:
        if action == "start":
            voice_setup.start_setup()
        elif action == "pause":
            voice_setup.pause_setup()
        elif action == "repair":
            voice_setup.repair()
        elif action == "remove":
            voice_setup.remove()
            settings.update({"voice": {"engine": "none", "reference": ""}})
        else:
            _bad("start, pause, repair or remove")
    except RuntimeError as e:
        _bad(str(e))
    return voice_setup.status()


@app.get("/api/voice/candidate")
def voice_candidate():
    if not _candidate().is_file():
        _bad("no designed voice yet", 404)
    return FileResponse(_candidate(), media_type="audio/wav")


@app.post("/api/voice/keep")
def keep_voice():
    """Use the designed sample as the voice from now on."""
    if not _candidate().is_file():
        _bad("Design a voice first.")
    _candidate().replace(paths.sub("voices") / "reference.wav")
    return {"settings": settings.update({"voice": {"reference": "reference.wav"}})}


@app.post("/api/tts")
async def speak(request: Request):
    text = str((await _json(request)).get("text") or "")
    try:
        audio, mime = await run_in_threadpool(tts.synthesize, text)   # may wait for the engine to start
    except tts.TTSError as e:
        return JSONResponse({"error": str(e)}, status_code=409)
    return Response(audio, media_type=mime)


# ---------------------------------------------------------------- components, discord, hermes
@app.get("/api/components")
def components_status():
    return components.status()


@app.post("/api/components/{name}/install")
def components_install(name: str):
    try:
        components.install(name)
    except (ValueError, RuntimeError) as e:
        _bad(str(e))
    return components.status()



@app.get("/api/discord")
def discord_status():
    return discord_bot.status()


@app.post("/api/discord/{action}")
def discord_action(action: str):
    try:
        if action == "start":
            return discord_bot.start()
        if action == "stop":
            return discord_bot.stop()
    except RuntimeError as e:
        _bad(str(e))
    _bad("start or stop")


@app.post("/api/hermes/check")
def hermes_check():
    return hermes.check(settings.load())


# ---------------------------------------------------------------- the UI
@app.get("/")
def index():
    return FileResponse(paths.static_dir() / "index.html")


app.mount("/", StaticFiles(directory=str(paths.static_dir())), name="static")
