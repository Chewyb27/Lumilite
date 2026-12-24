// The parts of Lumi's body that Lumilite's avatars share, put together for avatar_anim.js:
//
//   hand_pose.js      every finger, every frame: relaxed at rest, opening as the hand moves, never quite still
//   gestures.js       wave, nod, head shake, shrug: planned afresh each time, played over whatever the body is doing
//   joint_limits.js   every joint held to what a person's does, sudden movement softened
//
// Those three are Lumi's own files, copied whole (scripts/sync_lumi_motion.py); what is Lumilite's is here.
//
// The frame (avatar_anim.js update):
//   beforeFrame()             takes off what these layers added last frame, last one first
//   ... the clip (mixer) or the resting arms, breathing, the head following the camera ...
//   afterPose(dt, {...})      fingers, gestures, [the embodiment], joint limits
//   ... arms out of the outfit; then the face and the eyes (room.js) ...
//
// The embodiment is the seat for Lumi's body control (server/static/body/*, phase 2). setEmbodiment(e) puts it between
// the gestures and the limits:
//   e.beforeFrame()           take off what it wrote last frame
//   e.update(dt, { talking }) pose the bones it controls
//   e.owns()                  { left, right, torso } it is solving this frame, or null: the limits leave those alone
//   e.curl(side)              how curled it wants a hand (0 open .. 1 fist), or null
//   e.handBusy(side)          is that hand doing something a gesture mustn't take it from?

import { createHands } from "./hand_pose.js";
import { createGestureLayer, planGesture, GESTURE_NAMES } from "./gestures.js";
import { createJointLimits } from "./joint_limits.js";

export { GESTURE_NAMES };
const GESTURE_CURL = 0.06;         // a waving or shrugging hand is open, its fingers long
const STALE_MS = 500;              // after a gap this long (the window was hidden) nothing is smoothed from the old pose

// a fist, for curls past the relaxed hand (Lumi's RIGHT_FIST_BONES / LEFT_FIST_BONES): degrees, in each hand's signs
function fistOf(side) {
  const s = side === "right" ? 1 : -1, out = {};
  for (const f of ["Index", "Middle", "Ring", "Little"]) for (const j of ["Proximal", "Intermediate", "Distal"]) out[`${side}${f}${j}`] = [0, 0, s * 61.25];
  out[`${side}ThumbProximal`] = [0, s * -50, 0];
  out[`${side}ThumbDistal`] = [0, s * -70, 0];
  return out;
}
const FISTS = { right: fistOf("right"), left: fistOf("left") };

/** Where each bone rests, in the model's own frame (Lumi's vrmRestPositions). */
export function restPositions(THREE, humanoid) {
  const pose = humanoid.normalizedRestPose, boneOf = new Map(), out = {};
  for (const name of Object.keys(pose)) {
    const node = humanoid.getNormalizedBoneNode(name);
    if (node) boneOf.set(node, name);
  }
  const at = (name) => {
    if (out[name]) return out[name];
    let p = humanoid.getNormalizedBoneNode(name).parent;
    while (p && !boneOf.has(p)) p = p.parent;
    const base = p ? at(boneOf.get(p)) : new THREE.Vector3();
    return (out[name] = base.clone().add(new THREE.Vector3().fromArray(pose[name].position || [0, 0, 0])));
  };
  for (const name of boneOf.values()) at(name);
  return out;
}

export function createBodyLayers({ THREE, vrm, camera = null }) {
  const getBone = (n) => vrm.humanoid.getNormalizedBoneNode(n);
  const front = (vrm.lookAt?.faceFront ?? new THREE.Vector3(0, 0, vrm.meta?.metaVersion === "0" ? -1 : 1)).clone().normalize();
  // a layer a model can't have (no fingers, an odd skeleton) is left out; the others still run
  const make = (what, f) => { try { return f(); } catch (e) { console.warn(`${what} unavailable for this avatar:`, e?.message || e); return null; } };
  const rest = make("rest pose", () => restPositions(THREE, vrm.humanoid));
  const hands = make("hands", () => createHands({ THREE, getBone, fist: () => FISTS }));
  const gestures = rest && make("gestures", () => createGestureLayer({ THREE, getBone, root: vrm.scene, rest, front, focus: () => camera?.position ?? null }));
  const limits = rest && make("joint limits", () => createJointLimits({ THREE, getBone, rest, front }));
  let embodiment = null, last = 0;

  // which side of the avatar the person (the camera) is on: -1 the avatar's right .. 1 its left
  const local = new THREE.Vector3(), left = new THREE.Vector3().crossVectors(new THREE.Vector3(0, 1, 0), front);
  function toward() {
    if (!camera) return 0;
    vrm.scene.worldToLocal(local.copy(camera.position));
    return Math.max(-1, Math.min(1, Math.atan2(local.dot(left), Math.max(0.05, local.dot(front))) / (Math.PI / 2)));
  }

  return {
    beforeFrame() {
      const now = performance.now();
      limits?.undo();
      embodiment?.beforeFrame?.();
      gestures?.beforeFrame();
      if (now - last > STALE_MS) limits?.reset();
      last = now;
    },
    /** curl: how curled the hands rest in this pose (0 open, 0.3 relaxed, 1 a fist); left out, the hands find their own. */
    afterPose(dt, { talking = false, curl } = {}) {
      const curlOf = (side) => (gestures?.usesArm(side) ? GESTURE_CURL : embodiment?.curl?.(side) ?? curl);
      hands?.update(dt, { left: curlOf("left"), right: curlOf("right"), talking });
      gestures?.afterFrame(dt);
      embodiment?.update?.(dt, { talking });
      limits?.apply(dt, { skip: embodiment?.owns?.() ?? null });
    },
    /** Wave, nod, shake or shrug. ctx: { talking, energy 0..1, side, seed }. False when it can't be played now. */
    gesture(name, { seed, ...ctx } = {}) {
      if (!gestures || !GESTURE_NAMES.includes(name)) return false;
      const busy = { left: !!embodiment?.handBusy?.("left"), right: !!embodiment?.handBusy?.("right") };
      if (name === "wave" && busy.left && busy.right) return false;
      const full = { toward: toward(), ...ctx, busy };
      if (name === "shrug" && seed === undefined && !busy.left && !busy.right) {
        // About a quarter of the planned shrugs lift the shoulders only, and arms hanging at the sides swing out with
        // them like a doll's: take one that opens the hands.
        const last = gestures.lastPlan("shrug");
        do seed = Math.floor(Math.random() * 2 ** 32); while (!planGesture("shrug", { ...full, last }, seed)?.arms);
      }
      return !!gestures.play(name, full, seed);
    },
    get playing() { return gestures?.playing ?? null; },
    setEmbodiment(e) { embodiment?.beforeFrame?.(); embodiment = e || null; },
    // for checks
    get limits() { return limits; },
    get hands() { return hands; },
  };
}
