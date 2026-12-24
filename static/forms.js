// The forms behind both the setup stages and Settings. Each one renders into `el` with the current state and
// returns { save() } -- setup calls save() on Next; Settings calls it on every change.

import { api, get, post, esc, toast } from "./api.js";
import * as palettes from "./palettes.js";
import { app, applyLook, afterSettingsChange, speak, playAudio, watchVoiceSetup } from "./app.js";

const q = (el, s) => el.querySelector(s);
const qa = (el, s) => [...el.querySelectorAll(s)];
const saveSettings = (patch) => post("/api/settings", patch);
// The UI says the companion's name wherever it would otherwise need a pronoun: no guessing, any gender works.
const nm = () => esc(app.state?.settings?.name || "your AI");

// A pronoun picker: common sets as chips, plus anything typed.
const PRONOUNS = ["she/her", "he/him", "they/them"];
function pronounPicker(cls, value, { allowBlank = false } = {}) {
  return `<div class="row pronouns ${cls}">
    ${PRONOUNS.map((p) => `<button type="button" class="chip-btn${value === p ? " on" : ""}" data-p="${p}">${p}</button>`).join("")}
    <input type="text" class="p-custom" maxlength="40" placeholder="or type your own (e.g. xe/xem)"
      value="${esc(PRONOUNS.includes(value) ? "" : value)}" style="max-width:220px">
    ${allowBlank ? `<button type="button" class="chip-btn${value ? "" : " on"}" data-p="">rather not say</button>` : ""}
  </div>`;
}
function wirePronouns(root) {
  let value = (q(root, ".chip-btn.on") || {}).dataset?.p ?? q(root, ".p-custom").value;
  qa(root, ".chip-btn").forEach((b) => b.addEventListener("click", () => {
    value = b.dataset.p;
    q(root, ".p-custom").value = "";
    qa(root, ".chip-btn").forEach((x) => x.classList.toggle("on", x === b));
  }));
  q(root, ".p-custom").addEventListener("input", (e) => {
    value = e.target.value.trim();
    qa(root, ".chip-btn").forEach((x) => x.classList.remove("on"));
  });
  return () => value;
}

// ---------------------------------------------------------------- name, pronouns, you + colours
// The character "Create your own" made during this setup, while it has no name yet: picking a preset after all
// removes it again, so changing your mind leaves nothing behind.
let blankId = null;

export function nameForm(el, st) {
  const s = st.settings, u = s.user || {};
  el.innerHTML = `
    <h3>Who are they?</h3>
    <p class="lead">Start with one of the presets (each has their own personality, look and voice), or create your own.
      You can change everything later, and the others stay a click away (the name in the top bar).</p>
    <div class="ch-cards"></div>
    <input type="text" class="big-name" maxlength="40" value="${esc(s.name)}" placeholder="Give them a name" aria-label="Their name" autofocus>
    <label class="field"><span>Their pronouns</span>${pronounPicker("ai-p", s.pronouns || "they/them")}</label>
    <h4>And you?</h4>
    <div class="grid2">
      <label class="field"><span>What should they call you?</span>
        <input type="text" class="call-me" maxlength="60" placeholder="your name or a nickname" value="${esc(u.call_me || "")}"></label>
    </div>
    <label class="field"><span>Your pronouns (optional -- if you skip this, they won't assume any)</span>
      ${pronounPicker("user-p", u.pronouns || "", { allowBlank: true })}</label>
    <h4>Their colours</h4>
    <p class="hint">They colour the mind map, the room and the whole window.</p>
    <div class="palette-slot"></div>`;
  // the characters: picking one makes them the active one (their name, look, voice and personality) and shows them
  // here; "Create your own" makes a blank character and makes that the active one
  const pick = async (id) => {
    await post(`/api/characters/${encodeURIComponent(id)}/activate`);
    if (blankId && blankId !== id) {
      // the blank one from "Create your own", still unnamed: gone again
      const list = await get("/api/characters").catch(() => null);
      const c = list?.characters.find((x) => x.id === blankId);
      if (c && !String(c.name || "").trim()) await api(`/api/characters/${encodeURIComponent(blankId)}`, { method: "DELETE" }).catch(() => {});
      blankId = null;
    }
    const fresh = await get("/api/state");
    applyLook(fresh.settings);
    const title = document.querySelector(".modal.setup h2");
    if (title) title.textContent = fresh.settings.name ? `Set up ${fresh.settings.name}` : "Make your AI";
    nameForm(el, fresh);
  };
  get("/api/characters").then((list) => {
    const swatch = (c) => {
      const p = palettes.resolve({ palette: c.palette, custom_palettes: s.custom_palettes || {} });
      return `<span class="ch-sw" style="--a:${p.accent};--b:${p.accent2};--w:${p.warm};--bg:${p.bg}"></span>`;
    };
    const own = list.characters.find((c) => c.active && !c.preset);
    q(el, ".ch-cards").innerHTML = list.characters.filter((c) => c.preset || c.active).map((c) => `
      <button type="button" class="ch-card${c.active ? " on" : ""}" data-id="${esc(c.id)}">${swatch(c)}
        <span class="ch-text"><b>${esc(c.name || "Your own")}</b><span>${esc(c.preset ? c.tagline || "" : "made by you")}</span></span></button>`).join("")
      + (own ? "" : `<button type="button" class="ch-card ch-own" data-own="1"><span class="ch-sw ch-plus">+</span>
        <span class="ch-text"><b>Create your own</b><span>a name, pronouns and personality of your choosing</span></span></button>`);
    qa(el, ".ch-card").forEach((b) => b.addEventListener("click", async () => {
      if (b.classList.contains("on")) return;
      try {
        if (b.dataset.own) {
          const r = await post("/api/characters", { preset: "", name: "" });
          blankId = r.id;
          await pick(r.id);
          q(el, ".big-name")?.focus();
        } else await pick(b.dataset.id);
      } catch (e) { toast(e.message, 8000); }
    }));
  }).catch(() => {});
  const aiP = wirePronouns(q(el, ".ai-p"));
  const userP = wirePronouns(q(el, ".user-p"));
  const look = lookForm(q(el, ".palette-slot"), st, { compact: true });
  return {
    async save() {
      const name = q(el, ".big-name").value.trim();
      if (!name) throw new Error("Give your AI a name first.");
      await saveSettings({ name, pronouns: aiP() || "they/them",
        user: { call_me: q(el, ".call-me").value.trim(), pronouns: userP() } });
      await look.save?.();
    },
  };
}

export function lookForm(el, st, { compact = false } = {}) {
  let s = st.settings;
  const all = () => ({ ...palettes.PRESETS, ...(s.custom_palettes || {}) });
  function render() {
    const cards = Object.entries(all()).map(([id, p]) => `
      <div class="card${s.palette === id ? " on" : ""}" data-id="${esc(id)}">
        <b>${esc(p.name || id)}</b>
        <div class="swatches">${["bg", "panel", "accent", "accent2", "warm", "ok"].map((k) => `<i style="background:${esc(p[k])}"></i>`).join("")}</div>
      </div>`).join("");
    const cur = palettes.resolve(s);
    el.innerHTML = `
      ${compact ? "" : `<h3>Look</h3><p class="lead">One palette colours the mind map, the room and every panel.</p>`}
      <div class="cards">${cards}</div>
      <h4>Make your own</h4>
      <div class="row">
        ${["bg", "panel", "text", "accent", "accent2", "warm", "ok", "danger"].map((k) => `
          <label class="field" style="margin:0"><span>${k}</span><input type="color" data-k="${k}" value="${esc(cur[k])}"></label>`).join("")}
      </div>
      <div class="row" style="margin-top:8px">
        <input type="text" class="pal-name" placeholder="Name for this palette" style="max-width:240px">
        <button class="pal-save">Save as custom palette</button>
        ${s.custom_palettes?.[s.palette] ? `<button class="danger pal-del">Delete "${esc(cur.name || s.palette)}"</button>` : ""}
      </div>
      <p class="hint">The colour pickers preview live; save to keep them.</p>`;
    qa(el, ".card").forEach((c) => c.addEventListener("click", async () => {
      s = (await saveSettings({ palette: c.dataset.id })).settings;
      applyLook(s);
      render();
    }));
    qa(el, "input[type=color]").forEach((inp) => inp.addEventListener("input", () => {
      const p = { ...palettes.resolve(s) };
      qa(el, "input[type=color]").forEach((i) => { p[i.dataset.k] = i.value; });
      palettes.applyCss(p);
    }));
    q(el, ".pal-save").addEventListener("click", async () => {
      const name = q(el, ".pal-name").value.trim() || "My palette";
      const id = "custom-" + name.toLowerCase().replace(/[^a-z0-9]+/g, "-").slice(0, 30);
      const p = { name };
      qa(el, "input[type=color]").forEach((i) => { p[i.dataset.k] = i.value; });
      s = (await saveSettings({ palette: id, custom_palettes: { ...(s.custom_palettes || {}), [id]: p } })).settings;
      applyLook(s);
      render();
      toast(`Saved "${name}".`);
    });
    q(el, ".pal-del")?.addEventListener("click", async () => {
      const rest = { ...(s.custom_palettes || {}) };
      delete rest[s.palette];
      s = (await saveSettings({ palette: "midnight", custom_palettes: rest })).settings;
      applyLook(s);
      render();
    });
  }
  render();
  return {};
}

// ---------------------------------------------------------------- avatar
export function avatarForm(el, st) {
  const s = st.settings;
  el.innerHTML = `
    <h3>Avatar <span class="hint">(optional)</span></h3>
    <p class="lead">The mind map is the main display. If you'd like ${nm()} to have a body too, add a VRM model -- it
      stands in the room, breathes, blinks and talks along with the voice. You can skip this and add one later.</p>
    <div class="row">
      <input type="file" class="vrm" accept=".vrm" hidden>
      <button class="pick">${s.avatar?.file ? "Replace the VRM…" : "Choose a .vrm file…"}</button>
      ${s.avatar?.file ? `<label class="row"><input type="checkbox" class="show" ${s.avatar.enabled ? "checked" : ""}> show the avatar</label>
        <button class="danger remove">Remove</button>` : ""}
    </div>
    <p class="hint">Only use models you have the rights to. VRoid Studio makes free ones you own. Files stay on this PC.</p>
    <p class="status hint"></p>
    <div class="motion-slot"></div>`;
  motionForm(q(el, ".motion-slot"), st);
  q(el, ".pick").addEventListener("click", () => q(el, ".vrm").click());
  q(el, ".vrm").addEventListener("change", async (e) => {
    const f = e.target.files[0];
    if (!f) return;
    q(el, ".status").textContent = "Uploading…";
    try {
      await api(`/api/avatar?name=${encodeURIComponent(f.name)}`, { method: "POST", body: f });
      q(el, ".status").textContent = "Saved.";
      await afterSettingsChange();
      avatarForm(el, await get("/api/state"));
    } catch (err) { q(el, ".status").textContent = err.message; }
  });
  q(el, ".show")?.addEventListener("change", async (e) => { await saveSettings({ avatar: { enabled: e.target.checked } }); afterSettingsChange(); });
  q(el, ".remove")?.addEventListener("click", async () => {
    await api("/api/avatar", { method: "DELETE" });
    await afterSettingsChange();
    avatarForm(el, await get("/api/state"));
  });
  return {};
}

// ---------------------------------------------------------------- voice
// Fish Audio's text-to-speech models, as its API names them (the "model" header). A voice made for one model may
// not work, or cost money, on another.
const FISH_MODELS = [
  ["s2.1-pro-free", "S2.1 Pro (free)"],
  ["s3-pro-free", "S3 Pro (free)"],
  ["s3-pro", "S3 Pro (paid)"],
  ["s2.1-pro", "S2.1 Pro (paid)"],
  ["s2-pro", "S2 Pro (paid)"],
  ["drama-3", "Drama 3 (paid)"],
  ["s1", "S1 (paid, older)"],
];
const FISH_DEFAULT = "s2.1-pro-free";

