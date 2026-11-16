"""Running the brain on this PC: finding a local server, the suggestion, the download, and errors in plain words.
No real Ollama is needed: a tiny fake one answers /api/tags and /api/pull."""

import json
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

import pytest
from fastapi.testclient import TestClient

from luminite import llm, local_models, server, settings

H = {"X-LumiNite-Token": server.TOKEN}


@pytest.fixture
def client():
    server.allow_port(0)
    return TestClient(server.app, base_url="http://127.0.0.1:0")


class FakeOllama(BaseHTTPRequestHandler):
    models = ["qwen3:8b"]

    def log_message(self, *a):
        pass

    def _json(self, obj):
        body = json.dumps(obj).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        self._json({"models": [{"name": m} for m in self.models]})

    def do_POST(self):
        req = json.loads(self.rfile.read(int(self.headers.get("Content-Length") or 0)) or b"{}")
        self.send_response(200)
        self.send_header("Content-Type", "application/x-ndjson")
        self.end_headers()
        if req.get("model") == "nope:1b":
            lines = [{"error": "pull model manifest: file does not exist"}]
        else:
            lines = [{"status": "pulling manifest"},
                     {"status": "pulling aaa", "digest": "sha256:aaa", "total": 1000, "completed": 400},
                     {"status": "pulling aaa", "digest": "sha256:aaa", "total": 1000, "completed": 1000},
                     {"status": "pulling bbb", "digest": "sha256:bbb", "total": 50, "completed": 50},
                     {"status": "success"}]
        for line in lines:
            self.wfile.write(json.dumps(line).encode() + b"\n")
            self.wfile.flush()


@pytest.fixture
def ollama(monkeypatch):
    srv = ThreadingHTTPServer(("127.0.0.1", 0), FakeOllama)
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    monkeypatch.setattr(local_models, "OLLAMA", f"http://127.0.0.1:{srv.server_address[1]}")
    local_models._set(state="idle", model="", status="", done=0, total=0, error="")
    yield srv
    srv.shutdown()


def _wait_pull():
    for _ in range(100):
        st = local_models.pull_status()
        if st["state"] != "running":
            return st
        time.sleep(0.05)
    raise AssertionError("the download never finished")


def test_suggestion_fits_the_graphics_card():
    assert local_models.suggest({"gpu": "", "vram_gb": 0})["model"] == "qwen3:4b"
    assert "processor" in local_models.suggest({"gpu": "", "vram_gb": 0})["why"]
    assert local_models.suggest({"gpu": "RTX 3060 Ti", "vram_gb": 8})["model"] == "qwen3:8b"
    assert local_models.suggest({"gpu": "RTX 4070", "vram_gb": 12})["model"] == "qwen3:14b"
    assert local_models.suggest({"gpu": "RTX 4090", "vram_gb": 24})["model"] == "qwen3:30b"


def test_scan_reports_what_is_running(ollama, monkeypatch):
    monkeypatch.setattr(local_models, "hardware", lambda: {"gpu": "RTX 3060 Ti", "vram_gb": 8.0, "ram_gb": 32.0})
    real = local_models._models
    monkeypatch.setattr(local_models, "_models", lambda s: real(s) if s["kind"] == "ollama" else None)
    out = local_models.scan()
    by = {s["kind"]: s for s in out["servers"]}
    assert by["ollama"]["running"] and by["ollama"]["models"] == ["qwen3:8b"]
    assert not by["lmstudio"]["running"] and not by["llamacpp"]["running"]
    assert out["suggestion"]["model"] == "qwen3:8b"


def test_download_reports_progress_and_finishes(ollama):
    local_models.pull("qwen3:8b")
    st = _wait_pull()
    assert st["state"] == "done" and st["done"] == st["total"] == 1050


def test_download_of_an_unknown_model_says_so(ollama):
    local_models.pull("nope:1b")
    st = _wait_pull()
    assert st["state"] == "failed" and "no model called nope:1b" in st["error"]


def test_model_names_are_checked(client):
    for bad in ("", "../x", "a b", "x; rm -rf /"):
        with pytest.raises(ValueError):
            local_models.pull(bad)
    assert client.post("/api/local/ollama/pull", json={"model": "a b"}, headers=H).status_code == 400
    assert client.get("/api/local/scan").status_code == 401         # locked like every other route


