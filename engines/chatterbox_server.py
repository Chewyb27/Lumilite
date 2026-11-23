"""A tiny local Chatterbox TTS server. Runs with the Chatterbox venv's python (never inside the app itself, so
PyTorch never loads in Lumi-Nite's process):

    <venv python> chatterbox_server.py --port 8004 [--device auto|cuda|cpu] [--parent-pid N] [--model-dir DIR]

POST /tts {"text", "reference_b64"?, "temperature"?} -> audio/wav
GET /health -> {"ok": true, "ready": bool, "device": "cuda"|"cpu"|"", "error": ""}

The model loads in the background as soon as the server starts, so /health answers at once and says when speech is
ready. If the graphics card can't take the model (too little free memory, unsupported card) it loads on the processor
instead of failing. With --parent-pid the server exits when the app that started it goes away, so a crash never leaves
it holding memory. Binds 127.0.0.1 only. Standard library + chatterbox-tts (MIT code and weights) + its dependencies.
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
_state = {"ready": False, "device": "", "error": ""}
MAX_BODY = 20 * 1024 * 1024


def load(device: str = "auto", model_dir: str = "") -> None:
    global _model
    try:
        import torch
        from chatterbox.tts_turbo import ChatterboxTurboTTS
        cuda = torch.cuda.is_available()
        order = ["cpu"] if device == "cpu" or not cuda else ["cuda", "cpu"]
        last = None
        for d in order:
            try:
                print(f"loading the voice model on {d}", flush=True)
                _model = (ChatterboxTurboTTS.from_local(model_dir, d) if model_dir
                          else ChatterboxTurboTTS.from_pretrained(device=d))
                _state.update(ready=True, device=d, error="")
                print(f"ready on {d}", flush=True)
                return
            except Exception as e:   # noqa: BLE001 -- e.g. CUDA out of memory: try the processor
                last = e
                print(f"could not load on {d}: {type(e).__name__}: {str(e)[:300]}", flush=True)
                if d == "cuda":
                    try:
                        torch.cuda.empty_cache()
                    except Exception:   # noqa: BLE001
                        pass
        _state["error"] = f"{type(last).__name__}: {str(last)[:300]}"
    except Exception as e:   # noqa: BLE001
        _state["error"] = f"{type(e).__name__}: {str(e)[:300]}"
        print(f"error: {_state['error']}", flush=True)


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


def watch_parent(pid: int) -> None:
    """Exit when the app that started this server is gone."""
    if os.name == "nt":
        import ctypes
        k = ctypes.windll.kernel32
        k.OpenProcess.restype = ctypes.c_void_p
        h = k.OpenProcess(0x00100000, False, pid)   # SYNCHRONIZE
        if not h:
            os._exit(0)
        k.WaitForSingleObject(ctypes.c_void_p(h), 0xFFFFFFFF)
    else:
        import time
        while os.getppid() == pid:
            time.sleep(2)
    os._exit(0)


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def _send(self, code, body, ctype="application/json"):
        self.send_response(code)
        self.send_header("Content-Type", ctype)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        try:
            self.wfile.write(body)
        except OSError:
            pass          # the app stopped waiting for this answer; nothing to do

    def do_GET(self):
        if self.path == "/health":
            self._send(200, json.dumps({"ok": True, **_state}).encode())
        else:
            self._send(404, b"{}")

    def do_POST(self):
        if self.path != "/tts":
            return self._send(404, b"{}")
        n = int(self.headers.get("Content-Length") or 0)
        if n <= 0 or n > MAX_BODY:
            return self._send(413, b'{"error": "body too large"}')
        if not _state["ready"]:
            return self._send(503, json.dumps({"error": _state["error"] or "the voice model is still loading"}).encode())
        ref = None
        try:
            req = json.loads(self.rfile.read(n))
            text = str(req.get("text") or "")[:3000]
            if req.get("reference_b64"):
                fd, ref = tempfile.mkstemp(suffix=".wav")
                with os.fdopen(fd, "wb") as f:
                    f.write(base64.b64decode(req["reference_b64"]))
            with _lock:
                kw = {"audio_prompt_path": ref} if ref else {}
                wav = _model.generate(text, temperature=float(req.get("temperature") or 0.8), **kw)
            self._send(200, to_wav(wav, _model.sr), "audio/wav")
        except Exception as e:   # noqa: BLE001
            print(f"tts error: {type(e).__name__}: {str(e)[:300]}", flush=True)
            self._send(500, json.dumps({"error": str(e)[:300]}).encode())
        finally:
            if ref:
                try:
                    os.unlink(ref)
                except OSError:
                    pass


if __name__ == "__main__":
    ap = argparse.ArgumentParser()
    ap.add_argument("--port", type=int, default=8004)
    ap.add_argument("--device", default="auto", choices=("auto", "cuda", "cpu"))
    ap.add_argument("--parent-pid", type=int, default=0)
    ap.add_argument("--model-dir", default="", help="load the model from this folder instead of the Hugging Face cache")
    args = ap.parse_args()
    if args.parent_pid:
        threading.Thread(target=watch_parent, args=(args.parent_pid,), daemon=True).start()
    threading.Thread(target=load, args=(args.device, args.model_dir), daemon=True).start()
    ThreadingHTTPServer(("127.0.0.1", args.port), Handler).serve_forever()
