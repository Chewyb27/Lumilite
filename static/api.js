// Talking to the local server. Every /api call carries this window's token (handed over in the URL fragment at
// launch, then moved out of the address bar); see luminite/server.py for why.

let token = "";
const m = location.hash.match(/[#&]t=([^&]+)/);
if (m) {
  token = decodeURIComponent(m[1]);
  try { sessionStorage.setItem("lumilite-token", token); } catch { /* storage off: fine for this session */ }
  history.replaceState(null, "", location.pathname);
} else {
  try { token = sessionStorage.getItem("lumilite-token") || ""; } catch { /* none */ }
}

export class ApiError extends Error {}

export async function api(path, { method = "GET", body, raw = false, signal } = {}) {
  const headers = { "X-LumiNite-Token": token };
  let payload = body;
  if (body !== undefined && !(body instanceof Blob) && !(body instanceof ArrayBuffer)) {
    headers["Content-Type"] = "application/json";
    payload = JSON.stringify(body);
  }
  const r = await fetch(path, { method, headers, body: payload, signal, cache: "no-store" });
  if (raw) return r;
  let data = null;
  try { data = await r.json(); } catch { /* empty */ }
  if (!r.ok) throw new ApiError((data && (data.detail || data.error)) || `HTTP ${r.status}`);
  return data;
}

export const get = (p) => api(p);
export const post = (p, body = {}) => api(p, { method: "POST", body });

// A request that answers with server-sent events (POST with a body, GET without); calls onEvent for each one.
export async function stream(path, body, onEvent, signal) {
  const r = await api(path, { method: body === undefined ? "GET" : "POST", body, raw: true, signal });
  if (!r.ok) {
    let msg = `HTTP ${r.status}`;
    try { const d = await r.json(); msg = d.detail || d.error || msg; } catch { /* */ }
    throw new ApiError(msg);
  }
  const reader = r.body.getReader();
  const dec = new TextDecoder();
  let buf = "";
  for (;;) {
    const { value, done } = await reader.read();
    if (done) break;
    buf += dec.decode(value, { stream: true });
    let i;
    while ((i = buf.indexOf("\n\n")) >= 0) {
      const chunk = buf.slice(0, i);
      buf = buf.slice(i + 2);
      if (chunk.startsWith("data: ")) {
        try { onEvent(JSON.parse(chunk.slice(6))); } catch { /* malformed line */ }
      }
    }
  }
}

export function hasToken() { return !!token; }

/** Can this page talk to the server? With a token, yes. Without one it may still be framed behind something that adds
 *  the token itself (Lumi's Agent mode, through its login-checked proxy): the server's answer decides. */
export async function canTalk() {
  if (token) return true;
  try { return (await fetch("/api/state", { cache: "no-store" })).ok; } catch { return false; }
}

export function esc(s) {
  return String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
}

export function toast(text, ms = 3200) {
  const el = document.querySelector(".toast");
  el.textContent = text;
  el.hidden = false;
  clearTimeout(toast._t);
  toast._t = setTimeout(() => { el.hidden = true; }, ms);
}
