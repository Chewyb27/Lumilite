// Settings -> This PC, and the "This PC" stage of setup: what runs on this computer and what it costs.
//
// Bars at the top show the setup being chosen against the card's graphics memory, the PC's memory, and how fast the
// model and the voice would be (in words and bars, not tokens a second: those differ from PC to PC). Every choice
// that would go over a limit is greyed out with the reason, and the sliders stop where things stop fitting. The
// figures come from the server (local_plan.rs), which reads the card and memory as they are right now.

import { get, post, esc, toast } from "./api.js";
import { app } from "./app.js";

const q = (el, s) => el.querySelector(s);
const qa = (el, s) => [...el.querySelectorAll(s)];
const nm = () => esc(app.state?.settings?.name || "your AI");
const gb = (mib) => (mib / 1024).toFixed(1);
const CTX_STEPS = [4096, 8192, 16384, 32768, 65536, 131072, 262144];
const ctxLabel = (c) => (c >= 1024 ? `${Math.round(c / 1024)}K` : String(c));
const CACHES = [["q4_0", "Smallest (4-bit)"], ["q8_0", "Balanced (8-bit)"], ["f16", "Exact (16-bit, largest)"]];
const DEVICES = { gpu: ["Graphics card", "All of it on the card: fastest."],
  split: ["Card + memory", "Part of it in system memory: frees the card, slower."],
  cpu: ["Processor only", "No graphics card needed: slowest."] };
const SPEECH = [["auto", "Automatic", "On the card when there's room left, else the processor."],
  ["gpu", "Graphics card", "Fast: speaks as quickly as it writes."], ["cpu", "Processor", "Slower: short pauses between sentences."],
  ["off", "Off", "No speech engine at all."]];
const LOADS = [["auto", "Auto"], ["low_ram", "Low RAM"], ["mmap", "Memory-mapped"]];

