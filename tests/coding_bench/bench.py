"""Coding benchmark for Lumilite's built-in agent, against whatever model the app is set up to use.

It runs a scratch copy of Lumilite (its own data folder, never yours) with `--serve`, gives it one workspace per task,
sends the task as a chat message, follows the turn to the end, then grades the workspace with a grader the agent
never sees. Results go to <out>/results.json and <out>/results.md.

    python tests/coding_bench/bench.py --exe target/release/lumilite.exe --out D:/bench/run1
    python tests/coding_bench/bench.py --tasks py_bugfix,web_tool --reasoning on --label think-on

The model: by default the scratch copy adopts the Strata server your installed Lumilite is already running (same
components folder), so nothing new is loaded. Settings and work rules are copied from your real data folder, minus
Discord, voice and the Lumi link; --character picks whose coding dials and thinking level are used.

When the agent stops to ask before changing anything (plan-first / confirm rules), the runner answers like a user
would ("Yes, go ahead.") up to --confirms times; how often that was needed is recorded.
"""
import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import time
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
UBT = r"C:\Program Files\Epic Games\UE_5.9\Engine\Build\BatchFiles\Build.bat"

# ----------------------------------------------------------------------------- progress (claude-progress, optional)
_progress = os.environ.get("CLAUDE_PROGRESS_SH")


def progress(*args):
    if _progress and shutil.which("bash"):
        subprocess.run(["bash", _progress, "-n", "coding-bench", *map(str, args)], capture_output=True)


