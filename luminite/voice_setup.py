"""Voice on this PC, set up from inside the app. The user never touches Python, pip or PATH.

What it does, in order (each step is safe to repeat, so an interrupted setup carries on where it stopped):

  python       a private Python, fetched by the bundled `uv` tool into <data>/components/python
  chatterbox   the speech engine (chatterbox-tts, MIT) in its own environment
  voicedesign  the voice designer (qwen-tts, Apache-2.0) in its own environment
  model-speech the Chatterbox Turbo weights
  model-design the Qwen3-TTS VoiceDesign weights
  check        start the speech engine once and wait until it says it is ready

Everything lands under <data>/components/ (no admin rights), including the model files (HF_HOME points there), so
deleting that folder removes voice completely. PyTorch is installed for the graphics card when a supported NVIDIA
card is found, otherwise for the processor. After setup the engines run offline (HF_HUB_OFFLINE), so nothing is
downloaded behind the user's back.

The speech engine (chatterbox_server.py) is a separate process this module owns: it is started when speech is first
needed (or at launch, in the background), restarted if it has died, stopped while a voice is being designed so the
designer can have the graphics memory, and stopped when the app closes.
"""

from __future__ import annotations

import ctypes
import json
import os
import shutil
import socket
import subprocess
import sys
import threading
import time
from pathlib import Path

import httpx

from . import paths

PYTHON = "3.11"
# Pinned to the versions this was tested with (2026-11): both resolve torch 2.6.0, which uv shares between the two
# environments through hard links, so PyTorch is only on disk once.
# setuptools<81: Chatterbox's watermarker (resemble-perth) imports pkg_resources, which newer setuptools dropped and
# a uv environment does not include at all; without it the engine cannot load.
PACKAGES = {"chatterbox": ["chatterbox-tts==0.1.7", "setuptools<81"], "voicedesign": ["qwen-tts==0.1.1"]}
SPEECH_REPO = "ResembleAI/chatterbox-turbo"
# Only the files ChatterboxTurboTTS.from_local reads (the repo also holds a 1 GB s3gen.safetensors Turbo never loads).
SPEECH_ALLOW = ["ve.safetensors", "t3_turbo_v1.safetensors", "s3gen_meanflow.safetensors", "*.json", "*.txt", "*.pt",
                "*.yaml"]
DESIGN_REPO = "Qwen/Qwen3-TTS-12Hz-1.7B-VoiceDesign"
GPU_MIN_MB = 4000            # an NVIDIA card smaller than this runs voice on the processor
SPEECH_FREE_MB = 3000        # free graphics memory the speech engine wants right now
DESIGN_FREE_MB = 6000        # free graphics memory the voice designer wants right now
MIN_RAM_GB = 7.5
NEED_GB = {"gpu": 16, "cpu": 11}   # disk space asked for before starting (downloads + unpacked files)
DOWNLOAD_GB = {"gpu": 11, "cpu": 8}   # roughly what comes down the wire (models 7.5 GB, the rest is PyTorch)
GB = 1024 ** 3

_NO_WINDOW = getattr(subprocess, "CREATE_NO_WINDOW", 0)
_lock = threading.RLock()
_job: dict = {"state": "idle"}
_proc: subprocess.Popen | None = None
_design: dict | None = None
_svc: subprocess.Popen | None = None
_svc_port = 0
_svc_device = ""


class VoiceError(RuntimeError):
    """Something the user should read: the message says what to do next."""


# ---------------------------------------------------------------- where things are
def root() -> Path:
    return paths.sub("components")


def venv_python(name: str) -> Path:
    return root() / name / ("Scripts/python.exe" if sys.platform == "win32" else "bin/python")


def model_dir(name: str) -> Path:
    """A model's own plain folder (speech | design): the engines load from it directly."""
    return root() / "models" / name


def log_path() -> Path:
    return root() / "voice_setup.log"


def _state_path() -> Path:
    return root() / "voice_setup.json"


