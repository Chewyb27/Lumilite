// The code tab: an editor for the workspace's files, and a live view of the file your AI is reading or changing.
// While the model writes a write_file or edit_file call, what it has written so far shows in place (the server
// streams it: agent.rs, "code" events); when the tool has run, the file as it is now, with the changed lines marked.
// Files opened here or touched by the AI stay as tabs. Any tab can be edited and saved (Ctrl+S), except while the AI
// is writing it. The editor is CodeMirror 6 (static/vendor/codemirror, built by tools/codemirror).
//
// events: {phase: "open", path, content}   the file as it was, before the change starts streaming
//         {phase: "live", path, tool, content | old_text, new_text}   what the model has written so far
//         {phase: "done" | "read", path, content, start_line}         the file now (after the change, or as read)
//
// Around the editor, what the turn is doing and has done (app.js turnTasks feeds these):
//   - a strip at the top with the step running now, its bar and time left (the same bubble as in the chat);
//   - "This turn": every file changed (+/- lines, click to open), command run (result, time, output) and other step;
//   - "Output": what the running command prints, as it prints it (tools.rs streams it: "cmd_output" events).

import { esc, get, post, toast } from "./api.js";
import { startTask, fmtDuration } from "./task_bubbles.js";
import * as CM from "/vendor/codemirror/codemirror.js";

const MAX_TABS = 12;
const EMPTY = "Open a file (Ctrl+P), or wait for your AI to read or change one: it shows here as it happens.";
const lines = (t) => String(t ?? "").replace(/\r\n/g, "\n").split("\n");
// the editor works in "\n"; a file that used "\r\n" gets it back when saved
const norm = (t) => String(t ?? "").replace(/\r\n/g, "\n");
const eolOf = (t) => (String(t ?? "").includes("\r\n") ? "\r\n" : "\n");

// The changed block between two versions: common lines at the start and at the end are kept, the middle differs.
function changedRange(before, after) {
  const a = lines(before), b = lines(after);
  let s = 0;
  while (s < a.length && s < b.length && a[s] === b[s]) s++;
  let e = 0;
  while (e < a.length - s && e < b.length - s && a[a.length - 1 - e] === b[b.length - 1 - e]) e++;
  return { from: s, to: b.length - e, removed: a.slice(s, a.length - e) };
}

// The smallest single change that turns `a` into `b` (keeps the cursor and scroll where they were).
function diffChange(a, b) {
  let s = 0;
  const n = Math.min(a.length, b.length);
  while (s < n && a.charCodeAt(s) === b.charCodeAt(s)) s++;
  let e = 0;
  while (e < n - s && a.charCodeAt(a.length - 1 - e) === b.charCodeAt(b.length - 1 - e)) e++;
  return { from: s, to: a.length - e, insert: b.slice(s, b.length - e) };
}

// ---------------------------------------------------------------- colours (VS Code's dark theme, which most people know)
const SYNTAX = CM.HighlightStyle.define([
  { tag: [CM.tags.keyword, CM.tags.modifier, CM.tags.operatorKeyword, CM.tags.controlKeyword], color: "#c586c0" },
  { tag: [CM.tags.definitionKeyword, CM.tags.self, CM.tags.bool, CM.tags.null, CM.tags.atom], color: "#569cd6" },
  { tag: [CM.tags.typeName, CM.tags.className, CM.tags.namespace, CM.tags.standard(CM.tags.typeName), CM.tags.definition(CM.tags.typeName)], color: "#4ec9b0" },
  { tag: [CM.tags.function(CM.tags.variableName), CM.tags.function(CM.tags.propertyName), CM.tags.macroName], color: "#dcdcaa" },
  { tag: [CM.tags.variableName, CM.tags.propertyName, CM.tags.attributeName, CM.tags.labelName], color: "#9cdcfe" },
  { tag: [CM.tags.definition(CM.tags.variableName)], color: "#9cdcfe" },
  { tag: [CM.tags.constant(CM.tags.variableName), CM.tags.standard(CM.tags.variableName)], color: "#4fc1ff" },
  { tag: [CM.tags.string, CM.tags.special(CM.tags.string), CM.tags.character, CM.tags.attributeValue], color: "#ce9178" },
  { tag: [CM.tags.regexp, CM.tags.escape], color: "#d16969" },
  { tag: [CM.tags.number, CM.tags.integer, CM.tags.float, CM.tags.unit], color: "#b5cea8" },
  { tag: [CM.tags.comment, CM.tags.lineComment, CM.tags.blockComment, CM.tags.docComment], color: "#6a9955", fontStyle: "italic" },
  { tag: [CM.tags.meta, CM.tags.processingInstruction, CM.tags.annotation], color: "#c586c0" },
  { tag: [CM.tags.tagName, CM.tags.angleBracket], color: "#569cd6" },
  { tag: CM.tags.heading, color: "#569cd6", fontWeight: "bold" },
  { tag: CM.tags.emphasis, fontStyle: "italic" },
  { tag: CM.tags.strong, fontWeight: "bold" },
  { tag: CM.tags.link, color: "#4fc1ff", textDecoration: "underline" },
  { tag: CM.tags.invalid, color: "#f44747" },
  { tag: [CM.tags.operator, CM.tags.punctuation, CM.tags.bracket, CM.tags.separator], color: "#d4d4d4" },
]);

