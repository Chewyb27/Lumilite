"""The screenshot tool: what it may point at, that it asks first, and how the picture reaches the model.
No real browser here: shots.capture is replaced by one that writes a small JPEG."""

import threading

import pytest
from fastapi.testclient import TestClient

from luminite import agent, approvals, server, settings, shots, tools
from luminite.approvals import Refused

JPEG = b"\xff\xd8\xff\xe0" + b"\x00" * 64
H = {"X-LumiNite-Token": server.TOKEN}


@pytest.fixture
def site(repo):
    (repo / "index.html").write_text("<h1>hi</h1>", encoding="utf-8")
    (repo / "app.exe").write_bytes(b"MZ")
    return repo


@pytest.fixture
def fake_capture(monkeypatch):
    taken = []

    def capture(ctx, target, width=1280, height=800, wait_ms=800):
        shots.target_url(ctx, target)
        sid = f"{len(taken):012x}"
        (shots.folder() / f"{sid}.jpg").write_bytes(JPEG)
        taken.append(target)
        return {"id": sid, "path": shots.folder() / f"{sid}.jpg", "width": width, "height": height,
                "problems": ["console error: boom"] if "index" in target else []}
    monkeypatch.setattr(shots, "capture", capture)
    monkeypatch.setattr(shots, "find_browser", lambda: "browser.exe")
    return taken


def brain(url, workspace, model="fake-vision", **vision):
    settings.update({"provider": {"kind": "llamacpp", "base_url": url, "model": model}, "workspace": str(workspace),
                     "setup_done": ["name", "keys"], "vision": vision})


def turn(text, answer="once"):
    out = []

    def emit(ev):
        out.append(ev)
        if ev["type"] == "approval":
            threading.Timer(0.05, lambda: approvals.manager.answer(ev["id"], answer)).start()
    return agent.run_turn(text, emit), out


def user_messages(call):
    return [m["content"] for m in call["body"]["messages"] if m["role"] == "user"]


def image_parts(call):
    return [p for c in user_messages(call) if isinstance(c, list) for p in c if p["type"] == "image_url"]


# ---------------------------------------------------------------- what may be photographed
def test_only_localhost_and_workspace_files(site):
    ctx = {"workspace": str(site)}
    assert shots.target_url(ctx, "http://127.0.0.1:8000/") == "http://127.0.0.1:8000/"
    assert shots.target_url(ctx, "http://localhost:3000/x") == "http://localhost:3000/x"
    assert shots.target_url(ctx, "index.html").startswith("file:")
    for bad in ("http://example.com", "https://localhost.evil.example/", "http://127.0.0.1.evil.example/",
                "file:///C:/Windows/win.ini", "../secret.html", "app.exe", "missing.html", "javascript:alert(1)", ""):
        with pytest.raises(Refused):
            shots.target_url(ctx, bad)


def test_screenshot_asks_first_and_a_no_means_no_browser(site, monkeypatch):
    assert approvals.DEFAULT_POLICY["screenshot"] == "ask"
    monkeypatch.setattr(shots, "capture", lambda *a, **k: pytest.fail("the browser was started without a yes"))
    m = approvals.ApprovalManager()
    m.on_request = lambda req: threading.Timer(0.05, lambda: m.answer(req["id"], "deny")).start()
    ok, out = tools.call("screenshot", {"target": "index.html"}, {"workspace": str(site), "settings": settings.load()}, manager=m)
    assert not ok and out.startswith("Not done")


def test_a_refused_target_never_reaches_an_approval_card(site, monkeypatch):
    monkeypatch.setattr(shots, "capture", lambda *a, **k: pytest.fail("captured a refused target"))
    m = approvals.ApprovalManager()
    m.on_request = lambda req: pytest.fail("asked about a target that is never allowed")
    ok, out = tools.call("screenshot", {"target": "http://example.com"}, {"workspace": str(site), "settings": settings.load()}, manager=m)
    assert not ok and "localhost" in out


