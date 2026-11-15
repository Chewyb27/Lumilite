"""The companion's coding tools. Every path is locked to the workspace; every call goes through approvals.manager first.

Each tool is (schema, runner, gate). gate(args, ctx) -> dict(summary, detail, key, dangerous, refuse) describes the
call for the approval card; runner(args, ctx) -> str does it. ctx carries workspace and settings.
"""

from __future__ import annotations

import difflib
import fnmatch
import os
import re
import subprocess
import sys
import time
from pathlib import Path

from . import approvals, gitdrv, mind_store, shots, uploads
from .approvals import Refused

MAX_READ = 200_000
MAX_OUTPUT = 12_000
SKIP_DIRS = {".git", "node_modules", "__pycache__", ".venv", "venv", "dist", "build", ".mypy_cache", ".pytest_cache",
             ".idea", ".vs", "target", ".next"}
_NO_WINDOW = getattr(subprocess, "CREATE_NO_WINDOW", 0)


class ToolError(RuntimeError):
    pass


# ---------------------------------------------------------------- paths
def resolve(ctx: dict, rel: str, for_write: bool = False) -> Path:
    ws = ctx.get("workspace")
    if not ws:
        raise ToolError("No workspace is open. Ask your user to pick one.")
    root = Path(ws).resolve()
    p = (root / (rel or ".")).resolve()
    if p != root and root not in p.parents:
        raise Refused(f"{rel} is outside the workspace.")
    if for_write and (".git" in p.relative_to(root).parts):
        raise Refused("I don't write inside .git directly -- that's what the git tools are for.")
    return p


def _rel(ctx, p: Path) -> str:
    return p.relative_to(Path(ctx["workspace"]).resolve()).as_posix() or "."


def _clip(text: str, limit: int = MAX_OUTPUT) -> str:
    return text if len(text) <= limit else text[:limit] + f"\n... ({len(text) - limit} more characters cut)"


def _walk(root: Path):
    for dirpath, dirnames, filenames in os.walk(root):
        dirnames[:] = [d for d in dirnames if d not in SKIP_DIRS]
        for f in filenames:
            yield Path(dirpath) / f


# ---------------------------------------------------------------- runners
def read_file(a, ctx):
    p = resolve(ctx, a["path"])
    if not p.is_file():
        raise ToolError(f"{a['path']} isn't a file.")
    data = p.read_bytes()[:MAX_READ]
    if b"\0" in data[:4096]:
        return f"{a['path']} is a binary file ({p.stat().st_size} bytes)."
    lines = data.decode("utf-8", errors="replace").splitlines()
    start = max(1, int(a.get("start_line") or 1))
    end = min(len(lines), int(a.get("end_line") or start + 799))
    body = "\n".join(f"{i:>5}  {lines[i - 1]}" for i in range(start, end + 1))
    more = f"\n({len(lines)} lines total; showed {start}-{end})" if end < len(lines) or start > 1 else ""
    return _clip(body + more, 60_000)


def read_upload(a, ctx):
    """A text file the user attached to the chat. The id format is the sandbox (uploads.path_for)."""
    info = uploads.describe(str(a.get("id") or ""))
    if not info:
        raise ToolError("No attached file with that id.")
    if info["kind"] != "text":
        return f"{info['name']} is an image ({info['size']} bytes), not a text file."
    lines = uploads.text_of(info["id"]).splitlines()
    start = max(1, int(a.get("start_line") or 1))
    end = min(len(lines), int(a.get("end_line") or start + 799))
    body = "\n".join(f"{i:>5}  {lines[i - 1]}" for i in range(start, end + 1))
    more = f"\n({len(lines)} lines total; showed {start}-{end})" if end < len(lines) or start > 1 else ""
    return _clip(body + more, 60_000)


def screenshot(a, ctx):
    """One picture of a localhost page or a workspace file. The picture itself is handed to the model by the agent
    loop (a tool result can only be text), so it is queued on ctx["images"]."""
    try:
        r = shots.capture(ctx, a["target"], a.get("width") or 1280, a.get("height") or 800,
                          800 if a.get("wait_ms") is None else a["wait_ms"])
    except shots.ShotError as e:
        raise ToolError(str(e))
    ctx.setdefault("images", []).append({"id": r["id"], "label": f"{a['target']} at {r['width']}x{r['height']}"})
    text = f"Took a screenshot of {a['target']} at {r['width']}x{r['height']}. The picture follows."
    if r["problems"]:
        text += "\nThe page reported problems while loading:\n" + "\n".join(f"- {p}" for p in r["problems"])
    return text


