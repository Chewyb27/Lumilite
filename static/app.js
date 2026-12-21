// Lumilite's window, left to right: the conversations, the chat, the avatar's room, and the mind map or the code
// panel (both tall, so side by side). The room can be switched off. Setup runs first if the companion hasn't been made
// yet. The UI never needs a pronoun for the companion: it says their name (any gender works).

import { marked } from "marked";
import { api, get, post, stream, esc, toast, canTalk } from "./api.js";
import { createMindMap } from "./mind_map.js";
import { mindHost } from "./mind_host.js";
import { createRoom } from "./room.js";
import { createCodeView } from "./code_view.js";
import { createSystemView } from "./system_view.js";
import { renderChanges } from "./changes_card.js";
import { openGit } from "./git_panel.js";
import { initCharacterMenu } from "./characters.js";
import * as palettes from "./palettes.js";
import { openSetup } from "./setup.js";
import { openSettings } from "./settings.js";
import { createAttachments, renderAttachments } from "./attachments.js";
import { startTask, loadDurations, toolLabel, resultLine, fmtDuration, commandExpectMs, writingExpectMs, samplesFor, recordDuration, estimateMs } from "./task_bubbles.js";
import { initSessions, refreshSessions, activeWorkspace } from "./sessions.js";
import { createContextMeter } from "./context_meter.js";
import { playApprovalCue, playTaskDoneCue } from "./cues.js";

const $ = (s) => document.querySelector(s);
export const app = { state: null, room: null, map: null, palette: null };
// The companion's name is whatever the user chose; until they have, the UI says "your AI".
export const aiName = () => app.state?.settings?.name || "your AI";

