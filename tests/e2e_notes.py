"""Messages sent while a turn runs (POST /api/chat/add): the model takes them in at its next step, they are saved
before the reply, and Stop hands back the ones it never saw.

    python tests/fake_llm.py --port 8099
    set LUMINITE_HOME=<empty temp dir>  &  Lumilite.exe --serve > <log>
    python tests/e2e_notes.py <log> <workspace dir>
"""
import json, os, re, sys, threading, time, urllib.request

log = open(sys.argv[1]).read()
m = re.search(r"http://127\.0\.0\.1:(\d+)/#t=(\S+)", log)
port, tok = m.group(1), m.group(2)
base = f"http://127.0.0.1:{port}"
ws = sys.argv[2]


def call(path, body=None, raw=False):
    data = json.dumps(body).encode() if body is not None else None
    r = urllib.request.Request(base + path, data=data, method="POST" if data is not None else "GET",
                               headers={"X-LumiNite-Token": tok, "Content-Type": "application/json"})
    resp = urllib.request.urlopen(r, timeout=120)
    return resp if raw else json.loads(resp.read() or b"null")


def chat(text, on_event=None):
    """The turn's events; on_event(ev, turn_id) is called for each as it arrives."""
    resp = call("/api/chat", {"text": text}, raw=True)
    evs, buf, turn = [], b"", ""
    while True:
        chunk = resp.read1(65536)
        if not chunk:
            break
        buf += chunk
        while b"\n\n" in buf:
            line, buf = buf.split(b"\n\n", 1)
            if line.startswith(b"data: "):
                ev = json.loads(line[6:])
                evs.append(ev)
                if ev["type"] == "live":
                    turn = ev["turn"]
                if ev["type"] == "approval":
                    call(f"/api/approvals/{ev['id']}", {"choice": "once"})
                if on_event:
                    on_event(ev, turn)
    return evs


def notes(evs, phase):
    return [e for e in evs if e["type"] == "note" and e["phase"] == phase]


fake = {"kind": "openai", "base_url": "http://127.0.0.1:8099/v1", "model": "fake-model"}
call("/api/settings", {"workspace": ws, "provider": fake, "approvals": {}, "always_allow": []})
open(os.path.join(ws, "hello.txt"), "w").write("hi from the test\n")

# 1. a message added while it works on a tool step is taken in after that step, and answered in the same turn
sent = []
def add_once(ev, turn):
    if not sent and ev["type"] == "phase" and turn:
        sent.append(call("/api/chat/add", {"turn": turn, "text": "also check the colour"}))
evs = chat("work then listen: read the hello file", add_once)
assert sent and sent[0]["queued"], sent
assert notes(evs, "queued") and notes(evs, "taken"), [e for e in evs if e["type"] == "note"]
taken_at = evs.index(notes(evs, "taken")[0])
assert any(e["type"] == "tool" and e["phase"] == "end" for e in evs[:taken_at]), "taken before the tool step ended"
done = [e for e in evs if e["type"] == "done"][0]
assert "Got your extra note: also check the colour" in done["reply"], done["reply"]
print("mid-step note:", done["reply"].replace("\n", " "))

# saved in order: the message, the note, then the reply that covers both
h = call("/api/history")["history"]
assert [m["role"] for m in h[-3:]] == ["user", "user", "assistant"], [(m["role"], m["content"][:30]) for m in h[-3:]]
assert h[-2]["content"] == "also check the colour"
print("history ok")

# 2. a message added while the final reply streams: taken just before the turn would end
call("/api/conversations", {})      # a fresh conversation: the fake model reads the whole history
sent.clear()
def add_late(ev, turn):
    if not sent and ev["type"] == "text" and turn:
        sent.append(call("/api/chat/add", {"turn": turn, "text": "just chat with me"}))
evs = chat("slowly please", add_late)
done = [e for e in evs if e["type"] == "done"][0]
assert sent[0]["queued"] and notes(evs, "taken"), sent
assert "on your mind" in done["reply"], done["reply"]
print("end-of-reply note:", done["reply"].replace("\n", " ")[-60:])

# 3. Stop hands back what the model never saw
call("/api/conversations", {})
sent.clear()
def add_then_stop(ev, turn):
    if not sent and ev["type"] == "text" and turn:
        sent.append(call("/api/chat/add", {"turn": turn, "text": "never mind that"}))
        call("/api/chat/stop", {"turn": turn})
evs = chat("slowly again", add_then_stop)
dropped = notes(evs, "dropped")
assert dropped and dropped[0]["text"] == "never mind that", [e for e in evs if e["type"] == "note"]
h = call("/api/history")["history"]
assert all(m["content"] != "never mind that" for m in h), "a dropped note was saved"
print("stop hands it back: ok")

# 4. after the turn, there is nothing to add to
r = call("/api/chat/add", {"turn": evs[0].get("turn", ""), "text": "late"})
assert r["queued"] is False, r
print("ALL OK")