def _load_state() -> dict:
    try:
        return json.loads(_state_path().read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return {}


def _save_state(st: dict) -> None:
    paths.write_atomic(_state_path(), json.dumps(st, indent=2))


def uv_path() -> Path | None:
    """The bundled uv (build_windows.ps1 puts it in vendor/bin, PyInstaller ships it as bin/); in a checkout, PATH."""
    exe = "uv.exe" if sys.platform == "win32" else "uv"
    base = Path(getattr(sys, "_MEIPASS", Path(__file__).resolve().parents[1]))
    for p in (base / "bin" / exe, base / "vendor" / "bin" / exe):
        if p.is_file():
            return p
    found = shutil.which("uv")
    return Path(found) if found else None


def _script(name: str) -> Path:
    """Copy a helper script next to the components (it runs with a venv's python, outside the app)."""
    target = root() / name
    shutil.copyfile(Path(__file__).with_name(name), target)
    return target


def _env(offline: bool = False) -> dict:
    e = dict(os.environ)
    for k in ("PYTHONHOME", "PYTHONPATH", "VIRTUAL_ENV", "UV_PYTHON", "UV_INDEX_URL", "PIP_INDEX_URL"):
        e.pop(k, None)
    e.update({
        "UV_PYTHON_INSTALL_DIR": str(root() / "python"),
        "UV_CACHE_DIR": str(root() / "cache"),          # same drive as the environments, so files are linked not copied
        "UV_PYTHON_PREFERENCE": "only-managed",
        "UV_NO_PROGRESS": "1",
        "HF_HOME": str(root() / "models"),
        "HF_HUB_DISABLE_SYMLINKS_WARNING": "1",
        "HF_HUB_DISABLE_TELEMETRY": "1",
        "HF_HUB_DISABLE_PROGRESS_BARS": "1",
        # Plain HTTP downloads: partial files are kept on disk and resumed. (The newer "xet" transfer holds
        # gigabytes in memory while it works and loses them if interrupted.)
        "HF_HUB_DISABLE_XET": "1",
        "PYTHONUTF8": "1",
        "PYTHONIOENCODING": "utf-8",
    })
    if offline:
        e["HF_HUB_OFFLINE"] = "1"
        e["TRANSFORMERS_OFFLINE"] = "1"
    return e


def _popen(cmd: list[str], **kw) -> subprocess.Popen:
    if getattr(sys, "frozen", False) and sys.platform == "win32":
        # PyInstaller points the DLL search path at the app's own folder, and child processes inherit that: another
        # Python would then load the app's DLLs. Reset it before starting one.
        try:
            ctypes.windll.kernel32.SetDllDirectoryW(None)
        except Exception:   # noqa: BLE001
            pass
    return subprocess.Popen([str(c) for c in cmd], creationflags=_NO_WINDOW, **kw)


def _log(line: str) -> None:
    try:
        with open(log_path(), "a", encoding="utf-8") as f:
            f.write(time.strftime("%Y-%m-%d %H:%M:%S ") + line.rstrip() + "\n")
    except OSError:
        pass


def _kill_tree(p: subprocess.Popen | None) -> None:
    if not p or p.poll() is not None:
        return
    try:
        if sys.platform == "win32":
            subprocess.run(["taskkill", "/T", "/F", "/PID", str(p.pid)], capture_output=True, creationflags=_NO_WINDOW,
                           timeout=20)
        else:
            p.terminate()
    except (OSError, subprocess.TimeoutExpired):
        p.kill()


# ---------------------------------------------------------------- what this PC can do
def gpus() -> list[dict]:
    """NVIDIA cards as [{name, total_mb, free_mb}]; empty when there is none (or no driver)."""
    exe = shutil.which("nvidia-smi")
    if not exe and sys.platform == "win32":
        cand = Path(os.environ.get("SystemRoot", r"C:\Windows")) / "System32" / "nvidia-smi.exe"
        exe = str(cand) if cand.is_file() else None
    if not exe:
        return []
    try:
        out = subprocess.run([exe, "--query-gpu=name,memory.total,memory.free", "--format=csv,noheader,nounits"],
                             capture_output=True, text=True, timeout=15, creationflags=_NO_WINDOW)
    except (OSError, subprocess.TimeoutExpired):
        return []
    return parse_gpus(out.stdout) if out.returncode == 0 else []


def parse_gpus(text: str) -> list[dict]:
    found = []
    for line in (text or "").splitlines():
        parts = [p.strip() for p in line.split(",")]
        if len(parts) >= 3:
            try:
                found.append({"name": parts[0], "total_mb": int(float(parts[1])), "free_mb": int(float(parts[2]))})
            except ValueError:
                continue
    return found


def ram_gb() -> float:
    try:
        if sys.platform == "win32":
            class MS(ctypes.Structure):
                _fields_ = [("dwLength", ctypes.c_ulong), ("dwMemoryLoad", ctypes.c_ulong),
                            ("ullTotalPhys", ctypes.c_ulonglong), ("ullAvailPhys", ctypes.c_ulonglong),
                            ("ullTotalPageFile", ctypes.c_ulonglong), ("ullAvailPageFile", ctypes.c_ulonglong),
                            ("ullTotalVirtual", ctypes.c_ulonglong), ("ullAvailVirtual", ctypes.c_ulonglong),
                            ("ullAvailExtendedVirtual", ctypes.c_ulonglong)]
            ms = MS()
            ms.dwLength = ctypes.sizeof(MS)
            ctypes.windll.kernel32.GlobalMemoryStatusEx(ctypes.byref(ms))
            return ms.ullTotalPhys / GB
        return os.sysconf("SC_PAGE_SIZE") * os.sysconf("SC_PHYS_PAGES") / GB
    except Exception:   # noqa: BLE001
        return 0.0


def plan(gpu_list: list[dict], ram: float, free_gb: float) -> dict:
    """Decide graphics card or processor, and say so in plain words. Pure, so it can be tested."""
    best = max(gpu_list, key=lambda g: g["total_mb"], default=None)
    use_gpu = bool(best and best["total_mb"] >= GPU_MIN_MB)
    mode = "gpu" if use_gpu else "cpu"
    if use_gpu:
        summary = (f"This PC's graphics card is a {best['name']} with {best['total_mb'] / 1024:.0f} GB of graphics "
                   "memory. Voice will run on it: replies start speaking within a few seconds.")
    elif best:
        summary = (f"This PC's graphics card is a {best['name']}, but its {best['total_mb'] / 1024:.0f} GB of graphics memory is too little "
                   "for voice, so voice will run on the processor. It works, but each reply takes longer to start.")
    else:
        summary = ("No NVIDIA graphics card was found, so voice will run on the processor. It works, but each reply "
                   "takes longer to start (often 10-30 seconds), and designing a voice takes a few minutes.")
    problems = []
    if ram and ram < MIN_RAM_GB:
        problems.append(f"This PC has {ram:.0f} GB of memory; voice needs about 8 GB. Text chat still works fine.")
    if free_gb < NEED_GB[mode]:
        problems.append(f"Voice needs about {NEED_GB[mode]} GB of free disk space and this drive has "
                        f"{free_gb:.0f} GB. Free some space, then come back.")
    return {"mode": mode, "backend": "cu124" if use_gpu else "cpu", "gpu": best, "ram_gb": round(ram, 1),
            "free_gb": round(free_gb, 1), "need_gb": NEED_GB[mode], "download_gb": DOWNLOAD_GB[mode], "summary": summary, "problems": problems,
            "ok": not problems}


def hardware() -> dict:
    try:
        free = shutil.disk_usage(root()).free / GB
    except OSError:
        free = 0.0
    return plan(gpus(), ram_gb(), free)


# ---------------------------------------------------------------- the setup job
def _steps(backend: str) -> list[dict]:
    big = backend != "cpu"
    return [
        {"id": "python", "label": "Getting a private copy of Python",
         "why": "The voice engines are Python programs. This copy is only for Lumi-Nite and changes nothing else on "
                "your PC.", "est": 60 * 1024 ** 2},
        {"id": "chatterbox", "label": "Installing the speech engine",
         "why": "Chatterbox speaks the replies. Most of this download is PyTorch, the maths library it runs on"
                + (" (the graphics-card version is large)." if big else "."),
         "est": int((5.2 if big else 1.6) * GB)},
        {"id": "voicedesign", "label": "Installing the voice designer",
         "why": "This turns your description of a voice into a short sample. It shares PyTorch with the speech engine, "
                "so this step is quicker.", "est": int(0.5 * GB)},
        {"id": "model-speech", "label": "Downloading the speech model",
         "why": "The trained model Chatterbox uses to speak.", "est": 0},
        {"id": "model-design", "label": "Downloading the voice design model",
         "why": "The trained model that designs a voice from your description.", "est": 0},
        {"id": "check", "label": "Starting the voice and checking it works",
         "why": "The speech engine is started once to make sure it loads on this PC.", "est": 0},
    ]


def ready() -> bool:
    st = _load_state()
    return bool(st.get("ready")) and venv_python("chatterbox").exists() and venv_python("voicedesign").exists()


def explain(log_tail: str, step_label: str, need_gb: int = 0) -> str:
    """Turn the end of a failed step's output into what the user should do next."""
    t = (log_tail or "").lower()
    if any(k in t for k in ("trampoline failed", "entity not found", "no such file or directory", "no python at",
                            "did not find executable")):
        return ("Some of the voice files are missing or were moved. Press \"Start over\" below -- downloads already "
                "on this PC are reused, so it is much quicker than the first time.")
    if any(k in t for k in ("no space left", "os error 112", "not enough space", "disk full", "errno 28")):
        return (f"The disk is full. Free up about {need_gb or 10} GB, then press Continue -- it carries on from where "
                "it stopped.")
    if any(k in t for k in ("access is denied", "os error 5", "used by another process", "os error 32",
                            "permissionerror")):
        return ("Windows blocked a file, usually because antivirus was scanning it. Wait a minute, then press "
                "Continue.")
    if any(k in t for k in ("error sending request", "dns error", "connection", "timed out", "timeout", "getaddrinfo",
                            "max retries", "tls", "network", "failed to fetch", "failed to download", "interrupted",
                            "name resolution", "unreachable", "reset by peer")):
        return ("The download was interrupted. Check your internet connection, then press Continue -- it carries on "
                "from where it stopped.")
    return (f"\"{step_label}\" did not finish. Press Continue to try again. If it keeps happening, press Copy details "
            "and send them to whoever helps you with Lumi-Nite.")


def _dir_bytes(folder: Path) -> int:
    total = 0
    stack = [str(folder)]
    while stack:
        try:
            with os.scandir(stack.pop()) as it:
                for e in it:
                    try:
                        if e.is_dir(follow_symlinks=False):
                            stack.append(e.path)
                        else:
                            total += e.stat(follow_symlinks=False).st_size
                    except OSError:
                        pass
        except OSError:
            pass
    return total


def _run_step(step: dict, cmd: list, watch: Path | None = None, offline: bool = False) -> bool:
    """Run one command of a step, feeding its output to the log and its progress to the step."""
    global _proc
    job = _job
    _log("$ " + " ".join(str(c) for c in cmd))
    base = _dir_bytes(watch) if watch else 0
    stop = threading.Event()
    if watch:
        def poll():
            while not stop.wait(2.0):
                step["done_bytes"] = max(0, _dir_bytes(watch) - base)
        threading.Thread(target=poll, daemon=True, name="voice-progress").start()
    try:
        p = _popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, encoding="utf-8",
                   errors="replace", env=_env(offline))
    except OSError as e:
        stop.set()
        job["log"].append(f"error: could not start {Path(str(cmd[0])).name}: {e}")
        return False
    with _lock:
        _proc = p
    try:
        for line in p.stdout:
            line = line.rstrip()
            if line.startswith("TOTAL "):
                step["total_bytes"] = int(line[6:] or 0)
            elif line.startswith("BYTES "):
                step["done_bytes"] = int(line[6:] or 0)
            elif line:
                _log(line)
                job["log"].append(line[:300])
                del job["log"][:-60]
        return p.wait() == 0
    finally:
        stop.set()
        with _lock:
            _proc = None