export async function localConfigForm(el, st, { setup = false } = {}) {
  const saved = st.settings.local || {};
  const cfg = {
    model: saved.chat?.model || "", device: saved.chat?.device || "gpu", ctx: saved.chat?.ctx || 16384,
    cache: saved.chat?.cache || "q4_0", offload: saved.chat?.offload ?? 0, speech: saved.speech?.device || "auto",
    load: saved.chat?.load || "auto",
  };
  const voiceOn = st.settings.voice?.engine === "chatterbox";
  let plan = null, alt = {}, seq = 0, timer = null, poll = null, dirty = false, fitOffload = false;

  el.innerHTML = `
    <h3>What runs on this PC</h3>
    <p class="lead">${nm()} can think with a model running on this computer: free, private, and it works offline. Choose
      one, and where it and the voice run. The bars show what that setup takes from this PC right now, other programs
      included. Anything that wouldn't fit is greyed out, because a model that doesn't fit doesn't fail on Windows: it
      quietly spills into system memory and gets five to ten times slower.</p>
    <div class="lc-bars"></div>
    <div class="lc-warning bad-text" hidden></div>
    <div class="group-title">Chat model</div>
    <div class="lc-models"></div>
    <div class="lc-tune"></div>
    <div class="group-title">Voice</div>
    <div class="lc-speech"></div>
    <div class="lc-actions"></div>`;

  const query = (over = {}) => {
    const c = { ...cfg, ...over };
    return `/api/local/plan?model=${encodeURIComponent(c.model)}&device=${c.device}&ctx=${c.ctx}&cache=${c.cache}&offload=${c.offload}&speech=${c.speech}`;
  };

  // ---- the bars
  function stack(m, label, colors) {
    const total = Math.max(m.total, 1);
    const segs = m.parts.filter((p) => p.mib > 0).map((p) =>
      `<i class="seg" data-part="${p.id}" style="width:${(100 * p.mib / total).toFixed(2)}%;background:${colors[p.id]}" title="${esc(partName(p.id))}: ${gb(p.mib)} GB"></i>`).join("");
    const limitAt = (100 * m.limit / total).toFixed(2);
    const legend = m.parts.filter((p) => p.mib > 0).map((p) => `<span><i style="background:${colors[p.id]}"></i>${esc(partName(p.id))} ${gb(p.mib)}</span>`).join("");
    return `<div class="lc-bar${m.over ? " over" : ""}">
        <div class="lc-bar-head"><b>${label}</b><span class="${m.over ? "bad-text" : "hint"}">${m.over ? `${gb(m.used - m.limit)} GB over the limit · would use ${gb(m.used)} of ${gb(m.limit)} GB`
          : `${gb(m.limit - m.used)} GB free · would use ${gb(m.used)} of ${gb(m.limit)} GB`}</span></div>
        <div class="lc-track">${segs}<b class="lc-limit" style="left:${limitAt}%" title="The limit: the rest is kept free so nothing spills"></b></div>
        <div class="lc-legend">${legend}</div></div>`;
  }
  const partName = (id) => ({ other: "Other programs", chat: "Chat model", speech: "Voice" }[id] || id);
  function speedRow(label, bar, word, note) {
    return `<div class="lc-bar">
        <div class="lc-bar-head"><b>${label}</b><span class="hint">${esc(word || "--")}${note ? ` · ${esc(note)}` : ""}</span></div>
        <div class="lc-track speed"><i class="seg" style="width:${(100 * (bar || 0)).toFixed(1)}%"></i></div></div>`;
  }
  function renderBars() {
    const colors = { other: "color-mix(in srgb, var(--muted) 55%, var(--panel-2))", chat: "var(--accent)", speech: "var(--accent-2)" };
    const hw = plan.hw;
    const speechNote = !voiceOn ? (st.settings.voice?.engine === "fish" ? "in the cloud: takes nothing on this PC" : "voice is off") : plan.speech.device === "off" ? "" : (plan.speech.device === "gpu" ? "on the card" : "on the processor");
    q(el, ".lc-bars").innerHTML = `
      ${hw.vram_gb ? stack(plan.vram, `Graphics memory <span class="hint">${esc(hw.gpu.replace(/^NVIDIA (GeForce )?/, ""))}, ${hw.vram_gb} GB</span>`, colors) : `<p class="hint">No NVIDIA graphics card found: everything runs on the processor.</p>`}
      ${stack(plan.ram, `Memory <span class="hint">${hw.ram_gb} GB</span>`, colors)}
      <div class="lc-speeds">
        ${speedRow("Chat speed", plan.chat?.bar, plan.chat ? plan.chat.word : "no local model", plan.chat ? DEVICES[plan.chat.device][0].toLowerCase() : "")}
        ${speedRow("Voice", voiceOn ? plan.speech.bar : 0, voiceOn ? (plan.speech.word || "off") : "--", speechNote)}
      </div>
      <p class="hint lc-note">Speeds are estimates for comparing setups on this PC, not promises: they come from the card's and memory's speed.</p>`;
  }

  // ---- the model cards
  function renderModels() {
    const none = `<div class="level lc-model${cfg.model ? "" : " on"}" data-id="" role="button" tabindex="0"><b>None</b>
      <span>Use a model in the cloud, or a server you run yourself (Settings → Brain).</span></div>`;
    q(el, ".lc-models").innerHTML = none + plan.options.map((o) => {
      const any = o.modes.some((m) => m.fits);
      const why = any ? "" : "close other programs, or choose a smaller model";
      const modes = o.modes.map((m) => {
        const chosen = cfg.model === o.id && cfg.device === m.device;
        return `<button type="button" class="lc-mode${chosen ? " on" : ""}" data-id="${o.id}" data-device="${m.device}" ${m.fits ? "" : "disabled"}
            title="${esc(m.fits ? DEVICES[m.device][1] : `Doesn't fit: ${m.why}`)}">
            <span>${DEVICES[m.device][0]}</span>
            <span class="lc-mini"><i style="width:${(100 * (m.fits ? m.bar : 0)).toFixed(0)}%"></i></span>
            <span class="${m.fits ? "hint" : "bad-text lc-small"}">${m.fits ? esc(m.word) : esc(m.why)}</span></button>`;
      }).join("");
      return `<div class="level lc-model${cfg.model === o.id ? " on" : ""}${any ? "" : " off"}" data-id="${o.id}">
          <div class="row"><b>${esc(o.name)}</b>${o.installed ? (o.update_gb ? '<span class="lc-tag">update available</span>' : '<span class="lc-tag ok">downloaded</span>') : `<span class="lc-tag">${o.download_gb} GB download</span>`}
            ${o.moe ? '<span class="lc-tag">mixture of experts</span>' : ""}</div>
          <span>${esc(o.blurb)}</span>
          ${why ? `<p class="bad-text lc-why">None of its options fit right now: ${esc(why)}.</p>` : ""}
          <div class="lc-modes">${modes}</div></div>`;
    }).join("");
    const noneCard = q(el, '.lc-model[data-id=""]');
    const pickNone = () => { cfg.model = ""; changed(true); };
    noneCard.addEventListener("click", pickNone);
    noneCard.addEventListener("keydown", (e) => { if (e.key === "Enter" || e.key === " ") { e.preventDefault(); pickNone(); } });
    qa(el, ".lc-mode").forEach((b) => b.addEventListener("click", () => {
      const o = plan.options.find((x) => x.id === b.dataset.id);
      if (cfg.model !== o.id) cfg.ctx = Math.min(cfg.ctx, o.max_ctx) || o.default_ctx;
      cfg.model = o.id;
      cfg.device = b.dataset.device;
      // card + memory starts with as much on the card as fits: everything in memory first, then the fewest that fit
      if (cfg.device === "split") { cfg.offload = o.units; fitOffload = true; }
      changed(true);
    }));
  }

  // ---- context, cache, offload for the chosen model
  function renderTune() {
    const box = q(el, ".lc-tune");
    const o = plan.options.find((x) => x.id === cfg.model);
    if (!o) { box.innerHTML = ""; return; }
    const steps = CTX_STEPS.filter((c) => c <= o.max_ctx);
    const maxFit = plan.limits?.max_ctx || 0;
    const idx = Math.max(0, steps.indexOf(cfg.ctx));
    const lastFit = steps.filter((c) => c <= maxFit).length - 1;
    const unit = o.moe ? "expert layers" : "layers";
    const minOff = plan.limits?.min_offload;
    box.innerHTML = `
      <div class="lc-tunebox">
        <label class="field"><span>Context: how much of the conversation and files it can keep in mind at once
          <b class="lc-val">${ctxLabel(cfg.ctx)} tokens</b></span>
          <input type="range" class="lc-ctx" min="0" max="${steps.length - 1}" step="1" value="${idx}">
          <span class="lc-ticks">${steps.map((c, i) => `<i class="${i > lastFit ? "no" : ""}">${ctxLabel(c)}</i>`).join("")}</span>
          <span class="hint">${nm()} sends about 4-6K tokens with every message (persona, tools, memory); 16K is a good
            start, more helps long coding tasks. ${lastFit < steps.length - 1 ? `Above ${ctxLabel(steps[Math.max(lastFit, 0)])} doesn't fit this setup.` : ""}</span></label>
        <label class="field"><span>Context memory precision</span><select class="lc-cache">
          ${CACHES.map(([v, t]) => `<option value="${v}" ${cfg.cache === v ? "selected" : ""}>${t}</option>`).join("")}</select>
          <span class="hint">Smaller lets the context grow further on the same card, at a slight cost in accuracy.</span></label>
        <label class="field"><span>Model loading</span><select class="lc-load">
          ${LOADS.map(([v, t]) => `<option value="${v}" ${cfg.load === v ? "selected" : ""}>${t}</option>`).join("")}</select>
          <span class="hint">Auto saves several GB of RAM when the model fits on your graphics card. Low RAM always loads it
            that way (needs a page file as large as the model); Memory-mapped is the old way.</span></label>
        ${cfg.device === "split" ? `
        <label class="field"><span>${o.moe ? "Experts" : "Layers"} kept in system memory <b class="lc-val">${cfg.offload} of ${o.units} ${unit}</b></span>
          <input type="range" class="lc-off" min="0" max="${o.units}" step="1" value="${cfg.offload}">
          <span class="hint">${o.moe ? "Each expert layer moved to memory frees about 360 MB of graphics memory. Experts are only partly read for each word, so this costs less speed than it sounds." : "Each layer moved to memory frees graphics memory but slows every word."}
            ${minOff != null ? `At least ${minOff} must stay in memory for this setup to fit.` : "No amount fits with these settings."}</span></label>` : ""}
      </div>`;
    const ctx = q(box, ".lc-ctx");
    ctx.addEventListener("input", () => {
      const i = Math.min(+ctx.value, Math.max(lastFit, 0));
      if (+ctx.value !== i) ctx.value = i; // the slider stops where it stops fitting
      cfg.ctx = steps[i];
      q(box, ".lc-val").textContent = `${ctxLabel(cfg.ctx)} tokens`;
      changed();
    });
    q(box, ".lc-cache").addEventListener("change", (e) => { cfg.cache = e.target.value; changed(true); });
    q(box, ".lc-load").addEventListener("change", (e) => { cfg.load = e.target.value; dirty = true; });
    const off = q(box, ".lc-off");
    off?.addEventListener("input", () => {
      if (minOff != null && +off.value < minOff) off.value = minOff;
      cfg.offload = +off.value;
      qa(box, ".lc-val")[1].textContent = `${cfg.offload} of ${o.units} ${unit}`;
      changed();
    });
  }

  // ---- voice
  function renderSpeech() {
    const box = q(el, ".lc-speech");
    if (!voiceOn) {
      box.innerHTML = `<p class="hint">${st.settings.voice?.engine === "fish" ? "The voice runs in Fish Audio's cloud, so it takes nothing on this PC." : "Voice is off, so it takes nothing. Set it up in Settings → Voice; it then shows here."}</p>`;
      return;
    }
    const hasGpu = !!plan.hw.vram_gb;
    box.innerHTML = `<div class="lc-speech-opts">${SPEECH.map(([v, t, d]) => {
      const a = alt[v];
      const blocked = v === "gpu" && (!hasGpu || (a && !a.fits && plan.fits));
      const why = !hasGpu && v === "gpu" ? "no NVIDIA graphics card" : blocked ? `won't fit next to this model: needs ${gb(a.vram.used - a.vram.limit)} GB more graphics memory` : "";
      return `<button type="button" class="lc-sp${cfg.speech === v ? " on" : ""}" data-v="${v}" ${blocked ? "disabled" : ""} title="${esc(why || d)}">
        <b>${t}</b><span class="hint">${esc(why || d)}</span></button>`;
    }).join("")}</div>
    ${cfg.speech === "auto" ? `<p class="hint">Automatic chooses: <b>${plan.speech.device === "gpu" ? "graphics card" : "processor"}</b> for this setup.</p>` : ""}`;
    qa(box, ".lc-sp").forEach((b) => b.addEventListener("click", () => { cfg.speech = b.dataset.v; changed(true); }));
  }

  // ---- download / start / stop
  function renderActions() {
    const box = q(el, ".lc-actions");
    const o = plan.options.find((x) => x.id === cfg.model);
    const job = plan.install || {}, srv = plan.status || {};
    const running = srv.state === "ready" || srv.state === "starting";
    const mine = running && srv.model === cfg.model;
    let main = "";
    if (job.state === "running") {
      const done = job.steps.reduce((a, s) => a + s.done, 0), total = job.steps.reduce((a, s) => a + s.total, 0);
      const pct = total ? Math.round(100 * done / total) : 0;
      main = `<div class="meter"><i style="width:${pct}%"></i></div>
        <div class="row hint" style="margin-top:4px">Downloading ${esc(job.steps.filter((s) => s.done < s.total).map((s) => s.label).join(" and ") || "…")} · ${gb(done / 1048576)} of ${gb(total / 1048576)} GB (${pct}%)
          <button type="button" class="lc-cancel">Pause</button></div>`;
    } else if (o && !o.installed) {
      main = `<div class="row"><button type="button" class="primary lc-dl" ${plan.fits ? "" : "disabled"}>Download ${esc(o.name)} (${o.download_gb} GB)</button>
        <span class="hint">${plan.build.installed ? "" : "Includes the model server itself. "}Checked when it arrives; it carries on if the connection drops.</span></div>`;
    } else if (o) {
      main = `<div class="row">
          <button type="button" class="primary lc-start" ${plan.fits ? "" : "disabled"}>${mine ? "Restart with these settings" : running ? `Switch to ${esc(o.name)}` : `Start ${esc(o.name)}`}</button>
          ${running ? '<button type="button" class="lc-stop">Stop</button>' : ""}
          <label class="row hint"><input type="checkbox" class="lc-use" ${st.settings.provider?.kind === "local" ? "checked disabled" : "checked"}> ${nm()} thinks with it</label></div>
        ${o.update_gb ? `<div class="row" style="margin-top:6px"><button type="button" class="lc-dl" ${mine ? "disabled" : ""}>Update ${esc(o.name)} (${o.update_gb} GB)</button>
          <span class="hint">A newer version of its file is out (a faster MTP head). ${mine ? "Stop it first; " : ""}the old one keeps working until then.</span></div>` : ""}`;
    } else if (running) {
      main = `<div class="row"><button type="button" class="lc-stop">Stop the model on this PC</button></div>`;
    }
    const state = { ready: `<span class="ok-text">${esc(srv.name)} is running.</span>`, starting: `<span class="hint">${esc(srv.name)} is loading…</span>`,
      failed: `<span class="bad-text">${esc(srv.error || "The model server stopped.")}</span>` }[srv.state] || "";
    box.innerHTML = `${main}${job.state === "failed" ? `<p class="bad-text">${esc(job.error)}</p>` : ""}
      ${!plan.fits && o ? `<p class="bad-text">This setup doesn't fit right now. Lower the context, move the voice to the processor, ${cfg.device === "split" ? "keep more in memory" : "or choose Card + memory"}.</p>` : ""}
      <p class="lc-state">${state}</p>
      ${srv.note ? `<p class="hint lc-note">${esc(srv.note)}</p>` : ""}`;
    q(box, ".lc-dl")?.addEventListener("click", async () => {
      try { await save(); await post("/api/local/install", { model: cfg.model }); } catch (e) { toast(e.message, 10000); }
      watch();
    });
    q(box, ".lc-cancel")?.addEventListener("click", () => post("/api/local/install", { cancel: true }).then(refresh));
    q(box, ".lc-start")?.addEventListener("click", async (e) => {
      e.target.disabled = true;
      try {
        await save();
        await post("/api/local/start", { use_for_chat: q(box, ".lc-use")?.checked ?? false });
        if (q(box, ".lc-use")?.checked) app.state.settings.provider = { ...app.state.settings.provider, kind: "local" };
        toast("Starting. A large model takes a minute to load the first time.", 6000);
      } catch (x) { toast(x.message, 12000); }
      watch();
    });
    q(box, ".lc-stop")?.addEventListener("click", async () => { await post("/api/local/stop"); refresh(); });
  }

  function render() {
    renderBars();
    const w = q(el, ".lc-warning");
    w.hidden = !plan.warning;
    w.textContent = plan.warning || "";
    renderModels();
    renderTune();
    renderSpeech();
    renderActions();
  }

  async function refresh() {
    const my = ++seq;
    try {
      const [p, g] = await Promise.all([get(query()), voiceOn && cfg.speech !== "gpu" ? get(query({ speech: "gpu" })) : null]);
      if (my !== seq || !el.isConnected) return;
      plan = p;
      alt = { gpu: g || p };
      if (fitOffload && cfg.device === "split" && plan.limits?.min_offload != null) {
        fitOffload = false;
        if (plan.limits.min_offload !== cfg.offload) { cfg.offload = plan.limits.min_offload; return refresh(); }
      }
      // keep the choice inside what fits: shrink the context, or keep more in memory, rather than show a setup that spills
      if (!plan.fits && plan.limits && cfg.model) {
        let moved = false;
        if (plan.limits.max_ctx && cfg.ctx > plan.limits.max_ctx) { cfg.ctx = plan.limits.max_ctx; moved = true; }
        if (cfg.device === "split" && plan.limits.min_offload != null && cfg.offload < plan.limits.min_offload) { cfg.offload = plan.limits.min_offload; moved = true; }
        if (moved) return refresh();
      }
      render();
    } catch (e) { q(el, ".lc-bars").innerHTML = `<p class="bad-text">${esc(e.message)}</p>`; }
  }
  function changed(now = false) {
    dirty = true;
    clearTimeout(timer);
    timer = setTimeout(refresh, now ? 0 : 140);
  }
  function watch() {
    if (poll) return;
    poll = setInterval(async () => {
      if (!el.isConnected) { clearInterval(poll); poll = null; return; }
      await refresh();
      const busy = plan?.install?.state === "running" || plan?.status?.state === "starting";
      if (!busy) { clearInterval(poll); poll = null; }
    }, 1500);
  }
  async function save() {
    if (!dirty) return;
    await post("/api/local/config", { chat: { model: cfg.model, device: cfg.device, ctx: cfg.ctx, cache: cfg.cache, offload: cfg.offload, load: cfg.load }, speech: { device: cfg.speech } });
    dirty = false;
  }

  await refresh();
  if (plan?.install?.state === "running" || plan?.status?.state === "starting") watch();
  return { save };
}