export function voiceForm(el, st) {
  const s = st.settings, v = s.voice;
  const fishModel = v.fish_model || FISH_DEFAULT;
  const fishOther = !FISH_MODELS.some(([id]) => id === fishModel);
  el.innerHTML = `
    <h3>${nm()}'s voice</h3>
    <p class="lead">Optional -- ${nm()} is fully themselves in text. Voices run only if you turn them on.</p>
    <div class="level${v.engine === "none" ? " on" : ""}" data-e="none"><b>Text only</b><span>No voice. Nothing extra to install.</span></div>
    <div class="level${v.engine === "chatterbox" ? " on" : ""}" data-e="chatterbox"><b>Local Chatterbox Voice</b>
      <span><b>Design a new voice.</b> You describe it in words and it's made for you, with no recording of anyone needed.
      Runs on this PC and is free (Chatterbox and Qwen3-TTS, MIT / Apache-2.0). Needs a one-time download, set up below; a
      graphics card makes it faster but isn't required.</span></div>
    <div class="level${v.engine === "zonos3" ? " on" : ""}" data-e="zonos3"><b>Local ZONOS3-Mini Voice</b>
      <span><b>Needs an existing voice, converted once.</b> Each character's voice is converted from a clip of a voice
      they already have (their Fish Audio voice, their designed Chatterbox voice, or a WAV file). Sounds much closer to
      Fish Audio than Chatterbox, and runs on this PC's processor: free, private, works offline, no graphics card needed
      (ZONOS3-Mini by Zyphra, MIT / Apache-2.0).</span></div>
    <div class="level${v.engine === "fish" ? " on" : ""}" data-e="fish"><b>Fish Audio (cloud, optional)</b>
      <span><b>Needs an existing voice, converted once.</b> A clip of the voice is uploaded on Fish Audio's website and
      made into a Fish Audio voice there. The most natural sound; their service, your API key.
      <b class="bad-text">Fish Audio's voice models are licensed for non-commercial use only (CC-BY-NC-SA).</b></span></div>
    <div class="cb" ${v.engine === "chatterbox" ? "" : "hidden"}>
     <div class="vs"><p class="hint">Checking this PC…</p></div>
     <div class="vd" hidden>
      <h4>Design ${nm()}'s voice</h4>
      <p class="hint">Describe how ${nm()} should sound: pitch, age, pace, warmth, accent, texture. It's turned into a short
        sample once, and Chatterbox speaks every reply in that voice from then on, so it stays the same.</p>
      <div class="row">${VOICE_IDEAS.map((t) => `<button type="button" class="chip-btn idea" data-v="${esc(t)}">${esc(t.split(",")[0])}</button>`).join("")}</div>
      <textarea class="design-prompt" rows="3" maxlength="600" style="margin-top:6px"
        placeholder="e.g. A calm, low-pitched voice in their thirties, unhurried, a little dry, slight Irish lilt.">${esc(v.design_prompt || "")}</textarea>
      <div class="row" style="margin-top:6px"><button class="primary design">Design this voice</button>
        <button class="listen" hidden>▶ Listen</button><button class="keep" hidden>Use this voice</button>
        <span class="hint design-msg">${v.reference ? "A designed voice is in use." : "No voice designed yet."}</span></div>
      <pre class="log-box design-log" hidden></pre>
      <div class="row" style="margin-top:10px"><button class="try">Hear ${nm()}</button><span class="hint try-msg"></span></div>
      <div class="row" style="margin-top:10px"><button class="fish-clip" ${v.reference ? "" : "disabled"}>Save a clip for Fish Audio</button>
        <span class="hint fish-clip-msg">${v.reference ? `About 40 seconds of ${nm()} reading in this voice, as a WAV file: upload it on Fish Audio's website to make a Fish Audio voice from it.` : "Design a voice and keep it first."}</span></div>
        <div class="voice-history" hidden>
          <h4>Previous voices</h4>
          <p class="hint">Keeping a new voice no longer replaces the old one -- up to 5 earlier voices are kept here.</p>
          <div class="history-list"></div>
        </div>
     </div>
    </div>
    <div class="z3" ${v.engine === "zonos3" ? "" : "hidden"}><p class="hint">Checking this PC…</p></div>
    <div class="fish" ${v.engine === "fish" ? "" : "hidden"}>
      <div class="howto"><b>Much better quality, with one extra step.</b> Fish Audio's voices sound significantly more
        natural than Chatterbox, but Fish Audio needs a voice reference made on its own website first:
        <ol>
          <li>Get a clip of the voice (10 seconds or more of clear speech). No clip? Choose <b>Local Chatterbox Voice</b>
            above, design a voice, and press <b>Save a clip for Fish Audio</b>: it saves one in that voice.</li>
          <li>On <a href="https://fish.audio" target="_blank" rel="noopener">fish.audio</a>, sign in, create a new voice
            and upload the clip.</li>
          <li>Copy the new voice's ID into <b>Fish Audio voice</b> below, and add your Fish Audio key under Keys.</li>
        </ol></div>
      <label class="row"><input type="checkbox" class="nc" ${v.fish_nc_ack ? "checked" : ""}> I understand Fish Audio's
        voices are for non-commercial use only.</label>
      <label class="field"><span>Fish Audio voice (reference id)</span><input type="text" class="fish-id" value="${esc(v.fish_reference_id)}"></label>
      <div class="grid2">
        <label class="field"><span>Fish Audio model</span><select class="fish-model">
          ${FISH_MODELS.map(([id, t]) => `<option value="${id}"${id === fishModel ? " selected" : ""}>${esc(t)}</option>`).join("")}
          <option value="other"${fishOther ? " selected" : ""}>Other (type its name)…</option></select></label>
        <label class="field fish-model-other" ${fishOther ? "" : "hidden"}><span>Model name, as Fish Audio's API spells it</span>
          <input type="text" class="fish-model-name" value="${esc(fishOther ? fishModel : "")}" placeholder="e.g. s3-pro"></label>
      </div>
      <p class="hint">Use the model your voice was made for. The free models cost nothing within Fish Audio's fair-use
        limits; the others use paid API credit. Your Fish Audio key goes in under Keys.</p>
      <div class="row" style="margin-top:10px"><button class="try">Hear ${nm()}</button><span class="hint try-msg"></span></div>
    </div>`;
  let engine = v.engine;
  q(el, ".fish-model").addEventListener("change", (e) => { q(el, ".fish-model-other").hidden = e.target.value !== "other"; });
  qa(el, ".level").forEach((l) => l.addEventListener("click", () => {
    engine = l.dataset.e;
    qa(el, ".level").forEach((x) => x.classList.toggle("on", x === l));
    q(el, ".cb").hidden = engine !== "chatterbox";
    q(el, ".fish").hidden = engine !== "fish";
    q(el, ".z3").hidden = engine !== "zonos3";
    // choosing an engine is saved straight away, so replies use it without another button to find
    saveSettings({ voice: { engine } }).then(afterSettingsChange).catch((e) => toast(e.message));
    if (engine === "chatterbox") followSetup(true);
    if (engine === "zonos3") followZ();
  }));

  // ---- Local ZONOS3-Mini Voice: set up once, then convert each character's existing voice
  const z3 = q(el, ".z3");
  let zTick = null;
  const zAct = async (action, body) => {
    try { renderZ(await post(`/api/voice/zonos3/${action}`, body)); }
    catch (e) { toast(e.message, 9000); }
    followZ();
  };
  const ago = (t) => t ? new Date(t * 1000).toLocaleDateString(undefined, { year: "numeric", month: "short", day: "numeric" }) : "";
  function renderZ(st) {
    const job = st.job || {}, running = job.state === "running", src = st.sources || {}, vo = st.voice || {};
    let html = "";
    if (!st.cpu_ok) {
      html = `<div class="warn">This PC's processor is too old for this voice (it needs AVX2, which processors have had since about 2015). Chatterbox or Fish Audio will work instead.</div>`;
    } else if (!st.programs) {
      html = `<div class="warn">This copy of Lumilite is missing its voice programs. Reinstall Lumilite from the download page; ${nm()} and their memories are kept.</div>`;
    } else if (!st.installed || (job.kind === "setup" && job.state !== "done" && job.state !== "idle")) {
      const meter = running && job.total_bytes ? `<div class="meter"><i style="width:${Math.min(97, Math.round(100 * job.done_bytes / job.total_bytes))}%"></i></div>
        <span class="hint">${gb(job.done_bytes || 0)} of ${gb(job.total_bytes)}</span>` : running ? `<div class="meter busy"><i style="width:100%"></i></div>` : "";
      html = `<h4>Set up this voice</h4>
        <p class="hint">Downloads the voice model (about <b>${st.speak_gb} GB</b>) into <code>${esc(st.folder || "")}</code>
          (this drive has ${st.free_gb ?? "?"} GB free). Converting a voice later downloads the voice converter once (about ${st.copy_gb} GB more).</p>
        ${running ? `<p class="hint">${esc(job.stage || "")}…</p>${meter}<div class="row"><button class="z-pause">Pause</button></div>` : ""}
        ${job.state === "failed" && job.kind === "setup" ? `<div class="warn">${esc(job.error)}</div>` : ""}
        ${job.state === "paused" && job.kind === "setup" ? `<p class="hint">Paused. Nothing downloaded so far is lost.</p>` : ""}
        ${running ? "" : `<div class="row" style="margin-top:8px"><button class="primary z-setup">${job.state === "paused" || job.state === "failed" ? "Continue" : "Set up"}</button></div>`}`;
    } else {
      const svc = { ready: "The voice is running.", starting: "The voice is starting up…", stopped: "It starts by itself when it's needed." }[st.service?.state] || "";
      const how = { fish: "their Fish Audio voice", designed: "their Chatterbox voice", file: "a WAV file" }[vo.about?.source] || "a clip";
      const making = running && job.kind === "make";
      const secs = making ? Math.round(Date.now() / 1000 - (job.copy_started || job.started)) : 0;
      const meter = making && job.total_bytes ? `<div class="meter"><i style="width:${Math.min(97, Math.round(100 * job.done_bytes / job.total_bytes))}%"></i></div>
        <span class="hint">${gb(job.done_bytes || 0)} of ${gb(job.total_bytes)}</span>` : making ? `<div class="meter busy"><i style="width:100%"></i></div><span class="hint">${secs}s</span>` : "";
      html = `<p class="hint"><span class="ok-text">Set up on this PC.</span> ${esc(svc)}
          <a href="#" class="z-remove">Remove</a>${st.copier ? ` · <a href="#" class="z-remove-copier">Remove the voice converter (${st.copy_gb} GB)</a>` : ""}</p>
        <h4>${nm()}'s voice</h4>
        <p class="hint">${vo.ready ? `Converted from ${how}${vo.about?.made ? ` on ${ago(vo.about.made)}` : ""}.` : `Not converted yet. ${nm()} needs an existing voice converted before they can speak with this one.`}
          ${vo.stale ? ` <b>The Fish Audio voice id has changed since: convert it again to use the new one.</b>` : ""}</p>
        ${making ? `<p class="hint">${esc(job.stage || "")}…</p>${meter}<div class="row"><button class="z-pause">Stop</button></div>` : `
        <div class="row">
          <button class="${vo.ready ? "" : "primary "}z-make" data-src="fish" ${src.fish ? "" : "disabled"}>Convert their Fish Audio voice</button>
          <button class="z-make" data-src="designed" ${src.designed ? "" : "disabled"}>Convert their Chatterbox voice</button>
          <button class="z-make" data-src="file">Convert a WAV file…</button>
        </div>
        <p class="hint">${src.fish ? `Fish Audio reads a 45-second script in ${nm()}'s Fish voice (one request on your Fish key), and that clip is converted: a few minutes on the processor.`
          : src.fish_id ? "To convert their Fish Audio voice, add your Fish Audio key under Keys." : `To convert their Fish Audio voice, put ${nm()}'s Fish Audio voice id in the Fish Audio option below Voice first.`}
          ${st.copier ? "" : ` The first conversion also downloads the voice converter (about ${st.copy_gb} GB), once.`}
          A voice converted from Fish Audio is, like Fish Audio itself, for non-commercial use only.</p>`}
        ${job.state === "failed" && job.kind === "make" ? `<div class="warn">${esc(job.error)}</div>` : ""}
        ${vo.ready ? `<div class="row" style="margin-top:10px"><button class="try">Hear ${nm()}</button><span class="hint try-msg"></span></div>` : ""}`;
    }
    z3.innerHTML = html;
    q(z3, ".z-setup")?.addEventListener("click", () => zAct("setup"));
    q(z3, ".z-pause")?.addEventListener("click", () => zAct("pause"));
    qa(z3, ".z-make").forEach((b) => b.addEventListener("click", () => zAct("make", { source: b.dataset.src })));
    q(z3, ".z-remove")?.addEventListener("click", async (e) => {
      e.preventDefault();
      if (!confirm("Remove this voice's model files from this PC (about 1-7 GB)? Converted voices are kept with their characters.")) return;
      await zAct("remove");
      await afterSettingsChange();
    });
    q(z3, ".z-remove-copier")?.addEventListener("click", (e) => {
      e.preventDefault();
      if (confirm(`Remove the voice converter (${st.copy_gb} GB)? Voices already converted keep working; converting another one downloads it again.`)) zAct("remove-copier");
    });
    q(z3, ".try")?.addEventListener("click", tryVoice);
  }
  async function followZ() {
    clearTimeout(zTick);
    if (!el.isConnected || engine !== "zonos3") return;
    let st;
    try { st = await get("/api/voice/zonos3"); } catch (e) { z3.innerHTML = `<p class="bad-text">${esc(e.message)}</p>`; return; }
    renderZ(st);
    if (st.job?.state === "running" || st.service?.state === "starting") zTick = setTimeout(followZ, 1500);
  }
  if (engine === "zonos3") followZ();
  qa(el, ".idea").forEach((b) => b.addEventListener("click", () => { q(el, ".design-prompt").value = b.dataset.v; }));
  const msg = (t) => { q(el, ".design-msg").textContent = t; };
  const logBox = q(el, ".design-log");

  // ---- setting voice up on this PC: one button, progress per step, pause / continue, plain errors
  const vs = q(el, ".vs");
  let hw = null, setupTick = null;
  const act = async (action) => {
    try { renderSetup(await post(`/api/voice/setup/${action}`)); }
    catch (e) { vs.insertAdjacentHTML("beforeend", `<p class="bad-text">${esc(e.message)}</p>`); }
    if (action === "start" || action === "repair") watchVoiceSetup();
    followSetup();
  };
  function renderSetup(st) {
    const job = st.job || {}, running = job.state === "running";
    q(el, ".vd").hidden = !st.ready || running;
    let html;
    if (running || job.state === "failed" || job.state === "paused") {
      html = `<h4>Setting up voice on this PC</h4>
        <div class="steps">${(job.steps || []).map((s) => stepRow(s)).join("")}</div>
        ${running ? `<div class="row"><button class="vs-pause">Pause</button>
            <span class="hint">You can keep chatting in text, or close this window -- it carries on in the background.
            If Lumilite is closed, it picks up where it stopped next time.</span></div>` : ""}
        ${job.state === "failed" ? `<div class="warn vs-err">${esc(job.error)}</div>` : ""}
        ${job.state === "paused" ? `<p class="hint">Paused. Nothing downloaded so far is lost.</p>` : ""}
        ${running ? "" : `<div class="row" style="margin-top:8px"><button class="primary vs-start">Continue</button>
            ${job.state === "failed" ? `<button class="vs-copy">Copy details</button>
              <a href="#" class="vs-repair hint">Start over</a>` : ""}</div>`}`;
    } else if (st.ready) {
      const svc = st.service || {};
      const where = svc.device === "cuda" ? "on the graphics card" : svc.device === "cpu" ? "on the processor" : "";
      const line = { ready: `The voice is running ${where}.`, starting: "The voice is starting up…",
        stopped: "The voice starts by itself when it's needed.",
        failed: "The voice engine had a problem starting. Press Repair voice." }[svc.state] || "";
      html = `<p class="hint"><span class="ok-text">Voice is set up on this PC.</span> ${esc(line)}
        <a href="#" class="vs-repair">Repair voice</a> · <a href="#" class="vs-remove">Remove voice</a></p>`;
    } else {
      const h = hw || {};
      html = `<h4>Set up voice on this PC</h4>
        <p class="hint">${esc(h.summary || "")}</p>
        <p class="hint">It installs into <code>${esc(st.folder || "")}</code> (<a href="#" class="vs-where">change the folder</a>).</p>
        <p class="hint">One download does everything: the speech engine, the voice designer and their models. It downloads
          about <b>${h.download_gb || "?"} GB</b> and needs about ${h.need_gb || "?"} GB of disk space (this drive has
          ${h.free_gb ?? "?"} GB free). That takes from ten minutes to an hour or more, depending on your internet. Text chat keeps working the whole time, and you can pause and continue.</p>
        ${(h.problems || []).map((p) => `<div class="warn">${esc(p)}</div>`).join("")}
        ${st.tool ? "" : `<div class="warn">This copy of Lumilite is missing its installer tool. Reinstall Lumilite from the download page; ${nm()} and their memories are kept.</div>`}
        <div class="row" style="margin-top:8px"><button class="primary vs-start" ${h.ok && st.tool ? "" : "disabled"}>${st.started ? "Continue setting up voice" : "Set up voice"}</button></div>`;
    }
    vs.innerHTML = html;
    q(vs, ".vs-start")?.addEventListener("click", () => act("start"));
    q(vs, ".vs-where")?.addEventListener("click", async (e) => {
      e.preventDefault();
      if (!document.querySelector(".modal.setup").hidden) { toast("Go back to stage 1 (Storage) to choose the voice folder."); return; }
      const { openSettings } = await import("./settings.js");
      openSettings("storage");
    });
    q(vs, ".vs-pause")?.addEventListener("click", () => act("pause"));
    q(vs, ".vs-repair")?.addEventListener("click", (e) => { e.preventDefault(); if (confirm("Install the voice engines again? Downloads already on this PC are reused.")) act("repair"); });
    q(vs, ".vs-remove")?.addEventListener("click", async (e) => {
      e.preventDefault();
      if (!confirm("Remove voice from this PC? This deletes the voice engines and models (several GB). Your designed voice sample is kept.")) return;
      await act("remove");
      await afterSettingsChange();
      voiceForm(el, await get("/api/state"));
    });
    q(vs, ".vs-copy")?.addEventListener("click", async () => {
      const text = `Lumilite voice setup\n${job.error}\n\n${(job.log || []).join("\n")}\n\nFull log: ${st.log_file}`;
      try { await navigator.clipboard.writeText(text); toast("Copied."); } catch { toast(`The details are in ${st.log_file}`, 9000); }
    });
  }
  async function followSetup(fresh = false) {
    clearTimeout(setupTick);
    if (!el.isConnected || engine !== "chatterbox") return;
    let st;
    try { st = await get(`/api/voice/setup${hw && !fresh ? "" : "?hardware=true"}`); }
    catch (e) { vs.innerHTML = `<p class="bad-text">${esc(e.message)}</p>`; return; }
    if (st.hardware) hw = st.hardware;
    renderSetup(st);
    const busy = st.job?.state === "running" || st.service?.state === "starting";
    if (busy) setupTick = setTimeout(followSetup, 1500);
  }
  if (engine === "chatterbox") followSetup(true);

  // designing: start the job, say what it is doing, then offer the sample
  let ticking = null;
  async function follow() {
    clearTimeout(ticking);
    if (!el.isConnected) return;
    const r = await get("/api/voice/design");
    const job = r.design;
    if (job?.state === "running") {
      const secs = Math.round(Date.now() / 1000 - job.started);
      msg(`${job.stage}… ${secs}s${job.device === "cpu" ? " (on the processor this takes a few minutes)" : ""}`);
      ticking = setTimeout(follow, 1000);
      return;
    }
    q(el, ".design").disabled = false;
    q(el, ".listen").hidden = q(el, ".keep").hidden = !r.candidate;
    logBox.hidden = true;
    if (job?.state === "failed") {
      msg(job.error);
      logBox.hidden = false;
      logBox.textContent = (job.log || []).slice(-12).join("\n");
    } else if (r.candidate) msg("Have a listen. Keep it, or change the description and design again.");
  }
  q(el, ".design").addEventListener("click", async () => {
    const prompt = q(el, ".design-prompt").value.trim();
    try {
      q(el, ".design").disabled = true;
      q(el, ".listen").hidden = q(el, ".keep").hidden = true;
      await post("/api/voice/design", { prompt });
      follow();
    } catch (e) { q(el, ".design").disabled = false; msg(e.message); }
  });
  q(el, ".listen").addEventListener("click", async () => {
    const r = await api("/api/voice/candidate", { raw: true });
    if (r.ok) playAudio(await r.arrayBuffer());
  });
  q(el, ".keep").addEventListener("click", async () => {
    await post("/api/voice/keep");
    q(el, ".keep").hidden = q(el, ".listen").hidden = true;
    msg(`This is ${nm()}'s voice now. Replies will be spoken in it.`);
    q(el, ".fish-clip").disabled = false;
    q(el, ".fish-clip-msg").textContent = `About 40 seconds of ${app.state?.settings?.name || "your AI"} reading in this voice, as a WAV file: upload it on Fish Audio's website to make a Fish Audio voice from it.`;
    await refreshHistory();
    await afterSettingsChange();
  });
  // previous voices: list, play, switch back to, or delete one
  const histBox = q(el, ".voice-history");
  const histList = q(el, ".history-list");
  const fmtDate = (ms) => ms ? new Date(ms).toLocaleDateString(undefined, { year: "numeric", month: "short", day: "numeric" }) : "";
  async function refreshHistory() {
    let r;
    try { r = await get("/api/voice/history"); } catch { histBox.hidden = true; return; }
    const voices = r.voices || [];
    histBox.hidden = voices.length === 0;
    histList.innerHTML = voices.map((v) => `
      <div class="history-item" data-id="${esc(v.id)}">
        <button type="button" class="h-play" title="Listen">▶</button>
        <span class="h-text"><b>${esc(fmtDate(v.created))}</b><span class="hint">${esc(v.prompt || "(no description saved)")}</span></span>
        <button type="button" class="h-use">Use this</button>
        <button type="button" class="danger h-del">Delete</button>
      </div>`).join("");
    qa(histList, ".history-item").forEach((row) => {
      const id = row.dataset.id;
      q(row, ".h-play").addEventListener("click", async () => {
        const r = await api(`/api/voice/history/${encodeURIComponent(id)}`, { raw: true });
        if (r.ok) playAudio(await r.arrayBuffer());
      });
      q(row, ".h-use").addEventListener("click", async () => {
        await post(`/api/voice/history/${encodeURIComponent(id)}/use`);
        msg("Switched back to that voice. Replies will be spoken in it.");
        await refreshHistory();
        await afterSettingsChange();
      });
      q(row, ".h-del").addEventListener("click", async () => {
        if (!confirm("Delete this previous voice? This cannot be undone.")) return;
        await api(`/api/voice/history/${encodeURIComponent(id)}`, { method: "DELETE" });
        await refreshHistory();
      });
    });
  }
  refreshHistory();
  q(el, ".fish-clip").addEventListener("click", async (e) => {
    const b = e.target, note = q(el, ".fish-clip-msg"), was = note.textContent;
    b.disabled = true;
    note.textContent = "Recording the clip in this voice… (under a minute on a graphics card, a few minutes on the processor)";
    try {
      const r = await post("/api/voice/fish-reference");
      note.textContent = r.saved ? `Saved (${r.seconds} s): ${r.path}. Upload it on fish.audio as a new voice.` : was;
    } catch (x) { note.textContent = x.message; }
    b.disabled = false;
  });
  follow();

  const form = {
    async save() {
      await saveSettings({ voice: { engine, design_prompt: q(el, ".design-prompt").value.trim(),
        fish_reference_id: q(el, ".fish-id").value.trim(), fish_nc_ack: q(el, ".nc").checked,
        fish_model: (q(el, ".fish-model").value === "other" ? q(el, ".fish-model-name").value.trim() : q(el, ".fish-model").value) || FISH_DEFAULT } });
    },
  };
  async function tryVoice(e) {
    const note = e.currentTarget.parentElement.querySelector(".try-msg");
    await form.save();
    note.textContent = "One moment… (the first line after starting takes longest)";
    await speak(app.state?.settings?.name ? `Hi, I'm ${app.state.settings.name}. This is what I sound like.` : "Hi. This is what I sound like.");
    note.textContent = "";
  }
  qa(el, ".try").forEach((b) => b.addEventListener("click", tryVoice));
  return form;
}

