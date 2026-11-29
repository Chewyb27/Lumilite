import io, re
p = "static/code_view.js"
s = open(p, encoding="utf-8", newline="").read()

old = '''  <div class="cv-head"><span class="cv-path">Nothing yet</span><span class="cv-state"></span></div>'''
new = '''  <div class="cv-head"><span class="cv-path">Nothing yet</span><span class="cv-state"></span>
        <span class="cv-actions">
          <button class="cv-btn cv-edit" title="Edit this file" hidden>Edit</button>
          <button class="cv-btn cv-save" title="Save (Ctrl+S)" hidden>Save</button>
          <button class="cv-btn cv-undo" title="Undo (Ctrl+Z)" hidden>Undo</button>
          <button class="cv-btn cv-redo" title="Redo (Ctrl+Y)" hidden>Redo</button>
          <button class="cv-btn cv-cancel" title="Discard edits" hidden>\u2715</button>
        </span></div>'''
assert old in s, "head anchor"
s = s.replace(old, new)

old2 = '''    let current = null, pending = 0;
'''
new2 = '''    let current = null, pending = 0;
    // editing state: which path is open in the textarea, its undo/redo stacks, and the textarea itself
    let editing = null, undoStack = [], redoStack = [], editor = null;
    const btn = (c) => el.querySelector(`.cv-${c}`);
    const editBtn = btn("edit"), saveBtn = btn("save"), undoBtn = btn("undo"), redoBtn = btn("redo"), cancelBtn = btn("cancel");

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
'''
assert old2 in s, "state anchor"
s = s.replace(old2, new2, 1)
open(p, "w", encoding="utf-8", newline="").write(s)
print("patched")
