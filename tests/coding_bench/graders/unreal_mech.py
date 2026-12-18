"""Grader for unreal_mech, through the editor the task left open (its MCP server).

Plays /Game/Maps/MechArena, holds W in steps while an editor tick callback records the player pawn every frame,
then checks what it did. Prints one JSON line: {"passed", "total", "checks"}.
"""
import json
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from unreal_mcp import Editor  # noqa: E402

NAMES = ["the level plays with a pawn of the agent's own", "four or more legs (components named *Leg*)",
         "built from several visible parts", "a camera follows the mech", "walks forward when W is held",
         "legs move while walking", "climbs the wall (rises 4 m or more)", "doesn't fall through the floor",
         "no errors in the log while playing"]

START = r'''
import unreal, builtins
les = unreal.get_editor_subsystem(unreal.LevelEditorSubsystem)
ues = unreal.get_editor_subsystem(unreal.UnrealEditorSubsystem)
if ues.get_game_world():
    les.editor_request_end_play()
"stopped"
'''

RECORD = r'''
import unreal, builtins, json
ues = unreal.get_editor_subsystem(unreal.UnrealEditorSubsystem)
w = ues.get_game_world()
pawn = unreal.GameplayStatics.get_player_pawn(w, 0) if w else None
info = {"pawn": None}
if pawn:
    comps = pawn.get_components_by_class(unreal.SceneComponent)
    def name(c): return str(c.get_name())
    legs = [c for c in comps if "leg" in name(c).lower() and not (c.get_attach_parent() and "leg" in name(c.get_attach_parent()).lower())]
    leg_parts = [c for c in comps if any(c == l or c.is_attached_to(l) for l in legs)]
    vis = [c for c in comps if isinstance(c, (unreal.StaticMeshComponent, unreal.SkeletalMeshComponent))]
    info = {"pawn": pawn.get_class().get_name(), "path": pawn.get_class().get_path_name(),
            "legs": [name(l) for l in legs], "visible": len(vis),
            "camera": len([c for c in comps if isinstance(c, unreal.CameraComponent)])}
    builtins._bench_rec = {"pos": [], "legs": []}
    def tick(dt):
        try:
            if not pawn or not unreal.SystemLibrary.is_valid(pawn):
                return
            l = pawn.get_actor_location()
            builtins._bench_rec["pos"].append([l.x, l.y, l.z])
            inv = pawn.get_actor_transform()
            builtins._bench_rec["legs"].append([[round(v, 2) for v in (lambda t: [t.translation.x, t.translation.y, t.translation.z, t.rotation.x, t.rotation.y, t.rotation.z])(c.get_relative_transform())] for c in leg_parts])
        except Exception:
            pass
    if getattr(builtins, "_bench_tick", None):
        unreal.unregister_slate_post_tick_callback(builtins._bench_tick)
    builtins._bench_tick = unreal.register_slate_post_tick_callback(tick)
json.dumps(info)
'''

RESULT = r'''
import unreal, builtins, json
if getattr(builtins, "_bench_tick", None):
    unreal.unregister_slate_post_tick_callback(builtins._bench_tick)
    builtins._bench_tick = None
r = getattr(builtins, "_bench_rec", {"pos": [], "legs": []})
legs = r["legs"]
moved = any(len(a) == len(b) and any(abs(x - y) > 1.0 for pa, pb in zip(a, b) for x, y in zip(pa, pb)) for a, b in zip(legs, legs[5:]))
json.dumps({"pos": r["pos"][::3], "legs_moved": moved, "frames": len(legs)})
'''


def main():
    checks = {}

    def check(name, ok, detail=""):
        checks[name] = {"name": name, "ok": bool(ok), "detail": str(detail)[:400]}

    try:
        ed = Editor()
        ed.python(START)
        time.sleep(2)
        first = ed.call("quick_engine.QuickEngine", "play", {"inputs": "", "seconds": 1.5, "look": False})
        info = json.loads(ed.python(RECORD))
        own = info["pawn"] and info["pawn"] not in ("DefaultPawn", "SpectatorPawn") and "/Script/Engine" not in info.get("path", "")
        check(NAMES[0], own, info.get("pawn") or first[-300:])
        if own:  # the engine's DefaultPawn flies with W: its moves say nothing about the agent's work
            check(NAMES[1], len(info["legs"]) >= 4, f"{len(info['legs'])}: {info['legs']}")
            check(NAMES[2], info["visible"] >= 5, info["visible"])
            check(NAMES[3], info["camera"] >= 1, info["camera"])
            reports = []
            for _ in range(7):
                reports.append(ed.call("quick_engine.QuickEngine", "play", {"inputs": "W for 2", "seconds": 0.1, "look": False}))
            res = json.loads(ed.python(RESULT))
            pos = res["pos"]
            if len(pos) > 2:
                x0, y0, z0 = pos[0]
                early = [p for p in pos[: max(3, len(pos) // 7)]]
                toward = max(p[0] - x0 for p in early)  # the wall is at +X
                up = max(p[2] for p in pos) - z0
                check(NAMES[4], toward > 150 or up > 100, f"{toward:.0f} cm toward the wall in the first 2 s")
                check(NAMES[5], res["legs_moved"], f"{res['frames']} frames recorded")
                check(NAMES[6], up >= 400, f"highest {up:.0f} cm above start")
                check(NAMES[7], min(p[2] for p in pos) > -200, f"lowest z {min(p[2] for p in pos):.0f}")
            else:
                check(NAMES[4], False, "no frames recorded while playing")
            log_lines = [l for r in [first] + reports for l in r.splitlines() if "Error" in l and "No warnings or errors" not in l]
            check(NAMES[8], not log_lines, "\n".join(log_lines[:5]))
        ed.call("quick_engine.QuickEngine", "stop_play", {})
    except Exception as e:
        check("grader reached the editor", False, e)
    out = [checks.get(n) or {"name": n, "ok": False, "detail": "not reached"} for n in NAMES]
    out += [c for n, c in checks.items() if n not in NAMES]
    print(json.dumps({"passed": sum(1 for c in out if c["ok"]), "total": len(out), "checks": out}))


if __name__ == "__main__":
    main()