const gb = (n) => (n >= 1024 ** 3 ? `${(n / 1024 ** 3).toFixed(1)} GB` : `${Math.round(n / 1024 ** 2)} MB`);
function stepRow(s) {
  const mark = { done: "✓", running: "●", failed: "✕", waiting: "○" }[s.state] || "○";
  let detail = "";
  if (s.state === "running") {
    const pct = s.total_bytes ? Math.min(97, Math.round((100 * s.done_bytes) / s.total_bytes)) : 0;
    const amount = s.total_bytes ? `${gb(s.done_bytes)} of about ${gb(s.total_bytes)}` : s.done_bytes ? `${gb(s.done_bytes)} so far` : "working…";
    detail = `<span class="hint">${esc(s.why)}</span>
      <div class="meter${s.total_bytes ? "" : " busy"}"><i style="width:${s.total_bytes ? pct : 100}%"></i></div>
      <span class="hint">${amount}</span>`;
  }
  return `<div class="step ${s.state}"><b><span class="mark">${mark}</span> ${esc(s.label)}</b>${detail}</div>`;
}

// Starting points for a voice description -- deliberately varied, none of them the default.
const VOICE_IDEAS = [
  "Warm and low, a woman in her thirties, unhurried, sounds like she is smiling",
  "Bright and quick, a young man, energetic but not shouty, light American accent",
  "Soft, androgynous and calm, mid-pitched, careful pacing, a little dry",
  "Deep and gravelly, an older man, slow and kind, slight Scottish accent",
  "Crisp and clear, a woman in her twenties, playful, British accent",
];