def test_tool_result_says_what_happened_and_queues_the_picture(site, fake_capture):
    settings.update({"approvals": {"screenshot": "allow"}})
    ctx = {"workspace": str(site), "settings": settings.load()}
    ok, out = tools.call("screenshot", {"target": "index.html", "width": 800, "height": 600}, ctx)
    assert ok and "800x600" in out and "console error: boom" in out
    assert ctx["images"][0]["id"] and "index.html" in ctx["images"][0]["label"]


# ---------------------------------------------------------------- a turn that takes one
def test_the_picture_goes_to_a_model_that_can_see(fake_llm, site, fake_capture):
    url, calls = fake_llm
    brain(url, site, native="yes")
    reply, out = turn("take a screenshot of index.html")
    assert fake_capture == ["index.html"]
    assert [m["role"] for m in calls[1]["body"]["messages"]][-3:] == ["assistant", "tool", "user"]   # picture after the result
    assert len(image_parts(calls[1])) == 1 and image_parts(calls[1])[0]["image_url"]["url"].startswith("data:image/jpeg;base64,")
    assert "I can see 1 image(s)" in reply
    end = [e for e in out if e["type"] == "tool" and e.get("phase") == "end" and e["name"] == "screenshot"][0]
    assert end["ok"] and shots.path_for(end["image"])
    assert [e for e in out if e["type"] == "approval"][0]["tool"] == "screenshot"


def test_a_model_that_cannot_see_gets_a_description(fake_llm, site, fake_capture):
    url, calls = fake_llm
    brain(url, site, model="fake-model", native="no", local_model="fake-vision")
    turn("take a screenshot of index.html")
    described = [c for c in calls if c["body"]["model"] == "fake-vision"]
    assert len(described) == 1 and image_parts(described[0])
    last = calls[-1]
    assert last["body"]["model"] == "fake-model" and not image_parts(last)
    assert "as described by a vision model (fake-vision)" in user_messages(last)[-1]
    assert "A red square with the text HELLO." in user_messages(last)[-1]


def test_a_model_that_refuses_the_picture_is_told_in_words(fake_llm, site, fake_capture):
    url, calls = fake_llm
    brain(url, site, model="fake-model", native="yes")           # says it can see; answers HTTP 400 to pictures
    reply, out = turn("take a screenshot of index.html")
    assert out[-1]["type"] == "done"
    assert not image_parts(calls[-1]) and "could not be shown to you" in user_messages(calls[-1])[-1]


def test_only_the_latest_two_pictures_are_kept_in_a_turn(fake_llm, site, fake_capture):
    url, calls = fake_llm
    brain(url, site, native="yes")
    settings.update({"approvals": {"screenshot": "allow"}})
    turn("take three screenshots please")
    assert len(fake_capture) == 3
    assert len(image_parts(calls[-1])) == agent.SHOTS_KEPT
    assert any(c == "[an earlier screenshot, no longer shown]" for c in user_messages(calls[-1]))


def test_vision_off_says_so(fake_llm, site, fake_capture):
    url, calls = fake_llm
    brain(url, site, native="yes", enabled=False)
    turn("take a screenshot of index.html")
    assert not image_parts(calls[-1]) and "vision is switched off" in user_messages(calls[-1])[-1]


def test_no_browser_means_the_tool_is_not_offered(fake_llm, site, monkeypatch):
    url, calls = fake_llm
    brain(url, site)
    monkeypatch.setattr(shots, "find_browser", lambda: None)
    turn("hello")
    offered = [t["function"]["name"] for t in calls[0]["body"]["tools"]]
    assert "screenshot" not in offered and "read_file" in offered
    assert "take a screenshot" not in calls[0]["body"]["messages"][0]["content"]


# ---------------------------------------------------------------- serving the thumbnail
def test_shots_route(home):
    server.allow_port(0)
    c = TestClient(server.app, base_url="http://127.0.0.1:0")
    (shots.folder() / "0123456789ab.jpg").write_bytes(JPEG)
    assert c.get("/api/shots/0123456789ab").status_code == 401
    r = c.get("/api/shots/0123456789ab", headers=H)
    assert r.status_code == 200 and r.content == JPEG and r.headers["content-type"] == "image/jpeg"
    for bad in ("0123456789ac", "..%2Fsettings", "xyz"):
        assert c.get(f"/api/shots/{bad}", headers=H).status_code == 404
