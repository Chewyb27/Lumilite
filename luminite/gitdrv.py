"""Git, with the user's chosen freedom level.

  none    look only: status, diff, log
  commit  + stage and commit
  branch  + create / switch branches, merge
  full    + push

The level decides what the companion may do at all; the approval policy (approvals.py) still applies on top, and anything
destructive (force push, hard reset, amend, deleting branches, history rewrites) is never offered as a tool and is
always asked if it comes through run_command. Git runs as a plain subprocess of the system's git, in the workspace.
"""

from __future__ import annotations

import re
import shutil
import subprocess

from .approvals import LEVEL_RANK

_NO_WINDOW = getattr(subprocess, "CREATE_NO_WINDOW", 0)
_SAFE_REF = re.compile(r"^(?!-)(?!.*\.\.)[A-Za-z0-9._/-]{1,100}(?<!\.lock)$")


class GitError(RuntimeError):
    pass


def available() -> bool:
    return shutil.which("git") is not None


def run(workspace: str, *args: str, timeout: int = 60) -> str:
    if not available():
        raise GitError("git isn't installed (or isn't on PATH).")
    try:
        p = subprocess.run(["git", "-c", "core.quotepath=off", *args], cwd=workspace, capture_output=True,
                           text=True, encoding="utf-8", errors="replace", timeout=timeout,
                           creationflags=_NO_WINDOW, env=_env())
    except subprocess.TimeoutExpired:
        raise GitError(f"git {args[0]} took longer than {timeout}s and was stopped.")
    out = (p.stdout + ("\n" + p.stderr if p.stderr.strip() else "")).strip()
    if p.returncode != 0:
        raise GitError(out or f"git {args[0]} failed ({p.returncode})")
    return out


def _env():
    import os
    env = dict(os.environ)
    env["GIT_TERMINAL_PROMPT"] = "0"       # never hang on a credential prompt nobody can see
    env["GIT_EDITOR"] = "true"
    return env


def need(level: str, required: str) -> None:
    if LEVEL_RANK.get(level, 0) < LEVEL_RANK[required]:
        raise GitError(f"That needs git level '{required}'; it's set to '{level}'. Your user can raise it in "
                       "Settings -> Git, or do it themselves.")


def ref(name: str) -> str:
    if not _SAFE_REF.match(name or ""):
        raise GitError(f"'{name}' isn't a branch name I'll use.")
    return name


def is_repo(workspace: str) -> bool:
    try:
        return run(workspace, "rev-parse", "--is-inside-work-tree") == "true"
    except GitError:
        return False


def current_branch(workspace: str) -> str:
    """The branch that is checked out; empty on a detached HEAD or when git can't say."""
    try:
        return run(workspace, "branch", "--show-current").strip()[:80]
    except GitError:
        return ""


def status(workspace: str) -> str:
    return run(workspace, "status", "--short", "--branch") or "(clean)"


def diff(workspace: str, staged: bool = False, path: str = "") -> str:
    args = ["diff", "--stat", "--patch"] + (["--cached"] if staged else []) + (["--", path] if path else [])
    return run(workspace, *args)[:20000] or "(no changes)"


def log(workspace: str, n: int = 15) -> str:
    return run(workspace, "log", f"-{max(1, min(int(n), 100))}", "--oneline", "--decorate")


def commit(workspace: str, level: str, message: str, files: list[str] | None = None) -> str:
    need(level, "commit")
    message = (message or "").strip()
    if not message:
        raise GitError("A commit needs a message.")
    if files:
        run(workspace, "add", "--", *files)
    else:
        run(workspace, "add", "-A")
    return run(workspace, "commit", "-m", message)


def branch(workspace: str, level: str, action: str, name: str = "") -> str:
    if action == "list":
        return run(workspace, "branch", "--list", "-vv")
    need(level, "branch")
    if action == "create":
        return run(workspace, "switch", "-c", ref(name))
    if action == "switch":
        return run(workspace, "switch", ref(name))
    raise GitError("branch action must be list, create or switch")


def merge(workspace: str, level: str, name: str) -> str:
    need(level, "branch")
    try:
        return run(workspace, "merge", "--no-edit", ref(name))
    except GitError as e:
        if "CONFLICT" in str(e):
            run(workspace, "merge", "--abort")
            raise GitError(f"Merging {name} conflicts, so I backed the merge out. Conflicts:\n{e}")
        raise


def push(workspace: str, level: str, remote: str = "origin", name: str = "") -> str:
    need(level, "full")
    remote = ref(remote)
    target = ref(name) if name else run(workspace, "branch", "--show-current")
    if not target:
        raise GitError("Not on a branch, so there's nothing to push.")
    return run(workspace, "push", "--set-upstream", remote, target, timeout=120)