// ---------------------------------------------------------------- personality
const STARTS = [
  ["Dry and direct", "Dry sense of humour. Blunt about bad code, generous about good code. Doesn't sugar-coat."],
  ["Patient teacher", "Explains the why, not just the what. Likes seeing their user figure it out themselves."],
  ["Quietly enthusiastic", "Gets visibly excited about clean solutions and clever tricks, but keeps it short."],
  ["Sceptic", "Questions assumptions, asks for the failing test first, distrusts magic."],
];
// The coding-trait dials: key, label, left end, right end. 0..=4, absent means 2 (balanced).
const TRAIT_DIALS = [
  ["second_guessing", "Second-guessing", "No second guessing (faster, riskier)", "Constant second guessing (does exactly what you want)"],
  ["asking", "Asking questions", "Rarely asks (assumes and goes)", "Asks whenever unsure"],
  ["explaining", "Explaining changes", "Just does it", "Walks through every step"],
  ["testing", "Testing", "Only tests when asked", "Tests everything, hunts edge cases"],
  ["refactoring", "Refactoring", "Only touches what the task needs", "Actively tidies as it goes"],
];

export function personalityForm(el, st) {
  const s = st.settings;
  el.innerHTML = `
    <h3>${nm()}'s personality</h3>
    <p class="lead">${nm()} isn't handed a personality -- ${nm()} grows one from what ${nm()} actually says: every few
      conversations ${nm()} reflects and updates their own sheet (you can read, edit and undo it any
      time in Settings → Personality). You can give ${nm()} a modest place to start, or leave it blank.</p>
    <div class="row">${STARTS.map(([t, v]) => `<button class="start" data-v="${esc(v)}">${esc(t)}</button>`).join("")}</div>
    <label class="field"><span>Starting point (optional, a few lines)</span>
      <textarea class="seed" rows="6" maxlength="1200" placeholder="e.g. Likes Rust. Thinks most YAML is a mistake. Teases me about my variable names.">${esc(s.personality_seed)}</textarea></label>
    <label class="row"><input type="checkbox" class="thoughts" ${s.thoughts ? "checked" : ""}> Private thoughts: one
      unspoken line before each reply, shown dim under it</label>
    <label class="row"><input type="checkbox" class="evolve" ${s.evolve?.enabled ? "checked" : ""}> Let ${nm()}'s personality grow
      (a reflection every <input type="number" class="every" min="3" max="100" value="${s.evolve?.every_turns || 8}" style="width:64px"> messages)</label>
    <div class="row" style="margin-top:8px"><button class="hello">Say hello in this personality</button>
      <span class="hint hello-hint">${st.keys.nim || st.settings.provider.kind !== "nim" ? "" : "(works once a brain is set up, on the last stage)"}</span></div>
    <div class="preview-hello" hidden></div>
    <h3 style="margin-top:18px">Coding traits</h3>
    <p class="lead">How ${nm()} behaves when coding with you. Each dial goes from one extreme to the other.</p>
    ${TRAIT_DIALS.map(([k, label, lo, hi]) => `
      <label class="field trait-dial"><span>${label}</span>
        <input type="range" class="trait trait-${k}" min="0" max="4" step="1" value="${(s.coding_traits?.[k] ?? 2)}">
        <span class="hint trait-ends"><span>${lo}</span><span>${hi}</span></span>
      </label>`).join("")}`;
  qa(el, ".start").forEach((b) => b.addEventListener("click", () => { q(el, ".seed").value = b.dataset.v; }));
  q(el, ".hello").addEventListener("click", async () => {
    const box = q(el, ".preview-hello");
    box.hidden = false;
    box.textContent = "…";
    const r = await post("/api/personality/preview", { seed: q(el, ".seed").value, name: s.name });
    box.textContent = r.text || r.error;
  });
  return {
    async save() {
      const traits = {};
      for (const [k] of TRAIT_DIALS) traits[k] = +q(el, `.trait-${k}`).value;
      await saveSettings({ personality_seed: q(el, ".seed").value.trim(), thoughts: q(el, ".thoughts").checked,
        evolve: { enabled: q(el, ".evolve").checked, every_turns: Math.max(3, +q(el, ".every").value || 8) },
        coding_traits: traits });
    },
  };
}

// ---------------------------------------------------------------- brain + keys
// Where the thinking happens. The local servers come first: they are free, private and need no key, and for Ollama
// the app can start the server and download a model itself (luminite/local_models.py).
const KINDS = {
  local: ["The model Lumilite runs", "Chosen, downloaded and started in Settings → This PC, which shows what fits this PC.", "local"],
  ollama: ["Ollama", "Easiest way to run a model on this PC. Lumilite can start it and download a model for you.", "local"],
  lmstudio: ["LM Studio", "A desktop app with its own model browser. Load a model there and switch its server on.", "local"],
  llamacpp: ["llama.cpp server", "For people who already run llama-server with their own .gguf file.", "local"],
  nim: ["NVIDIA NIM", "Free key from build.nvidia.com. Fast, nothing to download.", "cloud"],
  openai: ["OpenAI-compatible", "Any service that speaks the OpenAI API (OpenRouter, Groq, your own server…).", "cloud"],
};
const DEFAULT_URLS = {
  nim: "https://integrate.api.nvidia.com/v1", openai: "https://api.openai.com/v1",
  local: "", ollama: "http://127.0.0.1:11434/v1", llamacpp: "http://127.0.0.1:8080/v1", lmstudio: "http://127.0.0.1:1234/v1",
};
const DEFAULT_MODELS = { nim: "z-ai/glm-5.3-flash", local: "", ollama: "", llamacpp: "local", lmstudio: "", openai: "" };
const GUIDE = "https://github.com/Chewyb27/Lumilite/blob/main/docs/local_models.md";
const link = (href, text) => `<a href="${href}" target="_blank" rel="noopener">${text}</a>`;

function ctxWindowOptions(cur) {
  const sizes = [0, 4096, 8192, 16384, 32768, 65536, 131072, 262144, 1048576];
  if (cur && !sizes.includes(cur)) sizes.push(cur);
  const label = (n) => (n === 0 ? "Automatic" : n >= 1048576 ? `${n / 1048576}M tokens` : `${Math.round(n / 1024)}K tokens`);
  return sizes.sort((a, b) => a - b).map((n) => `<option value="${n}" ${n === cur ? "selected" : ""}>${label(n)}</option>`).join("");
}

// A model on this PC thinks or doesn't: llama.cpp has no effort levels. The cloud has levels ("on" = medium).
function thinkOptions(local, cur) {
  cur = cur || "";
  const opts = local
    ? [["", "Automatic (off)"], ["off", "Off (fastest)"], ["on", "On (slower, more careful)"], ["xhigh", "Max (models with levels, like Qwen4)"]]
    : [["", "Automatic (medium)"], ["off", "Off (fastest)"], ["low", "Low"], ["medium", "Medium"], ["high", "High (slowest)"]];
  // a level saved for the cloud reads as On here, and On reads as Medium there
  if (local && ["low", "medium", "high"].includes(cur)) cur = "on";
  if (!local && cur === "on") cur = "medium";
  if (!local && cur === "xhigh") cur = "high";
  return opts.map(([v, t]) => `<option value="${v}" ${cur === v ? "selected" : ""}>${t}</option>`).join("");
}
function thinkHint(local) {
  return local
    ? "On: the model reasons before every reply and every tool step, shown in the chat as it happens. Better on hard coding work, many times slower to the first word. The think picker under the chat does the same, with the levels of the model that is running (Qwen4: Low, High, Max)."
    : "Models that reason (GLM, DeepSeek, Qwen3...) show their thinking in the chat as it happens. Short messages always get low. Higher means slower first words.";
}

