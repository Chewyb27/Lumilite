"""The approval system: every tool call passes here before it runs, whichever engine asked.

Order of checks for one call:
  1. hard refusal  -- things the companion may never do (git beyond the user's level, paths outside the workspace)
  2. danger        -- destructive patterns (force push, hard reset, rm -rf, history rewrites ...) ALWAYS ask,
                      every time, with no "always allow" offered, whatever the policy says
  3. policy        -- the user's per-tool setting: allow | ask | deny (DEFAULT_POLICY when unset)
  4. always-allow  -- an "ask" the user previously answered "always" for, scoped to the exact key
                      (tool + exact command, or tool + exact path) -- never a wildcard

An "ask" blocks the calling thread until the user answers in the UI (or ASK_TIMEOUT_S passes, which denies).
"""

from __future__ import annotations

import re
import threading
import time
import uuid

from . import events, settings

ASK_TIMEOUT_S = 600

# What each tool does when the user hasn't chosen. Reading is free; changing anything asks.
DEFAULT_POLICY = {
    "read_file": "allow", "read_upload": "allow", "list_dir": "allow", "glob": "allow", "search": "allow", "recall": "allow",
    "git_status": "allow", "git_diff": "allow", "git_log": "allow",
    "write_file": "ask", "edit_file": "ask", "delete_file": "ask", "run_command": "ask", "screenshot": "ask", "remember": "allow",
    # git within the user's freedom level is the companion's to do (that is what the level means); beyond it is refused
    "git_commit": "allow", "git_branch": "allow", "git_merge": "ask", "git_push": "ask",
}

# Destructive or system-level commands: always asked, never "always allowed".
DANGER_PATTERNS = [
    r"\bgit\s+push\b.*(--force\b|-f\b|--force-with-lease\b|--mirror\b|--delete\b|\s:\S)",
    r"\bgit\s+reset\b.*--hard\b", r"\bgit\s+clean\b", r"\bgit\s+rebase\b", r"\bgit\s+filter-(branch|repo)\b",
    r"\bgit\s+branch\b.*\s-D\b", r"\bgit\s+checkout\b\s+(--\s|\.\s*$|-f\b)", r"\bgit\s+restore\b",
    r"\bgit\s+stash\s+(drop|clear)\b", r"\bgit\s+reflog\s+(delete|expire)\b", r"\bgit\s+update-ref\b.*-d\b",
    r"\bgit\s+commit\b.*--amend\b", r"\bgit\s+gc\b.*--prune",
    r"\brm\s+(-\w*r\w*|-\w*f\w*)", r"\brmdir\b", r"\bdel\b\s", r"\berase\b\s", r"\brd\b\s",
    r"remove-item\b", r"\bformat\b\s+[a-z]:", r"\bdiskpart\b", r"\bmkfs\b", r"\bdd\s+if=",
    r"\bshutdown\b", r"\brestart-computer\b", r"\breg(\.exe)?\s+(add|delete)\b", r"\bset-itemproperty\b.*hk",
    r"\bsetx\b", r"\bnetsh\b", r"\bicacls\b", r"\btakeown\b", r"\bchmod\s+-R\b", r"\bchown\s+-R\b",
    r"(curl|wget|iwr|invoke-webrequest|irm|invoke-restmethod)\b.*\|\s*(sh|bash|iex|invoke-expression|python|pwsh|powershell)",
    r"\b(iex|invoke-expression)\b", r"-enc(odedcommand)?\b", r"\bsudo\b", r"\brunas\b",
    r"\bnpm\s+publish\b", r"\btwine\s+upload\b", r"\bdocker\s+(system\s+prune|rm|rmi)\b",
    r">\s*/dev/sd", r"\bmv\b.*\s/\s*$",
]
_DANGER = [re.compile(p, re.IGNORECASE) for p in DANGER_PATTERNS]

# git subcommands by the least freedom level that allows them (used for run_command too, so the level can't be
# side-stepped by typing git into a shell)
GIT_LEVEL_OF = {
    "status": "none", "diff": "none", "log": "none", "show": "none", "blame": "none", "branch --list": "none",
    "rev-parse": "none", "ls-files": "none", "fetch": "none", "remote": "none", "config --get": "none",
    "add": "commit", "commit": "commit", "rm": "commit", "mv": "commit", "stash": "commit", "restore": "commit",
    "init": "commit", "tag": "branch",
    "branch": "branch", "checkout": "branch", "switch": "branch", "merge": "branch", "cherry-pick": "branch",
    "rebase": "branch", "reset": "branch", "revert": "commit", "clean": "commit",
    "push": "full", "pull": "branch", "clone": "none",
}
LEVEL_RANK = {"none": 0, "commit": 1, "branch": 2, "full": 3}


