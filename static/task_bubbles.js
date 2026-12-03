// Task bubbles: one chat bubble per thing the agent is waiting on or doing (reading, thinking, writing a tool call,
// running a tool, looking at an image, compacting). While it runs the bubble has a progress bar and a clock; when it
// ends the bar goes and the bubble keeps what was done, the result and the time taken. (Ported from Lumi.)
//
// Progress is honest about what's known. No model or tool says "40% done", so:
//   * with a typical duration for this kind of task (this PC's past runs, kept by the app), the bar fills towards it
//     and says "about Xs left"; past it, "taking longer than usual". The bar never fills before the task really
//     ends, and is striped to mark it as an estimate;
//   * with no history yet, the bar is an indeterminate shimmer with the elapsed time.
// The ticker reads everything from data attributes, so a re-render never loses a running clock.

import { get, post } from "./api.js";

const KEEP = 15;          // samples per kind of task
const MIN_SAMPLES = 2;    // fewer than this: no estimate, just the elapsed time
const CAP = 0.95;         // an estimate never fills the bar

// ---------------------------------------------------------------- pure helpers

export function median(values) {
  const v = values.filter((x) => Number.isFinite(x) && x >= 0).sort((a, b) => a - b);
  if (!v.length) return null;
  const mid = Math.floor(v.length / 2);
  return v.length % 2 ? v[mid] : (v[mid - 1] + v[mid]) / 2;
}

export function estimateMs(samples) {
  return samples && samples.length >= MIN_SAMPLES ? median(samples) : null;
}

export function fmtDuration(ms) {
  const s = Math.max(0, Math.round(ms / 1000));
  if (s < 60) return `${s}s`;
  const m = Math.floor(s / 60), r = s % 60;
  if (m < 60) return r ? `${m}m ${r}s` : `${m}m`;
  return `${Math.floor(m / 60)}h ${m % 60}m`;
}

/** What the bar and the time line show at `elapsedMs`: {fraction|null, text, over}. */
export function progressView(elapsedMs, expectedMs) {
  const el = fmtDuration(elapsedMs);
  if (!expectedMs) return { fraction: null, text: el, over: false };
  if (elapsedMs < expectedMs) {
    const left = expectedMs - elapsedMs;
    return { fraction: Math.min(CAP, elapsedMs / expectedMs), over: false,
      text: `${el} · ${left < 1500 ? "almost done" : `about ${fmtDuration(left)} left`} (est.)` };
  }
  return { fraction: CAP, over: true, text: `${el} · longer than usual (usually ${fmtDuration(expectedMs)})` };
}

// ---------------------------------------------------------------- duration history (kept by the app, per PC)

let store = {};
export async function loadDurations() {
  try { store = (await get("/api/task-times")) || {}; } catch { store = {}; }
}
export function samplesFor(key) { return (store[key] || []).slice(); }
export function recordDuration(key, ms) {
  if (!key || !Number.isFinite(ms) || ms < 0) return;
  store[key] = [...(store[key] || []), Math.round(ms)].slice(-KEEP);
  post("/api/task-times", { key, ms: Math.round(ms) }).catch(() => {});
}

// ---------------------------------------------------------------- bubbles

function el(tag, cls, text) {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text != null) e.textContent = text;
  return e;
}

/**
 * Start a bubble in `container`. Returns a handle:
 *   update({label, detail, icon})            change what it says
 *   finish({result, ok = true, label, durationMs, output})   remove the bar, keep the label, result and time taken;
 *                                            `output` (long text) goes in a fold-out under the result
 * opts: {label, detail, icon, estimateKey, expectedMs, startedAt, className}
 */
export function startTask(container, opts = {}) {
  const startedAt = opts.startedAt || Date.now();
  const expected = opts.expectedMs || estimateMs(samplesFor(opts.estimateKey));
  const root = el("div", `tb-task running ${opts.className || ""}`.trim());
  root.dataset.start = String(startedAt);
  if (expected) root.dataset.expected = String(Math.round(expected));
  const head = el("div", "tb-head");
  const icon = el("span", "tb-icon", opts.icon || "⏳");
  const label = el("span", "tb-label", opts.label || "Working");
  head.append(icon, label);
  const detail = el("div", "tb-detail", opts.detail || "");
  detail.hidden = !opts.detail;
  const bar = el("div", `tb-bar${expected ? "" : " tb-indeterminate"}`);
  bar.setAttribute("role", "progressbar");
  bar.setAttribute("aria-label", opts.label || "Working");
  bar.appendChild(el("div", "tb-fill"));
  const time = el("div", "tb-time", "0s");
  root.append(head, detail, bar, time);
  container.appendChild(root);
  tickOne(root);
  ensureTicker();

  let done = false;
  return {
    el: root,
    get done() { return done; },
    get label() { return label.textContent; },
    update(u = {}) {
      if (done) return;
      if (u.label != null) { label.textContent = u.label; bar.setAttribute("aria-label", u.label); }
      if (u.detail != null) { detail.textContent = u.detail; detail.hidden = !u.detail; }
      if (u.icon != null) icon.textContent = u.icon;
      tickOne(root);
    },
    finish(f = {}) {
      if (done) return;
      done = true;
      const took = f.durationMs != null ? f.durationMs : Date.now() - startedAt;
      if (f.ok !== false && opts.estimateKey && !f.noRecord) recordDuration(opts.estimateKey, took);
      root.classList.remove("running");
      root.classList.add(f.ok === false ? "failed" : "finished");
      delete root.dataset.start;
      bar.remove();
      icon.textContent = f.ok === false ? "✗" : (f.icon || "✓");
      if (f.label) label.textContent = f.label;
      time.textContent = `took ${fmtDuration(took)}`;
      if (f.result) root.insertBefore(el("div", "tb-result", f.result), time);
      if (f.output && f.output !== f.result) {
        const d = el("details", "tb-output");
        d.append(el("summary", null, "Full output"), el("pre", null, f.output));
        root.insertBefore(d, time);
      }
      if (!detail.textContent) detail.hidden = true;
    },
  };
}