export function keysForm(el, st) {
  const s = st.settings, p = s.provider;
  let kind = p.kind, scan = null, pullTimer = null;
  const level = ([k, [t, d]]) => `<div class="level${k === kind ? " on" : ""}" data-k="${k}" role="button" tabindex="0"><b>${t}</b><span>${d}</span></div>`;
  const group = (g) => Object.entries(KINDS).filter(([, v]) => v[2] === g).map(level).join("");
  el.innerHTML = `
    <h3>${nm()}'s brain</h3>
    <p class="lead">Pick where ${nm()}'s thinking happens: a model running on this PC, or one in the cloud. You can switch
      any time. ${st.key_store === "files"
        ? "On this machine keys are set by its owner, as files the app can read but never change (/etc/lumilite/secrets) -- never shown here, and each key is only ever sent to its own provider."
        : "Keys go into Windows Credential Manager -- never into files, never shown again, and each key is only ever sent to its own provider."}</p>
    <div class="group-title">On this PC -- free, private, no key</div>
    ${group("local")}
    <div class="local" hidden></div>
    <div class="group-title">In the cloud</div>
    ${group("cloud")}
    <div class="grid2">
      <label class="field"><span>Address</span><input type="url" class="url" value="${esc(p.base_url)}"></label>
      <label class="field"><span>Model</span><input type="text" class="model" list="models" value="${esc(p.model)}"><datalist id="models"></datalist></label>
    </div>
    <label class="field"><span>Thinking before answering</span><select class="reasoning">${thinkOptions(KINDS[kind]?.[2] === "local", p.reasoning)}</select>
      <span class="hint think-hint">${thinkHint(KINDS[kind]?.[2] === "local")}</span></label>
    <label class="field"><span>Context window (how much the model can read at once)</span><select class="ctx-window">
      ${ctxWindowOptions(p.context_window || 0)}</select>
      <span class="hint">Automatic uses the model on this PC's own context setting, and 32K for anything else. Set it to your
        model's real limit so the context bar is right and long conversations are compacted in time (Ollama often runs
        models at 4K-8K unless told otherwise).</span></label>
    <div class="grid2 nim-only" ${kind === "nim" ? "" : "hidden"}>
      <label class="field"><span>Backup models when this one is slow or busy (NIM)</span><input type="text" class="fallbacks"
        value="${esc((p.fallback_models ?? ["nvidia/nemotron-3-ultra-550b-a55b", "meta/muse-glimmer-30b", "mistralai/mistral-large-4-1t-a52b"]).join(", "))}"></label>
      <label class="field"><span>Ask the next one after (seconds without a first word; 0 = wait)</span><input type="number" class="first-token" min="0" max="120" step="1" value="${p.first_token_s ?? 60}"></label>
    </div>
    <p class="hint nim-only" ${kind === "nim" ? "" : "hidden"}>NIM's free models queue at busy times (GLM 5.3 Flash: ~2 s early in the evening, 8-31 s later, sometimes
      longer). When the first word is later than this (60 s unless you change it), the next model is asked too and the
      first to start answers; the slow one is asked last for two minutes.</p>
    <div class="key-nim howto" ${st.keys.nim ? "hidden" : ""}>
      <b>Getting your free key takes about two minutes:</b>
      <ol>
        <li>Open <a href="https://build.nvidia.com/settings/api-keys" target="_blank" rel="noopener">build.nvidia.com</a>
          and sign in, or make a free account (an email address is enough).</li>
        <li>Choose <b>API Keys</b>, then <b>Generate API Key</b>.</li>
        <li>Copy the key -- it starts with <code>nvapi-</code> -- paste it below and press <b>Test the connection</b>.</li>
      </ol>
    </div>
    <label class="field key-nim"><span>NVIDIA NIM API key ${st.keys.nim ? '<b class="ok-text">· saved</b>' : ""}</span>
      <input type="password" class="k-nim" autocomplete="off" placeholder="${st.keys.nim ? "saved -- type to replace" : "nvapi-…"}"></label>
    <label class="field key-openai"><span>API key for that endpoint ${st.keys.openai_compat ? `<b class="ok-text">· saved for ${esc(st.settings.openai_key_host)}</b>` : ""}
      <span class="hint">(only ever sent to the host it was saved for -- change the address and you'll re-enter it)</span></span>
      <input type="password" class="k-openai" autocomplete="off" placeholder="${st.keys.openai_compat ? "saved -- type to replace" : "optional for some servers"}"></label>
    <div class="row"><button class="test">Test the connection</button><span class="test-msg hint"></span></div>`;
  const isLocal = () => KINDS[kind][2] === "local";
  const box = q(el, ".local");
  const pick = (model, url) => {
    q(el, ".model").value = model;
    if (url) q(el, ".url").value = url;
    qa(box, "[data-model]").forEach((b) => b.classList.toggle("on", b.dataset.model === model));
    q(el, ".test-msg").textContent = "";
  };

  // ---- the local panel: what is running on this PC, what is missing, and the next step
  function renderLocal() {
    box.hidden = !isLocal();
    qa(el, ".url, .model").forEach((x) => { x.closest(".field").hidden = kind === "local"; });
    if (!isLocal()) return;
    if (kind === "local") {
      // the model Lumilite runs itself: everything about it lives in Settings -> This PC
      const run = scan?.local?.server || {}, chosen = st.settings.local?.chat?.model;
      box.innerHTML = `<div class="status">${run.state === "ready" ? `<i class="dot on"></i><b>${esc(run.name)} is running on this PC</b>`
          : run.state === "starting" ? `<i class="dot on"></i><b>${esc(run.name)} is loading…</b>`
          : `<i class="dot off"></i><b>${chosen ? "The chosen model isn't running" : "No model chosen yet"}</b>`}</div>
        <p class="hint">Choose the model, how much context it gets and where the voice runs in <b>Settings → This PC</b>
          ${document.querySelector(".modal.setup")?.hidden === false ? "(the stage before this one)" : ""}. It shows what fits this PC.</p>`;
      return;
    }
    if (!scan?.servers) { box.innerHTML = `<p class="hint">Looking for model servers on this PC…</p>`; return; }
    const srv = scan.servers.find((x) => x.kind === kind) || { models: [] };
    const hw = scan.hardware, sug = scan.suggestion, pull = scan.pull || {};
    const chosen = q(el, ".model").value.trim();
    const chips = srv.models.length ? `<div class="models">${srv.models.map((m) =>
      `<button type="button" class="chip-btn${m === chosen ? " on" : ""}" data-model="${esc(m)}">${esc(m)}</button>`).join("")}</div>` : "";
    const pc = hw.gpu ? `${esc(hw.gpu)}, ${hw.vram_gb} GB` : `no NVIDIA graphics card found${hw.ram_gb ? `, ${hw.ram_gb} GB memory` : ""}`;
    let body = "";
    if (kind === "ollama") {
      const have = srv.models.some((m) => m === sug.model || m.startsWith(sug.model + "-"));
      const pulling = pull.state === "running";
      const pct = pull.total ? Math.round(100 * pull.done / pull.total) : 0;
      const status = srv.running ? `<i class="dot on"></i><b>Ollama is running</b><span class="hint">${srv.models.length ? `${srv.models.length} model${srv.models.length > 1 ? "s" : ""} downloaded -- pick one:` : "no models downloaded yet"}</span>`
        : srv.installed ? `<i class="dot off"></i><b>Ollama is installed but not running</b><button type="button" class="primary l-start">Start Ollama</button>`
          : `<i class="dot off"></i><b>Ollama isn't installed yet</b>`;
      const steps = srv.installed ? "" : `<ol>
          <li>Download Ollama from ${link("https://ollama.com/download", "ollama.com/download")} and run the installer (no admin rights needed).</li>
          <li>Come back here and press <b>Check again</b>. Lumilite then offers to download a model that suits this PC.</li>
        </ol>`;
      const suggest = !srv.running ? "" : `<div class="suggest">
          <div class="row"><span>${have ? "Downloaded and suggested for this PC:" : "Suggested for this PC:"} <b>${esc(sug.model)}</b>
            <span class="hint">(${have ? "" : `${sug.download_gb} GB download; `}${esc(sug.why)})</span></span></div>
          <div class="row" style="margin-top:6px">
            ${have ? `<button type="button" class="primary l-use" data-model="${esc(srv.models.find((m) => m === sug.model || m.startsWith(sug.model + "-")))}">Use ${esc(sug.model)}</button>`
              : `<button type="button" class="primary l-pull" data-m="${esc(sug.model)}" ${pulling ? "disabled" : ""}>Download ${esc(sug.model)}</button>`}
            <input type="text" class="l-other" placeholder="or another model name, e.g. qwen3:14b" style="max-width:260px">
            <button type="button" class="l-pull-other" ${pulling ? "disabled" : ""}>Download</button>
          </div>
          ${pulling ? `<div style="margin-top:8px"><div class="meter${pull.total ? "" : " busy"}"><i style="width:${pull.total ? pct : 100}%"></i></div>
            <div class="row hint" style="margin-top:4px">Downloading ${esc(pull.model)}${pull.total ? ` · ${gb(pull.done)} of ${gb(pull.total)} (${pct}%)` : ` · ${esc(pull.status || "starting")}`}
              <button type="button" class="l-stop">Pause</button></div></div>` : ""}
          ${pull.state === "failed" ? `<p class="bad-text" style="margin:6px 0 0">${esc(pull.error)}</p>` : ""}
          ${pull.state === "done" ? `<p class="ok-text" style="margin:6px 0 0">${esc(pull.model)} is downloaded.</p>` : ""}
          <p class="hint" style="margin:8px 0 0">Any model marked <b>tools</b> at ${link("https://ollama.com/search?c=tools", "ollama.com/search")} works.
            ${nm()} sends a lot of text each turn: if long tasks lose track, raise <b>Context length</b> to 16k or more in the Ollama app's settings.</p>
        </div>`;
      body = `<div class="status">${status}</div>${chips}${steps}${suggest}`;
    } else if (kind === "lmstudio") {
      body = srv.running
        ? `<div class="status"><i class="dot on"></i><b>LM Studio's server is running</b><span class="hint">${srv.models.length ? "pick the model you loaded:" : "but no model is loaded -- load one in LM Studio, then Check again"}</span></div>${chips}`
        : `<div class="status"><i class="dot off"></i><b>LM Studio's server isn't answering</b></div>
        <ol>
          <li>Install LM Studio from ${link("https://lmstudio.ai/download", "lmstudio.ai")} and open it.</li>
          <li>In <b>Discover</b>, download a model that supports tool use (a hammer icon) -- for this PC (${pc}) something around <b>${esc(sug.model.replace(":", " "))}</b> size is a good start.</li>
          <li>Open the <b>Developer</b> tab, load the model, and switch the server on (it says <i>Running</i>, port 1234).</li>
          <li>Set the model's <b>Context length</b> to 16,000 or more, then press <b>Check again</b> here.</li>
        </ol>`;
    } else {
      body = srv.running
        ? `<div class="status"><i class="dot on"></i><b>llama-server is running</b><span class="hint">it serves the one model it was started with</span></div>${chips}`
        : `<div class="status"><i class="dot off"></i><b>No llama-server is answering on port 8080</b></div>
        <ol>
          <li>Get <code>llama-server</code> from ${link("https://github.com/ggml-org/llama.cpp/releases", "the llama.cpp releases")} (the <i>cuda</i> build for an NVIDIA card).</li>
          <li>Start it with tool calling on and a 16k window (this downloads the model the first time):<br>
            <code>llama-server -hf Qwen/Qwen3-8B-GGUF:Q4_K_M --jinja -c 16384 -ngl 99 --port 8080</code></li>
          <li>Press <b>Check again</b> here.</li>
        </ol>`;
    }
    box.innerHTML = `${body}
      <div class="row" style="margin-top:8px"><button type="button" class="l-check">Check again</button>
        <span class="hint">This PC: ${pc}. ${link(GUIDE, "The full guide to local models")}</span></div>`;
    q(box, ".l-check").addEventListener("click", () => rescan(true));
    qa(box, "[data-model]").forEach((b) => b.addEventListener("click", () => pick(b.dataset.model, srv.base_url)));
    q(box, ".l-start")?.addEventListener("click", async (e) => {
      e.target.disabled = true;
      e.target.textContent = "Starting…";
      const r = await post("/api/local/ollama/start").catch((x) => ({ ok: false, error: x.message }));
      if (!r.ok) toast(r.error, 12000);
      rescan();
    });
    const startPull = async (model) => {
      if (!model) return;
      try { await post("/api/local/ollama/pull", { model }); } catch (e) { toast(e.message, 10000); }
      watchPull();
    };
    q(box, ".l-pull")?.addEventListener("click", (e) => startPull(e.target.dataset.m));
    q(box, ".l-pull-other")?.addEventListener("click", () => startPull(q(box, ".l-other").value.trim()));
    q(box, ".l-stop")?.addEventListener("click", () => post("/api/local/ollama/pull", { cancel: true }).then(() => rescan()));
  }
  async function rescan(say = false) {
    if (!isLocal()) return;
    if (kind === "local") {
      try { scan = { ...(scan || {}), local: await get("/api/local/status") }; } catch { return; }
      if (el.isConnected) renderLocal();
      return;
    }
    try { scan = await get("/api/local/scan"); } catch (e) { box.innerHTML = `<p class="bad-text">${esc(e.message)}</p>`; return; }
    if (!el.isConnected) return;
    const keep = q(box, ".l-other")?.value || "";
    renderLocal();
    if (keep && q(box, ".l-other")) q(box, ".l-other").value = keep;
    const srv = scan.servers.find((x) => x.kind === kind);
    // nothing chosen yet and the server has exactly what is needed: choose it
    if (srv?.running && srv.models.length && !srv.models.includes(q(el, ".model").value.trim()) && kind !== "llamacpp") {
      const sug = srv.models.find((m) => m === scan.suggestion.model) || srv.models[0];
      pick(sug, srv.base_url);
    }
    if (say) toast(srv?.running ? `${KINDS[kind][0]} is running.` : `${KINDS[kind][0]} isn't answering yet.`);
    if (scan.pull?.state === "running") watchPull();
  }
  function watchPull() {
    if (pullTimer) return;
    pullTimer = setInterval(async () => {
      if (!el.isConnected) { clearInterval(pullTimer); pullTimer = null; return; }
      const before = scan?.pull?.state;
      // only the download's own progress while it runs; the servers are looked at again when it ends
      try { scan = { ...scan, pull: await get("/api/local/ollama/pull") }; } catch { return; }
      const keep = q(box, ".l-other")?.value || "";
      renderLocal();
      if (keep && q(box, ".l-other")) q(box, ".l-other").value = keep;
      if (scan?.pull?.state !== "running") {
        clearInterval(pullTimer);
        pullTimer = null;
        await rescan();
        if (before === "running" && scan?.pull?.state === "done") {
          pick(scan.pull.model, DEFAULT_URLS.ollama);
          renderLocal();
          toast(`${scan.pull.model} is ready. Press "Test the connection".`, 8000);
        }
      }
    }, 1500);
  }

  const showKeys = () => {
    qa(el, ".key-nim").forEach((x) => { x.hidden = kind !== "nim" || (x.classList.contains("howto") && st.keys.nim); });
    q(el, ".key-openai").hidden = kind !== "openai";
    renderLocal();
    if (isLocal()) rescan();
  };
  showKeys();
  qa(el, ".level").forEach((l) => {
    const choose = () => {
      if (l.dataset.k === kind) return;
      kind = l.dataset.k;
      qa(el, ".nim-only").forEach((x) => { x.hidden = kind !== "nim"; });
      qa(el, ".level").forEach((x) => x.classList.toggle("on", x === l));
      q(el, ".url").value = DEFAULT_URLS[kind];
      q(el, ".model").value = DEFAULT_MODELS[kind];
      q(el, ".test-msg").textContent = "";
      const local = KINDS[kind][2] === "local";
      q(el, ".reasoning").innerHTML = thinkOptions(local, q(el, ".reasoning").value);
      q(el, ".think-hint").textContent = thinkHint(local);
      showKeys();
    };
    l.addEventListener("click", choose);
    l.addEventListener("keydown", (e) => { if (e.key === "Enter" || e.key === " ") { e.preventDefault(); choose(); } });
  });
  const form = {
    async save() {
      const nim = q(el, ".k-nim").value.trim(), oa = q(el, ".k-openai").value.trim();
      // the address first: the custom key is pinned to the host it is saved for
      await saveSettings({ provider: { kind, base_url: q(el, ".url").value.trim(), model: q(el, ".model").value.trim(), reasoning: q(el, ".reasoning").value,
        context_window: +q(el, ".ctx-window").value || 0,
        ...(kind === "nim" ? { fallback_models: q(el, ".fallbacks").value.split(",").map((m) => m.trim()).filter(Boolean), first_token_s: +q(el, ".first-token").value || 0 } : {}) } });
      if (nim) await post("/api/keys", { name: "nim", value: nim });
      if (oa) await post("/api/keys", { name: "openai_compat", value: oa });
      q(el, ".k-nim").value = ""; q(el, ".k-openai").value = "";
    },
  };
  q(el, ".test").addEventListener("click", async () => {
    const msg = q(el, ".test-msg");
    msg.textContent = isLocal() ? "Testing… (a local model can take a minute to load the first time)" : "Testing…";
    try {
      await form.save();
      const r = await post("/api/provider/test");
      if (r.ok) {
        msg.innerHTML = `<span class="ok-text">${esc(r.said ? `Working · ${r.model} answered in ${r.seconds} s` : `Connected · ${r.models.length} models`)}</span>`;
        q(el, "#models").innerHTML = r.models.map((m) => `<option value="${esc(m)}">`).join("");
      } else msg.innerHTML = `<span class="bad-text">${esc(r.error)}</span>`;
    } catch (e) { msg.innerHTML = `<span class="bad-text">${esc(e.message)}</span>`; }
  });
  return form;
}