def test_local_errors_are_in_plain_words():
    assert "ollama pull qwen3:8b" in llm._explain(404, '{"error":"model not found"}', "ollama", model="qwen3:8b")
    assert "can't use tools" in llm._explain(400, "registry.ollama.ai/library/gemma3 does not support tools", "ollama", model="gemma3")
    assert "--jinja" in llm._explain(500, "tools param requires --jinja flag", "llamacpp", model="local")
    assert "no model loaded" in llm._explain(404, "No models loaded", "lmstudio", model="x")
    assert "context window" in llm._explain(400, "the request exceeds the available context size", "llamacpp")
    # a cloud provider's 404 keeps the general message
    assert "ollama" not in llm._explain(404, "model not found", "nim", model="x").lower()


def test_an_unreachable_local_server_says_how_to_start_it():
    c = llm.Client("ollama", "http://127.0.0.1:9/v1", "qwen3:8b")
    with pytest.raises(llm.LLMError) as e:
        c.models()
    assert "Start Ollama" in str(e.value)
    c = llm.Client("lmstudio", "http://127.0.0.1:9/v1", "x")
    with pytest.raises(llm.LLMError) as e:
        c.complete("hi")
    assert "Developer tab" in str(e.value)


def test_connection_test_for_a_local_model_gets_a_real_reply(client, fake_llm):
    url, _ = fake_llm
    settings.update({"provider": {"kind": "llamacpp", "base_url": url, "model": "fake-model"}})
    r = client.post("/api/provider/test", headers=H).json()
    assert r["ok"] and r["said"] and r["model"] == "fake-model"
    # a model the server doesn't have is caught before any chat
    settings.update({"provider": {"kind": "ollama", "base_url": url, "model": "missing:1b"}})
    r = client.post("/api/provider/test", headers=H).json()
    assert not r["ok"] and "missing:1b isn't there" in r["error"]
    settings.update({"provider": {"kind": "lmstudio", "base_url": url, "model": ""}})
    assert "no model is chosen" in client.post("/api/provider/test", headers=H).json()["error"]


def test_lm_studio_gets_no_key(fake_llm):
    url, _ = fake_llm
    settings.update({"provider": {"kind": "lmstudio", "base_url": url, "model": "m"}})
    assert llm.from_settings(settings.load()).key == ""


def test_old_settings_are_read_under_their_new_names(home):
    home.mkdir(parents=True, exist_ok=True)
    (home / "settings.json").write_text(json.dumps({
        "name": "Nova", "palette": "lumi", "discord": {"talk_to_lumis": False, "max_lumi_turns": 7}}), encoding="utf-8")
    s = settings.load()
    assert s["palette"] == "midnight"
    assert s["discord"]["talk_to_bots"] is False and s["discord"]["max_bot_turns"] == 7
    assert "talk_to_lumis" not in s["discord"]


def test_the_companion_has_no_name_until_the_user_gives_one(client):
    s = settings.load()
    assert s["name"] == "" and settings.display_name(s) == "your AI"
    settings.update({"setup_done": ["name", "keys"]})
    assert not settings.setup_complete()                     # stages alone are not enough: there is no name
    settings.update({"name": "Nova"})
    assert settings.setup_complete()
    st = client.get("/api/state", headers=H).json()
    assert st["settings"]["name"] == "Nova" and "mood" not in st


def test_nothing_calls_the_companion_lumi():
    """The companion's name is the user's. The product is Lumi-Nite; nothing the user or the model reads says Lumi."""
    import re
    from pathlib import Path
    root = Path(__file__).resolve().parents[1]
    from luminite import discord_bot, persona
    for text in (persona.BASE_PROMPT, persona.WORK_PROMPT, persona.SHEET_PROMPT, discord_bot.DISCORD_RULES):
        assert "Lumi" not in text
    # in the UI: any "Lumi" inside a string that isn't the product's name
    for name in ("index.html", "app.js", "forms.js", "setup.js", "settings.js"):
        src = (root / "static" / name).read_text(encoding="utf-8")
        src = re.sub(r"Lumi-?Nite|LumiNite|luminite", "", src)
        src = "\n".join(line for line in src.splitlines() if not line.lstrip().startswith("//"))
        assert "Lumi" not in src and "lumi" not in src.replace("lumi-brain", ""), name
