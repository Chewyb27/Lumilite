// Settings -> Connections: programs whose tools the companion can use, over MCP (src/mcp.rs). Unreal Engine is a
// one-click preset; any other MCP server with an http(s) address can be added by hand.

import { get, post, esc, toast } from "./api.js";
import { app } from "./app.js";

const q = (el, s) => el.querySelector(s);
const qa = (el, s) => [...el.querySelectorAll(s)];
const nm = () => esc(app.state?.settings?.name || "your AI");

const cleanId = (s) => s.toLowerCase().replace(/[^a-z0-9_-]/g, "_").replace(/^_+|_+$/g, "").slice(0, 20);

export function connectionsForm(el, st) {
  let s = st.settings;
  let servers = structuredClone(s.mcp?.servers || []);
  let presets = [];
  let status = {}; // id -> {ok, tools, error}
  let checking = false;

  async function save() {
    try {
      s = (await post("/api/settings", { mcp: { servers } })).settings;
      return true;
    } catch (e) {
      toast(e.message, 7000);
      return false;
    }
  }

  async function test() {
    checking = true;
    render();
    try {
      const r = await get("/api/mcp");
      presets = r.presets || presets;
      status = Object.fromEntries((r.servers || []).map((x) => [x.id, x]));
    } catch (e) { toast(e.message); }
    checking = false;
    render();
  }

  function toolsTable(srv, info) {
    if (!info?.ok || !info.tools?.length) return "";
    return `<details style="margin-top:6px"><summary>${info.tools.length} tool${info.tools.length === 1 ? "" : "s"}: what ${nm()} may do without asking</summary>
      <table class="policies">${info.tools.map((t) => {
        const pol = s.approvals?.[t.full] || t.default;
        return `<tr><td style="white-space:nowrap"><code>${esc(t.name)}</code></td><td class="hint">${esc(t.description)}</td><td><select data-tool="${esc(t.full)}">
          ${["allow", "ask", "deny"].map((p) => `<option${p === pol ? " selected" : ""}>${p}</option>`).join("")}</select></td></tr>`;
      }).join("")}</table></details>`;
  }

  function statusLine(srv) {
    if (!srv.enabled) return `<span class="hint">Off.</span>`;
    const info = status[cleanId(srv.id)];
    if (checking) return `<span class="hint">Checking…</span>`;
    if (!info) return `<span class="hint">Not checked yet.</span>`;
    if (info.ok) return `<span class="ok-text">Connected</span> <span class="hint">· ${info.tools.length} tools</span>`;
    return `<span class="hint">Not reachable: ${esc(info.error)}</span>`;
  }

  function render() {
    const have = new Set(servers.map((x) => cleanId(x.id)));
    const missing = presets.filter((p) => !have.has(p.id));
    el.innerHTML = `
      <h3>Connections</h3>
      <p class="lead">Other programs on this PC can lend ${nm()} their tools through MCP (the Model Context Protocol). A program
        that isn't running is simply left out until it is. Each tool asks before it runs unless the program marks it as
        read-only; you can change that per tool below.</p>
      <div class="list">${servers.map((srv, i) => {
        const preset = presets.find((p) => p.id === cleanId(srv.id));
        return `<div class="item" data-i="${i}"><div class="grow">
          <div class="row"><label class="row"><input type="checkbox" class="c-on" ${srv.enabled ? "checked" : ""}> <b>${esc(srv.name || srv.id)}</b></label>
            <div class="spacer"></div>${statusLine(srv)}</div>
          <div class="grid2" style="margin-top:6px">
            <label class="field"><span>Name</span><input type="text" class="c-name" value="${esc(srv.name || "")}" maxlength="40"></label>
            <label class="field"><span>Address</span><input type="text" class="c-url" value="${esc(srv.url || "")}" placeholder="http://127.0.0.1:8000/mcp"></label>
          </div>
          <div class="meta">Tools appear to ${nm()} as <code>mcp__${esc(cleanId(srv.id))}__…</code></div>
          ${preset?.help ? `<p class="hint">${esc(preset.help)}</p>` : ""}
          ${toolsTable(srv, status[cleanId(srv.id)])}
        </div><button class="danger c-del" title="Remove">✕</button></div>`;
      }).join("") || '<p class="hint">No connections yet.</p>'}</div>
      <div class="row" style="margin-top:8px">
        ${missing.map((p) => `<button class="primary c-preset" data-id="${esc(p.id)}">+ ${esc(p.name)}</button>`).join("")}
        <button class="c-add">+ Another MCP server</button>
        <div class="spacer"></div>
        <button class="c-test" ${checking ? "disabled" : ""}>Check connections</button>
      </div>
      <p class="hint">Plain <code>http://</code> works only for programs on this PC; anything else needs <code>https://</code>.
        Servers that need a sign-in or that start as a command (stdio) aren't supported yet.</p>`;

    qa(el, ".item[data-i]").forEach((row) => {
      const i = +row.dataset.i;
      q(row, ".c-on").addEventListener("change", async (e) => {
        servers[i].enabled = e.target.checked;
        if (await save()) test(); else render();
      });
      const field = (cls, key) => q(row, cls).addEventListener("change", async (e) => {
        servers[i][key] = e.target.value.trim();
        if (await save()) test();
      });
      field(".c-name", "name");
      field(".c-url", "url");
      q(row, ".c-del").addEventListener("click", async () => {
        if (!confirm(`Remove ${servers[i].name || servers[i].id}?`)) return;
        servers.splice(i, 1);
        await save();
        render();
      });
      qa(row, "select[data-tool]").forEach((sel) => sel.addEventListener("change", async () => {
        try { s = (await post("/api/settings", { approvals: { ...(s.approvals || {}), [sel.dataset.tool]: sel.value } })).settings; }
        catch (e) { toast(e.message); }
      }));
    });
    qa(el, ".c-preset").forEach((b) => b.addEventListener("click", async () => {
      const p = presets.find((x) => x.id === b.dataset.id);
      const { help, ...entry } = p;
      servers.push(entry);
      if (await save()) test(); else { servers.pop(); render(); }
    }));
    q(el, ".c-add").addEventListener("click", async () => {
      const name = prompt("A short name for it (e.g. Blender):");
      if (!name) return;
      const url = prompt("Its MCP address (e.g. http://127.0.0.1:9000/mcp):");
      if (!url) return;
      let id = cleanId(name) || "server";
      for (let n = 2; servers.some((x) => cleanId(x.id) === id); n++) id = `${cleanId(name).slice(0, 17)}_${n}`;
      servers.push({ id, name: name.trim(), transport: "http", url: url.trim(), enabled: true, read_only: [], hint: "" });
      if (await save()) test(); else { servers.pop(); render(); }
    });
    q(el, ".c-test").addEventListener("click", test);
  }

  render();
  test();
  return {};
}
