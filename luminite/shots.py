"""Screenshots the companion can look at: a page on this computer, or an HTML / SVG / image file in the workspace.

A hidden Edge or Chrome is started for one picture and thrown away: its own empty profile, no extensions, and name
lookups for anything but localhost switched off, so a page being checked cannot call out to the internet. The
picture is a JPEG under <data>/shots/, kept for a day. Talking to the browser uses the DevTools protocol over the
`websockets` package the app already ships; the approach is Lumi's ui-verify checker, cut down to "load, wait, shoot".

Only two kinds of target are accepted (target_url): http(s) on localhost / 127.0.0.1 / [::1], and files inside the
workspace with a viewable suffix. Everything else is refused before a browser is started.
"""

from __future__ import annotations

import base64
import json
import os
import re
import shutil
import socket
import subprocess
import tempfile
import time
import urllib.request
import uuid
from pathlib import Path
from urllib.parse import urlsplit

from . import paths
from .approvals import Refused

MAX_SHOT_BYTES = 4 * 1024 * 1024
JPEG_QUALITY = 75
KEEP_S = 24 * 3600
TIMEOUT_S = 30
LOCAL_HOSTS = {"127.0.0.1", "localhost", "::1"}
VIEWABLE = {".html", ".htm", ".svg", ".png", ".jpg", ".jpeg", ".gif", ".webp"}
ID_RE = re.compile(r"[0-9a-f]{12}")
_NO_WINDOW = getattr(subprocess, "CREATE_NO_WINDOW", 0)


class ShotError(RuntimeError):
    """The message is for the companion and the user: plain words."""


def find_browser() -> str | None:
    env = os.environ.get("LUMINITE_CHROME")
    found = [env] if env else []
    for root in (os.environ.get("PROGRAMFILES(X86)"), os.environ.get("PROGRAMFILES"), os.environ.get("LOCALAPPDATA")):
        if root:
            found += [os.path.join(root, "Microsoft", "Edge", "Application", "msedge.exe"),
                      os.path.join(root, "Google", "Chrome", "Application", "chrome.exe")]
    found += [shutil.which(n) for n in ("msedge", "google-chrome", "chromium", "chromium-browser", "chrome")]
    for p in found:
        if p and os.path.exists(p):
            return p
    return None


def target_url(ctx: dict, target: str) -> str:
    """The URL to open for a target, or Refused. Imported lazily: tools.py imports this module."""
    from . import tools
    target = str(target or "").strip()
    if not target:
        raise Refused("Say what to take a screenshot of: a localhost address or a file in the workspace.")
    if re.match(r"^[a-zA-Z][a-zA-Z0-9+.-]*://", target) or target.lower().startswith(("file:", "data:", "javascript:")):
        u = urlsplit(target)
        if u.scheme in ("http", "https") and (u.hostname or "").lower() in LOCAL_HOSTS:
            return target
        raise Refused("I only take screenshots of pages on this computer (localhost) or files in the workspace.")
    p = tools.resolve(ctx, target)
    if not p.is_file():
        raise Refused(f"{target} isn't a file in the workspace.")
    if p.suffix.lower() not in VIEWABLE:
        raise Refused(f"{target} isn't something a browser can show (HTML, SVG or an image).")
    return p.as_uri()


def folder() -> Path:
    return paths.sub("shots")


def path_for(shot_id: str) -> Path | None:
    if not isinstance(shot_id, str) or not ID_RE.fullmatch(shot_id):
        return None
    p = folder() / f"{shot_id}.jpg"
    return p if p.is_file() else None


def data_url(shot_id: str) -> str:
    return "data:image/jpeg;base64," + base64.b64encode(path_for(shot_id).read_bytes()).decode()


def _sweep() -> None:
    cutoff = time.time() - KEEP_S
    for p in folder().glob("*.jpg"):
        try:
            if p.stat().st_mtime < cutoff:
                p.unlink()
        except OSError:
            pass


def _problems(events: list) -> list[str]:
    """Script errors and console errors the page raised while it loaded."""
    out = []
    for e in events:
        m, p = e.get("method"), e.get("params") or {}
        if m == "Runtime.exceptionThrown":
            d = p.get("exceptionDetails") or {}
            out.append("script error: " + str((d.get("exception") or {}).get("description") or d.get("text") or "")[:200])
        elif m == "Runtime.consoleAPICalled" and p.get("type") == "error":
            out.append("console error: " + " ".join(str(a.get("value", a.get("description", ""))) for a in p.get("args") or [])[:200])
        elif m == "Log.entryAdded" and (p.get("entry") or {}).get("level") == "error":
            out.append("error: " + str(p["entry"].get("text") or "")[:160] + (f" ({p['entry'].get('url')})" if p["entry"].get("url") else ""))
    return list(dict.fromkeys(out))[:10]


