p = "static/code_view.js"
s = open(p, encoding="utf-8", newline="").read()

old = '''    event(ev) {
      if (!ev.path) return;'''
new = '''    event(ev) {
      if (!ev.path) return;
      if (editing && ev.path === editing && ev.phase !== "read") leaveEdit();'''
assert old in s, "event anchor"
s = s.replace(old, new, 1)

old = '''clear() { files.clear(); current = null;'''
new = '''clear() { editing = null; editor = null; undoStack = []; redoStack = []; files.clear(); current = null;'''
assert old in s, "clear anchor"
s = s.replace(old, new, 1)

old = 'import { esc } from "./api.js";'
new = 'import { esc, apiHeaders } from "./api.js";'
assert old in s, "import anchor"
s = s.replace(old, new, 1)

open(p, "w", encoding="utf-8", newline="").write(s)
print("ok")
