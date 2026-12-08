// The code tab's editor (static/code_view.js), bundled into one file: static/vendor/codemirror/codemirror.js.
// Rebuild after changing this or upgrading: npm install && node build.mjs

export { EditorView, ViewPlugin, MatchDecorator, keymap, lineNumbers, highlightActiveLine, highlightActiveLineGutter, drawSelection, Decoration, WidgetType,
  highlightSpecialChars, rectangularSelection, crosshairCursor } from "@codemirror/view";
export { EditorState, Compartment, StateField, StateEffect, RangeSetBuilder, Transaction } from "@codemirror/state";
export { history, historyKeymap, defaultKeymap, indentWithTab, undo, redo, undoDepth, redoDepth } from "@codemirror/commands";
export { searchKeymap, highlightSelectionMatches, openSearchPanel } from "@codemirror/search";
export { closeBrackets, closeBracketsKeymap } from "@codemirror/autocomplete";
export { syntaxHighlighting, HighlightStyle, bracketMatching, foldGutter, foldKeymap, indentOnInput, indentUnit } from "@codemirror/language";
export { tags } from "@lezer/highlight";
export { setDiagnostics, lintGutter, forEachDiagnostic } from "@codemirror/lint";

import { StreamLanguage, syntaxTree } from "@codemirror/language";
import { EditorView, ViewPlugin, MatchDecorator, Decoration } from "@codemirror/view";

// C and C++ name their own types (Unreal's FVector, AActor, UObject, int32...), which the grammar alone can't tell
// from other names: colour names that follow Unreal's type naming, outside comments and strings.
const UE_TYPE = /\b(?:[UAFESTI][A-Z](?=[A-Za-z0-9_]*[a-z])[A-Za-z0-9_]*|u?int(?:8|16|32|64)|TCHAR|SIZE_T|ANSICHAR|WIDECHAR|UTF8CHAR)\b/g;
const typeMark = Decoration.mark({ class: "cm-ue-type" });
const typeMatcher = new MatchDecorator({
  regexp: UE_TYPE,
  decorate(add, from, to, _m, view) {
    const node = syntaxTree(view.state).resolveInner(from, 1);
    if (!/Comment|String|Char|Literal|Preproc/.test(node.name)) add(from, to, typeMark);
  },
});
const cppTypes = ViewPlugin.fromClass(class {
  constructor(view) { this.decorations = typeMatcher.createDeco(view); }
  update(u) { this.decorations = typeMatcher.updateDeco(u, this.decorations); }
}, { decorations: (v) => v.decorations });
import { javascript } from "@codemirror/lang-javascript";
import { rust } from "@codemirror/lang-rust";
import { python } from "@codemirror/lang-python";
import { cpp } from "@codemirror/lang-cpp";
import { java } from "@codemirror/lang-java";
import { json } from "@codemirror/lang-json";
import { html } from "@codemirror/lang-html";
import { css } from "@codemirror/lang-css";
import { markdown } from "@codemirror/lang-markdown";
import { xml } from "@codemirror/lang-xml";
import { yaml } from "@codemirror/lang-yaml";
import { powerShell } from "@codemirror/legacy-modes/mode/powershell";
import { shell } from "@codemirror/legacy-modes/mode/shell";
import { toml } from "@codemirror/legacy-modes/mode/toml";
import { csharp, kotlin, dart } from "@codemirror/legacy-modes/mode/clike";
import { properties } from "@codemirror/legacy-modes/mode/properties";
import { lua } from "@codemirror/legacy-modes/mode/lua";
import { go } from "@codemirror/legacy-modes/mode/go";
import { sql } from "@codemirror/legacy-modes/mode/sql";
import { cmake } from "@codemirror/legacy-modes/mode/cmake";

const legacy = (m) => () => StreamLanguage.define(m);
const BY_EXT = {
  js: () => javascript(), mjs: () => javascript(), cjs: () => javascript(), jsx: () => javascript({ jsx: true }),
  ts: () => javascript({ typescript: true }), mts: () => javascript({ typescript: true }), tsx: () => javascript({ typescript: true, jsx: true }),
  rs: () => rust(), py: () => python(), pyw: () => python(), pyi: () => python(),
  c: () => [cpp(), cppTypes], h: () => [cpp(), cppTypes], cc: () => [cpp(), cppTypes], cpp: () => [cpp(), cppTypes], cxx: () => [cpp(), cppTypes],
  hpp: () => [cpp(), cppTypes], hh: () => [cpp(), cppTypes], hxx: () => [cpp(), cppTypes], inl: () => [cpp(), cppTypes], ino: () => [cpp(), cppTypes],
  usf: () => cpp(), ush: () => cpp(), hlsl: () => cpp(), glsl: () => cpp(), shader: () => cpp(),
  java: () => java(), json: () => json(), jsonc: () => json(), uproject: () => json(), uplugin: () => json(),
  html: () => html(), htm: () => html(), vue: () => html(), svelte: () => html(), css: () => css(), scss: () => css(),
  md: () => markdown(), markdown: () => markdown(), xml: () => xml(), svg: () => xml(), csproj: () => xml(), xaml: () => xml(),
  yml: () => yaml(), yaml: () => yaml(),
  ps1: legacy(powerShell), psm1: legacy(powerShell), psd1: legacy(powerShell),
  sh: legacy(shell), bash: legacy(shell), zsh: legacy(shell), bat: legacy(shell), cmd: legacy(shell),
  toml: legacy(toml), cs: legacy(csharp), csx: legacy(csharp), kt: legacy(kotlin), dart: legacy(dart),
  ini: legacy(properties), cfg: legacy(properties), properties: legacy(properties), env: legacy(properties),
  lua: legacy(lua), go: legacy(go), sql: legacy(sql), cmake: legacy(cmake),
};
const BY_NAME = { "cmakelists.txt": legacy(cmake), dockerfile: legacy(shell), makefile: legacy(shell), ".gitignore": legacy(properties) };

/// The language support for a file, from its name; null for plain text.
export function languageFor(path) {
  const name = String(path || "").split(/[\\/]/).pop().toLowerCase();
  const f = BY_NAME[name] || BY_EXT[name.includes(".") ? name.split(".").pop() : ""];
  try { return f ? f() : null; } catch { return null; }
}
