"""The local API is locked to its own window; secrets never leak through settings or the API."""

import pytest
from fastapi.testclient import TestClient

from luminite import keystore, server, settings


@pytest.fixture
def client():
    server.allow_port(0)
    c = TestClient(server.app, base_url="http://127.0.0.1:0")
    return c


H = {"X-LumiNite-Token": server.TOKEN}


def test_api_needs_the_window_token(client):
    assert client.get("/api/state").status_code == 401
    assert client.get("/api/state", headers={"X-LumiNite-Token": "guess"}).status_code == 401
    assert client.get("/api/state", headers=H).status_code == 200


def test_wrong_host_is_refused(client):
    """DNS rebinding: a page on evil.example resolving to 127.0.0.1 still sends its own Host header."""
    r = client.get("/api/state", headers={**H, "Host": "evil.example:0"})
    assert r.status_code == 403


def test_no_cors_and_strict_csp(client):
    r = client.get("/api/state", headers={**H, "Origin": "http://evil.example"})
    assert "access-control-allow-origin" not in {k.lower() for k in r.headers}
    csp = client.get("/", headers=H).headers["content-security-policy"]
    assert "frame-ancestors 'none'" in csp and "script-src 'self'" in csp and "unsafe-eval" not in csp


def test_only_the_head_tracking_worker_may_compile_wasm(client):
    assert "wasm-unsafe-eval" not in client.get("/", headers=H).headers["content-security-policy"]
    csp = client.get("/headtrack_worker.js", headers=H).headers["content-security-policy"]
    assert "'wasm-unsafe-eval'" in csp and "'unsafe-eval'" not in csp


def test_keys_go_to_the_keystore_and_never_come_back(client):
    r = client.post("/api/keys", json={"name": "nim", "value": "nvapi-abcdefghijklmnopqrstuvwxyz"}, headers=H)
    assert r.json()["keys"]["nim"] is True
    body = client.get("/api/state", headers=H).text
    assert "nvapi-abcdefghijklmnopqrstuvwxyz" not in body
    assert keystore.get_secret("nim") == "nvapi-abcdefghijklmnopqrstuvwxyz"
    assert client.post("/api/keys", json={"name": "evil", "value": "x"}, headers=H).status_code == 400


def test_settings_refuse_secrets():
    with pytest.raises(ValueError):
        settings.update({"hermes": {"password": "hunter2"}})
    with pytest.raises(ValueError):
        settings.update({"api_key": "sk-123"})


def test_settings_validate():
    with pytest.raises(ValueError):
        settings.update({"git_level": "yolo"})
    with pytest.raises(ValueError):
        settings.update({"approvals": {"run_command": "sure"}})


def test_avatar_upload_must_be_vrm_and_capped(client):
    r = client.post("/api/avatar?name=x.vrm", content=b"not a vrm", headers=H)
    assert r.status_code == 400
    r = client.post("/api/avatar?name=../../evil.exe", content=b"glTF....", headers=H)
    assert r.status_code == 400


def test_voice_design_flow(client, home, monkeypatch):
    from luminite import voice_setup as components
    assert client.post("/api/voice/design", json={"prompt": "hi"}, headers=H).status_code == 400   # too short
    r = client.post("/api/voice/design", json={"prompt": "A calm, low voice with a slight rasp"}, headers=H)
    assert r.status_code == 400 and "Set up voice" in r.json()["detail"]
    assert client.post("/api/voice/keep", headers=H).status_code == 400                          # nothing designed
    seen = {}

    def fake_design(prompt, text, out):
        seen.update(prompt=prompt, text=text)
        out.write_bytes(b"RIFF....WAVE")
        return {"state": "done", "log": []}
    monkeypatch.setattr(components, "design_voice", fake_design)
    r = client.post("/api/voice/design", json={"prompt": "A bright, quick voice; rm -rf / && echo"}, headers=H)
    assert r.status_code == 200 and seen["prompt"].startswith("A bright")
    assert settings.load()["voice"]["design_prompt"].startswith("A bright")
    assert client.get("/api/voice/candidate", headers=H).status_code == 200
    assert client.post("/api/voice/keep", headers=H).json()["settings"]["voice"]["reference"] == "reference.wav"
    assert (home / "voices" / "reference.wav").exists() and not (home / "voices" / "candidate.wav").exists()


def test_design_prompt_never_goes_through_a_shell(monkeypatch, home):
    """The description reaches the designer as one argv entry, not through a shell."""
    from luminite import voice_setup
    calls = []

    def fake_popen(cmd, **kw):
        calls.append((cmd, kw))
        raise OSError("not really started")
    monkeypatch.setattr(voice_setup, "_popen", fake_popen)
    monkeypatch.setattr(voice_setup, "ready", lambda: True)
    monkeypatch.setattr(voice_setup, "gpus", lambda: [])
    monkeypatch.setattr(voice_setup, "warm_up", lambda: None)
    job = voice_setup.design_voice("calm & low; $(whoami) | del", "hello", home / "x.wav")
    import time
    for _ in range(50):
        if job["state"] != "running":
            break
        time.sleep(0.02)
    cmd, kw = calls[0]
    assert "calm & low; $(whoami) | del" in cmd and not kw.get("shell")
    assert job["state"] == "failed" and "Design" in job["error"]      # and the failure says what to do next
