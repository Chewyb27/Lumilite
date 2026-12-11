# Coding bench

Graded coding tasks for Lumilite's built-in agent, on whatever model the app runs. A scratch copy of Lumilite
(`--serve`, its own data folder) adopts the Strata server your installed app already has running, takes your
settings and a character's coding dials, works each task in a fresh git workspace, and a hidden grader scores it.

    cargo build --release
    python tests/coding_bench/bench.py --out C:/LumiNite-Sandbox/bench/run1 --label "what changed"
    python tests/coding_bench/bench.py --out ... --reasoning on --tasks unreal_cpp,own_code

Results: `<out>/results.md`, `results.json`, and `<task>.events.jsonl` (every tool call) per task.
The runner answers "Yes, go ahead." when she stops to ask before changing anything (column *Confirms*) and
approves cards the app still raises in auto mode (column *Cards*). Kill-only shutdown: a clean exit of the scratch
app would stop the real app's Strata server.

| Task | What it checks |
|---|---|
| py_bugfix | three bugs in one module, hidden edge-case tests |
| py_feature | due dates across two files, backwards-compatible JSON, stable numbering, her own tests |
| web_tool | a page from scratch, driven in headless Chrome (live update, errors, recovery) |
| node_cli | a CSV stats CLI with no packages: quoting, CRLF, missing file, node:test |
| own_code | Lumilite's own Rust (`list_dir` truncation note) + hidden cargo tests |
| unreal_cpp | a Blueprint actor component in QuadJumper, compiled with UBT |
| debug_crash | a crashing log report: blank/comment lines, seconds, UTF-16 and Latin-1 files |

## 2026-12-11, Qwen4 35B-A3B UD-IQ3_XXS on Strata, Lumi's dials and work rules

| Run | Checks | Tasks fully solved | Stopped to ask |
|---|---|---|---|
| Baseline (build-68), thinking off | 54/60 | 4/7 | 4 tasks |
| After fixes, thinking off | 58/60 | 5/7 | 0 |
| After fixes, thinking on | 59/60 | 6/7 | 0 |

Every task took 0.5 to 2 minutes after the fixes. What the baseline exposed: `edit_file` never matched on CRLF
checkouts (she fell back to Python patch scripts), `screenshot` refused `file:///` workspace pages, the balanced
Second-guessing dial confirmed before every change, and a "fix" rewrote a whole file and lost its output format.
Left: the bug fix returns `18.0` instead of `18` in both runs (a float slipped through ceiling division).
