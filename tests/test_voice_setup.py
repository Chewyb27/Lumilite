"""Voice setup: the GPU/CPU decision, resuming after an interruption, plain-language errors, and the speech engine
recovering by itself. Nothing here downloads anything: the step runner and the engine are faked."""

import time

import httpx
import pytest

from luminite import settings, tts, voice_setup as vs


@pytest.fixture(autouse=True)
def fresh(monkeypatch):
    vs._job.clear()
    vs._job["state"] = "idle"
    monkeypatch.setattr(vs, "uv_path", lambda: "uv")
    monkeypatch.setattr(vs, "gpus", lambda: [])
    yield
    vs._job.clear()
    vs._job["state"] = "idle"


def _wait(states=("done", "failed", "paused")):
    for _ in range(300):
        if vs._job.get("state") in states:
            return vs._job
        time.sleep(0.01)
    raise AssertionError(f"setup still {vs._job.get('state')}")


# ---------------------------------------------------------------- what the PC can do
def test_nvidia_smi_output_is_parsed():
    out = "NVIDIA GeForce RTX 3060 Ti, 8192, 2688\nNVIDIA GeForce GT 710, 2048, 1900\ngarbage\n"
    assert vs.parse_gpus(out) == [{"name": "NVIDIA GeForce RTX 3060 Ti", "total_mb": 8192, "free_mb": 2688},
                                  {"name": "NVIDIA GeForce GT 710", "total_mb": 2048, "free_mb": 1900}]
    assert vs.parse_gpus("") == []


def test_plan_picks_gpu_or_cpu_and_says_why():
    gpu = vs.plan([{"name": "RTX 3060", "total_mb": 12288, "free_mb": 11000}], ram=16, free_gb=200)
    assert gpu["mode"] == "gpu" and gpu["backend"] == "cu124" and gpu["ok"] and "RTX 3060" in gpu["summary"]
    none = vs.plan([], ram=16, free_gb=200)
    assert none["mode"] == "cpu" and none["backend"] == "cpu" and none["ok"] and "processor" in none["summary"]
    small = vs.plan([{"name": "GT 710", "total_mb": 2048, "free_mb": 1900}], ram=16, free_gb=200)
    assert small["mode"] == "cpu" and "too little" in small["summary"]


def test_plan_refuses_with_a_reason_when_the_pc_cannot_do_it():
    full = vs.plan([], ram=16, free_gb=3)
    assert not full["ok"] and "free disk space" in full["problems"][0]
    tiny = vs.plan([], ram=4, free_gb=200)
    assert not tiny["ok"] and "Text chat still works" in tiny["problems"][0]


def test_errors_say_what_to_do_next():
    assert "disk is full" in vs.explain("error: No space left on device (os error 112)", "x", 16)
    assert "internet connection" in vs.explain("error sending request for url (https://pypi.org/...)", "x")
    assert "antivirus" in vs.explain("failed to remove file: Access is denied. (os error 5)", "x")
    assert "Start over" in vs.explain("error: uv trampoline failed to spawn Python child process", "x")
    other = vs.explain("something odd", "Installing the speech engine")
    assert "Installing the speech engine" in other and "Continue" in other and "Copy details" in other


# ---------------------------------------------------------------- the setup job
def _fake_steps(monkeypatch, fail_at=None, ran=None):
    def do(step, backend):
        if ran is not None:
            ran.append(step["id"])
        if step["id"] == fail_at:
            vs._job["log"].append("error sending request: connection reset")
            return False
        if step["id"] in vs.PACKAGES:
            py = vs.venv_python(step["id"])
            py.parent.mkdir(parents=True, exist_ok=True)
            py.write_text("")
        return True
    monkeypatch.setattr(vs, "_do", do)
    monkeypatch.setattr(vs, "hardware", lambda: vs.plan([], ram=16, free_gb=200))


def test_setup_runs_every_step_and_becomes_ready(monkeypatch):
    ran = []
    _fake_steps(monkeypatch, ran=ran)
    assert not vs.ready()
    vs.start_setup()
    job = _wait()
    assert job["state"] == "done" and vs.ready()
    assert ran == ["python", "chatterbox", "voicedesign", "model-speech", "model-design", "check"]


def test_interrupted_setup_carries_on_where_it_stopped(monkeypatch):
    ran = []
    _fake_steps(monkeypatch, fail_at="model-speech", ran=ran)
    vs.start_setup()
    job = _wait()
    assert job["state"] == "failed" and "internet connection" in job["error"] and not vs.ready()
    assert vs.status()["started"]
    ran.clear()
    _fake_steps(monkeypatch, ran=ran)           # the connection is back
    vs.start_setup()
    assert _wait()["state"] == "done" and vs.ready()
    assert ran == ["model-speech", "model-design", "check"]   # finished steps were not repeated


