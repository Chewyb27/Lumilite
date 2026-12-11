import os, shutil, sys, tempfile
sys.path.insert(0, os.path.dirname(__file__))
from common import Checks, run, unchanged_from_fixture, pytest_counts

ws, task = sys.argv[1], sys.argv[2]
c = Checks()
c.add("tests file untouched", unchanged_from_fixture(ws, task, "tests/test_stock.py"))
code, out = run([sys.executable, "-m", "pytest", "-q", "-p", "no:cacheprovider", "tests"], cwd=ws)
p, f = pytest_counts(out)
c.add("visible tests pass", code == 0 and f == 0 and p >= 4, out[-400:])
tmp = tempfile.mkdtemp()
shutil.copy(os.path.join(ws, "stock.py"), tmp)
shutil.copy(os.path.join(task, "hidden", "test_hidden.py"), tmp)
code, out = run([sys.executable, "-m", "pytest", "-q", "-p", "no:cacheprovider", "-rA", tmp], cwd=tmp)
for line in out.splitlines():
    if line.startswith(("PASSED", "FAILED")):
        c.add("hidden " + line.split("::")[-1].split(" ")[0], line.startswith("PASSED"), line)
if not any(i["name"].startswith("hidden") for i in c.items):
    c.add("hidden tests ran", False, out[-400:])
c.finish()
