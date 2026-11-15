"""Optional parts, installed only when the user turns them on. Nothing here runs without the user pressing the
button, and nothing needs admin rights: everything lands under <data>/components/.

  discord      discord.py (MIT), installed into <data>/components/site and imported in-process
  voice        Chatterbox + the voice designer: see voice_setup.py (its own environments, models and progress)

Nothing needs a Python on the user's PC. The bundled `uv` tool does the installing; for Discord it fetches packages
built for the Python this app itself runs on.
"""

from __future__ import annotations

import subprocess
import sys
import threading
from pathlib import Path

from . import paths, voice_setup

_NO_WINDOW = getattr(subprocess, "CREATE_NO_WINDOW", 0)
_jobs: dict[str, dict] = {}


def site_dir() -> Path:
    return paths.sub("components") / "site"


def add_site_to_path() -> None:
    p = str(site_dir())
    if site_dir().exists() and p not in sys.path:
        sys.path.append(p)


def status() -> dict:
    add_site_to_path()
    try:
        import discord  # noqa: F401
        discord_ok = True
    except ImportError:
        discord_ok = False
    return {"tool": bool(voice_setup.uv_path()), "discord": {"installed": discord_ok, "job": _jobs.get("discord")}}


def _run(job: dict, cmd: list[str]) -> bool:
    job["log"].append("$ " + " ".join(cmd))
    p = voice_setup._popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, encoding="utf-8",
                           errors="replace", env=voice_setup._env())
    for line in p.stdout:
        job["log"].append(line.rstrip()[:300])
        del job["log"][:-200]
    return p.wait() == 0


def install(name: str) -> dict:
    if name != "discord":
        raise ValueError("unknown component")
    if (_jobs.get(name) or {}).get("state") == "running":
        return _jobs[name]
    uv = voice_setup.uv_path()
    if not uv:
        raise RuntimeError("This copy of Lumi-Nite is missing its installer tool (uv). Reinstall Lumi-Nite from the "
                           "download page; nothing was changed.")
    job = {"state": "running", "log": []}
    _jobs[name] = job
    ver = f"{sys.version_info.major}.{sys.version_info.minor}"

    def work():
        ok = False
        try:
            # packages for the app's own Python version, unpacked into a folder the app imports from
            ok = _run(job, [str(uv), "pip", "install", "--python", voice_setup.PYTHON, "--python-version", ver,
                            "--target", str(site_dir()), "--upgrade", "discord.py>=2.4"])
        except Exception as e:   # noqa: BLE001
            job["log"].append(f"error: {e}")
        job["state"] = "done" if ok else "failed"
        add_site_to_path()
    threading.Thread(target=work, daemon=True, name=f"install-{name}").start()
    return job
