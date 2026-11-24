// How the avatar moves: premade animation clips, played at the right moments, with a few cheap procedural touches on
// top. Nothing is generated at run time.
//
//   clips       Mixamo-style FBX files in the animations folder (src/animations.rs), named for what they're for:
//               idle (and idle_*, locomotionIdle), thinking, wave, shrug, stretch, yawn. Each FBX is turned into a
//               clip for the humanoid bones once (the standard Mixamo -> VRM retarget from three-vrm's own samples,
//               as Lumi does it) and the result is kept by the server, so later launches load a small file and never
//               parse an FBX again.
//   when        idle loops (a different idle now and then); thinking or working -> the thinking clip; a greeting in
//               what is about to be said -> a wave; "maybe", "not sure"... -> a shrug; a long quiet spell -> a
//               stretch or a yawn now and then
//   on top      breathing, blinking, the head and eyes following the camera, the mouth following the voice, a small
//               nod on stressed syllables while talking, a smile when a reply is done
//   no clips    the arms rest at the sides and the procedural touches still run
//
// Settings -> Avatar: energy (how much the procedural touches move), gestures (wave and shrug), idle habits.

const RIG = {
  Hips: "hips", Spine: "spine", Spine1: "chest", Spine2: "upperChest", Neck: "neck", Head: "head",
  LeftShoulder: "leftShoulder", LeftArm: "leftUpperArm", LeftForeArm: "leftLowerArm", LeftHand: "leftHand",
  RightShoulder: "rightShoulder", RightArm: "rightUpperArm", RightForeArm: "rightLowerArm", RightHand: "rightHand",
  LeftUpLeg: "leftUpperLeg", LeftLeg: "leftLowerLeg", LeftFoot: "leftFoot", LeftToeBase: "leftToes",
  RightUpLeg: "rightUpperLeg", RightLeg: "rightLowerLeg", RightFoot: "rightFoot", RightToeBase: "rightToes",
};
// what each kind of clip is for; locomotionIdle is one more idle
const KIND = { idle: "idle", locomotionidle: "idle", thinking: "thinking", wave: "wave", shrug: "shrug", stretch: "stretch", yawn: "yawn" };
const ONE_SHOT = new Set(["wave", "shrug", "stretch", "yawn"]);
const GREETING = /^\s*(hi|hey|hello|hiya|howdy|good (morning|afternoon|evening)|welcome back|yo)\b/i;
const UNSURE = /\b(maybe|not sure|i'm not certain|perhaps|i guess|hard to say|who knows|might be|could be)\b/i;
const QUESTION = /\?\s*$/;

/** FBX (parsed by FBXLoader) -> a clip for the normalized humanoid bones, in plain numbers the server can keep. */
export function bakeFbx(THREE, asset) {
  const clip = THREE.AnimationClip.findByName(asset.animations, "mixamo.com") || asset.animations[0];
  if (!clip) throw new Error("no animation in that file");
  const rig = (n) => String(n).replace(/^mixamorig\d*:?/, "");
  const node = (name) => asset.getObjectByName(name);
  let hips = null;
  asset.traverse((o) => { if (!hips && rig(o.name) === "Hips") hips = o; });
  const restInv = new THREE.Quaternion(), parentRest = new THREE.Quaternion(), q = new THREE.Quaternion();
  const round = (v) => Math.round(v * 1e4) / 1e4;
  const tracks = [];
  for (const t of clip.tracks) {
    const [rigName, prop] = t.name.split(".");
    const bone = RIG[rig(rigName)], n = node(rigName);
    if (!bone || !n) continue;
    if (prop === "quaternion") {
      n.getWorldQuaternion(restInv).invert();
      n.parent.getWorldQuaternion(parentRest);
      const values = Array.from(t.values);
      for (let i = 0; i < values.length; i += 4) {
        q.fromArray(values, i).premultiply(parentRest).multiply(restInv);
        values[i] = round(q.x); values[i + 1] = round(q.y); values[i + 2] = round(q.z); values[i + 3] = round(q.w);
      }
      tracks.push({ bone, type: "q", times: Array.from(t.times, round), values });
    } else if (prop === "position" && bone === "hips") {
      tracks.push({ bone, type: "p", times: Array.from(t.times, round), values: Array.from(t.values, round) });
    }
  }
  return { name: clip.name, duration: clip.duration, hipsHeight: hips ? hips.position.y : 1, tracks };
}

/** A baked clip -> a THREE.AnimationClip for this VRM. */
function toClip(THREE, vrm, baked, name, vrmHipsHeight) {
  const vrm0 = vrm.meta?.metaVersion === "0";
  const scale = vrmHipsHeight / (baked.hipsHeight || 1);
  const tracks = [];
  for (const t of baked.tracks) {
    const n = vrm.humanoid.getNormalizedBoneNode(t.bone);
    if (!n) continue;
    // three.js needs two keys to play anything but the rest value: a one-key pose is held
    let times = t.times, values = t.values;
    const stride = t.type === "q" ? 4 : 3;
    if (times.length < 2) { times = [0, 1 / 30]; values = [...values.slice(0, stride), ...values.slice(0, stride)]; }
    if (t.type === "q") {
      const v = vrm0 ? values.map((x, i) => (i % 4 === 0 || i % 4 === 2 ? -x : x)) : values;
      tracks.push(new THREE.QuaternionKeyframeTrack(`${n.name}.quaternion`, times, v));
    } else {
      const v = values.map((x, i) => (vrm0 && i % 3 !== 1 ? -x : x) * scale);
      tracks.push(new THREE.VectorKeyframeTrack(`${n.name}.position`, times, v));
    }
  }
  return new THREE.AnimationClip(name, baked.duration, tracks);
}

export function createAvatarAnimator({ THREE, vrm, camera, api }) {
  const hum = vrm.humanoid;
  const bone = (n) => hum.getNormalizedBoneNode(n);
  const cfg = { energy: 0.55, gestures: true, idle_life: true };
  const expr = vrm.expressionManager;
  const has = (e) => !!expr?.getExpression?.(e);

  // ---- clips
  const mixer = new THREE.AnimationMixer(vrm.scene);
  const pools = {};             // kind -> [AnimationAction]
  let base = null, baseKind = null, baseHeld = false, oneShot = null, state = "idle", disposed = false;
  let hipsHeight = 0.9;
  {
    const h = bone("hips");
    vrm.scene.updateMatrixWorld(true);
    if (h) hipsHeight = h.getWorldPosition(new THREE.Vector3()).y - vrm.scene.position.y || 0.9;
  }
  const pick = (kind) => { const p = pools[kind]; return p?.length ? p[Math.floor(Math.random() * p.length)] : null; };

  function fadeTo(action, dur, { once = false } = {}) {
    if (!action) return;
    action.reset();
    action.setLoop(once ? THREE.LoopOnce : THREE.LoopRepeat, Infinity);
    action.clampWhenFinished = once;
    action.enabled = true;
    action.setEffectiveWeight(1);
    action.fadeIn(dur).play();
  }
  function setBase(kind, dur = 0.8) {
    // thinking plays through once and holds its final pose (a loop of a thinking pose reads as twitching);
    // the procedural layer keeps breathing and looking around on top of the held pose
    const hold = kind === "thinking";
    const next = hold ? (pools[kind]?.[0] || pick(kind) || pick("idle")) : (pick(kind) || pick("idle"));
    if (!next || next === base) return;
    const prev = base;
    base = next;
    baseKind = hold && (pools.thinking || []).includes(next) ? "thinking" : null;
    baseHeld = false;
    if (oneShot) return;      // the one-shot hands over to the new base when it ends
    fadeTo(base, dur, { once: hold });
    prev?.fadeOut(dur);
  }
  function playOnce(kind) {
    const a = pick(kind);
    if (!a || oneShot) return false;
    oneShot = a;
    fadeTo(a, 0.35, { once: true });
    base?.fadeOut(0.35);
    return true;
  }
  mixer.addEventListener("finished", (e) => {
    if (e.action === base) baseHeld = true;   // a held thinking pose: the clip stops, the pose stays
    if (e.action !== oneShot) return;
    oneShot.fadeOut(0.5);
    oneShot = null;
    // a held thinking pose comes back held, not looping
    if (base) { baseHeld = false; fadeTo(base, 0.5, { once: baseKind === "thinking" }); }
  });

  async function loadClips() {
    let list;
    try { list = (await api("/api/animations")).clips || []; } catch { return; }
    let FBXLoader = null;
    for (const c of list) {
      const kind = KIND[c.name];
      if (!kind || disposed) continue;
      let baked = null;
      try { baked = await api(`/api/animations/baked/${encodeURIComponent(c.file)}`); } catch { /* not yet */ }
      if (!baked) {
        try {
          FBXLoader ??= (await import("three/addons/loaders/FBXLoader.js")).FBXLoader;
          const r = await api(`/api/animations/fbx/${encodeURIComponent(c.file)}`, { raw: true });
          const asset = new FBXLoader().parse(await r.arrayBuffer(), "");
          baked = bakeFbx(THREE, asset);
          asset.traverse((o) => { o.geometry?.dispose?.(); [].concat(o.material || []).forEach((m) => m.dispose?.()); });
          api(`/api/animations/baked/${encodeURIComponent(c.file)}`, { method: "POST", body: baked }).catch(() => {});
        } catch (e) { console.warn(`animation ${c.file}:`, e); continue; }
      }
      if (disposed) return;
      const action = mixer.clipAction(toClip(THREE, vrm, baked, c.file, hipsHeight));
      (pools[kind] ??= []).push(action);
      if (kind === "idle" && !base && !oneShot) setBase(state === "thinking" || state === "working" ? "thinking" : "idle", 0.6);
      if (kind === "thinking" && (state === "thinking" || state === "working")) setBase("thinking");
    }
  }
  const clipsReady = loadClips();

  // ---- no clips: arms down at the sides instead of the T-pose
  const ARM_DOWN = 1.25, ELBOW = 0.2;
  function restArms() {
    for (const [side, s] of [["left", -1], ["right", 1]]) {
      bone(`${side}UpperArm`)?.rotation.set(0, 0, s * ARM_DOWN);
      bone(`${side}LowerArm`)?.rotation.set(0, s * ELBOW, 0);
    }
  }

  // ---- fingers: the clips don't animate finger bones, so a hand raised to the chin keeps its splayed T-pose
  // fingers. While the thinking pose is on, the fingers curl gently into it (VRM1 names, legacy numbered names
  // as the fallback); they relax back to their rest as the pose leaves.
  const FINGERS = [];
  {
    const seen = new Set();
    for (const side of ["left", "right"]) {
      for (const f of ["Thumb", "Index", "Middle", "Ring", "Little"]) {
        const kinds = f === "Thumb"
          ? [`${side}${f}Metacarpal`, `${side}${f}Proximal`, `${side}${f}Intermediate`, `${side}${f}Distal`, `${side}${f}1`, `${side}${f}2`, `${side}${f}3`]
          : [`${side}${f}Proximal`, `${side}${f}Intermediate`, `${side}${f}Distal`, `${side}${f}1`, `${side}${f}2`, `${side}${f}3`];
        const nodes = [];
        for (const n of kinds) {
          const b = hum.getNormalizedBoneNode(n);
          if (b && !seen.has(b)) { seen.add(b); nodes.push(b); }
        }
        if (nodes.length) FINGERS.push({ nodes: nodes.slice(0, 3), rest: nodes.slice(0, 3).map((n) => n.quaternion.clone()), side, thumb: f === "Thumb" });
      }
    }
  }
  let curlT = 0;

  // ---- the procedural layer, added on top of whatever the clips set this frame. What it added is taken off again
  // before the next mixer update, so bones the clip doesn't animate don't drift.
  const touched = ["spine", "chest", "upperChest", "neck", "head"].map((n) => [n, bone(n)]).filter(([, b]) => b);
  const saved = new Map(touched.map(([n, b]) => [n, b.quaternion.clone()]));
  const tmpQ = new THREE.Quaternion(), tmpE = new THREE.Euler(), camLocal = new THREE.Vector3(), headPos = new THREE.Vector3();
  const add = (b, x, y, z) => { tmpE.set(x, y, z, "YXZ"); tmpQ.setFromEuler(tmpE); b.quaternion.multiply(tmpQ); };
  let t = 0, look = { yaw: 0, pitch: 0 }, nod = 0, nodV = 0, tilt = 0, tiltGoal = 0, smile = 0;
  let blinkAt = 2, blinkT = -1, lastLevel = 0, beatCool = 0, idleSince = 0, habitAt = 40 + Math.random() * 40, nextIdleSwap = 25;
  const mouth = { aa: 0, ih: 0, ou: 0 };

  function update(dt, { level = 0, freq = null, binHz = 187 } = {}) {
    t += dt;
    for (const [n, b] of touched) b.quaternion.copy(saved.get(n));
    if (base || oneShot) mixer.update(dt);
    else restArms();
    for (const [n, b] of touched) saved.get(n).copy(b.quaternion);

    // finger curl eases in with the thinking pose and back out after it
    curlT += ((baseKind === "thinking" ? 1 : 0) - curlT) * (1 - Math.exp(-dt * 3));
    if (FINGERS.length && curlT > 0.001) {
      for (const { nodes, rest, side, thumb } of FINGERS) {
        const sgn = side === "left" ? 1 : -1;
        const amt = curlT * (thumb ? 0.22 : 0.5);
        nodes.forEach((n, i) => {
          n.quaternion.copy(rest[i]);
          tmpE.set(thumb ? sgn * amt * 0.5 : 0, sgn * amt * (1 + i * 0.2), 0, "YXZ");
          tmpQ.setFromEuler(tmpE);
          n.quaternion.multiply(tmpQ);
        });
      }
    }

    const e = 0.4 + cfg.energy * 1.2;
    // breathing: about 15 breaths a minute, the chest rising a little
    const breath = Math.sin(t * Math.PI * 2 / 4.2);
    const chest = bone("upperChest") ? "upperChest" : "chest";
    for (const [n, b] of touched) {
      if (n === chest) add(b, -breath * 0.012 * e, 0, 0);
      // the small sway only when nothing else owns the spine: no clip at all, or a thinking pose holding still
      if (n === "spine" && (!base || baseHeld)) add(b, 0, Math.sin(t * 0.37) * 0.02 * e, Math.sin(t * 0.23) * 0.015 * e);
    }
    // the head follows the camera within a neck's reach (half the turn in the neck, half in the head)
    const head = bone("head");
    if (head) {
      head.getWorldPosition(headPos);
      camLocal.copy(camera.position).sub(headPos);
      vrm.scene.worldToLocal(camLocal.add(vrm.scene.position));
      const yaw = THREE.MathUtils.clamp(Math.atan2(camLocal.x, camLocal.z), -0.6, 0.6);
      const pitch = THREE.MathUtils.clamp(-Math.atan2(camLocal.y, Math.hypot(camLocal.x, camLocal.z)), -0.35, 0.3);
      const behind = Math.abs(Math.atan2(camLocal.x, camLocal.z)) > 2.2;   // camera behind them: don't wring the neck
      const k = 1 - Math.exp(-dt * 3);
      look.yaw += ((behind ? 0 : yaw) - look.yaw) * k;
      look.pitch += ((behind ? 0 : pitch) - look.pitch) * k;
    }
    // talking: a nod on each stressed syllable (a spring kicked when the voice jumps)
    beatCool -= dt;
    if (level - lastLevel > 0.12 && level > 0.25 && beatCool <= 0) { nodV += 1.6 * e; beatCool = 0.28; }
    lastLevel = level;
    nodV += (-nod * 90 - nodV * 12) * dt;
    nod += nodV * dt;
    tilt += (tiltGoal - tilt) * (1 - Math.exp(-dt * 4));
    const neck = bone("neck");
    const w = oneShot ? 0.4 : 1;    // a clip that moves the head itself gets less on top
    if (neck) add(neck, look.pitch * 0.4 * w + nod * 0.03, look.yaw * 0.4 * w, tilt * 0.5);
    if (head) add(head, look.pitch * 0.6 * w + nod * 0.05, look.yaw * 0.6 * w, tilt * 0.5);

    // blinking: every 2-6 s, now and then twice
    if (has("blink")) {
      blinkAt -= dt;
      if (blinkAt <= 0 && blinkT < 0) { blinkT = 0; blinkAt = 2 + Math.random() * 4; if (Math.random() < 0.15) blinkAt = 0.35; }
      let bv = 0;
      if (blinkT >= 0) { blinkT += dt; bv = Math.sin(Math.min(1, blinkT / 0.16) * Math.PI); if (blinkT > 0.16) blinkT = -1; }
      expr.setValue("blink", bv);
    }
    // the mouth follows the voice: open with the level, rounder for low sounds, wider for high ones
    let low = 0, high = 0;
    if (freq && level > 0.02) {
      const band = (a, b) => { let s = 0, n = 0; for (let i = Math.floor(a / binHz); i <= Math.min(freq.length - 1, Math.floor(b / binHz)); i++) { s += freq[i]; n++; } return n ? s / n / 255 : 0; };
      low = band(150, 600); high = band(1800, 4000);
    }
    // the mouth follows the voice envelope: open fast, close even faster, and drop to zero the moment the level
    // goes quiet (a held mid-level would keep it sagging open between words)
    const kk = 1 - Math.exp(-dt * 45);
    const kc = 1 - Math.exp(-dt * 110);
    const step = (cur, goal) => cur + (goal - cur) * (goal > cur ? kk : kc);
    const gate = level > 0.05 ? 1 : 0;
    // aa / ou / ih compete for the same mouth, so take the dominant shape only; running all three together is
    // what stretched the mouth wide open
    let aa = gate * Math.min(1, level * 1.6);
    const ouW = low > high * 1.6 ? 0.6 : 0;
    const ihW = high > low * 0.8 ? 0.5 : 0;
    let ou = gate * level * ouW, ih = gate * level * ihW;
    const total = aa + ou + ih;
    if (total > 1) { const k = 1 / total; aa *= k; ou *= k; ih *= k; }
    mouth.aa = step(mouth.aa, aa);
    mouth.ou = step(mouth.ou, ou);
    mouth.ih = step(mouth.ih, ih);
    for (const [k, v] of Object.entries(mouth)) if (has(k)) expr.setValue(k, v);
    smile = Math.max(0, smile - dt * 0.35);
    if (has("happy")) expr.setValue("happy", Math.min(1, smile) * 0.7);

    // idle: another idle now and then, and a habit after a quiet spell
    if (state === "idle" && level < 0.02) {
      idleSince += dt;
      nextIdleSwap -= dt;
      if (nextIdleSwap <= 0 && !oneShot) {
        nextIdleSwap = 25 + Math.random() * 20;
        const others = (pools.idle || []).filter((x) => x !== base);
        if (others.length) {
          const prev = base;
          base = others[Math.floor(Math.random() * others.length)];
          baseKind = null;
          baseHeld = false;
          fadeTo(base, 1.2);
          prev?.fadeOut(1.2);
        }
      }
      if (cfg.idle_life && idleSince > habitAt && !oneShot) {
        idleSince = 0;
        habitAt = 45 + Math.random() * 60;
        playOnce(Math.random() < 0.5 ? "stretch" : "yawn");
      }
    } else idleSince = 0;
  }

  return {
    ready: clipsReady,
    get busy() { return !!oneShot || Math.abs(nodV) > 0.01 || blinkT >= 0; },
    get hasClips() { return !!base; },
    update,
    setState(s) {
      state = s;
      if (s === "thinking" || s === "working") setBase("thinking");
      else setBase("idle");
      tiltGoal = s === "waiting" ? 0.12 : 0;
    },
    // what the voice is about to say (null when it stops)
    speak(text) {
      if (!text) { tiltGoal = 0; return; }
      if (cfg.gestures && GREETING.test(text)) playOnce("wave");
      else if (cfg.gestures && UNSURE.test(text)) playOnce("shrug");
      tiltGoal = QUESTION.test(text) ? 0.1 : 0;
    },
    react(kind) {
      if (kind === "done") { smile = 1.4; nodV += 1.2; }
      else if (kind === "error") { nodV -= 0.8; }
      else if (kind === "notice") { tiltGoal = 0.12; }
    },
    configure(c = {}) {
      if (c.energy != null) cfg.energy = +c.energy;
      if (c.gestures != null) cfg.gestures = !!c.gestures;
      if (c.idle_life != null) cfg.idle_life = !!c.idle_life;
    },
    dispose() { disposed = true; mixer.stopAllAction(); mixer.uncacheRoot(vrm.scene); },
  };
}
