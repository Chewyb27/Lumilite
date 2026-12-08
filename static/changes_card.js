// The files a reply changed, under it in the chat (checkpoints.rs): each with its diff, a way to open it in the code
// tab, and Undo, for one file or the whole reply. Undo can itself be undone (it keeps the files as they were).

import { esc, get, post, toast } from "./api.js";

const STATUS = { added: "new", modified: "changed", deleted: "deleted", unchanged: "unchanged", too_big: "too big to keep" };

function diffHtml(diff) {
  return diff.split("\n").slice(2).map((l) => {
    const c = l.startsWith("+") ? "add" : l.startsWith("-") ? "del" : l.startsWith("@@") ? "hunk" : "";
    return `<div class="cc-dl ${c}">${esc(l) || " "}</div>`;
  }).join("");
}

/// Show the changes of checkpoint `id` in `host` (an element under the reply). onOpen(path) opens a file in the code
/// tab; onReverted(paths) is told which files were put back (the code tab reloads them).
export async function renderChanges(host, id, { onOpen, onReverted } = {}) {
  if (!id || !host) return;
  let data;
  try { data = await get(`/api/checkpoints/${encodeURIComponent(id)}`); } catch { return; }
  const files = data.files.filter((f) => f.status !== "unchanged");
  host.querySelector(".cc")?.remove();
  if (!files.length && !data.reverted) return;
  const card = document.createElement("div");
  card.className = "cc";
  const plus = files.reduce((n, f) => n + f.plus, 0), minus = files.reduce((n, f) => n + f.minus, 0);
  card.innerHTML = `
    <div class="cc-head">
      <span class="cc-title">${files.length ? `Changed ${files.length} file${files.length === 1 ? "" : "s"}` : "No changes left"}</span>
      <span class="cc-count"><b class="p">+${plus}</b> <b class="m">−${minus}</b></span>
      <button class="cc-undo-all" title="Put every file this reply changed back as it was before it (later replies' changes to those files too)">Undo all</button>
    </div>
    <div class="cc-files"></div>`;
  const list = card.querySelector(".cc-files");
  for (const f of files) {
    const row = document.createElement("div");
    row.className = "cc-file";
    row.innerHTML = `
      <div class="cc-row">
        <button class="cc-toggle" title="Show the change">▸</button>
        <a class="cc-path" title="${esc(f.path)} (click to open it in the code tab)">${esc(f.path.split(/[\\/]/).pop())}</a>
        <span class="cc-st ${f.status}">${STATUS[f.status] || f.status}</span>
        <span class="cc-count"><b class="p">+${f.plus}</b> <b class="m">−${f.minus}</b></span>
        <button class="cc-undo" title="Put this file back as it was before this reply">Undo</button>
      </div>
      <div class="cc-diff" hidden></div>`;
    const diffEl = row.querySelector(".cc-diff"), tog = row.querySelector(".cc-toggle");
    tog.addEventListener("click", () => {
      diffEl.hidden = !diffEl.hidden;
      tog.textContent = diffEl.hidden ? "▸" : "▾";
      if (!diffEl.innerHTML) diffEl.innerHTML = f.diff ? diffHtml(f.diff) : `<div class="cc-dl">${f.status === "too_big" ? "Too big to show." : "No text diff (binary or very large)."}</div>`;
    });
    row.querySelector(".cc-path").addEventListener("click", () => f.status !== "deleted" && onOpen?.(f.path));
    row.querySelector(".cc-undo").addEventListener("click", () => undo([f.path]));
    list.appendChild(row);
  }
  card.querySelector(".cc-undo-all").addEventListener("click", () => {
    if (confirm(`Put the ${files.length} file${files.length === 1 ? "" : "s"} this reply changed back as they were before it?\n\nChanges later replies made to these files are undone too. You can undo this.`)) undo(null);
  });
  card.querySelector(".cc-undo-all").hidden = !files.length;

  async function undo(paths) {
    let r;
    try { r = await post(`/api/checkpoints/${encodeURIComponent(id)}/revert`, paths ? { paths } : {}); }
    catch (e) { toast(e.message, 7000); return; }
    onReverted?.(r.restored);
    toastUndo(`Put back ${r.restored.length} file${r.restored.length === 1 ? "" : "s"}.`, r.backup);
    renderChanges(host, id, { onOpen, onReverted });
  }
  function toastUndo(text, backup) {
    const bar = document.createElement("div");
    bar.className = "cc-undone";
    bar.innerHTML = `<span>${esc(text)}</span><button>Redo</button>`;
    bar.querySelector("button").addEventListener("click", async () => {
      try {
        const r = await post(`/api/checkpoints/${encodeURIComponent(backup)}/revert`, {});
        onReverted?.(r.restored);
        toast(`Back as it was (${r.restored.length} file${r.restored.length === 1 ? "" : "s"}).`);
        bar.remove();
        renderChanges(host, id, { onOpen, onReverted });
      } catch (e) { toast(e.message, 7000); }
    });
    host.appendChild(bar);
  }
  host.appendChild(card);
}
