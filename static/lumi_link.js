// A personal link to the user's own companion (src/lumi_link.rs). Loaded only when the app reports the link
// (LUMINITE_LUMI_LINK=1 on this PC), so nothing here shows otherwise.
//   createLumiLink()   listens to her body (GET /api/lumi-link/pose, server-sent events) while she's the active
//                      character, and keeps her outfit current
//   wrap               room.js's motion wrap: her relayed pose over the normal animator, which takes back over
//                      whenever no frame has come for a second (no window of hers open, her server unreachable)
//   lumiLinkForm       Settings -> Lumi -> Link and sharing: her server, and what she may do here
//   watchHosting       the banner while this PC's model is lent to her (Host), with "Take it back"

import { get, post, esc, toast, stream } from "./api.js";

const STALE_MS = 1000;
const AVATAR_EVERY_MS = 10 * 60 * 1000;
const VISEMES = new Set(["aa", "ih", "ou", "ee", "oh"]);

export function createLumiLink() {
  let latest = null, receivedAt = 0, paused = false, state = "connecting", ctrl = null, avatarTimer = 0;

  async function listen(signal) {
    while (!signal.aborted) {
      try {
        await stream("/api/lumi-link/pose", undefined, (ev) => {
          if (ev.type === "pose") { latest = ev; receivedAt = performance.now(); paused = false; }
          else if (ev.type === "paused") paused = true;
          else if (ev.type === "link") state = ev.state;
        }, signal);
      } catch { /* dropped: try again */ }
      if (!signal.aborted) await new Promise((r) => setTimeout(r, 3000));
    }
  }

  async function checkAvatar(onChanged) {
    try { if ((await post("/api/lumi-link/avatar")).changed) await onChanged?.(); }
    catch (e) { console.warn("lumi link: avatar", e.message || e); }
  }

  return {
    get state() { return state; },
    get live() { return !!latest && !paused && performance.now() - receivedAt < STALE_MS; },
    start(onAvatarChanged) {
      if (ctrl) return;
      ctrl = new AbortController();
      listen(ctrl.signal);
      checkAvatar(onAvatarChanged);
      avatarTimer = setInterval(() => checkAvatar(onAvatarChanged), AVATAR_EVERY_MS);
    },
    stop() { ctrl?.abort(); ctrl = null; clearInterval(avatarTimer); latest = null; },
    // room.js: the animator for her avatar
    wrap: ({ THREE, vrm, motion }) => mirror({ THREE, vrm, motion, frame: () => {
      const fresh = latest && !paused && performance.now() - receivedAt < STALE_MS;
      return fresh ? latest : null;
    } }),
  };
}

// Her pose as relayed, over the normal animator. Rotations are her normalized humanoid bones, so any VRM can wear
// them (a VRM 0 and a VRM 1 model face opposite ways in that space: x and z flip between them).
function mirror({ THREE, vrm, motion, frame }) {
  const h = vrm.humanoid;
  const v0 = String(vrm.meta?.metaVersion ?? "1") === "0";
  const sm = new Map(), target = new THREE.Quaternion(), hipsGoal = new THREE.Vector3(), hipsSm = new THREE.Vector3();
  const rest = h.normalizedRestPose?.hips?.position || [0, 0, 0];
  const exprSm = new Map();
  let mix = 0, hipsSet = false;

  let lastFrame = null;

  function update(dt, ctx = {}) {
    motion.update(dt, ctx);
    const f = frame();
    if (f) lastFrame = f;
    mix += ((f ? 1 : 0) - mix) * Math.min(1, dt * 4);
    if (!f && mix < 0.005) {
      // back to this app's own motion: start clean next time
      mix = 0; lastFrame = null; sm.clear(); exprSm.clear(); hipsSet = false; vrm.scene.visible = true;
      return;
    }
    const src = lastFrame;
    vrm.scene.visible = !(f && f.visible === false);
    const flip = String(src.meta ?? (v0 ? "0" : "1")) !== (v0 ? "0" : "1");
    const k = 1 - Math.exp(-dt * 14);
    for (const [name, q] of Object.entries(src.bones || {})) {
      const node = h.getNormalizedBoneNode(name);
      if (!node) continue;
      target.set(flip ? -q[0] : q[0], q[1], flip ? -q[2] : q[2], q[3]);
      let s = sm.get(name);
      if (!s) { s = target.clone(); sm.set(name, s); } else s.slerp(target, k);
      node.quaternion.slerp(s, mix);
    }
    const hips = h.getNormalizedBoneNode("hips");
    if (hips && src.hips) {
      const o = src.hips;
      const c = (v) => Math.max(-0.5, Math.min(0.5, v));    // where she is in her room isn't kept, only how she stands
      hipsGoal.set(rest[0] + c(flip ? -o[0] : o[0]), rest[1] + o[1], rest[2] + c(flip ? -o[2] : o[2]));
      if (!hipsSet) { hipsSm.copy(hipsGoal); hipsSet = true; } else hipsSm.lerp(hipsGoal, k);
      hips.position.lerp(hipsSm, mix);
    }
    const em = vrm.expressionManager;
    if (em) {
      const speaking = (ctx.level || 0) > 0.03;    // her voice here: this app's own lip sync keeps the mouth
      for (const e of em.expressions) {
        const n = e.expressionName;
        if (speaking && VISEMES.has(n)) continue;
        const goal = src.expr?.[n] || 0;
        const prev = exprSm.get(n) ?? goal;
        const s = prev + (goal - prev) * k;
        exprSm.set(n, s);
        em.setValue(n, e.weight + (s - e.weight) * mix);
      }
    }
  }

  return new Proxy(motion, {
    get(t, p) {
      if (p === "update") return update;
      if (p === "busy") return t.busy || mix > 0.01;
      const v = t[p];
      return typeof v === "function" ? v.bind(t) : v;
    },
  });
}