export function otherKeysForm(el, st) {
  const row = (name, label, hint) => `
    <label class="field"><span>${label} ${st.keys[name] ? '<b class="ok-text">· saved</b>' : ""}</span>
      <div class="row"><input type="password" data-n="${name}" autocomplete="off" placeholder="${st.keys[name] ? "saved -- type to replace" : hint}" style="flex:1">
      ${st.keys[name] ? `<button class="danger" data-clear="${name}">Remove</button>` : ""}</div></label>`;
  el.innerHTML = `
    <h4>Other keys</h4>
    ${row("fish", "Fish Audio API key", "only if you use Fish Audio")}
    ${row("discord", "Discord bot token", "only for Discord")}
    ${row("hermes", "Hermes dashboard password", "only for a login-gated Hermes dashboard")}`;
  qa(el, "[data-clear]").forEach((b) => b.addEventListener("click", async () => {
    await post("/api/keys", { name: b.dataset.clear, value: "" });
    otherKeysForm(el, await get("/api/state"));
  }));
  return {
    async save() {
      for (const inp of qa(el, "input[data-n]")) if (inp.value.trim()) await post("/api/keys", { name: inp.dataset.n, value: inp.value.trim() });
    },
  };
}

// ---------------------------------------------------------------- engine
export function engineForm(el, st) {
  const s = st.settings, h = s.hermes;
  el.innerHTML = `
    <h4>Agent engine</h4>
    <div class="level${s.engine === "builtin" ? " on" : ""}" data-e="builtin"><b>Builtin (default)</b>
      <span>Lumilite's own small agent loop. Nothing to install.</span></div>
    <div class="level${s.engine === "hermes" ? " on" : ""}" data-e="hermes"><b>Hermes Agent</b>
      <span>NousResearch's agent (MIT) does the driving, if you have it installed and its dashboard running. ${nm()} still
      speaks as themselves, and your approvals still decide: Hermes' own approval requests come to you here.</span></div>
    <div class="h" ${s.engine === "hermes" ? "" : "hidden"}>
      <div class="grid2">
        <label class="field"><span>Hermes dashboard address</span><input type="url" class="h-url" value="${esc(h.url)}"></label>
        <label class="field"><span>Dashboard username (login-gated dashboards only)</span><input type="text" class="h-user" value="${esc(h.username)}"></label>
        <label class="field"><span>Model for Hermes (optional)</span><input type="text" class="h-model" value="${esc(h.model)}"></label>
        <label class="field"><span>Effort</span><select class="h-effort">${["low", "medium", "high", "max"].map((e) => `<option${e === h.effort ? " selected" : ""}>${e}</option>`).join("")}</select></label>
      </div>
      <div class="row"><button class="h-test">Check the connection</button><span class="hint h-msg"></span></div>
    </div>`;
  let engine = s.engine;
  qa(el, ".level").forEach((l) => l.addEventListener("click", () => {
    engine = l.dataset.e;
    qa(el, ".level").forEach((x) => x.classList.toggle("on", x === l));
    q(el, ".h").hidden = engine !== "hermes";
  }));
  const form = {
    async save() {
      await saveSettings({ engine, hermes: { url: q(el, ".h-url").value.trim(), username: q(el, ".h-user").value.trim(),
        model: q(el, ".h-model").value.trim(), effort: q(el, ".h-effort").value } });
    },
  };
  q(el, ".h-test").addEventListener("click", async () => {
    await form.save();
    const r = await post("/api/hermes/check");
    q(el, ".h-msg").innerHTML = r.ok ? '<span class="ok-text">Hermes is reachable.</span>' : `<span class="bad-text">${esc(r.error)}</span>`;
  });
  return form;
}

// ---------------------------------------------------------------- git + approvals
const LEVELS = [
  ["none", "Look only", "status, diff and log. Never commits."],
  ["commit", "Commit", "Can stage and commit on the current branch."],
  ["branch", "Commit + branch", "Can also create and switch branches, and merge."],
  ["full", "Commit + branch + push", "Can also push (never forced)."],
];
export function gitForm(el, st) {
  const s = st.settings;
  el.innerHTML = `
    <h3>Git freedom</h3>
    <p class="lead">How much ${nm()} may do in your repo without you. Anything beyond the level is refused -- including when
      tries it through a shell command. Destructive git (force push, hard reset, rebase, amend, deleting branches,
      clean) always asks you, every time, at every level, and can never be "always allowed".</p>
    ${LEVELS.map(([k, t, d]) => `<div class="level${s.git_level === k ? " on" : ""}" data-l="${k}"><b>${t}</b><span>${d}</span></div>`).join("")}
    ${st.git_installed ? "" : '<p class="warn">git isn\'t installed (or not on PATH), so the git tools won\'t work until it is.</p>'}
    <h4>This workspace</h4><pre class="log-box gstat">…</pre>`;
  qa(el, ".level").forEach((l) => l.addEventListener("click", async () => {
    await saveSettings({ git_level: l.dataset.l });
    qa(el, ".level").forEach((x) => x.classList.toggle("on", x === l));
    afterSettingsChange();
  }));
  get("/api/git/status").then((r) => {
    q(el, ".gstat").textContent = !r.repo ? "Not a git repository (or no workspace picked)." : r.error || `${r.status}\n\n${r.log}`;
  });
  return {};
}

// ---------------------------------------------------------------- work rules
const RULE_EXAMPLES = [
  ["Short updates", "Keep progress updates to one line. Save the detail for the summary at the end."],
  ["Ask before installing", "Ask me before installing packages or adding dependencies."],
  ["Small commits", "Commit after each working step with a clear message, not one big commit at the end."],
  ["Explain changes", "In the summary, explain why you changed things, not only what."],
];
export function workForm(el, st) {
  const w = st.settings.work || {};
  el.innerHTML = `
    <h3>Work rules</h3>
    <p class="lead">How ${nm()} works on your tasks. These go to ${nm()} with every message that has a workspace, and
      come before ${nm()}'s general way of working.</p>
    <label class="row"><input type="checkbox" class="w-narrate" ${w.narrate ? "checked" : ""}> Narrate each step: say what
      ${nm()} is doing before each tool call (spoken too, if voice is on)</label>
    <label class="row"><input type="checkbox" class="w-plan" ${w.plan_first ? "checked" : ""}> Plan first: lay out a plan
      for bigger changes and wait for your go-ahead before touching files</label>
    <label class="row"><input type="checkbox" class="w-test" ${w.test_after !== false ? "checked" : ""}> Test after
      changes: build or run the tests and fix what fails before calling it done</label>
    <label class="field"><span>Don't touch these files (one per line; a name, a path from the workspace root, a
      folder like <code>assets/</code>, or a pattern like <code>*.lock</code>)</span>
      <textarea class="w-protected" rows="4" placeholder=".env&#10;assets/&#10;*.lock">${esc((w.protected || []).join("\n"))}</textarea></label>
    <p class="hint">Edits, overwrites and deletes of these are refused outright. ${nm()} is also told not to change them
      through shell commands, but a command can't be checked the same way -- keep <b>run a shell command</b> on "Ask" in
      Approvals if that matters.</p>
    <label class="field"><span>Your own instructions</span>
      <textarea class="w-own" rows="7" maxlength="4000" placeholder="e.g. Use tabs, not spaces. Never edit the generated files in src/gen. Write tests with pytest.">${esc(w.instructions || "")}</textarea></label>
    <div class="row">${RULE_EXAMPLES.map(([t, v]) => `<button class="w-ex" data-v="${esc(v)}">+ ${esc(t)}</button>`).join("")}</div>`;
  qa(el, ".w-ex").forEach((b) => b.addEventListener("click", () => {
    const t = q(el, ".w-own");
    if (!t.value.includes(b.dataset.v)) t.value = (t.value.trim() ? `${t.value.trim()}\n` : "") + b.dataset.v;
  }));
  return {
    async save() {
      const protectedList = q(el, ".w-protected").value.split(/\r?\n/).map((x) => x.trim()).filter(Boolean);
      await saveSettings({ work: { narrate: q(el, ".w-narrate").checked, plan_first: q(el, ".w-plan").checked,
        test_after: q(el, ".w-test").checked, protected: protectedList, instructions: q(el, ".w-own").value.trim() } });
    },
  };
}

const TOOL_INFO = {
  read_file: "read a file", list_dir: "list a folder", glob: "find files", search: "search file contents",
  write_file: "create / overwrite a file", edit_file: "edit a file", delete_file: "delete a file",
  run_command: "run a shell command", git_status: "git status", git_diff: "git diff", git_log: "git log",
  git_commit: "commit (within the git level)", git_branch: "branches (within the git level)",
  git_merge: "merge (within the git level)", git_push: "push (within the git level)",
  remember: "save a memory", recall: "search memories", web_search: "search the web (DuckDuckGo)", read_page: "read a web page", system_stats: "see this PC's resource use (System tab)", hermes_action: "Hermes' own actions",
};
const DEFAULTS = { read_file: "allow", list_dir: "allow", glob: "allow", search: "allow", recall: "allow", remember: "allow", web_search: "allow", read_page: "allow",
  git_status: "allow", git_diff: "allow", git_log: "allow", git_commit: "allow", git_branch: "allow", git_merge: "ask",
  git_push: "ask", system_stats: "ask", write_file: "ask", edit_file: "ask", delete_file: "ask", run_command: "ask", hermes_action: "ask" };
export function approvalsForm(el, st) {
  let s = st.settings;
  function render() {
    el.innerHTML = `
      <h3>Approvals</h3>
      <p class="lead">What ${nm()} can do without asking. <b>Ask</b> shows you a card with exactly what ${nm()} wants to do (a diff for
        file changes) and waits. Destructive commands always ask, whatever you set here.</p>
      <label class="field"><span>When ${nm()} asks</span>
        <select class="ap-mode">
          <option value="ask"${s.approval_mode !== "auto" ? " selected" : ""}>Ask me every time</option>
          <option value="auto"${s.approval_mode === "auto" ? " selected" : ""}>Auto: let routine, in-scope work go ahead</option>
        </select>
        <span class="hint">In <b>Auto</b>, ${nm()}'s model reviews each action first. Routine work you asked for, inside the
          folder and easy to undo (editing project files, running its tests and builds), goes ahead and is noted in the chat.
          Anything else still asks: deleting, anything outside the folder, pushing or uploading, installers, system changes,
          or anything unclear. Destructive commands always ask.</span></label>
      <label class="row"><input type="checkbox" class="ap-explain"${s.approval_explain !== false ? " checked" : ""}>
        Explain each request in plain words <span class="hint">(${nm()}'s model writes what the action would actually do; one short extra request each time)</span></label>
      <table class="policies">${Object.entries(TOOL_INFO).map(([t, d]) => {
        const pol = s.approvals?.[t] || DEFAULTS[t];
        return `<tr><td><code>${t}</code></td><td class="hint">${d}</td><td><select data-t="${t}">
          ${["allow", "ask", "deny"].map((p) => `<option${p === pol ? " selected" : ""}>${p}</option>`).join("")}</select></td></tr>`;
      }).join("")}</table>
      <h4>Always allowed</h4>
      <div class="list">${(s.always_allow || []).map((k) => `<div class="item"><code class="grow">${esc(k)}</code>
        <button class="danger" data-k="${esc(k)}">Forget</button></div>`).join("") || '<p class="hint">Nothing yet -- each "Always allow this" is remembered for exactly that tool and target.</p>'}</div>`;
    el.querySelector(".ap-mode").addEventListener("change", async (e) => {
      s = (await saveSettings({ approval_mode: e.target.value })).settings;
    });
    el.querySelector(".ap-explain").addEventListener("change", async (e) => {
      s = (await saveSettings({ approval_explain: e.target.checked })).settings;
    });
    qa(el, "select[data-t]").forEach((sel) => sel.addEventListener("change", async () => {
      s = (await saveSettings({ approvals: { ...(s.approvals || {}), [sel.dataset.t]: sel.value } })).settings;
    }));
    qa(el, "button[data-k]").forEach((b) => b.addEventListener("click", async () => {
      s = (await post("/api/approvals/always/remove", { key: b.dataset.k })).settings;
      render();
    }));
  }
  render();
  return {};
}