# ----------------------------------------------------------------------------- the scratch app
class App:
    def __init__(self, exe, home, real_data, character, reasoning, overrides):
        self.exe, self.home = Path(exe), Path(home)
        self.data = self.home / "Data"
        self.proc = None
        self.url = self.token = None
        self._setup(Path(real_data), character, reasoning, overrides)

    def _setup(self, real, character, reasoning, overrides):
        if self.home.exists():
            shutil.rmtree(self.home)
        self.data.mkdir(parents=True)
        real_loc = json.loads((Path(os.environ["APPDATA"]) / "LumiNite" / "locations.json").read_text(encoding="utf-8"))
        (self.home / "locations.json").write_text(json.dumps({"data": str(self.data), "components": real_loc["components"]}), encoding="utf-8")
        st = json.loads((real / "settings.json").read_text(encoding="utf-8"))
        for k in [k for k in st if k.startswith("lumi_link")]:
            st.pop(k)
        st.setdefault("discord", {})["autostart"] = False
        st["voice"] = {"engine": "none"}
        st["approval_mode"] = "auto"
        st["approvals"] = {k: "allow" for k in ["write_file", "edit_file", "delete_file", "run_command", "git_merge", "git_commit", "git_branch", "screenshot", "web_search", "read_page", "hermes_action"]}
        st["engine"] = "builtin"
        st["evolve"] = False
        for path, value in overrides.items():
            cur = st
            *head, last = path.split(".")
            for h in head:
                cur = cur.setdefault(h, {})
            cur[last] = value
        (self.data / "settings.json").write_text(json.dumps(st, indent=2), encoding="utf-8")
        ch = json.loads((real / "characters" / character / "character.json").read_text(encoding="utf-8"))
        ch = {k: v for k, v in ch.items() if k in ("name", "pronouns", "coding_traits", "provider", "personality_seed")}
        if reasoning:
            ch.setdefault("provider", {})["reasoning"] = reasoning
        self.character = ch
        d = self.data / "characters" / "bench"
        d.mkdir(parents=True)
        (d / "character.json").write_text(json.dumps(ch, indent=2), encoding="utf-8")
        (self.data / "active_character").write_text("bench", encoding="utf-8")

    def start(self):
        env = dict(os.environ, LUMINITE_HOME=str(self.home))
        env.pop("LUMINITE_LUMI_LINK", None)
        log = self.data / "lumilite.log"
        self.proc = subprocess.Popen([str(self.exe), "--serve"], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                                     creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
        t0 = time.time()
        while time.time() - t0 < 60:
            if log.is_file():
                m = re.search(r"Lumilite is at (http://[^\s]+)", log.read_text(encoding="utf-8", errors="replace"))
                if m:
                    full = m.group(1)
                    self.url = full.split("#")[0].split("?")[0].rstrip("/")
                    tm = re.search(r"[#?&]t(?:oken)?=([^&\s]+)", full)
                    self.token = tm.group(1) if tm else None
                    break
            time.sleep(0.5)
        if not self.url or not self.token:
            raise SystemExit(f"the scratch app didn't print its address (see {log})")
        # wait for the model: Strata adopted from the running app, or whatever the provider is
        # a model's first start can take a long time: Strata checks every shard and writes its prepared copy
        t0 = time.time()
        while time.time() - t0 < 3600:
            s = self.get("/api/local/status")["server"]
            if s.get("state") == "ready" or self.character.get("provider", {}).get("kind") != "local":
                return s
            if s.get("state") == "failed":
                raise SystemExit(f"the model isn't running: {s}")
            time.sleep(2)
        raise SystemExit("the model never became ready")

    def stop(self):
        if self.proc:
            # kill, not a clean exit: a clean exit stops the Strata server the real app owns
            self.proc.kill()

    def _req(self, method, path, body=None, timeout=60):
        data = json.dumps(body).encode() if body is not None else None
        r = urllib.request.Request(self.url + path, data=data, method=method,
                                   headers={"X-LumiNite-Token": self.token, "Content-Type": "application/json"})
        return urllib.request.urlopen(r, timeout=timeout)

    def get(self, path):
        return json.load(self._req("GET", path))

    def post(self, path, body):
        return json.load(self._req("POST", path, body))

    def chat(self, text, timeout_s, on_event):
        """Send one message and follow its turn to the end. Returns the list of events."""
        resp = self._req("POST", "/api/chat", {"text": text}, timeout=timeout_s)
        events, t0 = [], time.time()
        for raw in resp:
            line = raw.decode("utf-8", errors="replace").strip()
            if not line.startswith("data: "):
                if time.time() - t0 > timeout_s:
                    self.post("/api/chat/stop", {})
                    events.append({"type": "bench_timeout"})
                    break
                continue
            try:
                ev = json.loads(line[6:])
            except ValueError:
                continue
            events.append(ev)
            on_event(ev)
            if ev.get("type") in ("done", "error") and ev.get("reply") is not None or ev.get("type") == "error":
                break
            if time.time() - t0 > timeout_s:
                self.post("/api/chat/stop", {})
                events.append({"type": "bench_timeout"})
                break
        return events


# ----------------------------------------------------------------------------- tasks
def fill(x, **kv):
    if isinstance(x, str):
        for k, v in kv.items():
            x = x.replace("{" + k + "}", str(v))
        return x
    return [fill(i, **kv) for i in x]


def git(ws, *args):
    return subprocess.run(["git", "-C", str(ws), *args], capture_output=True, text=True)


def prepare(task_dir, spec, ws):
    if ws.exists():
        shutil.rmtree(ws, onerror=lambda f, p, e: (os.chmod(p, 0o700), f(p)))
    src = spec.get("source", {})
    if "git" in src:
        subprocess.run(["git", "clone", "-q", "--local", fill(src["git"], repo=REPO), str(ws)], check=True)
        git(ws, "checkout", "-q", "-b", "bench")
        shutil.rmtree(ws / "tests" / "coding_bench", ignore_errors=True)  # never let her see the graders
        git(ws, "add", "-A")
        git(ws, "commit", "-q", "-m", "bench start")
    else:
        if "copy" in src:
            ws.mkdir(parents=True)
            for name in src.get("only") or os.listdir(src["copy"]):
                s = Path(src["copy"]) / name
                (shutil.copytree if s.is_dir() else shutil.copy)(s, ws / name)
        else:  # its own fixture, or another task's ("fixture": "../other_task/fixture")
            shutil.copytree(task_dir / spec.get("fixture", "fixture"), ws)
        for cmd in spec.get("generate", []):  # files the task needs that are too big to keep in the repo (ignored by git)
            subprocess.run(fill(cmd, ws=ws, task=task_dir), cwd=ws, check=True, timeout=600)
        git(ws, "init", "-q")
        git(ws, "-c", "user.name=bench", "-c", "user.email=bench@localhost", "add", "-A")
        git(ws, "-c", "user.name=bench", "-c", "user.email=bench@localhost", "commit", "-q", "-m", "bench start")
    for cmd in spec.get("prepare", []):
        r = subprocess.run(fill(cmd, ws=ws, ubt=UBT, task=task_dir), cwd=ws, capture_output=True, text=True, timeout=1800)
        if r.returncode != 0:
            raise RuntimeError(f"prepare failed: {cmd}\n{(r.stdout + r.stderr)[-800:]}")
    # anything prepare built stays out of git's way
    (ws / ".git" / "info").mkdir(parents=True, exist_ok=True)
    with open(ws / ".git" / "info" / "exclude", "a") as f:
        f.write("\ntarget/\nBinaries/\nIntermediate/\nSaved/\nDerivedDataCache/\n.vs/\n.godot/\n.bench_done\n")


ASKS = re.compile(r"(\?\s*$|go ahead|shall i|should i|want me to|would you like|let me know|proceed|confirm)", re.I)


def run_task(app, name, out, args):
    task_dir = HERE / "tasks" / name
    spec = json.loads((task_dir / "task.json").read_text(encoding="utf-8"))
    ws = Path(out) / "ws" / name
    t_prep = time.time()
    prepare(task_dir, spec, ws)
    prep_s = time.time() - t_prep
    app.post("/api/conversations", {})
    app.post("/api/workspace", {"path": str(ws)})
    log = open(Path(out) / f"{name}.events.jsonl", "w", encoding="utf-8")
    tools, replies, confirms, stats_all, errors = [], [], 0, [], []
    script = list(spec.get("turns") or [spec["prompt"]])  # a multi-turn task says every message itself: no confirms
    per_turn, summaries = [], {}
    cards = []  # approval cards the app still asks about in auto mode (destructive commands): answered "once", counted
    text = script.pop(0)
    t0 = time.time()
    while True:
        def on(ev):
            log.write(json.dumps(ev) + "\n")
            if ev.get("type") == "approval":
                cards.append(ev.get("summary", ""))
                try:
                    app.post(f"/api/approvals/{ev['id']}", {"choice": "once"})
                except Exception as e:
                    errors.append(f"couldn't answer an approval: {e}")
        remaining = max(60, args.timeout - (time.time() - t0))
        evs = app.chat(text, remaining, on)
        this_turn = []
        for ev in evs:
            if ev.get("type") == "tool" and ev.get("phase") == "start":
                summaries[ev.get("id")] = ev.get("summary") or ""
            if ev.get("type") == "tool" and ev.get("phase") == "end":
                t = {"name": ev.get("name"), "ok": ev.get("ok"), "ms": ev.get("ms"), "summary": summaries.get(ev.get("id"), ""), "out": str(ev.get("output", ""))[:300]}
                tools.append(t)
                this_turn.append(t)
            if ev.get("type") == "done" and ev.get("reply") is not None:
                replies.append(ev.get("reply") or "")
                stats_all.append(ev.get("stats"))
            if ev.get("type") in ("error", "bench_timeout"):
                errors.append(ev.get("message") or ev["type"])
        changed = bool(git(ws, "status", "--porcelain").stdout.strip())
        last = replies[-1] if replies else ""
        per_turn.append(this_turn)
        if errors or time.time() - t0 > args.timeout:
            break
        if spec.get("turns"):
            if not script:
                break
            text = script.pop(0)
            continue
        if confirms >= args.confirms:
            break
        if not changed and ASKS.search(last.strip()[-400:]):
            confirms += 1
            text = "Yes, go ahead."
            continue
        break
    wall = time.time() - t0
    log.close()
    (ws / ".bench_done").touch()  # tells snapper.py to stop
    (Path(out) / f"{name}.turns.json").write_text(json.dumps(per_turn, indent=1), encoding="utf-8")
    grade_cmd = fill(spec["grade"], bench=HERE, ws=ws, task=task_dir)
    g = subprocess.run(grade_cmd, capture_output=True, text=True, timeout=3000, encoding="utf-8", errors="replace")
    try:
        verdict = json.loads(g.stdout.strip().splitlines()[-1])
    except Exception:
        verdict = {"passed": 0, "total": 1, "checks": [{"name": "grader ran", "ok": False, "detail": (g.stdout + g.stderr)[-800:]}]}
    for cmd in spec.get("teardown", []):  # e.g. close the editor the task opened
        subprocess.run(fill(cmd, ws=ws, task=task_dir), capture_output=True, timeout=300)
    by_name = {}
    for t in tools:
        k = t["name"]
        by_name.setdefault(k, [0, 0])
        by_name[k][0 if t["ok"] else 1] += 1
    return {
        "task": name, "title": spec.get("title", name), "seconds": round(wall), "prepare_seconds": round(prep_s),
        "passed": verdict["passed"], "total": verdict["total"], "score": round(verdict["passed"] / max(1, verdict["total"]), 3),
        "confirms": confirms, "approval_cards": cards, "tool_calls": len(tools), "tool_failures": sum(1 for t in tools if not t["ok"]),
        "tools": by_name, "errors": errors, "last_reply": (replies[-1] if replies else "")[-1500:],
        "failed_tools": [t for t in tools if not t["ok"]][:12], "calls_per_turn": [len(t) for t in per_turn], "checks": verdict["checks"], "stats": stats_all,
        "diff_stat": git(ws, "diff", "--stat", "HEAD").stdout[-1500:] + git(ws, "status", "--porcelain").stdout[-800:],
    }


def report(results, meta, out):
    (Path(out) / "results.json").write_text(json.dumps({"meta": meta, "results": results}, indent=2), encoding="utf-8")
    lines = [f"# Coding bench: {meta['label']}", "", f"Model: {meta['model']}  ", f"Character dials from: {meta['character']} (thinking: {meta['reasoning']})  ",
             f"Work rules: {meta['work']}", "", "| Task | Score | Time | Tool calls (failed) | Confirms | Cards | Notes |", "|---|---|---|---|---|---|---|"]
    tot_p = tot_t = 0
    for r in results:
        tot_p += r["passed"]; tot_t += r["total"]
        notes = "; ".join(c["name"] for c in r["checks"] if not c["ok"])[:160] or "all checks pass"
        if r["errors"]:
            notes = f"ERROR {r['errors'][0][:80]}; " + notes
        lines.append(f"| {r['title']} | {r['passed']}/{r['total']} | {r['seconds'] // 60}m{r['seconds'] % 60:02d}s | {r['tool_calls']} ({r['tool_failures']}) | {r['confirms']} | {len(r.get('approval_cards', []))} | {notes} |")
    lines += ["", f"**Total: {tot_p}/{tot_t} checks ({100 * tot_p / max(1, tot_t):.0f}%), {sum(1 for r in results if r['passed'] == r['total'])}/{len(results)} tasks fully solved.**"]
    (Path(out) / "results.md").write_text("\n".join(lines) + "\n", encoding="utf-8")
    print("\n".join(lines))


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--exe", default=str(REPO / "target" / "release" / "lumilite.exe"))
    ap.add_argument("--out", required=True)
    ap.add_argument("--tasks", default="")
    ap.add_argument("--data", default=r"C:\LumiNite-Sandbox\Data", help="your real data folder (read only)")
    ap.add_argument("--character", default="lumi")
    ap.add_argument("--reasoning", default="", help="override the character's thinking level (off/on/low/medium/high)")
    ap.add_argument("--set", action="append", default=[], help="settings override, e.g. work.plan_first=false")
    ap.add_argument("--confirms", type=int, default=2)
    ap.add_argument("--timeout", type=int, default=2400, help="seconds per task")
    ap.add_argument("--label", default="run")
    args = ap.parse_args()
    names = [n for n in args.tasks.split(",") if n] or sorted(p.name for p in (HERE / "tasks").iterdir() if (p / "task.json").is_file())
    overrides = {}
    for s in args.set:
        k, v = s.split("=", 1)
        overrides[k] = json.loads(v) if v in ("true", "false") or v.replace(".", "").isdigit() else v
    # programs the tasks connect to (Unreal's editor): added to the scratch app's Connections
    servers = [json.loads((HERE / "tasks" / n / "task.json").read_text(encoding="utf-8")).get("mcp") for n in names]
    servers = [s for s in servers if s]
    if servers:
        overrides["mcp.servers"] = list({s["id"]: s for s in servers}.values())
    out = Path(args.out)
    out.mkdir(parents=True, exist_ok=True)
    app = App(args.exe, out / "home", args.data, args.character, args.reasoning, overrides)
    try:
        server = app.start()
    except BaseException:
        app.stop()  # don't leave the scratch app running when the model never came up
        raise
    st = json.loads((app.data / "settings.json").read_text(encoding="utf-8"))
    meta = {"label": args.label, "model": f"{server.get('name') or server.get('model')} ({server.get('engine', '')})",
            "character": args.character, "reasoning": app.character.get("provider", {}).get("reasoning", ""),
            "work": {k: st.get("work", {}).get(k) for k in ("plan_first", "narrate", "test_after")}, "started": time.strftime("%Y-%m-%d %H:%M")}
    results = []
    progress("-t", len(names))
    try:
        for i, name in enumerate(names):
            print(f"[{i + 1}/{len(names)}] {name} ...", flush=True)
            progress(f"{i}/{len(names)}", name)
            try:
                r = run_task(app, name, out, args)
            except Exception as e:  # a broken task shouldn't lose the others
                r = {"task": name, "title": name, "seconds": 0, "prepare_seconds": 0, "passed": 0, "total": 1, "score": 0, "confirms": 0,
                     "tool_calls": 0, "tool_failures": 0, "tools": {}, "errors": [f"bench: {e}"], "last_reply": "", "failed_tools": [], "checks": [], "stats": [], "diff_stat": ""}
            print(f"    {r['passed']}/{r['total']} in {r['seconds']}s, {r['tool_calls']} tool calls, {r['confirms']} confirms", flush=True)
            results.append(r)
            report(results, meta, out)
        progress("done")
    finally:
        app.stop()


if __name__ == "__main__":
    main()