def capture(ctx: dict, target: str, width: int = 1280, height: int = 800, wait_ms: int = 800) -> dict:
    """Open the target in a hidden browser, wait, take one picture. Returns {id, path, width, height, problems}."""
    from websockets.sync.client import connect
    url = target_url(ctx, target)
    exe = find_browser()
    if not exe:
        raise ShotError("No Edge or Chrome was found on this PC, so I can't take screenshots.")
    width, height = max(320, min(2560, int(width or 1280))), max(200, min(2000, int(height or 800)))
    wait_s = max(0, min(5000, int(wait_ms if wait_ms is not None else 800))) / 1000
    _sweep()
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        port = s.getsockname()[1]
    profile = tempfile.mkdtemp(prefix="luminite-shot")
    proc = subprocess.Popen(
        [exe, "--headless=new", f"--remote-debugging-port={port}", f"--user-data-dir={profile}",
         f"--window-size={width},{height}", "--no-first-run", "--mute-audio", "--hide-scrollbars", "--disable-extensions",
         "--disable-sync", "--disable-background-networking", "--no-default-browser-check",
         "--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE localhost", "about:blank"],
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, creationflags=_NO_WINDOW)
    ws = None
    deadline = time.time() + TIMEOUT_S
    events: list = []
    try:
        tabs = None
        while time.time() < deadline:
            try:
                tabs = json.load(urllib.request.urlopen(f"http://127.0.0.1:{port}/json", timeout=2))
                if any(t.get("type") == "page" for t in tabs):
                    break
            except OSError:
                time.sleep(0.25)
        page = next((t for t in tabs or [] if t.get("type") == "page"), None)
        if not page:
            raise ShotError("The browser started but never answered. Try again.")
        ws = connect(page["webSocketDebuggerUrl"], max_size=None)
        n = [0]

        def send(method: str, **params) -> dict:
            n[0] += 1
            ws.send(json.dumps({"id": n[0], "method": method, "params": params}))
            while True:
                msg = json.loads(ws.recv(timeout=max(1, deadline - time.time())))
                if msg.get("id") == n[0]:
                    if "error" in msg:
                        raise ShotError(f"The browser refused {method}: {msg['error'].get('message')}")
                    return msg.get("result", {})
                events.append(msg)

        def drain(seconds: float) -> None:
            end = time.time() + seconds
            while time.time() < end:
                try:
                    msg = json.loads(ws.recv(timeout=max(0.01, end - time.time())))
                except TimeoutError:
                    break
                if msg.get("method") == "Page.javascriptDialogOpening":
                    send("Page.handleJavaScriptDialog", accept=False)
                events.append(msg)

        for domain in ("Page", "Runtime", "Log"):
            send(f"{domain}.enable")
        send("Page.setInterceptFileChooserDialog", enabled=True)
        nav = send("Page.navigate", url=url)
        if nav.get("errorText"):
            raise ShotError(f"That page didn't open ({nav['errorText']}). Is the server running?")
        while time.time() < deadline - 5 and not any(e.get("method") == "Page.loadEventFired" for e in events):
            drain(0.1)
        drain(wait_s)
        data = base64.b64decode(send("Page.captureScreenshot", format="jpeg", quality=JPEG_QUALITY)["data"])
    except TimeoutError:
        raise ShotError("The page took too long to load, so there is no screenshot.") from None
    except OSError as e:
        raise ShotError(f"The browser couldn't be driven ({type(e).__name__}).") from e
    finally:
        try:
            if ws:
                ws.close()
        except Exception:   # noqa: BLE001
            pass
        proc.kill()
        proc.wait()
        shutil.rmtree(profile, ignore_errors=True)
    if len(data) > MAX_SHOT_BYTES:
        raise ShotError("The screenshot is too big. Try a smaller width or height.")
    shot_id = uuid.uuid4().hex[:12]
    path = folder() / f"{shot_id}.jpg"
    path.write_bytes(data)
    return {"id": shot_id, "path": path, "width": width, "height": height, "problems": _problems(events)}
