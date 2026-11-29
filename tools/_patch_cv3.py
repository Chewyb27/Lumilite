p = "static/code_view.js"
s = open(p, encoding="utf-8", newline="").read()

# 1. draw(): when editing this file, render a textarea instead of the code lines
old = '''    if (f.live) out.push('<div class="cv-line"><i></i><span class="cv-caret">\u258d</span></div>');
    body.innerHTML = `<div class="cv-code">${out.join("")}</div>`;'''
new = '''    if (f.live) out.push('<div class="cv-line"><i></i><span class="cv-caret">\u258d</span></div>');
    if (editing === f.path) {
      body.innerHTML = "";
      editor = document.createElement("textarea");
      editor.className = "cv-editor";
      editor.spellcheck = false;
      editor.value = f.text;
      editor.addEventListener("input", () => {
        f.text = editor.value;
        // coalesce runs of typing into one undo step, but keep every cut/paste/line
        const t = undoStack[undoStack.length - 1];
        if (!t || t.text === editor.value) undoStack.push({ text: editor.value });
        else if (editor.value.length - t.text.length > 1 || editor.value.length < t.text.length - 1) undoStack.push({ text: editor.value });
        redoStack.length = 0;
        setButtons();
      });
      editor.addEventListener("keydown", (e) => {
        if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "s") { e.preventDefault(); save(); }
      });
      body.appendChild(editor);
      editor.focus();
      setButtons();
      return;
    }
    body.innerHTML = `<div class="cv-code">${out.join("")}</div>`;'''
assert old in s, "draw anchor"
s = s.replace(old, new, 1)

# 2. save/undo/redo/enterEdit functions + button wiring, before the return
old = '''  return {
    event(ev) {'''
new = '''  function enterEdit() {
    const f = files.get(current);
    if (!f || f.live) return;
    editing = f.path;
    undoStack = [{ text: f.text }];
    redoStack = [];
    f.state = "editing";
    draw(true);
  }

  function leaveEdit() {
    editing = null; editor = null; undoStack = []; redoStack = [];
    setButtons();
    draw(true);
  }

  function undo() {
    if (undoStack.length < 2 || !editor) return;
    redoStack.push(undoStack.pop());
    const f = files.get(editing);
    f.text = undoStack[undoStack.length - 1].text;
    editor.value = f.text;
    setButtons();
  }

  function redo() {
    if (!redoStack.length || !editor) return;
    const t = redoStack.pop();
    undoStack.push(t);
    const f = files.get(editing);
    f.text = t.text;
    editor.value = f.text;
    setButtons();
  }

  async function save() {
    const f = files.get(editing);
    if (!f || editor.value === f.base) return;
    saveBtn.disabled = true;
    saveBtn.textContent = "Saving\u2026";
    try {
      const r = await fetch("/api/file/save", { method: "POST", headers: apiHeaders(), body: JSON.stringify({ path: f.path, content: editor.value }) });
      if (!r.ok) throw new Error((await r.json().catch(() => ({})))?.error || `HTTP ${r.status}`);
      f.base = editor.value;
      f.mark = null;
      f.state = "saved just now";
      leaveEdit();
    } catch (e) {
      saveBtn.textContent = "Save";
      saveBtn.disabled = false;
      stateEl.textContent = `save failed: ${e.message}`;
      stateEl.className = "cv-state err";
    }
  }

  editBtn.addEventListener("click", enterEdit);
  saveBtn.addEventListener("click", save);
  undoBtn.addEventListener("click", undo);
  redoBtn.addEventListener("click", redo);
  cancelBtn.addEventListener("click", leaveEdit);

  return {
    event(ev) {'''
assert old in s, "return anchor"
s = s.replace(old, new, 1)

# 3. when the AI touches the file while the user is editing, drop out of edit mode (its text wins)
old = '''      event(ev) {
        if (!ev.path) return;'''
new = '''      event(ev) {
        if (!ev.path) return;
        if (editing && ev.path === editing && ev.phase !== "read") leaveEdit();'''
assert old in s, "event anchor"
s = s.replace(old, new, 1)

# 4. clear(): also leave edit mode
old = '''clear() { files.clear(); current = null;'''
new = '''clear() { editing = null; editor = null; undoStack = []; redoStack = []; files.clear(); current = null;'''
assert old in s, "clear anchor"
s = s.replace(old, new, 1)

# 5. import apiHeaders
old = 'import { esc } from "./api.js";'
new = 'import { esc, apiHeaders } from "./api.js";'
assert old in s, "import anchor"
s = s.replace(old, new, 1)

open(p, "w", encoding="utf-8", newline="").write(s)
print("ok")
