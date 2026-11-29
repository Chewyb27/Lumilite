p = "static/code_view.js"
s = open(p, encoding="utf-8", newline="").read()
old = '<span class="cv-state"></span></div>'
new = '''<span class="cv-state"></span>
        <span class="cv-actions">
          <button class="cv-btn cv-edit" title="Edit this file" hidden>Edit</button>
          <button class="cv-btn cv-save" title="Save (Ctrl+S)" hidden>Save</button>
          <button class="cv-btn cv-undo" title="Undo (Ctrl+Z)" hidden>Undo</button>
          <button class="cv-btn cv-redo" title="Redo (Ctrl+Y)" hidden>Redo</button>
          <button class="cv-btn cv-cancel" title="Discard edits" hidden>&#10005;</button>
        </span></div>'''
assert old in s
s = s.replace(old, new, 1)
open(p, "w", encoding="utf-8", newline="").write(s)
print("ok")
