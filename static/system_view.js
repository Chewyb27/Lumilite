// The System tab: processor, memory, graphics card, video memory and disk over the last five minutes, each area split
// by program so a slow moment can be traced to whatever was using it. Readings come from /api/sysmon (sysmon.rs),
// one a second, only while this tab is showing; the charts are redrawn when a reading arrives, not every frame.

import { get, esc } from "./api.js";

// Eight categorical hues spread round the colour wheel (blue, orange, teal, red, purple, gold, pink, green), stepped
// for the dark background and checked for colour-blind separation between neighbours. Assigned in this order and
// never cycled: a program keeps its colour on every chart while it stays on screen; past eight, programs fold into
// "Other programs".
const HUES = ["#3a86f0", "#e66a22", "#1fa8b8", "#e5484d", "#9466e8", "#b98a0a", "#e0488f", "#2fa84a"];
const OTHER = "Other programs", UNSEEN = "Windows & unlisted";
// What no single program holds (sysmon.rs names these), drawn muted at the bottom so the hues stay with programs.
const PAGED = "Kernel paged pool", NONPAGED = "Kernel nonpaged pool", CACHE = "File cache", SHARED = "Shared & driver memory";
const SYSTEM = [PAGED, NONPAGED, CACHE, SHARED, UNSEEN];      // bottom to top
// Windows' own parts get muted tints (not more greys) so they read as background but stay tellable apart.
const GREY = { [OTHER]: "#5b6573", [UNSEEN]: "#3a414c", [PAGED]: "#4f7a88", [NONPAGED]: "#76628f", [CACHE]: "#857a4e", [SHARED]: "#8a5e66" };
// the muted bands' outlines a step lighter than their fill, so they read as lines
const mixGrey = (h) => "#" + [1, 3, 5].map((i) => Math.min(255, parseInt(h.slice(i, i + 2), 16) + 40).toString(16).padStart(2, "0")).join("");
const FIXED = new Set([OTHER, ...SYSTEM]);
const NAMED = 6;            // programs named on each chart; the rest are "Other programs"
const GAP_S = 3.5;          // readings further apart than this are drawn as a break, not joined

const fmtPct = (v) => (v < 10 ? v.toFixed(1) : Math.round(v)) + "%";
const fmtMB = (v) => (v >= 1024 ? (v / 1024).toFixed(1) + " GB" : Math.round(v) + " MB");
const fmtGB = (v) => (v >= 1000 ? (v / 1000).toFixed(2) + " TB" : (v < 10 ? v.toFixed(1) : Math.round(v)) + " GB");
const fmtRate = (v) => (v < 10 ? v.toFixed(1) : Math.round(v)) + " MB/s";

const CHARTS = [
  { key: "cpu", title: "Processor", fmt: fmtPct, max: () => 100,
    now: (s) => fmtPct(s.cpu.total) },
  { key: "ram", title: "Memory", fmt: fmtMB, max: (s) => s.ram.total,
    now: (s) => `${fmtMB(s.ram.used)} of ${fmtMB(s.ram.total)}`,
    note: `Each program's private memory. The muted bands at the bottom are Windows: the kernel's paged pool (file and registry bookkeeping), nonpaged pool (drivers), the file cache, and memory programs share (DLLs, mapped files) or drivers lock for devices.` },
  { key: "gpu", title: "Graphics card", fmt: fmtPct, max: () => 100,
    now: (s) => fmtPct(s.gpu.total),
    note: "Each program's busiest engine (3D, video, compute...), as Task Manager counts it." },
  { key: "vram", title: "Video memory", fmt: fmtMB, max: (s, peak) => s.vram.total || niceCeil(peak, 1024),
    now: (s) => s.vram.total ? `${fmtMB(s.vram.used)} of ${fmtMB(s.vram.total)}` : fmtMB(s.vram.used) },
  { key: "disk", title: "Disk", fmt: fmtRate, max: (s, peak) => niceCeil(peak, 1),
    now: (s) => (s.disk.busy != null ? `busy ${fmtPct(s.disk.busy)} · ` : "") + fmtRate(s.disk.rate),
    note: "Read and write by each program (this counts some network and device traffic too)." },
];

function niceCeil(v, floor) {
  v = Math.max(v, floor);
  const p = 10 ** Math.floor(Math.log10(v)), m = v / p;
  return (m <= 1 ? 1 : m <= 2 ? 2 : m <= 5 ? 5 : 10) * p;
}