// ---------------------------------------------------------------- audio (the voice -> visualizer + mind map)
let audioCtx = null, analyser = null, gainNode = null, speakingNow = 0;
// Voice volume (0..1) and mute, remembered between sessions.
let voiceVolume = parseFloat(localStorage.getItem("voiceVolume") ?? "1");
if (!Number.isFinite(voiceVolume)) voiceVolume = 1;
let voiceMuted = localStorage.getItem("voiceMuted") === "1";
export const getVoiceVolume = () => (voiceMuted ? 0 : voiceVolume);
function ensureAudio() {
  if (!audioCtx) {
    audioCtx = new AudioContext();
    gainNode = audioCtx.createGain();
    gainNode.gain.value = getVoiceVolume();
    analyser = audioCtx.createAnalyser();
    analyser.fftSize = 256;
    analyser.connect(gainNode);
    gainNode.connect(audioCtx.destination);
  }
  return audioCtx;
}
export function setVoiceVolume(v, muted = voiceMuted) {
  voiceVolume = Math.min(1, Math.max(0, v));
  voiceMuted = !!muted;
  localStorage.setItem("voiceVolume", String(voiceVolume));
  localStorage.setItem("voiceMuted", voiceMuted ? "1" : "0");
  if (gainNode) gainNode.gain.value = getVoiceVolume();
}
// Each queued clip is {text, msg}: msg says which chat message it belongs to, so Skip can drop the rest of one
// message (every clip of it, queued, being fetched, or still to be written) and carry on with the next message.
const speakQueue = [];
speakQueue.spoken = [];      // each clip being fetched, in order, so the avatar can time gestures to what it says
let speakBusy = false, msgSeq = 0, playingSrc = null, playingMsg = null;
const skippedMsgs = new Set();
export const newSpeechMessage = () => ++msgSeq;
function nextChunk() { const c = speakQueue.shift(); speakQueue.spoken.push(c); return c; }
// Skip: stop the message being spoken now and drop what is left of it; the next message plays from its start.
export function skipSpeechMessage() {
  const m = playingMsg ?? speakQueue.spoken[0]?.msg ?? speakQueue[0]?.msg;
  if (m == null) return;
  skippedMsgs.add(m);
  for (let i = speakQueue.length - 1; i >= 0; i--) if (speakQueue[i].msg === m) speakQueue.splice(i, 1);
  if (playingMsg === m) { try { playingSrc?.stop(); } catch { /* already ended */ } }
  voiceControls();
}
// The Skip button shows only while there is something to skip.
function voiceControls() {
  const b = document.querySelector(".voice-skip");
  if (b) b.disabled = !(playingSrc || speakQueue.length || speakQueue.spoken.length);
}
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
/** msg: the chat message this text belongs to (newSpeechMessage()); each call is its own message if left out. */
export async function speak(text, msg = newSpeechMessage()) {
  if (skippedMsgs.has(msg)) return;          // the rest of a message that was skipped while it was still being written
  const clean = String(text || "").replace(/```[\s\S]*?```/g, " (code) ").replace(/[*_`#>]/g, "").trim();
  if (!clean) return;
  speakQueue.push(...speechChunks(clean).map((t) => ({ text: t, msg })));
  voiceControls();
  if (speakBusy) return;
  speakBusy = true;
  // Keep a couple of clips fetching ahead of playback, so the voice never sits silent waiting for the
  // next clip to be generated -- including clips that arrive from a later message mid-stream.
  let inflight = [];
  const pump = () => {
    while (inflight.length < 2 && speakQueue.length) inflight.push(fetchSpeech(nextChunk().text));
  };
  try {
    pump();
    while (inflight.length) {
      const r = await inflight.shift();
      pump();
      if (!r.ok) {
        let e = "";
        try { e = (await r.json()).error; } catch { /* */ }
        speakQueue.length = 0;
        speakQueue.spoken.length = 0;
        inflight.forEach((f) => f.catch(() => {}));
        inflight.length = 0;
        toast(e || "The voice isn't available right now. Open Settings \u2192 Voice to see why.", 12000);
        break;
      }
      const audio = await r.arrayBuffer();
      const clip = speakQueue.spoken.shift() || { text: "", msg: null };
      pump();
      if (!skippedMsgs.has(clip.msg)) {
        playingMsg = clip.msg;
        await playAudio(audio, clip.text);
        playingMsg = null;
      }
      pump();
      voiceControls();
    }
  } catch (e) {
    speakQueue.length = 0;
    speakQueue.spoken.length = 0;
    toast(`The voice stopped: ${e.message || e}. Open Settings → Voice to check it.`, 12000);
  } finally {
    speakBusy = false;
    playingMsg = null;
    voiceControls();
  }
}
// Speaking while the reply streams in: each complete sentence goes to the voice as soon as it has arrived (code blocks
// are skipped), so the first words play while the rest is still being written. finish() sends whatever is left.
function speechFeeder() {
  let buf = "", inCode = false, said = false, msg = newSpeechMessage();
  const flush = (all) => {
    // drop fenced code: everything between ``` pairs
    let out = "";
    while (buf) {
      const at = buf.indexOf("```");
      if (at < 0) { if (!inCode) out += buf; buf = ""; break; }
      if (!inCode) out += buf.slice(0, at);
      inCode = !inCode;
      buf = buf.slice(at + 3);
    }
    pendingSpeech += out;
    const m = all ? pendingSpeech.length : (() => { const r = /[.!?…](?=\s)|\n/g; let last = -1, x; while ((x = r.exec(pendingSpeech))) last = x.index + 1; return last; })();
    if (m > 0) {
      const piece = pendingSpeech.slice(0, m);
      pendingSpeech = pendingSpeech.slice(m);
      if (piece.trim() && /\w/.test(piece)) { said = true; speak(piece, msg); }
    }
  };
  let pendingSpeech = "";
  return {
    feed(t) { buf += t; flush(false); },
    // the end of a chat bubble: what follows is the next message (Skip stops at its start)
    finish() { flush(true); msg = newSpeechMessage(); return said; },
  };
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
// `text` (optional) is what the clip says: the avatar times its gestures to it (questions, emphasis, lists, greetings).
export async function playAudio(arrayBuffer, text = "") {
  const ctx = ensureAudio();
  if (ctx.state === "suspended") await ctx.resume();
  const buf = await ctx.decodeAudioData(arrayBuffer);
  await new Promise((done) => {
    const src = ctx.createBufferSource();
    src.buffer = buf;
    src.connect(analyser);
    speakingNow++;
    playingSrc = src;
    voiceControls();
    app.room?.speak(text, buf.duration);
    app.room?.face?.sentence?.(text);   // the line colours her face while it plays: question, laugh, ponder...
    src.onended = () => {
      speakingNow--;
      if (playingSrc === src) playingSrc = null;
      if (!speakingNow) app.room?.speak(null);
      voiceControls();
      done();
    };
    src.start();
  });
}
const liveAnalyser = () => (speakingNow > 0 ? analyser : null);

// the room's face controller (face.js) when an avatar is loaded: mood, sentence accents, eye life
export const avatarFace = () => app.room?.face ?? null;

// Depth (head tracking, headtrack.js): the view swings around her as the viewer moves their own head. Off
// every load; the camera only runs while it is on and the video never leaves this device.
const depthBtn = document.querySelector(".depth-toggle");
if (depthBtn) {
  depthBtn.addEventListener("click", async () => {
    depthBtn.disabled = true;
    const r = await app.room?.toggleDepth?.();
    depthBtn.setAttribute("aria-pressed", r ? "true" : "false");
    if (r !== true) toast(typeof r === "string" ? r : "Depth needs the character view", 9000);
    depthBtn.disabled = false;
  });
}

// ---------------------------------------------------------------- look: palette, room, mind map
export function applyLook(settings) {
  const p = palettes.resolve(settings);
  app.palette = p;
  palettes.applyCss(p);
  if (app.room) app.room.setColors(palettes.roomColors(p));
  else app.room = createRoom($(".room-canvas"), { colors: palettes.roomColors(p), getAnalyser: liveAnalyser });
  app.room.configure({ camera: settings.camera, motion: settings.motion, performance: settings.performance });
  app.room.setLighting(settings.lighting);
  app.room.setActive(roomOpen);
  const key = JSON.stringify(palettes.mindPalette(p));
  if (app.mapKey !== key) {
    app.map?.destroy();
    app.mapKey = key;
    app.map = createMindMap($(".mind"), { ...mindHost, threeUrl: "three", mode: "overlay", palette: palettes.mindPalette(p),
      voiceLevel: () => app.room?.voiceLevel() || 0, onClose: () => setFocus(false) });
    // the overlay's close button means "back to the split view" here; the split button would be redundant
    mindPoll.restart();
  }
}

// The avatar is loaded again only when it actually changed (a new file, shown or hidden). It used to be loaded on every
// settings save, and each copy's textures stayed on the GPU: gigabytes after a while.
let avatarKey = null;
async function loadAvatar(settings) {
  const on = !!(settings.avatar?.enabled && settings.avatar?.file);
  const key = on ? `${settings.avatar.file}|${settings.avatar.rev || ""}` : "";
  if (key === avatarKey) return;
  if (on && !roomOpen) return;      // loaded when the room is switched on (setRoomOpen)
  avatarKey = key;
  if (!on) { app.room.removeAvatar(); return; }
  try {
    const r = await api("/api/avatar", { raw: true });
    if (!r.ok) return;
    const url = URL.createObjectURL(await r.blob());
    await app.room.loadAvatar(url);
    URL.revokeObjectURL(url);
  } catch (e) {
    avatarKey = null;
    toast(`Couldn't load the avatar: ${e.message || e}`);
  }
}

// Lumi (lumi_link.js): only when this PC has the link switched on and she's the active character
let lumiLink = null, lumiLinkLoading = null, lumiMapOn = false;
async function syncLumiLink(st) {
  // the Host banner: on whenever the link exists here, whichever character is active
  if (st.lumi_link?.character) import("./lumi_link.js").then((m) => m.watchHosting());
  let on = !!st.lumi_link?.character && st.lumi_link.active;
  if (on && !lumiLink) {
    lumiLinkLoading ||= import("./lumi_link.js").then((m) => m.createLumiLink());
    lumiLink = await lumiLinkLoading;
  }
  if (!lumiLink) return;
  on = !!app.state?.lumi_link?.active;     // the newest state wins if another refresh came in meanwhile
  // her mind map comes from her own server (its own event numbers): start the map's feeds over when that changes
  if (on !== lumiMapOn) { lumiMapOn = on; if (app.map) mindPoll.restart(); }
  if (on) lumiLink.start(() => afterSettingsChange());
  else lumiLink.stop();
  app.room?.setMotionWrap(on ? lumiLink.wrap : null);
}
app.lumiLink = () => lumiLink;

// ---------------------------------------------------------------- the mind map's feeds
const mindPoll = (() => {
  let timers = [], cursor = null;
  const BACKLOG_S = 20;
  async function graph() {
    try { app.map?.feed({ lumi: { online: true, version: app.state?.version, graph: await get("/api/mind/graph"), activity: {} } }); }
    catch { app.map?.feed({ lumi: { online: false, graph: {}, activity: {} } }); }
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
const PROVIDER_NAMES = { local: "this PC", nim: "NVIDIA NIM", openai: "Custom endpoint", ollama: "Ollama", lmstudio: "LM Studio", llamacpp: "llama.cpp" };
const LOCAL_KINDS = ["local", "ollama", "llamacpp", "lmstudio"];  // settings::LOCAL_PROVIDERS
const GIT_WORDS = { none: "Look only", commit: "Commit", branch: "Commit + branch", full: "Commit, branch, push" };
const STATE_WORDS = { idle: "Ready", thinking: "Thinking", working: "Working", waiting: "Waiting for you", replying: "Replying", error: "Something went wrong" };

// What the agent is doing right now: the dot and words beside the name, and how the avatar holds themselves.
export function setAgentState(kind, detail = "") {
  const who = $(".who");
  who.dataset.state = kind;
  $(".state-text").textContent = detail || STATE_WORDS[kind] || "";
  app.room?.setState(kind === "error" ? "idle" : kind);
}

let notesDirty = false, notesTimer = 0;
// Show the active character's notes (called on load and whenever the state is refreshed, e.g. after switching character).
function showNotes() {
  const t = $(".notes-text");
  if (!t || notesDirty) return;
  const v = app.state?.settings?.notes || "";
  if (t.value !== v) t.value = v;
}
export async function refresh() {
  const st = await get("/api/state");
  app.state = st;
  syncLumiLink(st);
  showNotes();
  const s = st.settings, name = aiName();
  $(".ai-name").textContent = s.name || "Lumilite";
  document.title = s.name ? `${s.name} · Lumilite` : "Lumilite";
  const ws = st.workspace, wsBtn = $(".ws");
  $(".ws-name").textContent = ws.path ? ws.path.split(/[\\/]/).filter(Boolean).pop() : "Choose a folder";
  wsBtn.classList.toggle("unset", !ws.path);
  wsBtn.title = ws.path ? `${name} works in ${ws.path}${ws.git ? "" : " (not a git repository)"}. Click to change.`
    : `Choose the folder ${name} works in`;
  $(".ws-branch").hidden = !ws.branch;
  $(".ws-branch-name").textContent = ws.branch || "";
  const p = s.provider, hermes = s.engine === "hermes";
  // the model on this PC has no provider.model: its name comes from Settings -> This PC (st.local_model)
  const model = (hermes && s.hermes?.model) || (p.kind === "local" ? st.local_model : p.model) || "";
  const short = model.split("/").pop();
  $(".brain-name").textContent = hermes ? `Hermes${short ? ` · ${short}` : ""}` : (short || "Choose a model");
  $(".brain-pill").classList.toggle("unset", !hermes && !model);
  $(".brain-pill").title = `${name} thinks with ${model || "no model yet"} on ${PROVIDER_NAMES[p.kind] || p.kind}`
    + `${hermes ? ", and Hermes Agent drives the work" : ""}. Click to change.`;
  $(".git-name").textContent = GIT_WORDS[s.git_level] || s.git_level;
  $(".git-pill").title = `Open the Git window: changes, history, branches, stashes, tags, remotes. (${name} may: ${(GIT_WORDS[s.git_level] || s.git_level).toLowerCase()})`;
  $(".speak").checked = !!s.voice?.autoplay && s.voice?.engine !== "none";
  $(".speak").disabled = s.voice?.engine === "none";
  // think: the levels the chosen model takes (Qwen4 on this PC: off/low/high/max; most local models: off/on; the
  // cloud: off to high), with the saved setting shown as the nearest of them
  const local = LOCAL_KINDS.includes(p.kind), think = st.think || { levels: [], level: "off" };
  const sel = $(".think");
  sel.innerHTML = think.levels.map((l) => `<option value="${l.value}">${l.label}</option>`).join("");
  sel.value = think.level;
  $(".think-toggle").hidden = hermes || think.levels.length < 2;  // Hermes Agent runs its own model and settings
  // the levels are being read from the model (its template, Ollama, OpenRouter): look again shortly
  if (!think.known && !hermes && (refresh.thinkTries = (refresh.thinkTries || 0) + 1) <= 5) setTimeout(() => refresh().catch(() => {}), 1500);
  if (think.known) refresh.thinkTries = 0;
  $(".think-toggle").title = `How hard ${model || "the model"} thinks before answering. Higher is more careful on hard work and `
    + `${local ? "on this PC much slower to the first word" : "slower to the first word"}; off is fastest. It changes with the model.`;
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

// When a message was sent, small under its bubble (style.css [data-time]::after -- an attribute, so a reply
// re-rendered while it streams keeps it). Today: the time; this week: the day too; older: the date.
// `at` is epoch seconds; undefined means now, null means unknown.
function stampMessage(el, at) {
  if (at === null || !el) return el;
  const d = at === undefined ? new Date() : new Date(at * 1000);
  if (Number.isNaN(d.getTime())) return el;
  const now = new Date();
  const time = d.toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
  let label = time;
  if (d.toDateString() !== now.toDateString()) {
    const days = (now - d) / 86400000;
    label = days < 6 ? `${d.toLocaleDateString([], { weekday: "short" })} ${time}`
      : `${d.toLocaleDateString([], { day: "numeric", month: "short", ...(d.getFullYear() !== now.getFullYear() ? { year: "numeric" } : {}) })}, ${time}`;
  }
  el.dataset.time = label;
  el.title = d.toLocaleString();
  return el;
}

// The line under a finished reply: what thought it, how long it took, how much work it was.
function statsLine(stats) {
  if (!stats) return "";
  const bits = [];
  if (stats.model) bits.push(String(stats.model).split("/").pop());
  if (stats.seconds != null) bits.push(fmtDuration(stats.seconds * 1000));
  if (stats.tools) bits.push(`${stats.tools} tool${stats.tools === 1 ? "" : "s"}`);
  if (stats.rounds > 1) bits.push(`${stats.rounds} steps`);
  if (stats.context_tokens) bits.push(`~${stats.context_tokens >= 1000 ? `${(stats.context_tokens / 1000).toFixed(1)}k` : stats.context_tokens} tokens of context`);
  return bits.join(" · ");
}
// The files a reply changed, with Undo (changes_card.js); opening one shows it in the code tab.
function showChanges(el, id) {
  renderChanges(el, id, {
    onOpen: (p) => { setPanel("code"); app.code?.open(p); },
    onReverted: (paths) => app.code?.refresh(paths),
  });
}

// A reply whose turn never finished (the app closed mid-turn): say so, and list the steps it got through.
function interruptedNote(el, tools) {
  const d = document.createElement("details");
  d.className = "msg-interrupted";
  d.innerHTML = `<summary>⚠ Cut off: the app closed before this turn finished${tools.length ? ` (${tools.length} step${tools.length === 1 ? "" : "s"} done)` : ""}</summary><ul></ul>`;
  const ul = d.querySelector("ul");
  for (const t of tools) {
    const li = document.createElement("li");
    li.textContent = (t.summary || t.name || "?") + (t.running ? " (still running when it closed)" : t.ok === false ? " (failed)" : "");
    ul.appendChild(li);
  }
  if (!tools.length) d.querySelector("summary").style.cursor = "default";
  el.appendChild(d);
}

function addStats(el, stats) {
  const line = statsLine(stats);
  if (!el || !line) return;
  el.querySelector(".msg-stats")?.remove();
  const s = document.createElement("div");
  s.className = "msg-stats";
  s.textContent = line;
  el.appendChild(s);
}

// The model's own reasoning, Lumi-style: a quiet "thinking" block that fills as it streams; a pause of a few seconds
// starts a new one, so separate bursts stay apart.
const THINK_GAP_MS = 2500;
// The little scroll box inside a thinking block follows the new text on its own, unless the user scrolled it
// in the last few seconds (then it stays where they put it until they leave it alone again).
const THINK_STICK_MS = 4000;
function thinkingStream() {
  let el = null, text = "", last = 0, raf = 0, box = null, boxTouched = 0;
  const onScroll = () => { if (!box) return; boxTouched = box.scrollHeight - box.scrollTop - box.clientHeight > 2 ? Date.now() : 0; };
  const draw = () => { raf = 0; if (el) { el.querySelector(".think-text").textContent = text; if (box && Date.now() - boxTouched > THINK_STICK_MS) box.scrollTop = box.scrollHeight; if (nearBottom()) scrollDown(); } };
  return {
    add(t) {
      const now = Date.now();
      if (!el || now - last > THINK_GAP_MS || !el.isConnected) {
        const stick = nearBottom();
        el = document.createElement("details");
        el.className = "thinking streaming";
        el.open = true;
        el.innerHTML = `<summary>💭 Thinking</summary><div class="think-text"></div>`;
        log.appendChild(el);
        box = el.querySelector(".think-text");
        box.addEventListener("scroll", onScroll);
        boxTouched = 0;
        text = "";
        if (stick) scrollDown();
      }
      last = now;
      text += t;
      if (!raf) raf = requestAnimationFrame(draw);
    },
    end() {
      if (!el) return;
      draw();
      el.classList.remove("streaming");
      // stays open, as in Lumi: reasoning is often a sentence or two, and folding it the moment the reply starts
      // made it look as if there had been none (click the heading to fold it)
      el.querySelector("summary").textContent = `💭 Thought (${text.trim().split(/\s+/).length} words)`;
      el = null;
    },
  };
}
const nearBottom = () => log.scrollHeight - log.scrollTop - log.clientHeight < 140;

function addMsg(role, text, thought, files, at) {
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
  if (role !== "error") stampMessage(el, at);
  log.appendChild(el);
  scrollDown();
  return el;
}

// ---- what the agent is doing right now, as progress bubbles (task_bubbles.js): reading the message or a tool's
// result, forming its private thought, writing a tool call, running a tool. Each has a bar and a clock while it runs
// and keeps the result and the time taken when it ends.
function turnTasks() {
  let model = app.state?.settings?.provider?.model || "the model";
  const short = () => String(model).split("/").pop();
  let reading = null, thinking = null, writing = null, compact = null, lastTool = "", tps = 0;
  let wrote = { tool: "", chars: 0, expect: 0 };   // the tool call being written: for its estimate
  const tools = new Map();
  const nearBottom = () => log.scrollHeight - log.scrollTop - log.clientHeight < 120;
  // each step shows in the chat, and the running one also at the top of the Code tab (code_view.js activity)
  const start = (opts) => {
    const stick = nearBottom();
    const t = startTask(log, opts);
    if (stick) scrollDown();
    const m = app.code?.activity({ ...opts, estimateKey: null, startedAt: Date.now(), expectedMs: t.el.dataset.expected ? Number(t.el.dataset.expected) : opts.expectedMs });
    if (!m) return t;
    return {
      el: t.el, get done() { return t.done; }, get label() { return t.label; }, get elapsedMs() { return t.elapsedMs; },
      update(u) { t.update(u); m.update(u); },
      restart() { t.restart(); m.restart(); },
      finish(f) { t.finish(f); m.finish(f); },
    };
  };
  const endReading = () => { if (reading && !reading.done) reading.finish({ label: reading.label.replace(" is reading", " read") }); reading = null; };
  const endThinking = () => { if (thinking && !thinking.done) thinking.finish({ label: "Thought it over" }); thinking = null; };
  const endWriting = () => {
    if (writing && !writing.done) {
      writing.finish({});
      // how big calls of this tool turn out: the estimate for the next one that can't be told from a file
      if (wrote.chars > 200) recordDuration(`chars:${wrote.tool}`, wrote.chars);
    }
    writing = null;
  };
  const writingEstimate = () => {
    if (!writing) return;
    const expectChars = wrote.expect || estimateMs(samplesFor(`chars:${wrote.tool}`));
    const ms = writingExpectMs({ chars: wrote.chars, expectChars, elapsedMs: writing.elapsedMs, tps });
    if (ms) writing.update({ expectedMs: ms });
  };
  const tokens = (n) => `${n >= 1000 ? `${(n / 1000).toFixed(1)}k` : n} tokens of context`;
  return {
    phase(ev) {
      if (ev.model) model = ev.model;
      if (ev.phase === "reading") {
        endThinking(); endWriting();
        if (ev.why === "switch" && reading && !reading.done) {
          reading.update({ detail: `${ev.detail} -- asking ${short()} instead` });
          return;
        }
        if (reading && !reading.done) return;
        // the server says how much is new and how fast this model reads (estimate.rs); else this PC's history
        reading = start({ icon: "📖", className: "tb-compact", estimateKey: `first:${short()}:${ev.why === "message" ? "message" : "result"}`,
          expectedMs: ev.expect_ms || undefined,
          label: ev.why === "result" ? `${aiName()} is reading the ${lastTool || "tool"} result`
            : ev.why === "continue" ? `${aiName()} is carrying on` : `${aiName()} is reading your message`,
          detail: [short(), ev.context_tokens ? tokens(ev.context_tokens) : "",
            ev.new_tokens && ev.context_tokens && ev.new_tokens < ev.context_tokens ? `${ev.new_tokens >= 1000 ? `${(ev.new_tokens / 1000).toFixed(1)}k` : ev.new_tokens} new` : ""]
            .filter(Boolean).join(" · ") });
      } else if (ev.phase === "thinking") {
        endReading();
        if (!thinking) thinking = start({ icon: "💭", className: "tb-compact", label: "Forming a thought", estimateKey: `think:${short()}` });
      } else if (ev.phase === "replying") {
        endReading(); endThinking();
      } else if (ev.phase === "writing") {
        endReading(); endThinking();
        if (ev.chars && writing) {
          wrote.chars = ev.chars;
          if (ev.expect_chars) wrote.expect = ev.expect_chars;
          const of = wrote.expect ? ` of about ${wrote.expect.toLocaleString()}` : "";
          writing.update({ detail: `${ev.chars.toLocaleString()}${of} characters so far${tps ? ` · ${Math.round(tps)} tok/s` : ""}` });
          writingEstimate();
          return;
        }
        if (!writing && ev.tool !== undefined) {
          const name = String(ev.tool || "tool");
          const code = /write_file|edit_file|run_command|patch|execute_code|terminal/.test(name);
          wrote = { tool: name, chars: 0, expect: 0 };
          writing = start({ icon: "✍️", className: "tb-compact", label: `Writing the ${name.replace(/_/g, " ")} call${code ? " (code)" : ""}`, estimateKey: `gen:${name}` });
        }
      } else if (ev.phase === "compacting") {
        endReading();
        if (!compact || compact.done) compact = start({ icon: "🗜️", label: "Compacting the conversation", detail: ev.detail || "", estimateKey: "compact" });
      }
    },
    toolStart(ev) {
      endReading(); endThinking(); endWriting();
      const { label, detail } = toolLabel(ev.name, ev.summary);
      // a command: its own past runs, and the time it is told to wait (agent.rs with_expect)
      const cmd = ev.name === "run_command" && ev.expect;
      const t = start({ icon: ev.name === "look" ? "👁️" : "🔧", label, detail,
        estimateKey: cmd ? `tool:run_command:${ev.expect.key}` : `tool:${ev.name}`,
        expectedMs: cmd ? commandExpectMs(ev.expect, samplesFor) || undefined : undefined });
      if (cmd) { t.cmd = true; app.code?.commandStart(String(ev.summary || "").replace(/^run(?: in background)?:\s*/, "") || ev.expect.key); }
      tools.set(ev.id || ev.name, t);
      return t;
    },
    rate(v) { if (v > 0) { tps = v; writingEstimate(); } },
    // a running command's output so far: its last line in the chat, all of it in the Code tab
    output(ev) {
      app.code?.commandOutput(ev.text, ev.cut);
      const t = [...tools.values()].reverse().find((x) => !x.done && x.cmd);
      const last = String(ev.text).split(/\r?\n/).map((l) => l.trim()).filter(Boolean).pop();
      if (t && last) t.update({ detail: `… ${last.slice(0, 160)}` });
    },
    // waiting on you: no estimate meanwhile (the wait isn't the step's), and its clock starts over once answered
    waiting(ev) {
      const t = [...tools.values()].reverse().find((x) => !x.done);
      if (!t || t.asking) return;
      const detail = t.el.querySelector(".tb-detail").textContent || ev.summary;
      t.asking = { id: ev.id, detail, expected: Number(t.el.dataset.expected) || 0, icon: t.el.querySelector(".tb-icon")?.textContent };
      t.update({ icon: "✋", detail: `${detail} · waiting for your answer`, expectedMs: 0 });
    },
    answered(ev) {
      const t = [...tools.values()].find((x) => !x.done && x.asking && (!ev.id || x.asking.id === ev.id));
      if (!t) return;
      const a = t.asking;
      t.asking = null;
      if (ev.allowed === false) return;               // denied: it ends at once
      t.restart();
      t.update({ icon: a.icon || "⚙️", detail: a.detail, expectedMs: a.expected });
    },
    toolEnd(ev) {
      const key = tools.has(ev.id) ? ev.id : ev.name;
      const t = tools.get(key) || this.toolStart(ev);
      const res = resultLine(ev.output, ev.ok);
      t.finish({ result: res.text, ok: res.ok && ev.ok !== false, durationMs: ev.ms, output: ev.output });
      // the Code tab's list of what this turn has done
      if (ev.name === "run_command") app.code?.commandEnd({ ok: res.ok && ev.ok !== false, ms: ev.ms, result: res.text, output: ev.output });
      else app.code?.logTool({ name: ev.name, label: toolLabel(ev.name, ev.summary), ok: res.ok && ev.ok !== false, ms: ev.ms, result: res.text });
      tools.delete(key);
      tools.delete(ev.id || ev.name);
      lastTool = String(ev.name || "tool").replace(/_/g, " ");
      return t.el;
    },
    end(ok) {
      endReading(); endThinking(); endWriting();
      for (const t of tools.values()) t.finish({ ok, result: ok ? "" : "the turn ended before it finished" });
      tools.clear();
      if (compact && !compact.done) compact.finish({ ok, label: ok ? "Compacted the conversation" : "Compacting stopped" });
    },
  };
}

function colourDiff(text) {
  return esc(text).split("\n").map((l) => (l.startsWith("+") && !l.startsWith("+++") ? `<span class="diff-add">${l}</span>`
    : l.startsWith("-") && !l.startsWith("---") ? `<span class="diff-del">${l}</span>` : l)).join("\n");
}

const RISK_WORDS = { low: "Low risk", medium: "Medium risk", high: "High risk" };
// What the action would actually do, in plain words (the model's review, src/approvals.rs): shown when it arrives.
function explainHtml(req) {
  if (req.explain) {
    return `${req.risk ? `<span class="risk ${esc(req.risk)}">${esc(RISK_WORDS[req.risk] || req.risk)}</span> ` : ""}${esc(req.explain)}`
      + (req.auto_why ? `<div class="auto-why">Auto mode is asking you because: ${esc(req.auto_why)}</div>` : "");
  }
  return req.explaining ? '<span class="pending">Working out what this would do…</span>' : "";
}
function showApprovalInfo(ev) {
  const el = log.querySelector(`.approval[data-id="${CSS.escape(ev.id || "")}"] .explain`);
  if (!el) return;
  el.innerHTML = explainHtml({ explain: ev.explain, risk: ev.risk });
  el.hidden = !ev.explain;
}
// Auto mode let an action go ahead without asking: a one-line note in the chat says so (and why).
function addAutoApproved(ev) {
  const el = document.createElement("div");
  el.className = "auto-ok";
  el.innerHTML = `<b>Auto-approved</b> · ${esc(ev.summary || ev.tool)}${ev.explain ? `<div class="hint">${esc(ev.explain)}</div>` : ""}`;
  el.title = ev.why || "";
  log.appendChild(el);
  if (nearBottom()) scrollDown();
}

function addApproval(req) {
  playApprovalCue();   // something is waiting on you here
  const el = document.createElement("div");
  el.className = `approval${req.dangerous ? " dangerous" : ""}`;
  el.dataset.id = req.id;
  const explain = explainHtml(req);
  el.innerHTML = `
    <h4>${req.dangerous ? `⚠ Destructive -- ${esc(aiName())} has to ask every time` : `${esc(aiName())} would like to`} · ${esc(req.tool)}</h4>
    <div class="explain"${explain ? "" : " hidden"}>${explain}</div>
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
const ctxMeter = createContextMeter($(".ctx-meter"), { isBusy: () => busy });
// An error in the chat gets a Retry button: it sends the same message again (the server sees it is the unanswered
// last message and doesn't save it twice; agent.rs run_turn).
function addError(message, text, files) {
  const el = addMsg("error", message);
  const row = document.createElement("div");
  row.className = "retry-row";
  const b = document.createElement("button");
  b.type = "button";
  b.className = "retry";
  b.textContent = "Retry";
  b.title = "Send the same message again";
  b.addEventListener("click", () => {
    if (busy) return;
    el.remove();
    send(text, files, { retry: true });
  });
  row.appendChild(b);
  el.appendChild(row);
  return el;
}

async function send(text, files = [], { retry = false } = {}) {
  if (busy || (!text.trim() && !files.length)) return;
  if (!retry) addMsg("user", text, null, files);
  log.querySelector(".empty")?.remove();
  setTimeout(refreshSessions, 400);      // the conversation's title and its "replying" dot
  await followTurn((onEvent, signal) => stream("/api/chat", { text, attachments: files.map((f) => f.id) }, onEvent, signal), { text, files });
}

// The window follows one turn at a time: the one in the conversation it shows. Leaving (another conversation, or
// another character) only stops following; the turn carries on on the server (src/turns.rs), and coming back
// replays what it has done so far, then follows it live again.
let following = null, followGen = 0;
function leaveTurn() {
  followGen++;
  controller?.abort();
  controller = null;
  following = null;
  busy = false;
  composerBusy(false);
  // messages that were to follow the turn stay with the conversation they were typed in: back to the composer
  if (afterTurn.length) { restoreToComposer(afterTurn.map((n) => n.text).join("\n\n")); afterTurn.forEach((n) => n.el.remove()); afterTurn = []; }
  setAgentState("idle");
}

// While a turn runs the composer stays open: what is sent then goes to the running turn (POST /api/chat/add), shows as
// a faded bubble, and moves into place when the model takes it in at its next step (turns.rs, agent.rs hear_notes).
// If the turn is already wrapping up it can't take more, and the message is sent as the next one when it ends.
let afterTurn = [];      // [{text, el}] to send once the turn ends
const PLACEHOLDER = $(".composer-input").placeholder;
function composerBusy(on) {
  $(".stop").hidden = !on;
  $(".composer-input").placeholder = on ? `Add to this -- ${aiName()} reads it at the next step (Enter to send)` : PLACEHOLDER;
}
function restoreToComposer(text) {
  const ta = $(".composer-input");
  ta.value = ta.value.trim() ? `${text}\n\n${ta.value}` : text;
}
function noteBubble(id, text) {
  let el = id && log.querySelector(`.msg.user[data-note="${CSS.escape(id)}"]`);
  // the stream can say "queued" before addNote's request has returned: take over the bubble it already drew
  if (!el && id) {
    el = [...log.querySelectorAll(".msg.user.queued:not([data-note])")].find((x) => x.dataset.pending === text);
    if (el) el.dataset.note = id;
  }
  if (!el) {
    el = addMsg("user", text);
    el.classList.add("queued");
    el.title = "Waiting for the next step";
    if (id) el.dataset.note = id;
  }
  return el;
}
async function addNote(text) {
  const el = noteBubble("", text);
  el.dataset.pending = text;
  try {
    const r = await post("/api/chat/add", { turn: following?.turn || "", text });
    if (r.queued) { el.dataset.note = r.id; return; }    // the stream's "note" events take it from here
    if (busy) { el.title = "Sent when this reply ends"; afterTurn.push({ text, el }); return; }
    el.remove();
    send(text);                                           // ended in the meantime
  } catch (e) {
    el.remove();
    restoreToComposer(text);
    toast(e.message);
  }
}

/** open(onEvent, signal) streams the turn's events. replay: rejoining a turn that was already running (its events so
 * far come first, then a "live" marker); pending: the approval ids still open (only those are shown again). */
async function followTurn(open, { text = "", files = [], replay = false, pending = new Set() } = {}) {
  const gen = ++followGen;
  controller?.abort();      // following another one (the chat was reloaded): stop listening to it
  busy = true;
  following = { turn: null };
  composerBusy(true);
  setAgentState("thinking");
  let bubble = null, said = "", failed = false, raf = 0, live = !replay;
  const tasks = turnTasks();
  app.code?.turnStart(replay);
  const thinking = thinkingStream();
  let voice = live && $(".speak").checked ? speechFeeder() : null;
  const drawReply = () => { raf = 0; if (bubble) { const stick = nearBottom(); bubble.innerHTML = md(said); if (stick) scrollDown(); } };
  controller = new AbortController();
  // the avatar reacts to what happens now, not to a replay
  const room = { ripple: (k) => { if (live) app.room.ripple(k); }, react: (k) => { if (live) app.room.react(k); } };
  try {
    await open((ev) => {
      if (gen !== followGen) return;      // left this turn
      switch (ev.type) {
        case "live":          // caught up with what the turn has done so far: from here on it's happening now
          following.turn = ev.turn;
          if (!live) { live = true; voice = $(".speak").checked ? speechFeeder() : null; scrollDown(); }
          break;
        case "rate":
          ctxMeter.speed(ev.tps, ev.final, ev.exact);
          tasks.rate(ev.tps);
          break;
        case "cmd_output":
          tasks.output(ev);
          break;
        case "phase":
          tasks.phase(ev);
          ctxMeter.live(ev.context_tokens);
          if (ev.phase === "writing") setAgentState("working", "Writing a tool call");
          else if (ev.phase === "reading" || ev.phase === "thinking") setAgentState("thinking");
          break;
        case "reasoning":
          thinking.add(ev.text);
          break;
        case "code":
          app.code?.event(ev);
          break;
        case "text":
          thinking.end();
          said += ev.text;
          voice?.feed(ev.text);
          if (!bubble) { bubble = addMsg("ai", ""); setAgentState("replying"); }
          if (!raf) raf = requestAnimationFrame(drawReply);
          break;
        case "thought": {
          if (!bubble) bubble = addMsg("ai", said);
          const t = document.createElement("div");
          t.className = "thought";
          t.textContent = ev.text;
          bubble.appendChild(t);
          scrollDown();
          break;
        }
        case "tool":
          if (ev.phase === "start") {
            thinking.end();
            if (raf) { cancelAnimationFrame(raf); drawReply(); }
            // end of this bubble: its tail is a complete speech line, don't carry it into the next bubble
            voice?.finish();
            bubble = null; said = "";
            tasks.toolStart(ev);
            setAgentState("working", `Working · ${toolLabel(ev.name, ev.summary).label}`);
            room.ripple("ripple");
          } else {
            const el = tasks.toolEnd(ev);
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
            setAgentState("thinking");
          }
          break;
        case "approval":
          if (!live && !pending.has(ev.id)) break;      // answered while the window was elsewhere
          tasks.waiting(ev);
          addApproval(ev);
          setAgentState("waiting");
          room.react("notice");
          break;
        case "approval_answered":
          tasks.answered(ev);
          break;
        case "approval_info":
          showApprovalInfo(ev);
          break;
        case "note":            // a message sent mid-turn (addNote): waiting, taken in by the model, or handed back
          if (ev.phase === "queued") noteBubble(ev.id, ev.text);
          else if (ev.phase === "taken") {
            thinking.end();
            if (raf) { cancelAnimationFrame(raf); drawReply(); }
            voice?.finish();
            bubble = null; said = "";                       // what it says next is a reply to this: a bubble of its own
            const el = log.querySelector(`.msg.user[data-note="${CSS.escape(ev.id)}"]`);
            if (el) { el.classList.remove("queued"); el.removeAttribute("title"); log.appendChild(el); scrollDown(); }
          } else if (ev.phase === "dropped") {              // stopped before the model saw it
            for (const id of ev.ids || []) log.querySelector(`.msg.user[data-note="${CSS.escape(id)}"]`)?.remove();
            if (live) { restoreToComposer(ev.text); toast("Stopped before that was read -- it's back in the box."); }
          }
          break;
        case "auto_approved":
          addAutoApproved(ev);
          break;
        case "done":
          thinking.end();
          if (raf) { cancelAnimationFrame(raf); drawReply(); }
          tasks.end(true);
          if (!bubble && ev.stats) bubble = [...log.querySelectorAll(".msg.ai")].pop();
          addStats(bubble, ev.stats);
          if (ev.stats?.checkpoint) showChanges(bubble, ev.stats.checkpoint);
          ctxMeter.live(ev.stats?.context_tokens, ev.stats?.context_limit);
          room.ripple("done");
          playTaskDoneCue();   // the turn finished: a soft chime, so you can hear it from elsewhere in the window
          room.react("done");
          voice?.finish();
          break;
        case "error":
          thinking.end();
          tasks.end(false);
          addError(ev.message, text, files);
          failed = true;
          room.react("error");
          break;
      }
    }, controller.signal);
  } catch (e) {
    if (gen !== followGen) return;
    tasks.end(false);
    if (e.name !== "AbortError") { addError(e.message || String(e), text, files); failed = true; room.react("error"); }
  } finally {
    if (gen === followGen) finishFollow(failed);
  }
}

function finishFollow(failed) {
  following = null;
  controller = null;
  busy = false;
  composerBusy(false);
  setAgentState(failed ? "error" : "idle");
  if (failed) setTimeout(() => { if (!busy) setAgentState("idle"); }, 6000);
  refresh().catch(() => {});
  ctxMeter.refresh();     // what the next message starts with (this turn's tool results aren't carried over)
  refreshSessions();
  mindPoll.nodesNow();
  if (afterTurn.length) {     // sent while the turn was wrapping up: it's the next message now
    const next = afterTurn;
    afterTurn = [];
    for (const n of next) { n.el.classList.remove("queued"); n.el.removeAttribute("title"); log.appendChild(n.el); }
    send(next.map((n) => n.text).join("\n\n"), [], { retry: true });
  }
}

async function loadHistory() {
  ctxMeter.refresh();
  const { history } = await get("/api/history");
  log.innerHTML = "";
  if (!history.length) {
    log.innerHTML = `<div class="empty">Say hi to ${esc(aiName())}. ${esc(aiName())} works in the folder you choose in the top bar, and asks before changing anything.</div>`;
    return;
  }
  for (const m of history.slice(-60)) {
    // a message with attachments is stored with the files' text inside it: show what was typed, and the files as chips
    const at = m.t ?? null;
    if (m.role === "user") addMsg("user", m.attachments ? m.content.split("\n\n[Attached: ")[0] : m.content, null, m.attachments, at);
    else if (m.role === "assistant") {
      if (m.reasoning) {
        const d = document.createElement("details");
        d.className = "thinking";
        d.open = String(m.reasoning).length < 400;      // short thinking stays in view; long thinking folds (click to open)
        d.innerHTML = `<summary>💭 Thought (${String(m.reasoning).trim().split(/\s+/).length} words)</summary><div class="think-text"></div>`;
        d.querySelector(".think-text").textContent = m.reasoning;
        log.appendChild(d);
      }
      const el = addMsg("ai", m.content || (m.interrupted ? "(nothing written yet)" : ""), m.thought, null, at);
      const used = (m.tools || []).length;
      if (used || m.took) addStats(el, { tools: used, seconds: m.took });
      if (m.interrupted && el) interruptedNote(el, m.tools || []);
      if (m.checkpoint && el) showChanges(el, m.checkpoint);
    }
  }
  // a turn still running in this conversation (the window switched away and back, or reloaded): rejoin it
  let pending = [];
  try { pending = (await get("/api/approvals")).pending; } catch { /* none */ }
  for (const req of pending) { addApproval(req); }   // asked outside a turn (a save from the code panel)
  await rejoinTurn(history, new Set(pending.map((r) => r.id)));
}

async function rejoinTurn(history, pending) {
  let turn = null;
  try { turn = (await get("/api/turns")).turns.find((t) => t.here); } catch { return; }
  // one that has just ended counts only if its reply isn't in the history yet
  if (!turn || (turn.done && history.at(-1)?.role !== "user")) return;
  log.querySelector(".empty")?.remove();
  const text = history.at(-1)?.role === "user" ? history.at(-1).content : "";
  followTurn((onEvent, signal) => stream(`/api/turns/${encodeURIComponent(turn.id)}/stream`, undefined, onEvent, signal),
    { text, replay: true, pending });
}

// ---------------------------------------------------------------- turns elsewhere
// Turns in other conversations and of other characters run on while the window is away. Every few seconds: keep the
// sidebar's dots current, and say when one finishes or starts waiting for an approval.
function watchTurns() {
  let seen = new Map(), first = true;
  const tick = async () => {
    let turns;
    try { turns = (await get("/api/turns")).turns; } catch { return; }
    let changed = seen.size !== turns.length;
    for (const t of turns) {
      const before = seen.get(t.id);
      const where = `${t.name || "Your AI"} in "${t.title || "a conversation"}"`;
      if (!first && !t.here) {
        if (t.done && before && !before.done) toast(t.failed ? `${where} stopped with an error.` : `${where} has finished.`, 7000);
        if (!t.done && t.waiting && !before?.waiting) toast(`${where} is waiting for your OK.`, 9000);
      }
      if (!before || before.done !== t.done || before.waiting !== t.waiting) changed = true;
    }
    seen = new Map(turns.map((t) => [t.id, t]));
    first = false;
    if (changed) refreshSessions();
  };
  tick();
  setInterval(tick, 3000);
}

// ---------------------------------------------------------------- layout: focus + drag bars
// What the window shows: "split" (chat, avatar and the panel side by side), "chat" (chat and avatar) or "map" (the
// panel alone: the mind map or the code).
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
// The character's room, switched on or off with the top bar's Character button and remembered (settings ui.room_open).
let roomOpen = true;
function setRoomOpen(open, save = true) {
  roomOpen = open;
  $(".layout").classList.toggle("no-room", !open);
  const b = $(".room-toggle");
  b.setAttribute("aria-pressed", String(open));
  b.title = open ? "Hide the character view" : "Show the character view";
  $('.view-seg [data-view="split"]').title = open ? "Chat, avatar and the mind map or code side by side"
    : "Chat and the mind map or code side by side";
  $('.view-seg [data-view="chat"]').title = open ? "Chat and avatar only" : "Chat only";
  app.room?.setActive(open);
  app.map?.resize();
  if (open && app.room && app.state) loadAvatar(app.state.settings);
  if (save) post("/api/settings", { ui: { room_open: open } }).catch((e) => toast(`Couldn't save that: ${e.message || e}`));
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
  const lay = () => $(".layout").getBoundingClientRect();
  bar($(".drag-a"), "x", (ev) => {
    const l = lay(), left = $(".side").getBoundingClientRect().left;
    root.setProperty("--chat-w", `${Math.min(60, Math.max(18, (ev.clientX - left) / l.width * 100))}%`);
  });
  bar($(".drag-h"), "x", (ev) => {
    const l = lay(), left = $(".room").getBoundingClientRect().left;
    root.setProperty("--room-w", `${Math.min(55, Math.max(12, (ev.clientX - left) / l.width * 100))}%`);
  });
}

// The panel: the mind map or the live code. The Code button shows a dot when something changes there while it's hidden.
let panel = "mind";
function setPanel(p, save = true) {
  panel = p;
  $(".mind").hidden = p !== "mind";
  $(".code-view").hidden = p !== "code";
  $(".browser-view").hidden = p !== "browser";
  $(".notes-view").hidden = p !== "notes";
  $(".sys-view").hidden = p !== "system";
  if (p === "system") app.sys?.show(); else app.sys?.hide();
  if (p === "browser") browserEnsure(); else browserHidePane();
  document.querySelectorAll(".work-seg button").forEach((b) => {
    b.classList.toggle("on", b.dataset.panel === p);
    if (b.dataset.panel === p) b.classList.remove("dot");
  });
  if (p === "mind") app.map?.resize();
  if (save) post("/api/settings", { ui: { panel: p } }).catch(() => {});
}

// ---------------------------------------------------------------- the Browser tab (native child webviews, src/browser.rs)
// One pane per conversation, with any number of tabs inside it. Every tab is a native webview stacked in the
// hole; the active one is visible. The app's job: tell the native side where the hole is (physical pixels),
// open/select/close tabs, and keep the url bar and tab strip in sync. When the tab is hidden the pane is
// hidden with it, so it never steals clicks.
let browserState = { open: false, tabs: [], active: 0 };
let browserBusy = false;

function browserConvId() {
  // the server owns the answer; fall back to the last one we opened so a failed refresh can't strand the pane
  return app.state?.active_conversation || browserLastConv || "";
}
let browserLastConv = "";

/** Physical pixels of an element, relative to the window's client area (what the native pane wants).
 *  The native pane is a separate OS window: it ignores CSS overflow, so the rect is clipped here to every
 *  scrolling/hidden ancestor and to the window itself -- otherwise a squeezed or scrolled panel leaves the
 *  page spilling over the chat and the controls around it. */
function physicalRect(el) {
  const dpr = window.devicePixelRatio || 1;
  const r = el.getBoundingClientRect();
  let l = r.left, t = r.top, rt = r.right, b = r.bottom;
  for (let p = el.parentElement; p && p !== document.documentElement; p = p.parentElement) {
    const o = getComputedStyle(p);
    if (o.overflowX !== "visible" || o.overflowY !== "visible") {
      const c = p.getBoundingClientRect();
      l = Math.max(l, c.left); t = Math.max(t, c.top); rt = Math.min(rt, c.right); b = Math.min(b, c.bottom);
    }
  }
  l = Math.max(l, 0); t = Math.max(t, 0);
  rt = Math.min(rt, window.innerWidth); b = Math.min(b, window.innerHeight);
  const w = Math.max(0, rt - l), h = Math.max(0, b - t);
  return { x: Math.round(l * dpr), y: Math.round(t * dpr), w: Math.round(w * dpr), h: Math.round(h * dpr) };
}

/** Render the tab strip: one chip per tab, the active one highlighted, click to switch, x to close. */
function browserRenderTabs() {
  const strip = $(".browser-tabs");
  if (!strip) return;
  const sig = JSON.stringify([browserState.tabs, browserState.active, browserState.open]);
  if (sig === strip.dataset.sig) return;        // unchanged: keep the strip's scroll and hover state
  strip.dataset.sig = sig;
  strip.innerHTML = "";
  const tabs = browserState.tabs || [];
  for (const [i, t] of tabs.entries()) {
    const chip = document.createElement("div");
    chip.className = "browser-tab" + (i === browserState.active ? " on" : "");
    chip.title = t.url || t.title || "tab";
    const label = document.createElement("span");
    label.textContent = t.title || (t.url || "new tab").replace(/^https?:\/\//, "").split("/")[0] || "tab";
    chip.appendChild(label);
    const x = document.createElement("button");
    x.className = "browser-tab-x";
    x.title = "Close tab";
    x.textContent = "✕";
    x.addEventListener("click", (e) => { e.stopPropagation(); browserCloseTab(t.id); });
    chip.appendChild(x);
    chip.addEventListener("click", () => browserSelectTab(t.id));
    strip.appendChild(chip);
  }
  $(".browser-close").hidden = !browserState.open;
}

/** Pull the pane's state from the server and re-render everything. */
async function browserRefreshState() {
  const conv = browserConvId();
  if (!conv) return;
  try {
    const st = await get("/api/browser/state?conversation=" + encodeURIComponent(conv));
    if (st && st.open !== undefined) {
      browserState = st;
      browserRenderTabs();
      // the url bar follows the page (links, redirects) unless the user is typing in it
      const urlEl = $(".browser-url");
      if (urlEl && document.activeElement !== urlEl && st.open) urlEl.value = st.url || "";
    }
  } catch { /* the server may be mid-restart; the next sync fixes it */ }
}

// Bounds reports carry an increasing number: each request runs on its own server thread, so they can
// arrive out of order, and the native side ignores any older than the newest it has seen.
let browserSeq = Date.now() * 1000;
let browserLastSent = "";
let browserLastSentAt = 0;
let browserSyncRunning = false;
let browserSyncAgain = false;

/** Tell the native pane where to sit (or to hide). Latest wins: a request made while one is in flight is
 *  remembered and sent right after, so the final resize is never dropped. */
async function browserSync(force) {
  if (browserSyncRunning) { browserSyncAgain = true; return; }
  browserSyncRunning = true;
  try {
    do {
      browserSyncAgain = false;
      const conv = browserConvId();
      const hole = $(".browser-hole");
      const show = !!conv && panel === "browser" && hole && !$(".browser-view").hidden;
      const r = show ? physicalRect(hole) : { x: 0, y: 0, w: 0, h: 0 };
      const visible = show && r.w > 0 && r.h > 0;
      const key = `${conv}|${visible}|${r.x},${r.y},${r.w},${r.h}`;
      // unchanged: stay quiet, except a heartbeat every few seconds in case the native side lost it
      if (!force && key === browserLastSent && Date.now() - browserLastSentAt < 3000) continue;
      browserLastSent = key; browserLastSentAt = Date.now();
      try { await post("/api/browser/bounds", { conversation: conv, ...r, visible, seq: ++browserSeq }); }
      catch { browserLastSent = ""; browserLastSentAt = Date.now() - 2500; /* server mid-restart: retry in ~0.5s, not every tick */ }
    } while (browserSyncAgain);
  } finally { browserSyncRunning = false; }
}

async function browserHidePane() {
  browserLastSent = "";
  await browserSync(true);
}
// the pane's own clicks land on it directly, but the window regains focus through this page -- a click
// anywhere in the hole region counts as user input (the one-driver rule for browser_page)
let browserTouchAt = 0;
function browserTouch() {
  const now = Date.now();
  if (now - browserTouchAt < 400) return;
  browserTouchAt = now;
  post("/api/browser/touch", { conversation: browserConvId() }).catch(() => {});
}

/** Open the pane (if needed) with this url, in the current tab or a new one. */
async function browserOpen(url, inNewTab) {
  const conv = browserConvId();
  if (conv) browserLastConv = conv;
  if (!conv || browserBusy) return;
  browserBusy = true;
  try {
    const r = physicalRect($(".browser-hole"));
    if (browserState.open && inNewTab) {
      browserState = await post("/api/browser/newtab", { conversation: conv, url: url || "about:blank" });
    } else if (browserState.open) {
      browserState = await post("/api/browser/navigate", { conversation: conv, url: url || "about:blank" });
    } else {
      browserState = await post("/api/browser/open", { conversation: conv, url: url || "about:blank", x: r.x, y: r.y, w: r.w, h: r.h });
    }
    // if the user already switched away while the pane was opening, hide it again
    if (panel !== "browser") { await browserHidePane(); return; }
    browserRenderTabs();
    const urlEl = $(".browser-url");
    urlEl.value = browserState.url || url || "";
    if (!browserState.open) toast(browserState.detail || "The page would not open.");
  } catch (e) { toast(e.message); }
  finally { browserBusy = false; }
}

/** The url bar's → button: navigate the active tab (or open the pane on this url the first time). */
async function browserGo() {
  const conv = browserConvId();
  const url = browserNormalise($(".browser-url").value);
  if (!conv || !url) return;
  browserBusy = true;
  try {
    browserState = browserState.open
      ? await post("/api/browser/navigate", { conversation: conv, url })
      : await browserOpen(url, false);
    $(".browser-url").value = browserState.url || url;
    browserRenderTabs();
  } catch (e) { toast(e.message); }
  finally { browserBusy = false; }
}

/** Back (-1), forward (1) or reload (0) in the active tab. */
async function browserHistory(delta) {
  const conv = browserConvId();
  if (!conv || !browserState.open) return;
  try {
    browserState = await post("/api/browser/history", { conversation: conv, delta });
    browserRenderTabs();
  } catch (e) { toast(e.message); }
}
const browserReload = () => browserHistory(0);

/** What was typed in the url bar, made into an address: "localhost:3000" and "example.com" need a scheme. */
function browserNormalise(text) {
  const t = text.trim();
  if (!t || /^[a-z][a-z0-9+.-]*:\/\//i.test(t) || /^(about|file|data):/i.test(t) || /^[a-z]:[\\/]/i.test(t)) return t;
  if (/^(localhost|127\.0\.0\.1|\[::1\])(:\d+)?(\/|$)/i.test(t)) return "http://" + t;
  if (/^[^\s/]+\.[a-z]{2,}(:\d+)?(\/|$)/i.test(t)) return "https://" + t;
  return t;
}

async function browserNewTab() {
  const conv = browserConvId();
  if (!conv) return;
  browserBusy = true;
  try {
    browserState = await post("/api/browser/newtab", { conversation: conv, url: "about:blank" });
    browserRenderTabs();
    await browserSync();
    $(".browser-url").focus();
  } catch (e) { toast(e.message); }
  finally { browserBusy = false; }
}

async function browserSelectTab(tab) {
  const conv = browserConvId();
  if (!conv) return;
  try {
    browserState = await post("/api/browser/selecttab", { conversation: conv, tab });
    browserRenderTabs();
    await browserSync();
    const urlEl = $(".browser-url");
    urlEl.value = browserState.url || "";
  } catch (e) { toast(e.message); }
}

async function browserCloseTab(tab) {
  const conv = browserConvId();
  if (!conv) return;
  try {
    browserState = await post("/api/browser/closetab", { conversation: conv, tab });
    browserRenderTabs();
    if (!browserState.open) { $(".browser-url").value = ""; await browserHidePane(); }
    else await browserSync();
  } catch (e) { toast(e.message); }
}

async function browserClose() {
  const conv = browserConvId();
  if (!conv) return;
  try { await post("/api/browser/close", { conversation: conv }); } catch {}
  browserState = { open: false, tabs: [], active: 0 };
  browserRenderTabs();
  $(".browser-url").value = "";
}

function initBrowserTab() {
  $(".browser-go").addEventListener("click", browserGo);
  $(".browser-url").addEventListener("keydown", (e) => { if (e.key === "Enter") { e.preventDefault(); browserGo(); } });
  $(".browser-reload").addEventListener("click", browserReload);
  $(".browser-back").addEventListener("click", () => browserHistory(-1));
  $(".browser-fwd").addEventListener("click", () => browserHistory(1));
  $(".browser-newtab").addEventListener("click", browserNewTab);
  $(".browser-close").addEventListener("click", browserClose);
  // your clicks and typing in the pane are seen too: the native pane gets them directly, but the window
  // regains focus through this page -- a click anywhere in the pane region counts as user input
  $(".browser-hole").addEventListener("mousedown", browserTouch);
  $(".browser-hole").addEventListener("keydown", browserTouch);
  // the pane follows the hole: window resizes and panel drags. requestAnimationFrame so a burst of
  // resizes collapses into one sync instead of piling up POSTs
  let syncPending = false;
  const syncSoon = () => {
    if (syncPending || panel !== "browser") return;
    syncPending = true;
    requestAnimationFrame(() => { syncPending = false; browserSync(); });
  };
  window.addEventListener("resize", syncSoon);
  const hole = $(".browser-hole");
  if (hole && "ResizeObserver" in window) new ResizeObserver(syncSoon).observe(hole);
  // panel drags and layout reflow move the hole without resizing it: poll the (cheap, local) geometry; the
  // POST only goes out when it changed. The page's url/title are read less often.
  setInterval(() => { if (panel === "browser") browserSync(); }, 120);
  setInterval(() => { if (panel === "browser" && !browserBusy) browserRefreshState(); }, 1500);
  // leaving the window (minimised, another app in front) takes the pane down with it; coming back restores it
  document.addEventListener("visibilitychange", () => browserSync(true));
  window.addEventListener("focus", () => { if (panel === "browser") browserSync(true); });
  // switching conversations shows that conversation's own pane (or hides it if it has none)
  const origRefresh = refresh;
  refresh = async function () {
    const before = browserConvId();
    const st = await origRefresh();
    if (panel === "browser") {
      if (browserConvId() !== before) { browserState = { open: false, tabs: [], active: 0 }; browserRenderTabs(); browserEnsure(); }
      else browserSync();
    }
    return st;
  };
}
// opening the tab opens the pane on its last url (or about:blank the first time); at module level because
// setPanel (called on every startup) refers to it before initBrowserTab() has run
async function browserEnsure() {
  await browserRefreshState();
  await browserSync(true);
  if (browserState.open || !browserConvId()) return;
  await browserOpen("");
}

async function pickWorkspace() {
  let path = "";
  // the folder belongs to this conversation: start from what it saved, not the character's
  const start = activeWorkspace() || app.state?.settings.workspace || "";
  try { path = (await post("/api/pick-folder", { title: `Folder for ${aiName()} to work in`, start })).path; }
  catch { path = prompt(`Folder for ${aiName()} to work in:`, start) || ""; }
  if (!path) return;
  try { await post("/api/workspace", { path }); await refresh(); await refreshSessions(); toast("Workspace set for this conversation."); }
  catch (e) { toast(e.message); }
}

export async function afterSettingsChange() {
  const st = await refresh();
  applyLook(st.settings);
  await loadAvatar(st.settings);
  mindPoll.nodesNow();
}

async function start() {
  if (!(await canTalk())) {
    document.body.innerHTML = `<p class="empty" style="margin-top:20vh">Open Lumilite from its own window -- this page only works there.</p>`;
    return;
  }
  dragBars();
  loadDurations();
  const st = await refresh();
  setRoomOpen(st.settings.ui?.room_open !== false, false);     // before applyLook: a hidden room never starts drawing
  initSessions({
    open: st.settings.ui?.sessions_open !== false,
    // another conversation: its messages, and the folder it worked in (the top bar), and the map's thoughts
    // a reply still coming in the conversation left carries on in the background
    onSwitch: async () => { leaveTurn(); await refresh(); await loadHistory(); mindPoll.nodesNow(); },
    onResize: () => setTimeout(() => app.map?.resize(), 240),
  });
  applyLook(st.settings);
  syncLumiLink(st);
  loadAvatar(st.settings);
  app.code = createCodeView($(".code-view"), {
    onActivity: (f) => {
      $(".work-note").textContent = `${f.path} · ${f.state}`;
      if (panel !== "code") $('.work-seg [data-panel="code"]').classList.add("dot");
    },
  });
  app.sys = createSystemView($(".sys-view"));
  initBrowserTab();
  setPanel(["code", "notes", "system"].includes(st.settings.ui?.panel) ? st.settings.ui.panel : "mind", false);
  document.querySelectorAll(".work-seg button").forEach((b) => b.addEventListener("click", () => setPanel(b.dataset.panel)));
  await loadHistory();
  const attachments = createAttachments({ button: $(".attach-btn"), input: $(".attach-input"), tray: $(".attach-tray"),
    dropTarget: $(".chat"), pasteTarget: $(".composer-input") });
  // Notes tab: a scratchpad saved with the active character; never cleared or sent automatically.
  const notesText = $(".notes-text");
  if (localStorage.getItem("notes") && !app.state.settings.notes) {   // one-time move of notes saved before they were per character
    post("/api/settings", { notes: localStorage.getItem("notes") }).catch(() => {});
    app.state.settings.notes = localStorage.getItem("notes");
  }
  localStorage.removeItem("notes");
  showNotes();
  notesText.addEventListener("input", () => {
    notesDirty = true;
    clearTimeout(notesTimer);
    notesTimer = setTimeout(() => post("/api/settings", { notes: notesText.value }).then(() => { notesDirty = false; }).catch(() => {}), 600);
  });
  $(".composer").addEventListener("submit", (e) => {
    e.preventDefault();
    const ta = $(".composer-input");
    if (busy) {                                                // goes to the running turn (addNote)
      if (attachments.count) { toast("Files can go with your next message, once this reply is done."); return; }
      if (!ta.value.trim()) return;
      const text = ta.value.trim();
      ta.value = "";
      addNote(text);
      return;
    }
    if (attachments.busy) { toast("Still adding your file -- one moment."); return; }
    const text = ta.value;
    if (!text.trim() && !attachments.count) return;
    ta.value = "";
    if (audioCtx?.state === "suspended") audioCtx.resume();
    send(text, attachments.take());
  });
  $(".composer-input").addEventListener("keydown", (e) => {
    if (e.key === "Enter" && !e.shiftKey) { e.preventDefault(); $(".composer").requestSubmit(); }
  });
  $(".stop").addEventListener("click", () => post("/api/chat/stop", { turn: following?.turn || "" }).catch(() => {}));
  $(".ws").addEventListener("click", pickWorkspace);
    $(".ws").title += " The folder belongs to this conversation.";
  $(".settings-btn").addEventListener("click", () => openSettings());
  initCharacterMenu({ state: () => app.state, openSettings: (t) => openSettings(t) });
  watchTurns();
  $(".update-pill").addEventListener("click", () => openSettings("about"));
  // a newer build waiting? the top bar says so (checked a little after start, then every few hours)
  const checkUpdate = () => get("/api/update").then((u) => { $(".update-pill").hidden = !u.available; }).catch(() => {});
  setTimeout(checkUpdate, 8000);
  setInterval(checkUpdate, 4 * 3600 * 1000);
  $(".git-pill").addEventListener("click", () => openGit({
    workspace: app.state?.workspace?.path || app.state?.settings?.workspace || "",
    ask: (text) => { const ta = $(".composer-input"); ta.value = text; $(".composer").requestSubmit(); },
    onChange: () => refresh().catch(() => {}),
    openSettings: () => openSettings("git"),
  }));
  $(".brain-pill").addEventListener("click", () => openSettings("brain"));
  document.querySelectorAll(".view-seg button").forEach((b) => b.addEventListener("click", () => setView(b.dataset.view)));
  $(".room-toggle").addEventListener("click", () => {
    // the Panel view has no room in it: there the button brings it into sight rather than switching it unseen
    if (view === "map") { setView("split"); setRoomOpen(true); }
    else setRoomOpen(!roomOpen);
  });
  $(".speak").addEventListener("change", (e) => { ensureAudio(); post("/api/settings", { voice: { autoplay: e.target.checked } }).catch(() => {}); });
  $(".think").addEventListener("change", (e) => {
    const before = app.state?.think?.level || "off";
    post("/api/settings", { provider: { reasoning: e.target.value } })
      .then(() => refresh())
      .catch((err) => { e.target.value = before; toast(`Couldn't change thinking: ${err.message || err}`); });
  });
  // Voice volume + mute: live on the gain node, remembered in localStorage.
  const vol = $(".voice-volume"), mute = $(".voice-mute");
  vol.value = String(voiceVolume);
  const paintMute = () => { mute.textContent = voiceMuted ? "\u{1F507}" : "\u{1F50A}"; mute.setAttribute("aria-pressed", String(voiceMuted)); mute.title = voiceMuted ? "Unmute the voice" : "Mute the voice"; };
  paintMute();
  vol.addEventListener("input", () => { setVoiceVolume(parseFloat(vol.value)); if (voiceMuted && parseFloat(vol.value) > 0) setVoiceVolume(voiceVolume, false); paintMute(); });
  mute.addEventListener("click", () => { setVoiceVolume(voiceVolume, !voiceMuted); paintMute(); });
  $(".voice-skip").addEventListener("click", skipSpeechMessage);
  voiceControls();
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

window.__appLoaded = true;
// Any uncaught error or rejected promise shows up in the chat log, not just the console.
{
  const seen = new Set();
  const report = (msg) => {
    msg = String(msg || "Unknown error");
    if (seen.has(msg)) return;
    seen.add(msg);
    setTimeout(() => seen.delete(msg), 5000);
    try { addMsg("error", `App error: ${msg}`); scrollDown(); } catch { /* the log itself is broken */ }
  };
  window.addEventListener("error", (e) => report(e.message ? `${e.message}${e.filename ? ` (${e.filename.split("/").pop()}:${e.lineno})` : ""}` : e.error));
  window.addEventListener("unhandledrejection", (e) => report(e.reason?.message || e.reason));
}
