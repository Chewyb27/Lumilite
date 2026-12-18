"""Grader for unity_mech: copies the BenchGrader PlayMode test into the workspace, runs it in batch mode and reads
Temp/bench_grade.json. Prints one JSON line: {"passed", "total", "checks"}."""
import json
import os
import re
import shutil
import subprocess
import sys
from pathlib import Path

UNITY = r"D:\Unity\Editors\6000.3.30f1\Editor\Unity.exe"
HERE = Path(__file__).resolve().parent
NAMES = ["the scene has a GameObject named Mech", "mech has a Rigidbody or CharacterController", "four or more legs (children named *Leg*)",
         "built from several visible parts", "a camera follows the mech", "walks forward when W is held", "legs move while walking",
         "climbs the wall (rises 4 m or more)", "doesn't fall through the floor", "no errors or exceptions while playing"]


def wait_for_project(ws):
    """A Unity the agent's tool kept open may still be closing: wait for it to let go of the project, then end any
    Unity still holding this workspace (only ever the bench's own)."""
    import time
    lock = ws / "Temp" / "UnityLockfile"
    for _ in range(60):
        try:
            if not lock.exists():
                return
            with open(lock, "a"):
                return
        except OSError:
            time.sleep(1)
    subprocess.run(["powershell", "-NoProfile", "-Command",
                    "Get-CimInstance Win32_Process -Filter \"Name='Unity.exe'\" | Where-Object { $_.CommandLine -like '*" + str(ws).replace("/", "\\") + "*' } | "
                    "ForEach-Object { Stop-Process -Id $_.ProcessId -Force }"], capture_output=True)
    time.sleep(3)


def main():
    ws = Path(sys.argv[1])
    wait_for_project(ws)
    dst = ws / "Assets" / "BenchGrader"
    shutil.rmtree(dst, ignore_errors=True)
    shutil.copytree(HERE / "unity_mech" / "BenchGrader", dst)
    res = ws.parent / f"{ws.name}.grade.json"  # outside the project: Unity deletes its Temp/ on exit
    res.unlink(missing_ok=True)
    log = ws.parent / f"{ws.name}.grade.log"
    subprocess.run([UNITY, "-batchmode", "-projectPath", str(ws), "-runTests", "-testPlatform", "PlayMode",
                    "-testResults", str(ws.parent / f"{ws.name}.results.xml"), "-logFile", str(log)], timeout=1200,
                   env=dict(os.environ, BENCH_GRADE_OUT=str(res)))
    text = log.read_text(encoding="utf-8", errors="replace") if log.is_file() else ""
    compile_errors = sorted(set(re.findall(r"Assets[\\/](?!BenchGrader)[^\n]*error CS\d+[^\n]*", text)))
    got = {c["name"]: c for c in json.loads(res.read_text(encoding="utf-8"))} if res.is_file() else {}
    checks = [{"name": "the project compiles", "ok": not compile_errors, "detail": "\n".join(compile_errors[:5])}]
    checks += [got.get(n) or {"name": n, "ok": False, "detail": "not reached" if not compile_errors else "didn't compile"} for n in NAMES]
    shutil.rmtree(dst, ignore_errors=True)
    Path(str(dst) + ".meta").unlink(missing_ok=True)
    print(json.dumps({"passed": sum(1 for c in checks if c["ok"]), "total": len(checks), "checks": checks}))


if __name__ == "__main__":
    main()
