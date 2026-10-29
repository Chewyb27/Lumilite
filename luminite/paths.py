"""Where Lumi-Nite keeps things.

Everything the companion owns lives under one data folder -- %APPDATA%/LumiNite on Windows, ~/.luminite elsewhere -- so a
user can open it, read it, back it up or delete it. Secrets never live here (see keystore.py).

    <data>/settings.json        the companion: name, setup stages, provider, engine, git level, palette ...
    <data>/mind/                memories, knowledge, journal, thoughts, personality sheet, inner state
    <data>/avatars/             the optional VRM
    <data>/voices/              voice reference clips
    <data>/components/          optional installs (discord.py, the Chatterbox venv)

LUMINITE_HOME overrides the folder (tests point it at a temp dir).
"""

import os
import sys
from pathlib import Path


def data_dir() -> Path:
    override = os.environ.get("LUMINITE_HOME")
    if override:
        base = Path(override)
    elif sys.platform == "win32":
        base = Path(os.environ.get("APPDATA") or Path.home() / "AppData" / "Roaming") / "LumiNite"
    else:
        base = Path.home() / ".luminite"
    base.mkdir(parents=True, exist_ok=True)
    return base


def sub(name: str) -> Path:
    p = data_dir() / name
    p.mkdir(parents=True, exist_ok=True)
    return p


def mind_dir() -> Path:
    return sub("mind")


def static_dir() -> Path:
    """The UI files: next to the package in a checkout, under _MEIPASS in a PyInstaller bundle."""
    root = Path(getattr(sys, "_MEIPASS", Path(__file__).resolve().parents[1]))
    return root / "static"


def write_atomic(path: Path, text: str) -> None:
    """Write via a temp file and rename, so a crash mid-write never leaves half a file."""
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_name(path.name + ".tmp")
    tmp.write_text(text, encoding="utf-8")
    tmp.replace(path)