// ---------------------------------------------------------------- Settings -> Lumi
export function lumiLinkForm(el, st) {
  const link = st.lumi_link || {};
  const share = link.share || { delegate: false, host: false, task_level: "edit" };
  el.innerHTML = `
    <h3>Link and sharing</h3>
    <p class="lead">Lumi as one of your characters: her own memories, knowledge base and journal, her outfit, and her body
      copying what she's doing at home. She talks through whatever model you choose for her here.</p>
    <label class="field"><span>Her server</span><input type="text" class="l-url" value="${esc(link.url || "")}" placeholder="http://100.83.144.90:8080"></label>
    <label class="field"><span>Passcode</span><input type="password" class="l-code" placeholder="${link.passcode ? "saved (leave empty to keep it)" : "her remote-access passcode"}" autocomplete="off"></label>
    <div class="row"><button class="primary l-save">${link.character ? "Save and check" : "Add Lumi"}</button><span class="hint l-status"></span></div>
    <p class="hint">${link.character ? "She's in the character menu. Her avatar follows her body while a window of hers is open at home; otherwise she idles here." : ""}</p>
    <div class="l-share" ${link.character ? "" : "hidden"}>
      <h4>What Lumi may do here</h4>
      <p class="hint">She chooses between Side by side, Delegate and Host with the switch by her chat at home. These say what this PC allows.</p>
      <label class="check"><input type="checkbox" class="l-delegate" ${share.delegate ? "checked" : ""}> Let Lumi hand tasks to me here (Delegate)</label>
      <p class="hint">Each task runs as her, in a conversation of its own in her list, and reports back to her as it goes.</p>
      <div class="field"><span>Her tasks may</span>
        <div class="seg l-level" role="radiogroup" aria-label="What her tasks may do">
          ${[["read", "Only read"], ["edit", "Edit, ask for commands"], ["all", "Run commands too"]].map(([v, t]) =>
            `<button type="button" role="radio" data-level="${v}" class="${share.task_level === v ? "on" : ""}" aria-checked="${share.task_level === v}">${t}</button>`).join("")}
        </div></div>
      <label class="check"><input type="checkbox" class="l-host" ${share.host ? "checked" : ""}> Let Lumi use this PC's model (Host)</label>
      <p class="hint">While she does, your own messages here wait until you take the model back. Needs the model on This PC running.</p>
      <p class="hint l-now" role="status"></p>
    </div>
    <div class="m-share"></div>`;
  const q = (s) => el.querySelector(s);
  const now = (l) => {
    const mode = { side_by_side: "Side by side", delegate: "Delegate", host: "Host" }[l.mode] || l.mode;
    const hosting = { active: "she's using this PC's model", waiting: "she's waiting for the current reply to finish" }[l.hosting];
    q(".l-now").textContent = l.connected ? `Connected to her server · her switch is on ${mode}${hosting ? ` · ${hosting}` : ""}` : "Not connected to her server right now.";
  };
  now(link);
  let level = share.task_level || "edit";
  const saveShare = async () => {
    try { now(await post("/api/lumi-link/share", { delegate: q(".l-delegate").checked, host: q(".l-host").checked, task_level: level })); }
    catch (e) { toast(e.message); }
  };
  q(".l-delegate").addEventListener("change", saveShare);
  q(".l-host").addEventListener("change", saveShare);
  el.querySelectorAll(".l-level button").forEach((b) => b.addEventListener("click", () => {
    level = b.dataset.level;
    el.querySelectorAll(".l-level button").forEach((x) => { x.classList.toggle("on", x === b); x.setAttribute("aria-checked", x === b); });
    saveShare();
  }));
  modelShare(q(".m-share"), st).catch(() => {});
  q(".l-save").addEventListener("click", async () => {
    q(".l-save").disabled = true;
    q(".l-status").textContent = "Checking…";
    try {
      const r = await post("/api/lumi-link", { url: q(".l-url").value.trim(), passcode: q(".l-code").value });
      q(".l-code").value = "";
      q(".l-status").textContent = r.avatar === "ok" ? "Connected; her outfit is downloaded." : `Connected, but her outfit couldn't be fetched: ${r.avatar}`;
      toast("Lumi is in the character menu.");
      q(".l-save").textContent = "Save and check";
      q(".l-code").placeholder = "saved (leave empty to keep it)";
    } catch (e) {
      q(".l-status").textContent = e.message;
    }
    q(".l-save").disabled = false;
  });
  return {};
}

