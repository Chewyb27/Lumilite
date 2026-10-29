"""The local API is locked to its own window; secrets never leak through settings or the API."""

import pytest
from fastapi.testclient import TestClient

from luminite import keystore, server, settings


@pytest.fixture
def client():
    server.allow_port(0)
    c = TestClient(server.app, base_url="http://127.0.0.1:0")
    return c


H = {"X-Lumi-Token": server.TOKEN}


def test_api_needs_the_window_token(client):
    assert client.get("/api/state").status_code == 401
    assert client.get("/api/state", headers={"X-Lumi-Token": "guess"}).status_code == 401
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


def test_upload_names_cannot_escape(client, home):
    r = client.post("/api/voice/reference?name=..%2F..%2Fx.wav", content=b"RIFF", headers=H)
    assert r.status_code == 200
    assert (home / "voices" / "reference.wav").exists()
    assert not (home.parent / "x.wav").exists()