const THEME = CM.EditorView.theme({
  "&": { height: "100%", fontSize: "12.5px", backgroundColor: "transparent", color: "#d4d4d4" },
  ".cm-scroller": { fontFamily: "var(--mono)", lineHeight: "1.5" },
  ".cm-content": { caretColor: "var(--accent)" },
  ".cm-cursor, .cm-dropCursor": { borderLeftColor: "var(--accent)" },
  "&.cm-focused .cm-selectionBackground, .cm-selectionBackground, ::selection": { backgroundColor: "color-mix(in srgb, var(--accent) 28%, transparent) !important" },
  ".cm-gutters": { backgroundColor: "transparent", color: "color-mix(in srgb, var(--muted) 60%, transparent)", border: "none" },
  ".cm-activeLine": { backgroundColor: "color-mix(in srgb, var(--text) 4%, transparent)" },
  ".cm-activeLineGutter": { backgroundColor: "transparent", color: "var(--text)" },
  ".cm-matchingBracket": { backgroundColor: "color-mix(in srgb, var(--accent) 22%, transparent)", outline: "none" },
  ".cm-selectionMatch": { backgroundColor: "color-mix(in srgb, var(--accent-2) 16%, transparent)" },
  ".cm-searchMatch": { backgroundColor: "color-mix(in srgb, var(--warm) 30%, transparent)" },
  ".cm-panels": { backgroundColor: "var(--panel-2)", color: "var(--text)", borderColor: "var(--line)" },
  ".cm-foldPlaceholder": { backgroundColor: "var(--panel-2)", border: "1px solid var(--line)", color: "var(--muted)" },
  ".cm-ue-type": { color: "#4ec9b0" },
  // what the language server says a name is wins over the grammar's guess (the inner spans are the grammar's)
  ".cm-st-type, .cm-st-type *, .cm-st-ns, .cm-st-ns *": { color: "#4ec9b0 !important" },
  ".cm-st-fn, .cm-st-fn *": { color: "#dcdcaa !important" },
  ".cm-st-macro, .cm-st-macro *": { color: "#569cd6 !important" },
  ".cm-st-param, .cm-st-param *, .cm-st-var, .cm-st-var *, .cm-st-prop, .cm-st-prop *": { color: "#9cdcfe !important" },
  ".cm-st-const, .cm-st-const *": { color: "#4fc1ff !important" },
  ".cm-st-lt, .cm-st-lt *": { color: "#569cd6 !important", fontStyle: "italic" },
  ".cm-lintRange-error": { backgroundImage: "none", textDecoration: "underline wavy #f14c4c", textUnderlineOffset: "3px", textDecorationSkipInk: "none" },
  ".cm-lintRange-warning": { backgroundImage: "none", textDecoration: "underline wavy #cca700", textUnderlineOffset: "3px", textDecorationSkipInk: "none" },
  ".cm-lintRange-info, .cm-lintRange-hint": { backgroundImage: "none", textDecoration: "underline dotted #3794ff", textUnderlineOffset: "3px" },
  ".cm-tooltip": { backgroundColor: "var(--panel-2)", color: "var(--text)", border: "1px solid var(--line)" },
  ".cm-tooltip-lint": { fontFamily: "var(--mono)", fontSize: "12px", maxWidth: "640px", whiteSpace: "pre-wrap" },
  ".cm-gutter-lint": { width: "12px" },
  ".cv-add": { backgroundColor: "color-mix(in srgb, var(--ok) 14%, transparent)" },
  ".cv-del": { backgroundColor: "color-mix(in srgb, var(--danger) 12%, transparent)", opacity: ".75", whiteSpace: "pre",
    textDecoration: "line-through", textDecorationColor: "color-mix(in srgb, var(--danger) 60%, transparent)", padding: "0 6px 0 4px" },
}, { dark: true });

// ---------------------------------------------------------------- the changed-lines marks (added lines, removed ones above them)
const setMark = CM.StateEffect.define();
class Removed extends CM.WidgetType {
  constructor(text) { super(); this.text = text; }
  eq(o) { return o.text === this.text; }
  toDOM() { const d = document.createElement("div"); d.className = "cv-del"; d.textContent = this.text; return d; }
}
// The file's own indent (tabs, or 2/4/8 spaces), so new lines line up with the rest.
function indentOf(text) {
  let tabs = 0, counts = {};
  for (const l of text.split("\n", 400)) {
    const m = /^(\t+|[ ]+)\S/.exec(l);
    if (!m) continue;
    if (m[1][0] === "\t") tabs++; else for (const n of [8, 4, 2]) if (m[1].length % n === 0) { counts[n] = (counts[n] || 0) + 1; break; }
  }
  const spaces = Object.values(counts).reduce((a, b) => a + b, 0);
  if (tabs > spaces) return "\t";
  if (!spaces) return "    ";
  const n = (counts[2] || 0) > spaces / 4 ? 2 : (counts[4] || 0) + (counts[8] || 0) ? 4 : 2;
  return " ".repeat(n);
}

