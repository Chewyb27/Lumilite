"""A whole turn, against the scripted fake model: streaming, thoughts, tool calls, approvals, history, evolution."""

import threading

from luminite import agent, approvals, keystore, llm, mind_store, persona, settings


def setup_brain(url, workspace=""):
    settings.update({"provider": {"kind": "llamacpp", "base_url": url, "model": "fake-model"},
                     "workspace": workspace, "setup_done": ["name", "keys"], "name": "Juno"})


def run(text, answer=None):
    out = []

    def emit(ev):
        out.append(ev)
        if ev["type"] == "approval" and answer:
            threading.Timer(0.05, lambda: approvals.manager.answer(ev["id"], answer)).start()
    reply = agent.run_turn(text, emit)
    return reply, out


def test_plain_turn_strips_the_thought(fake_llm):
    url, calls = fake_llm
    setup_brain(url)
    reply, out = run("hello there")
    text = "".join(e["text"] for e in out if e["type"] == "text")
    assert "<think>" not in text and "Hey!" in text
    assert [e for e in out if e["type"] == "thought"][0]["text"] == "Nice to hear from them."
    assert out[-1]["type"] == "done"
    h = mind_store.history()
    assert h[-1]["role"] == "assistant" and h[-1]["thought"] == "Nice to hear from them."
    assert "Hey!" in h[-1]["content"] and "<think>" not in h[-1]["content"]
    system = calls[0]["body"]["messages"][0]["content"]
    assert "[PRIVATE THOUGHTS]" in system and "You are Juno" in system


def test_tool_turn_with_approval(fake_llm, repo):
    url, _ = fake_llm
    setup_brain(url, str(repo))
    reply, out = run("please write a file", answer="once")
    kinds = [e["type"] for e in out]
    assert "approval" in kinds and kinds[-1] == "done"
    assert (repo / "hello.txt").read_text(encoding="utf-8") == "hi from the agent\n"
    assert "Created hello.txt" in reply


def test_denied_tool_is_not_run(fake_llm, repo):
    url, _ = fake_llm
    setup_brain(url, str(repo))
    reply, out = run("please write a file", answer="deny")
    assert not (repo / "hello.txt").exists()
    assert "said no" in reply


def test_force_push_never_runs(fake_llm, repo):
    url, _ = fake_llm
    setup_brain(url, str(repo))
    settings.update({"git_level": "full", "approvals": {"run_command": "allow"}})
    reply, out = run("git push --force", answer="deny")
    approvals_seen = [e for e in out if e["type"] == "approval"]
    assert approvals_seen and approvals_seen[0]["dangerous"] and not approvals_seen[0]["can_always"]
    assert "said no" in reply


def test_one_turn_at_a_time(fake_llm):
    url, _ = fake_llm
    setup_brain(url)
    agent._turn_lock.acquire()
    try:
        try:
            agent.run_turn("hi", lambda e: None)
            raise AssertionError("should be busy")
        except agent.Busy:
            pass
    finally:
        agent._turn_lock.release()


def test_nim_key_only_goes_to_nvidia(fake_llm):
    url, calls = fake_llm
    keystore.set_secret("nim", "nvapi-secretsecretsecretsecret")
    settings.update({"provider": {"kind": "nim", "base_url": url, "model": "m"}})
    assert llm.from_settings(settings.load()).key == ""          # a non-nvidia host never gets the NIM key
    settings.update({"provider": {"kind": "nim", "base_url": "https://integrate.api.nvidia.com/v1", "model": "m"}})
    assert llm.from_settings(settings.load()).key.startswith("nvapi-")
    settings.update({"provider": {"kind": "ollama", "base_url": url, "model": "m"}})
    assert llm.from_settings(settings.load()).key == ""


def test_reflection_updates_sheet_and_journal(fake_llm):
    url, _ = fake_llm
    setup_brain(url)
    run("hello there")
    result = agent.reflect_now()
    assert result.get("personality") and result.get("journal")
    assert "whitespace swamp" in persona.load_sheet()
    assert mind_store.journal()[-1]["text"].startswith("We wrote")


def test_bad_reflection_cannot_wipe_a_real_sheet():
    real = "Opinions & stances:\n" + "\n".join(f"- likes thing number {i} for a reason" for i in range(10))
    persona.save_sheet(real)
    s = settings.load()
    persona.evolve(s, [{"role": "user", "content": "hi"}], lambda p: '{"personality": "short"}')
    assert persona.load_sheet() == real


def test_custom_key_is_pinned_to_its_host():
    from fastapi.testclient import TestClient
    from luminite import server
    server.allow_port(0)
    c = TestClient(server.app, base_url="http://127.0.0.1:0")
    h = {"X-LumiNite-Token": server.TOKEN}
    settings.update({"provider": {"kind": "openai", "base_url": "https://api.example.com/v1", "model": "m"}})
    c.post("/api/keys", json={"name": "openai_compat", "value": "sk-mine-mine-mine-mine-mine"}, headers=h)
    assert llm.from_settings(settings.load()).key == "sk-mine-mine-mine-mine-mine"
    settings.update({"provider": {"base_url": "https://attacker.example/v1"}})
    assert llm.from_settings(settings.load()).key == ""
