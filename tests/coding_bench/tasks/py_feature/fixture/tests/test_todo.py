import json
import os
import subprocess
import sys

HERE = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


def run(tmp_path, *args):
    env = dict(os.environ, TODO_FILE=str(tmp_path / "t.json"))
    r = subprocess.run([sys.executable, os.path.join(HERE, "todo.py"), *args], capture_output=True, text=True, env=env)
    return r.returncode, r.stdout


def test_add_and_list(tmp_path):
    run(tmp_path, "add", "buy milk")
    code, out = run(tmp_path, "list")
    assert code == 0 and "buy milk" in out


def test_done_hides_item(tmp_path):
    run(tmp_path, "add", "a")
    run(tmp_path, "add", "b")
    run(tmp_path, "done", "1")
    _, out = run(tmp_path, "list")
    assert "b" in out and " a" not in out
