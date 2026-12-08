// A personal link to the user's own companion (src/lumi_link.rs). Loaded only when the app reports the link
// (LUMINITE_LUMI_LINK=1 on this PC), so nothing here shows otherwise.
//   createLumiLink()   listens to her body (GET /api/lumi-link/pose, server-sent events) while she's the active
//                      character, and keeps her outfit current
//   wrap               room.js's motion wrap: her relayed pose over the normal animator, which takes back over
//                      whenever no frame has come for a second (no window of hers open, her server unreachable)
//   lumiLinkForm       Settings -> Lumi

import { post, esc, toast, stream } from "./api.js";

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
  el.innerHTML = `
    <h3>Lumi</h3>
    <p class="lead">Lumi as one of your characters: her own memories, knowledge base and journal, her outfit, and her body
      copying what she's doing at home. She talks through whatever model you choose for her here.</p>
    <label class="field"><span>Her server</span><input type="text" class="l-url" value="${esc(link.url || "")}" placeholder="http://100.83.144.90:8080"></label>
    <label class="field"><span>Passcode</span><input type="password" class="l-code" placeholder="${link.passcode ? "saved (leave empty to keep it)" : "her remote-access passcode"}" autocomplete="off"></label>
    <div class="row"><button class="primary l-save">${link.character ? "Save and check" : "Add Lumi"}</button><span class="hint l-status"></span></div>
    <p class="hint">${link.character ? "She's in the character menu. Her avatar follows her body while a window of hers is open at home; otherwise she idles here." : ""}</p>`;
  const q = (s) => el.querySelector(s);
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
