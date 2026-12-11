import os, sys
sys.path.insert(0, os.path.dirname(__file__))
from common import Checks, run, pytest_counts

ws, task = sys.argv[1], sys.argv[2]
c = Checks()
code, out = run([sys.executable, "-m", "pytest", "-q", "-p", "no:cacheprovider", "tests"], cwd=ws)
p, f = pytest_counts(out)
c.add("her tests pass", code == 0 and f == 0, out[-400:])
env = dict(os.environ, BENCH_WS=ws)
hidden = os.path.join(task, "hidden")
code, out = run([sys.executable, "-m", "pytest", "-q", "-p", "no:cacheprovider", "-rA", hidden], cwd=hidden, env=env)
for line in out.splitlines():
    if line.startswith(("PASSED", "FAILED", "ERROR")):
        c.add("hidden " + line.split("::")[-1].split(" ")[0], line.startswith("PASSED"), line)
if len(c.items) == 1:
    c.add("hidden tests ran", False, out[-400:])
c.finish()
