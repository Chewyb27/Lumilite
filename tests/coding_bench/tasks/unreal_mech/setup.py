"""Sets up the unreal_mech workspace (a copy of QuadJumper): MCP and QuickTools plugins, build, editor open on a
test arena (floor, a wall 15 m ahead of the PlayerStart in +X, light). Leaves the editor running for the agent;
teardown.py closes it.

    python setup.py <ws>
"""
import json
import shutil
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from unreal_mcp import wait_for_editor  # noqa: E402

ENGINE = Path(r"C:\Program Files\Epic Games\UE_5.9\Engine")
QUICKTOOLS = Path(r"C:\git\PROD226-Quad-Jumper-AI\Plugins\QuickTools")
MAP = "/Game/Maps/MechArena"

ARENA = f'''
import unreal
les = unreal.get_editor_subsystem(unreal.LevelEditorSubsystem)
les.new_level("{MAP}")
eas = unreal.get_editor_subsystem(unreal.EditorActorSubsystem)
cube = unreal.load_asset("/Engine/BasicShapes/Cube.Cube")
def box(label, loc, scale):
    a = eas.spawn_actor_from_object(cube, unreal.Vector(*loc))
    a.set_actor_scale3d(unreal.Vector(*scale))
    a.set_actor_label(label)
    return a
box("Floor", (0, 0, -50), (60, 60, 1))
box("Wall", (1550, 0, 500), (1, 30, 10))
ps = eas.spawn_actor_from_class(unreal.PlayerStart, unreal.Vector(0, 0, 120))
ps.set_actor_label("PlayerStart")
sun = eas.spawn_actor_from_class(unreal.DirectionalLight, unreal.Vector(0, 0, 800), unreal.Rotator(0, -50, 30))
sun.set_actor_label("Sun")
eas.spawn_actor_from_class(unreal.SkyLight, unreal.Vector(0, 0, 600)).set_actor_label("SkyLight")
eas.spawn_actor_from_class(unreal.SkyAtmosphere, unreal.Vector(0, 0, 0)).set_actor_label("Sky")
les.save_current_level()
"ok"
'''


def main():
    ws = Path(sys.argv[1])
    up = ws / "QuadJumper.uproject"
    p = json.loads(up.read_text(encoding="utf-8"))
    have = {x["Name"] for x in p.get("Plugins", [])}
    for name in ["PythonScriptPlugin", "EditorScriptingUtilities", "EnhancedInput", "ModelContextProtocol", "AllToolsets", "QuickTools"]:
        if name not in have:
            p.setdefault("Plugins", []).append({"Name": name, "Enabled": True})
    up.write_text(json.dumps(p, indent="\t"), encoding="utf-8")
    dst = ws / "Plugins" / "QuickTools"
    shutil.copytree(QUICKTOOLS, dst, ignore=shutil.ignore_patterns("__pycache__", "Intermediate", "Binaries"))
    ini = ws / "Saved" / "Config" / "WindowsEditor" / "EditorPerProjectUserSettings.ini"
    ini.parent.mkdir(parents=True, exist_ok=True)
    ini.write_text("[/Script/ModelContextProtocolEngine.ModelContextProtocolSettings]\nbAutoStartServer=True\n", encoding="utf-8")
    # build the editor target (the project has C++)
    r = subprocess.run(["cmd", "/c", str(ENGINE / "Build" / "BatchFiles" / "Build.bat"), "QuadJumperEditor", "Win64", "Development",
                        f"-Project={up}", "-WaitMutex"], capture_output=True, text=True, timeout=1800)
    if r.returncode != 0:
        raise SystemExit("build failed:\n" + (r.stdout + r.stderr)[-1500:])
    # open the editor, detached so it outlives this script
    flags = getattr(subprocess, "DETACHED_PROCESS", 0) | getattr(subprocess, "CREATE_NEW_PROCESS_GROUP", 0)
    editor = subprocess.Popen([str(ENGINE / "Binaries" / "Win64" / "UnrealEditor.exe"), str(up), "-NoSplash"], creationflags=flags,
                              stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, close_fds=True)
    (ws.parent / f"{ws.name}.editor_pid").write_text(str(editor.pid))  # outside the workspace, for teardown.py
    ed = wait_for_editor()
    time.sleep(10)  # let the editor finish opening its first level
    print(ed.python(ARENA))
    # play and open it by default from now on
    eng = ws / "Config" / "DefaultEngine.ini"
    text = eng.read_text(encoding="utf-8") if eng.is_file() else ""
    text += f"\n[/Script/EngineSettings.GameMapsSettings]\nEditorStartupMap={MAP}.MechArena\nGameDefaultMap={MAP}.MechArena\n"
    eng.write_text(text, encoding="utf-8")


if __name__ == "__main__":
    main()