def _gate_screenshot(a, ctx):
    url = shots.target_url(ctx, a.get("target"))        # a target that is not allowed is refused before any card
    return {"summary": f"screenshot {a.get('target')}", "key": str(a.get("target") or ""),
            "detail": f"Opens {url} in a hidden browser window and takes a picture. The page can run its own scripts, "
                      "but cannot reach the internet from there."}


def list_dir(a, ctx):
    p = resolve(ctx, a.get("path") or ".")
    if not p.is_dir():
        raise ToolError(f"{a.get('path')} isn't a folder.")
    rows = []
    for c in sorted(p.iterdir(), key=lambda c: (not c.is_dir(), c.name.lower()))[:400]:
        rows.append(c.name + "/" if c.is_dir() else f"{c.name}  ({c.stat().st_size} B)")
    return "\n".join(rows) or "(empty)"


def glob_files(a, ctx):
    root = resolve(ctx, a.get("path") or ".")
    pat = a["pattern"]
    hits = [_rel(ctx, f) for f in _walk(root) if fnmatch.fnmatch(_rel(ctx, f), pat) or fnmatch.fnmatch(f.name, pat)]
    return "\n".join(sorted(hits)[:500]) or "(no matches)"


def search(a, ctx):
    root = resolve(ctx, a.get("path") or ".")
    try:
        rx = re.compile(a["pattern"], 0 if a.get("case_sensitive") else re.IGNORECASE)
    except re.error as e:
        raise ToolError(f"Bad regex: {e}")
    glob = a.get("glob") or "*"
    out, t0 = [], time.time()
    for f in _walk(root):
        if not fnmatch.fnmatch(f.name, glob) or f.stat().st_size > 2_000_000:
            continue
        try:
            text = f.read_text(encoding="utf-8")
        except (UnicodeDecodeError, OSError):
            continue
        for n, line in enumerate(text.splitlines(), 1):
            if rx.search(line):
                out.append(f"{_rel(ctx, f)}:{n}: {line.strip()[:200]}")
                if len(out) >= 300:
                    return "\n".join(out) + "\n(stopped at 300 matches)"
        if time.time() - t0 > 20:
            out.append("(search stopped after 20s)")
            break
    return "\n".join(out) or "(no matches)"


def write_file(a, ctx):
    p = resolve(ctx, a["path"], for_write=True)
    p.parent.mkdir(parents=True, exist_ok=True)
    existed = p.exists()
    p.write_text(a["content"], encoding="utf-8", newline="")
    return f"{'Overwrote' if existed else 'Created'} {a['path']} ({len(a['content'])} characters)."


def edit_file(a, ctx):
    p = resolve(ctx, a["path"], for_write=True)
    if not p.is_file():
        raise ToolError(f"{a['path']} doesn't exist -- use write_file to create it.")
    text = p.read_text(encoding="utf-8")
    old, new = a["old_text"], a["new_text"]
    count = text.count(old)
    if count == 0:
        raise ToolError("old_text wasn't found. Read the file again and copy it exactly.")
    if count > 1 and not a.get("replace_all"):
        raise ToolError(f"old_text appears {count} times; add more context or set replace_all.")
    p.write_text(text.replace(old, new) if a.get("replace_all") else text.replace(old, new, 1), encoding="utf-8",
                 newline="")
    return f"Edited {a['path']} ({count if a.get('replace_all') else 1} replacement{'s' if count > 1 and a.get('replace_all') else ''})."


def delete_file(a, ctx):
    p = resolve(ctx, a["path"], for_write=True)
    if not p.is_file():
        raise ToolError(f"{a['path']} isn't a file.")
    p.unlink()
    return f"Deleted {a['path']}."


