"""Optional heavy parts, installed only when the user turns them on (Settings -> Components). Nothing here runs
without the user pressing the button, and nothing needs admin rights: everything lands under <data>/components/.

  discord      discord.py (MIT), pip-installed into <data>/components/site and imported in-process
  chatterbox   chatterbox-tts (MIT) in its own venv <data>/components/chatterbox; its server runs as a separate
               process with that venv's python, so PyTorch never loads into Lumi-Nite itself
  voicedesign  qwen-tts (Apache-2.0) in its own venv <data>/components/voicedesign: turns a written description into
               the one sample clip Chatterbox clones (voice_design.py). Separate from Chatterbox so neither one's
               pinned dependencies can break the other.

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
VENVS = {"chatterbox": ["chatterbox-tts"], "voicedesign": ["qwen-tts"]}


def site_dir() -> Path:
    return paths.sub("components") / "site"


def venv_python(name: str = "chatterbox") -> Path:
    base = paths.sub("components") / name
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
        "chatterbox": {"installed": venv_python("chatterbox").exists(),
                       "running": bool(_server and _server.poll() is None), "job": _jobs.get("chatterbox")},
        "voicedesign": {"installed": venv_python("voicedesign").exists(), "job": _jobs.get("voicedesign")},
        "design": _jobs.get("design"),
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
    if name not in ("discord", *VENVS):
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
                vpy = venv_python(name)
                ok = (vpy.exists() or _run(job, [*py, "-m", "venv", str(vpy.parents[1])])) and \
                    _run(job, [str(vpy), "-m", "pip", "install", "--upgrade", *VENVS[name]])
        except Exception as e:   # noqa: BLE001
            job["log"].append(f"error: {e}")
        job["state"] = "done" if ok else "failed"
        add_site_to_path()
    threading.Thread(target=work, daemon=True, name=f"install-{name}").start()
    return job


def _script(name: str) -> Path:
    """Copy a helper script next to the components (it runs with a venv's python, outside the app)."""
    target = paths.sub("components") / name
    shutil.copyfile(Path(__file__).with_name(name), target)
    return target


def start_chatterbox(port: int = 8004) -> None:
    global _server
    if _server and _server.poll() is None:
        return
    if not venv_python("chatterbox").exists():
        raise RuntimeError("Install Chatterbox first.")
    log = open(paths.sub("components") / "chatterbox.log", "a", encoding="utf-8")
    _server = subprocess.Popen([str(venv_python("chatterbox")), str(_script("chatterbox_server.py")), "--port",
                                str(int(port))], stdout=log, stderr=subprocess.STDOUT, creationflags=_NO_WINDOW)


def stop_chatterbox() -> None:
    global _server
    if _server and _server.poll() is None:
        _server.terminate()
    _server = None


def design_voice(prompt: str, sample_text: str, out: Path) -> dict:
    """Render one sample clip in the voice the prompt describes (background job; poll status()["design"])."""
    if not venv_python("voicedesign").exists():
        raise RuntimeError("Install the voice designer first (Settings -> Components).")
    if (_jobs.get("design") or {}).get("state") == "running":
        raise RuntimeError("A voice is already being designed.")
    job = {"state": "running", "log": []}
    _jobs["design"] = job
    out.unlink(missing_ok=True)
    # arguments go to the process directly (no shell), so the description can't become a command
    cmd = [str(venv_python("voicedesign")), str(_script("voice_design.py")), "--instruct", prompt, "--text",
           sample_text, "--out", str(out)]

    def work():
        try:
            ok = _run(job, cmd) and out.exists()
        except Exception as e:   # noqa: BLE001
            job["log"].append(f"error: {e}")
            ok = False
        job["state"] = "done" if ok else "failed"
    threading.Thread(target=work, daemon=True, name="design-voice").start()
    return job
