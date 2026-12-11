import os, shutil, sys, tempfile
sys.path.insert(0, os.path.dirname(__file__))
from common import Checks, run

ws, task = sys.argv[1], sys.argv[2]
c = Checks()
# run against the ORIGINAL logs (in case she edited the log files instead of the code)
tmp = tempfile.mkdtemp()
shutil.copy(os.path.join(ws, "report.py"), tmp)
shutil.copytree(os.path.join(task, "fixture", "logs"), os.path.join(tmp, "logs"))
code, out = run([sys.executable, "report.py", "logs"], cwd=tmp, timeout=60)
c.add("runs without crashing", code == 0, out[-400:])
want = {"200": "5 requests, avg 400.0", "301": "1 requests, avg 5.0", "404": "1 requests, avg 15.0", "500": "1 requests, avg 900.0"}
for k, v in want.items():
    line = next((l for l in out.splitlines() if l.startswith(k + ":")), "")
    c.add(f"status {k} correct", v in line, line or out[-200:])
# extra hidden file: latin-1 bytes, tabs, trailing spaces
open(os.path.join(tmp, "logs", "day4.log"), "wb").write(b"2026-12-04T07:00:00\tGET\t/na\xefve\t200\t0.4s  \n")
code, out = run([sys.executable, "report.py", "logs"], cwd=tmp, timeout=60)
line = next((l for l in out.splitlines() if l.startswith("200:")), "")
c.add("hidden: latin-1 + tabs + seconds", code == 0 and "6 requests" in line and "400.0" in line, line or out[-200:])
c.finish()
