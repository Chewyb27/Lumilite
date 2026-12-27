// Settings: everything setup did, plus the rest. Changes save as you go (forms with fields save on Close / tab switch).

import { get, post, esc, toast } from "./api.js";
import { afterSettingsChange, ui, app } from "./app.js";
import * as f from "./forms.js";
import { openSetup } from "./setup.js";
import { charactersForm } from "./characters.js";
import { localConfigForm } from "./local_config.js";
import { connectionsForm } from "./connections.js";

const TABS = [
  ["brain", "Brain and keys", async (el, st) => {
    const a = document.createElement("div"), b = document.createElement("div"), c = document.createElement("div");
    el.append(a, b, c);
    const forms = [f.keysForm(a, st), f.engineForm(b, st), f.otherKeysForm(c, st)];
    return { save: async () => { for (const x of forms) await x.save?.(); } };
  }],
  ["local", "This PC", (el, st) => localConfigForm(el, st)],
  ["characters", "Characters", charactersForm],
  ["approvals", "Approvals", f.approvalsForm],
  ["connections", "Connections", connectionsForm],
  // only on a PC with the link switched on (src/lumi_link)
  ["lumi", "Link and sharing", async (el, st) => (await import("./lumi_link.js")).lumiLinkForm(el, st)],
  ["work", "Work rules", f.workForm],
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
      <h3>Lumilite ${st.edition === "lumi" ? "for Lumi " : ""}${esc(st.version)}${+st.build ? ` · build ${esc(st.build)}` : " · built on this PC"}</h3>
      <div class="update-box local">
        <div class="row"><b>Updates</b><div class="spacer"></div><button class="primary u-check">Check for updates</button></div>
        <div class="u-status hint">Each push to main is built and published; this checks for a newer build.</div>
        <div class="u-notes" hidden></div>
        <div class="meter u-meter" hidden><i style="width:0%"></i></div>
        <div class="row u-actions" hidden><button class="primary u-install">Download and install</button><span class="hint">Lumilite closes, updates in place (your data stays) and opens again.</span></div>
      </div>
      <p class="lead">A small coding agent with a personality of its own. MIT licensed; every dependency is permissive,
        and where each part comes from is listed in THIRD_PARTY.md.</p>
      <p class="hint">Your data lives in <code>${esc(st.storage?.data || "")}</code> and voice in <code>${esc(st.storage?.components || "")}</code> (Settings → Storage changes them). Keys live in Windows Credential Manager.</p>
      <p class="hint">A native app: one small Rust process, with the system's WebView2 drawing the window.</p>
      <div class="row"><button class="again">Run setup again</button><button class="danger clear">Clear the conversation</button><button class="danger uninstall">Uninstall Lumilite…</button></div>
      <p class="hint">Also in Windows Settings → Apps and in the Start menu. Uninstalling asks before deleting your companion's data and voice files.</p>`;
    el.querySelector(".again").addEventListener("click", () => { close(); openSetup(); });
    const q = (c) => el.querySelector(c);
    const showUpdate = (u) => {
      const notes = q(".u-notes");
      if (u.error) { q(".u-status").textContent = u.error; return; }
      const l = u.latest;
      if (u.available) {
        q(".u-status").innerHTML = `<b class="ok-text">Build ${esc(l.build)} is available</b> (you have ${u.current.build ? `build ${esc(u.current.build)}` : "a build made on this PC"}) · ${l.size ? `${(l.size / 1048576).toFixed(1)} MB` : ""}`;
        notes.hidden = false;
        notes.textContent = u.notes || "";
        q(".u-actions").hidden = false;
      } else {
        q(".u-status").textContent = `You're up to date (build ${l?.build ?? u.current.build}).`;
        notes.hidden = true;
        q(".u-actions").hidden = true;
      }
    };
    q(".u-check").addEventListener("click", async () => {
      q(".u-status").textContent = "Checking…";
      try { showUpdate(await get("/api/update?force=true")); } catch (e) { q(".u-status").textContent = e.message; }
    });
    q(".u-install").addEventListener("click", async () => {
      if (!confirm("Download the new build and install it? Lumilite closes while it updates and opens again afterwards.")) return;
      q(".u-install").disabled = true;
      try { await post("/api/update/install"); } catch (e) { toast(e.message, 9000); q(".u-install").disabled = false; return; }
      const meter = q(".u-meter");
      meter.hidden = false;
      const tick = setInterval(async () => {
        let p;
        try { p = await get("/api/update/progress"); } catch {
          clearInterval(tick);
          q(".u-status").textContent = "Installing… Lumilite will open again in a moment.";
          // a server that restarts in place (the Pi): open the new build here once it answers
          const back = setInterval(async () => { try { await get("/api/state"); clearInterval(back); location.reload(); } catch { /* still restarting */ } }, 2000);
          setTimeout(() => clearInterval(back), 180000);
          return;
        }
        if (p.state === "downloading") { meter.querySelector("i").style.width = `${p.total ? Math.round(p.done / p.total * 100) : 30}%`; q(".u-status").textContent = `Downloading… ${(p.done / 1048576).toFixed(1)} MB`; }
        else if (p.state === "installing") { meter.querySelector("i").style.width = "100%"; q(".u-status").textContent = "Installing… Lumilite will open again in a moment."; }
        else if (p.state === "failed") { clearInterval(tick); meter.hidden = true; q(".u-status").textContent = p.error; q(".u-install").disabled = false; }
      }, 700);
    });
    get("/api/update").then(showUpdate).catch(() => {});
    el.querySelector(".uninstall").addEventListener("click", async () => {
      if (!confirm("Uninstall Lumilite? It closes now and the uninstaller opens; it will ask whether to keep your companion's data.")) return;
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

// The tabs, grouped in the side list. Tab ids never change (openSettings("local") and others open them by id).
const GROUPS = [
  ["Companions", ["characters", "personality", "memory", "avatar", "voice"]],
  ["Models", ["brain", "local"]],
  ["Work", ["work", "approvals", "git", "connections"]],
  ["Lumi", ["lumi"]],     // shown only with the link switched on (src/lumi_link)
  ["App", ["look", "discord", "storage", "about"]],
];

function navHtml() {
  const shown = (id) => id !== "lumi" || app.state?.lumi_link;
  const label = (id) => TABS.find((t) => t[0] === id)?.[1] || id;
  return GROUPS.map(([group, ids]) => {
    const tabs = ids.filter(shown);
    if (!tabs.length) return "";
    return `<div class="tab-group" role="group" aria-label="${group}"><div class="tab-group-label">${group}</div>${tabs.map((id) => `<button data-id="${id}">${label(id)}</button>`).join("")}</div>`;
  }).join("");
}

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
      <div class="body"><nav class="tabs">${navHtml()}</nav>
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