// ---------------------------------------------------------------- Host: the banner while the model is lent to her
let hostTimer = 0;
export function watchHosting() {
  if (hostTimer) return;
  const tick = async () => { try { showHostBanner(await get("/api/lumi-link")); } catch { /* next tick */ } };
  tick();
  hostTimer = setInterval(tick, 3000);
}

function showHostBanner(l) {
  let b = document.querySelector(".lumi-host-banner");
  const on = l && l.hosting && l.hosting !== "off";
  if (!on) { b?.remove(); return; }
  if (!b) {
    b = document.createElement("div");
    b.className = "lumi-host-banner";
    b.setAttribute("role", "status");
    document.querySelector(".topbar")?.after(b);
  }
  const text = l.hosting === "active"
    ? "Lumi is using this PC's model. Messages you send here wait until you take it back."
    : "Lumi asked to use this PC's model. It's hers as soon as the current reply finishes.";
  if (b.dataset.state !== l.hosting) {
    b.dataset.state = l.hosting;
    b.innerHTML = `<span>${esc(text)}</span><button class="primary">Take it back</button>`;
    b.querySelector("button").addEventListener("click", async () => {
      try { showHostBanner(await post("/api/lumi-link/take-back")); toast("The model is back here. Lumi's switch is on Side by side."); }
      catch (e) { toast(e.message); }
    });
  }
}

// This PC's model for Lumilite on the Pi (src/model_share.rs). On the Pi (keys as files) the other half: where the
// PC's model is, and whether it's in use.
async function modelShare(el, st) {
  if (st.key_store === "files") {
    const s = await get("/api/pc-model");
    const url = st.settings.pc_model?.url || "";
    el.innerHTML = `
      <h4>The PC's model</h4>
      <p class="hint">While the PC shares its model and it's running, characters set to NIM use it instead; otherwise NIM, as set.</p>
      <label class="field"><span>Its address (tailscale serve on the PC). A PC with two systems has two: one on each line, and whichever is running is used.</span><textarea class="p-url" rows="2" spellcheck="false" placeholder="https://your-pc.tailnet.ts.net:7443">${esc(url.split(" ").join("\n"))}</textarea></label>
      <div class="row"><button class="primary p-save">Save</button><span class="hint p-now" role="status"></span></div>`;
    const show = (v) => { el.querySelector(".p-now").textContent = !v.set ? "Not set: NIM only." : !v.token ? "No token yet: put the PC's in /etc/lumilite/secrets/pc_model, one on each line." : v.using ? `Using the PC's ${v.using} now.` : "The PC's model isn't answering: using NIM."; };
    show(s);
    el.querySelector(".p-save").addEventListener("click", async () => {
      try { show(await post("/api/pc-model", { url: el.querySelector(".p-url").value.trim() })); } catch (e) { toast(e.message); }
    });
    return;
  }
  const draw = (s) => {
    el.innerHTML = `
      <h4>Share this PC's model with the Pi</h4>
      <label class="check"><input type="checkbox" class="s-on" ${s.enabled ? "checked" : ""}> Let Lumilite on the Pi use this PC's model while it's running</label>
      <p class="hint">Only on this PC (127.0.0.1:${s.port}), behind its own token; <code>tailscale serve --bg --https=7443 http://127.0.0.1:${s.port}</code>
        puts it on your tailnet. It never starts the model: while it isn't running, the Pi uses NIM. Your own messages here and the Pi's take turns.</p>
      <div class="row" ${s.enabled ? "" : "hidden"}><button class="s-show">${s.token ? "Hide the token" : "Show the token"}</button>
        <span class="hint">${s.listening ? (s.model ? `Sharing ${esc(s.model)}.` : "Sharing, but the model isn't running now.") : "Not listening: restart Lumilite."}</span></div>
      ${s.token ? `<label class="field"><span>Token (put it on the Pi as /etc/lumilite/secrets/pc_model)</span><input type="text" class="s-token" readonly value="${esc(s.token)}"></label>` : ""}`;
    el.querySelector(".s-on").addEventListener("change", async (e) => {
      try { draw(await post("/api/model-share", { enabled: e.target.checked })); } catch (err) { toast(err.message); }
    });
    el.querySelector(".s-show")?.addEventListener("click", async () => {
      try { draw(s.token ? await get("/api/model-share") : await post("/api/model-share", { reveal: true })); } catch (err) { toast(err.message); }
    });
    el.querySelector(".s-token")?.addEventListener("focus", (e) => e.target.select());
  };
  draw(await get("/api/model-share"));
}