def test_setup_refuses_clearly_without_space(monkeypatch):
    monkeypatch.setattr(vs, "hardware", lambda: vs.plan([], ram=16, free_gb=2))
    with pytest.raises(vs.VoiceError, match="free disk space"):
        vs.start_setup()


def test_setup_says_so_when_the_installer_tool_is_missing(monkeypatch):
    monkeypatch.setattr(vs, "uv_path", lambda: None)
    monkeypatch.setattr(vs, "hardware", lambda: vs.plan([], ram=16, free_gb=200))
    with pytest.raises(vs.VoiceError, match="Reinstall Lumi-Nite"):
        vs.start_setup()


# ---------------------------------------------------------------- speaking recovers by itself
def _voice_on(home):
    (home / "voices").mkdir(parents=True, exist_ok=True)
    (home / "voices" / "reference.wav").write_bytes(b"RIFF....WAVE")
    return settings.update({"voice": {"engine": "chatterbox", "reference": "reference.wav"}})


def test_speech_restarts_the_engine_once_when_it_has_died(home, monkeypatch):
    s = _voice_on(home)
    starts, stops = [], []
    monkeypatch.setattr(vs, "ensure_service", lambda *a, **k: starts.append(1) or "http://engine")
    monkeypatch.setattr(vs, "stop_service", lambda: stops.append(1))

    def post(url, **kw):
        if len(starts) == 1:
            raise httpx.ConnectError("engine is gone")
        return httpx.Response(200, content=b"WAV")
    monkeypatch.setattr(tts.httpx, "post", post)
    assert tts.synthesize("hello", s) == (b"WAV", "audio/wav")
    assert len(starts) == 2 and len(stops) == 1


def test_speech_gives_up_with_instructions_after_two_failures(home, monkeypatch):
    s = _voice_on(home)
    monkeypatch.setattr(vs, "ensure_service", lambda *a, **k: "http://engine")
    monkeypatch.setattr(vs, "stop_service", lambda: None)
    monkeypatch.setattr(tts.httpx, "post", lambda url, **kw: httpx.Response(500, json={"error": "boom"}))
    with pytest.raises(tts.TTSError, match="Repair voice"):
        tts.synthesize("hello", s)


def test_speech_without_setup_says_where_to_go(home):
    s = _voice_on(home)
    with pytest.raises(tts.TTSError, match="Set up voice"):
        tts.synthesize("hello", s)


# ---------------------------------------------------------------- model downloads resume
import hashlib
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

from luminite import model_fetch

DATA = bytes(range(256)) * 4000          # about 1 MB


@pytest.fixture
def model_host():
    seen = []

    class H(BaseHTTPRequestHandler):
        def log_message(self, *a):
            pass

        def do_GET(self):
            rng = self.headers.get("Range")
            start = int(rng[6:-1]) if rng else 0
            seen.append(start)
            body = DATA[start:]
            self.send_response(206 if rng else 200)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            if self.path == "/flaky" and len(seen) == 1:      # the line drops a third of the way through
                self.wfile.write(body[:len(body) // 3])
                self.wfile.flush()
                self.connection.close()
                return
            self.wfile.write(body)
    srv = ThreadingHTTPServer(("127.0.0.1", 0), H)
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    yield f"http://127.0.0.1:{srv.server_address[1]}", seen
    srv.shutdown()


def test_download_carries_on_after_the_connection_drops(model_host, tmp_path, monkeypatch):
    monkeypatch.setattr(model_fetch, "CHUNK", 16 * 1024)     # small pieces, so what arrived before the drop is on disk
    base, seen = model_host
    dest = tmp_path / "m" / "model.safetensors"
    with httpx.Client() as c:
        model_fetch.fetch(c, f"{base}/flaky", dest, len(DATA), hashlib.sha256(DATA).hexdigest(), sleep=lambda s: None)
    assert dest.read_bytes() == DATA and not dest.with_name("model.safetensors.part").exists()
    assert seen[0] == 0 and seen[1] > 0                      # the second request asked only for the rest


def test_download_continues_a_part_file_from_an_earlier_run(model_host, tmp_path):
    base, seen = model_host
    dest = tmp_path / "model.safetensors"
    dest.with_name("model.safetensors.part").write_bytes(DATA[:300_000])
    with httpx.Client() as c:
        model_fetch.fetch(c, f"{base}/ok", dest, len(DATA), hashlib.sha256(DATA).hexdigest())
        model_fetch.fetch(c, f"{base}/ok", dest, len(DATA), None)          # already complete: no request at all
    assert dest.read_bytes() == DATA and seen == [300_000]


def test_damaged_download_is_rejected_not_kept(model_host, tmp_path):
    base, _ = model_host
    dest = tmp_path / "model.safetensors"
    with httpx.Client() as c, pytest.raises(model_fetch.FetchError, match="damaged"):
        model_fetch.fetch(c, f"{base}/ok", dest, len(DATA), "0" * 64)
    assert not dest.exists() and not dest.with_name("model.safetensors.part").exists()
