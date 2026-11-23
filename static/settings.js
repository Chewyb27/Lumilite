// Settings: everything setup did, plus the rest. Changes save as you go (forms with fields save on Close / tab switch).

import { get, post, esc, toast } from "./api.js";
import { afterSettingsChange, ui } from "./app.js";
import * as f from "./forms.js";
import { openSetup } from "./setup.js";

const TABS = [
  ["brain", "Brain & engine", async (el, st) => {
    const a = document.createElement("div"), b = document.createElement("div"), c = document.createElement("div");
    el.append(a, b, c);
    const forms = [f.keysForm(a, st), f.engineForm(b, st), f.otherKeysForm(c, st)];
    return { save: async () => { for (const x of forms) await x.save?.(); } };
  }],
  ["approvals", "Approvals", f.approvalsForm],
  ["git", "Git", f.gitForm],
  ["look", "Look", f.lookForm],
  ["avatar", "Avatar", f.avatarForm],
  ["voice", "Voice", f.voiceForm],
  ["personality", "Personality", async (el, st) => {
    const a = document.createElement("div"), b = document.createElement("div");
    el.append(a, b);
    const form = f.personalityForm(a, st);
    await f.personalitySheetForm(b);
    return form;
  }],
  ["memory", "Memory & knowledge", f.memoryForm],
  ["discord", "Discord", f.discordForm],
  ["storage", "Storage", (el, st) => f.storageForm(el, st)],
  ["about", "About", (el, st) => {
    el.innerHTML = `
      <h3>Lumi-Nite ${esc(st.version)}</h3>
      <p class="lead">A small coding agent with a personality of its own. MIT licensed; every dependency is permissive,
        and where each part comes from is listed in THIRD_PARTY.md.</p>
      <p class="hint">Your data lives in <code>${esc(st.storage?.data || "")}</code> and voice in <code>${esc(st.storage?.components || "")}</code> (Settings → Storage changes them). Keys live in Windows Credential Manager.</p>
      <p class="hint">A native app: one small Rust process, with the system's WebView2 drawing the window.</p>
      <div class="row"><button class="again">Run setup again</button><button class="danger clear">Clear the conversation</button><button class="danger uninstall">Uninstall Lumi-Nite…</button></div>
      <p class="hint">Also in Windows Settings → Apps and in the Start menu. Uninstalling asks before deleting your companion's data and voice files.</p>`;
    el.querySelector(".again").addEventListener("click", () => { close(); openSetup(); });
    el.querySelector(".uninstall").addEventListener("click", async () => {
      if (!confirm("Uninstall Lumi-Nite? It closes now and the uninstaller opens; it will ask whether to keep your companion's data.")) return;
      try { await post("/api/uninstall"); } catch (e) { toast(e.message, 9000); }
    });
    el.querySelector(".clear").addEventListener("click", async () => {
      if (!confirm("Clear the conversation? Memories, journal and personality stay.")) return;
      await post("/api/history/clear");
      ui.loadHistory();
      toast("Conversation cleared.");
    });
    return {};
  }],
];

let current = null, form = null;
const modal = () => document.querySelector(".modal.settings");

async function leaveTab() {
  try { await form?.save?.(); } catch (e) { toast(e.message); throw e; }
}

async function show(id) {
  const st = await get("/api/state");
  current = id;
  const m = modal();
  m.querySelectorAll(".tabs button").forEach((b) => b.classList.toggle("on", b.dataset.id === id));
  const pane = m.querySelector(".pane");
  pane.innerHTML = "";
  const tab = TABS.find((t) => t[0] === id) || TABS[0];
  form = (await tab[2](pane, st)) || {};
}

function close() {
  const m = modal();
  m.hidden = true;
  m.innerHTML = "";
  form = null;
  afterSettingsChange();
}

export async function openSettings(tab = "brain") {
  const m = modal();
  m.hidden = false;
  m.innerHTML = `
    <div class="sheet">
      <header><h2>Settings</h2><div class="spacer"></div><button class="icon x" title="Close (Esc)">✕</button></header>
      <div class="body"><nav class="tabs">${TABS.map(([id, t]) => `<button data-id="${id}">${t}</button>`).join("")}</nav>
        <div class="pane"></div></div>
    </div>`;
  m.querySelectorAll(".tabs button").forEach((b) => b.addEventListener("click", async () => {
    try { await leaveTab(); } catch { return; }
    show(b.dataset.id);
  }));
  m.querySelector(".x").addEventListener("click", async () => { try { await leaveTab(); } catch { return; } close(); });
  m.addEventListener("keydown", async (e) => { if (e.key === "Escape") { try { await leaveTab(); } catch { return; } close(); } });
  await show(tab);
}
