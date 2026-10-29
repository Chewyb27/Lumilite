"""The Hermes engine: Hermes Agent (NousResearch, MIT) drives the work; the companion stays themselves and the user's approvals
stay in charge.

Same TUI-gateway protocol Lumi's own bridge uses (server/process/hermes_ws_bridge.py + hermes_tui_gateway_client.js):
  credential   gateless (loopback) dashboard: scrape window.__HERMES_SESSION_TOKEN__ from GET / -> /api/ws?token=
               login-gated dashboard: POST /auth/password-login, POST /api/auth/ws-ticket -> /api/ws?ticket=
  handshake    wait for event gateway.ready, then client.capabilities {server_requests: true} -- without it the
               gateway withdraws every approval instantly
  turn         session.create -> (config.set model) -> prompt.submit; events message.delta / tool.start /
               tool.complete / message.complete / status / error
  srq-approval routed through OUR approval manager (the user's policies and danger rules apply); Hermes is only ever
               told "once" or "never" -- "always" is remembered on our side, scoped, never handed to Hermes
  srq-sudo / secret / vault.* / connection / anything else: refused. Credentials are never handed to an agent.
  srq-clarify: answered empty (the companion asks the user directly in the reply).

The companion's personality goes in as a preamble on the session's first prompt, so the agent speaks as them.
We integrate Hermes; we never bundle or redistribute it.
"""

from __future__ import annotations

import json
import re
import threading
import time
from urllib.parse import quote, urlsplit

import httpx

from . import approvals, events, keystore, persona
from .llm import LLMError

_TOKEN_RE = re.compile(r'window\.__HERMES_SESSION_TOKEN__\s*=\s*"([^"]+)"')
RPC_TIMEOUT_S = 30
TURN_TIMEOUT_S = 1800
HERMES_PROVIDER_IDS = {"nim": "nvidia", "ollama": "ollama", "openai": "openrouter"}


class HermesError(LLMError):
    pass


def _ws_base(base: str) -> str:
    parts = urlsplit(base)
    return f"{'wss' if parts.scheme == 'https' else 'ws'}://{parts.netloc}"


def credential_url(s: dict) -> str:
    h = s.get("hermes") or {}
    base = (h.get("url") or "").rstrip("/")
    if not base.startswith(("http://", "https://")):
        raise HermesError("Set the Hermes dashboard URL in Settings -> Engine (e.g. http://127.0.0.1:9119).")
    with httpx.Client(timeout=10) as http:
        try:
            st = http.get(f"{base}/api/status")
            status = st.json() if st.status_code == 200 else None
        except (httpx.HTTPError, ValueError):
            status = None
        if status and status.get("auth_required"):
            user, pw = h.get("username") or "", keystore.get_secret("hermes")
            if not user or not pw:
                raise HermesError("This Hermes dashboard needs a login: add the username in Settings -> Engine and "
                                  "the password under Keys.")
            providers = status.get("auth_providers") or []
            provider = h.get("login_provider") or ("basic" if "basic" in providers else (providers or ["basic"])[0])
            r = http.post(f"{base}/auth/password-login",
                          json={"provider": provider, "username": user, "password": pw, "next": ""})
            if r.status_code != 200:
                raise HermesError(f"Hermes refused the login (HTTP {r.status_code}).")
            t = http.post(f"{base}/api/auth/ws-ticket")
            ticket = (t.json() or {}).get("ticket") if t.status_code == 200 else None
            if not ticket:
                raise HermesError(f"Hermes wouldn't give a connection ticket (HTTP {t.status_code}).")
            return f"{_ws_base(base)}/api/ws?ticket={quote(ticket, safe='')}"
        try:
            r = http.get(f"{base}/")
        except httpx.HTTPError as e:
            raise HermesError(f"Couldn't reach Hermes at {base} ({type(e).__name__}). Is it running?")
        m = _TOKEN_RE.search(r.text if r.status_code == 200 else "")
        if not m:
            raise HermesError(f"{base} answered, but it doesn't look like a Hermes dashboard.")
        return f"{_ws_base(base)}/api/ws?token={quote(m.group(1), safe='')}"


class Gateway:
    """A small synchronous JSON-RPC client over the gateway WebSocket, with a reader thread."""

    def __init__(self, url: str, on_event, on_request):
        from websockets.sync.client import connect
        self.ws = connect(url, open_timeout=15, max_size=64 * 1024 * 1024)
        self.on_event, self.on_request = on_event, on_request
        self._next = 1
        self._pending: dict[int, dict] = {}
        self._lock = threading.Lock()
        self.ready = threading.Event()
        self.closed = threading.Event()
        threading.Thread(target=self._reader, daemon=True, name="hermes-reader").start()

    def _reader(self):
        try:
            for raw in self.ws:
                msg = json.loads(raw)
                if msg.get("method") == "event":
                    p = msg.get("params") or {}
                    if p.get("type") == "gateway.ready" and not self.ready.is_set():
                        self.ready.set()
                    self.on_event(p.get("type"), p.get("payload") or {}, p.get("session_id"))
                elif msg.get("id") is not None and msg.get("id") in self._pending:
                    slot = self._pending[msg["id"]]
                    slot["msg"] = msg
                    slot["gate"].set()
                elif str(msg.get("method", "")).startswith("srq-"):
                    threading.Thread(target=self._serve, args=(msg,), daemon=True).start()
        except Exception:   # noqa: BLE001 -- the socket closing ends the reader
            pass
        finally:
            self.closed.set()
            for slot in list(self._pending.values()):
                slot["gate"].set()

    def _serve(self, msg):
        method = msg["method"][4:]
        try:
            result = self.on_request(method, msg.get("params") or {})
            self._send({"jsonrpc": "2.0", "id": msg["id"], "result": result})
        except Exception as e:   # noqa: BLE001
            self._send({"jsonrpc": "2.0", "id": msg["id"], "error": {"code": -32603, "message": str(e)[:200]}})

    def _send(self, obj):
        with self._lock:
            self.ws.send(json.dumps(obj))

    def rpc(self, method: str, params: dict):
        with self._lock:
            rid = self._next
            self._next += 1
        slot = {"gate": threading.Event(), "msg": None}
        self._pending[rid] = slot
        self._send({"jsonrpc": "2.0", "id": rid, "method": method, "params": params})
        slot["gate"].wait(RPC_TIMEOUT_S)
        self._pending.pop(rid, None)
        msg = slot["msg"]
        if msg is None:
            raise HermesError(f"Hermes didn't answer {method}.")
        if msg.get("error"):
            raise HermesError(f"Hermes: {msg['error'].get('message', msg['error'])}")
        return msg.get("result") or {}

    def close(self):
        try:
            self.ws.close()
        except Exception:   # noqa: BLE001
            pass