def _do(step: dict, backend: str) -> bool:
    uv = uv_path()
    sid = step["id"]
    if sid == "python":
        return _run_step(step, [uv, "python", "install", PYTHON], watch=root() / "python")
    if sid in PACKAGES:
        vpy = venv_python(sid)
        if not vpy.exists() and not _run_step(step, [uv, "venv", "--python", PYTHON, "--allow-existing",
                                                     vpy.parents[1]]):
            return False
        return _run_step(step, [uv, "pip", "install", "--python", vpy, *PACKAGES[sid], "--torch-backend", backend],
                         watch=root() / "cache")
    if sid == "model-speech":
        return _run_step(step, [venv_python("chatterbox"), _script("model_fetch.py"), "--repo", SPEECH_REPO,
                                "--dest", model_dir("speech"), "--allow", *SPEECH_ALLOW])
    if sid == "model-design":
        return _run_step(step, [venv_python("voicedesign"), _script("model_fetch.py"), "--repo", DESIGN_REPO,
                                "--dest", model_dir("design")])
    if sid == "check":
        try:
            ensure_service(timeout=600)
            return True
        except VoiceError as e:
            _job["log"].append(f"error: {e}")
            step["error"] = str(e)                 # already written for the user: show it as it is
            return False
    return False


def start_setup() -> dict:
    """Start (or continue) the voice setup in the background. Poll status() for progress."""
    global _job
    with _lock:
        if _job.get("state") == "running":
            return _job
        hw = hardware()
        if not uv_path():
            raise VoiceError("This copy of Lumi-Nite is missing its installer tool (uv). Reinstall Lumi-Nite from the "
                             "download page; your companion and memories are kept.")
        if not hw["ok"]:
            raise VoiceError(" ".join(hw["problems"]))
        st = _load_state()
        if st.get("backend") and st["backend"] != hw["backend"]:
            st = {}                                   # the PC changed (card added or removed): install again for it
        st["backend"] = hw["backend"]
        done = set(st.get("done") or [])
        steps = _steps(hw["backend"])
        for s in steps:
            s.update(state="done" if s["id"] in done else "waiting", done_bytes=0, total_bytes=s.pop("est"))
        _job = {"state": "running", "steps": steps, "log": [], "error": "", "mode": hw["mode"], "started": time.time()}
        job = _job
        _save_state(st)

    def work():
        _log(f"--- voice setup started ({hw['mode']}, {hw['backend']})")
        for s in steps:
            if s["state"] == "done":
                continue
            if job.get("cancel"):
                break
            s["state"] = "running"
            job["step"] = s["id"]
            ok = False
            try:
                ok = _do(s, hw["backend"])
            except Exception as e:   # noqa: BLE001
                job["log"].append(f"error: {type(e).__name__}: {e}")
                _log(f"error: {type(e).__name__}: {e}")
            if job.get("cancel"):
                s["state"] = "waiting"
                break
            if not ok:
                s["state"] = "failed"
                job["error"] = s.get("error") or explain("\n".join(job["log"][-25:]), s["label"], hw["need_gb"])
                job["state"] = "failed"
                _log(f"--- failed at {s['id']}: {job['error']}")
                return
            s["state"] = "done"
            st.setdefault("done", []).append(s["id"])
            _save_state(st)
        if job.get("cancel"):
            job["state"] = "paused"
            _log("--- paused")
            return
        st["ready"] = True
        _save_state(st)
        job["state"] = "done"
        job["seconds"] = round(time.time() - job["started"])
        _log(f"--- voice setup finished in {job['seconds']}s")
    threading.Thread(target=work, daemon=True, name="voice-setup").start()
    return job


