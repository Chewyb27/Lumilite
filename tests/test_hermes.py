"""The Hermes engine against a fake TUI gateway that speaks the same JSON-RPC protocol Lumi's bridge uses."""

import json
import threading

import pytest

from luminite import approvals, hermes, settings

ws_sync = pytest.importorskip("websockets.sync.server")
from websockets.http11 import Response  # noqa: E402
from websockets.datastructures import Headers  # noqa: E402

TOKEN_PAGE = '<script>window.__HERMES_SESSION_TOKEN__ = "tok123";</script>'


class FakeGateway:
    def __init__(self, ask=("approval", {"request_id": "r1", "command": "rm -rf build", "description": "clean the build"})):
        self.seen, self.ask, self.answers, self.tokens = [], ask, [], []
        self.srv = ws_sync.serve(self.handler, "127.0.0.1", 0, process_request=self.http)
        self.port = self.srv.socket.getsockname()[1]
        threading.Thread(target=self.srv.serve_forever, daemon=True).start()

    def http(self, connection, request):
        if request.path == "/api/status":
            return Response(404, "Not Found", Headers(), b"")
        if request.path == "/":
            return Response(200, "OK", Headers([("Content-Type", "text/html")]), TOKEN_PAGE.encode())
        self.tokens.append(request.path)
        return None

    def handler(self, ws):
        send = lambda o: ws.send(json.dumps(o))   # noqa: E731
        send({"method": "event", "params": {"type": "gateway.ready", "payload": {}}})
        for raw in ws:
            msg = json.loads(raw)
            if "method" not in msg:                     # an answer to our server->client request
                self.answers.append(msg)
                send({"method": "event", "params": {"type": "message.delta", "session_id": "s1",
                                                    "payload": {"text": "<think>hm</think>All "}}})
                send({"method": "event", "params": {"type": "message.delta", "session_id": "s1", "payload": {"text": "done."}}})
                send({"method": "event", "params": {"type": "message.complete", "session_id": "s1", "payload": {"text": "All done."}}})
                continue
            self.seen.append(msg)
            result = {"session_id": "s1"} if msg["method"] == "session.create" else {}
            send({"jsonrpc": "2.0", "id": msg["id"], "result": result})
            if msg["method"] == "prompt.submit":
                method, params = self.ask
                send({"jsonrpc": "2.0", "id": 900, "method": f"srq-{method}", "params": params})

    def close(self):
        self.srv.shutdown()


def run_with(gw, answer):
    settings.update({"engine": "hermes", "hermes": {"url": f"http://127.0.0.1:{gw.port}"}})
    out = []

    def on_request(req):
        out.append(req)
        threading.Timer(0.05, lambda: approvals.manager.answer(req["id"], answer)).start()
    approvals.manager.on_request = on_request
    try:
        reply, thought, used = hermes.run("clean up", settings.load(), [], out.append, threading.Event())
    finally:
        approvals.manager.on_request = None
    return reply, thought, out


def test_handshake_persona_and_approved_action():
    gw = FakeGateway()
    try:
        settings.update({"name": "Juno"})
        reply, thought, out = run_with(gw, "once")
        methods = [m["method"] for m in gw.seen]
        assert methods[:3] == ["client.capabilities", "session.create", "prompt.submit"]
        assert gw.seen[0]["params"] == {"server_requests": True}
        assert "tok123" in gw.tokens[0]
        assert "You are Juno" in gw.seen[2]["params"]["text"]           # the companion speaks as themselves
        asked = [e for e in out if isinstance(e, dict) and e.get("tool") == "hermes_action"]
        assert asked and asked[0]["dangerous"]                          # rm -rf: always asked, never "always"
        assert gw.answers[0]["result"] == {"choice": "once"}
        assert reply == "All done." and thought == "hm"
    finally:
        gw.close()


def test_denied_action_tells_hermes_never():
    gw = FakeGateway()
    try:
        run_with(gw, "deny")
        assert gw.answers[0]["result"] == {"choice": "never"}
    finally:
        gw.close()


def test_secret_requests_are_refused():
    gw = FakeGateway(ask=("secret", {"request_id": "r2", "name": "GITHUB_TOKEN"}))
    try:
        run_with(gw, "once")
        assert "error" in gw.answers[0] and "refused" in gw.answers[0]["error"]["message"]
    finally:
        gw.close()
