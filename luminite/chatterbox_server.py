"""A tiny local Chatterbox TTS server. Runs with the Chatterbox venv's python (never inside the app itself, so
PyTorch never loads in Lumi-Nite's process):

    <venv python> chatterbox_server.py --port 8004

POST /tts {"text", "reference_b64"?, "temperature"?} -> audio/wav;  GET /health -> {"ok": true}
Binds 127.0.0.1 only. Standard library + chatterbox-tts (MIT code and weights) + its own dependencies.
"""

import argparse
import base64
import io
import json
import os
import tempfile
import threading
import wave
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

_model = None
_lock = threading.Lock()
MAX_BODY = 20 * 1024 * 1024


def model():
    global _model
    if _model is None:
        import torch
        device = "cuda" if torch.cuda.is_available() else "cpu"
        try:
            from chatterbox.tts_turbo import ChatterboxTurboTTS
            _model = ChatterboxTurboTTS.from_pretrained(device=device)
        except ImportError:
            from chatterbox.tts import ChatterboxTTS
            _model = ChatterboxTTS.from_pretrained(device=device)
    return _model


def to_wav(samples, rate) -> bytes:
    import numpy as np
    a = np.clip(samples.squeeze().detach().cpu().numpy(), -1, 1)
    pcm = (a * 32767).astype("<i2").tobytes()
    buf = io.BytesIO()
    with wave.open(buf, "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(int(rate))
        w.writeframes(pcm)
    return buf.getvalue()


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def _send(self, code, body, ctype="application/json"):
        self.send_response(code)
        self.send_header("Content-Type", ctype)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        if self.path == "/health":
            self._send(200, b'{"ok": true}')
        else:
            self._send(404, b"{}")

    def do_POST(self):
        if self.path != "/tts":
            return self._send(404, b"{}")
        n = int(self.headers.get("Content-Length") or 0)
        if n <= 0 or n > MAX_BODY:
            return self._send(413, b'{"error": "body too large"}')
        try:
            req = json.loads(self.rfile.read(n))
            text = str(req.get("text") or "")[:3000]
            ref = None
            if req.get("reference_b64"):
                fd, ref = tempfile.mkstemp(suffix=".wav")
                with os.fdopen(fd, "wb") as f:
                    f.write(base64.b64decode(req["reference_b64"]))
            with _lock:
                m = model()
                kw = {"audio_prompt_path": ref} if ref else {}
                wav = m.generate(text, temperature=float(req.get("temperature") or 0.85), **kw)
            if ref:
                os.unlink(ref)
            self._send(200, to_wav(wav, m.sr), "audio/wav")
        except Exception as e:   # noqa: BLE001
            self._send(500, json.dumps({"error": str(e)[:300]}).encode())


if __name__ == "__main__":
    ap = argparse.ArgumentParser()
    ap.add_argument("--port", type=int, default=8004)
    port = ap.parse_args().port
    ThreadingHTTPServer(("127.0.0.1", port), Handler).serve_forever()