def pause_setup() -> None:
    with _lock:
        if _job.get("state") != "running":
            return
        _job["cancel"] = True
        _kill_tree(_proc)


def repair() -> dict:
    """Install the engines again from scratch. Downloads already on disk are reused, so this is much quicker than
    the first setup."""
    pause_setup()
    stop_service()
    for _ in range(100):
        if _job.get("state") != "running":
            break
        time.sleep(0.1)
    for name in ("chatterbox", "voicedesign"):
        shutil.rmtree(root() / name, ignore_errors=True)
    _state_path().unlink(missing_ok=True)
    _log("--- repair requested")
    return start_setup()


def remove() -> None:
    """Delete everything voice installed (environments, models, private Python)."""
    pause_setup()
    stop_service()
    for _ in range(50):
        if _job.get("state") != "running":
            break
        time.sleep(0.1)
    for name in ("chatterbox", "voicedesign", "models", "cache", "python"):
        shutil.rmtree(root() / name, ignore_errors=True)
    _state_path().unlink(missing_ok=True)
    _job.clear()
    _job["state"] = "idle"


def status() -> dict:
    st = _load_state()
    job = {k: v for k, v in _job.items() if k != "cancel"}
    return {"ready": ready(), "started": bool(st.get("done")) and not st.get("ready"), "job": job,
            "service": service_status(), "design": design_status(), "log_file": str(log_path()),
            "tool": bool(uv_path())}


