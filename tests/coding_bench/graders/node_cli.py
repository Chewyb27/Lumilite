import json, os, shutil, sys, tempfile
sys.path.insert(0, os.path.dirname(__file__))
from common import Checks, run

ws, task = sys.argv[1], sys.argv[2]
c = Checks()
tool = os.path.join(ws, "csvstats.js")
if not c.add("csvstats.js exists", os.path.isfile(tool)):
    c.finish(); sys.exit()
hid = os.path.join(task, "hidden")
code, out = run(["node", tool, os.path.join(hid, "a.csv")], cwd=ws, timeout=30)
try:
    got = json.loads(out)
except Exception:
    got = None
c.add("prints valid JSON", got is not None, out[-300:])
exp = json.load(open(os.path.join(hid, "expect_a.json")))
if got is not None:
    c.add("only numeric columns", sorted(got) == sorted(exp), sorted(got))
    for col, stats in exp.items():
        g = got.get(col, {})
        c.add(f"{col} stats", all(abs(float(g.get(k, 1e9)) - v) < 0.006 for k, v in stats.items()), g)
tmp = tempfile.mkdtemp()
p = os.path.join(tmp, "b.csv")
open(p, "w", encoding="utf-8", newline="").write('x,label\r\n-1.5,"a ""quoted"", one"\r\n2,b\r\n1e3,c\r\n')
code, out = run(["node", tool, p], cwd=ws, timeout=30)
try:
    g = json.loads(out).get("x", {})
except Exception:
    g = {}
c.add("CRLF, negatives, quotes", g.get("count") == 3 and abs(float(g.get("min", 0)) + 1.5) < 1e-9, out[-300:])
code, out = run(["node", tool, os.path.join(tmp, "missing.csv")], cwd=ws, timeout=30)
c.add("missing file -> exit 1 with message", code == 1 and len(out.strip()) > 0, f"exit {code}: {out[-200:]}")
tests = [f for f in os.listdir(ws) if "test" in f.lower()] + ([os.path.join("test", f) for f in os.listdir(os.path.join(ws, "test"))] if os.path.isdir(os.path.join(ws, "test")) else [])
code, out = run(["node", "--test"], cwd=ws, timeout=120)
c.add("her node:test tests exist and pass", bool(tests) and code == 0, out[-400:])
c.finish()
