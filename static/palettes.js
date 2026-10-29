// Palettes: one set of colours drives the whole UI (CSS variables), the room (grid + visualizer) and the mind map.
// "Lumi" is Lumi's own colours, exactly -- the mind map gets no overrides at all for it.

export const PRESETS = {
  lumi:    { name: "Lumi",    bg: "#080b10", panel: "#0f141b", text: "#e6edf3", accent: "#42bbff", accent2: "#4fe3cf", warm: "#ffc94d", ok: "#4fd67a", danger: "#ff6b6b" },
  ember:   { name: "Ember",   bg: "#0d0907", panel: "#17110d", text: "#f3e9e2", accent: "#ff8a3d", accent2: "#ffc46b", warm: "#ffd166", ok: "#9bd65f", danger: "#ff5d5d" },
  orchid:  { name: "Orchid",  bg: "#0b0810", panel: "#141020", text: "#ece6f5", accent: "#c08bff", accent2: "#ff8fd0", warm: "#ffd27a", ok: "#7be0a8", danger: "#ff6b8b" },
  moss:    { name: "Moss",    bg: "#070c09", panel: "#0e1611", text: "#e3efe6", accent: "#5fe39a", accent2: "#c6f06b", warm: "#f5d36a", ok: "#7fe3c0", danger: "#ff7468" },
  aurora:  { name: "Aurora",  bg: "#060a12", panel: "#0d1422", text: "#e4ecff", accent: "#7aa2ff", accent2: "#5ff0d0", warm: "#ffb86b", ok: "#6fe8b0", danger: "#ff6b8b" },
};

const hexNum = (h) => parseInt(String(h).replace("#", ""), 16);
function rgb(h) { const n = hexNum(h); return [(n >> 16) & 255, (n >> 8) & 255, n & 255]; }
function hex([r, g, b]) { return "#" + [r, g, b].map((v) => Math.round(Math.max(0, Math.min(255, v))).toString(16).padStart(2, "0")).join(""); }
export function mix(a, b, t) { const x = rgb(a), y = rgb(b); return hex(x.map((v, i) => v + (y[i] - v) * t)); }
function hue(h) {
  const [r, g, b] = rgb(h).map((v) => v / 255);
  const max = Math.max(r, g, b), min = Math.min(r, g, b), d = max - min;
  if (!d) return 0;
  const k = max === r ? ((g - b) / d) % 6 : max === g ? (b - r) / d + 2 : (r - g) / d + 4;
  return ((k * 60 + 360) % 360) / 360;
}

export function resolve(settings) {
  const id = settings.palette || "lumi";
  const p = PRESETS[id] || (settings.custom_palettes || {})[id] || PRESETS.lumi;
  return { id, ...PRESETS.lumi, ...p };
}

// Every UI surface reads these.
export function applyCss(p) {
  const r = document.documentElement.style;
  const set = (k, v) => r.setProperty(k, v);
  set("--bg", p.bg); set("--panel", p.panel); set("--panel-2", mix(p.panel, p.text, 0.06));
  set("--line", mix(p.panel, p.text, 0.14)); set("--text", p.text); set("--muted", mix(p.text, p.bg, 0.42));
  set("--accent", p.accent); set("--accent-2", p.accent2); set("--warm", p.warm); set("--ok", p.ok);
  set("--danger", p.danger); set("--accent-soft", mix(p.panel, p.accent, 0.22));
  set("--accent-ink", mix(p.accent, "#ffffff", 0.75));
}

// The room: Lumi's grid/visualizer state colours (grey idle, blue thinking, gold ripple, green done), from the palette.
export function roomColors(p) {
  return { bg: p.bg, idle: mix(p.bg, p.text, 0.28), thinking: p.accent, ripple: p.warm, done: p.ok };
}

// The mind map's PALETTE overrides (see mind_map.js). None for the Lumi palette: the map keeps Lumi's own colours exactly.
export function mindPalette(p) {
  if (p.id === "lumi") return {};
  const a = p.accent, b = p.accent2, w = "#ffffff";
  return {
    bg: hexNum(p.bg),
    store: { memory: hexNum(mix(a, w, 0.9)), journal: hexNum(mix(a, w, 0.4)), thought: hexNum(mix(b, w, 0.6)),
             idea: hexNum(b), conversation: hexNum(a) },
    kb: [hue(a), 0.035, 0.9, 0.65], trait: hexNum(mix(a, w, 0.88)), lattice: 0xffffff, self: hexNum(a),
    proc: hexNum(b), recall: 0xffffff, assoc: hexNum(mix(a, w, 0.6)),
    label: `rgba(${rgb(mix(a, w, 0.65)).join(",")},.82)`,
  };
}