# ---------------------------------------------------------------- the speech engine (a process this module owns)
def _free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def _alive() -> bool:
    return bool(_svc and _svc.poll() is None)


def _health() -> dict | None:
    if not _alive():
        return None
    try:
        r = httpx.get(f"http://127.0.0.1:{_svc_port}/health", timeout=6)
        return r.json() if r.status_code == 200 else None
    except (httpx.HTTPError, ValueError):
        return None


def service_status() -> dict:
    if not _alive():
        return {"state": "stopped", "device": ""}
    h = _health() or {}
    if h.get("ready"):
        return {"state": "ready", "device": h.get("device") or ""}
    if h.get("error"):
        return {"state": "failed", "device": "", "error": h["error"]}
    return {"state": "starting", "device": ""}


def start_service() -> None:
    """Start the speech engine if it isn't running. Returns at once; the model loads in the background."""
    global _svc, _svc_port, _svc_device
    with _lock:
        if _alive():
            return
        if not venv_python("chatterbox").exists():
            raise VoiceError("Voice isn't set up yet. Open Settings -> Voice and press \"Set up voice\".")
        backend = _load_state().get("backend") or "cpu"
        free = max((g["free_mb"] for g in gpus()), default=0) if backend != "cpu" else 0
        _svc_device = "cuda" if free >= SPEECH_FREE_MB else "cpu"
        _svc_port = _free_port()
        log = open(root() / "chatterbox.log", "a", encoding="utf-8")
        log.write(time.strftime("\n--- %Y-%m-%d %H:%M:%S starting on ") + _svc_device + "\n")
        log.flush()
        _svc = _popen([venv_python("chatterbox"), _script("chatterbox_server.py"), "--port", _svc_port, "--device",
                       _svc_device, "--parent-pid", os.getpid(), "--model-dir", model_dir("speech")], stdout=log, stderr=subprocess.STDOUT,
                      env=_env(offline=True))