def is_dangerous(command: str) -> bool:
    return any(p.search(command or "") for p in _DANGER)


def git_needs(command: str) -> list[str]:
    """For every `git <sub>` in a shell command, the level it needs (unknown subcommands need "full")."""
    needs = []
    for m in re.finditer(r"\bgit(?:\.exe)?((?:\s+-[cC]\s+\S+|\s+--?[\w-]+(?:=\S+)?)*)\s+([a-z][\w-]*)(\s+--?[\w-]+)?",
                         command or "", re.IGNORECASE):
        sub = m.group(2).lower()
        flag = (m.group(3) or "").strip().lower()
        if sub == "branch" and flag in ("--list", "-l", "-a", "-r", "--show-current", "-v", "-vv"):
            needs.append("none")
        elif sub == "config" and flag in ("--get", "--list", "-l"):
            needs.append("none")
        else:
            needs.append(GIT_LEVEL_OF.get(sub, "full"))
    return needs


def git_allowed(command: str, level: str) -> tuple[bool, str]:
    have = LEVEL_RANK.get(level, 0)
    for need in git_needs(command):
        if LEVEL_RANK[need] > have:
            return False, f"git level is '{level}', and this needs '{need}'"
    return True, ""


class Refused(Exception):
    """The call was refused (by rule, policy or the user). The message is what the companion is told."""


class ApprovalManager:
    def __init__(self):
        self._pending: dict[str, dict] = {}
        self._lock = threading.Lock()
        self.on_request = None          # fn(request dict) -- the server pushes it to the UI

    # ------------------------------------------------------------ deciding
    def check(self, tool: str, summary: str, detail: str = "", key: str = "", dangerous: bool = False,
              refuse: str = "") -> str:
        """Returns "allowed" or raises Refused. Blocks while asking."""
        if refuse:
            raise Refused(refuse)
        s = settings.load()
        policy = (s.get("approvals") or {}).get(tool) or DEFAULT_POLICY.get(tool, "ask")
        scoped = f"{tool}:{key}" if key else tool
        if dangerous:
            return self._ask(tool, summary, detail, scoped, dangerous=True)
        if policy == "deny":
            raise Refused(f"{tool} is switched off in the approval settings.")
        if policy == "allow" or scoped in (s.get("always_allow") or []):
            return "allowed"
        return self._ask(tool, summary, detail, scoped, dangerous=False)

    def _ask(self, tool, summary, detail, scoped, dangerous) -> str:
        rid = uuid.uuid4().hex[:12]
        req = {"id": rid, "tool": tool, "summary": summary[:300], "detail": detail[:4000], "dangerous": dangerous,
               "can_always": not dangerous, "at": time.time()}
        gate = threading.Event()
        with self._lock:
            self._pending[rid] = {"req": req, "gate": gate, "answer": None, "scoped": scoped}
        events.emit("step", proc="approvals")
        if self.on_request:
            self.on_request(req)
        answered = gate.wait(ASK_TIMEOUT_S)
        with self._lock:
            entry = self._pending.pop(rid, None)
        answer = entry["answer"] if entry and answered else "deny"
        if answer == "always" and not dangerous:
            s = settings.load()
            allow = list(dict.fromkeys([*(s.get("always_allow") or []), scoped]))
            settings.update({"always_allow": allow})
            return "allowed"
        if answer == "once":
            return "allowed"
        raise Refused("Your user said no to this." if answered else "Nobody answered the approval, so it was skipped.")

    # ------------------------------------------------------------ answering (from the UI)
    def answer(self, rid: str, choice: str) -> bool:
        if choice not in ("once", "always", "deny"):
            raise ValueError("choice must be once, always or deny")
        with self._lock:
            entry = self._pending.get(rid)
            if not entry:
                return False
            if choice == "always" and entry["req"]["dangerous"]:
                choice = "once"            # dangerous actions are never remembered
            entry["answer"] = choice
            entry["gate"].set()
        return True

    def pending(self) -> list[dict]:
        with self._lock:
            return [e["req"] for e in self._pending.values()]

    def cancel_all(self) -> None:
        with self._lock:
            for e in self._pending.values():
                e["answer"] = "deny"
                e["gate"].set()


manager = ApprovalManager()
