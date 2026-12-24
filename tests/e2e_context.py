"""What the model is really sent: memories, tool results that fit the window, a request that was too long, the start of
the request staying the same between turns, and a reflection that makes way for a message. Starts its own server and its
own scripted model; everything it writes goes to a temp folder.

    cargo build && python tests/e2e_context.py [path to lumilite.exe]
"""
import json, os, re, subprocess, sys, tempfile, threading, time, urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

EXE = sys.argv[1] if len(sys.argv) > 1 else os.path.join(os.path.dirname(__file__), "..", "target", "debug", "lumilite.exe")
WINDOW = 16384
CHARS_PER_TOKEN = 2.6      # this "model" needs more tokens than the app's estimate of 4 characters each
seen, refused, reflections = [], [], []


def text_of(m):
    return m["content"] if isinstance(m.get("content"), str) else ""


class Model(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    def log_message(self, *a): pass

    def do_GET(self):
        self.reply(200, {"data": [{"id": "m"}]})

    def reply(self, code, obj):
        out = json.dumps(obj).encode()
        self.send_response(code); self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(out))); self.end_headers(); self.wfile.write(out)

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        msgs = body["messages"]
        tokens = int((sum(len(json.dumps(m)) for m in msgs) + len(json.dumps(body.get("tools", [])))) / CHARS_PER_TOKEN)
        if tokens > WINDOW:
            refused.append(tokens)
            return self.reply(400, {"error": {"code": 400, "type": "exceed_context_size_error",
                "message": f"request ({tokens} tokens) exceeds the available context size ({WINDOW} tokens), try increasing it"}})
        user = text_of(next(m for m in reversed(msgs) if m["role"] == "user"))
        if "personality sheet" in user:
            t = {"started": time.time(), "cut": None, "done": False}
            reflections.append(t)
            sheet = json.dumps({"personality": "Opinions:\n- Likes telescopes, a lot", "journal": "We talked about telescopes."})
            slow = len(reflections) == 1
            try:
                self.stream([{"content": c} for c in (["{"] + [" "] * 200 if slow else [sheet])], 0.05 if slow else 0)
                t["done"] = True
            except OSError:
                t["cut"] = time.time()
            return
        seen.append(body)
        results = 0
        for m in reversed(msgs):
            if m["role"] == "user": break
            results += m["role"] == "tool"
        if "read them all" in user and results < 6:
            calls = [{"index": i, "id": f"c{results + i}", "type": "function", "function": {"name": "read_file",
                      "arguments": json.dumps({"path": f"big{results + i}.txt", "end_line": 3000})}} for i in range(3)]
            return self.stream([{"tool_calls": calls}])
        self.stream([{"content": f"Answer number {len(seen)}."}])

    def stream(self, deltas, pause=0.0):
        self.send_response(200); self.send_header("Content-Type", "text/event-stream"); self.send_header("Connection", "close"); self.end_headers()
        for d in deltas:
            self.wfile.write(f"data: {json.dumps({'choices': [{'delta': d}]})}\n\n".encode()); self.wfile.flush()
            time.sleep(pause)
        self.wfile.write(b"data: [DONE]\n\n"); self.wfile.flush()
        self.close_connection = True


ThreadingHTTPServer.handle_error = lambda *a: None     # a request the app cut short
model = ThreadingHTTPServer(("127.0.0.1", 0), Model)
threading.Thread(target=model.serve_forever, daemon=True).start()
tmp = tempfile.mkdtemp(prefix="ln-context-")
ws = os.path.join(tmp, "project"); os.makedirs(ws)
for i in range(6):
    open(os.path.join(ws, f"big{i}.txt"), "w").write("".join(f"file {i} line {n}: some ordinary words to fill it up\n" for n in range(1, 3001)))