def stop_service() -> None:
    global _svc
    with _lock:
        _kill_tree(_svc)
        _svc = None


def _log_tail(name: str, n: int = 6) -> str:
    try:
        lines = (root() / name).read_text(encoding="utf-8", errors="replace").splitlines()
        return " | ".join(x.strip()[:160] for x in lines[-n:] if x.strip())
    except OSError:
        return ""


def ensure_service(timeout: float = 300) -> str:
    """The speech engine's address, once it is ready to speak. Starts it, or restarts it once if it died."""
    deadline = time.time() + timeout
    restarts = 0
    start_service()
    while time.time() < deadline:
        if not _alive():
            if restarts >= 1:
                raise VoiceError("The voice engine keeps stopping as it starts. Close other programs that use a lot "
                                 "of memory and try again; if it still fails, open Settings -> Voice and press "
                                 f"\"Repair voice\". (Details: {_log_tail('chatterbox.log') or 'none'})")
            restarts += 1
            stop_service()
            start_service()
        h = _health() or {}
        if h.get("ready"):
            return f"http://127.0.0.1:{_svc_port}"
        if h.get("error"):
            stop_service()
            raise VoiceError("The voice engine could not load its model. Open Settings -> Voice and press "
                             f"\"Repair voice\". (Details: {h['error']})")
        time.sleep(0.5)
    raise VoiceError("The voice engine is taking too long to start. Give it another minute and try again.")


