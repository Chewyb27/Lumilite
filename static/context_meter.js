// The chat's context meter: how much of the model's context window the conversation fills, live while a reply is
// being worked on, with a Compact button that summarizes the older messages (agent.rs compact; GET /api/context,
// POST /api/context/compact). Long conversations are also compacted automatically before a turn, shown in the chat.

import { get, post, toast } from "./api.js";

// The speeds beside the meter, in tokens per second: `write` for the answer, `read` for the last text of some size the
// model read anew ({tps, tokens}; null: none yet). `local`: the server measures its reading, so say when it has yet to.
export function speedText({ write, read, final, exact, local }) {
  const num = (v) => (v >= 100 ? Math.round(v).toLocaleString("en-US") : v.toFixed(1));
  const text = (read ? `Read ${num(read.tps)} · ` : local ? "Read – · " : "") + (read || local ? "Write " : "") + `${num(write)} tok/s`;
  const reading = read
    ? `Reading: ${num(read.tps)} tokens per second, the last time it read ${read.tokens.toLocaleString("en-US")} new tokens (measured by the model server).`
    : local ? "Reading: shown once the model reads at least 256 new tokens. What it still remembers isn't read again." : "";
  const writing = final
    ? `Writing: the last answer came at ${num(write)} tokens per second${exact ? " (measured by the model server)" : " (estimated from what streamed in)"}.`
    : `Writing: about ${num(write)} tokens per second right now.`;
  return { text, title: reading ? `${reading}\n${writing}` : writing };
}

const fmt = (n) => (n >= 1000 ? `${(n / 1000).toFixed(n >= 100000 ? 0 : 1)}K` : String(n));

export function createContextMeter(root, { isBusy }) {
  const bar = root.querySelector(".ctx-bar i");
  const label = root.querySelector(".ctx-label");
  const btn = root.querySelector(".ctx-compact");
  let info = { used: 0, limit: 0, summarized: 0, compactable: false };

  function draw(used = info.used) {
    if (!info.limit) { root.hidden = true; return; }
    root.hidden = false;
    const pct = Math.min(100, Math.round((used / info.limit) * 100));
    bar.style.width = `${pct}%`;
    root.dataset.level = pct >= 90 ? "full" : pct >= 75 ? "high" : "ok";
    label.textContent = `${fmt(used)} / ${fmt(info.limit)}`;
    root.title = `Context: about ${used.toLocaleString()} of ${info.limit.toLocaleString()} tokens (${pct}%).`
      + (info.summarized ? ` ${info.summarized} earlier messages are summarized.` : "")
      + " Long conversations are compacted automatically at 75%.";
    btn.disabled = !info.compactable || isBusy();
  }

  async function refresh() {
    try { info = await get("/api/context"); } catch { return; }
    draw();
  }

  btn.addEventListener("click", async () => {
    if (isBusy()) return;
    btn.disabled = true;
    const was = btn.textContent;
    btn.textContent = "Compacting…";
    try {
      const before = info.used;
      info = await post("/api/context/compact");
      toast(`Compacted: about ${fmt(before)} → ${fmt(info.used)} tokens. Older messages are summarized for the model; you can still scroll back to them.`, 7000);
    } catch (e) { toast(e.message, 8000); }
    btn.textContent = was;
    draw();
  });

  // How fast the model reads and writes. Writing is live while it streams, then the last answer's average; reading comes
  // with the end of an answer (agent.rs "rate" events; exact when the local server measured it itself).
  const speedEl = root.querySelector(".ctx-speed");
  let read = null, local = false;
  function speed(ev) {
    if (!speedEl || !(ev.tps > 0)) return;
    if (ev.final) {
      local = !!ev.exact;
      if (ev.read_tps > 0) read = { tps: ev.read_tps, tokens: ev.read_tokens || 0 };
      else if (!local) read = null;       // another model answered: the old one's reading speed says nothing about it
    }
    const t = speedText({ write: ev.tps, read, final: !!ev.final, exact: !!ev.exact, local });
    speedEl.hidden = false;
    speedEl.textContent = t.text;
    speedEl.title = t.title;
    speedEl.classList.toggle("live", !ev.final);
  }

  return {
    refresh,
    speed,
    // during a turn: the request's size as it grows (tool results included)
    live(tokens, limit) {
      if (limit) info.limit = limit;
      if (tokens) draw(tokens);
      btn.disabled = true;
    },
  };
}
