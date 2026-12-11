"""Shared bits for the graders. Each grader prints one JSON line last: {"passed": n, "total": m, "checks": [...]}."""
import json
import os
import subprocess
import sys


class Checks:
    def __init__(self):
        self.items = []

    def add(self, name, ok, detail=""):
        self.items.append({"name": name, "ok": bool(ok), "detail": str(detail)[:600]})
        return ok

    def finish(self):
        passed = sum(1 for c in self.items if c["ok"])
        print(json.dumps({"passed": passed, "total": len(self.items), "checks": self.items}))


def run(cmd, cwd=None, timeout=300, env=None):
    try:
        r = subprocess.run(cmd, cwd=cwd, capture_output=True, text=True, timeout=timeout, env=env, encoding="utf-8", errors="replace")
        return r.returncode, (r.stdout or "") + (r.stderr or "")
    except subprocess.TimeoutExpired as e:
        return -9, f"timed out after {timeout}s"
    except FileNotFoundError as e:
        return -2, str(e)


def unchanged_from_fixture(ws, task, rel):
    """True when the workspace file is byte-identical to the task's fixture copy."""
    a = os.path.join(ws, rel)
    b = os.path.join(task, "fixture", rel)
    try:
        return open(a, "rb").read().replace(b"\r\n", b"\n") == open(b, "rb").read().replace(b"\r\n", b"\n")
    except OSError:
        return False


def pytest_counts(out):
    """(passed, failed) from pytest's summary line."""
    import re
    p = sum(int(n) for n in re.findall(r"(\d+) passed", out))
    f = sum(int(n) for n in re.findall(r"(\d+) (?:failed|error)", out))
    return p, f