def warm_up() -> None:
    """At launch: get the speech engine loading in the background, quietly, if voice is set up and in use."""
    def go():
        try:
            if ready():
                start_service()
        except (VoiceError, OSError) as e:
            _log(f"warm-up: {e}")
    threading.Thread(target=go, daemon=True, name="voice-warmup").start()


# ---------------------------------------------------------------- designing a voice
def design_status() -> dict | None:
    return _design


def design_voice(prompt: str, sample_text: str, out: Path) -> dict:
    """Render one sample clip in the voice the prompt describes (background job; poll design_status())."""
    global _design
    if not ready():
        raise VoiceError("Voice isn't set up yet. Press \"Set up voice\" first.")
    with _lock:
        if (_design or {}).get("state") == "running":
            raise VoiceError("A voice is already being designed -- it will be ready in a moment.")
        job = {"state": "running", "stage": "Getting ready", "log": [], "error": "", "started": time.time()}
        _design = job
    out.unlink(missing_ok=True)
    stop_service()                     # the designer gets the graphics memory; speech restarts when next needed
    backend = _load_state().get("backend") or "cpu"
    free = max((g["free_mb"] for g in gpus()), default=0) if backend != "cpu" else 0
    device = "cuda" if free >= DESIGN_FREE_MB else "cpu"
    job["device"] = device
    # arguments go to the process directly (no shell), so the description can't become a command
    cmd = [venv_python("voicedesign"), _script("voice_design.py"), "--instruct", prompt, "--text", sample_text,
           "--out", out, "--device", device, "--model-dir", model_dir("design")]

    def work():
        ok = False
        try:
            _log("$ voice_design.py --device " + device)
            p = _popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, encoding="utf-8",
                       errors="replace", env=_env(offline=True))
            for line in p.stdout:
                line = line.rstrip()
                if line.startswith("STAGE "):
                    job["stage"] = line[6:]
                elif line:
                    _log(line)
                    job["log"].append(line[:300])
                    del job["log"][:-40]
            ok = p.wait() == 0 and out.exists()
        except Exception as e:   # noqa: BLE001
            job["log"].append(f"error: {e}")
        job["seconds"] = round(time.time() - job["started"])
        if not ok:
            tail = "\n".join(job["log"][-12:]).lower()
            if "memory" in tail:
                job["error"] = ("This PC ran out of memory while designing the voice. Close other programs (games, "
                                "browsers with many tabs) and press Design again.")
            else:
                job["error"] = ("The voice could not be designed this time. Press Design to try again; if it keeps "
                                "failing, press \"Repair voice\" below.")
        job["state"] = "done" if ok else "failed"
        warm_up()
    threading.Thread(target=work, daemon=True, name="design-voice").start()
    return job


def shutdown() -> None:
    pause_setup()
    stop_service()