function markDecos(doc, m) {
  if (!m) return CM.Decoration.none;
  const b = [];
  const at = Math.min(m.from + 1, doc.lines);
  if (m.removed?.length) {
    const text = m.removed.slice(0, 400).join("\n") || " ";
    const pos = m.from + 1 > doc.lines ? doc.length : doc.line(at).from;
    b.push(CM.Decoration.widget({ widget: new Removed(text), block: true, side: -1 }).range(pos));
  }
  for (let i = m.from + 1; i <= Math.min(m.to, doc.lines); i++) {
    const l = doc.line(i);
    b.push(CM.Decoration.line({ class: "cv-add" }).range(l.from));
  }
  return CM.Decoration.set(b, true);
}
// ---------------------------------------------------------------- what each name is, from the language server (lsp.rs)
// Semantic tokens colour a name by what it is (a type, a function, a macro), which the grammar alone can't know: in
// C++ `FVector Pos` and `Foo Bar` look the same to a parser.
const setSem = CM.StateEffect.define();
const SEM_CLASS = {
  type: "type", class: "type", struct: "type", enum: "type", interface: "type", typeParameter: "type", concept: "type",
  builtinType: "type", typeAlias: "type", union: "type", trait: "type",
  function: "fn", method: "fn", macro: "macro", parameter: "param", variable: "var", property: "prop",
  enumMember: "const", const: "const", constant: "const", field: "prop", event: "prop", record: "type", delegate: "type", extensionMethod: "fn", static: "var", constParameter: "param", selfTypeKeyword: "type", namespace: "ns", lifetime: "lt",
};
const semField = CM.StateField.define({
  create: () => CM.Decoration.none,
  update(deco, tr) {
    for (const e of tr.effects) if (e.is(setSem)) return e.value;
    return deco.map(tr.changes);
  },
  provide: (f) => CM.EditorView.decorations.from(f),
});
// a 0-based line and UTF-16 character as a position in the document (clamped to what exists)
function posAt(doc, line, ch) {
  if (line + 1 > doc.lines) return doc.length;
  const l = doc.line(line + 1);
  return Math.min(l.to, l.from + ch);
}
function semDecos(doc, { types, data }) {
  const out = [];
  for (let i = 0; i + 3 < data.length; i += 4) {
    const cls = SEM_CLASS[types[data[i + 3]]];
    if (!cls) continue;
    const from = posAt(doc, data[i], data[i + 1]), to = Math.min(doc.length, from + data[i + 2]);
    if (to > from) out.push(CM.Decoration.mark({ class: `cm-st-${cls}` }).range(from, to));
  }
  return CM.Decoration.set(out, true);
}

const markField = CM.StateField.define({
  create: () => CM.Decoration.none,
  update(deco, tr) {
    for (const e of tr.effects) if (e.is(setMark)) return markDecos(tr.state.doc, e.value);
    if (tr.docChanged && (tr.isUserEvent("input") || tr.isUserEvent("delete"))) return CM.Decoration.none; // typing clears them
    return deco.map(tr.changes);
  },
  provide: (f) => CM.EditorView.decorations.from(f),
});

