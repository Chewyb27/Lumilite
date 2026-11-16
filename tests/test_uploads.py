"""Attachments in chat: what may be uploaded, where it lands, and how a turn uses it (text inline, images looked at
by the chat model or described by a vision model). Everything runs against the scripted fake model."""

import pytest
from fastapi.testclient import TestClient

from luminite import agent, approvals, mind_store, server, settings, tools, uploads

PNG = b"\x89PNG\r\n\x1a\n" + b"\x00" * 64
H = {"X-LumiNite-Token": server.TOKEN}


@pytest.fixture
def client():
    server.allow_port(0)
    return TestClient(server.app, base_url="http://127.0.0.1:0")


def brain(url, model="fake-model", **vision):
    settings.update({"provider": {"kind": "llamacpp", "base_url": url, "model": model}, "setup_done": ["name", "keys"],
                     "vision": vision})


def turn(text, ids):
    out = []
    reply = agent.run_turn(text, out.append, attachments=ids)
    return reply, out


def last_user(call):
    return [m for m in call["body"]["messages"] if m["role"] == "user"][-1]["content"]


# ---------------------------------------------------------------- uploading
def test_upload_roundtrip(client, home):
    r = client.post("/api/uploads?name=shot.png&type=image/png", content=PNG, headers=H)
    assert r.status_code == 200 and r.json()["kind"] == "image" and r.json()["type"] == "image/png"
    fid = r.json()["id"]
    assert (home / "uploads" / fid).read_bytes() == PNG
    got = client.get(f"/api/uploads/{fid}", headers=H)
    assert got.status_code == 200 and got.content == PNG and got.headers["content-type"] == "image/png"


def test_upload_needs_the_window_token(client):
    assert client.post("/api/uploads?name=a.png", content=PNG).status_code == 401


def test_upload_goes_by_the_bytes_not_the_label(client):
    r = client.post("/api/uploads?name=a.png&type=image/png", content=b"MZ\x90\x00 not an image", headers=H)
    assert r.status_code == 415 and "real image" in r.json()["detail"]
    r = client.post("/api/uploads?name=tool.exe&type=application/octet-stream", content=b"MZ\x90\x00\x00", headers=H)
    assert r.status_code == 415 and "Images and text files only" in r.json()["detail"]
    r = client.post("/api/uploads?name=a.zip", content=b"PK\x03\x04\x00\x00", headers=H)
    assert r.status_code == 415
    # an image called .txt is still treated as the image it is
    assert client.post("/api/uploads?name=a.txt&type=text/plain", content=PNG, headers=H).json()["kind"] == "image"


def test_upload_size_caps(client, home):
    r = client.post("/api/uploads?name=big.png", content=PNG + b"\x00" * uploads.MAX_IMAGE_BYTES, headers=H)
    assert r.status_code == 413
    r = client.post("/api/uploads?name=big.txt", content=b"a" * (uploads.MAX_DOC_BYTES + 1), headers=H)
    assert r.status_code == 415 and "over 2 MB" in r.json()["detail"]
    assert not list((home / "uploads").glob("*")) if (home / "uploads").exists() else True


def test_upload_name_cannot_escape_the_folder(client, home):
    r = client.post("/api/uploads?name=../../evil.png", content=PNG, headers=H)
    fid = r.json()["id"]
    assert uploads.ID_RE.fullmatch(fid) and (home / "uploads" / fid).is_file()
    assert not (home.parent / "evil.png").exists()


def test_only_real_ids_are_served(client):
    for bad in ("abc", "..%2Fsettings.json", "0123456789ab_missing.png"):
        assert client.get(f"/api/uploads/{bad}", headers=H).status_code == 404
    assert uploads.path_for("../settings.json") is None and uploads.path_for("0123456789ab_../x") is None


def test_chat_refuses_unknown_or_too_many_attachments(client):
    r = client.post("/api/chat", json={"text": "hi", "attachments": ["0123456789ab_nope.png"]}, headers=H)
    assert r.status_code == 400 and "unknown attachment" in r.json()["detail"]
    r = client.post("/api/chat", json={"text": "hi", "attachments": ["x"] * 7}, headers=H)
    assert r.status_code == 400 and "up to 6" in r.json()["detail"]


# ---------------------------------------------------------------- a turn with attachments
def test_text_file_goes_into_the_message(fake_llm):
    url, calls = fake_llm
    brain(url)
    f = uploads.save(b"# Notes\nship it on friday\n", "notes.md", "text/markdown")
    turn("what does this say?", [f["id"]])
    sent = last_user(calls[0])
    assert isinstance(sent, str) and "[File: notes.md]" in sent and "ship it on friday" in sent
    saved = [m for m in mind_store.history() if m["role"] == "user"][-1]
    assert saved["attachments"][0]["id"] == f["id"] and "ship it on friday" in saved["content"]


