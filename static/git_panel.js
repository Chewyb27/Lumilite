// The Git window (the Git button in the top bar): your own git for your repositories, like Lumi's. Changes, History,
// Branches, Stashes, Tags, Remotes & sync, Repositories. Everything goes to POST /api/gitui (src/git_ui.rs); a failure
// that has a known way out comes back with buttons for it (stash and retry, merge or rebase, continue or abort...).
// This is you acting, so your AI's git freedom level doesn't apply here (that's in Settings -> Git).

import { post, esc, toast } from "./api.js";

const $ = (s, r = document) => r.querySelector(s);
const TABS = [["changes", "📝", "Changes"], ["history", "🕘", "History"], ["branches", "🌿", "Branches"], ["stashes", "📦", "Stashes"],
  ["tags", "🏷", "Tags"], ["remotes", "🔄", "Remotes & sync"], ["repos", "📁", "Repositories"]];
let win = null, repo = "", tab = "changes", st = null, opts = {}, logSkip = 0;

async function git(action, args = {}, { quiet = false } = {}) {
  const r = await post("/api/gitui", { action, repo, ...args });
  if (r.error) {
    if (!quiet) showError(r, action, args);
    throw Object.assign(new Error(r.error), { handled: true });
  }
  return r;
}
const run = (fn) => async (...a) => { try { await fn(...a); } catch (e) { if (!e.handled) toast(e.message); } };

function banner(text, kind = "ok") {
  const b = $(".gw-msg", win);
  b.innerHTML = text ? `<div class="gw-banner ${kind}">${esc(text)}</div>` : "";
}
function showError(r, action, args) {
  const b = $(".gw-msg", win);
  b.innerHTML = `<div class="gw-banner bad"><pre>${esc(r.error)}</pre><div class="row"></div></div>`;
  const row = $(".row", b);
  for (const rec of r.recovery || []) {
    const btn = document.createElement("button");
    btn.textContent = rec.label;
    btn.addEventListener("click", run(async () => {
      if (rec.action === "open_identity") { show("repos"); return; }
      if (rec.action === "force_push" && !confirm("Force push overwrites the branch on the remote with yours. Go ahead?")) return;
      if (rec.action === "force_delete_branch") { await git("delete_branch", { name: rec.arg, force: true }); }
      else if (rec.action === "stash") { await git("stash", { message: "Stashed to retry" }); await git(action, args); }
      else await git(rec.action);
      banner("Done.");
      await refresh();
    }));
    row.appendChild(btn);
  }
}

const fileState = (f) => f.conflicted ? "conflict" : f.untracked ? "new" : ({ M: "modified", A: "added", D: "deleted", R: "renamed", C: "copied", T: "type" }[f.staged ? f.index : f.worktree] || "changed");
function diffHtml(text) {
  return esc(text || "(no difference)").split("\n").map((l) => l.startsWith("+") && !l.startsWith("+++") ? `<span class="add">${l}</span>`
    : l.startsWith("-") && !l.startsWith("---") ? `<span class="del">${l}</span>` : l.startsWith("@@") ? `<span class="hunk">${l}</span>` : l).join("\n");
}

async function refresh() {
  if (!repo) { show("repos"); return; }
  try { st = await git("status", {}, { quiet: true }); } catch (e) { st = null; banner(e.message, "bad"); show("repos"); return; }
  $(".gw-branch", win).textContent = st.detached ? "detached HEAD" : `${st.branch}${st.upstream ? ` → ${st.upstream}` : ""}${st.ahead ? ` ↑${st.ahead}` : ""}${st.behind ? ` ↓${st.behind}` : ""}`;
  $(".gw-count-changes", win).textContent = st.files.length || "";
  $(".gw-count-stashes", win).textContent = st.stash_count || "";
  if (st.operation) banner(`A ${st.operation} is in progress. Resolve the conflicts, stage them, then Continue (or Abort).`, "warn");
  await render();
}

