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
const ENGINES = [["llama", "llama.cpp", "Lumilite's usual engine. Uses the settings above (where it runs, how much stays in memory)."],
  ["strata", "Strata", "Keeps the experts read most on the card and runs the rest on the processor with its own kernels: about 3× faster on a mid-range card. It places the model itself."]];
const RESERVES = [[512, "0.5 GB"], [640, "0.6 GB (recommended)"], [1024, "1 GB"], [1536, "1.5 GB"], [2048, "2 GB"]];
// what guesses the next words for the model to check (strata.rs DRAFTERS)
const DRAFTERS = [["dflash2", "DFlash2 (recommended)"], ["builtin", "The model's own"], ["sidecar", "Strata's MTP sidecar"]];
// Strata's conversation-memory formats (strata launch --kv); "" is Strata's own choice (int8 today)
const KVS = [["", "Strata's default (int8)"], ["int8", "int8"], ["q4_0", "q4_0 — half the memory"], ["k8v4", "k8v4"], ["fp16", "fp16"]];

export async function localConfigForm(el, st, { setup = false } = {}) {
  const saved = st.settings.local || {};
  const cfg = {
    model: saved.chat?.model || "", device: saved.chat?.device || "gpu", ctx: saved.chat?.ctx || 16384,
    cache: saved.chat?.cache || "q4_0", offload: saved.chat?.offload ?? 0, speech: saved.speech?.device || "auto",
    load: saved.chat?.load || "auto", engine: saved.chat?.engine || "llama", vision: saved.chat?.vision ?? false, stopOnExit: saved.stop_on_exit ?? true,
    strata: { workers: saved.strata?.workers ?? null, vram_reserve_mib: saved.strata?.vram_reserve_mib ?? 640, drafter: saved.strata?.drafter || (saved.strata?.mtp_sidecar ? "sidecar" : "dflash2"),
      kv_mode: saved.strata?.kv_mode || "", kv_grow: saved.strata?.kv_grow ?? false, one_pass: saved.strata?.one_pass ?? false, extra_args: saved.strata?.extra_args || "", build: saved.strata?.build || "" },
  };
  const voiceOn = st.settings.voice?.engine === "chatterbox";
  let plan = null, alt = {}, seq = 0, timer = null, poll = null, dirty = false, fitOffload = false, monTimer = null, showLog = false;
  // Strata runs this model (and this PC can run Strata)
  const strataFor = (id) => !!plan?.strata?.available && (plan.strata.models || []).includes(id);
  const isStrata = () => strataFor(cfg.model) && cfg.engine === "strata";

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
    <div class="lc-actions"></div>
    <div class="lc-monitor"></div>`;

  const query = (over = {}) => {
    const c = { ...cfg, ...over };
    return `/api/local/plan?model=${encodeURIComponent(c.model)}&device=${c.device}&ctx=${c.ctx}&cache=${c.cache}&offload=${c.offload}&speech=${c.speech}&vision=${c.vision ? 1 : 0}`;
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
    if (isStrata()) {
      const hw = plan.hw;
      q(el, ".lc-bars").innerHTML = `<p class="hint lc-note">${esc(hw.gpu.replace(/^NVIDIA (GeForce )?/, "") || "No graphics card")}${hw.vram_gb ? `, ${hw.vram_gb} GB` : ""} · ${hw.ram_gb} GB of memory.
        With Strata, the model's place on the card and in memory is measured and decided by Strata itself when it starts, so there are no
        estimates here: its monitor below shows what it really uses.</p>`;
      return;
    }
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
      // with Strata as this model's engine, llama.cpp's estimate doesn't hold it back (and a running Strata counts
      // as "other programs" in it, so the estimate would even say it doesn't fit while it runs)
      const viaStrata = strataFor(o.id) && cfg.engine === "strata";
      // a model Strata can run is offered whatever llama.cpp's estimate says: Strata spills to the drive instead.
      // Choosing a setup that doesn't fit switches it to Strata; llama.cpp itself stays held to the estimate.
      const any = strataFor(o.id) || o.modes.some((m) => m.fits);
      const why = any ? "" : "close other programs, or choose a smaller model";
      const modes = o.modes.map((m) => {
        const chosen = cfg.model === o.id && cfg.device === m.device;
        const ok = m.fits || strataFor(o.id);
        return `<button type="button" class="lc-mode${chosen ? " on" : ""}" data-id="${o.id}" data-device="${m.device}" ${ok ? "" : "disabled"}
            title="${esc(m.fits ? DEVICES[m.device][1] : strataFor(o.id) ? `Too big for llama.cpp (${m.why}); runs on Strata, which keeps what doesn't fit on the drive` : `Doesn't fit: ${m.why}`)}">
            <span>${DEVICES[m.device][0]}</span>
            <span class="lc-mini"><i style="width:${(100 * (m.fits ? m.bar : 0)).toFixed(0)}%"></i></span>
            <span class="${m.fits || viaStrata ? "hint" : "bad-text lc-small"}">${viaStrata ? "Strata places it" : m.fits ? esc(m.word) : esc(m.why)}</span></button>`;
      }).join("");
      return `<div class="level lc-model${cfg.model === o.id ? " on" : ""}${any ? "" : " off"}" data-id="${o.id}">
          <div class="row"><b>${esc(o.name)}</b>${o.installed ? (o.update_gb ? '<span class="lc-tag">update available</span>' : '<span class="lc-tag ok">downloaded</span>') : `<span class="lc-tag">${o.download_gb} GB download</span>`}
            ${o.moe ? '<span class="lc-tag">mixture of experts</span>' : ""}
            ${o.disk_gb ? `<button type="button" class="danger lc-del" data-id="${o.id}" ${o.in_use ? "disabled" : ""}
              title="${o.in_use ? "It is running: stop it first" : `Delete it from this PC (frees about ${o.disk_gb} GB)`}">Delete</button>` : ""}</div>
          <span>${esc(o.blurb)}</span>
          ${why ? `<p class="bad-text lc-why">None of its options fit right now: ${esc(why)}.</p>` : ""}
          <div class="lc-modes">${modes}</div></div>`;
    }).join("");
    const noneCard = q(el, '.lc-model[data-id=""]');
    const pickNone = () => { cfg.model = ""; changed(true); };
    noneCard.addEventListener("click", pickNone);
    noneCard.addEventListener("keydown", (e) => { if (e.key === "Enter" || e.key === " ") { e.preventDefault(); pickNone(); } });
    qa(el, ".lc-del").forEach((b) => b.addEventListener("click", async () => {
      const o = plan.options.find((x) => x.id === b.dataset.id);
      if (!confirm(`Delete ${o.name} from this PC?\n\nThis frees about ${o.disk_gb} GB and can't be undone. To use the model again you would have to download it again.`)) return;
      b.disabled = true;
      try { await post("/api/local/delete", { model: o.id }); toast(`${o.name} was deleted.`); } catch (e) { toast(e.message, 10000); }
      refresh();
    }));
    qa(el, ".lc-mode").forEach((b) => b.addEventListener("click", () => {
      const o = plan.options.find((x) => x.id === b.dataset.id);
      if (cfg.model !== o.id) cfg.ctx = Math.min(cfg.ctx, o.max_ctx) || o.default_ctx;
      cfg.model = o.id;
      cfg.device = b.dataset.device;
      if (!o.modes.find((m) => m.device === cfg.device)?.fits && strataFor(o.id)) cfg.engine = "strata";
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
    const strata = isStrata();
    // Strata measures the card itself: every context step is offered (128K was measured at 77 tokens/s on an 8 GB card)
    const maxFit = strata ? o.max_ctx : plan.limits?.max_ctx || 0;
    const idx = Math.max(0, steps.indexOf(cfg.ctx));
    const lastFit = steps.filter((c) => c <= maxFit).length - 1;
    const unit = o.moe ? "expert layers" : "layers";
    const minOff = plan.limits?.min_offload;
    const S = plan.strata || {}, so = { ...S.opts, ...Object.fromEntries(Object.entries(cfg.strata).filter(([, v]) => v != null)) };
    const maxW = Math.max(1, (S.cores || 2) - 1);
    const engineBox = strataFor(o.id) ? `
        <label class="field"><span>Engine</span>
          <div class="lc-speech-opts lc-engines">${ENGINES.map(([v, t, d]) => `<button type="button" class="lc-sp lc-eng${cfg.engine === v ? " on" : ""}" data-v="${v}" title="${esc(d)}">
            <b>${t}</b><span class="hint">${esc(d)}</span></button>`).join("")}</div></label>` : "";
    const strataBox = strata ? `
        <label class="field"><span>Processor cores working on experts <b class="lc-val lc-w">${so.workers} of ${S.cores} cores</b></span>
          <input type="range" class="lc-workers" min="1" max="${maxW}" step="1" value="${Math.min(so.workers, maxW)}">
          <span class="hint">The experts not on the card are worked on by this many cores, one a core. More is a little faster but
            loads the processor's power circuits (VRMs) hard: with all ${S.cores} working, one PC froze outright. ${S.default_workers} is the
            default here and was as fast in practice.</span></label>
        ${S.own_build ? `<label class="field"><span>Engine build</span><select class="lc-build">
          <option value="" ${cfg.strata.build !== "official" ? "selected" : ""}>Lumi's own build (recommended)</option>
          <option value="official" ${cfg.strata.build === "official" ? "selected" : ""}>The released Strata${S.released_engine ? ` (${esc(S.released_engine)})` : ""}</option></select>
          <span class="hint">Lumi's build is Strata made for this card and for how she and Lumilite use it: going back to a long
            conversation takes about a second. If it ever fails to start, the released one is used.</span></label>
        <label class="row hint lc-onepass-row" ${cfg.strata.build === "official" ? "hidden" : ""}><input type="checkbox" class="lc-onepass" ${so.one_pass ? "checked" : ""}> Read
          shorter prompts faster: in timed chats a new chat's first message was read about a quarter sooner and follow-ups of
          500 to 1,500 tokens slightly sooner; longer follow-ups gained nothing. Answers can be worded differently than
          with this off; a test on 160 texts found no loss of quality</label>` : ""}
        <label class="field"><span>Graphics memory kept free</span><select class="lc-reserve">
          ${RESERVES.map(([v, t]) => `<option value="${v}" ${+so.vram_reserve_mib === v ? "selected" : ""}>${t}</option>`).join("")}</select>
          <span class="hint">Left for Windows, the display and other programs. Less leaves more of the experts on the card (faster);
            if games or Blender run beside it, 1 GB or more keeps Windows from moving graphics memory to RAM.</span></label>
        <label class="field"><span>Guessing ahead</span><select class="lc-drafter">
          ${DRAFTERS.map(([v, t]) => `<option value="${v}" ${so.drafter === v ? "selected" : ""}>${t}</option>`).join("")}</select>
          <span class="hint">Something small guesses the next words and the model checks them, so replies come faster and stay the
            model's own. DFlash2 guesses up to 6 ahead for 0.4 GB of graphics memory${S.drafter_ready ? "" : " (0.8 GB to download with Strata; until it's here the model's own is used)"}.
            The model's own guesses 2 ahead for next to nothing; the sidecar 3 ahead for about 1 GB.</span></label>
        <label class="field"><span>Conversation memory format</span><select class="lc-kv">
          ${KVS.map(([v, t]) => `<option value="${v}" ${(so.kv_mode || "") === v ? "selected" : ""}>${t}</option>`).join("")}</select>
          <span class="hint">How the conversation it keeps is stored (<code>--kv</code>). q4_0 uses less memory than the
            default; k8v4 and fp16 trade size differently. Strata names the format it settled on in the log below.</span></label>
        <label class="row hint"><input type="checkbox" class="lc-kvgrow" ${so.kv_grow ? "checked" : ""}> Grow the conversation
          memory as it goes (<code>--kv-grow</code>): the pool starts small and expands on demand instead of all at once</label>
        <label class="field"><span>More launch arguments <span class="hint">(for flags Lumilite has no control for)</span></span>
          <textarea class="lc-args" rows="2" spellcheck="false" maxlength="512"
            placeholder="e.g. --set ple-io=q8 --ple q4">${esc(so.extra_args || "")}</textarea>
          <span class="hint">Appended to Strata's launch line, split on spaces (quotes group one). Lumilite's own
            flags come first; a flag it already sets is answered by Strata.</span></label>` : "";
    // the model's picture reader (Qwen4): off by default, it is one more download
    const visionBox = o.vision_gb ? `
        <label class="row hint"><input type="checkbox" class="lc-vision" ${cfg.vision ? "checked" : ""}> Let it see images: attached
          pictures and screenshots go to the model itself instead of being described by another model first
          (${o.vision_installed ? "its picture reader is downloaded" : `downloads its ${o.vision_gb} GB picture reader`}; on cards under 24 GB the
          reader runs on the processor, so it takes about 1.2 GB of RAM and no graphics memory)</label>` : "";
    // Strata is a separate background server, so it can be left running when Lumilite closes (llama.cpp's can't)
    const exitBox = plan?.strata?.available ? `
        <label class="row hint"><input type="checkbox" class="lc-exit" ${cfg.stopOnExit ? "checked" : ""}> Stop Strata when Lumilite closes
          (turn off to leave it running, so the model is already loaded next time; it keeps using its memory until you stop it
          here or restart the PC. llama.cpp always ends with Lumilite)</label>` : "";
    box.innerHTML = `
      <div class="lc-tunebox">${engineBox}${strataBox}${visionBox}${exitBox}
        <label class="field"><span>Context: how much of the conversation and files it can keep in mind at once
          <b class="lc-val">${ctxLabel(cfg.ctx)} tokens</b></span>
          <input type="range" class="lc-ctx" min="0" max="${steps.length - 1}" step="1" value="${idx}">
          <span class="lc-ticks">${steps.map((c, i) => `<i class="${i > lastFit ? "no" : ""}">${ctxLabel(c)}</i>`).join("")}</span>
          <span class="hint">${nm()} sends about 4-6K tokens with every message (persona, tools, memory); 16K is a good
            start, more helps long coding tasks. ${lastFit < steps.length - 1 ? `Above ${ctxLabel(steps[Math.max(lastFit, 0)])} doesn't fit this setup.` : ""}</span></label>
        ${strata ? "" : `<label class="field"><span>Context memory precision</span><select class="lc-cache">
          ${CACHES.map(([v, t]) => `<option value="${v}" ${cfg.cache === v ? "selected" : ""}>${t}</option>`).join("")}</select>
          <span class="hint">Smaller lets the context grow further on the same card, at a slight cost in accuracy.</span></label>
        <label class="field"><span>Model loading</span><select class="lc-load">
          ${LOADS.map(([v, t]) => `<option value="${v}" ${cfg.load === v ? "selected" : ""}>${t}</option>`).join("")}</select>
          <span class="hint">Auto saves several GB of RAM when the model fits on your graphics card. Low RAM always loads it
            that way (needs a page file as large as the model); Memory-mapped is the old way.</span></label>`}
        ${cfg.device === "split" && !strata ? `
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
    q(box, ".lc-cache")?.addEventListener("change", (e) => { cfg.cache = e.target.value; changed(true); });
    q(box, ".lc-load")?.addEventListener("change", (e) => { cfg.load = e.target.value; dirty = true; });
    qa(box, ".lc-eng").forEach((b) => b.addEventListener("click", () => { cfg.engine = b.dataset.v; changed(true); }));
    const w = q(box, ".lc-workers");
    w?.addEventListener("input", () => { cfg.strata.workers = +w.value; q(box, ".lc-w").textContent = `${w.value} of ${S.cores} cores`; dirty = true; });
    q(box, ".lc-reserve")?.addEventListener("change", (e) => { cfg.strata.vram_reserve_mib = +e.target.value; dirty = true; });
    q(box, ".lc-build")?.addEventListener("change", (e) => { cfg.strata.build = e.target.value; q(box, ".lc-onepass-row").hidden = cfg.strata.build === "official"; dirty = true; });
    q(box, ".lc-drafter")?.addEventListener("change", (e) => { cfg.strata.drafter = e.target.value; dirty = true; });
    q(box, ".lc-kv")?.addEventListener("change", (e) => { cfg.strata.kv_mode = e.target.value; dirty = true; });
    q(box, ".lc-onepass")?.addEventListener("change", (e) => { cfg.strata.one_pass = e.target.checked; dirty = true; });
    q(box, ".lc-kvgrow")?.addEventListener("change", (e) => { cfg.strata.kv_grow = e.target.checked; dirty = true; });
    q(box, ".lc-args")?.addEventListener("input", (e) => { cfg.strata.extra_args = e.target.value; dirty = true; });
    q(box, ".lc-exit")?.addEventListener("change", (e) => { cfg.stopOnExit = e.target.checked; changed(false); });
    q(box, ".lc-vision")?.addEventListener("change", (e) => { cfg.vision = e.target.checked; changed(true); });
    const off = q(box, ".lc-off");
    off?.addEventListener("input", () => {
      if (minOff != null && +off.value < minOff) off.value = minOff;
      cfg.offload = +off.value;
      q(off.closest(".field"), ".lc-val").textContent = `${cfg.offload} of ${o.units} ${unit}`;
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
    const strata = isStrata(), S = plan.strata || {}, sjob = S.install || {};
    const mine = running && srv.model === cfg.model && (srv.engine === "strata") === strata;
    const fits = plan.fits || strata;
    let main = "";
    if (strata && sjob.state === "running") {
      const pct = sjob.total ? Math.round(100 * sjob.done / sjob.total) : 0;
      main = `<div class="meter"><i style="width:${pct}%"></i></div>
        <div class="row hint" style="margin-top:4px">Downloading Strata · ${gb(sjob.done / 1048576)} of ${gb(sjob.total / 1048576)} GB (${pct}%)
          <button type="button" class="lc-scancel">Pause</button></div>`;
    } else if (strata && o?.installed && !S.installed) {
      main = `<div class="row"><button type="button" class="primary lc-sdl">Download Strata (${gb(S.download_mb)} GB)</button>
        <span class="hint">Strata ${esc(S.release || "")} from its GitHub releases${S.engine_version ? `, with engine ${esc(S.engine_version)}` : ""}, checked when it arrives. On its first start it also writes a
          prepared copy of the model (about 16 GB) next to the model files, which takes a few minutes.</span></div>`;
    } else if (job.state === "running") {
      const done = job.steps.reduce((a, s) => a + s.done, 0), total = job.steps.reduce((a, s) => a + s.total, 0);
      const pct = total ? Math.round(100 * done / total) : 0;
      main = `<div class="meter"><i style="width:${pct}%"></i></div>
        <div class="row hint" style="margin-top:4px">Downloading ${esc(job.steps.filter((s) => s.done < s.total).map((s) => s.label).join(" and ") || "…")} · ${gb(done / 1048576)} of ${gb(total / 1048576)} GB (${pct}%)
          <button type="button" class="lc-cancel">Pause</button></div>`;
    } else if (o && !o.installed) {
      main = `<div class="row"><button type="button" class="primary lc-dl" ${fits ? "" : "disabled"}>Download ${o.only_vision ? `its picture reader` : esc(o.name)} (${o.download_gb} GB)</button>
        <span class="hint">${plan.build.installed ? "" : "Includes the model server itself. "}Checked when it arrives; it carries on if the connection drops.</span></div>`;
    } else if (o) {
      main = `<div class="row">
          <button type="button" class="primary lc-start" ${fits ? "" : "disabled"}>${mine ? "Restart with these settings" : running ? `Switch to ${esc(o.name)}${strata ? " on Strata" : ""}` : `Start ${esc(o.name)}${strata ? " on Strata" : ""}`}</button>
          ${running ? '<button type="button" class="lc-stop">Stop</button>' : ""}
          <label class="row hint"><input type="checkbox" class="lc-use" ${st.settings.provider?.kind === "local" ? "checked disabled" : "checked"}> ${nm()} thinks with it</label></div>
        ${o.update_gb ? `<div class="row" style="margin-top:6px"><button type="button" class="lc-dl" ${mine ? "disabled" : ""}>Update ${esc(o.name)} (${o.update_gb} GB)</button>
          <span class="hint">A newer version of its file is out (a faster MTP head). ${mine ? "Stop it first; " : ""}the old one keeps working until then.</span></div>` : ""}`;
    } else if (running) {
      main = `<div class="row"><button type="button" class="lc-stop">Stop the model on this PC</button></div>`;
    }
    const on = srv.engine === "strata" ? " on Strata" : "";
    const state = { ready: `<span class="ok-text">${esc(srv.name)} is running${on}.</span>`,
      starting: `<span class="hint">${esc(srv.name)} is loading${on}…${srv.progress ? ` ${esc(srv.progress)}` : ""}</span>`,
      failed: `<span class="bad-text">${esc(srv.error || "The model server stopped.")}</span>` }[srv.state] || "";
    box.innerHTML = `${main}${job.state === "failed" ? `<p class="bad-text">${esc(job.error)}</p>` : ""}
      ${sjob.state === "failed" && strata ? `<p class="bad-text">${esc(sjob.error)}</p>` : ""}
      ${!fits && o ? `<p class="bad-text">This setup doesn't fit right now. Lower the context, move the voice to the processor, ${cfg.device === "split" ? "keep more in memory" : "or choose Card + memory"}${strataFor(o.id) ? ", or switch the engine to Strata, which runs it anyway" : ""}.</p>` : ""}
      <p class="lc-state">${state}</p>
      ${srv.note ? `<p class="hint lc-note">${esc(srv.note)}</p>` : ""}`;
    q(box, ".lc-dl")?.addEventListener("click", async () => {
      try { await save(); await post("/api/local/install", { model: cfg.model }); } catch (e) { toast(e.message, 10000); }
      watch();
    });
    q(box, ".lc-cancel")?.addEventListener("click", () => post("/api/local/install", { cancel: true }).then(refresh));
    q(box, ".lc-sdl")?.addEventListener("click", async () => {
      try { await save(); await post("/api/local/strata/install", {}); } catch (e) { toast(e.message, 10000); }
      watch();
    });
    q(box, ".lc-scancel")?.addEventListener("click", () => post("/api/local/strata/install", { cancel: true }).then(refresh));
    q(box, ".lc-start")?.addEventListener("click", async (e) => {
      e.target.disabled = true;
      try {
        await save();
        await post("/api/local/start", { use_for_chat: q(box, ".lc-use")?.checked ?? false });
        if (q(box, ".lc-use")?.checked) app.state.settings.provider = { ...app.state.settings.provider, kind: "local" };
        toast(isStrata() ? "Starting Strata. The first start prepares the model and takes several minutes; later ones about a minute." : "Starting. A large model takes a minute to load the first time.", 8000);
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
    monitor();
  }

  // ---- Strata's monitor: live figures from its /metrics while it runs
  function monitor() {
    const box = q(el, ".lc-monitor");
    const srv = plan?.status || {};
    if (srv.engine !== "strata" || srv.state !== "ready") { clearInterval(monTimer); monTimer = null; box.innerHTML = ""; return; }
    if (!monTimer) { monTimer = setInterval(drawMonitor, 2000); drawMonitor(); }
  }
  const num = (v, d = 0) => (v == null || Number.isNaN(+v) ? "--" : (+v).toFixed(d));
  function spark(vals, max, color) {
    const v = (vals || []).map((x) => +x || 0);
    if (v.length < 2) return "";
    const top = max || Math.max(1, ...v);
    const pts = v.map((y, i) => `${(100 * i / (v.length - 1)).toFixed(1)},${(30 - 28 * Math.min(y, top) / top).toFixed(1)}`).join(" ");
    return `<svg class="lc-spark" viewBox="0 0 100 30" preserveAspectRatio="none"><polyline points="${pts}" fill="none" stroke="${color}" stroke-width="1.5" vector-effect="non-scaling-stroke"/></svg>`;
  }
  async function drawMonitor() {
    const box = q(el, ".lc-monitor");
    if (!el.isConnected) { clearInterval(monTimer); monTimer = null; return; }
    let m;
    try { m = await get("/api/local/strata/metrics"); } catch { return; }
    if (!m.running) { clearInterval(monTimer); monTimer = null; box.innerHTML = ""; refresh(); return; }
    const e = m.engine || {}, h = m.hardware || {}, L = m.last || {}, live = m.live || {}, t = m.totals || {};
    const busy = live.state && live.state !== "idle";
    // the frame (title, figures, graphs, log button) is built once; every 2 s only its contents change, so the
    // button stays the same element and a click on it isn't lost to a redraw
    if (!q(box, ".lc-mon")) {
      box.innerHTML = `<div class="group-title">Strata <span class="hint lc-mon-head"></span></div>
        <div class="lc-mon"></div><div class="lc-sparks"></div>
        <p class="hint"><span class="lc-mon-totals"></span> <button type="button" class="lc-logbtn"></button></p>
        <pre class="lc-log" hidden></pre>`;
      q(box, ".lc-logbtn").addEventListener("click", () => { showLog = !showLog; drawMonitor(); });
    }
    const stat = (label, value, note = "") => `<div class="lc-stat"><span class="hint">${label}</span><b>${value}</b>${note ? `<span class="hint">${note}</span>` : ""}</div>`;
    const gbB = (b) => (b / 1073741824).toFixed(1);
    q(box, ".lc-mon-head").textContent = `engine ${e.version || ""} · ${num((e.context || 0) / 1024)}K context · ${e.pool_workers ?? "--"} cores`;
    q(box, ".lc-mon").innerHTML = `
        ${stat(busy ? "Writing now" : "Last reply", `${num(busy ? live.tok_s : L.decode_tok_s, 1)} <small>tok/s</small>`, busy ? esc(live.phase || live.state) : L.output_tokens ? `${L.output_tokens} tokens` : "")}
        ${stat("First word after", `${num(L.first_token_s, 1)} <small>s</small>`, L.prompt_tokens ? `${num(L.prompt_tokens)} tokens read${L.reused ? `, ${num(L.reused)} reused` : ""}` : "")}
        ${stat("Experts found on the card", `${num(100 * (L.hit_rate || 0))}<small>%</small>`, `${num(e.expert_cache_mib / 1024, 1)} GB of them there`)}
        ${stat("Drafts accepted", `${num(L.drafts_pct ?? t.drafts_pct)}<small>%</small>`, e.mtp_max ? `MTP, ${e.mtp_max} words ahead` : "MTP off")}
        ${stat("Graphics card", `${num(h.gpu_util)}<small>%</small> · ${num(h.gpu_temp)}<small>°C</small>`, `${num(h.gpu_power)} of ${num(h.gpu_power_limit)} W · ${gbB(h.gpu_mem_used || 0)} of ${gbB(h.gpu_mem_total || 0)} GB`)}
        ${stat("Processor · memory", `${num(h.cpu)}<small>%</small>`, `${gbB(h.ram_used || 0)} of ${gbB(h.ram_total || 0)} GB RAM`)}
`;
    q(box, ".lc-sparks").innerHTML = `
        <div><span class="hint">Tokens a second</span>${spark(m.history?.tok_s, 0, "var(--accent)")}</div>
        <div><span class="hint">Card temperature</span>${spark(m.history?.gpu_temp, 100, "var(--warm)")}</div>
        <div><span class="hint">Processor load</span>${spark(m.history?.cpu, 100, "var(--accent-2)")}</div>`;
    q(box, ".lc-mon-totals").textContent = `${num(t.requests)} replies, ${num(t.output_tokens)} tokens written since it started.`;
    q(box, ".lc-logbtn").textContent = `${showLog ? "Hide" : "Show"} the log`;
    const pre = q(box, ".lc-log");
    pre.hidden = !showLog;
    if (showLog) {
      try {
        const lg = await get("/api/local/strata/log");
        const atEnd = pre.scrollTop + pre.clientHeight >= pre.scrollHeight - 8;
        pre.textContent = [...lg.engine.slice(-30), "", "--- Lumilite's start log ---", ...lg.launch.slice(-12)].join("\n");
        if (atEnd) pre.scrollTop = pre.scrollHeight;
      } catch {}
    }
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
      if (!plan.fits && plan.limits && cfg.model && !isStrata()) {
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
      const busy = plan?.install?.state === "running" || plan?.status?.state === "starting" || plan?.strata?.install?.state === "running";
      if (!busy) { clearInterval(poll); poll = null; }
    }, 1500);
  }
  async function save() {
    if (!dirty) return;
    const strata = Object.fromEntries(Object.entries(cfg.strata).filter(([, v]) => v != null));
    await post("/api/local/config", { chat: { model: cfg.model, device: cfg.device, ctx: cfg.ctx, cache: cfg.cache, offload: cfg.offload, load: cfg.load, engine: cfg.engine, vision: cfg.vision },
      speech: { device: cfg.speech }, strata, stop_on_exit: cfg.stopOnExit });
    dirty = false;
  }

  await refresh();
  if (plan?.install?.state === "running" || plan?.status?.state === "starting" || plan?.strata?.install?.state === "running") watch();
  return { save };
}
