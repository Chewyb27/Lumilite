// The code panel: the file your AI is reading or changing, live. While the model writes a write_file or edit_file
// call, what it has written so far shows in place (the server streams it: agent.rs, "code" events); when the tool
// has run, the file as it is now, with the changed lines marked. Files touched this session stay as tabs.
//
// events: {phase: "open", path, content}   the file as it was, before the change starts streaming
//         {phase: "live", path, tool, content | old_text, new_text}   what the model has written so far
//         {phase: "done" | "read", path, content, start_line}         the file now (after the change, or as read)

import { esc, api, ApiError } from "./api.js";

const MAX_TABS = 8;
const lines = (t) => String(t ?? "").replace(/\r\n/g, "\n").split("\n");

// The changed block between two versions: common lines at the start and at the end are kept, the middle differs.
function changedRange(before, after) {
  const a = lines(before), b = lines(after);
  let s = 0;
  while (s < a.length && s < b.length && a[s] === b[s]) s++;
  let e = 0;
  while (e < a.length - s && e < b.length - s && a[a.length - 1 - e] === b[b.length - 1 - e]) e++;
  return { from: s, to: b.length - e, removed: a.slice(s, a.length - e) };
}

export function createCodeView(el, { onActivity } = {}) {
  el.innerHTML = `
    <div class="cv-tabs" role="tablist"></div>
    <div class="cv-head"><span class="cv-path">Nothing yet</span><span class="cv-state"></span>
        <span class="cv-actions">
          <button class="cv-btn cv-edit" title="Edit this file" hidden>Edit</button>
          <button class="cv-btn cv-save" title="Save (Ctrl+S)" hidden>Save</button>
          <button class="cv-btn cv-undo" title="Undo (Ctrl+Z)" hidden>Undo</button>
          <button class="cv-btn cv-redo" title="Redo (Ctrl+Y)" hidden>Redo</button>
          <button class="cv-btn cv-cancel" title="Discard edits" hidden>&#10005;</button>
        </span></div>
    <div class="cv-body"><div class="cv-empty">When your AI reads or changes a file, it shows here as it happens.</div></div>`;
  const tabsEl = el.querySelector(".cv-tabs"), pathEl = el.querySelector(".cv-path"), stateEl = el.querySelector(".cv-state");
  const body = el.querySelector(".cv-body");
  const files = new Map();      // path -> {path, base, text, mark: {from, to, removed}, state, live}
  let current = null, pending = 0;
  // editing state: which path is open in the textarea, its undo/redo stacks, and the textarea itself
  let editing = null, undoStack = [], redoStack = [], editor = null;
  const btn = (c) => el.querySelector(".cv-" + c);
  const editBtn = btn('edit'), saveBtn = btn('save'), undoBtn = btn('undo'), redoBtn = btn('redo'), cancelBtn = btn('cancel');

  function setButtons() {
    const f = files.get(current);
    const canEdit = f && !f.live && !editing;
    editBtn.hidden = !canEdit;
    saveBtn.hidden = !editing;
    undoBtn.hidden = !editing;
    redoBtn.hidden = !editing;
    cancelBtn.hidden = !editing;
    saveBtn.disabled = !editing || editor?.value === files.get(editing)?.base;
    undoBtn.disabled = !undoStack.length;
    redoBtn.disabled = !redoStack.length;
  }

  // --- editor wiring ---
  function enterEdit() {
    const f = files.get(current);
    if (!f || f.live || editing) return;
    editing = current;
    undoStack = [];
    redoStack = [];
    body.innerHTML = `<textarea class="cv-editor" spellcheck="false"></textarea>`;
    editor = body.querySelector(".cv-editor");
    editor.value = f.text;
    editor.focus();
    setButtons();
    editor.addEventListener("input", () => {
      setButtons();
      f.text = editor.value;
    });
    editor.addEventListener("keydown", (e) => {
      if ((e.ctrlKey || e.metaKey) && e.key === "s") { e.preventDefault(); saveEdit(); }
      if ((e.ctrlKey || e.metaKey) && e.key === "z" && !e.shiftKey) { e.preventDefault(); undo(); }
      if ((e.ctrlKey || e.metaKey) && (e.key === "y" || (e.key === "z" && e.shiftKey))) { e.preventDefault(); redo(); }
      if (e.key === "Escape") leaveEdit();
    });
  }

  function leaveEdit() {
    if (!editing) return;
    const f = files.get(editing);
    if (f) f.text = f.base;
    editing = null;
    editor = null;
    undoStack = [];
    redoStack = [];
    draw(true);
  }

  function pushUndo() {
    const f = files.get(editing);
    if (!f) return;
    undoStack.push(f.text);
    if (undoStack.length > 100) undoStack.shift();
    redoStack = [];
  }

  function undo() {
    if (!undoStack.length) return;
    const f = files.get(editing);
    if (!f) return;
    redoStack.push(f.text);
    f.text = undoStack.pop();
    editor.value = f.text;
    setButtons();
  }

  function redo() {
    if (!redoStack.length) return;
    const f = files.get(editing);
    if (!f) return;
    undoStack.push(f.text);
    f.text = redoStack.pop();
    editor.value = f.text;
    setButtons();
  }

  async function saveEdit() {
    if (!editing) return;
    const f = files.get(editing);
    if (!f) return;
    const content = editor.value;
    if (content === f.base) { leaveEdit(); return; }
    try {
      const res = await post("/api/file/save", { path: editing, content });
      if (res.ok) {
        f.base = content;
        f.text = content;
        f.mark = null;
        f.state = "saved";
        leaveEdit();
        toast("Saved");
      } else {
        toast(res.message || "Save failed");
      }
    } catch (e) {
      toast(e.message || "Save failed");
    }
  }

  editBtn.addEventListener("click", enterEdit);
  saveBtn.addEventListener("click", saveEdit);
  undoBtn.addEventListener("click", undo);
  redoBtn.addEventListener("click", redo);
  cancelBtn.addEventListener("click", leaveEdit);

  function tabs() {
    tabsEl.innerHTML = "";
    for (const f of files.values()) {
      const b = document.createElement("button");
      b.className = `cv-tab${f.path === current ? " on" : ""}${f.live ? " live" : ""}`;
      b.textContent = f.path.split(/[\\/]/).pop();
      b.title = f.path;
      b.addEventListener("click", () => { current = f.path; draw(true); });
      tabsEl.appendChild(b);
    }
  }

  function draw(scroll = false) {
    pending = 0;
    tabs();
    const f = files.get(current);
    if (!f) return;
    pathEl.textContent = f.path;
    stateEl.textContent = f.state;
    stateEl.className = `cv-state ${f.live ? "live" : ""}`;
    const ls = lines(f.text);
    const m = f.mark;
    const out = [];
    for (let i = 0; i < ls.length; i++) {
      if (m && i === m.from && m.removed?.length) {
        for (const r of m.removed.slice(0, 400)) out.push(`<div class="cv-line del"><i></i><span>${esc(r) || " "}</span></div>`);
      }
      const cls = m && i >= m.from && i < m.to ? " add" : "";
      out.push(`<div class="cv-line${cls}"><i>${i + 1}</i><span>${esc(ls[i]) || " "}</span></div>`);
    }
    if (f.live) out.push('<div class="cv-line"><i></i><span class="cv-caret">▍</span></div>');
    body.innerHTML = `<div class="cv-code">${out.join("")}</div>`;
    // keep the part being changed in view
    const target = f.live && f.tool === "write_file" ? body.querySelector(".cv-caret")
      : body.querySelector(".cv-line.del, .cv-line.add") || (f.focus ? body.querySelectorAll(".cv-line")[f.focus] : null);
    if (target && (scroll || f.live)) target.scrollIntoView({ block: f.live ? "end" : "center" });
  }
  const schedule = () => { if (!pending) pending = requestAnimationFrame(() => draw()); };

  function file(path) {
    let f = files.get(path);
    if (!f) {
      f = { path, base: "", text: "", mark: null, state: "", live: false };
      files.set(path, f);
      while (files.size > MAX_TABS) files.delete(files.keys().next().value);
    }
    return f;
  }

  return {
    event(ev) {
      if (!ev.path) return;
      if (editing && ev.path === editing && ev.phase !== "read") leaveEdit();
      const f = file(ev.path);
      const switching = current !== ev.path;
      current = ev.path;
      if (ev.phase === "open") {
        f.base = ev.content ?? "";
        f.text = f.base;
        f.mark = null;
        f.live = true;
        f.tool = ev.tool;
        f.state = ev.content == null ? "new file · being written" : "being changed";
      } else if (ev.phase === "live") {
        f.live = true;
        f.tool = ev.tool;
        if (ev.tool === "write_file") {
          f.text = ev.content ?? "";
          f.mark = null;
          f.state = `being written · ${lines(f.text).length} lines so far`;
        } else {
          // edit_file: the old text, once it's all there, is swapped for what the new text is so far
          const at = ev.old_complete && ev.old_text ? f.base.indexOf(ev.old_text) : -1;
          if (at >= 0) {
            const nt = ev.new_text ?? "";
            f.text = f.base.slice(0, at) + nt + f.base.slice(at + ev.old_text.length);
            const from = lines(f.base.slice(0, at)).length - 1;
            f.mark = { from, to: from + lines(nt).length, removed: lines(ev.old_text) };
          }
          f.state = "being changed";
        }
      } else if (ev.phase === "done" || ev.phase === "read") {
        const before = f.live || ev.phase === "done" ? f.base : null;
        f.live = false;
        if (ev.content != null) f.text = ev.content;
        if (ev.phase === "done") {
          f.mark = before != null ? changedRange(before, f.text) : null;
          f.state = "changed just now";
        } else {
          f.mark = null;
          f.focus = ev.start_line ? Math.max(0, ev.start_line - 1) : 0;
          f.state = "read just now";
        }
        f.base = f.text;
      }
      onActivity?.(f);
      if (switching || ev.phase !== "live") draw(true); else schedule();
    },
    clear() { editing = null; editor = null; undoStack = []; redoStack = []; files.clear(); current = null; body.innerHTML = '<div class="cv-empty">When your AI reads or changes a file, it shows here as it happens.</div>'; tabs(); pathEl.textContent = "Nothing yet"; stateEl.textContent = ""; },
  };
}