def _shell(command: str) -> list[str]:
    if sys.platform == "win32":
        return ["powershell.exe", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", command]
    return ["/bin/bash", "-c", command]


def run_command(a, ctx):
    timeout = max(5, min(int(a.get("timeout") or 120), 600))
    env = dict(os.environ)
    env["GIT_TERMINAL_PROMPT"] = "0"
    try:
        p = subprocess.run(_shell(a["command"]), cwd=ctx["workspace"], capture_output=True, text=True,
                           encoding="utf-8", errors="replace", timeout=timeout, creationflags=_NO_WINDOW,
                           stdin=subprocess.DEVNULL, env=env)
    except subprocess.TimeoutExpired:
        return f"(stopped after {timeout}s)"
    out = (p.stdout or "") + (("\n[stderr]\n" + p.stderr) if (p.stderr or "").strip() else "")
    return _clip(f"exit code {p.returncode}\n{out.strip()}")


def git_status(a, ctx):
    return gitdrv.status(ctx["workspace"])


def git_diff(a, ctx):
    return _clip(gitdrv.diff(ctx["workspace"], bool(a.get("staged")), a.get("path") or ""))


def git_log(a, ctx):
    return gitdrv.log(ctx["workspace"], a.get("count") or 15)


def git_commit(a, ctx):
    return gitdrv.commit(ctx["workspace"], ctx["settings"]["git_level"], a["message"], a.get("files"))


def git_branch(a, ctx):
    return gitdrv.branch(ctx["workspace"], ctx["settings"]["git_level"], a["action"], a.get("name", ""))


def git_merge(a, ctx):
    return gitdrv.merge(ctx["workspace"], ctx["settings"]["git_level"], a["branch"])


def git_push(a, ctx):
    return gitdrv.push(ctx["workspace"], ctx["settings"]["git_level"], a.get("remote") or "origin", a.get("branch", ""))


def remember(a, ctx):
    if a.get("title"):
        e = mind_store.add_knowledge(a["title"], a["text"], a.get("category", ""), source="companion")
        return f"Saved a note: {e['title']}"
    mind_store.add_memory(a["text"], source="companion")
    return "Remembered."


def recall(a, ctx):
    hits = mind_store.recall(a["query"], limit=8)
    return "\n".join(f"- [{h.get('title') or h['store']}] {h['text'][:500]}" for h in hits) or "(nothing related)"


# ---------------------------------------------------------------- gates (what the approval card says)
def _preview_write(a, ctx):
    try:
        p = resolve(ctx, a["path"], for_write=True)
        old = p.read_text(encoding="utf-8").splitlines() if p.is_file() else []
    except (Refused, ToolError, OSError, UnicodeDecodeError):
        old = []
    new = a.get("content", "").splitlines()
    return "\n".join(difflib.unified_diff(old, new, a["path"], a["path"], lineterm="", n=2))


def _gate_path(verb):
    def gate(a, ctx):
        resolve(ctx, a.get("path") or ".", for_write=verb != "read")   # raises Refused outside the workspace
        return {"summary": f"{verb} {a.get('path')}", "key": a.get("path", "")}
    return gate


def _gate_write(a, ctx):
    resolve(ctx, a["path"], for_write=True)
    return {"summary": f"write {a['path']}", "detail": _preview_write(a, ctx), "key": a["path"]}


def _gate_edit(a, ctx):
    resolve(ctx, a["path"], for_write=True)
    detail = "\n".join(difflib.unified_diff(a["old_text"].splitlines(), a["new_text"].splitlines(), a["path"],
                                            a["path"], lineterm="", n=1))
    return {"summary": f"edit {a['path']}", "detail": detail, "key": a["path"]}


def _gate_command(a, ctx):
    cmd = a["command"]
    ok, why = approvals.git_allowed(cmd, ctx["settings"]["git_level"])
    return {"summary": f"run: {cmd[:200]}", "detail": cmd, "key": cmd, "dangerous": approvals.is_dangerous(cmd),
            "refuse": "" if ok else f"Refused: {why}. Your user can change the git level in Settings -> Git."}


def _gate_git(required, describe):
    def gate(a, ctx):
        level = ctx["settings"]["git_level"]
        refuse = ""
        if approvals.LEVEL_RANK.get(level, 0) < approvals.LEVEL_RANK[required]:
            refuse = f"Refused: that needs git level '{required}' and it's set to '{level}'."
        return {"summary": describe(a), "detail": a.get("message", ""), "key": "", "refuse": refuse}
    return gate


def _free(summary):
    return lambda a, ctx: {"summary": summary(a)}


def _fn(name, desc, props, required=()):
    return {"type": "function", "function": {"name": name, "description": desc, "parameters": {
        "type": "object", "properties": props, "required": list(required)}}}


S = {"type": "string"}
I = {"type": "integer"}
B = {"type": "boolean"}

TOOLS = {
    "read_file": (_fn("read_file", "Read a text file in the workspace, with line numbers.",
                      {"path": S, "start_line": I, "end_line": I}, ["path"]), read_file, _gate_path("read")),
    "read_upload": (_fn("read_upload", "Read a text file the user attached to the chat, by its id, with line numbers.",
                        {"id": S, "start_line": I, "end_line": I}, ["id"]), read_upload,
                    _free(lambda a: f"read attachment {a.get('id', '')}")),
    "screenshot": (_fn("screenshot", "Take a screenshot of a web page on localhost (e.g. http://localhost:5173/) or of an "
                       "HTML, SVG or image file in the workspace, and look at it. Use it after you change something "
                       "visual. width/height in pixels (default 1280x800); wait_ms lets the page settle (default 800).",
                       {"target": S, "width": I, "height": I, "wait_ms": I}, ["target"]), screenshot, _gate_screenshot),
    "list_dir": (_fn("list_dir", "List a folder in the workspace.", {"path": S}), list_dir, _gate_path("read")),
    "glob": (_fn("glob", "Find files by glob pattern, e.g. **/*.py or *.md.", {"pattern": S, "path": S}, ["pattern"]),
             glob_files, _gate_path("read")),
    "search": (_fn("search", "Search file contents with a regex. Optional glob filters file names (e.g. *.py).",
                   {"pattern": S, "path": S, "glob": S, "case_sensitive": B}, ["pattern"]), search, _gate_path("read")),
    "write_file": (_fn("write_file", "Create or overwrite a file with the full content given.",
                       {"path": S, "content": S}, ["path", "content"]), write_file, _gate_write),
    "edit_file": (_fn("edit_file", "Replace exact text in a file. old_text must match exactly (read the file first).",
                      {"path": S, "old_text": S, "new_text": S, "replace_all": B}, ["path", "old_text", "new_text"]),
                  edit_file, _gate_edit),
    "delete_file": (_fn("delete_file", "Delete one file in the workspace.", {"path": S}, ["path"]), delete_file,
                    _gate_path("delete")),
    "run_command": (_fn("run_command", "Run a shell command in the workspace (PowerShell on Windows). Use for tests, "
                        "builds and project scripts. timeout in seconds (default 120, max 600).",
                        {"command": S, "timeout": I}, ["command"]), run_command, _gate_command),
    "git_status": (_fn("git_status", "Show git status.", {}), git_status, _free(lambda a: "git status")),
    "git_diff": (_fn("git_diff", "Show the git diff (staged=true for the staged diff).", {"staged": B, "path": S}),
                 git_diff, _free(lambda a: "git diff")),
    "git_log": (_fn("git_log", "Show recent commits.", {"count": I}), git_log, _free(lambda a: "git log")),
    "git_commit": (_fn("git_commit", "Stage and commit. files: only these paths (default: everything changed).",
                       {"message": S, "files": {"type": "array", "items": S}}, ["message"]), git_commit,
                   _gate_git("commit", lambda a: f"commit: {a.get('message', '')[:120]}")),
    "git_branch": (_fn("git_branch", "List, create (and switch to) or switch branches.",
                       {"action": {"type": "string", "enum": ["list", "create", "switch"]}, "name": S}, ["action"]),
                   git_branch, lambda a, ctx: _gate_git("none" if a.get("action") == "list" else "branch",
                                                        lambda a: f"branch {a.get('action')} {a.get('name', '')}")(a, ctx)),
    "git_merge": (_fn("git_merge", "Merge a branch into the current one (backs out on conflicts).", {"branch": S},
                      ["branch"]), git_merge, _gate_git("branch", lambda a: f"merge {a.get('branch')}")),
    "git_push": (_fn("git_push", "Push the current branch (never forced).", {"remote": S, "branch": S}), git_push,
                 _gate_git("full", lambda a: f"push to {a.get('remote') or 'origin'}")),
    "remember": (_fn("remember", "Save something worth keeping: a short fact (text), or a titled note (title + text).",
                     {"text": S, "title": S, "category": S}, ["text"]), remember,
                 _free(lambda a: f"remember: {a.get('title') or a.get('text', '')[:80]}")),
    "recall": (_fn("recall", "Search your memories and notes.", {"query": S}, ["query"]), recall,
               _free(lambda a: f"recall {a.get('query', '')[:60]}")),
}


def schemas(names=None) -> list[dict]:
    return [TOOLS[n][0] for n in (names or TOOLS)]


def call(name: str, args: dict, ctx: dict, manager=None) -> tuple[bool, str]:
    """Approve, then run one tool. Returns (ok, text for the model). Never raises."""
    manager = manager or approvals.manager
    if name not in TOOLS:
        return False, f"There's no tool called {name}."
    _, runner, gate = TOOLS[name]
    try:
        g = gate(args, ctx)
        manager.check(name, g.get("summary", name), g.get("detail", ""), g.get("key", ""),
                      dangerous=bool(g.get("dangerous")), refuse=g.get("refuse", ""))
        return True, runner(args, ctx)
    except Refused as e:
        return False, f"Not done: {e}"
    except (ToolError, gitdrv.GitError, ValueError) as e:
        return False, f"Failed: {e}"
    except KeyError as e:
        return False, f"Failed: missing argument {e}"
    except OSError as e:
        return False, f"Failed: {e.strerror or e}"
