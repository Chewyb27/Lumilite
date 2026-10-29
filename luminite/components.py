"""Optional heavy parts, installed only when the user turns them on (Settings -> Components). Nothing here runs
without the user pressing the button, and nothing needs admin rights: everything lands under <data>/components/.

  discord     discord.py (MIT), pip-installed into <data>/components/site and imported in-process
  chatterbox  chatterbox-tts (MIT) in its own venv <data>/components/chatterbox; its server runs as a separate
              process with that venv's python, so PyTorch never loads into Lumi-Nite itself

Installs need a Python 3.10+ on the machine: the app's own interpreter in a dev checkout, otherwise the `py`
launcher or `python` on PATH. Logs are kept so the UI can show exactly what pip did.
"""

from __future__ import annotations

import shutil
import subprocess
import sys
import threading
from pathlib import Path

from . import paths

_NO_WINDOW = getattr(subprocess, "CREATE_NO_WINDOW", 0)
_jobs: dict[str, dict] = {}
_server: subprocess.Popen | None = None


def site_dir() -> Path:
    return paths.sub("components") / "site"


def venv_python() -> Path:
    base = paths.sub("components") / "chatterbox"
    return base / ("Scripts/python.exe" if sys.platform == "win32" else "bin/python")


def add_site_to_path() -> None:
    p = str(site_dir())
    if site_dir().exists() and p not in sys.path:
        sys.path.append(p)


def find_python() -> list[str] | None:
    if not getattr(sys, "frozen", False):
        return [sys.executable]
    candidates = [["py", "-3"], ["python"], ["python3"]]
    for c in candidates:
        if not shutil.which(c[0]):
            continue
        try:
            out = subprocess.run([*c, "-c", "import sys; print(sys.version_info >= (3, 10))"], capture_output=True,
                                 text=True, timeout=20, creationflags=_NO_WINDOW)
            if out.stdout.strip() == "True":
                return c
        except (OSError, subprocess.TimeoutExpired):
            continue
    return None


def status() -> dict:
    add_site_to_path()
    try:
        import discord  # noqa: F401
        discord_ok = True
    except ImportError:
        discord_ok = False
    return {
        "python": bool(find_python()),
        "discord": {"installed": discord_ok, "job": _jobs.get("discord")},
        "chatterbox": {"installed": venv_python().exists(), "running": bool(_server and _server.poll() is None),
                       "job": _jobs.get("chatterbox")},
    }


def _run(job: dict, cmd: list[str]) -> bool:
    job["log"].append("$ " + " ".join(cmd))
    p = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, encoding="utf-8",
                         errors="replace", creationflags=_NO_WINDOW)
    for line in p.stdout:
        job["log"].append(line.rstrip()[:300])
        del job["log"][:-200]
    return p.wait() == 0


def install(name: str) -> dict:
    if name not in ("discord", "chatterbox"):
        raise ValueError("unknown component")
    if (_jobs.get(name) or {}).get("state") == "running":
        return _jobs[name]
    py = find_python()
    if not py:
        raise RuntimeError("Installing this needs Python 3.10 or newer on this PC (python.org). Nothing was changed.")
    job = {"state": "running", "log": []}
    _jobs[name] = job

    def work():
        ok = False
        try:
            if name == "discord":
                ok = _run(job, [*py, "-m", "pip", "install", "--upgrade", "--target", str(site_dir()),
                                "discord.py>=2.4"])
            else:
                venv = venv_python().parents[1]
                ok = (venv_python().exists() or _run(job, [*py, "-m", "venv", str(venv)])) and \
                    _run(job, [str(venv_python()), "-m", "pip", "install", "--upgrade", "chatterbox-tts"])
        except Exception as e:   # noqa: BLE001
            job["log"].append(f"error: {e}")
        job["state"] = "done" if ok else "failed"
        add_site_to_path()
    threading.Thread(target=work, daemon=True, name=f"install-{name}").start()
    return job


def start_chatterbox(port: int = 8004) -> None:
    global _server
    if _server and _server.poll() is None:
        return
    if not venv_python().exists():
        raise RuntimeError("Install Chatterbox first.")
    script = paths.sub("components") / "chatterbox_server.py"
    shutil.copyfile(Path(__file__).with_name("chatterbox_server.py"), script)
    log = open(paths.sub("components") / "chatterbox.log", "a", encoding="utf-8")
    _server = subprocess.Popen([str(venv_python()), str(script), "--port", str(int(port))], stdout=log,
                               stderr=subprocess.STDOUT, creationflags=_NO_WINDOW)


def stop_chatterbox() -> None:
    global _server
    if _server and _server.poll() is None:
        _server.terminate()
    _server = None