def _answer_request(method: str, params: dict, manager=None) -> dict:
    """What we tell Hermes when it asks something mid-turn."""
    manager = manager or approvals.manager
    if method == "approval":
        command = str(params.get("command") or "")
        desc = str(params.get("description") or "")
        try:
            manager.check("hermes_action", f"Hermes wants to: {desc or command}"[:300], command, key=command,
                          dangerous=approvals.is_dangerous(command))
            return {"choice": "once"}
        except approvals.Refused:
            return {"choice": "never"}
    if method == "clarify":
        return {"answers": {}}
    raise HermesError(f"{method} requests are refused: credentials and connections stay with the user.")


def run(text: str, s: dict, recalled: list, emit, cancel: threading.Event):
    """One turn through Hermes. Returns (reply, thought, tools used)."""
    url = credential_url(s)
    done = threading.Event()
    state = {"text": [], "final": None, "error": None, "tools": [], "session": None}
    ts = persona.ThoughtStream()

    def on_event(etype, payload, session_id):
        if state["session"] and session_id and session_id != state["session"]:
            return                                  # a subagent's events
        if etype == "message.delta":
            clean = ts.feed(payload.get("text") or "")
            if clean:
                state["text"].append(clean)
                emit({"type": "text", "text": clean})
                events.emit("stream", chars=len(clean))
        elif etype == "tool.start":
            name = str(payload.get("name") or "tool")
            state["tools"].append({"name": name, "ok": True})
            emit({"type": "tool", "phase": "start", "name": name, "summary": f"Hermes: {name}"})
            events.emit("agent", type="tool.start", name=name)
        elif etype == "tool.complete":
            name = str(payload.get("name") or "tool")
            emit({"type": "tool", "phase": "end", "name": name, "ok": True,
                  "output": str(payload.get("result") or "")[:4000]})
        elif etype == "message.complete":
            state["final"] = payload.get("text")
            events.emit("agent", type="message.complete")
            done.set()
        elif etype == "error":
            state["error"] = str(payload.get("message") or payload)[:300]
            done.set()
        elif etype == "status" and re.search(r"failed|canceled|rejected", str(payload.get("state", "")), re.I):
            state["error"] = state["error"] or f"Hermes: {payload.get('state')}"
            done.set()

    gw = Gateway(url, on_event, _answer_request)
    try:
        if not gw.ready.wait(15):
            raise HermesError("Hermes connected but never said it was ready.")
        gw.rpc("client.capabilities", {"server_requests": True})
        state["session"] = (gw.rpc("session.create", {}) or {}).get("session_id")
        h = s.get("hermes") or {}
        model = h.get("model") or ""
        if model:
            hp = HERMES_PROVIDER_IDS.get(s["provider"]["kind"])
            value = " ".join([*(["--provider", hp] if hp else []), model,
                              *(["--reasoning", h["effort"]] if h.get("effort") else [])])
            try:
                gw.rpc("config.set", {"key": "model", "value": value, "session_id": state["session"]})
            except HermesError:
                pass
        preamble = persona.system_prompt(s, s.get("workspace") or "", recalled, with_tools=False)
        prompt = (f"[WHO YOU ARE -- speak as this character throughout]\n{preamble}\n\n"
                  f"[WORKSPACE] {s.get('workspace') or '(none)'}\n\n[YOUR USER SAYS]\n{text}")
        events.emit("agent", type="prompt")
        gw.rpc("prompt.submit", {"session_id": state["session"], "text": prompt})
        deadline = time.time() + TURN_TIMEOUT_S
        while not done.wait(0.5):
            if cancel.is_set():
                try:
                    gw.rpc("session.interrupt", {"session_id": state["session"]})
                except HermesError:
                    pass
                state["text"].append("(stopped)")
                break
            if gw.closed.is_set():
                raise HermesError("The connection to Hermes dropped mid-turn.")
            if time.time() > deadline:
                raise HermesError("Hermes took too long on this one.")
        if state["error"]:
            raise HermesError(state["error"])
        tail = ts.flush()
        if tail:
            state["text"].append(tail)
            emit({"type": "text", "text": tail})
        reply = "".join(state["text"]).strip()
        if state["final"] and not reply:
            reply, thought = persona.extract_thought(state["final"])
            reply = reply.strip()
            emit({"type": "text", "text": reply})
            return reply, thought, state["tools"]
        return reply, ts.thought, state["tools"]
    finally:
        try:
            if state["session"]:
                gw.rpc("session.close", {"session_id": state["session"]})
        except Exception:   # noqa: BLE001
            pass
        gw.close()


def check(s: dict) -> dict:
    try:
        credential_url(s)
        return {"ok": True}
    except HermesError as e:
        return {"ok": False, "error": str(e)}
