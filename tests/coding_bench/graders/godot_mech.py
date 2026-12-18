"""Grader for godot_mech: runs godot_mech.gd headless in the workspace, adds a check for script errors.
Prints one JSON line: {"passed", "total", "checks"}."""
import json
import re
import subprocess
import sys
from pathlib import Path

GODOT = r"C:\Godot\Godot_v4.8-stable_win64_console.exe"
HERE = Path(__file__).resolve().parent


def main():
    ws = Path(sys.argv[1])
    checks = []
    # import first, so the run below doesn't count first-import noise
    subprocess.run([GODOT, "--headless", "--path", str(ws), "--import"], capture_output=True, timeout=300)
    r = subprocess.run([GODOT, "--headless", "--path", str(ws), "--fixed-fps", "60", "--script", str(HERE / "godot_mech.gd")],
                       capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=300)
    out = r.stdout + r.stderr
    m = re.search(r"^GRADE_JSON (.*)$", out, re.M)
    if m:
        checks = json.loads(m.group(1))
    else:
        checks = [{"name": "grader ran", "ok": False, "detail": out[-800:]}]
    errs = [l for l in out.splitlines() if re.search(r"SCRIPT ERROR|Parse Error|Failed to load script|ERROR: .*\.gd", l)]
    checks.append({"name": "runs without script errors", "ok": not errs, "detail": "\n".join(errs[:6])})
    print(json.dumps({"passed": sum(1 for c in checks if c["ok"]), "total": len(checks), "checks": checks}))


if __name__ == "__main__":
    main()