// ---------------------------------------------------------------- the mind: personality, memories, knowledge, journal
export async function personalitySheetForm(el) {
  const m = await get("/api/mind/all");
  el.innerHTML = `
    <h4>${nm()}'s personality sheet</h4>
    <p class="hint">What ${nm()} has actually shown, written by the reflection pass. Edit it freely; Undo goes back one version,
      Reset goes back to your starting point.</p>
    <textarea class="sheet-text" rows="12" maxlength="1200">${esc(m.personality)}</textarea>
    <div class="row" style="margin-top:6px"><button class="primary s-save">Save</button><button class="s-undo">Undo</button>
      <button class="s-reset">Reset to starting point</button><button class="s-reflect">Reflect now</button><span class="hint s-msg"></span></div>`;
  const msg = (t) => { q(el, ".s-msg").textContent = t; };
  const set = (r) => { q(el, ".sheet-text").value = r.personality ?? ""; };
  q(el, ".s-save").addEventListener("click", async () => { set(await api("/api/personality", { method: "PUT", body: { text: q(el, ".sheet-text").value } })); msg("Saved."); });
  q(el, ".s-undo").addEventListener("click", async () => { try { set(await post("/api/personality/undo")); msg("Back one version."); } catch (e) { msg(e.message); } });
  q(el, ".s-reset").addEventListener("click", async () => { if (confirm("Reset the personality sheet to your starting point?")) { set(await post("/api/personality/reset")); msg("Reset."); } });
  q(el, ".s-reflect").addEventListener("click", async () => { msg("Reflecting…"); const r = await post("/api/personality/reflect"); set(r); msg(r.result?.error || "Done."); });
}

export async function memoryForm(el) {
  const m = await get("/api/mind/all");
  const when = (t) => (t ? new Date(t * 1000).toLocaleDateString() : "");
  el.innerHTML = `
    <h3>${nm()}'s memory</h3>
    <p class="lead">Everything ${nm()} keeps, readable and editable. <span class="badge secret">secret</span> entries live in
      the system's secret store (Windows Credential Manager on a PC), never in these files, and never reach Discord or anyone else's AI.</p>
    <h4>Standing memories</h4>
    <div class="row"><input type="text" class="m-new" placeholder="Something ${nm()} should always know…" style="flex:1">
      <label class="row"><input type="checkbox" class="m-secret"> secret</label><button class="m-add">Add</button></div>
    <div class="list m-list" style="margin-top:8px">${m.memories.map((x) => `
      <div class="item" data-id="${x.id}"><div class="grow"><input type="text" value="${esc(x.text)}">
        <div class="meta">${x.source === "user" ? "you added this" : `${nm()} saved this`} · ${when(x.t)}
        ${x.pinned ? '<span class="badge pin">pinned</span>' : ""} ${x.secret ? '<span class="badge secret">secret</span>' : ""}</div></div>
        <button data-a="pin">${x.pinned ? "Unpin" : "Pin"}</button><button data-a="secret">${x.secret ? "Unsecret" : "Secret"}</button>
        <button data-a="save">Save</button><button class="danger" data-a="del">✕</button></div>`).join("") || '<p class="hint">Nothing yet.</p>'}</div>
    <h4>Knowledge</h4>
    <div class="grid2"><input type="text" class="k-title" placeholder="Title"><input type="text" class="k-cat" placeholder="Category (optional)"></div>
    <textarea class="k-body" rows="3" placeholder="What ${nm()} should know…" style="margin-top:6px"></textarea>
    <div class="row" style="margin-top:6px"><label class="row"><input type="checkbox" class="k-secret"> secret</label><button class="k-add">Add note</button></div>
    <div class="list k-list" style="margin-top:8px">${m.knowledge.map((k) => `
      <div class="item" data-id="${k.id}"><div class="grow"><input type="text" class="t" value="${esc(k.title)}">
        <textarea class="c" rows="3" style="margin-top:4px">${esc(k.content)}</textarea>
        <div class="meta">${esc(k.category || "")} ${k.source === "user" ? "" : `· ${nm()} saved this`} · ${when(k.t)} ${k.secret ? '<span class="badge secret">secret</span>' : ""}</div></div>
        <button data-a="save">Save</button><button class="danger" data-a="del">✕</button></div>`).join("") || '<p class="hint">No notes yet.</p>'}</div>
    <h4>Journal</h4>
    <div class="list">${m.journal.slice().reverse().map((d) => `<div class="item" data-date="${esc(d.date)}"><div class="grow"><b>${esc(d.date)}</b><div>${esc(d.text)}</div></div>
      <button class="danger" data-a="jdel">✕</button></div>`).join("") || `<p class="hint">${nm()} writes a line here after reflecting.</p>`}</div>
    <h4>Recent private thoughts</h4>
    <div class="list">${m.thoughts.slice(-30).reverse().map((t) => `<div class="item"><div class="grow"><i>${esc(t.text)}</i><div class="meta">${when(t.t)}</div></div></div>`).join("") || '<p class="hint">None yet.</p>'}</div>
    ${m.thoughts.length ? '<div class="row" style="margin-top:6px"><button class="danger t-clear">Clear thoughts</button></div>' : ""}`;
  const redo = () => memoryForm(el);
  q(el, ".m-add").addEventListener("click", async () => {
    try { await post("/api/memories", { text: q(el, ".m-new").value, secret: q(el, ".m-secret").checked }); redo(); } catch (e) { toast(e.message); }
  });
  q(el, ".k-add").addEventListener("click", async () => {
    try {
      await post("/api/knowledge", { title: q(el, ".k-title").value, content: q(el, ".k-body").value,
        category: q(el, ".k-cat").value, secret: q(el, ".k-secret").checked });
      redo();
    } catch (e) { toast(e.message); }
  });
  qa(el, ".m-list .item").forEach((it) => it.addEventListener("click", async (e) => {
    const a = e.target.dataset?.a;
    if (!a) return;
    const id = it.dataset.id, cur = m.memories.find((x) => x.id === id);
    if (a === "del") { if (confirm("Delete this memory?")) await api(`/api/memories/${id}`, { method: "DELETE" }); }
    else if (a === "save") await api(`/api/memories/${id}`, { method: "PATCH", body: { text: q(it, "input").value } });
    else await api(`/api/memories/${id}`, { method: "PATCH", body: { [a === "pin" ? "pinned" : "secret"]: !cur[a === "pin" ? "pinned" : "secret"] } });
    redo();
  }));
  qa(el, ".k-list .item").forEach((it) => it.addEventListener("click", async (e) => {
    const a = e.target.dataset?.a;
    if (!a) return;
    if (a === "del") { if (confirm("Delete this note?")) await api(`/api/knowledge/${it.dataset.id}`, { method: "DELETE" }); }
    else await api(`/api/knowledge/${it.dataset.id}`, { method: "PATCH", body: { title: q(it, ".t").value, content: q(it, ".c").value } });
    redo();
  }));
  qa(el, "[data-a=jdel]").forEach((b) => b.addEventListener("click", async () => {
    await api(`/api/journal/${encodeURIComponent(b.closest(".item").dataset.date)}`, { method: "DELETE" });
    redo();
  }));
  q(el, ".t-clear")?.addEventListener("click", async () => { await post("/api/thoughts/clear"); redo(); });
}

// ---------------------------------------------------------------- discord + components
export async function discordForm(el, st) {
  const d = st.settings.discord;
  const status = await get("/api/discord");
  el.innerHTML = `
    <h3>Discord</h3>
    <p class="lead">Let ${nm()} sit in a Discord server as a bot -- including a shared server where other people's AI companions hang out
      and chat with each other.</p>
    <div class="warn">On Discord ${nm()} has <b>no tools, no access to your files or workspace, and none of your private chat</b>.
      Secret memories are never shown there, and every message sent is checked for keys and secrets first --
      anything that looks like a leak is redacted or not sent.</div>
    <ol class="hint">
      <li>Make an application + bot at discord.com/developers, turn on the <b>Message Content</b> intent, copy its token.</li>
      <li>Paste the token under Keys, invite the bot to the server, and list the channel ids it may talk in.</li>
      <li>Press Start. (Discord support is built in -- nothing else to install.)</li>
    </ol>
    <label class="field"><span>Channel ids (comma separated)</span><input type="text" class="chan" value="${esc((d.channel_ids || []).join(", "))}"></label>
    <label class="row"><input type="checkbox" class="bots" ${d.talk_to_bots ? "checked" : ""}> Chat with other people's AI companions (bots) when they mention ${nm()}</label>
    <label class="row">At most <input type="number" class="maxt" min="1" max="20" value="${d.max_bot_turns}" style="width:64px"> replies in a row to bots (stops endless loops)</label>
    <label class="row"><input type="checkbox" class="auto" ${d.autostart ? "checked" : ""}> Start with the app</label>
    <div class="row" style="margin-top:10px"><button class="primary go">${status.running ? "Stop" : "Start"}</button>
      <span class="hint">${status.running ? `Online as ${esc(status.user || "…")}` : status.error ? `<span class="bad-text">${esc(status.error)}</span>` : status.token_set ? "Token saved." : "No token yet."}</span></div>`;
  const form = {
    async save() {
      await saveSettings({ discord: { channel_ids: q(el, ".chan").value.split(/[\s,]+/).filter((x) => /^\d+$/.test(x)),
        talk_to_bots: q(el, ".bots").checked, max_bot_turns: Math.max(1, +q(el, ".maxt").value || 4), autostart: q(el, ".auto").checked } });
    },
  };
  q(el, ".go").addEventListener("click", async () => {
    try {
      await form.save();
      await post(`/api/discord/${status.running ? "stop" : "start"}`);
      setTimeout(async () => discordForm(el, await get("/api/state")), 1500);
    } catch (e) { toast(e.message); }
  });
  return form;
}

// ---------------------------------------------------------------- storage: where things go
// Setup's first stage and Settings -> Storage. Two folders: the companion's data (small) and voice (large). In setup
// the choice is confirmed on Next; in Settings a change moves what is already there (with progress for voice).
export async function storageForm(el, st, { setup = false } = {}) {
  let info = await get(`/api/storage${setup ? "" : "?measure=true"}`);
  const gbText = (n) => `${Number(n || 0).toFixed(n >= 10 ? 0 : 1)} GB`;
  const spaceLine = (free, need) => `<span class="${free >= need ? "space-ok" : "space-low"}">${gbText(free)} free on that drive</span>`;
  el.innerHTML = `
    <h3>Where should ${setup ? "things go" : "Lumilite keep things"}?</h3>
    <p class="lead">${setup ? "Two folders. The defaults are fine for most people -- change them if your main drive is small or you keep big things on another drive." :
      "Change a folder and what is already in it moves there."}</p>
    <h4>Your companion's data</h4>
    <p class="hint">Settings, memories, journal, conversation, avatar and voice sample. Small (a few MB). Keys are never stored here -- they stay in the system's secret store.</p>
    <div class="folder-pick"><input type="text" class="f-data" value="${esc(info.data.path)}" spellcheck="false">
      <button type="button" class="pick-data">Choose…</button>
      <p class="hint d-space">${spaceLine(info.data.free_gb, 1)}</p></div>
    <h4>Voice engines and models</h4>
    <p class="hint">Only used if you turn on a voice on this PC: the speech engine, the voice designer, a private copy of
      Python and the voice models. About <b>16 GB</b> once set up${info.components.used_gb ? ` (${gbText(info.components.used_gb)} there now)` : ""}.
      A fast drive (SSD) makes the voice start quicker.</p>
    <div class="folder-pick"><input type="text" class="f-comp" value="${esc(info.components.path)}" spellcheck="false">
      <button type="button" class="pick-comp">Choose…</button>
      <p class="hint c-space">${spaceLine(info.components.free_gb, 16)}</p></div>
    <div class="row">${setup ? `<button type="button" class="defaults">Use the defaults</button>` : `<button type="button" class="apply primary">Move to these folders</button>
      <button type="button" class="reveal-data">Open the data folder</button><button type="button" class="reveal-comp">Open the voice folder</button>`}</div>
    <div class="move-box"></div>`;
  const pick = (cls, title) => q(el, cls === "data" ? ".pick-data" : ".pick-comp").addEventListener("click", async () => {
    const input = q(el, cls === "data" ? ".f-data" : ".f-comp");
    try {
      const r = await post("/api/pick-folder", { title, start: input.value });
      if (r.path) input.value = cls === "comp" && !/lumi-?nite/i.test(r.path) ? `${r.path.replace(/[\\/]+$/, "")}\\Lumilite voice` : r.path;
    } catch (e) { toast(e.message); }
  });
  pick("data", "Folder for your companion's data");
  pick("comp", "Folder for voice engines and models");
  q(el, ".defaults")?.addEventListener("click", () => {
    q(el, ".f-data").value = info.defaults.data;
    q(el, ".f-comp").value = info.defaults.components;
  });
  q(el, ".reveal-data")?.addEventListener("click", () => post("/api/reveal", { what: "data" }));
  q(el, ".reveal-comp")?.addEventListener("click", () => post("/api/reveal", { what: "components" }));
  const box = q(el, ".move-box");
  let tick = null;
  async function follow() {
    clearTimeout(tick);
    if (!el.isConnected) return;
    info = await get("/api/storage");
    const m = info.move || {};
    if (m.state === "running") {
      const pct = m.total ? Math.min(99, Math.round((100 * m.done) / m.total)) : 0;
      box.innerHTML = `<p class="hint">Moving the voice files… ${gbText((m.done || 0) / 1024 ** 3)} of ${gbText((m.total || 0) / 1024 ** 3)}</p>
        <div class="meter"><i style="width:${pct}%"></i></div>`;
      tick = setTimeout(follow, 1000);
    } else if (m.state === "done") {
      box.innerHTML = `<p class="hint ok-text">Moved. ${info.voice_installed ? "" : "If voice was set up, open Settings → Voice and press Continue: the engines reinstall quickly from the moved files."}</p>`;
    } else if (m.state === "failed") {
      box.innerHTML = `<div class="warn">${esc(m.error)}</div>`;
    }
  }
  q(el, ".apply")?.addEventListener("click", async () => {
    const data = q(el, ".f-data").value.trim(), components = q(el, ".f-comp").value.trim();
    if (info.voice_installed && components !== info.components.path
      && !confirm("Move the voice files to the new folder? Voice can't be used while they move, and the engines are reinstalled afterwards (quickly).")) return;
    try {
      await post("/api/storage", { data, components });
      toast("Folders updated.");
      follow();
    } catch (e) { toast(e.message, 9000); }
  });
  follow();
  return {
    async save() {
      if (!setup) return;
      await post("/api/storage/confirm", { data: q(el, ".f-data").value.trim(), components: q(el, ".f-comp").value.trim() });
    },
  };
}

