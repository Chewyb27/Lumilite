"""The companion's voice. Optional: text-only is a first-class mode and nothing else depends on this.

  chatterbox  (default when voice is on) Resemble AI's Chatterbox -- MIT code AND weights. Runs as a local server
              (chatterbox_server.py) in its own venv that the user installs from Settings -> Voice; it pulls
              PyTorch, so it never ships in the app. Clones the sample clip designed from the user's written
              description (voice_design.py); the user never records or uploads anyone's voice.
  fish        Fish Audio's cloud API, user-opted. Their weights are CC-BY-NC-SA (non-commercial); the UI says so at
              the point of choice and needs an explicit acknowledgement before it is used.
"""

from __future__ import annotations

import base64

import httpx

from . import events, keystore, paths, settings


class TTSError(RuntimeError):
    pass


def reference_path(s: dict):
    name = (s.get("voice") or {}).get("reference") or ""
    if not name:
        return None
    p = (paths.sub("voices") / name).resolve()
    if paths.sub("voices").resolve() not in p.parents or not p.is_file():
        return None
    return p


def synthesize(text: str, s: dict | None = None) -> tuple[bytes, str]:
    """(audio bytes, mime type)."""
    s = s or settings.load()
    v = s["voice"]
    text = (text or "").strip()[:3000]
    if not text:
        raise TTSError("nothing to say")
    events.emit("speak", phase="start", chars=len(text))
    try:
        if v["engine"] == "chatterbox":
            return _chatterbox(text, v, reference_path(s))
        if v["engine"] == "fish":
            if not v.get("fish_nc_ack"):
                raise TTSError("Fish Audio is non-commercial; confirm that in Settings -> Voice first.")
            return _fish(text, v)
        raise TTSError("Voice is off.")
    finally:
        events.emit("speak", phase="end")


def _chatterbox(text, v, ref) -> tuple[bytes, str]:
    if not ref:
        raise TTSError("Design a voice first (Settings -> Voice): describe it, listen, keep it.")
    url = (v.get("chatterbox_url") or "").rstrip("/")
    body = {"text": text, "temperature": 0.85, "reference_b64": base64.b64encode(ref.read_bytes()).decode()}
    try:
        r = httpx.post(f"{url}/tts", json=body, timeout=120)
    except httpx.HTTPError:
        raise TTSError("Chatterbox isn't running. Start it in Settings -> Voice.")
    if r.status_code != 200:
        raise TTSError(f"Chatterbox answered HTTP {r.status_code}.")
    return r.content, "audio/wav"


def _fish(text, v) -> tuple[bytes, str]:
    key = keystore.get_secret("fish")
    if not key:
        raise TTSError("Add your Fish Audio key under Keys.")
    body = {"text": text, "format": "mp3"}
    if v.get("fish_reference_id"):
        body["reference_id"] = v["fish_reference_id"]
    try:
        r = httpx.post("https://api.fish.audio/v1/tts", json=body, timeout=120,
                       headers={"Authorization": f"Bearer {key}", "model": v.get("fish_model") or "s1"})
    except httpx.HTTPError as e:
        raise TTSError(f"Couldn't reach Fish Audio ({type(e).__name__}).")
    if r.status_code != 200:
        raise TTSError(f"Fish Audio answered HTTP {r.status_code}.")
    return r.content, "audio/mpeg"