function tickOne(root) {
  const start = Number(root.dataset.start);
  if (!start) return;
  const view = progressView(Date.now() - start, Number(root.dataset.expected) || null);
  const fill = root.querySelector(".tb-fill");
  if (fill && view.fraction != null) fill.style.width = `${(view.fraction * 100).toFixed(1)}%`;
  root.classList.toggle("tb-over", view.over);
  const time = root.querySelector(".tb-time");
  if (time) time.textContent = view.text;
}

let ticker = null;
function ensureTicker() {
  if (ticker) return;
  ticker = setInterval(() => {
    const live = document.querySelectorAll(".tb-task.running[data-start]");
    if (!live.length) { clearInterval(ticker); ticker = null; return; }
    live.forEach(tickOne);
  }, 1000);
}

/** A finished bubble from fixed facts (reloaded history): nothing is recorded, the duration is already known. */
export function renderFinishedTask(container, opts) {
  const t = startTask(container, { ...opts, estimateKey: null });
  t.finish({ ...opts.finish, noRecord: true });
  return t.el;
}

// ---------------------------------------------------------------- what the agent's tools read as

const TOOL_VERBS = {
  read_file: "Reading a file", read_upload: "Reading an attachment", list_dir: "Looking in a folder", glob: "Finding files",
  search: "Searching the code", write_file: "Writing a file", edit_file: "Editing a file", delete_file: "Deleting a file",
  run_command: "Running a command", git_status: "Checking git status", git_diff: "Reading the diff", git_log: "Reading the history",
  git_commit: "Committing", git_branch: "Working with branches", git_merge: "Merging", git_push: "Pushing",
  remember: "Remembering something", recall: "Recalling", screenshot: "Taking a screenshot", look: "Looking at the image", compact_context: "Compacting the conversation", read_page: "Reading a web page",
  terminal: "Running a command", execute_code: "Running code", patch: "Editing a file", search_files: "Searching files",
  web_search: "Searching the web", web_extract: "Reading a web page", vision_analyze: "Looking at an image",
  // Unreal Engine's editor tools (MCP)
  list_toolsets: "Looking up editor tools", describe_toolsets: "Reading about editor tools", describe_tools: "Reading about editor tools", call_tool: "Working in the editor",
};

export function toolLabel(name, summary) {
  const short = String(name || "tool").replace(/^mcp__[^_]+__/, "");
  const verb = TOOL_VERBS[short] || `Using ${short.replace(/_/g, " ")}`;
  // the summary starts with a verb of its own ("write hello.txt", "run: npm test"): keep what follows
  const what = String(summary || "").replace(/^(Hermes:\s*\S+\s*|run:\s*|read |write |edit |delete |recall |remember:\s*|screenshot |commit:\s*|merge |push to |branch )/i, "");
  return { label: verb, detail: what && what !== short ? what.slice(0, 200) : "" };
}

/** The first meaningful line of a tool's output, and whether it failed. */
export function resultLine(output, ok) {
  const text = String(output || "").replace(/\r\n/g, "\n").trim();
  let lines = text.split("\n").filter((l) => l.trim());
  // run_command reports "exit code N" first: say it plainly, then the first line of output
  const m = /^exit code (-?\d+)/.exec(lines[0] || "");
  if (m) {
    const rest = lines.slice(1).find((l) => l.trim() && l.trim() !== "[stderr]") || "";
    const head = m[1] === "0" ? "finished" : `exit ${m[1]}`;
    return { text: rest ? `${head} · ${rest.slice(0, 160)}` : head, ok: ok !== false && m[1] === "0" };
  }
  const first = (lines[0] || (ok === false ? "failed" : "done")).replace(/^(Not done|Failed):\s*/, "");
  return { text: first.length > 180 ? `${first.slice(0, 180)}…` : first, ok: ok !== false };
}