def test_long_text_is_cut_with_a_way_to_read_more(fake_llm):
    url, calls = fake_llm
    brain(url)
    f = uploads.save(("line of text\n" * 4000).encode(), "big.log", "text/plain")
    turn("summarise", [f["id"]])
    sent = last_user(calls[0])
    assert "the rest was cut off" in sent and f["id"] in sent and len(sent) < uploads.TEXT_CHARS_PER_FILE + 2000


def test_image_goes_straight_to_a_chat_model_that_can_see(fake_llm):
    url, calls = fake_llm
    brain(url, model="fake-vision", native="yes")
    f = uploads.save(PNG, "shot.png")
    reply, out = turn("what is this?", [f["id"]])
    sent = last_user(calls[0])
    assert isinstance(sent, list) and sent[-1]["type"] == "image_url" and sent[-1]["image_url"]["url"].startswith("data:image/png;base64,")
    assert "I can see 1 image(s)" in reply
    import base64
    assert base64.b64encode(PNG).decode()[20:60] not in str(mind_store.history())   # the picture is never kept in history


def test_image_is_described_when_the_chat_model_cannot_see(fake_llm):
    url, calls = fake_llm
    brain(url, model="fake-model", native="no", local_model="fake-vision")
    f = uploads.save(PNG, "shot.png")
    reply, out = turn("what is this?", [f["id"]])
    describe, chat = calls[0]["body"], calls[1]["body"]
    assert describe["model"] == "fake-vision" and isinstance(last_user(calls[0]), list)
    sent = last_user(calls[1])
    assert chat["model"] == "fake-model" and isinstance(sent, str)
    assert "A red square with the text HELLO." in sent and "you did not see it yourself" in sent
    look = [e for e in out if e["type"] == "tool" and e["name"] == "look"]
    assert [e["phase"] for e in look] == ["start", "end"] and look[1]["ok"]


def test_when_no_model_can_look_the_companion_is_told_so(fake_llm):
    url, calls = fake_llm
    brain(url, model="fake-model", native="yes")                     # claims to see, but refuses images (HTTP 400)
    f = uploads.save(PNG, "shot.png")
    reply, out = turn("what is this?", [f["id"]])
    assert isinstance(last_user(calls[0]), list)                     # tried with the image
    sent = last_user(calls[1])                                       # then carried on in words
    assert isinstance(sent, str) and "couldn't look at it this turn" in sent and "Do not describe it" in sent
    assert out[-1]["type"] == "done"


def test_another_vision_model_is_tried_when_describing_fails(fake_llm, monkeypatch):
    url, calls = fake_llm
    brain(url, model="fake-model", native="no", local_model="fake-broken")
    f = uploads.save(PNG, "shot.png")
    turn("what is this?", [f["id"]])
    sent = last_user(calls[-1])
    assert "couldn't look at it this turn" in sent and "HTTP 503" in sent


def test_vision_switched_off(fake_llm):
    url, calls = fake_llm
    brain(url, model="fake-vision", native="yes", enabled=False)
    f = uploads.save(PNG, "shot.png")
    turn("what is this?", [f["id"]])
    sent = last_user(calls[0])
    assert isinstance(sent, str) and "vision is switched off" in sent


def test_empty_message_with_an_attachment_is_allowed(client, fake_llm):
    url, calls = fake_llm
    brain(url, model="fake-vision", native="yes")
    fid = client.post("/api/uploads?name=shot.png", content=PNG, headers=H).json()["id"]
    r = client.post("/api/chat", json={"text": "", "attachments": [fid]}, headers=H)
    assert r.status_code == 200 and '"type": "done"' in r.text
    assert "Have a look at this." in last_user(calls[0])[0]["text"]


# ---------------------------------------------------------------- the read_upload tool
def test_read_upload_reads_only_uploads():
    f = uploads.save(b"one\ntwo\nthree\n", "list.txt", "text/plain")
    ok, out = tools.call("read_upload", {"id": f["id"], "start_line": 2}, {"workspace": "", "settings": settings.load()})
    assert ok and "two" in out and "one" not in out
    ok, out = tools.call("read_upload", {"id": "../../settings.json"}, {"workspace": "", "settings": settings.load()})
    assert not ok and "No attached file" in out
    assert approvals.DEFAULT_POLICY["read_upload"] == "allow"
