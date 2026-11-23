import json, sys, threading, time, urllib.request, re, os
log = open(sys.argv[1]).read()
m = re.search(r"http://127\.0\.0\.1:(\d+)/#t=(\S+)", log); port, tok = m.group(1), m.group(2)
base = f"http://127.0.0.1:{port}"
def call(path, body=None, method=None, raw=False):
    data = json.dumps(body).encode() if body is not None else None
    r = urllib.request.Request(base + path, data=data, method=method or ("POST" if data is not None else "GET"),
                               headers={"X-LumiNite-Token": tok, "Content-Type": "application/json"})
    try:
        resp = urllib.request.urlopen(r, timeout=60)
    except urllib.error.HTTPError as e:
        return e.code, json.loads(e.read() or b"null")
    return (resp.status, resp) if raw else (resp.status, json.loads(resp.read() or b"null"))
ws = sys.argv[2]
print("state", call("/api/state")[1]["setup_complete"])
print("settings", call("/api/settings", {"workspace": ws, "provider": {"kind": "openai", "base_url": "http://127.0.0.1:8099/v1", "model": "fake-model"}})[0])
print("no token ->", urllib.request.urlopen(urllib.request.Request(base + "/api/state")) if False else "skip")
print("index", urllib.request.urlopen(base + "/").status)
print("storage", call("/api/storage?measure=true")[1])
print("test", call("/api/provider/test", {})[1])
def chat(text):
    st, resp = call("/api/chat", {"text": text}, raw=True)
    evs = []
    buf = b""
    while True:
        chunk = resp.read1(65536) if hasattr(resp, "read1") else resp.read(1)
        if not chunk: break
        buf += chunk
        while b"\n\n" in buf:
            line, buf = buf.split(b"\n\n", 1)
            if line.startswith(b"data: "):
                ev = json.loads(line[6:]); evs.append(ev)
                if ev["type"] == "approval":
                    print("  approval:", ev["tool"], ev["summary"], "dangerous" if ev["dangerous"] else "")
                    call(f"/api/approvals/{ev['id']}", {"choice": "once"})
    return evs
t0 = time.time()
evs = chat("please write a hello file")
print("chat events:", [ (e["type"], e.get("phase")) for e in evs])
print("reply:", [e for e in evs if e["type"] == "done"][0]["reply"], [e for e in evs if e["type"] == "done"][0]["stats"], round(time.time()-t0,2), "s")
print("file written:", open(os.path.join(ws, "hello.txt")).read().strip())
evs = chat("git push --force please")
print("force push:", [e.get("output","")[:80] for e in evs if e["type"]=="tool" and e["phase"]=="end"])
evs = chat("peek ../secret.txt")
print("history len", len(call("/api/history")[1]["history"]))
n = call("/api/mind/nodes")[1]; print("mind nodes", len(n["nodes"]), len(n["traits"]), n["rev"])
print("events", len(call("/api/mind/events?since=0")[1]["events"]))
print("task-times", call("/api/task-times", {"key": "tool:write_file", "ms": 1200})[1], call("/api/task-times")[1])
print("mem", call("/api/memories", {"text": "Likes Rust"})[1]["text"])
print("reflect", call("/api/personality/reflect", {})[1])
print("404", call("/api/nope"))
# conversations (the sidebar's sessions)
c = call("/api/conversations")[1]; first = c["active"]
new = call("/api/conversations", {})[1]["conversation"]["id"]
assert call("/api/history")[1]["history"] == [], "a new conversation starts empty"
chat("hello there")
assert call("/api/conversations")[1]["conversations"][0]["title"] == "hello there"
call(f"/api/conversations/{first}/activate", {})
assert len(call("/api/history")[1]["history"]) > 2, "switching back shows the old messages"
print("rename", call(f"/api/conversations/{new}", {"title": "Greeting"}, method="PATCH")[1]["conversation"]["title"])
print("delete", call(f"/api/conversations/{new}", method="DELETE")[1])
print("conversations ok:", [x["title"] for x in call("/api/conversations")[1]["conversations"]])
