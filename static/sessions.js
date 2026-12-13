// Conversations ("sessions"), in a collapsible sidebar on the left (as in Lumi): a new conversation, the list
// grouped by when each was last used, a Select mode to delete several at once, a × on each row, and a double-click
// (or F2) to rename. Each conversation remembers the folder it worked in; switching back restores it. Switching
// while one is replying is fine: it carries on, and its row keeps a dot until it's done. The server
// keeps them (src/conversations.rs); this file only shows them.

import { api, get, post, esc, toast } from "./api.js";

const $ = (s) => document.querySelector(s);
let opts = null, data = { active: "", conversations: [], busy: false, running: [], waiting: [] };
let selecting = false;
const selected = new Set();

const folderName = (p) => String(p || "").split(/[\\/]/).filter(Boolean).pop() || "";

function when(sec) {
  if (!sec) return "";
  const d = new Date(sec * 1000), now = new Date();
  if (d.toDateString() === now.toDateString()) return d.toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
  const days = (now - d) / 86400000;
  if (days < 6) return d.toLocaleDateString([], { weekday: "short" });
  return d.toLocaleDateString([], { day: "numeric", month: "short" });
}

function group(sec) {
  const d = new Date((sec || 0) * 1000), now = new Date();
  const startOf = (x) => new Date(x.getFullYear(), x.getMonth(), x.getDate()).getTime();
  const days = Math.round((startOf(now) - startOf(d)) / 86400000);
  if (days <= 0) return "Today";
  if (days === 1) return "Yesterday";
  if (days < 7) return "This week";
  if (days < 31) return "This month";
  return "Older";
}

function render() {
  const list = $(".sess-list");
  list.innerHTML = "";
  let last = "";
  for (const c of data.conversations) {
    const g = group(c.updated_at);
    if (g !== last) {
      const label = document.createElement("div");
      label.className = "sess-group";
      label.textContent = g;
      list.appendChild(label);
      last = g;
    }
    const row = document.createElement("div");
    // a dot on every conversation replying (in the background too), amber when it waits for an approval
    const running = (data.running || []).includes(c.id), waiting = (data.waiting || []).includes(c.id);
    row.className = `sess-item${c.id === data.active ? " active" : ""}${running ? " busy" : ""}${waiting ? " waiting" : ""}`;
    if (waiting) row.title = "Waiting for your OK";
    else if (running) row.title = "Replying";
    row.setAttribute("role", "listitem");
    row.tabIndex = 0;
    row.dataset.id = c.id;
    const folder = folderName(c.workspace);
    row.innerHTML = `
      ${selecting ? `<input type="checkbox" class="sess-check" ${selected.has(c.id) ? "checked" : ""} aria-label="Select">` : ""}
      <div class="sess-text">
        <span class="sess-title" title="${esc(c.title)}">${esc(c.title)}</span>
        <span class="sess-meta">${folder ? `<span class="sess-folder" title="${esc(c.workspace)}">${esc(folder)}</span> · ` : ""}${esc(when(c.updated_at))}${c.count ? ` · ${c.count}` : ""}</span>
      </div>
      ${selecting ? "" : `<button class="sess-x" title="Delete this conversation" aria-label="Delete">×</button>`}`;
    row.addEventListener("click", (e) => {
      if (e.target.closest(".sess-x")) { e.stopPropagation(); remove([c]); return; }
      if (selecting) { toggleSel(c.id); return; }
      open(c.id);
    });
    row.addEventListener("dblclick", (e) => { if (!selecting && !e.target.closest(".sess-x")) rename(row, c); });
    row.addEventListener("keydown", (e) => {
      if (e.key === "Enter") open(c.id);
      else if (e.key === "F2") rename(row, c);
      else if (e.key === "Delete") remove([c]);
    });
    list.appendChild(row);
  }
  const del = $(".sess-del-sel");
  $(".sess-select").textContent = selecting ? "Cancel" : "Select";
  del.hidden = !selecting;
  del.disabled = !selected.size;
  del.textContent = `Delete selected (${selected.size})`;
}

function toggleSel(id) {
  if (selected.has(id)) selected.delete(id); else selected.add(id);
  render();
}

export async function refreshSessions() {
  try { data = await get("/api/conversations"); } catch { return; }
  render();
}

/** The active conversation's saved folder, for the workspace picker to start from (""). */
export function activeWorkspace() {
  return data.conversations.find((c) => c.id === data.active)?.workspace || "";
}

async function open(id) {
  if (id === data.active) return;
  // a reply still coming in this conversation carries on in the background; coming back shows it again
  try {
    await post(`/api/conversations/${encodeURIComponent(id)}/activate`);
    data.active = id;
    render();
    await opts.onSwitch();
  } catch (e) { toast(e.message); }
}

async function create() {
  try {
    await post("/api/conversations");
    await refreshSessions();
    await opts.onSwitch();
    $(".composer-input")?.focus();
  } catch (e) { toast(e.message); }
}

async function remove(items) {
  if (!items.length) return;
  const what = items.length === 1 ? `"${items[0].title}"` : `${items.length} conversations`;
  if (!confirm(`Delete ${what}? This can't be undone. (Memories and the personality are kept: they belong to your AI, not to a conversation.)`)) return;
  const wasActive = items.some((c) => c.id === data.active);
  let failed = 0;
  for (const c of items) {
    try { await api(`/api/conversations/${encodeURIComponent(c.id)}`, { method: "DELETE" }); } catch (e) { failed++; toast(e.message); }
  }
  selected.clear();
  selecting = false;
  await refreshSessions();
  if (wasActive) await opts.onSwitch();
  if (failed) toast(`${failed} couldn't be deleted.`);
}

function rename(row, c) {
  const title = row.querySelector(".sess-title");
  const input = document.createElement("input");
  input.className = "sess-rename";
  input.value = c.title;
  input.maxLength = 80;
  title.replaceWith(input);
  input.focus();
  input.select();
  let done = false;
  const finish = async (save) => {
    if (done) return;
    done = true;
    const v = input.value.trim();
    if (save && v && v !== c.title) {
      try { await api(`/api/conversations/${encodeURIComponent(c.id)}`, { method: "PATCH", body: { title: v } }); } catch (e) { toast(e.message); }
    }
    refreshSessions();
  };
  input.addEventListener("keydown", (e) => { if (e.key === "Enter") finish(true); else if (e.key === "Escape") finish(false); e.stopPropagation(); });
  input.addEventListener("blur", () => finish(true));
  input.addEventListener("click", (e) => e.stopPropagation());
}

export function setSessionsOpen(open, save = true) {
  document.body.classList.toggle("sessions-closed", !open);
  $(".sessions-toggle").setAttribute("aria-pressed", String(open));
  if (save) post("/api/settings", { ui: { sessions_open: open } }).catch(() => {});
  opts?.onResize?.();
}

/** opts: {onSwitch() (reload the chat and top bar), onResize(), open (bool)} */
export function initSessions(o) {
  opts = o;
  setSessionsOpen(o.open !== false, false);
  $(".sessions-toggle").addEventListener("click", () => setSessionsOpen(document.body.classList.contains("sessions-closed")));
  document.addEventListener("keydown", (e) => {
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "b") { e.preventDefault(); setSessionsOpen(document.body.classList.contains("sessions-closed")); }
  });
  $(".sess-new").addEventListener("click", create);
  $(".sess-select").addEventListener("click", () => { selecting = !selecting; selected.clear(); render(); });
  $(".sess-del-sel").addEventListener("click", () => remove(data.conversations.filter((c) => selected.has(c.id))));
  refreshSessions();
}