open(os.path.join(ws, "AGENTS.md"), "w").write("# House rules\nTabs, never spaces.\n")
env = dict(os.environ, LUMINITE_HOME=os.path.join(tmp, "home"), LUMINITE_FAKE_KEYRING="1", LUMINITE_REFLECT_IDLE_MS="2500")
log = open(os.path.join(tmp, "out.txt"), "w")
app = subprocess.Popen([EXE, "--serve"], env=env, stdout=log, stderr=log)
try:
    for _ in range(100):
        m = re.search(r"http://127\.0\.0\.1:(\d+)/#t=(\S+)", open(log.name).read())
        if m: break
        time.sleep(0.2)
    base, tok = f"http://127.0.0.1:{m.group(1)}", m.group(2)

    def call(path, body=None):
        r = urllib.request.Request(base + path, data=json.dumps(body).encode() if body is not None else None,
                                   headers={"X-LumiNite-Token": tok, "Content-Type": "application/json"})
        return urllib.request.urlopen(r, timeout=120).read()

    def chat(text):
        evs = [json.loads(l[6:]) for l in call("/api/chat", {"text": text}).decode().split("\n") if l.startswith("data: ")]
        assert evs[-1]["type"] == "done", evs[-1]
        return evs

    call("/api/settings", {"name": "Test", "workspace": ws, "evolve": {"enabled": False}, "agent": {"auto_continue": False},
        "provider": {"kind": "openai", "base_url": f"http://127.0.0.1:{model.server_port}/v1", "model": "m", "context_window": WINDOW}})
    call("/api/memories", {"text": "Pinned long ago: the user's cat is called Biscuit", "pinned": True})
    call("/api/memories", {"text": "The telescope is kept in the garage"})
    for i in range(45):
        call("/api/memories", {"text": f"Filler fact {i}"})

    # memories: the pinned one in the system prompt; the old one only when it's asked about
    chat("hello there")
    first = seen[-1]["messages"]
    assert "Biscuit" in text_of(first[0]) and "garage" not in json.dumps(first)
    assert "Filler fact 44" in text_of(first[0]) and "Filler fact 0\n" not in text_of(first[0])
    assert "Tabs, never spaces" in json.dumps(first)
    chat("where is my telescope?")
    second = seen[-1]["messages"]
    assert "garage" in text_of(second[-2]), second[-2]
    print("ok  pinned and recalled memories reach the model")

    # the start of the request is the same as last time, and the project notes aren't sent twice
    same = sum(1 for _ in __import__("itertools").takewhile(lambda p: p[0] == p[1], zip(first, second)))
    assert same == len(first), (same, len(first))
    assert json.dumps(second).count("Tabs, never spaces") == 1
    print(f"ok  the whole last request ({same} messages) is the start of the next one")

    print("    system prompt", len(text_of(first[0])), "characters, tools", len(json.dumps(seen[0]["tools"])))
    # six big files: every result cut to a share, told how to read on, and what was still too long cut down and sent again
    n = len(seen)
    chat("read them all")
    rounds = seen[n:]
    print("    results per round", [[len(text_of(m)) for m in r["messages"] if m["role"] == "tool"] for r in rounds])
    results = [text_of(m) for m in rounds[1]["messages"] if m["role"] == "tool"]
    assert len(results) == 3 and all("start_line=" in r for r in results), results[0][-300:]
    print(f"ok  {len(rounds)} rounds fit a {WINDOW}-token window; {len(refused)} refused and sent again after cutting (results of {[len(r) for r in results]} characters)")

    # a reflection waits for quiet, a message cuts it short, and it still happens
    call("/api/settings", {"evolve": {"enabled": True, "every_turns": 1}})
    t0 = time.time()
    chat("one more thing")
    while not reflections: time.sleep(0.05)
    assert reflections[0]["started"] - t0 > 2.4, "it waited"
    time.sleep(0.5)
    t1 = time.time()
    chat("wait, another thing")
    while reflections[0]["cut"] is None and time.time() - t1 < 8: time.sleep(0.05)
    assert reflections[0]["cut"] and reflections[0]["cut"] - t1 < 2, reflections
    while len(reflections) < 2 or not reflections[1]["done"]:
        assert time.time() - t1 < 20, reflections
        time.sleep(0.05)
    time.sleep(0.5)
    sheets = [os.path.join(d, f) for d, _, fs in os.walk(os.path.join(tmp, "home")) for f in fs if "personality" in f]
    assert any("Likes telescopes" in open(f, encoding="utf-8").read() for f in sheets), sheets
    print(f"ok  the reflection was cut {reflections[0]['cut'] - t1:.2f} s after the message and ran again once it was quiet")
finally:
    app.kill()
    app.wait()
