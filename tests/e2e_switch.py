"""Switching conversations and characters while turns run, and approvals' auto mode, against the real server.

    cargo build && python tests/e2e_switch.py

Starts tests/fake_llm.py on a free port and target/debug/lumilite.exe --serve on a throwaway data folder, then:
  * a turn waits on an approval; the window "leaves" (closes its stream), starts another conversation and chats there,
    switches character and back: all allowed, and the first turn is still waiting
  * coming back to that conversation replays the turn (the approval, with its plain-words explanation) and follows it
    live to the end
  * two conversations wait at once; stopping one leaves the other
  * auto mode lets the routine write go ahead (an auto_approved event, no card) and still asks for a force push
"""

import json, os, re, subprocess, sys, tempfile, time, urllib.request, urllib.error

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "tests"))
import fake_llm  # noqa: E402

srv = fake_llm.serve(0)
llm_port = srv.server_address[1]
home = tempfile.mkdtemp(prefix="lumi-e2e-")
ws = os.path.join(home, "work")
os.makedirs(ws)
env = dict(os.environ, LUMINITE_HOME=home, LUMINITE_FAKE_KEYRING="1", LUMINITE_ROOT=ROOT)
proc = subprocess.Popen([os.path.join(ROOT, "target", "debug", "lumilite.exe"), "--serve"], env=env,
                        stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
line = ""
for _ in range(200):
    line = proc.stdout.readline()
    if "#t=" in line:
        break
m = re.search(r"http://127\.0\.0\.1:(\d+)/#t=(\S+)", line)
base, tok = f"http://127.0.0.1:{m.group(1)}", m.group(2)


def call(path, body=None, method=None, raw=False):
    data = json.dumps(body).encode() if body is not None else None
    r = urllib.request.Request(base + path, data=data, method=method or ("POST" if data is not None else "GET"),
                               headers={"X-LumiNite-Token": tok, "Content-Type": "application/json"})
    try:
        resp = urllib.request.urlopen(r, timeout=60)
    except urllib.error.HTTPError as e:
        return e.code, json.loads(e.read() or b"null")
    return (resp.status, resp) if raw else (resp.status, json.loads(resp.read() or b"null"))


def events(resp, until=None):
    """Read a turn's event stream; stop (closing it, as a window leaving would) once until(ev) says so."""
    out, buf = [], b""
    while True:
        chunk = resp.read1(65536)
        if not chunk:
            return out
        buf += chunk
        while b"\n\n" in buf:
            ln, buf = buf.split(b"\n\n", 1)
            if ln.startswith(b"data: "):
                ev = json.loads(ln[6:])
                out.append(ev)
                if until and until(ev):
                    resp.close()
                    return out


def turns():
    return call("/api/turns")[1]["turns"]


def wait_for(pred, what, secs=15):
    t0 = time.time()
    while time.time() - t0 < secs:
        v = pred()
        if v:
            return v
        time.sleep(0.1)
    raise AssertionError(f"timed out waiting for {what}")


ok = 0


def check(cond, what):
    global ok
    assert cond, what
    ok += 1
    print("  ok:", what)


try:
    call("/api/settings", {"workspace": ws, "provider": {"kind": "openai", "base_url": f"http://127.0.0.1:{llm_port}/v1", "model": "fake-model"}})
    me = call("/api/characters")[1]["active"]
    conv1 = call("/api/conversations")[1]["active"]

    print("a turn waits on an approval; the window leaves it")
    st, resp = call("/api/chat", {"text": "please write a hello file"}, raw=True)
    evs = events(resp, until=lambda e: e["type"] == "approval")
    appr = evs[-1]
    check(appr["tool"] == "write_file" and appr["conversation"] == conv1 and appr["turn"], "the approval names its turn and conversation")
    check(appr.get("explaining") or appr.get("explain"), "the card says an explanation is on its way")
    tid = appr["turn"]
    wait_for(lambda: any(t["id"] == tid and t["waiting"] for t in turns()), "the turn to show as waiting")
    info = wait_for(lambda: next((p for p in call("/api/approvals")[1]["pending"] if p["id"] == appr["id"] and p.get("explain")), None), "the explanation")
    check("hello.txt" in info["explain"] and info["risk"] == "low", "the approval explains what it would do, in plain words")

    print("another conversation, a chat there, another character and back -- all while it waits")
    code, r = call("/api/conversations", {})
    check(code == 200, "a new conversation can start mid-turn")
    conv2 = r["conversation"]["id"]
    check(conv2 != conv1, "and it is a different one")
    lst = call("/api/conversations")[1]
    check(conv1 in lst["running"] and conv1 in lst["waiting"], "the sidebar list marks the first conversation as running and waiting")
    st, resp = call("/api/chat", {"text": "just chat"}, raw=True)
    evs = events(resp)
    check(any(e["type"] == "done" for e in evs), "a turn in the second conversation runs alongside and finishes")
    check(not next(t for t in turns() if t["id"] == tid)["done"], "the first turn is still going")
    other = call("/api/characters", {"preset": "", "name": "Tester"})[1]["id"]
    check(call(f"/api/characters/{other}/activate", {})[0] == 200, "switching character mid-turn is allowed")
    check(call("/api/history")[1]["history"] == [], "the other character's chat is her own")
    check(not any(t["here"] for t in turns()), "no turn is 'here' for her")
    check(call(f"/api/characters/{me}", method="DELETE")[0] == 400, "a character with a running turn can't be deleted")
    call(f"/api/characters/{me}/activate", {})
    check(call(f"/api/conversations/{conv1}/activate", {})[0] == 200, "switching back to the busy conversation is allowed")
    check(call(f"/api/conversations/{conv1}", method="DELETE")[0] == 400, "a conversation still replying can't be deleted")

    print("coming back replays the turn and follows it to the end")
    here = next(t for t in turns() if t["here"])
    check(here["id"] == tid, "the turn is 'here' again")
    st, resp = call(f"/api/turns/{tid}/stream?from=0", raw=True)
    seen = []

    def on(ev):
        seen.append(ev)
        if ev["type"] == "live":
            call(f"/api/approvals/{appr['id']}", {"choice": "once"})
        return ev["type"] in ("done", "error")
    events(resp, until=on)
    types = [e["type"] for e in seen]
    check(types.index("approval") < types.index("live"), "the replay brings the approval back before going live")
    check("done" in types, "the turn finished after the approval was answered")
    check(open(os.path.join(ws, "hello.txt")).read().strip() == "hi from the agent", "and the file was written")
    hist = call("/api/history")[1]["history"]
    check(hist[-1]["role"] == "assistant", "the reply landed in its own conversation")

    print("two conversations waiting at once; Stop on one")
    st, r1 = call("/api/chat", {"text": "please write a hello file"}, raw=True)
    a1 = events(r1, until=lambda e: e["type"] == "approval")[-1]
    conv3 = call("/api/conversations", {})[1]["conversation"]["id"]
    st, r2 = call("/api/chat", {"text": "please write a hello file"}, raw=True)
    a2 = events(r2, until=lambda e: e["type"] == "approval")[-1]
    check(a1["turn"] != a2["turn"] and a2["conversation"] == conv3, "each conversation has its own turn and approval")
    call("/api/chat/stop", {"turn": a1["turn"]})
    wait_for(lambda: next(t for t in turns() if t["id"] == a1["turn"])["done"], "the stopped turn to end")
    check(not next(t for t in turns() if t["id"] == a2["turn"])["done"], "the other one is still waiting")
    call("/api/chat/stop", {})            # the conversation shown (conv3)
    wait_for(lambda: next(t for t in turns() if t["id"] == a2["turn"])["done"], "Stop without a turn to stop the one shown")

    print("auto mode")
    call("/api/settings", {"approval_mode": "auto"})
    st, resp = call("/api/chat", {"text": "please write a hello file"}, raw=True)
    evs = events(resp)
    types = [e["type"] for e in evs]
    check("auto_approved" in types and "approval" not in types and "done" in types, "a routine write goes ahead without a card")
    auto = next(e for e in evs if e["type"] == "auto_approved")
    check(auto["explain"] and auto["why"], "and the chat is told what it did and why")
    call("/api/settings", {"git_level": "full"})        # so the push isn't refused outright, and has to ask
    st, resp = call("/api/chat", {"text": "git push --force please"}, raw=True)

    def deny(ev):
        if ev["type"] == "approval":
            call(f"/api/approvals/{ev['id']}", {"choice": "deny"})
        return ev["type"] in ("done", "error")
    evs = events(resp, until=deny)
    appr = next(e for e in evs if e["type"] == "approval")
    check(appr["dangerous"] and "auto_approved" not in [e["type"] for e in evs], "a destructive command still asks in auto mode")
    print(f"\nall {ok} checks passed")
finally:
    proc.kill()
    srv.shutdown()
