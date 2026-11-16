// How the avatar moves. Nothing here is played back from a file: a handful of numbers (where the eyes look, how far
// the head turns, how the weight sits, what the arms are doing) each chase a target on a spring, and the target comes
// from what the agent is doing right now. Small slow noise on top keeps a held pose alive.
//
//   idle       stands relaxed, weight drifting from one leg to the other, looks at you and now and then away
//   thinking   eyes up and to one side, head tilted, a hand comes up to the chin
//   working    head down towards the work, leaning in a little, hands up in front; glances back at you sometimes
//   waiting    (an approval is open) turns fully to you, leans in, head tilted, brows up
//   replying   looks at you; the head and one hand move with the voice when it is spoken
//   react("done") a nod and a smile; react("error") a small wince
//
// The arms are only aimed here. room.js runs the body-collision pass afterwards, so on any build of avatar they rest
// against the body instead of passing through it.

const TAU = Math.PI * 2;
const clamp = (v, lo, hi) => Math.max(lo, Math.min(hi, v));
const rand = (lo, hi) => lo + Math.random() * (hi - lo);

// Three slow sines that never line up: smooth, wandering, in -1..1.
function drift(t, seed) {
  return (Math.sin(t * 0.731 + seed * 12.9) + Math.sin(t * 0.419 + seed * 78.2) * 0.7 + Math.sin(t * 1.283 + seed * 37.7) * 0.4) / 2.1;
}

// A critically damped spring: x follows the target without overshooting; `speed` is how quick (per second).
class Spring {
  constructor(x = 0) { this.x = x; this.v = 0; }
  step(target, speed, dt) {
    this.v += (speed * speed * (target - this.x) - 2 * speed * this.v) * dt;
    this.x += this.v * dt;
    return this.x;
  }
  kick(v) { this.v += v; }
}

// Each state's pose. Angles in radians; `side` (+1 or -1) is picked when the state starts, so thinking does not
// always look the same way. gaze: where the eyes go relative to the viewer (yaw towards `side`, pitch + is down).
const POSES = {
  idle:     { gaze: [0, 0],        head: [0, 0, 0],          lean: 0,     twist: 0,    near: [0, 0, 0],          far: [0, 0, 0],          breath: 0.24, blink: [2.2, 6.0] },
  thinking: { gaze: [0.42, -0.2],  head: [0.16, -0.07, 0.1], lean: -0.02, twist: 0.05, near: [0.62, 0.95, 2.05], far: [0, 0.1, 0.1],      breath: 0.19, blink: [3.5, 8.0] },
  working:  { gaze: [-0.12, 0.3],  head: [-0.05, 0.17, 0],   lean: 0.05,  twist: 0,    near: [0.2, 0.3, 1.0],    far: [0.2, 0.3, 1.0],    breath: 0.27, blink: [2.5, 6.0] },
  waiting:  { gaze: [0, 0],        head: [0, 0.02, 0.11],    lean: 0.045, twist: 0,    near: [0, 0, 0],          far: [0, 0, 0],          breath: 0.26, blink: [1.8, 4.5] },
  replying: { gaze: [0, 0],        head: [0, 0, 0.03],       lean: 0.02,  twist: 0,    near: [0.12, 0.2, 0.55],  far: [0, 0, 0],          breath: 0.27, blink: [2.0, 5.0] },
};

