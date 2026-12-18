"""A tiny client for the Unreal editor's MCP server (Streamable HTTP), for bench setup and graders.

    from unreal_mcp import Editor
    ed = Editor()                       # http://127.0.0.1:8000/mcp
    ed.python("import unreal\\n1 + 1")  # PythonScriptingTools.execute_python, returns the result text
    ed.call("quick_engine.QuickEngine", "play", {"inputs": "W for 2", "seconds": 0.5})
"""
import json
import time
import urllib.error
import urllib.request

URL = "http://127.0.0.1:8000/mcp"


class Editor:
    def __init__(self, url=URL):
        self.url, self.session, self.n = url, "", 0
        self.rpc("initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "coding-bench", "version": "1"}})
        self.notify("notifications/initialized")

    def _post(self, body, timeout):
        h = {"Content-Type": "application/json", "Accept": "application/json, text/event-stream"}
        if self.session:
            h["Mcp-Session-Id"] = self.session
        r = urllib.request.urlopen(urllib.request.Request(self.url, json.dumps(body).encode(), h), timeout=timeout)
        self.session = r.headers.get("mcp-session-id") or self.session
        raw = r.read().decode("utf-8", errors="replace")
        if "event-stream" in (r.headers.get("content-type") or ""):
            msgs = [json.loads(l[5:]) for l in raw.splitlines() if l.startswith("data:") and l[5:].strip()]
            return next((m for m in reversed(msgs) if "id" in m), msgs[-1] if msgs else {})
        return json.loads(raw) if raw.strip() else {}

    def notify(self, method):
        try:
            self._post({"jsonrpc": "2.0", "method": method}, 30)
        except Exception:
            pass

    def rpc(self, method, params, timeout=300):
        self.n += 1
        m = self._post({"jsonrpc": "2.0", "id": self.n, "method": method, "params": params}, timeout)
        if "error" in m:
            raise RuntimeError(f"{method}: {m['error']}")
        return m.get("result", {})

    def call(self, toolset, tool, args=None, timeout=300):
        r = self.rpc("tools/call", {"name": "call_tool", "arguments": {"toolset_name": toolset, "tool_name": tool, "arguments": args or {}}}, timeout)
        text = "\n".join(c.get("text", "") for c in r.get("content", []) if c.get("type") == "text")
        if r.get("isError"):
            raise RuntimeError(f"{toolset}.{tool}: {text[:1500]}")
        try:  # Unreal answers {"returnValue": x}
            v = json.loads(text)
            if isinstance(v, dict) and "returnValue" in v:
                v = v["returnValue"]
                if isinstance(v, dict) and "report" in v:
                    return v["report"]
                return v if isinstance(v, str) else json.dumps(v)
        except ValueError:
            pass
        return text

    def python(self, code, timeout=300):
        return self.call("editor_toolset.toolsets.python_scripting.PythonScriptingTools", "execute_python",
                         {"script": {"content": code, "language": "Python"}}, timeout)


def wait_for_editor(url=URL, seconds=900):
    """An Editor once the server answers and QuickEngine has registered (the editor's Python ran)."""
    t0, last = time.time(), None
    while time.time() - t0 < seconds:
        try:
            ed = Editor(url)
            names = json.dumps(ed.rpc("tools/call", {"name": "list_toolsets", "arguments": {}}))
            if "quick_engine" in names:
                return ed
            last = "QuickEngine not registered yet"
        except (urllib.error.URLError, ConnectionError, OSError, RuntimeError) as e:
            last = e
        time.sleep(5)
    raise TimeoutError(f"the Unreal editor's MCP server didn't come up: {last}")
