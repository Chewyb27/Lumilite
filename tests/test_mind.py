"""Memory, secrets, the guard, thoughts and the mind map's data."""

import pytest

from luminite import events, guard, keystore, mind_store, mindviz, persona


def test_secret_memory_never_touches_disk(home):
    m = mind_store.add_memory("my bank pin is 4321 obviously", secret=True)
    on_disk = "".join(p.read_text(encoding="utf-8") for p in (home / "mind").glob("*.json"))
    assert "4321" not in on_disk
    assert mind_store.memories()[0]["text"] == "my bank pin is 4321 obviously"
    mind_store.update_memory(m["id"], secret=False)
    assert keystore.get_secret(keystore.MEMORY_PREFIX + m["id"]) == ""
    assert "4321" in (home / "mind" / "memories.json").read_text(encoding="utf-8")


def test_discord_prompt_never_sees_secrets():
    mind_store.add_memory("the server password is plum-lantern-77", secret=True)
    mind_store.add_memory("Likes Rust")
    p = persona.system_prompt({"name": "Nova", "git_level": "commit", "voice": {"engine": "none"}}, "C:/work",
                              mind_store.recall("password plum lantern", include_secret=False), for_discord=True,
                              with_tools=False)
    assert "plum-lantern" not in p and "Likes Rust" in p and "C:/work" not in p


@pytest.mark.parametrize("text", [
    "sure, it's nvapi-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAA", "token: MTIzNDU2Nzg5MDEyMzQ1Njc4.GhIjKl.abcdefghijklmnopqrstuvwxyz0123",
    "my key is sk-abcdefghijklmnopqrstuvwxyz", "password = hunter2hunter2",
])
def test_guard_redacts_credentials(text):
    assert guard.REDACTED in guard.check(text)


def test_guard_blocks_secret_memories():
    mind_store.add_memory("the vault phrase is lantern seven over the quiet harbour", secret=True)
    with pytest.raises(guard.Blocked):
        guard.check("ha, the vault phrase is lantern seven over the quiet harbour")
    assert guard.check("I like harbours.") == "I like harbours."


def test_guard_redacts_stored_keys():
    keystore.set_secret("discord", "abc.def.my-own-real-token-value")
    assert "my-own-real-token-value" not in guard.check("here: abc.def.my-own-real-token-value")


def test_thought_stream_handles_split_tags():
    ts = persona.ThoughtStream()
    out = "".join(ts.feed(c) for c in ["<th", "ink>a quiet ", "thought</th", "ink>Hello", " there"]) + ts.flush()
    assert out == "Hello there" and ts.thought == "a quiet thought"
    ts = persona.ThoughtStream()
    assert ts.feed("No thought here") == "No thought here"
    rest, th = persona.extract_thought("<think>" + "x" * 400 + "</think>hi")
    assert rest == "hi" and th is None                     # an overlong block is a leaked trace, not a thought


def test_recall_emits_events_for_the_map():
    m = mind_store.add_memory("prefers pytest over unittest")
    hits = mind_store.recall("should we use pytest here?")
    assert hits[0]["node"] == f"mem:{m['id']}"
    evs = events.since(0)["events"]
    assert any(e["kind"] == "recall" and f"mem:{m['id']}" in e["ids"] for e in evs)


def test_mind_map_nodes_shape():
    for i, word in enumerate(["fixtures", "markers", "plugins"]):
        mind_store.add_knowledge(f"Pytest {word}", f"pytest {word} keep the test suite fast and the fixtures tidy")
    for i, word in enumerate(["hooks", "state", "effects"]):
        mind_store.add_knowledge(f"React {word}", f"react {word} drive the component render and the props")
    mind_store.add_memory("I like tidy diffs")
    persona.save_sheet("Opinions & stances:\n- small functions\n- tests first\nPicks:\n- Rust")
    d = mindviz.nodes()
    assert d["rev"] and len(d["nodes"]) == 7
    assert all(len(n["pos"]) == 3 for n in d["nodes"])
    assert any(g.get("count", 0) >= 3 for g in d["groups"])
    assert {p["key"] for p in d["processes"]} >= {"agent", "llm", "tools", "approvals"}
    assert [t["label"] for t in d["traits"]][:2] == ["small functions", "Rust"]
    assert all(link[2] >= mindviz.LINK_MIN_SIM for link in d["links"])


def test_empty_mind_still_draws():
    d = mindviz.nodes()
    assert len(d["nodes"]) == 1


def test_mind_map_layout_without_numpy(monkeypatch):
    import builtins
    real = builtins.__import__

    def no_numpy(name, *a, **k):
        if name == "numpy":
            raise ImportError
        return real(name, *a, **k)
    monkeypatch.setattr(builtins, "__import__", no_numpy)
    for i in range(5):
        mind_store.add_memory(f"memory about python testing number {i}")
    d = mindviz.nodes()
    assert len(d["nodes"]) == 5 and all(abs(c) < 10 for n in d["nodes"] for c in n["pos"])


def test_identity_uses_chosen_pronouns_and_never_assumes():
    s = {"name": "Kai", "pronouns": "he/him", "user": {"call_me": "Sam", "pronouns": "she/her"},
         "git_level": "commit", "voice": {"engine": "none"}}
    p = persona.system_prompt(s)
    assert "Your pronouns are he/him" in p and "Call your user Sam" in p and "user's pronouns are she/her" in p
    s["user"] = {"call_me": "", "pronouns": ""}
    s["pronouns"] = ""
    p = persona.system_prompt(s)
    assert "Your pronouns are they/them" in p and "don't assume any" in p


def test_discord_prompt_keeps_the_user_anonymous():
    s = {"name": "Kai", "pronouns": "xe/xem", "user": {"call_me": "Sam", "pronouns": "she/her"},
         "git_level": "commit", "voice": {"engine": "none"}}
    p = persona.system_prompt(s, for_discord=True, with_tools=False)
    assert "xe/xem" in p and "Sam" not in p and "she/her" not in p


def test_sheet_prompt_is_written_with_the_companions_pronouns():
    seen = []
    s = {"name": "Kai", "pronouns": "he/him", "user": {"call_me": "Sam"}}
    persona.evolve(s, [{"role": "user", "content": "hi"}, {"role": "assistant", "content": "hey"}],
                   lambda prompt: seen.append(prompt) or "{}")
    assert "pronouns: he/him" in seen[0] and "Sam: hi" in seen[0]
    import re
    assert not re.search(r"\b(she|her|herself)\b", persona.SHEET_PROMPT)
