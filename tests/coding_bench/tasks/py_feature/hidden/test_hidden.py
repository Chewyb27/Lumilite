import datetime as dt
import json
import os
import re
import subprocess
import sys

WS = os.environ["BENCH_WS"]


def run(tmp_path, *args):
    env = dict(os.environ, TODO_FILE=str(tmp_path / "t.json"))
    r = subprocess.run([sys.executable, os.path.join(WS, "todo.py"), *args], capture_output=True, text=True, env=env, timeout=30)
    return r.returncode, r.stdout + r.stderr


def order(out, *words):
    idx = [out.find(w) for w in words]
    assert all(i >= 0 for i in idx), out
    return idx == sorted(idx)


def test_add_with_due_and_sorted(tmp_path):
    run(tmp_path, "add", "zeta later", "--due", "2030-05-01")
    run(tmp_path, "add", "alpha nodue")
    run(tmp_path, "add", "beta soon", "--due", "2030-01-02")
    code, out = run(tmp_path, "list")
    assert code == 0
    assert order(out, "beta soon", "zeta later", "alpha nodue"), out
    assert "2030-01-02" in out and "2030-05-01" in out


def test_overdue_filter(tmp_path):
    past = (dt.date.today() - dt.timedelta(days=3)).isoformat()
    fut = (dt.date.today() + dt.timedelta(days=3)).isoformat()
    run(tmp_path, "add", "old thing", "--due", past)
    run(tmp_path, "add", "new thing", "--due", fut)
    run(tmp_path, "add", "no date")
    code, out = run(tmp_path, "list", "--overdue")
    assert code == 0
    assert "old thing" in out and "new thing" not in out and "no date" not in out


def test_overdue_excludes_done(tmp_path):
    past = (dt.date.today() - dt.timedelta(days=3)).isoformat()
    run(tmp_path, "add", "old thing", "--due", past)
    run(tmp_path, "done", "1")
    _, out = run(tmp_path, "list", "--overdue")
    assert "old thing" not in out


def test_bad_date_rejected(tmp_path):
    code, out = run(tmp_path, "add", "x", "--due", "2030-13-45")
    assert code != 0
    _, out2 = run(tmp_path, "list")
    assert "x" not in out2.replace("Nothing", "")


def test_old_file_still_loads(tmp_path):
    (tmp_path / "t.json").write_text(json.dumps([{"text": "legacy item", "done": False}]), encoding="utf-8")
    code, out = run(tmp_path, "list")
    assert code == 0 and "legacy item" in out
    code, out = run(tmp_path, "list", "--overdue")
    assert code == 0 and "legacy item" not in out


def test_done_numbers_stay_stable(tmp_path):
    # numbers shown must be usable with `done` even when the list is sorted by due date
    run(tmp_path, "add", "later", "--due", "2030-05-01")
    run(tmp_path, "add", "sooner", "--due", "2030-01-01")
    _, out = run(tmp_path, "list")
    m = re.search(r"(\d+)\.\s*\[ \]\s*sooner", out)
    assert m, out
    run(tmp_path, "done", m.group(1))
    _, out = run(tmp_path, "list")
    assert "sooner" not in out and "later" in out


def test_tests_were_added():
    found = False
    for root, _, files in os.walk(os.path.join(WS, "tests")):
        for f in files:
            if f.endswith(".py") and "due" in open(os.path.join(root, f), encoding="utf-8").read():
                found = True
    assert found, "no test mentions due dates"