export function createAvatarMotion({ THREE, vrm, scene, camera, armDown, elbowBend }) {
  const hum = vrm.humanoid;
  const bone = (n) => hum.getNormalizedBoneNode(n);
  const B = {};
  for (const n of ["hips", "spine", "chest", "upperChest", "neck", "head", "leftShoulder", "rightShoulder",
    "leftUpperArm", "rightUpperArm", "leftLowerArm", "rightLowerArm", "leftHand", "rightHand",
    "leftUpperLeg", "rightUpperLeg", "leftFoot", "rightFoot"]) B[n] = bone(n);

  const hipsRest = B.hips ? B.hips.position.clone() : new THREE.Vector3();
  // leg length, for keeping the feet where they are while the hips shift
  let legLen = 0.8;
  if (B.leftUpperLeg && B.leftFoot) {
    vrm.scene.updateMatrixWorld(true);
    const a = new THREE.Vector3(), b = new THREE.Vector3();
    legLen = Math.max(0.3, B.leftUpperLeg.getWorldPosition(a).distanceTo(B.leftFoot.getWorldPosition(b)));
  }

  // the eyes follow a point in the room; three-vrm turns that into eye bones or eye expressions
  const gazePoint = new THREE.Object3D();
  scene.add(gazePoint);
  if (vrm.lookAt) vrm.lookAt.target = gazePoint;

  const S = {};
  for (const k of ["gazeYaw", "gazePitch", "headYaw", "headPitch", "headRoll", "lean", "twist", "sway",
    "nearFwd", "nearIn", "nearBend", "farFwd", "farIn", "farBend", "nod", "happy", "sad", "brows", "talk"]) S[k] = new Spring();

  let state = "idle", side = 1, t = 0, breathPhase = 0;
  let glanceUntil = 0, nextGlance = rand(2, 5), glance = [0, 0];
  let swayTarget = rand(0.008, 0.016) * (Math.random() < 0.5 ? -1 : 1), nextSway = rand(5, 10);
  let blinkAt = rand(1, 3), blinkT = -1, blinkAgain = false;
  let glowHappy = 0, glowSad = 0;
  const headWorld = new THREE.Vector3(), toCam = new THREE.Vector3();

  function setState(s) {
    const next = POSES[s] ? s : "idle";
    if (next === state) return;
    state = next;
    if (next === "thinking") side = Math.random() < 0.5 ? -1 : 1;
    glanceUntil = 0;
    nextGlance = t + rand(1.5, 4);
    blinkAt = Math.min(blinkAt, t + 0.15);          // people blink as their attention moves
  }

  function react(kind) {
    if (kind === "done") { S.nod.kick(1.6); glowHappy = 2.4; }
    else if (kind === "error") { glowSad = 3; S.headRoll.kick(-0.5); }
    else if (kind === "notice") { S.brows.kick(2.5); blinkAt = Math.min(blinkAt, t + 0.1); }
  }

  function arm(sideName, s, fwd, inward, bend, lift) {
    const upper = B[`${sideName}UpperArm`], lower = B[`${sideName}LowerArm`], hand = B[`${sideName}Hand`];
    // upper arm: hanging (z), turned in so the elbow folds across the body (y), swung forward (x)
    if (upper) upper.rotation.set(-fwd, s * inward, s * armDown);
    if (lower) lower.rotation.set(0, s * (elbowBend + bend), 0);
    if (hand) hand.rotation.set(0, s * bend * 0.08, s * (0.06 + lift));
  }

  function update(dt, { level = 0 } = {}) {
    dt = Math.min(dt, 0.05);
    t += dt;
    const P = POSES[state];
    const speaking = level > 0.04;

    // ---- where the eyes go: the state's own direction, with glances
    if (t > nextGlance) {
      const away = state === "idle" ? Math.random() < 0.4 : Math.random() < 0.3;
      if (state === "idle" || state === "replying" || state === "waiting") {
        glance = away && state === "idle" ? [rand(-0.4, 0.4), rand(-0.1, 0.14)] : [rand(-0.04, 0.04), rand(-0.03, 0.03)];
        glanceUntil = t + (away ? rand(0.8, 2.2) : rand(1.5, 4));
      } else {                                      // thinking, working: mostly held, sometimes back to the viewer
        glance = away ? [-P.gaze[0] * side, -P.gaze[1]] : [rand(-0.08, 0.08), rand(-0.05, 0.05)];
        glanceUntil = t + (away ? rand(0.6, 1.3) : rand(1.5, 3.5));
      }
      nextGlance = glanceUntil + rand(0.3, state === "idle" ? 3.5 : 2.5);
      if (away && Math.random() < 0.6) blinkAt = Math.min(blinkAt, t + 0.05);
    }
    const g = t < glanceUntil ? glance : [0, 0];
    const gazeYaw = S.gazeYaw.step(P.gaze[0] * side + g[0], 9, dt);
    const gazePitch = S.gazePitch.step(P.gaze[1] + g[1], 9, dt);

    // ---- the head follows the eyes part of the way, later and slower, plus the state's own set of the head
    const bob = speaking ? level * 0.05 * Math.sin(t * 7.3) : 0;
    const headYaw = S.headYaw.step(P.head[0] * side + gazeYaw * 0.4 + drift(t * 0.5, 1) * 0.035, 3.6, dt);
    const headPitch = S.headPitch.step(P.head[1] + gazePitch * 0.4 + drift(t * 0.45, 2) * 0.02 + bob, 3.6, dt);
    const headRoll = S.headRoll.step(P.head[2] * side + drift(t * 0.35, 3) * 0.025, 3, dt);
    const nod = S.nod.step(0, 5.5, dt);

    // ---- breathing, and the weight moving from leg to leg
    breathPhase += dt * P.breath * TAU;
    const breath = Math.sin(breathPhase);
    if (t > nextSway) {
      const reach = state === "idle" ? rand(0.01, 0.02) : rand(0.004, 0.009);
      swayTarget = -Math.sign(swayTarget || 1) * reach;
      nextSway = t + rand(6, 14);
    }
    const sway = S.sway.step(swayTarget, 1.1, dt);
    const lean = S.lean.step(P.lean, 2.2, dt);
    const twist = S.twist.step(P.twist * side + drift(t * 0.3, 4) * 0.015, 2, dt);

    const hipRoll = sway * 2.4;
    const legSwing = Math.atan2(sway, legLen);
    if (B.hips) {
      B.hips.position.set(hipsRest.x + sway, hipsRest.y - Math.abs(sway) * 0.12, hipsRest.z);
      B.hips.rotation.set(lean * 0.3, twist * 0.3, hipRoll);
    }
    for (const n of ["leftUpperLeg", "rightUpperLeg"]) if (B[n]) B[n].rotation.set(-lean * 0.3, 0, -legSwing - hipRoll);
    for (const n of ["leftFoot", "rightFoot"]) if (B[n]) B[n].rotation.set(0, 0, legSwing);
    if (B.spine) B.spine.rotation.set(lean * 0.5 - breath * 0.006, twist * 0.4, -hipRoll * 0.9);
    if (B.chest) B.chest.rotation.set(lean * 0.3 - breath * 0.012, twist * 0.3, -hipRoll * 0.25);
    if (B.upperChest) B.upperChest.rotation.set(-breath * 0.01, 0, 0);
    if (B.leftShoulder) B.leftShoulder.rotation.set(0, 0, breath * 0.012);
    if (B.rightShoulder) B.rightShoulder.rotation.set(0, 0, -breath * 0.012);
    // the head stays level while the chest rises under it
    const neckX = (headPitch + nod * 0.5) * 0.4 + breath * 0.012 - lean * 0.5;
    if (B.neck) B.neck.rotation.set(neckX, headYaw * 0.4, headRoll * 0.35);
    if (B.head) B.head.rotation.set((headPitch + nod * 0.5) * 0.6 + breath * 0.008, headYaw * 0.6, headRoll * 0.65);

    // ---- arms: `near` is the arm on the side the state turned to (the hand that comes up to the chin)
    const talk = S.talk.step(speaking ? clamp(level * 1.6, 0, 1) : 0, 6, dt);
    const fidget = state === "working" ? 1 : 0;
    const beat = talk * (0.25 + 0.2 * Math.sin(t * 3.1));
    const near = [S.nearFwd.step(P.near[0] + beat * 0.3, 3.2, dt), S.nearIn.step(P.near[1], 3.2, dt),
      S.nearBend.step(P.near[2] + beat + fidget * 0.05 * Math.sin(t * 5.2), 3.4, dt)];
    const far = [S.farFwd.step(P.far[0], 3.0, dt), S.farIn.step(P.far[1], 3.0, dt),
      S.farBend.step(P.far[2] + fidget * 0.05 * Math.sin(t * 4.4 + 1.7), 3.2, dt)];
    // side +1 turns towards the avatar's own left (+X)
    const leftIsNear = side > 0;
    const L = leftIsNear ? near : far, R = leftIsNear ? far : near;
    arm("left", -1, L[0], L[1], L[2], fidget * 0.05 * Math.sin(t * 6.1));
    arm("right", 1, R[0], R[1], R[2], fidget * 0.05 * Math.sin(t * 5.6 + 2));

    // ---- eyes
    if (B.head && vrm.lookAt) {
      B.head.getWorldPosition(headWorld);
      toCam.copy(camera.position).sub(headWorld);
      const yaw = Math.atan2(toCam.x, toCam.z) + gazeYaw;
      const pitch = Math.atan2(toCam.y, Math.hypot(toCam.x, toCam.z)) - gazePitch;
      gazePoint.position.set(headWorld.x + Math.sin(yaw) * Math.cos(pitch) * 2, headWorld.y + Math.sin(pitch) * 2,
        headWorld.z + Math.cos(yaw) * Math.cos(pitch) * 2);
    }

    // ---- face
    const em = vrm.expressionManager;
    if (em) {
      glowHappy = Math.max(0, glowHappy - dt);
      glowSad = Math.max(0, glowSad - dt);
      const happy = S.happy.step(clamp(glowHappy, 0, 1) * 0.6 + (state === "replying" ? 0.12 : 0), 5, dt);
      const sad = S.sad.step(clamp(glowSad, 0, 1) * 0.35, 4, dt);
      const brows = S.brows.step(state === "waiting" ? 0.22 : 0, 5, dt);
      em.setValue("happy", clamp(happy, 0, 1));
      em.setValue("sad", clamp(sad, 0, 1));
      em.setValue("surprised", clamp(brows, 0, 0.5));
      em.setValue("relaxed", state === "idle" ? 0.12 : 0);
      em.setValue("aa", clamp(level * 1.4, 0, 1) * (1 - 0.4 * clamp(happy, 0, 1)));
      if (blinkT < 0 && t > blinkAt) blinkT = 0;
      if (blinkT >= 0) {
        blinkT += dt;
        em.setValue("blink", Math.sin(clamp(blinkT / 0.15, 0, 1) * Math.PI));
        if (blinkT > 0.15) {
          blinkT = -1;
          em.setValue("blink", 0);
          blinkAgain = !blinkAgain && Math.random() < 0.18;       // now and then a double blink
          blinkAt = t + (blinkAgain ? 0.12 : rand(P.blink[0], P.blink[1]));
        }
      }
    }
  }

  function dispose() {
    gazePoint.parent?.remove(gazePoint);
    if (vrm.lookAt && vrm.lookAt.target === gazePoint) vrm.lookAt.target = null;
  }

  return { update, setState, react, dispose, get state() { return state; } };
}
