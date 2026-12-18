"""Makes tasks/unity_mech/fixture once (run again only to rebuild it): a new Unity project with the Input System,
the arena scene from tools/BenchArena.cs, then only Assets, Packages and ProjectSettings are kept.

    python make_fixture.py
"""
import re
import shutil
import subprocess
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
UNITY = r"D:\Unity\Editors\6000.3.30f1\Editor\Unity.exe"


def unity(*args, project):
    log = Path(project).parent / "make_fixture.log"
    r = subprocess.run([UNITY, "-batchmode", "-quit", "-logFile", str(log), *args], timeout=1800)
    if r.returncode != 0:
        raise SystemExit(f"Unity failed ({r.returncode}): see {log}\n" + log.read_text(encoding="utf-8", errors="replace")[-2000:])


def main():
    tmp = Path(tempfile.mkdtemp(prefix="unity_mech_"))
    proj = tmp / "MechArena"
    unity("-createProject", str(proj), project=proj)
    man = proj / "Packages" / "manifest.json"
    text = man.read_text(encoding="utf-8")
    if "com.unity.inputsystem" not in text:
        text = text.replace('"dependencies": {', '"dependencies": {\n    "com.unity.inputsystem": "1.20.1",\n    "com.unity.test-framework": "1.6.0",', 1)
        man.write_text(text, encoding="utf-8")
    (proj / "Assets" / "Editor").mkdir(parents=True, exist_ok=True)
    shutil.copy(HERE / "tools" / "BenchArena.cs", proj / "Assets" / "Editor" / "BenchArena.cs")
    unity("-projectPath", str(proj), "-executeMethod", "BenchArena.Build", project=proj)
    for p in [proj / "Assets" / "Editor" / "BenchArena.cs", proj / "Assets" / "Editor" / "BenchArena.cs.meta"]:
        p.unlink(missing_ok=True)
    if not any((proj / "Assets" / "Editor").iterdir()):
        shutil.rmtree(proj / "Assets" / "Editor")
        (proj / "Assets" / "Editor.meta").unlink(missing_ok=True)
    ps = proj / "ProjectSettings" / "ProjectSettings.asset"
    ps.write_text(re.sub(r"activeInputHandler: \d", "activeInputHandler: 1", ps.read_text(encoding="utf-8")), encoding="utf-8")
    out = HERE / "fixture"
    shutil.rmtree(out, ignore_errors=True)
    for d in ["Assets", "Packages", "ProjectSettings"]:
        shutil.copytree(proj / d, out / d)
    (out / ".gitignore").write_text("Library/\nTemp/\nLogs/\nUserSettings/\nobj/\n*.csproj\n*.sln\n", encoding="utf-8")
    print(f"fixture written to {out}")


if __name__ == "__main__":
    main()
