// The chat's context meter: how much of the model's context window the conversation fills, live while a reply is
// being worked on, with a Compact button that summarizes the older messages (agent.rs compact; GET /api/context,
// POST /api/context/compact). Long conversations are also compacted automatically before a turn, shown in the chat.

import { get, post, toast } from "./api.js";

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

  // How fast the model writes, in tokens per second: live while it streams, then the last answer's average
  // (agent.rs Speed, "rate" events; exact when the local server measured it itself).
  const speedEl = root.querySelector(".ctx-speed");
  function speed(tps, final = false, exact = false) {
    if (!speedEl || !(tps > 0)) return;
    const n = tps >= 100 ? Math.round(tps) : tps.toFixed(1);
    speedEl.hidden = false;
    speedEl.textContent = `${n} tok/s`;
    speedEl.classList.toggle("live", !final);
    speedEl.title = final
      ? `The last answer came at ${n} tokens per second${exact ? " (measured by the model server)" : " (estimated from what streamed in)"}.`
      : `Writing at about ${n} tokens per second right now.`;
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