async function render() {
  const pane = $(".gw-pane", win);
  win.querySelectorAll(".gw-nav button").forEach((b) => b.classList.toggle("on", b.dataset.tab === tab));
  const view = VIEWS[tab];
  if (!view) return;
  pane.innerHTML = "";
  await view(pane);
}

function show(t) { tab = t; logSkip = 0; render().catch((e) => toast(e.message)); }

const VIEWS = {
  async changes(el) {
    if (!st) return;
    const staged = st.files.filter((f) => f.staged), unstaged = st.files.filter((f) => f.unstaged || f.conflicted);
    const row = (f, isStaged) => `<div class="gw-file" data-path="${esc(f.path)}" data-staged="${isStaged}">
      <span class="gw-state ${fileState(f)}">${fileState(f)}</span><span class="gw-path">${esc(f.path)}</span>
      <span class="gw-acts">${isStaged ? '<button data-a="unstage">Unstage</button>' : `<button data-a="discard" class="danger">Discard</button><button data-a="stage">Stage</button>`}</span></div>`;
    el.innerHTML = `
      ${st.operation ? `<div class="row"><button data-op="continue" class="primary">I resolved it -- continue</button><button data-op="abort" class="danger">Abort ${esc(st.operation)}</button></div>` : ""}
      <h4>Staged <span class="hint">(${staged.length}) -- what the next commit will contain</span></h4>
      <div class="gw-list">${staged.map((f) => row(f, true)).join("") || '<p class="hint">Nothing staged.</p>'}</div>
      <div class="row"><button class="unstage-all" ${staged.length ? "" : "disabled"}>Unstage all</button></div>
      <h4>Not staged <span class="hint">(${unstaged.length})</span></h4>
      <div class="gw-list">${unstaged.map((f) => row(f, false)).join("") || '<p class="hint">Working tree clean.</p>'}</div>
      <div class="row"><button class="danger discard-all" ${unstaged.length ? "" : "disabled"}>Discard all</button><button class="stash-all" ${unstaged.length ? "" : "disabled"}>Stash all</button><button class="stage-all" ${unstaged.length ? "" : "disabled"}>Stage all</button></div>
      <div class="gw-diff-wrap" hidden><h4>Diff <span class="gw-mono gw-diff-title"></span></h4><pre class="gw-diff"></pre></div>
      <h4>Commit</h4>
      <textarea class="gw-msgbox" rows="3" placeholder="Summary line&#10;&#10;Optional longer description"></textarea>
      <label class="row"><input type="checkbox" class="gw-amend"> Amend the last commit (don't amend one you've already pushed)</label>
      <div class="row"><button class="organize" title="Ask your AI to rework the staged changes so they apply cleanly on top of recent commits">✨ AI Organize</button><div class="spacer"></div>
        <button class="commit-push">Commit &amp; push</button><button class="primary commit">Commit</button></div>`;
    el.querySelectorAll(".gw-file").forEach((r) => {
      const path = r.dataset.path, isStaged = r.dataset.staged === "true";
      r.addEventListener("click", run(async (e) => {
        const a = e.target.closest("button")?.dataset.a;
        if (a === "stage") { await git("stage", { paths: [path] }); return refresh(); }
        if (a === "unstage") { await git("unstage", { paths: [path] }); return refresh(); }
        if (a === "discard") { if (!confirm(`Throw away your unstaged changes to ${path}? This can't be undone.`)) return; await git("discard", { path }); return refresh(); }
        const d = await git("diff", { path, staged: isStaged });
        $(".gw-diff-wrap", el).hidden = false;
        $(".gw-diff-title", el).textContent = path;
        $(".gw-diff", el).innerHTML = diffHtml(d.diff);
        el.querySelectorAll(".gw-file").forEach((x) => x.classList.toggle("on", x === r));
      }));
    });
    el.querySelectorAll("[data-op]").forEach((b) => b.addEventListener("click", run(async () => { await git(b.dataset.op); banner("Done."); refresh(); })));
    $(".unstage-all", el).addEventListener("click", run(async () => { await git("unstage_all"); refresh(); }));
    $(".stage-all", el).addEventListener("click", run(async () => { await git("stage_all"); refresh(); }));
    $(".stash-all", el).addEventListener("click", run(async () => { await git("stash", {}); banner("Stashed."); refresh(); }));
    $(".discard-all", el).addEventListener("click", run(async () => {
      if (!confirm("Throw away every unstaged change, new files included? This can't be undone.")) return;
      await git("discard_all"); refresh();
    }));
    const commit = async (push) => {
      const message = $(".gw-msgbox", el).value;
      const r = await git("commit", { message, amend: $(".gw-amend", el).checked });
      banner(`Committed ${r.hash}.`);
      if (push) { await git("push"); banner(`Committed ${r.hash} and pushed.`); }
      refresh();
    };
    $(".commit", el).addEventListener("click", run(() => commit(false)));
    $(".commit-push", el).addEventListener("click", run(() => commit(true)));
    $(".organize", el).addEventListener("click", run(async () => {
      const r = await git("organize");
      if (!opts.ask) return;
      if (!confirm(`Send your AI a request to organize the ${r.staged_count} staged file(s)? It goes to the chat as your message.`)) return;
      close();
      opts.ask(r.prompt);
    }));
  },

  async history(el) {
    el.innerHTML = `<div class="row"><input type="text" class="gw-logpath" placeholder="Only commits touching this file (optional)" style="flex:1"><button class="gw-all">All branches</button></div>
      <div class="gw-list gw-log"></div><div class="row"><button class="gw-more">Load more</button></div>
      <div class="gw-commit" hidden></div>`;
    let all = false;
    const load = async (more = false) => {
      if (!more) logSkip = 0;
      const r = await git("log", { limit: 40, skip: logSkip, path: $(".gw-logpath", el).value.trim(), all });
      logSkip += r.commits.length;
      const list = $(".gw-log", el);
      if (!more) list.innerHTML = r.commits.length ? "" : '<p class="hint">No commits yet.</p>';
      for (const c of r.commits) {
        const d = document.createElement("div");
        d.className = "gw-file gw-c";
        d.innerHTML = `<span class="gw-mono">${esc(c.hash)}</span><span class="gw-path">${esc(c.subject)}${c.refs.map((x) => ` <span class="badge">${esc(x)}</span>`).join("")}</span><span class="hint">${esc(c.author)} · ${esc(c.when)}</span>`;
        d.addEventListener("click", run(() => showCommit(el, c.full, d)));
        list.appendChild(d);
      }
      $(".gw-more", el).hidden = r.commits.length < 40;
    };
    $(".gw-logpath", el).addEventListener("change", run(() => load()));
    $(".gw-all", el).addEventListener("click", run(async (e) => { all = !all; e.target.classList.toggle("on", all); await load(); }));
    $(".gw-more", el).addEventListener("click", run(() => load(true)));
    await load();
  },

  async branches(el) {
    const { branches } = await git("branches");
    const local = branches.filter((b) => !b.remote), remote = branches.filter((b) => b.remote);
    el.innerHTML = `<h4>New branch</h4>
      <div class="grid2"><input type="text" class="gw-bname" placeholder="feature/my-change"><input type="text" class="gw-bstart" placeholder="from: current commit (or a branch / tag / hash)"></div>
      <div class="row"><label class="row"><input type="checkbox" class="gw-bswitch" checked> Switch to it</label><div class="spacer"></div><button class="primary gw-bcreate">Create branch</button></div>
      <h4>Local</h4><div class="gw-list">${local.map((b) => `<div class="gw-file" data-name="${esc(b.name)}">
        <span class="gw-path">${b.current ? "● " : ""}<b>${esc(b.name)}</b> ${b.upstream ? `<span class="hint">→ ${esc(b.upstream)}${b.gone ? " (gone)" : ""}${b.ahead ? ` ↑${b.ahead}` : ""}${b.behind ? ` ↓${b.behind}` : ""}</span>` : ""}<br><span class="hint">${esc(b.hash)} ${esc(b.subject)} · ${esc(b.when)}</span></span>
        <span class="gw-acts">${b.current ? "" : '<button data-a="checkout">Switch</button><button data-a="merge">Merge into current</button>'}<button data-a="rename">Rename</button>${b.current ? "" : '<button data-a="delete" class="danger">Delete</button>'}</span></div>`).join("")}</div>
      <h4>Remote</h4><p class="hint">Switch to one to get a local branch that tracks it. Fetch to see new ones.</p>
      <div class="gw-list">${remote.map((b) => `<div class="gw-file" data-name="${esc(b.name)}"><span class="gw-path">${esc(b.name)}<br><span class="hint">${esc(b.hash)} ${esc(b.subject)} · ${esc(b.when)}</span></span>
        <span class="gw-acts"><button data-a="track">Switch</button><button data-a="rdelete" class="danger">Delete on remote</button></span></div>`).join("") || '<p class="hint">None.</p>'}</div>`;
    $(".gw-bcreate", el).addEventListener("click", run(async () => {
      const r = await git("create_branch", { name: $(".gw-bname", el).value, start: $(".gw-bstart", el).value, switch: $(".gw-bswitch", el).checked });
      banner(r.message); refresh(); opts.onChange?.();
    }));
    el.querySelectorAll(".gw-file").forEach((row) => row.addEventListener("click", run(async (e) => {
      const a = e.target.closest("button")?.dataset.a, name = row.dataset.name;
      if (!a) return;
      let r;
      if (a === "checkout") r = await git("checkout", { branch: name });
      else if (a === "track") r = await git("checkout", { branch: name, create: true });
      else if (a === "merge") r = await git("merge", { branch: name });
      else if (a === "rename") { const n = prompt(`New name for ${name}:`, name); if (!n || n === name) return; r = await git("rename_branch", { old: name, new: n }); }
      else if (a === "delete") { if (!confirm(`Delete the branch ${name}?`)) return; r = await git("delete_branch", { name }); }
      else if (a === "rdelete") { if (!confirm(`Delete ${name} on the remote itself? Others lose it too.`)) return; r = await git("delete_remote_branch", { name }); }
      banner(r?.message || "Done."); refresh(); opts.onChange?.();
    })));
  },

  async stashes(el) {
    const { stashes } = await git("stashes");
    el.innerHTML = `<h4>Stash current changes</h4><p class="hint">Puts your uncommitted changes aside and cleans the working tree, so you can switch branches or pull. Bring them back with Apply or Pop.</p>
      <input type="text" class="gw-smsg" placeholder="What's in it (optional)">
      <div class="row"><label class="row"><input type="checkbox" class="gw-sun" checked> Include new files</label><label class="row"><input type="checkbox" class="gw-skeep"> Keep staged changes in place too</label><div class="spacer"></div><button class="primary gw-stash">Stash</button></div>
      <h4>Saved stashes</h4><p class="hint">Apply restores a stash and keeps it; Pop restores it and deletes it if that worked.</p>
      <div class="gw-list">${stashes.map((s) => `<div class="gw-file" data-i="${s.index}"><span class="gw-path"><b>#${s.index}</b> ${esc(s.message)}<br><span class="hint">${esc(s.branch)} · ${esc(s.when)}</span></span>
        <span class="gw-acts"><button data-a="show">Show</button><button data-a="apply">Apply</button><button data-a="pop">Pop</button><button data-a="branch">Branch</button><button data-a="drop" class="danger">Drop</button></span></div>`).join("") || '<p class="hint">No stashes.</p>'}</div>
      <div class="row"><button class="danger gw-sclear" ${stashes.length ? "" : "disabled"}>Drop all stashes</button></div>
      <pre class="gw-diff" hidden></pre>`;
    $(".gw-stash", el).addEventListener("click", run(async () => {
      const r = await git("stash", { message: $(".gw-smsg", el).value, include_untracked: $(".gw-sun", el).checked, keep_index: $(".gw-skeep", el).checked });
      banner(r.message); refresh();
    }));
    $(".gw-sclear", el).addEventListener("click", run(async () => { if (!confirm("Drop every stash? This can't be undone.")) return; await git("stash_clear"); refresh(); }));
    el.querySelectorAll(".gw-file").forEach((row) => row.addEventListener("click", run(async (e) => {
      const a = e.target.closest("button")?.dataset.a, index = +row.dataset.i;
      if (!a) return;
      if (a === "show") { const r = await git("stash_show", { index }); const d = $(".gw-diff", el); d.hidden = false; d.innerHTML = `${esc(r.stat)}\n\n${diffHtml(r.diff)}`; return; }
      if (a === "drop" && !confirm(`Drop stash #${index}? This can't be undone.`)) return;
      let r;
      if (a === "branch") { const n = prompt("Name for the new branch:"); if (!n) return; r = await git("stash_branch", { index, name: n }); }
      else r = await git({ apply: "stash_apply", pop: "stash_pop", drop: "stash_drop" }[a], { index });
      banner(r.message); refresh();
    })));
  },

  async tags(el) {
    const { tags } = await git("tags");
    el.innerHTML = `<h4>New tag</h4><div class="grid2"><input type="text" class="gw-tname" placeholder="v1.0.0"><input type="text" class="gw-trev" placeholder="commit (HEAD)"></div>
      <input type="text" class="gw-tmsg" placeholder="Message (optional; makes it an annotated tag)" style="margin-top:6px">
      <div class="row"><div class="spacer"></div><button class="primary gw-tcreate">Create tag</button></div>
      <h4>Tags</h4><div class="gw-list">${tags.map((t) => `<div class="gw-file" data-name="${esc(t.name)}"><span class="gw-path"><b>${esc(t.name)}</b> <span class="hint">${esc(t.commit)} · ${esc(t.when)}${t.message ? ` · ${esc(t.message)}` : ""}</span></span>
        <span class="gw-acts"><button data-a="delete" class="danger">Delete</button></span></div>`).join("") || '<p class="hint">No tags.</p>'}</div>
      <div class="row"><button class="gw-tpush" ${tags.length ? "" : "disabled"}>Push all tags</button></div>`;
    $(".gw-tcreate", el).addEventListener("click", run(async () => { const r = await git("tag_create", { name: $(".gw-tname", el).value, rev: $(".gw-trev", el).value, message: $(".gw-tmsg", el).value }); banner(r.message); render(); }));
    $(".gw-tpush", el).addEventListener("click", run(async () => { const r = await git("push_tags", { remote: "origin" }); banner(r.message); }));
    el.querySelectorAll(".gw-file").forEach((row) => row.querySelector("[data-a=delete]").addEventListener("click", run(async () => {
      if (!confirm(`Delete the tag ${row.dataset.name} here? (It stays on the remote if it was pushed.)`)) return;
      await git("tag_delete", { name: row.dataset.name }); render();
    })));
  },

  async remotes(el) {
    const { remotes } = await git("remotes");
    el.innerHTML = `<h4>Sync</h4><div class="gw-banner">${st ? `${esc(st.branch)}${st.upstream ? ` tracks ${esc(st.upstream)}: ${st.ahead} ahead, ${st.behind} behind (as of the last fetch)` : " has no upstream branch yet"}` : ""}</div>
      <label class="field"><span>When pulling</span><select class="gw-pmode"><option value="ff-only">Fast-forward only (safe; stops if the branches diverged)</option><option value="merge">Merge remote changes in</option><option value="rebase">Rebase my commits on top</option></select></label>
      <div class="row"><button class="danger gw-force">Force push</button><button class="gw-up">Push &amp; set upstream</button><div class="spacer"></div><button class="gw-fetch">Fetch</button><button class="gw-pull">Pull</button><button class="primary gw-push">Push</button></div>
      <h4>Remotes</h4><div class="gw-list">${remotes.map((r) => `<div class="gw-file" data-name="${esc(r.name)}"><span class="gw-path"><b>${esc(r.name)}</b> <span class="hint gw-mono">${esc(r.fetch)}</span></span>
        <span class="gw-acts"><button data-a="url">Change URL</button><button data-a="remove" class="danger">Remove</button></span></div>`).join("") || '<p class="hint">No remotes.</p>'}</div>
      <h4>Add a remote</h4><div class="grid2"><input type="text" class="gw-rname" placeholder="origin"><input type="text" class="gw-rurl" placeholder="https://github.com/you/repo.git"></div>
      <div class="row"><div class="spacer"></div><button class="gw-radd">Add remote</button></div>`;
    const sync = (action, args) => run(async () => { banner(`${action}…`, "warn"); const r = await git(action, args); banner(r.message); refresh(); opts.onChange?.(); });
    $(".gw-fetch", el).addEventListener("click", sync("fetch"));
    $(".gw-pull", el).addEventListener("click", () => sync("pull", { mode: $(".gw-pmode", el).value })());
    $(".gw-push", el).addEventListener("click", sync("push"));
    $(".gw-up", el).addEventListener("click", sync("push_set_upstream"));
    $(".gw-force", el).addEventListener("click", () => { if (confirm("Force push overwrites the branch on the remote with yours (with lease: only if nobody pushed since your last fetch). Go ahead?")) sync("force_push")(); });
    $(".gw-radd", el).addEventListener("click", run(async () => { await git("remote_add", { name: $(".gw-rname", el).value, url: $(".gw-rurl", el).value }); render(); }));
    el.querySelectorAll(".gw-file").forEach((row) => row.addEventListener("click", run(async (e) => {
      const a = e.target.closest("button")?.dataset.a, name = row.dataset.name;
      if (a === "url") { const u = prompt(`New URL for ${name}:`); if (!u) return; await git("remote_set_url", { name, url: u }); render(); }
      if (a === "remove") { if (!confirm(`Remove the remote ${name}?`)) return; await git("remote_remove", { name }); render(); }
    })));
  },

  async repos(el) {
    const r = await post("/api/gitui", { action: "repos" });
    el.innerHTML = `<h4>Your repositories</h4><p class="hint">The workspace, recent workspaces, and ones you add here.</p>
      <div class="gw-list">${r.repos.map((x) => `<div class="gw-file${x.path === repo ? " on" : ""}" data-path="${esc(x.path)}"><span class="gw-path"><b>${esc(x.name || x.path)}</b> ${x.branch ? `<span class="badge">${esc(x.branch)}</span>` : ""} ${x.dirty ? `<span class="hint">${x.files.length} changed</span>` : ""}<br><span class="hint gw-mono">${esc(x.path)}</span>${x.error ? `<br><span class="bad-text">${esc(x.error)}</span>` : ""}</span>
        <span class="gw-acts"><button data-a="open" class="primary">Open</button><button data-a="forget">Forget</button></span></div>`).join("") || '<p class="hint">None yet. Pick a workspace that is a git repository, or add one below.</p>'}</div>
      <div class="row"><button class="gw-add">Add a repository folder…</button><button class="gw-init">New repository in a folder…</button></div>
      <h4>Clone</h4><div class="grid2"><input type="text" class="gw-curl" placeholder="https://github.com/you/repo.git"><input type="text" class="gw-cname" placeholder="folder name (optional)"></div>
      <div class="row"><span class="hint">Uses git's own sign-in (Git Credential Manager) for private repositories.</span><div class="spacer"></div><button class="gw-clone">Clone into a folder…</button></div>
      ${repo ? `<h4>Commit identity for this repository</h4><p class="hint gw-ideff"></p>
        <div class="grid2"><input type="text" class="gw-idname" placeholder="Your name"><input type="text" class="gw-idmail" placeholder="you@example.com"></div>
        <div class="row"><div class="spacer"></div><button class="gw-idsave">Save</button></div>` : ""}`;
    const pick = async (title) => (await post("/api/pick-folder", { title }).catch(() => ({}))).path || "";
    el.querySelectorAll(".gw-file").forEach((row) => row.addEventListener("click", run(async (e) => {
      const a = e.target.closest("button")?.dataset.a, path = row.dataset.path;
      if (a === "open") { repo = path; tab = "changes"; banner(""); await refresh(); }
      if (a === "forget") { await post("/api/gitui", { action: "forget_repo", path }); if (repo === path) repo = ""; render(); }
    })));
    const addAndOpen = async (res) => { if (res.error) { banner(res.error, "bad"); return; } repo = res.path; tab = "changes"; banner(""); await refresh(); };
    $(".gw-add", el).addEventListener("click", run(async () => { const p = await pick("A git repository folder"); if (p) await addAndOpen(await post("/api/gitui", { action: "add_repo", path: p })); }));
    $(".gw-init", el).addEventListener("click", run(async () => { const p = await pick("Folder for the new repository"); if (p) await addAndOpen(await post("/api/gitui", { action: "init", path: p })); }));
    $(".gw-clone", el).addEventListener("click", run(async () => {
      const url = $(".gw-curl", el).value.trim();
      if (!url) { banner("Paste the address to clone first.", "bad"); return; }
      const parent = await pick("Clone into which folder?");
      if (!parent) return;
      banner("Cloning…", "warn");
      await addAndOpen(await post("/api/gitui", { action: "clone", url, parent, name: $(".gw-cname", el).value }));
    }));
    if (repo) {
      const id = await git("identity", {}, { quiet: true }).catch(() => null);
      if (id) {
        $(".gw-ideff", el).textContent = `Commits are made as ${id.effective_name || "(no name)"} <${id.effective_email || "no email"}>${id.name || id.email ? " (set for this repository)" : " (from your global git settings)"}.`;
        $(".gw-idname", el).value = id.name; $(".gw-idmail", el).value = id.email;
        $(".gw-idsave", el).addEventListener("click", run(async () => { await git("set_identity", { name: $(".gw-idname", el).value, email: $(".gw-idmail", el).value }); banner("Saved."); render(); }));
      }
    }
  },
};