export function createCodeView(el, { onActivity } = {}) {
  el.innerHTML = `
    <div class="cv-tabs" role="tablist"></div>
    <div class="cv-head"><span class="cv-path">Nothing open</span><span class="cv-state"></span><span class="cv-lsp" hidden></span>
        <span class="cv-actions">
          <button class="cv-btn cv-open" title="Open a file from the project (Ctrl+P)">Open…</button>
          <button class="cv-btn cv-restore" title="Your unsaved edits were replaced by your AI's change: put them back" hidden>Restore my edits</button>
          <button class="cv-btn cv-undo" title="Undo (Ctrl+Z)">Undo</button>
          <button class="cv-btn cv-redo" title="Redo (Ctrl+Y)">Redo</button>
          <button class="cv-btn cv-revert" title="Throw away your unsaved edits" hidden>Revert</button>
          <button class="cv-btn cv-save" title="Save (Ctrl+S)" hidden>Save</button>
        </span></div>
    <div class="cv-quick" hidden><input class="cv-quick-in" placeholder="Type part of a file name…" spellcheck="false"><ul class="cv-quick-list"></ul></div>
    <div class="cv-body"><div class="cv-empty">${esc(EMPTY)}</div><div class="cv-cm" hidden></div></div>
    <div class="cv-dock" hidden>
      <div class="cv-dock-tabs" role="tablist">
        <button type="button" class="cv-dock-tab on" data-pane="turn" role="tab">This turn <span class="cv-count"></span></button>
        <button type="button" class="cv-dock-tab" data-pane="out" role="tab">Output <span class="cv-out-state"></span></button>
        <span class="spacer"></span>
        <button type="button" class="cv-btn cv-dock-fold" title="Fold this panel away">▾</button>
      </div>
      <ol class="cv-turn" data-pane="turn"></ol>
      <pre class="cv-out" data-pane="out" hidden></pre>
    </div>`;
  el.insertAdjacentHTML("afterbegin", '<div class="cv-activity" hidden></div>');
  const $ = (s) => el.querySelector(s);
  const tabsEl = $(".cv-tabs"), pathEl = $(".cv-path"), stateEl = $(".cv-state"), lspEl = $(".cv-lsp"), emptyEl = $(".cv-empty"), host = $(".cv-cm");
  const btn = { open: $(".cv-open"), restore: $(".cv-restore"), undo: $(".cv-undo"), redo: $(".cv-redo"), revert: $(".cv-revert"), save: $(".cv-save") };
  const files = new Map();      // path -> {path, base, st (EditorState), label, live, tool, stash}
  let current = null, frame = 0;
  const lang = new CM.Compartment(), ro = new CM.Compartment();

  const view = new CM.EditorView({ parent: host });

  // ---------------------------------------------------------------- the turn: running step, what's done, output
  const strip = $(".cv-activity"), dock = $(".cv-dock"), turnEl = $(".cv-turn"), outEl = $(".cv-out");
  const countEl = $(".cv-count"), outState = $(".cv-out-state");
  let pane = "turn", folded = false, running = null, outLen = 0, streamed = false, follow = true;
  const OUT_MAX = 400_000;   // characters kept in the output pane
  function setPane(p) {
    pane = p;
    el.querySelectorAll(".cv-dock-tab").forEach((b) => b.classList.toggle("on", b.dataset.pane === p));
    turnEl.hidden = p !== "turn" || folded;
    outEl.hidden = p !== "out" || folded;
  }
  el.querySelectorAll(".cv-dock-tab").forEach((b) => b.addEventListener("click", () => { folded = false; setPane(b.dataset.pane); fold(); }));
  function fold() {
    dock.classList.toggle("folded", folded);
    $(".cv-dock-fold").textContent = folded ? "▴" : "▾";
    setPane(pane);
  }
  $(".cv-dock-fold").addEventListener("click", () => { folded = !folded; fold(); });
  outEl.addEventListener("scroll", () => { follow = outEl.scrollHeight - outEl.scrollTop - outEl.clientHeight < 40; });
  function showDock() { dock.hidden = false; }
  function counted() { const n = turnEl.children.length; countEl.textContent = n ? `(${n})` : ""; }
  // one row of "This turn"; a file changed twice keeps one row with its lines added up
  function row({ key, icon, text, sub, ok = true, onClick, detailText }) {
    let li = key ? turnEl.querySelector(`li[data-key="${CSS.escape(key)}"]`) : null;
    if (!li) {
      li = document.createElement("li");
      if (key) li.dataset.key = key;
      turnEl.appendChild(li);
    }
    li.className = ok ? "" : "failed";
    li.innerHTML = `<span class="cv-ti">${icon}</span><span class="cv-tt">${esc(text)}</span><span class="cv-ts">${esc(sub || "")}</span>`;
    if (onClick) { li.classList.add("click"); li.onclick = onClick; li.title = "Open it"; }
    if (detailText) {
      const d = document.createElement("details");
      d.innerHTML = "<summary>Output</summary><pre></pre>";
      d.querySelector("pre").textContent = detailText;
      li.appendChild(d);
    }
    counted();
    showDock();
    turnEl.scrollTop = turnEl.scrollHeight;
    return li;
  }
  const changes = new Map();   // path -> {plus, minus}
  function fileChanged(path, plus, minus, isNew) {
    const c = changes.get(path) || { plus: 0, minus: 0, isNew };
    c.plus += plus; c.minus += minus;
    changes.set(path, c);
    row({ key: `file:${path}`, icon: c.isNew ? "🆕" : "✏️", text: path, sub: `+${c.plus} −${c.minus}`, onClick: () => open(path) });
  }

  function newState(f, text) {
    return CM.EditorState.create({
      doc: text,
      extensions: [
        CM.lineNumbers(), CM.highlightActiveLineGutter(), CM.highlightSpecialChars(), CM.foldGutter(), CM.drawSelection(),
        CM.history(), CM.indentOnInput(), CM.bracketMatching(), CM.closeBrackets(), CM.highlightActiveLine(),
        CM.highlightSelectionMatches(), CM.rectangularSelection(), CM.crosshairCursor(),
        CM.syntaxHighlighting(SYNTAX), THEME, markField, semField, CM.lintGutter(),
        CM.keymap.of([
          { key: "Mod-s", preventDefault: true, run: () => { save(); return true; } },
          ...CM.closeBracketsKeymap, ...CM.defaultKeymap, ...CM.searchKeymap, ...CM.historyKeymap, ...CM.foldKeymap, CM.indentWithTab,
        ]),
        lang.of(CM.languageFor(f.path) || []),
        CM.indentUnit.of(indentOf(text)), CM.EditorState.tabSize.of(4),
        ro.of([CM.EditorState.readOnly.of(false), CM.EditorView.editable.of(true)]),
        CM.EditorView.updateListener.of((u) => { if (u.docChanged && f === files.get(current)) { buttons(); lspSoon(f); } }),
      ],
    });
  }

  const stOf = (f) => (f.path === current ? view.state : f.st);
  const textOf = (f) => stOf(f).doc.toString();
  const dirty = (f) => !f.live && textOf(f) !== f.base;

  // a change to a file's text: in the view when it's the one showing, otherwise in its stored state
  function apply(f, spec) {
    if (f.path === current) view.dispatch(spec); else f.st = f.st.update(spec).state;
  }
  function setText(f, text, history = false) {
    const now = textOf(f);
    if (now === text) return;
    apply(f, { changes: diffChange(now, text), annotations: CM.Transaction.addToHistory.of(history) });
  }
  function setReadOnly(f, on) {
    apply(f, { effects: ro.reconfigure([CM.EditorState.readOnly.of(on), CM.EditorView.editable.of(!on)]) });
  }
  function mark(f, m) { apply(f, { effects: setMark.of(m) }); }

  function buttons() {
    const f = files.get(current);
    for (const b of Object.values(btn)) if (b !== btn.open) b.hidden = !f;
    if (!f) return;
    const d = dirty(f);
    btn.save.hidden = btn.revert.hidden = !d;
    btn.restore.hidden = !f.stash;
    btn.undo.disabled = f.live || !CM.undoDepth(view.state);
    btn.redo.disabled = f.live || !CM.redoDepth(view.state);
    stateEl.textContent = d ? "edited · not saved" : f.label;
    stateEl.className = `cv-state ${f.live ? "live" : d ? "dirty" : ""}`;
    for (const t of tabsEl.children) if (t.title === f.path) t.classList.toggle("dirty", d);
  }

  function tabs() {
    tabsEl.innerHTML = "";
    for (const f of files.values()) {
      const b = document.createElement("button");
      b.className = `cv-tab${f.path === current ? " on" : ""}${f.live ? " live" : ""}${dirty(f) ? " dirty" : ""}`;
      b.title = f.path;
      b.innerHTML = `<span>${esc(f.path.split(/[\\/]/).pop())}</span><i class="cv-x" title="Close">×</i>`;
      b.addEventListener("click", (e) => {
        if (e.target.classList.contains("cv-x")) close(f.path); else show(f.path);
      });
      b.addEventListener("auxclick", (e) => { if (e.button === 1) close(f.path); });
      tabsEl.appendChild(b);
    }
  }

  function show(path, scroll = null) {
    const prev = files.get(current), was = current;
    if (prev && was !== path) prev.st = view.state;
    current = path;
    const f = files.get(path);
    emptyEl.hidden = !!f;
    host.hidden = !f;
    if (!f) { pathEl.textContent = "Nothing open"; stateEl.textContent = ""; lspEl.hidden = true; tabs(); buttons(); return; }
    if (was !== path) view.setState(f.st);
    pathEl.textContent = f.path;
    tabs();
    buttons();
    if (scroll != null) reveal(scroll);
    if (was !== path) { lspChip(f); lspSoon(f, 0); }
  }

  // scroll a line (0-based) into view, or the end of the file
  function reveal(line) {
    const doc = view.state.doc;
    const pos = line === "end" ? doc.length : doc.line(Math.max(1, Math.min(doc.lines, line + 1))).from;
    view.dispatch({ effects: CM.EditorView.scrollIntoView(pos, { y: line === "end" ? "end" : "center" }) });
  }

  function close(path) {
    const f = files.get(path);
    if (!f) return;
    if (dirty(f) && !confirm(`${path} has edits that aren't saved. Close it anyway?`)) return;
    const keys = [...files.keys()];
    files.delete(path);
    lspClose(f);
    if (current === path) {
      current = null;
      const next = keys[keys.indexOf(path) + 1] ?? keys[keys.indexOf(path) - 1];
      show(files.has(next) ? next : null);
    } else tabs();
  }

  function file(path) {
    let f = files.get(path);
    if (!f) {
      f = { path, base: "", eol: "\n", label: "", live: false, tool: null, stash: null, lsp: null };
      f.st = newState(f, "");
      files.set(path, f);
      // too many tabs: close the oldest one that has nothing unsaved (never the one showing)
      for (const [p, o] of files) {
        if (files.size <= MAX_TABS) break;
        if (p !== current && p !== path && !dirty(o)) { files.delete(p); lspClose(o); }
      }
    }
    return f;
  }

  buttons();

  // ---------------------------------------------------------------- the language server: errors and what names are
  // The whole text goes to the server half a second after you stop typing (the first sync also says whether there is
  // a server for the file at all); its errors and token kinds come back by polling: once a second, only for the file
  // showing, only while the code tab is on screen. What comes back is only used if the text is still what was sent:
  // anything older describes a document that no longer exists, and the next sync brings fresh ones.
  // f.lsp: the server's state for the file (lsp.rs state_for) plus sent (the text it has), ver, seq, tokVer, counts
  const QUIET = new Set(["none", "off"]);
  const autoStarts = {}; // server -> times started without being asked: a server that keeps dying waits for Restart
  function lspSoon(f, wait = 500) {
    if (!f || f.live || (f.lsp && QUIET.has(f.lsp.state))) return;
    clearTimeout(f.lspTimer);
    f.lspTimer = setTimeout(() => lspSync(f), wait);
  }
  async function lspSync(f) {
    if (!files.has(f.path) || f.live) return;
    const text = textOf(f);
    if (f.lsp?.sent === text && f.lsp.state === "ready") return;
    try {
      const st = await post("/api/lsp/sync", { path: f.path, text });
      f.lsp = { ...(f.lsp || {}), ...st };
      if (["ready", "starting", "stopped"].includes(st.state)) { f.lsp.sent = text; f.lsp.ver = (f.lsp.ver || 0) + 1; f.lsp.syncedAt = Date.now(); }
    } catch { /* the next change tries again */ }
    if (f.path === current) lspChip(f);
  }
  function lspClose(f) {
    clearTimeout(f.lspTimer);
    if (f.lsp && !QUIET.has(f.lsp.state)) post("/api/lsp/close", { path: f.path }).catch(() => {});
  }

  const plural = (n, w) => `${n} ${w}${n === 1 ? "" : "s"}`;
  function lspChip(f) {
    const l = f?.lsp;
    if (!l || QUIET.has(l.state)) { lspEl.hidden = true; return; }
    lspEl.hidden = false;
    let text = "", title = l.message || "", action = "";
    const c = l.counts;
    switch (l.state) {
      case "missing": text = `No error checking for ${l.what} yet`; action = `<button class="cv-btn cv-lsp-go" data-do="install">Get ${esc(l.name)}</button>`; break;
      case "installing": text = `Getting ${l.name}… ${l.progress ?? 0}%`; break;
      case "failed": text = `${l.name} didn't install`; action = `<button class="cv-btn cv-lsp-go" data-do="install">Try again</button>`; break;
      case "needs_setup":
        if (l.db_job?.state === "running") { text = "Unreal's build tool is writing the compile commands… (a minute or two)"; break; }
        text = l.db_job?.state === "failed" ? "Unreal's build tool couldn't write the compile commands" : "Unreal project: clangd needs its compile commands";
        title = l.db_job?.error || l.message;
        action = `<button class="cv-btn cv-lsp-go" data-do="unreal">${l.db_job?.state === "failed" ? "Try again" : "Make them"}</button>`;
        break;
      case "starting": text = `${l.name} starting…`; break;
      case "stopped":
        text = (autoStarts[l.server] || 0) > 3 ? `${l.name} keeps stopping` : `${l.name} starting…`;
        if ((autoStarts[l.server] || 0) > 3) { title = `Its log is in Lumilite's components folder: lsp\\${l.server}.log`; action = `<button class="cv-btn cv-lsp-go" data-do="restart">Restart</button>`; }
        break;
      case "ready": {
        const busy = l.message && l.message !== "ready" ? ` · ${l.message}` : "";
        text = !c ? `${l.name} · checking…${busy}` : c.error || c.warning
          ? [c.error && plural(c.error, "error"), c.warning && plural(c.warning, "warning")].filter(Boolean).join(", ") + busy
          : `No problems${busy}`;
        title = `${l.name} checks this file as you type.${c?.error || c?.warning ? " Hover an underline to read it." : ""}`;
        action = `<button class="cv-btn cv-lsp-go cv-lsp-small" data-do="restart" title="Restart ${esc(l.name)}">↻</button>`;
        break;
      }
      default: text = l.message || l.state;
    }
    lspEl.className = `cv-lsp ${l.state}${c?.error && l.state === "ready" ? " has-errors" : c?.warning && l.state === "ready" ? " has-warnings" : ""}`;
    lspEl.title = title;
    lspEl.innerHTML = `<span class="cv-lsp-text">${esc(text)}</span>${action}`;
  }
  lspEl.addEventListener("click", async (e) => {
    const b = e.target.closest(".cv-lsp-go");
    const f = files.get(current);
    if (!b || !f?.lsp) return;
    b.disabled = true;
    try {
      if (b.dataset.do === "install") await post("/api/lsp/install", { id: f.lsp.server });
      else if (b.dataset.do === "unreal") await post("/api/lsp/unreal-db", {});
      else if (b.dataset.do === "restart") {
        await post("/api/lsp/restart", { id: f.lsp.server });
        autoStarts[f.lsp.server] = 0;
        for (const o of files.values()) if (o.lsp?.server === f.lsp.server) Object.assign(o.lsp, { sent: null, seq: 0, counts: null });
      }
    } catch (err) { toast(err.message, 8000); }
    await lspPoll(true);
  });

  let polling = false;
  async function lspPoll(force = false) {
    const f = files.get(current);
    if (polling || !f?.lsp || QUIET.has(f.lsp.state) || f.live || (force !== true && el.offsetParent === null)) return;
    polling = true;
    try {
      const l = f.lsp;
      const st = await get(`/api/lsp/state?path=${encodeURIComponent(f.path)}`);
      const statusChanged = l.state === "ready" && st.message !== l.message;
      Object.assign(l, st);
      if (st.state === "stopped") {
        // installed, set up, or it stopped: start it again (a few times, then it waits for Restart)
        if ((autoStarts[l.server] = (autoStarts[l.server] || 0) + 1) <= 3) { l.sent = null; await lspSync(f); }
        lspChip(f);
        return;
      }
      if (st.state !== "ready") { if (st.state === "starting" && l.sent !== textOf(f)) lspSync(f); lspChip(f); return; }
      const text = textOf(f);
      if (l.sent !== text) { lspSoon(f); lspChip(f); return; }
      const d = await get(`/api/lsp/diagnostics?path=${encodeURIComponent(f.path)}`);
      if (d.seq !== l.seq && l.sent === textOf(f)) {
        l.seq = d.seq;
        const doc = stOf(f).doc;
        const diags = d.items.map((x) => {
          const from = posAt(doc, x.line, x.ch);
          let to = posAt(doc, x.end_line, x.end_ch);
          if (to <= from) to = Math.min(doc.lineAt(from).to, from + 1);
          return { from, to: Math.max(from, to), severity: x.severity, message: x.message, source: x.code ? `${x.source} ${x.code}` : x.source };
        });
        l.counts = { error: diags.filter((x) => x.severity === "error").length, warning: diags.filter((x) => x.severity === "warning").length };
        apply(f, CM.setDiagnostics(stOf(f), diags));
        l.tokVer = -1; // the errors changed: the server knows more now, so ask again what each name is
      }
      // what each name is, once the server has had the text a moment (or has finished loading the project since)
      if ((l.tokVer !== l.ver || statusChanged) && Date.now() - (l.syncedAt || 0) > 700) {
        const ver = l.ver;
        try {
          const t = await get(`/api/lsp/tokens?path=${encodeURIComponent(f.path)}`);
          if (l.ver === ver && l.sent === textOf(f)) {
            if (t.data?.length) apply(f, { effects: setSem.of(semDecos(stOf(f).doc, t)) });
            l.tokVer = ver;
          }
        } catch { /* still loading: next time */ }
      }
      lspChip(f);
    } catch { /* the server is restarting, or Lumilite is: next time */ }
    finally { polling = false; }
  }
  setInterval(lspPoll, 1000);

  // ---------------------------------------------------------------- saving and the buttons
  async function save() {
    const f = files.get(current);
    if (!f || f.live || !dirty(f)) return;
    const content = view.state.doc.toString();
    const onDisk = f.eol === "\r\n" ? content.replace(/\n/g, "\r\n") : content;
    btn.save.disabled = true;
    stateEl.textContent = "saving…";
    try {
      await post("/api/file/save", { path: f.path, content: onDisk });
      f.base = content;
      f.label = "saved";
      f.stash = null;
      mark(f, null);
      toast(`Saved ${f.path.split(/[\\/]/).pop()}`);
    } catch (e) {
      toast(e.message || "Couldn't save", 6000);
    } finally {
      btn.save.disabled = false;
      buttons();
    }
  }
  btn.save.addEventListener("click", save);
  btn.undo.addEventListener("click", () => { CM.undo(view); view.focus(); });
  btn.redo.addEventListener("click", () => { CM.redo(view); view.focus(); });
  btn.revert.addEventListener("click", () => {
    const f = files.get(current);
    if (f && confirm("Throw away your unsaved edits to this file?")) { setText(f, f.base, true); buttons(); }
  });
  btn.restore.addEventListener("click", () => {
    const f = files.get(current);
    if (!f?.stash || f.live) return;
    setText(f, f.stash, true);
    f.stash = null;
    toast("Your edits are back (not saved yet). Your AI's change is underneath: Undo shows it.", 6000);
    buttons();
  });

  // ---------------------------------------------------------------- Open: any file in the project
  const quick = $(".cv-quick"), quickIn = $(".cv-quick-in"), quickList = $(".cv-quick-list");
  let fileList = null, fileListAt = 0, picks = [], sel = 0;
  async function openQuick() {
    quick.hidden = false;
    quickIn.value = "";
    quickIn.focus();
    if (!fileList || Date.now() - fileListAt > 30000) {
      quickList.innerHTML = `<li class="cv-quick-note">Listing the project's files…</li>`;
      try { fileList = (await get("/api/files")).files; fileListAt = Date.now(); } catch (e) { fileList = []; toast(e.message, 5000); }
    }
    filter();
  }
  function filter() {
    const words = quickIn.value.toLowerCase().split(/[\s/\\]+/).filter(Boolean);
    const score = (p) => { const l = p.toLowerCase(), name = l.split("/").pop(); return (words.every((w) => name.includes(w)) ? 0 : 1) + l.length / 1000; };
    picks = (fileList || []).filter((p) => { const l = p.toLowerCase(); return words.every((w) => l.includes(w)); })
      .sort((a, b) => score(a) - score(b)).slice(0, 60);
    sel = 0;
    drawPicks();
  }
  function drawPicks() {
    quickList.innerHTML = picks.length ? "" : `<li class="cv-quick-note">${fileList?.length ? "No file matches." : "No workspace open, or it's empty."}</li>`;
    picks.forEach((p, i) => {
      const li = document.createElement("li");
      li.className = i === sel ? "on" : "";
      const cut = p.lastIndexOf("/");
      li.innerHTML = `<b>${esc(p.slice(cut + 1))}</b> <span>${esc(cut > 0 ? p.slice(0, cut) : "")}</span>`;
      li.addEventListener("mousedown", (e) => { e.preventDefault(); pick(p); });
      quickList.appendChild(li);
    });
    quickList.children[sel]?.scrollIntoView({ block: "nearest" });
  }
  function hideQuick() { quick.hidden = true; }
  async function pick(p) {
    hideQuick();
    await open(p);
  }
  quickIn.addEventListener("input", filter);
  quickIn.addEventListener("blur", () => setTimeout(hideQuick, 120));
  quickIn.addEventListener("keydown", (e) => {
    if (e.key === "ArrowDown") { sel = Math.min(picks.length - 1, sel + 1); drawPicks(); e.preventDefault(); }
    else if (e.key === "ArrowUp") { sel = Math.max(0, sel - 1); drawPicks(); e.preventDefault(); }
    else if (e.key === "Enter" && picks[sel]) { pick(picks[sel]); e.preventDefault(); }
    else if (e.key === "Escape") { hideQuick(); view.focus(); }
  });
  btn.open.addEventListener("click", openQuick);
  el.addEventListener("keydown", (e) => { if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "p" && !quick.contains(e.target)) { e.preventDefault(); openQuick(); } });

  async function open(path, line = null) {
    let f = files.get(path);
    if (!f) {
      let content;
      try { content = (await get(`/api/file?path=${encodeURIComponent(path)}`)).content; } catch (e) { toast(e.message, 6000); return; }
      f = file(path);
      f.eol = eolOf(content);
      f.base = norm(content);
      f.st = newState(f, f.base);
      f.label = "opened";
    }
    show(path, line ?? 0);
    view.focus();
  }

  // ---------------------------------------------------------------- what the AI is doing
  // live updates come many times a second: the latest one is applied once per frame
  let pendingLive = null;
  function flushLive() {
    frame = 0;
    const p = pendingLive;
    pendingLive = null;
    if (!p) return;
    setText(p.f, p.text);
    mark(p.f, p.mark);
    if (p.f.path === current) reveal(p.f.tool === "write_file" ? "end" : p.mark ? p.mark.from : 0);
  }

  // files changed on disk from outside the editor (an Undo in the chat): reload the open ones you haven't edited
  async function refresh(paths) {
    const same = (a, b) => a.replace(/\\/g, "/").toLowerCase() === b.replace(/\\/g, "/").toLowerCase();
    for (const p of paths || []) {
      const f = [...files.values()].find((x) => same(x.path, p));
      if (!f || f.live || dirty(f)) continue;
      try {
        const c = (await get(`/api/file?path=${encodeURIComponent(f.path)}`)).content;
        f.eol = eolOf(c);
        setText(f, norm(c));
        f.base = norm(c);
        f.label = "put back";
      } catch {
        f.label = "deleted";
      }
      mark(f, null);
    }
    if (current) { tabs(); buttons(); }
  }

  return {
    open,
    refresh,
    event(ev) {
      if (!ev.path) return;
      const existed = files.has(ev.path);
      const f = file(ev.path);
      // the AI is about to change (or has changed) a file with unsaved edits here: keep them to put back
      if (ev.phase !== "read" && existed && dirty(f) && !f.stash) {
        f.stash = textOf(f);
        toast(`Your AI is changing ${f.path.split(/[\\/]/).pop()}, which had unsaved edits. "Restore my edits" puts them back.`, 8000);
      }
      if (ev.content != null) f.eol = eolOf(ev.content);
      const evText = ev.content == null ? null : norm(ev.content);
      if (ev.phase === "open") {
        f.base = evText ?? "";
        f.live = true;
        f.tool = ev.tool;
        setText(f, f.base);
        mark(f, null);
        setReadOnly(f, true);
        f.label = ev.content == null ? "new file · being written" : "being changed";
      } else if (ev.phase === "live") {
        if (!f.live) { f.live = true; setReadOnly(f, true); }
        f.tool = ev.tool;
        if (ev.tool === "write_file") {
          pendingLive = { f, text: evText ?? "", mark: null };
          f.label = `being written · ${lines(ev.content).length} lines so far`;
        } else {
          // edit_file: the old text, once it's all there, is swapped for what the new text is so far
          const old = norm(ev.old_text);
          const at = ev.old_complete && old ? f.base.indexOf(old) : -1;
          if (at >= 0) {
            const nt = norm(ev.new_text);
            const from = lines(f.base.slice(0, at)).length - 1;
            pendingLive = { f, text: f.base.slice(0, at) + nt + f.base.slice(at + old.length), mark: { from, to: from + lines(nt).length, removed: lines(old) } };
          }
          f.label = "being changed";
        }
      } else if (ev.phase === "done" || ev.phase === "read") {
        if (pendingLive?.f === f) pendingLive = null;
        const wasLive = f.live;
        if (wasLive) { f.live = false; setReadOnly(f, false); }
        if (ev.phase === "done") {
          const before = f.base;
          if (evText != null) setText(f, evText);
          const r = changedRange(before, textOf(f));
          mark(f, r);
          fileChanged(f.path, Math.max(0, r.to - r.from), r.removed.length, !before);
          f.base = textOf(f);
          f.label = "changed just now";
        } else if (!dirty(f) || !existed) {
          // a read never overwrites what you're typing
          if (evText != null) { setText(f, evText); f.base = evText; }
          mark(f, null);
          f.label = "read just now";
        }
      }
      onActivity?.({ path: f.path, state: f.label });
      const switching = current !== ev.path;
      if (ev.phase === "live") {
        if (switching) show(ev.path);
        if (!frame) frame = requestAnimationFrame(flushLive);
        buttons();
        return;
      }
      show(ev.path, ev.phase === "done" ? markLine(f) : ev.phase === "read" ? Math.max(0, (ev.start_line || 1) - 1) : null);
    },
    // the step running now, at the top (a twin of the chat's bubble: update and finish go to both)
    activity(opts) {
      strip.replaceChildren();
      strip.hidden = false;
      const t = startTask(strip, opts);
      running = t;
      return {
        update: (u) => t.update(u),
        restart: () => t.restart(),
        finish: (f) => {
          t.finish(f);
          // it stays a moment so a quick step is seen, then makes way (unless the next has already replaced it)
          setTimeout(() => { if (running === t) { strip.replaceChildren(); strip.hidden = true; running = null; } }, 1500);
        },
      };
    },
    // a new turn: a fresh list (a replayed turn rebuilds its own)
    turnStart() {
      turnEl.replaceChildren();
      changes.clear();
      counted();
      strip.replaceChildren();
      strip.hidden = true;
    },
    commandStart(label) {
      outEl.textContent = `> ${label}\n`;
      outLen = outEl.textContent.length;
      streamed = false;
      follow = true;
      outState.textContent = "· running";
      outState.className = "cv-out-state running";
      showDock();
      if (!folded) setPane("out");
    },
    commandOutput(text, cut) {
      if (outLen > OUT_MAX) return;
      const add = String(text).replace(/\r\n/g, "\n") + (cut ? "\n… (the rest comes with the result)\n" : "");
      outEl.append(document.createTextNode(add));
      outLen += add.length;
      streamed = true;
      if (follow) outEl.scrollTop = outEl.scrollHeight;
    },
    commandEnd({ ok, ms, result, output }) {
      outState.textContent = ok ? `· finished${ms != null ? ` in ${fmtDuration(ms)}` : ""}` : "· failed";
      outState.className = `cv-out-state ${ok ? "ok" : "bad"}`;
      // nothing streamed (a quick command, or an older server): the result is the output
      if (!streamed && output) outEl.append(document.createTextNode(String(output)));
      const label = outEl.firstChild?.textContent?.replace(/^> /, "").trim() || "command";
      row({ icon: ok ? "▶" : "✗", text: label.slice(0, 140), sub: `${result || ""}${ms != null ? ` · ${fmtDuration(ms)}` : ""}`, ok,
        detailText: output ? String(output) : "" });
      setTimeout(() => { if (!folded && outState.classList.contains(ok ? "ok" : "bad")) setPane("turn"); }, 2500);
    },
    // any other finished step (reads, searches, git ...); file changes come from the "done" code events
    logTool({ name, label, ok, ms, result }) {
      if (["write_file", "edit_file"].includes(name) && ok) return;
      row({ icon: ok ? "·" : "✗", text: [label.label, label.detail].filter(Boolean).join(": ").slice(0, 140),
        sub: `${ok ? "" : result || "failed"}${ms != null ? `${ok ? "" : " · "}${fmtDuration(ms)}` : ""}`, ok });
    },
    clear() {
      files.clear();
      current = null;
      pendingLive = null;
      show(null);
    },
  };

  function markLine(f) {
    // the first changed line, from the marks on the file
    let first = null;
    stOf(f).field(markField).between(0, stOf(f).doc.length, (from) => { if (first == null) first = from; return false; });
    return first == null ? 0 : stOf(f).doc.lineAt(first).number - 1;
  }
}
