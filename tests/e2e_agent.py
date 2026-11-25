"""The built-in agent loop against tests/fake_llm.py: auto-continue, text-form tool calls, the backup-model race and
the screenshot tool's page steps.

    python tests/fake_llm.py --port 8099
    set LUMINITE_HOME=<empty temp dir>  &  Lumi-Nite.exe --serve > <log>
    python tests/e2e_agent.py <log> <workspace dir>
"""
import json, os, re, sys, time, urllib.request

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


def chat(text):
    resp = call("/api/chat", {"text": text}, raw=True)
    evs, buf = [], b""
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
                if ev["type"] == "approval":
                    call(f"/api/approvals/{ev['id']}", {"choice": "once"})
    return evs


def done(evs):
    d = [e for e in evs if e["type"] == "done"]
    assert d, f"no done event: {[e for e in evs if e['type'] == 'error']}"
    return d[0]


def tools(evs):
    return [e["name"] for e in evs if e["type"] == "tool" and e["phase"] == "end"]


fake = {"kind": "openai", "base_url": "http://127.0.0.1:8099/v1", "model": "fake-model"}
call("/api/settings", {"workspace": ws, "provider": fake, "approvals": {}, "always_allow": []})
open(os.path.join(ws, "hello.txt"), "w").write("hi from the test\n")

# 1. it says what it will do and stops: the loop nudges it, and it does it
evs = chat("announce then read the hello file")
d = done(evs)
print("announce:", tools(evs), "|", d["reply"].replace("\n", " "), "| rounds", d["stats"]["rounds"])
assert tools(evs) == ["read_file"], "the nudge made it call the tool"
assert "hi from the test" in d["reply"]
assert any(e["type"] == "phase" and e.get("why") == "continue" for e in evs)

# 2. a plain question back to the user is not nudged
evs = chat("just chat with me")
d = done(evs)
print("chat:", d["reply"], "| rounds", d["stats"]["rounds"])
assert d["stats"]["rounds"] == 1 and not tools(evs)

# 3. the history carries what tools earlier replies used
h = call("/api/history")["history"]
assert any(t.get("summary") == "read hello.txt" for m in h for t in (m.get("tools") or [])), "tool summaries are saved"

# 4. a tool call written as text (Nemotron's format) still runs
evs = chat("list it nemotron style")
d = done(evs)
print("nemotron text call:", tools(evs), "|", d["reply"][:80])
assert tools(evs) == ["list_dir"] and "<TOOLCALL>" not in d["reply"]

# 5. the race: the chosen model is slow to start, the backup is asked as well and answers
call("/api/settings", {"provider": {"kind": "nim", "base_url": "http://127.0.0.1:8099/v1", "model": "fake-slow",
                                    "fallback_models": ["fake-model"], "first_token_s": 1}})
t0 = time.time()
evs = chat("just chat again")
d = done(evs)
took = time.time() - t0
print(f"race: answered by {d['stats']['model']} in {took:.1f}s;",
      [e.get("detail") for e in evs if e["type"] == "phase" and e.get("why") == "switch"])
assert d["stats"]["model"] == "fake-model" and took < 3.5, "the backup answered before the slow one started"
call("/api/settings", {"provider": fake})

# 6. the screenshot tool tries a page: type, click, read the result back
open(os.path.join(ws, "page.html"), "w").write(
    "<!doctype html><title>Greeter</title><input id=name><button id=go onclick=\"document.querySelector('#out').textContent="
    "'Hello, '+document.querySelector('#name').value\">Go</button><p id=out></p>"
    "<script>console.error('a test error')</script><img src='missing.png'>")
evs = chat("try the page please")
ends = [e for e in evs if e["type"] == "tool" and e["phase"] == "end"]
out = ends[0]["output"] if ends else ""
print("page steps:\n  " + out.replace("\n", "\n  "))
if "No Edge or Chrome" not in out:
    assert ends[0]["ok"], out
    assert "= Hello, Ada" in out, "typed, clicked and read the result back"
    assert "#missing: FAILED" in out, "a step that can't be done says so"
    assert "Page title: Greeter" in out and "a test error" in out and "missing.png" in out
    assert ends[0].get("image"), "the picture is attached"
print("e2e_agent ok")