async function showCommit(el, rev, rowEl) {
  const c = await git("show", { rev });
  el.querySelectorAll(".gw-c").forEach((x) => x.classList.toggle("on", x === rowEl));
  const box = $(".gw-commit", el);
  box.hidden = false;
  box.innerHTML = `<h4>Commit <span class="gw-mono">${esc(c.hash)}</span></h4>
    <p><b>${esc(c.subject)}</b><br><span class="hint">${esc(c.author)} &lt;${esc(c.email)}&gt; · ${esc(c.when)}</span></p>${c.body ? `<pre class="gw-body">${esc(c.body)}</pre>` : ""}
    <div class="gw-list">${c.files.map((f) => `<div class="gw-file"><span class="gw-path gw-mono">${esc(f.path)}</span><span class="hint"><span class="ok-text">+${esc(f.added)}</span> <span class="bad-text">-${esc(f.deleted)}</span></span></div>`).join("")}</div>
    <div class="row"><button data-a="copy">Copy hash</button><button data-a="branch">New branch here</button><button data-a="tag">Tag</button><button data-a="cherry">Cherry-pick onto current</button><button data-a="revert">Revert</button>
      <select class="gw-rmode" style="width:auto"><option value="soft">soft (keep changes staged)</option><option value="mixed" selected>mixed (keep changes unstaged)</option><option value="hard">hard (throw changes away)</option></select><button data-a="reset" class="danger">Reset branch to here</button></div>
    <pre class="gw-diff">${diffHtml(c.diff)}</pre>`;
  box.querySelectorAll("[data-a]").forEach((b) => b.addEventListener("click", run(async () => {
    const a = b.dataset.a;
    let r;
    if (a === "copy") { await navigator.clipboard.writeText(c.full).catch(() => {}); banner("Copied."); return; }
    if (a === "branch") { const n = prompt("Name for the new branch:"); if (!n) return; r = await git("create_branch", { name: n, start: c.full, switch: true }); }
    if (a === "tag") { const n = prompt("Tag name:"); if (!n) return; r = await git("tag_create", { name: n, rev: c.full }); }
    if (a === "cherry") r = await git("cherry_pick", { rev: c.full });
    if (a === "revert") { if (!confirm(`Make a new commit that undoes ${c.hash}?`)) return; r = await git("revert", { rev: c.full }); }
    if (a === "reset") {
      const mode = $(".gw-rmode", box).value;
      if (!confirm(`Move the current branch to ${c.hash} (${mode})?${mode === "hard" ? " Every uncommitted change is thrown away." : ""}`)) return;
      r = await git("reset", { rev: c.full, mode });
    }
    banner(r?.message || "Done."); refresh(); opts.onChange?.();
  })));
  box.scrollIntoView({ block: "start" });
}

