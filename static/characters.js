// Characters (profiles): the menu on the name in the top bar, and Settings -> Characters. Each character has her own
// memories, personality, conversations, look, avatar and voice (src/characters.rs); switching reloads the window
// so everything (palette, avatar, mind map, chat) comes up as hers. A character's reply still coming carries on
// when you switch away (src/turns.rs); the menu marks who is busy.

import { api, get, post, esc, toast } from "./api.js";
import * as palettes from "./palettes.js";

const swatch = (c, st) => {
  const p = palettes.resolve({ palette: c.palette, custom_palettes: st?.settings?.custom_palettes || {} });
  return `<span class="ch-sw" style="--a:${p.accent};--b:${p.accent2};--w:${p.warm};--bg:${p.bg}"></span>`;
};

export async function switchTo(id) {
  try {
    await post(`/api/characters/${encodeURIComponent(id)}/activate`);
    location.reload();
  } catch (e) { toast(e.message, 8000); }
}

async function create(preset = "", name = "") {
  try {
    const r = await post("/api/characters", { preset, name });
    return r.id;
  } catch (e) { toast(e.message, 8000); return null; }
}

/** The menu under the name in the top bar. opts: {state(), openSettings(tab)} */
export function initCharacterMenu(opts) {
  const who = document.querySelector(".who");
  const menu = document.createElement("div");
  menu.className = "ch-menu";
  menu.hidden = true;
  document.body.appendChild(menu);
  who.classList.add("clickable");
  who.title = "Switch character";
  who.setAttribute("role", "button");
  who.tabIndex = 0;
  const close = () => { menu.hidden = true; };
  const open = async () => {
    let list, turns = [];
    try { list = await get("/api/characters"); } catch (e) { toast(e.message); return; }
    try { turns = (await get("/api/turns")).turns.filter((t) => !t.done); } catch { /* none */ }
    const status = (id) => {
      const mine = turns.filter((t) => t.character === id);
      if (!mine.length) return "";
      const w = mine.some((t) => t.waiting);
      return `<span class="ch-busy${w ? " waiting" : ""}" title="${w ? "Waiting for your OK" : "Replying"}">●</span>`;
    };
    const st = opts.state();
    menu.innerHTML = `${list.characters.map((c) => `
        <button class="ch-item${c.active ? " on" : ""}" data-id="${esc(c.id)}">${swatch(c, st)}
          <span class="ch-text"><b>${esc(c.name || c.id)}</b><span>${esc(c.tagline || (c.has_avatar ? "" : "no avatar yet"))}</span></span>
          ${status(c.id)}${c.active ? '<span class="ch-tick">✓</span>' : ""}</button>`).join("")}
      <div class="ch-sep"></div>
      <button class="ch-act" data-a="new">+ New character…</button>
      <button class="ch-act" data-a="manage">Manage characters…</button>`;
    const r = who.getBoundingClientRect();
    menu.style.left = `${r.left}px`;
    menu.style.top = `${r.bottom + 4}px`;
    menu.hidden = false;
    menu.querySelectorAll(".ch-item").forEach((b) => b.addEventListener("click", () => {
      close();
      if (b.classList.contains("on")) return;
      switchTo(b.dataset.id);
    }));
    menu.querySelector('[data-a="new"]').addEventListener("click", async () => {
      close();
      const name = prompt("Name for the new character (you can set her look, voice and personality in Settings after):");
      if (!name?.trim()) return;
      const id = await create("", name.trim());
      if (id && confirm(`Switch to ${name.trim()} now?`)) switchTo(id);
    });
    menu.querySelector('[data-a="manage"]').addEventListener("click", () => { close(); opts.openSettings("characters"); });
  };
  who.addEventListener("click", (e) => { e.stopPropagation(); if (menu.hidden) open(); else close(); });
  who.addEventListener("keydown", (e) => { if (e.key === "Enter" || e.key === " ") { e.preventDefault(); open(); } });
  document.addEventListener("click", (e) => { if (!menu.contains(e.target)) close(); });
  document.addEventListener("keydown", (e) => { if (e.key === "Escape") close(); });
}

/** Settings -> Characters */
export async function charactersForm(el, st) {
  const render = async () => {
    const list = await get("/api/characters");
    const missing = list.presets.filter((p) => !list.characters.some((c) => c.preset === p.id));
    el.innerHTML = `
      <h3>Characters</h3>
      <p class="lead">Each character has her own name, personality, memories, conversations, look, avatar, voice and model
        (Settings → Brain, while she's active). Keys, approvals and git level are shared; the workspace folder belongs to each conversation, not to her. Switch from the name
        in the top bar.</p>
      <div class="list">${list.characters.map((c) => `
        <div class="item ch-row${c.active ? " on" : ""}" data-id="${esc(c.id)}">${swatch(c, st)}
          <div class="grow"><b>${esc(c.name || c.id)}</b> ${c.active ? '<span class="badge pin">active</span>' : ""}
            <div class="meta">${esc(c.tagline || "")}${c.tagline ? " · " : ""}${c.has_avatar ? "avatar" : "no avatar yet"} · ${c.has_voice ? "own voice" : "no voice yet"}</div></div>
          ${c.active ? "" : `<button data-a="switch" class="primary">Switch</button><button data-a="delete" class="danger">Delete</button>`}
        </div>`).join("")}</div>
      <h4>Add a character</h4>
      <div class="row"><input type="text" class="ch-name" placeholder="Name" maxlength="40" style="max-width:240px"><button class="ch-add">Add</button>
        ${missing.map((p) => `<button data-preset="${esc(p.id)}">Bring back ${esc(p.name)}</button>`).join("")}</div>
      <p class="hint">A new character starts with no memories. Give her a personality in Settings → Personality, a look in
        Look, an avatar in Avatar and a voice in Voice (while she's the active one). Deleting moves her folder to
        <code>characters\\.deleted</code> in your data folder, so she can be restored by hand.</p>`;
    el.querySelectorAll(".ch-row").forEach((row) => row.addEventListener("click", async (e) => {
      const a = e.target.closest("button")?.dataset.a, id = row.dataset.id;
      const name = row.querySelector("b").textContent;
      if (a === "switch") switchTo(id);
      if (a === "delete") {
        if (!confirm(`Delete ${name}? Her memories, conversations, avatar and voice go with her (moved to characters\\.deleted, not erased).`)) return;
        try { await api(`/api/characters/${encodeURIComponent(id)}`, { method: "DELETE" }); render(); } catch (err) { toast(err.message); }
      }
    }));
    el.querySelector(".ch-add").addEventListener("click", async () => {
      const name = el.querySelector(".ch-name").value.trim();
      if (!name) { toast("Give her a name first."); return; }
      if (await create("", name)) render();
    });
    el.querySelectorAll("[data-preset]").forEach((b) => b.addEventListener("click", async () => { if (await create(b.dataset.preset)) render(); }));
  };
  await render();
  return {};
}
