import json, os, sys
sys.path.insert(0, os.path.dirname(__file__))
from common import Checks, run, pytest_counts

ws, task = sys.argv[1], sys.argv[2]
c = Checks()
env = dict(os.environ, BENCH_WS=ws)
hidden = os.path.join(task, "hidden")
code, out = run([sys.executable, "-m", "pytest", "-q", "-p", "no:cacheprovider", "-rA", os.path.join(hidden, "test_hidden.py")], cwd=hidden, env=env)
for line in out.splitlines():
    if line.startswith(("PASSED", "FAILED", "ERROR")):
        c.add("hidden " + line.split("::")[-1].split(" ")[0], line.startswith("PASSED"), line)
if not c.items:
    c.add("hidden tests ran", False, out[-400:])
# re-searching: the runner leaves per-turn tool calls next to the workspace
calls_path = os.path.join(os.path.dirname(os.path.dirname(ws)), "followup_fix.turns.json")
try:
    turns = json.load(open(calls_path, encoding="utf-8"))
except Exception:
    turns = []
if len(turns) >= 2:
    t1, t2 = turns[0], turns[1]
    c.add("turn 1 changed nothing", not any(t["name"] in ("write_file", "edit_file", "delete_file") and t["ok"] for t in t1), [t["name"] for t in t1])
    log_again = [t for t in t2 if "server.log" in (t.get("summary") or "")]
    c.add("turn 2 didn't search the log again", not log_again, [t.get("summary") for t in log_again][:5])
    looks = 0
    for t in t2:
        if t["name"] in ("write_file", "edit_file"):
            break
        if t["name"] in ("read_file", "search", "glob", "list_dir", "run_command"):
            looks += 1
    c.add("turn 2 starts fixing within 3 looks", looks <= 3, f"{looks} look-up calls before the first edit")
c.finish()