export function createSystemView(el) {
  el.innerHTML = `<div class="sys-scroll">
      <div class="sys-charts"></div>
      <div class="sys-drives"></div>
      <div class="sys-table-wrap"><div class="sys-sub">Right now, by program</div><table class="sys-table"></table></div>
    </div>`;
  const chartsEl = el.querySelector(".sys-charts");
  const charts = CHARTS.map((c) => {
    const card = document.createElement("div");
    card.className = "sys-chart";
    card.innerHTML = `<div class="sys-head"><b>${c.title}</b><span class="sys-now"></span></div>
      <div class="sys-plot"><canvas></canvas><div class="sys-tip" hidden></div></div>
      <div class="sys-legend"></div>${c.note ? `<div class="sys-note">${esc(c.note)}</div>` : ""}`;
    chartsEl.appendChild(card);
    const chart = { ...c, card, canvas: card.querySelector("canvas"), tip: card.querySelector(".sys-tip"),
      legend: card.querySelector(".sys-legend"), nowEl: card.querySelector(".sys-now"), hover: null, layers: [] };
    chart.canvas.addEventListener("mousemove", (e) => { chart.hover = e.offsetX; draw(chart); });
    chart.canvas.addEventListener("mouseleave", () => { chart.hover = null; draw(chart); });
    return chart;
  });

  let samples = [], seq = 0, timer = null, showing = false, keep = 300, sortKey = "cpu", busy = false;
  const slots = new Map();      // program -> colour slot, kept while the program is on any chart

  async function poll() {
    if (busy) return;
    busy = true;
    try {
      const r = await get(`/api/sysmon?since=${seq}`);
      if (r.seq < seq) samples = [];          // the app was restarted
      seq = r.seq; keep = r.keep || keep;
      if (!r.supported) { chartsEl.innerHTML = `<p class="empty">This only works on Windows.</p>`; return; }
      for (const s of r.samples) {
        for (const c of CHARTS) if (s[c.key]) s[c.key].map = new Map(s[c.key].by);
        samples.push(s);
      }
      if (samples.length > keep) samples.splice(0, samples.length - keep);
      drives(r.drives || []);
      if (r.samples.length) render();
    } catch { /* the next tick tries again */ }
    finally { busy = false; }
  }

  // Which programs each chart names: its biggest over the window. The eight colours go to the programs with the
  // largest share of any chart (so the one slowing things down is never lost in "Other"); a program keeps its colour
  // while it stays among those eight. The rest are folded into "Other programs".
  function pickLayers() {
    const score = new Map();
    const picks = charts.map((ch) => {
      const sum = new Map();
      for (const s of samples) for (const [n, v] of s[ch.key]?.map || []) if (!FIXED.has(n)) sum.set(n, (sum.get(n) || 0) + v);
      const last = samples.at(-1), peak = Math.max(...samples.map((s) => s[ch.key] ? [...s[ch.key].map.values()].reduce((a, b) => a + b, 0) : 0));
      const scale = (last?.[ch.key] && ch.max(last, peak)) || 1;
      const top = [...sum].sort((a, b) => b[1] - a[1]).slice(0, NAMED).filter(([, v]) => v > 0);
      for (const [n, v] of top) score.set(n, Math.max(score.get(n) || 0, v / samples.length / scale));
      return top.map(([n]) => n);
    });
    const best = new Set([...score].sort((a, b) => b[1] - a[1]).slice(0, HUES.length).map(([n]) => n));
    for (const n of [...slots.keys()]) if (!best.has(n)) slots.delete(n);
    const used = new Set(slots.values());
    for (const n of best) {
      if (slots.has(n)) continue;
      const free = HUES.findIndex((_, i) => !used.has(i));
      slots.set(n, free); used.add(free);
    }
    charts.forEach((ch, i) => {
      ch.layers = [...SYSTEM, ...picks[i].filter((n) => slots.has(n)), OTHER];   // bottom to top: biggest nearest the baseline
    });
  }

  const colorOf = (n) => GREY[n] || HUES[slots.get(n)];
  // legend keys look like the bands: a coloured outline around a see-through fill
  const swatch = (n) => { const c = colorOf(n), o = GREY[n] ? mixGrey(c) : c; return `border:1.5px solid ${o};background:${c}${GREY[n] ? "88" : "40"}`; };

  // A reading's values on this chart's layers; programs not named go into "Other programs".
  function valuesAt(ch, s) {
    const d = s[ch.key];
    if (!d) return null;
    const named = new Set(ch.layers);
    const out = new Map(ch.layers.map((n) => [n, 0]));
    for (const [n, v] of d.map) out.set(named.has(n) ? n : OTHER, out.get(named.has(n) ? n : OTHER) + v);
    return out;
  }

  function render() {
    pickLayers();
    const last = samples[samples.length - 1];
    for (const ch of charts) {
      const d = last[ch.key];
      ch.card.classList.toggle("off", !d);
      if (!d) { ch.nowEl.textContent = "not available on this PC"; ch.legend.innerHTML = ""; continue; }
      ch.nowEl.textContent = ch.now(last);
      const v = valuesAt(ch, last);
      ch.legend.innerHTML = [...ch.layers].reverse().filter((n) => !FIXED.has(n) || v.get(n) > 0)
        .map((n) => `<span class="sys-key"><i style="${swatch(n)}"></i>${esc(n)} <em>${ch.fmt(v.get(n))}</em></span>`).join("");
      draw(ch);
    }
    table(last);
  }

  function draw(ch) {
    const cv = ch.canvas, dpr = window.devicePixelRatio || 1;
    const w = cv.clientWidth, h = cv.clientHeight;
    if (!w || !h) return;
    if (cv.width !== Math.round(w * dpr) || cv.height !== Math.round(h * dpr)) { cv.width = Math.round(w * dpr); cv.height = Math.round(h * dpr); }
    const g = cv.getContext("2d");
    g.setTransform(dpr, 0, 0, dpr, 0, 0);
    g.clearRect(0, 0, w, h);
    const css = getComputedStyle(cv);
    const bg = css.getPropertyValue("--bg").trim() || "#080b10", line = css.getPropertyValue("--line").trim(), muted = css.getPropertyValue("--muted").trim();
    const pts = samples.filter((s) => s[ch.key]);
    if (!pts.length) return;
    const last = pts[pts.length - 1], tEnd = last.t, span = keep;
    const rows = pts.map((s) => ({ s, v: valuesAt(ch, s) }));
    const peak = Math.max(...rows.map((r) => [...r.v.values()].reduce((a, b) => a + b, 0)));
    const max = ch.max(last, peak) || 1;
    const padR = 62, plotW = w - padR, top = 4, plotH = h - top - 14;
    const X = (t) => plotW - ((tEnd - t) / span) * plotW, Y = (v) => top + plotH - Math.min(v / max, 1) * plotH;

    // recessive grid: baseline, half, full, labelled on the right
    g.font = "10.5px 'Segoe UI', system-ui, sans-serif"; g.fillStyle = muted; g.textBaseline = "middle";
    for (const f of [0, 0.5, 1]) {
      const y = Math.round(Y(max * f)) + 0.5;
      g.strokeStyle = line; g.lineWidth = 1; g.beginPath(); g.moveTo(0, y); g.lineTo(plotW, y); g.stroke();
      g.fillText(ch.fmt(max * f), plotW + 5, y);
    }
    g.strokeStyle = line; g.lineWidth = 1;
    for (let m = 1; m < span / 60; m++) { const x = Math.round(X(tEnd - m * 60)) + 0.5; g.beginPath(); g.moveTo(x, top); g.lineTo(x, top + plotH); g.stroke(); }
    g.strokeRect(0.5, top + 0.5, plotW - 1, plotH);
    g.textBaseline = "alphabetic";
    g.fillText(`${Math.round(span / 60)} min ago`, 2, h - 2);
    g.textAlign = "right"; g.fillText("now", plotW, h - 2); g.textAlign = "left";

    // stacked areas, one run of unbroken readings at a time
    const runs = [];
    for (const r of rows) {
      const prev = runs.at(-1)?.at(-1);
      if (prev && r.s.t - prev.s.t <= GAP_S) runs.at(-1).push(r); else runs.push([r]);
    }
    for (const run of runs) {
      if (run.length < 2) continue;
      const base = run.map(() => 0);
      for (const n of ch.layers) {
        const topv = run.map((r, i) => base[i] + (r.v.get(n) || 0));
        if (topv.some((v, i) => v > base[i])) {
          g.beginPath();
          run.forEach((r, i) => (i ? g.lineTo : g.moveTo).call(g, X(r.s.t), Y(topv[i])));
          for (let i = run.length - 1; i >= 0; i--) g.lineTo(X(run[i].s.t), Y(base[i]));
          g.closePath(); g.fillStyle = colorOf(n);
          // Task Manager style: a see-through fill under a strong outline along the band's top
          g.globalAlpha = GREY[n] ? 0.35 : 0.2; g.fill(); g.globalAlpha = 1;
          g.beginPath();
          run.forEach((r, i) => (i ? g.lineTo : g.moveTo).call(g, X(r.s.t), Y(topv[i])));
          g.strokeStyle = GREY[n] ? mixGrey(colorOf(n)) : colorOf(n); g.lineWidth = 1.5; g.lineJoin = "round"; g.stroke();
        }
        topv.forEach((v, i) => (base[i] = v));
      }
    }

    // hover: a line at the nearest reading and what each program was using then
    if (ch.hover == null || ch.hover > plotW) { ch.tip.hidden = true; return; }
    let best = rows[0];
    for (const r of rows) if (Math.abs(X(r.s.t) - ch.hover) < Math.abs(X(best.s.t) - ch.hover)) best = r;
    const x = Math.round(X(best.s.t)) + 0.5;
    g.strokeStyle = muted; g.lineWidth = 1; g.beginPath(); g.moveTo(x, top); g.lineTo(x, top + plotH); g.stroke();
    const ago = Math.round(tEnd - best.s.t);
    const d = best.s[ch.key];
    const shown = [...ch.layers].reverse().filter((n) => best.v.get(n) > 0);
    const folded = [...d.map].filter(([n]) => !ch.layers.includes(n) && n !== OTHER).slice(0, 4);
    ch.tip.innerHTML = `<div class="sys-tip-h">${ago ? `${ago} s ago` : "now"} · ${esc(ch.now(best.s))}</div>` +
      shown.map((n) => `<div><i style="${swatch(n)}"></i>${esc(n)}<em>${ch.fmt(best.v.get(n))}</em></div>` +
        (n === OTHER && folded.length ? folded.map(([fn, fv]) => `<div class="sys-tip-sub">${esc(fn)}<em>${ch.fmt(fv)}</em></div>`).join("") : "")).join("");
    ch.tip.hidden = false;
    const tw = ch.tip.offsetWidth;
    ch.tip.style.left = (x + 12 + tw > plotW ? Math.max(0, x - 12 - tw) : x + 12) + "px";
  }

  function drives(list) {
    el.querySelector(".sys-drives").innerHTML = list.length ? `<div class="sys-sub">Storage space</div>` + list.map((d) => {
      const pct = d.total_gb ? (d.used_gb / d.total_gb) * 100 : 0;
      return `<div class="sys-drive"><b>${esc(d.drive)}</b><span class="sys-bar"><span style="width:${pct.toFixed(1)}%" class="${pct > 90 ? "full" : ""}"></span></span>` +
        `<em>${fmtGB(d.used_gb)} of ${fmtGB(d.total_gb)} used · ${fmtGB(d.total_gb - d.used_gb)} free</em></div>`;
    }).join("") : "";
  }

  function table(s) {
    const cols = [["cpu", "Processor", fmtPct], ["ram", "Memory", fmtMB], ["gpu", "Graphics", fmtPct], ["vram", "Video mem", fmtMB], ["disk", "Disk", fmtRate]]
      .filter(([k]) => s[k]);
    const names = new Set();
    for (const [k] of cols) for (const [n] of s[k].map) if (!FIXED.has(n)) names.add(n);
    const rows = [...names].map((n) => ({ n, v: Object.fromEntries(cols.map(([k]) => [k, s[k].map.get(n)])) }))
      .sort((a, b) => (b.v[sortKey] || 0) - (a.v[sortKey] || 0)).slice(0, 15);
    const t = el.querySelector(".sys-table");
    t.innerHTML = `<thead><tr><th>Program</th>${cols.map(([k, label]) => `<th data-k="${k}" class="${k === sortKey ? "on" : ""}">${label}</th>`).join("")}</tr></thead>` +
      `<tbody>${rows.map((r) => `<tr><td>${slots.has(r.n) ? `<i style="${swatch(r.n)}"></i>` : `<i></i>`}${esc(r.n)}</td>` +
        cols.map(([k, , f]) => `<td>${r.v[k] != null ? f(r.v[k]) : "–"}</td>`).join("") + "</tr>").join("")}</tbody>`;
    t.querySelectorAll("th[data-k]").forEach((th) => th.addEventListener("click", () => { sortKey = th.dataset.k; table(s); }));
  }

  new ResizeObserver(() => { if (showing && samples.length) charts.forEach(draw); }).observe(chartsEl);
  const tick = () => { if (showing && !document.hidden) poll(); };

  return {
    show() {
      if (showing) return;
      showing = true; poll();
      timer = setInterval(tick, 1000);
    },
    hide() { showing = false; clearInterval(timer); timer = null; },
  };
}