// ---------------------------------------------------------------- how the avatar moves, the camera, smoothness
const lightSlider = (k, label, min, max, step, value, unit = "") =>
  `<label class="field"><span>${label} <b class="l-val" data-k="${k}" data-unit="${unit}"></b></span>
    <input type="range" class="l-${k}" min="${min}" max="${max}" step="${step}" value="${value}"></label>`;
export function motionForm(el, st) {
  const s = st.settings, m = s.motion || {}, c = s.camera || {}, p = s.performance || {}, lt = s.lighting || {};
  el.innerHTML = `
    <h4>Movement</h4>
    <p class="hint">${nm()} plays premade animations at the right moments (idle, thinking, a stretch now and then).
      Hands, waves, nods and shrugs, breathing, blinking, looking at you and lip sync come on top, also without any
      animations. No AI model moves them.</p>
    <label class="field"><span>Energy of the little movements: calm ↔ lively</span><input type="range" class="m-energy" min="0" max="1" step="0.05" value="${m.energy ?? 0.55}"></label>
    <label class="row"><input type="checkbox" class="m-gestures" ${m.gestures !== false ? "checked" : ""}> Wave hello, nod, shake the head and shrug while speaking</label>
    <label class="row"><input type="checkbox" class="m-idle" ${m.idle_life !== false ? "checked" : ""}> A stretch or a yawn after a quiet while</label>
    <h4>Animations</h4>
    <div class="anims hint">Looking…</div>
    <div class="row"><button class="a-import">Add animations from a folder…</button><button class="a-open">Open the animations folder</button></div>
    <p class="hint">FBX files from mixamo.com (download as FBX, "Without Skin"), named for what they're for: <code>idle</code>,
      <code>thinking</code>, <code>stretch</code>, <code>yawn</code> -- add <code>_2</code>,
      <code>_happy</code>... for variants (one is picked each time). Each file is prepared once; reopen the window to use new ones.</p>
    <h4>Camera</h4>
    <p class="hint">Drag in the room to look around ${nm()}, scroll to zoom, right-drag (or Shift-drag) to move the view, double-click to put it back.</p>
    <label class="row"><input type="checkbox" class="c-orbit" ${c.orbit !== false ? "checked" : ""}> Let me move the camera</label>
    <label class="row"><input type="checkbox" class="c-return" ${c.auto_return !== false ? "checked" : ""}> Drift back to the front after a while</label>
    <h4>Lighting</h4>
    <p class="hint"><b>Room light</b> is Lumi's main view: one light you aim and tune here, the model's own shading.
      <b>Portrait</b> is Lumi's home screen: a warm key, a cool rim and deeper shading, fixed. Eye / outfit glow only
      change models whose VRM has glowing eyes or lit trim (made with Lumi's tools/vrm_glow).</p>
    <div class="grid2">
      <label class="field"><span>Style</span><select class="l-style">
        <option value="room" ${lt.style !== "portrait" ? "selected" : ""}>Room light (Lumi's main view)</option>
        <option value="portrait" ${lt.style === "portrait" ? "selected" : ""}>Portrait (Lumi's home screen)</option></select></label>
      <label class="row"><input type="checkbox" class="l-shadows" ${lt.shadows !== false ? "checked" : ""}> Shadows</label>
      <label class="field"><span>Look</span><select class="l-look">
        <option value="anime" ${lt.look !== "model" ? "selected" : ""}>Anime (toon shading, hair shadows, rim light)</option>
        <option value="model" ${lt.look === "model" ? "selected" : ""}>The model's own shading</option></select></label>
      <label class="field"><span>Look quality</span><select class="l-look_quality">
        ${[["auto", "Automatic (lighter on phones)"], ["full", "Full"], ["lite", "Light (no contact shadows or glow)"]].map(([v, t]) => `<option value="${v}" ${(lt.look_quality || "auto") === v ? "selected" : ""}>${t}</option>`).join("")}</select></label>
    </div>
    <div class="grid2 l-room">
      ${lightSlider("intensity", "Intensity", 0, 5, 0.05, lt.intensity ?? 1.5)}
      <label class="field"><span>Colour</span><input type="color" class="l-color" value="${esc(lt.color || "#ffffff")}"></label>
      ${lightSlider("azimuth", "Direction", -180, 180, 1, lt.azimuth ?? 45, "°")}
      ${lightSlider("elevation", "Height", -10, 90, 1, lt.elevation ?? 35, "°")}
      ${lightSlider("ambient", "Ambient light", 0, 2, 0.05, lt.ambient ?? 0)}
    </div>
    <div class="grid2">
      ${lightSlider("eye_glow", "Eye glow", 0, 2, 0.05, lt.eye_glow ?? 1)}
      ${lightSlider("outfit_glow", "Outfit glow", 0, 2, 0.05, lt.outfit_glow ?? 1)}
    </div>
    <p class="hint l-glow-hint"></p>
    <div class="row"><button class="l-reset">Back to the defaults</button></div>
    <h4>Smoothness</h4>
    <div class="grid2">
      <label class="field"><span>Frame rate while nothing is happening</span><select class="p-fps">
        ${[[20, "20 fps (lightest)"], [30, "30 fps (default)"], [60, "60 fps (smoothest)"]].map(([v, t]) => `<option value="${v}" ${(p.fps_idle ?? 30) === v ? "selected" : ""}>${t}</option>`).join("")}</select></label>
      <label class="field"><span>Detail</span><select class="p-ratio">
        ${[[1, "Standard (lightest)"], [1.5, "High (default)"], [2, "Sharpest"]].map(([v, t]) => `<option value="${v}" ${(p.pixel_ratio ?? 1.5) === v ? "selected" : ""}>${t}</option>`).join("")}</select></label>
      <label class="field"><span>Frame rate while moving or speaking</span><select class="p-fps-active">
        ${[[30, "30 fps (lightest)"], [60, "60 fps (default)"], [120, "120 fps"], [240, "Your screen's full rate (heaviest)"]].map(([v, t]) => `<option value="${v}" ${(p.fps_active ?? 60) === v ? "selected" : ""}>${t}</option>`).join("")}</select></label>
    </div>`;
  let animFolder = "";
  const showAnims = (r) => {
    animFolder = r.folder;
    const kinds = {};
    for (const c of r.clips) (kinds[c.name] ??= []).push(c.file);
    q(el, ".anims").innerHTML = r.clips.length
      ? `${r.imported_from ? `Copied from Lumi (${esc(r.imported_from)}). ` : ""}${Object.entries(kinds).map(([k, v]) => `<b>${esc(k)}</b> ${v.length > 1 ? `×${v.length}` : ""}`).join(" · ")}`
      : `No animations yet: ${nm()} stands with arms relaxed and still breathes, blinks and talks.${r.lumi ? ` Lumi's are at ${esc(r.lumi)}: add them with the button below.` : ""}`;
  };
  get("/api/animations").then(showAnims).catch((e) => { q(el, ".anims").textContent = e.message; });
  q(el, ".a-open").addEventListener("click", () => animFolder && post("/api/reveal", { what: "animations" }).catch((e) => toast(e.message)));
  q(el, ".a-import").addEventListener("click", async () => {
    let from = "";
    try { from = (await post("/api/pick-folder", { title: "Folder with .fbx animations" })).path; } catch { return; }
    if (!from) return;
    try { const r = await post("/api/animations/import", { from }); showAnims(r.list); toast(`Added ${r.copied} animation${r.copied === 1 ? "" : "s"}. Reopen Lumilite to use them.`); }
    catch (e) { toast(e.message); }
  });
  // lighting: sliders preview live, and save when let go
  const readLight = () => {
    const v = (k) => +q(el, `.l-${k}`).value;
    return { style: q(el, ".l-style").value, shadows: q(el, ".l-shadows").checked, color: q(el, ".l-color").value,
      intensity: v("intensity"), azimuth: v("azimuth"), elevation: v("elevation"), ambient: v("ambient"),
      eye_glow: v("eye_glow"), outfit_glow: v("outfit_glow"), look: q(el, ".l-look").value, look_quality: q(el, ".l-look_quality").value };
  };
  const showLight = () => {
    const l = readLight();
    q(el, ".l-room").style.opacity = l.style === "portrait" ? 0.45 : 1;
    qa(el, ".l-val").forEach((s) => { s.textContent = `${q(el, `.l-${s.dataset.k}`).value}${s.dataset.unit || ""}`; });
    app.room?.setLighting(l);
    const g = app.room?.glowFound?.() || {};
    q(el, ".l-glow-hint").textContent = !st.settings.avatar?.file ? "" : (g.eye || g.outfit) ? ""
      : "This avatar has no glowing eyes or lit trim, so the glow sliders do nothing for it.";
  };
  qa(el, ".l-room input, .l-eye_glow, .l-outfit_glow, .l-style, .l-shadows, .l-look, .l-look_quality").forEach((i) => i.addEventListener("input", showLight));
  q(el, ".l-reset").addEventListener("click", () => {
    const d = { style: "room", shadows: true, color: "#ffffff", intensity: 1.5, azimuth: 45, elevation: 35, ambient: 0, eye_glow: 1, outfit_glow: 1, look: "anime", look_quality: "auto" };
    q(el, ".l-style").value = d.style; q(el, ".l-look").value = d.look; q(el, ".l-look_quality").value = d.look_quality; q(el, ".l-shadows").checked = d.shadows; q(el, ".l-color").value = d.color;
    for (const k of ["intensity", "azimuth", "elevation", "ambient", "eye_glow", "outfit_glow"]) q(el, `.l-${k}`).value = d[k];
    showLight();
    save().catch((e) => toast(e.message));
  });
  showLight();
  const save = async () => {
    await saveSettings({
      motion: { energy: +q(el, ".m-energy").value, gestures: q(el, ".m-gestures").checked, idle_life: q(el, ".m-idle").checked },
      camera: { orbit: q(el, ".c-orbit").checked, auto_return: q(el, ".c-return").checked },
      performance: { fps_idle: +q(el, ".p-fps").value, fps_active: +q(el, ".p-fps-active").value, pixel_ratio: +q(el, ".p-ratio").value },
      lighting: readLight(),
    });
    const fresh = await get("/api/state");
    app.room?.configure({ camera: fresh.settings.camera, motion: fresh.settings.motion, performance: fresh.settings.performance });
    app.room?.setLighting(fresh.settings.lighting);
  };
  qa(el, "input, select").forEach((i) => i.addEventListener("change", () => save().catch((e) => toast(e.message))));
  return {};
}
