"""A scripted OpenAI-compatible chat server for tests and UI runs -- no network, no model.

Behaviour per request (decided from the conversation it is sent):
  * no tool results yet and the user asked to "write" -> a thought, a sentence, and a write_file tool call
  * user asked to "push --force" -> a run_command tool call with a destructive command
  * user asked to "commit" -> git_commit
  * user asked to "search the web" -> web_search
  * otherwise / after a tool result -> a thought and a plain reply that mentions what came back
  * a reflection prompt ("personality sheet") -> JSON with a sheet, and a journal line
  * an approval review ("safety reviewer") -> JSON: allow, unless it pushes or leaves the workspace
  * "slowly" -> a plain reply streamed slowly (a turn still running when a test looks)

    python tests/fake_llm.py --port 8099
"""

import argparse
import json
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

calls: list = []


def _text(content) -> str:
    """A message's text: the string itself, or the text parts of a list joined."""
    if isinstance(content, list):
        return "\n".join(p.get("text", "") for p in content if p.get("type") == "text")
    return content or ""


def _images(msgs) -> list:
    return [p for m in msgs if isinstance(m.get("content"), list) for p in m["content"] if p.get("type") == "image_url"]


def _plan(body: dict):
    """Models: fake-vision can see images; fake-broken answers HTTP 503 to everything; any other model (fake-model)
    answers HTTP 400 to a request that carries an image, as a text-only model on NIM does."""
    msgs = body.get("messages") or []
    last_user = _text(next((m["content"] for m in reversed(msgs) if m.get("role") == "user"), ""))
    tool_results = [m for m in msgs if m.get("role") == "tool"]
    images = _images(msgs)
    if body.get("model") == "fake-broken":
        return {"status": 503, "error": "this model is down"}
    if images and body.get("model") != "fake-vision":
        return {"status": 400, "error": "this model does not accept images"}
    asked = " ".join(_text(m.get("content")) for m in msgs if m.get("role") == "user").lower()
    if "safety reviewer" in last_user:     # an approval's review (approvals.rs): risky things ask, the rest may go
        action = last_user.split("Tool: ", 1)[-1].lower()    # not the rules, which mention pushing too
        risky = "push" in action or "../" in action
        return {"content": "<think>Checking.</think>" + json.dumps({
            "explain": "Saves a short greeting to hello.txt in your project folder. You can delete the file to undo it.",
            "risk": "high" if risky else "low", "verdict": "ask" if risky else "allow",
            "why": "It's a risky step." if risky else "It's the small file you asked for."})}
    if "personality sheet" in last_user:   # first: the reflection prompt quotes earlier messages
        return {"content": json.dumps({"personality": "Opinions & stances:\n- Prefers small functions\nRunning bits:\n- Calls YAML 'the whitespace swamp'",
                                       "journal": "We wrote a hello file together."})}
    nudged = "[lumilite:" in last_user.lower()
    # the user's own latest message (not a nudge from the loop, not an earlier turn)
    cur = next((_text(m["content"]) for m in reversed(msgs) if m.get("role") == "user" and not _text(m["content"]).startswith("[Lumilite:")), "").lower()
    # announces the work and stops (no tool call); once nudged, it does it
    if "announce then read" in cur:
        if not tool_results and not nudged:
            return {"content": "Sure. Let me read the hello file first."}
        if not tool_results:
            return {"content": "", "tool": ("read_file", {"path": "hello.txt"})}
        return {"content": f"It says: {tool_results[-1]['content'][:60]}"}
    # works on something slowly, then answers what the user added while it worked (tests/e2e_notes.py)
    if "work then listen" in asked:
        if "sent this while you were working" in last_user.lower():
            return {"content": "Got your extra note: " + last_user.split("]", 1)[-1].strip()[:60]}
        if not tool_results:
            return {"content": "Starting on it, slowly.", "delay": 0.3, "tool": ("read_file", {"path": "hello.txt"})}
        return {"content": "Read it, all done."}
    # takes its time (a turn that is still running when the test looks)
    if "slowly" in cur and not tool_results:
        return {"content": "Thinking about it slowly, step by step, so this takes a while.", "delay": 0.4}
    # answers a question, gets no nudge
    if "just chat" in cur:
        return {"content": "Sure -- what's on your mind?"}
    # the tool call written as text, Nemotron style
    if "nemotron style" in cur and not tool_results:
        return {"content": 'Looking. <TOOLCALL>[{"name": "list_dir", "arguments": {"path": "."}}]</TOOLCALL>'}
    # try the page: type, click, check the result
    if "read the page" in cur and not tool_results:
        return {"content": "Reading it.", "tool": ("read_page", {"url": "https://docs.rs/serde_json/latest/serde_json/"})}
    if "read localhost" in cur and not tool_results:
        return {"content": "Reading it.", "tool": ("read_page", {"url": "http://127.0.0.1:8099/v1/models"})}
    if "search the web" in cur and not tool_results:
        return {"content": "Looking it up.", "tool": ("web_search", {"query": "serde_json crate docs", "count": 3})}
    if "try the page" in cur and not tool_results:
        return {"content": "", "tool": ("screenshot", {"target": "page.html", "actions": [
            {"action": "type", "selector": "#name", "text": "Ada"},
            {"action": "click", "selector": "#go"},
            {"action": "eval", "js": "document.querySelector('#out').textContent"},
            {"action": "click", "selector": "#missing"}]})}
    if "three screenshots" in asked and len(tool_results) < 3:
        return {"content": "Another one.", "tool": ("screenshot", {"target": "index.html"})}
    if "screenshot of index.html" in asked and not tool_results:
        return {"content": "<think>Let me look.</think>Taking a look.", "tool": ("screenshot", {"target": "index.html"})}
    if images and "Describe this image" in last_user:
        return {"content": "A red square with the text HELLO."}
    if images:
        return {"content": f"<think>Nice picture.</think>I can see {len(images)} image(s); the first starts "
                           f"{images[0]['image_url']['url'][:22]}"}
    if tool_results:
        return {"content": f"<think>That went fine.</think>Done -- the tool said: {tool_results[-1]['content'][:80]}"}
    low = last_user.lower()
    if "push --force" in low:
        return {"content": "<think>Risky.</think>Forcing it.", "tool": ("run_command", {"command": "git push --force origin main"})}
    if "write" in low:
        return {"content": "<think>Easy one.</think>Writing it now.", "tool": ("write_file", {"path": "hello.txt", "content": "hi from the agent\n"})}
    if "commit" in low:
        return {"content": "<think>Commit time.</think>Committing.", "tool": ("git_commit", {"message": "Add hello"})}
    if "outside" in low:
        return {"content": "Peeking.", "tool": ("read_file", {"path": "../secret.txt"})}
    return {"content": "<think>Nice to hear from them.</think>Hey! What are we building today?"}


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def do_GET(self):
        body = json.dumps({"data": [{"id": "fake-model"}, {"id": "fake-model-2"}]}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers.get("Content-Length") or 0)))
        calls.append({"path": self.path, "auth": self.headers.get("Authorization"), "body": body})
        plan = _plan(body)
        if plan.get("status"):
            out = json.dumps({"error": plan["error"]}).encode()
            self.send_response(plan["status"])
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(out)))
            self.end_headers()
            self.wfile.write(out)
            return
        if not body.get("stream"):
            out = json.dumps({"choices": [{"message": {"role": "assistant", "content": plan["content"]}}]}).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(out)))
            self.end_headers()
            self.wfile.write(out)
            return
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        if body.get("model") == "fake-slow":   # a queue: the first word comes late
            import time
            time.sleep(4)

        def send(obj):
            self.wfile.write(f"data: {json.dumps(obj)}\n\n".encode())
            self.wfile.flush()

        text = plan["content"]
        for i in range(0, len(text), 7):            # small chunks: exercises the thought stripper
            send({"choices": [{"delta": {"content": text[i:i + 7]}}]})
            if plan.get("delay"):
                import time
                time.sleep(plan["delay"])
        if plan.get("tool"):
            name, args = plan["tool"]
            a = json.dumps(args)
            send({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "call_1", "function": {"name": name, "arguments": a[:10]}}]}}]})
            send({"choices": [{"delta": {"tool_calls": [{"index": 0, "function": {"arguments": a[10:]}}]}}]})
            send({"choices": [{"delta": {}, "finish_reason": "tool_calls"}]})
        else:
            send({"choices": [{"delta": {}, "finish_reason": "stop"}]})
        self.wfile.write(b"data: [DONE]\n\n")


def serve(port: int = 0):
    srv = ThreadingHTTPServer(("127.0.0.1", port), Handler)
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    return srv


if __name__ == "__main__":
    ap = argparse.ArgumentParser()
    ap.add_argument("--port", type=int, default=8099)
    ThreadingHTTPServer(("127.0.0.1", ap.parse_args().port), Handler).serve_forever()