function close() { if (win) { win.hidden = true; win.innerHTML = ""; } opts.onChange?.(); }

/** o: {workspace (the folder to open first), ask(text) (send a message to the AI), onChange(), openSettings()} */
export async function openGit(o = {}) {
  opts = o;
  win = document.querySelector(".gitwin");
  win.hidden = false;
  win.innerHTML = `<div class="sheet gw">
    <header><h2>Git</h2><span class="gw-pill gw-branch"></span><select class="gw-repo" title="Repository"></select><div class="spacer"></div>
      <button class="gw-h" data-h="fetch" title="Fetch all remotes">Fetch</button><button class="gw-h" data-h="pull" title="Pull (fast-forward only)">Pull</button><button class="gw-h" data-h="push" title="Push the current branch">Push</button>
      <button class="gw-h icon" data-h="refresh" title="Refresh">↻</button><button class="icon x" title="Close (Esc)">✕</button></header>
    <div class="body"><nav class="tabs gw-nav">${TABS.map(([id, ic, t]) => `<button data-tab="${id}">${ic} ${t} ${id === "changes" ? '<span class="gw-count gw-count-changes"></span>' : id === "stashes" ? '<span class="gw-count gw-count-stashes"></span>' : ""}</button>`).join("")}
      <div class="spacer"></div><button class="gw-level" title="How far your AI may go with git on its own">Your AI's git level…</button></nav>
      <div class="pane"><div class="gw-msg"></div><div class="gw-pane"></div></div></div></div>`;
  $(".x", win).addEventListener("click", close);
  win.addEventListener("keydown", (e) => { if (e.key === "Escape") close(); });
  win.querySelectorAll(".gw-nav [data-tab]").forEach((b) => b.addEventListener("click", () => { banner(""); show(b.dataset.tab); }));
  $(".gw-level", win).addEventListener("click", () => { close(); opts.openSettings?.(); });
  win.querySelectorAll(".gw-h").forEach((b) => b.addEventListener("click", run(async () => {
    const h = b.dataset.h;
    if (h === "refresh") { banner(""); return refresh(); }
    banner(`${h}…`, "warn");
    const r = await git(h, h === "pull" ? { mode: "ff-only" } : {});
    banner(r.message); refresh(); opts.onChange?.();
  })));
  const list = await post("/api/gitui", { action: "repos" }).catch(() => ({ repos: [] }));
  const sel = $(".gw-repo", win);
  sel.innerHTML = list.repos.map((x) => `<option value="${esc(x.path)}">${esc(x.name || x.path)}</option>`).join("") || '<option value="">(no repositories)</option>';
  repo = list.repos.find((x) => x.path === o.workspace)?.path || list.repos.find((x) => x.path === repo)?.path || list.repos[0]?.path || "";
  sel.value = repo;
  sel.addEventListener("change", run(async () => { repo = sel.value; banner(""); await refresh(); }));
  tab = repo ? "changes" : "repos";
  await refresh();
}
