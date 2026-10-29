"""The tools stay inside the workspace."""

import pytest

from luminite import settings, tools
from luminite.approvals import ApprovalManager


@pytest.fixture
def ctx(tmp_path):
    ws = tmp_path / "ws"
    ws.mkdir()
    (ws / "a.py").write_text("x = 1\ny = 2\n", encoding="utf-8")
    (tmp_path / "secret.txt").write_text("nope", encoding="utf-8")
    settings.update({"approvals": {"write_file": "allow", "edit_file": "allow", "delete_file": "allow"}})
    return {"workspace": str(ws), "settings": settings.load()}


M = ApprovalManager()


@pytest.mark.parametrize("path", ["../secret.txt", "..\\secret.txt", "sub/../../secret.txt", "C:/Windows/win.ini", "/etc/passwd"])
def test_paths_cannot_escape(ctx, path):
    ok, text = tools.call("read_file", {"path": path}, ctx, manager=M)
    assert not ok and ("outside the workspace" in text or "isn't a file" in text)
    ok, text = tools.call("write_file", {"path": path, "content": "x"}, ctx, manager=M)
    assert not ok


def test_no_direct_writes_into_git(ctx):
    ok, text = tools.call("write_file", {"path": ".git/hooks/pre-commit", "content": "evil"}, ctx, manager=M)
    assert not ok and ".git" in text


def test_read_write_edit_search(ctx):
    ok, text = tools.call("read_file", {"path": "a.py"}, ctx, manager=M)
    assert ok and "x = 1" in text
    ok, _ = tools.call("write_file", {"path": "pkg/b.py", "content": "def f():\n    return 1\n"}, ctx, manager=M)
    assert ok
    ok, text = tools.call("edit_file", {"path": "pkg/b.py", "old_text": "return 1", "new_text": "return 2"}, ctx, manager=M)
    assert ok, text
    ok, text = tools.call("search", {"pattern": "return 2"}, ctx, manager=M)
    assert ok and "pkg/b.py:2" in text
    ok, text = tools.call("glob", {"pattern": "*.py"}, ctx, manager=M)
    assert "a.py" in text and "pkg/b.py" in text
    ok, text = tools.call("edit_file", {"path": "a.py", "old_text": "nothing like this", "new_text": "z"}, ctx, manager=M)
    assert not ok and "wasn't found" in text


def test_unknown_tool_and_bad_args(ctx):
    assert tools.call("format_disk", {}, ctx, manager=M)[0] is False
    ok, text = tools.call("read_file", {}, ctx, manager=M)
    assert not ok and "missing argument" in text


def test_no_workspace(ctx):
    ok, text = tools.call("read_file", {"path": "a.py"}, {"workspace": "", "settings": ctx["settings"]}, manager=M)
    assert not ok and "No workspace" in text
