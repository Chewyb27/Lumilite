// Lumi-Nite's window: the room and the chat on the left, the mind map on the right (the mind map is the main
// display). Setup runs first if the companion hasn't been made yet. The UI never needs a
// pronoun for the companion: it says their name (any gender works).

import { marked } from "marked";
import { api, get, post, stream, esc, toast, hasToken } from "./api.js";
import { createMindMap } from "./mind_map.js";
import { createRoom } from "./room.js";
import { startHeadTracking } from "./headtrack.js";
import * as palettes from "./palettes.js";
import { openSetup } from "./setup.js";
import { openSettings } from "./settings.js";
import { createAttachments, renderAttachments } from "./attachments.js";

const $ = (s) => document.querySelector(s);
export const app = { state: null, room: null, map: null, palette: null };
// The companion's name is whatever the user chose; until they have, the UI says "your AI".
export const aiName = () => app.state?.settings?.name || "your AI";

// ---------------------------------------------------------------- audio (the voice -> visualizer + mind map)
let audioCtx = null, analyser = null, speakingNow = 0;
function ensureAudio() {
  if (!audioCtx) {
    audioCtx = new AudioContext();
    analyser = audioCtx.createAnalyser();
    analyser.fftSize = 256;
    analyser.connect(audioCtx.destination);
  }
  return audioCtx;
}
const speakQueue = [];
let speakBusy = false;
// A reply is spoken a sentence or two at a time: the first sentence starts playing as soon as it is ready instead of
// after the whole reply has been rendered, and the next piece is prepared while the current one plays.
export function speechChunks(text, max = 240) {
  const out = [];
  for (const s of String(text || "").split(/(?<=[.!?…])\s+|\n+/).map((x) => x.trim()).filter(Boolean)) {
    const last = out[out.length - 1];
    if (out.length > 1 && last.length + s.length + 1 <= max) out[out.length - 1] = `${last} ${s}`;
    else out.push(s);
  }
  return out;
}
const fetchSpeech = (text) => {
  const p = api("/api/tts", { method: "POST", body: { text }, raw: true });
  p.catch(() => {});
  return p;
};
export async function speak(text) {
  const clean = String(text || "").replace(/```[\s\S]*?```/g, " (code) ").replace(/[*_`#>]/g, "").trim();
  if (!clean) return;
  speakQueue.push(...speechChunks(clean));
  if (speakBusy) return;
  speakBusy = true;
  let pending = null;
  try {
    while (pending || speakQueue.length) {
      const r = await (pending || fetchSpeech(speakQueue.shift()));
      pending = null;
      if (!r.ok) {
        let e = "";
        try { e = (await r.json()).error; } catch { /* */ }
        speakQueue.length = 0;
        toast(e || "The voice isn't available right now. Open Settings → Voice to see why.", 12000);
        break;
      }
      const audio = await r.arrayBuffer();
      if (speakQueue.length) pending = fetchSpeech(speakQueue.shift());
      await playAudio(audio);
    }
  } catch (e) {
    speakQueue.length = 0;
    toast(`The voice stopped: ${e.message || e}. Open Settings → Voice to check it.`, 12000);
  } finally {
    speakBusy = false;
  }
}
// Voice setup runs in the background on the server; wherever the user is, say when it finishes or stops.
let voiceWatch = null;
export function watchVoiceSetup() {
  if (voiceWatch) return;
  voiceWatch = setInterval(async () => {
    let s;
    try { s = await get("/api/voice/setup"); } catch { return; }
    if (s.job?.state === "running") return;
    clearInterval(voiceWatch);
    voiceWatch = null;
    if (s.job?.state === "done") toast("Voice is ready. Open Settings → Voice to design a voice.", 10000);
    else if (s.job?.state === "failed") toast(`Voice setup stopped. ${s.job.error}`, 15000);
  }, 4000);
}
// Play audio through the analyser, so the visualizer ring and the mind map move with it.
export async function playAudio(arrayBuffer) {
  const ctx = ensureAudio();
  if (ctx.state === "suspended") await ctx.resume();
  const buf = await ctx.decodeAudioData(arrayBuffer);
  await new Promise((done) => {
    const src = ctx.createBufferSource();
    src.buffer = buf;
    src.connect(analyser);
    speakingNow++;
    src.onended = () => { speakingNow--; done(); };
    src.start();
  });
}
const liveAnalyser = () => (speakingNow > 0 ? analyser : null);

// ---------------------------------------------------------------- look: palette, room, mind map
export function applyLook(settings) {
  const p = palettes.resolve(settings);
  app.palette = p;
  palettes.applyCss(p);
  if (app.room) app.room.setColors(palettes.roomColors(p));
  else app.room = createRoom($(".room-canvas"), { colors: palettes.roomColors(p), getAnalyser: liveAnalyser });
  const key = JSON.stringify(palettes.mindPalette(p));
  if (app.mapKey !== key) {
    app.map?.destroy();
    app.mapKey = key;
    app.map = createMindMap($(".mind"), { threeUrl: "three", mode: "overlay", palette: palettes.mindPalette(p),
      voiceLevel: () => app.room?.voiceLevel() || 0, onClose: () => setFocus(false) });
    // the overlay's close button means "back to the split view" here; the split button would be redundant
    mindPoll.restart();
  }
}

// The camera is off every launch; it only runs after a click on the room's button.
let parallax = null;
async function toggleParallax() {
  const btn = $(".parallax-btn");
  const off = () => { parallax = null; btn.setAttribute("aria-pressed", "false"); app.room.setHead(); };
  if (parallax) { parallax.stop(); off(); return; }
  btn.disabled = true;
  try {
    parallax = await startHeadTracking({ onHead: (h) => app.room.setHead(h), onLost: () => app.room.setHead(),
      onError: (e) => { off(); toast(`Parallax stopped: ${e}`); } });
    btn.setAttribute("aria-pressed", "true");
  } catch (e) {
    toast(`Couldn't start the camera: ${e.message || e}`);
  }
  btn.disabled = false;
}

async function loadAvatar(settings) {
  if (!(settings.avatar?.enabled && settings.avatar?.file)) { app.room.removeAvatar(); return; }
  try {
    const r = await api("/api/avatar", { raw: true });
    if (!r.ok) return;
    const url = URL.createObjectURL(await r.blob());
    await app.room.loadAvatar(url);
    URL.revokeObjectURL(url);
  } catch (e) {
    toast(`Couldn't load the avatar: ${e.message || e}`);
  }
}

// ---------------------------------------------------------------- the mind map's feeds
const mindPoll = (() => {
  let timers = [], cursor = null;
  const BACKLOG_S = 20;
  async function graph() {
    try { app.map?.feed({ self: { online: true, version: app.state?.version, graph: await get("/api/mind/graph"), activity: {} } }); }
    catch { app.map?.feed({ self: { online: false, graph: {}, activity: {} } }); }
  }
  async function nodes() {
    try {
      const r = await get("/api/mind/nodes");
      app.map?.feed({ nodes: { online: true, ...r } });
    } catch (e) { console.warn("mind map nodes:", e); }
  }
  async function evs() {
    try {
      const r = await get(`/api/mind/events?since=${cursor || 0}`);
      let list = r.events || [];
      if (cursor === null) list = list.filter((e) => (e.at || 0) > Date.now() / 1000 - BACKLOG_S);
      cursor = r.last || 0;
      app.map?.feed({ events: { online: true, events: list, last: cursor } });
    } catch { cursor = null; }
  }
  return {
    restart() {
      timers.forEach(clearInterval);
      cursor = null;
      graph(); nodes(); evs();
      timers = [setInterval(graph, 5000), setInterval(nodes, 15000), setInterval(evs, 1000)];
    },
    nodesNow: nodes,
  };
})();

// ---------------------------------------------------------------- top bar
const PROVIDER_NAMES = { nim: "NVIDIA NIM", openai: "Custom endpoint", ollama: "Ollama", lmstudio: "LM Studio", llamacpp: "llama.cpp" };
const GIT_WORDS = { none: "Look only", commit: "Commit", branch: "Commit + branch", full: "Commit, branch, push" };
const STATE_WORDS = { idle: "Ready", thinking: "Thinking", working: "Working", waiting: "Waiting for you", replying: "Replying", error: "Something went wrong" };

// What the agent is doing right now: the dot and words beside the name, and how the avatar holds themselves.
export function setAgentState(kind, detail = "") {
  const who = $(".who");
  who.dataset.state = kind;
  $(".state-text").textContent = detail || STATE_WORDS[kind] || "";
  app.room?.setState(kind === "error" ? "idle" : kind);
}

export async function refresh() {
  const st = await get("/api/state");
  app.state = st;
  const s = st.settings, name = aiName();
  $(".ai-name").textContent = s.name || "Lumi-Nite";
  document.title = s.name ? `${s.name} · Lumi-Nite` : "Lumi-Nite";
  const ws = st.workspace, wsBtn = $(".ws");
  $(".ws-name").textContent = ws.path ? ws.path.split(/[\\/]/).filter(Boolean).pop() : "Choose a folder";
  wsBtn.classList.toggle("unset", !ws.path);
  wsBtn.title = ws.path ? `${name} works in ${ws.path}${ws.git ? "" : " (not a git repository)"}. Click to change.`
    : `Choose the folder ${name} works in`;
  $(".ws-branch").hidden = !ws.branch;
  $(".ws-branch-name").textContent = ws.branch || "";
  const p = s.provider, hermes = s.engine === "hermes";
  const model = (hermes && s.hermes?.model) || p.model || "";
  const short = model.split("/").pop();
  $(".brain-name").textContent = hermes ? `Hermes${short ? ` · ${short}` : ""}` : (short || "Choose a model");
  $(".brain-pill").classList.toggle("unset", !hermes && !model);
  $(".brain-pill").title = `${name} thinks with ${model || "no model yet"} on ${PROVIDER_NAMES[p.kind] || p.kind}`
    + `${hermes ? ", and Hermes Agent drives the work" : ""}. Click to change.`;
  $(".git-name").textContent = GIT_WORDS[s.git_level] || s.git_level;
  $(".git-pill").title = `How far ${name} may go with git: ${(GIT_WORDS[s.git_level] || s.git_level).toLowerCase()}. Click to change.`;
  $(".speak").checked = !!s.voice?.autoplay && s.voice?.engine !== "none";
  $(".speak").disabled = s.voice?.engine === "none";
  return st;
}

// ---------------------------------------------------------------- chat
const log = $(".log");
function scrollDown() { log.scrollTop = log.scrollHeight; }
function md(text) { return window.DOMPurify.sanitize(marked.parse(String(text || ""), { breaks: true })); }
// Links in replies never navigate this window (it holds the API token): they open in the system browser.
window.DOMPurify.addHook("afterSanitizeAttributes", (node) => {
  if (node.tagName === "A") { node.setAttribute("target", "_blank"); node.setAttribute("rel", "noopener noreferrer"); }
});
log.addEventListener("click", (e) => {
  const a = e.target.closest("a[href]");
  if (!a) return;
  e.preventDefault();
  if (/^https?:/i.test(a.href)) window.open(a.href, "_blank", "noopener");
});

function addMsg(role, text, thought, files) {
  const el = document.createElement("div");
  el.className = `msg ${role}`;
  if (role === "ai") el.innerHTML = md(text); else el.textContent = text;
  renderAttachments(el, files);
  if (thought) {
    const t = document.createElement("div");
    t.className = "thought";
    t.textContent = thought;
    el.appendChild(t);
  }
  log.appendChild(el);
  scrollDown();
  return el;
}

function addTool(name, summary) {
  const el = document.createElement("div");
  el.className = "tool";
  el.innerHTML = `<details><summary>⚙ ${esc(summary || name)}</summary><pre>…</pre></details>`;
  log.appendChild(el);
  scrollDown();
  return el;
}

function colourDiff(text) {
  return esc(text).split("\n").map((l) => (l.startsWith("+") && !l.startsWith("+++") ? `<span class="diff-add">${l}</span>`
    : l.startsWith("-") && !l.startsWith("---") ? `<span class="diff-del">${l}</span>` : l)).join("\n");
}

function addApproval(req) {
  const el = document.createElement("div");
  el.className = `approval${req.dangerous ? " dangerous" : ""}`;
  el.innerHTML = `
    <h4>${req.dangerous ? `⚠ Destructive -- ${esc(aiName())} has to ask every time` : `${esc(aiName())} would like to`} · ${esc(req.tool)}</h4>
    <div class="what">${esc(req.summary)}</div>
    ${req.detail && req.detail !== req.summary ? `<pre>${colourDiff(req.detail)}</pre>` : ""}
    <div class="row">
      <button class="primary" data-c="once">Allow once</button>
      ${req.can_always ? `<button data-c="always" title="Remembered for exactly this (${esc(req.tool)} on this same target)">Always allow this</button>` : ""}
      <button class="danger" data-c="deny">Deny</button>
    </div>`;
  el.querySelectorAll("button").forEach((b) => b.addEventListener("click", async () => {
    el.querySelectorAll("button").forEach((x) => { x.disabled = true; });
    try {
      await post(`/api/approvals/${req.id}`, { choice: b.dataset.c });
      el.classList.add("answered");
      if (busy) setAgentState(b.dataset.c === "deny" ? "thinking" : "working");
      el.querySelector(".row").innerHTML = `<span class="note">${{ once: "Allowed once.", always: "Always allowed.", deny: "Denied." }[b.dataset.c]}</span>`;
    } catch (e) { toast(e.message); }
  }));
  log.appendChild(el);
  scrollDown();
  app.room?.ripple("ripple");
}

let busy = false, controller = null;
async function send(text, files = []) {
  if (busy || (!text.trim() && !files.length)) return;
  busy = true;
  $(".send").disabled = true;
  $(".stop").hidden = false;
  addMsg("user", text, null, files);
  setAgentState("thinking");
  let bubble = null, said = "", failed = false;
  const tools = new Map();
  controller = new AbortController();
  try {
    await stream("/api/chat", { text, attachments: files.map((f) => f.id) }, (ev) => {
      switch (ev.type) {
        case "text":
          said += ev.text;
          if (!bubble) { bubble = addMsg("ai", ""); setAgentState("replying"); }
          bubble.innerHTML = md(said);
          scrollDown();
          break;
        case "thought": {
          if (!bubble) bubble = addMsg("ai", said);
          const t = document.createElement("div");
          t.className = "thought";
          t.textContent = ev.text;
          bubble.appendChild(t);
          break;
        }
        case "tool":
          if (ev.phase === "start") {
            bubble = null; said = "";
            tools.set(ev.name, addTool(ev.name, ev.summary));
            setAgentState("working", `Working · ${ev.summary || ev.name}`);
            app.room.ripple("ripple");
          } else {
            const el = tools.get(ev.name) || addTool(ev.name, ev.name);
            el.classList.add(ev.ok ? "ok" : "fail");
            el.querySelector("pre").textContent = ev.output || "";
            if (ev.image) {      // a screenshot the companion took: show it (fetched with the token, as <img src> can't send it)
              api(`/api/shots/${encodeURIComponent(ev.image)}`, { raw: true }).then(async (r) => {
                if (!r.ok) return;
                const img = document.createElement("img");
                img.className = "shot";
                img.alt = "The screenshot";
                img.src = URL.createObjectURL(await r.blob());
                img.addEventListener("click", () => img.classList.toggle("big"));
                el.appendChild(img);
                scrollDown();
              }).catch(() => {});
            }
            tools.delete(ev.name);
            setAgentState("thinking");
          }
          break;
        case "approval":
          addApproval(ev);
          setAgentState("waiting");
          app.room.react("notice");
          break;
        case "done":
          app.room.ripple("done");
          app.room.react("done");
          if (ev.reply && $(".speak").checked) speak(ev.reply);
          break;
        case "error":
          addMsg("error", ev.message);
          failed = true;
          app.room.react("error");
          break;
      }
    }, controller.signal);
  } catch (e) {
    if (e.name !== "AbortError") { addMsg("error", e.message || String(e)); failed = true; app.room.react("error"); }
  } finally {
    busy = false;
    $(".send").disabled = false;
    $(".stop").hidden = true;
    setAgentState(failed ? "error" : "idle");
    if (failed) setTimeout(() => { if (!busy) setAgentState("idle"); }, 6000);
    refresh().catch(() => {});
    mindPoll.nodesNow();
  }
}

async function loadHistory() {
  const { history } = await get("/api/history");
  log.innerHTML = "";
  if (!history.length) {
    log.innerHTML = `<div class="empty">Say hi to ${esc(aiName())}. ${esc(aiName())} works in the folder you choose in the top bar, and asks before changing anything.</div>`;
    return;
  }
  for (const m of history.slice(-60)) {
    // a message with attachments is stored with the files' text inside it: show what was typed, and the files as chips
    if (m.role === "user") addMsg("user", m.attachments ? m.content.split("\n\n[Attached: ")[0] : m.content, null, m.attachments);
    else if (m.role === "assistant") addMsg("ai", m.content, m.thought);
  }
  // a turn still waiting on you (the window reloaded mid-turn): its approvals come back
  try { for (const req of (await get("/api/approvals")).pending) addApproval(req); } catch { /* none */ }
}

// ---------------------------------------------------------------- layout: focus + drag bars
// What the window shows: "split" (chat beside the mind map), "chat" or "map".
let view = "split";
function setView(v) {
  view = v;
  $(".layout").classList.toggle("focus", v === "map");
  $(".layout").classList.toggle("chat-only", v === "chat");
  document.querySelectorAll(".view-seg button").forEach((b) => {
    b.classList.toggle("on", b.dataset.view === v);
    b.setAttribute("aria-pressed", String(b.dataset.view === v));
  });
  app.map?.resize();
}
const setFocus = (on) => setView(on ? "map" : "split");
function dragBars() {
  const root = document.documentElement.style;
  const bar = (el, axis, set) => el.addEventListener("pointerdown", (e) => {
    e.preventDefault();
    el.setPointerCapture(e.pointerId);
    const move = (ev) => set(ev);
    const up = () => { el.removeEventListener("pointermove", move); el.removeEventListener("pointerup", up); app.map?.resize(); };
    el.addEventListener("pointermove", move);
    el.addEventListener("pointerup", up);
  });
  bar($(".drag-h"), "x", (ev) => root.setProperty("--side-w", `${Math.min(70, Math.max(24, ev.clientX / innerWidth * 100))}%`));
  bar($(".drag-v"), "y", (ev) => {
    const side = $(".side").getBoundingClientRect();
    root.setProperty("--room-h", `${Math.min(75, Math.max(12, (ev.clientY - side.top) / side.height * 100))}%`);
  });
}

// ---------------------------------------------------------------- start
async function pickWorkspace() {
  let path = "";
  if (window.pywebview?.api?.pick_folder) path = await window.pywebview.api.pick_folder();
  else path = prompt(`Folder for ${aiName()} to work in:`, app.state?.settings.workspace || "") || "";
  if (!path) return;
  try { await post("/api/workspace", { path }); await refresh(); toast("Workspace set."); }
  catch (e) { toast(e.message); }
}

export async function afterSettingsChange() {
  const st = await refresh();
  applyLook(st.settings);
  await loadAvatar(st.settings);
  mindPoll.nodesNow();
}

async function start() {
  if (!hasToken()) {
    document.body.innerHTML = `<p class="empty" style="margin-top:20vh">Open Lumi-Nite from its own window -- this page only works there.</p>`;
    return;
  }
  dragBars();
  const st = await refresh();
  applyLook(st.settings);
  loadAvatar(st.settings);
  await loadHistory();
  const attachments = createAttachments({ button: $(".attach-btn"), input: $(".attach-input"), tray: $(".attach-tray"),
    dropTarget: $(".chat"), pasteTarget: $(".composer textarea") });
  $(".composer").addEventListener("submit", (e) => {
    e.preventDefault();
    const ta = $(".composer textarea");
    if (busy) return;                                          // keep what is typed and attached until the turn ends
    if (attachments.busy) { toast("Still adding your file -- one moment."); return; }
    const text = ta.value;
    if (!text.trim() && !attachments.count) return;
    ta.value = "";
    if (audioCtx?.state === "suspended") audioCtx.resume();
    send(text, attachments.take());
  });
  $(".composer textarea").addEventListener("keydown", (e) => {
    if (e.key === "Enter" && !e.shiftKey) { e.preventDefault(); $(".composer").requestSubmit(); }
  });
  $(".stop").addEventListener("click", () => post("/api/chat/stop").catch(() => {}));
  $(".ws").addEventListener("click", pickWorkspace);
  $(".settings-btn").addEventListener("click", () => openSettings());
  $(".git-pill").addEventListener("click", () => openSettings("git"));
  $(".brain-pill").addEventListener("click", () => openSettings("brain"));
  document.querySelectorAll(".view-seg button").forEach((b) => b.addEventListener("click", () => setView(b.dataset.view)));
  $(".speak").addEventListener("change", (e) => { ensureAudio(); post("/api/settings", { voice: { autoplay: e.target.checked } }).catch(() => {}); });
  $(".parallax-btn").addEventListener("click", toggleParallax);
  document.addEventListener("keydown", (e) => {
    if (e.key.toLowerCase() === "f" && !/input|textarea|select/i.test(document.activeElement.tagName)) setFocus(view !== "map");
  });
  if (!st.setup_complete) openSetup();
  else if (st.settings.voice?.engine === "chatterbox") {
    get("/api/voice/setup").then((v) => {
      if (v.job?.state === "running") watchVoiceSetup();
      else if (!v.ready) toast("Voice setup isn't finished. Open Settings → Voice and press Continue.", 10000);
    }).catch(() => {});
  }
}

export const ui = { loadHistory, refresh, pickWorkspace };
start().catch((e) => { document.body.insertAdjacentHTML("beforeend", `<div class="toast">${esc(e.message || e)}</div>`); });
