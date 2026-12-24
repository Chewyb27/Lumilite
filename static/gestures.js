// Simple gestures she chooses herself -- wave, nod, head shake, shrug -- as one cheap call that always reads as what
// it is, and never plays the same way twice.
//
//   planGesture(name, ctx, seed)   pure: picks this play's hand, size, height, tempo, number of swings, how much her
//                                  head and torso join in, finger timing... from a seeded random stream, steered by
//                                  the context (seated, talking, a busy hand, which side the person is on, her energy)
//                                  and nudged away from the last play of the same gesture
//   sampleGesture(plan, t)         pure: where that play is at time t (envelope, swing angles, head/torso offsets)
//   createGestureLayer({...})      per character: plays plans on her bones, over whatever she is doing (idle clip,
//                                  sitting, talking hands): the arm by two-bone IK to a hand target beside her head,
//                                  the palm turned to the person, the forearm swinging about the elbow with the wrist
//                                  lagging behind; blended in and out from the pose underneath, so it returns to
//                                  whatever she is doing by then
//
// Frame order (app.js): beforeFrame() with the other layers' undos (just before the motion layer's), afterFrame(dt)
// after the motion layer and before the joint limits / body controller / arm collision, so a gesture still gets human
// joint ranges, smoothing and collision with her body. Like the motion layer it undoes exactly what it wrote.
//
// No three-vrm dependency: getBone returns normalized bones (identity at the T-pose), rest gives their rest
// positions, so the same file runs in Node tests on a bare skeleton (tools/motion_service/gestures_test.mjs).

const DEG = Math.PI / 180;
const INWARD_SHARE = 0.55;   // the inward half of a wave's swing, as a share of the outward half
const FACE_CLEAR = 0.36;     // the waving hand's wrist stays at least this far (arm lengths) out from her head's centre
const ARM_TAKEOVER = 0.3;
// Seen from the camera, no part of the waving hand (wrist, palm, fingertips) comes nearer her face than this (metres
// at an arm of 0.52 m, scaled with the arm): the world-space clearance above kept the hand off her head, but at a 3/4
// view a hand beside her head and a little forward still swung in over her face and hair (2026-11-26).
const FACE_SIGHT_CLEAR = 0.19;
const HAND_POINTS = [0, 0.45, 1];   // wrist, palm, fingertips, as fractions of the hand's length    // the arm's rotation blend is done by this much of the way in (the IK path does the rest)
export const GESTURE_NAMES = ['wave', 'nod', 'shake', 'shrug'];

// ---------- seeded randomness ----------

export function makeRng(seed) {
  let a = (seed >>> 0) || 0x9e3779b9;
  return () => {   // mulberry32
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}
export const randomSeed = () => (Math.random() * 4294967296) >>> 0;

const clamp = (x, a, b) => Math.min(b, Math.max(a, x));
const smoother = (x) => { x = clamp(x, 0, 1); return x * x * x * (x * (x * 6 - 15) + 10); };
const lerp = (a, b, k) => a + (b - a) * k;

// ---------- which hand ----------

// ctx.busy: { left, right } -- a hand that's holding something or on a deliberate goal stays where it is.
// ctx.toward: where the person is, -1 (her right) .. 1 (her left): you wave with the hand on their side rather than
// across your body. Otherwise mostly the right hand, sometimes the left.
export function chooseSide(ctx = {}, r = Math.random) {
  const busy = ctx.busy || {};
  if (busy.right && !busy.left) return 'left';
  if (busy.left && !busy.right) return 'right';
  let pRight = 0.66;
  const toward = Number(ctx.toward) || 0;
  if (toward > 0.3) pRight -= 0.4 * Math.min(1, (toward - 0.3) / 0.5 + 0.5);
  else if (toward < -0.3) pRight += 0.22;
  return r() < clamp(pRight, 0.08, 0.92) ? 'right' : 'left';
}

// ---------- plans ----------

// A few numbers that tell two plays of the same gesture apart, each scaled to about 0..1 over its range. Consecutive
// plays must differ by at least MIN_APART here, or the plan is rolled again.
function signature(p) {
  switch (p.name) {
    case 'wave': return [p.side === 'left' ? 1 : 0, p.cycles / 4, p.freq / 2.8, p.swing / 30, p.hand[1] / 0.5, p.hand[0] / 0.5, p.dev / 26];
    case 'nod': return [p.count / 3, p.depth / 14, p.period / 0.5, (p.tilt + 6) / 12];
    case 'shake': return [p.halves / 6, p.amp / 22, p.half / 0.34, (p.tilt + 5) / 10];
    case 'shrug': return [p.shoulder / 28, p.hold / 0.6, (p.tilt + 10) / 20, p.asym, p.arms];
    default: return [];
  }
}
export const MIN_APART = 0.12;
export function planDistance(a, b) {
  if (!a || !b || a.name !== b.name) return Infinity;
  const x = signature(a), y = signature(b);
  return Math.sqrt(x.reduce((s, v, i) => s + (v - y[i]) ** 2, 0) / Math.max(1, x.length));
}

function planWave(r, ctx, side) {
  const between = (a, b) => a + r() * (b - a);
  const energy = clamp(ctx.energy ?? 0.5, 0, 1);
  // style: classic = forearm swings about the elbow; small = hand nearer the shoulder, mostly the wrist going; big =
  // higher and wider, the whole arm joining in. Energy leans toward big, talking or sitting toward smaller ones.
  const wBig = 0.18 + 0.4 * energy - (ctx.talking ? 0.12 : 0) - (ctx.seated ? 0.08 : 0);
  const wSmall = 0.2 + 0.3 * (1 - energy) + (ctx.talking ? 0.15 : 0);
  const pick = r() * (1 + wBig + wSmall);
  const style = ['big', 'small', 'classic'].includes(ctx.style) ? ctx.style   // forced (debug checks)
    : pick < wBig ? 'big' : pick < wBig + wSmall ? 'small' : 'classic';
  const S = {
    // hand target from the shoulder, in arm lengths: [out, up, forward]; swing (deg) of the forearm about the elbow;
    // dev = wrist side-to-side (deg); flex = wrist flapping toward the palm (deg); freq (Hz); cycles
    classic: { hand: [[0.42, 0.54], [0.3, 0.44], [0.08, 0.2]], swing: [15, 24], dev: [8, 15], flex: [0, 6], freq: [1.7, 2.5], cycles: [2, 4] },
    small: { hand: [[0.42, 0.52], [0.26, 0.36], [0.1, 0.2]], swing: [6, 11], dev: [12, 22], flex: [8, 20], freq: [2.0, 2.8], cycles: [2, 4] },
    big: { hand: [[0.44, 0.58], [0.42, 0.56], [0.08, 0.2]], swing: [20, 30], dev: [6, 12], flex: [0, 5], freq: [1.3, 2.0], cycles: [2, 4] },
  }[style];
  const cycles = Math.round(between(S.cycles[0] - 0.49, S.cycles[1] + 0.49));
  const freq = between(...S.freq);
  const raise = between(0.34, 0.52) * (style === 'big' ? 1.1 : 1);
  const settle = between(0, 0.1);
  const lower = between(0.48, 0.75);
  const swingT = cycles / freq;
  return {
    name: 'wave', side, style,
    hand: S.hand.map(([a, b]) => between(a, b)),
    swing: between(...S.swing), dev: between(...S.dev), flex: between(...S.flex),
    lag: between(0.5, 1.1),                     // how far the wrist trails the forearm (radians of the swing)
    freq, cycles, raise, settle, lower,
    startDir: r() < 0.5 ? -1 : 1,               // first swing outward or inward
    wobble: between(0.03, 0.08),                // tempo drifts a little within the wave
    wobblePhase: between(0, Math.PI * 2),
    decay: between(0.05, 0.3),                  // the last swings a little smaller than the first
    elbowSway: style === 'big' ? between(0.08, 0.18) : between(0, 0.07),
    palmYaw: between(-12, 12),                  // the palm faces the person, give or take
    palmTilt: between(-6, 10),                  // tipped back a little or not
    pole: [between(0.65, 0.9), between(-0.7, -0.45), between(-0.25, 0.05)],
    headTilt: between(2, 7), headLift: between(0, 4), headLead: between(-0.08, 0.12), headBob: between(0.3, 1.4),
    torsoLean: between(0.5, 2.5) * (style === 'big' ? 1.4 : 1), torsoTwist: between(0, style === 'big' ? 6 : 3),
    shoulder: between(3, style === 'big' ? 11 : 8),
    fingerSpread: between(4, 11), fingerOpen: between(4, 12), fingerRipple: between(2, 7), fingerLag: between(0.25, 0.6),
    duration: raise + settle + swingT + lower * 0.8,
    swingStart: raise * 0.72 + settle,
  };
}

function planNod(r, ctx) {
  const between = (a, b) => a + r() * (b - a);
  const energy = clamp(ctx.energy ?? 0.5, 0, 1);
  const count = r() < 0.25 + 0.25 * energy ? (r() < 0.35 ? 3 : 2) : (r() < 0.45 ? 1 : 2);
  const period = between(0.36, 0.52) * (ctx.talking ? 0.9 : 1);
  return {
    name: 'nod', count, period,
    periods: Array.from({ length: count }, () => period * between(0.88, 1.12)),
    depth: between(6, 13) * (count === 1 ? 1.15 : 1), decay: between(0.5, 0.82),
    lift: between(0.5, 3),                       // chin comes up a touch before going down
    tilt: between(-6, 6), turn: between(-4, 4), neckShare: between(0.28, 0.45), chest: between(0, 1.6),
    duration: 0,
  };
}

function planShake(r, ctx) {
  const between = (a, b) => a + r() * (b - a);
  const halves = Math.round(between(2.6, 6.4));
  const half = between(0.22, 0.34);
  return {
    name: 'shake', halves, half, amp: between(10, 21), decay: between(0.72, 0.92),
    startDir: r() < 0.5 ? -1 : 1, chinDown: between(1.5, 6), tilt: between(-5, 5), neckShare: between(0.3, 0.45),
    duration: halves * half + 0.12,
  };
}

function planShrug(r, ctx) {
  const between = (a, b) => a + r() * (b - a);
  const busy = ctx.busy || {};
  const arms = busy.left || busy.right ? 0 : (r() < (ctx.seated ? 0.55 : 0.75) ? 1 : 0);
  const raise = between(0.2, 0.34), hold = between(0.22, 0.6), lower = between(0.45, 0.72);
  return {
    name: 'shrug', arms, raise, hold, lower,
    shoulder: between(18, 28), asym: between(0, 0.45), heavySide: r() < 0.5 ? 'left' : 'right',
    // forearms out from elbows kept near her ribs; seated, higher and further forward, clear of the armrests and her lap
    hand: ctx.seated ? [between(0.18, 0.28), between(-0.42, -0.34), between(0.42, 0.52)] : [between(0.2, 0.3), between(-0.56, -0.46), between(0.3, 0.4)],
    palmUp: between(55, 85), tilt: between(-10, 10), chin: between(-4, 2), lean: between(-2.5, -0.5),
    pole: [between(0.15, 0.35), between(-0.95, -0.8), between(-0.45, -0.25)],
    duration: raise + hold + lower,
  };
}

// The plan for one play. ctx: { seated, talking, energy 0..1, busy {left,right}, toward -1..1, last }. ctx.last is
// the previous plan of this gesture: if the new one comes out too close to it, it's rolled again (up to 6 times).
export function planGesture(name, ctx = {}, seed = randomSeed()) {
  if (!GESTURE_NAMES.includes(name)) return null;
  let best = null;
  for (let attempt = 0; attempt < 7; attempt++) {
    const s = (seed + attempt * 0x9e3779b1) >>> 0;
    const r = makeRng(s);
    let p;
    if (name === 'wave') p = planWave(r, ctx, ctx.side || chooseSide(ctx, r));
    else if (name === 'nod') p = planNod(r, ctx);
    else if (name === 'shake') p = planShake(r, ctx);
    else p = planShrug(r, ctx);
    if (name === 'nod') p.duration = p.periods.reduce((a, b) => a + b, 0) + 0.18;
    p.seed = s;
    const d = planDistance(ctx.last, p);
    if (!best || d > best.d) best = { p, d };
    if (d >= MIN_APART) break;
  }
  return best.p;
}

// ---------- sampling ----------

// Where a play is at time t (seconds from its start). All angles in degrees.
//   w        how far the arm(s) have come into the gesture (0..1), eased both ways
//   swing    forearm angle about the elbow, in the plane of the palm (wave)
//   dev/flex wrist side-to-side / toward the palm (wave)
//   head, torso  { pitch (+ down), yaw (+ to her left), roll (+ toward her right) }
//   shoulder { left, right } collarbone raise
//   fingers  { spread, open, ripple: [index, middle, ring, little] } (wave)
export function sampleGesture(p, t) {
  const out = { w: 0, swing: 0, dev: 0, flex: 0, head: { pitch: 0, yaw: 0, roll: 0 }, torso: { pitch: 0, yaw: 0, roll: 0 },
    shoulder: { left: 0, right: 0 }, fingers: null, done: t >= p.duration };
  if (t < 0 || t >= p.duration) return out;
  if (p.name === 'wave') {
    const sideSign = p.side === 'right' ? 1 : -1;
    const swingT = p.cycles / p.freq;
    const t0 = p.swingStart, t1 = t0 + swingT;
    const lowerAt = t1 - 0.3 / p.freq;
    const up = smoother(t / p.raise);
    const down = 1 - smoother((t - lowerAt) / p.lower);
    out.w = Math.min(up, down);
    const halfC = 0.5 / p.freq;
    const amp = smoother((t - t0) / halfC) * (1 - smoother((t - (t1 - halfC)) / halfC));
    const ts = Math.max(0, t - t0);
    const phase = 2 * Math.PI * p.freq * ts + p.wobble * Math.sin(2 * Math.PI * 0.7 * ts + p.wobblePhase) * 2 * Math.PI * 0.25;
    const fade = 1 - p.decay * clamp(ts / swingT, 0, 1);
    out.swing = p.startDir * p.swing * amp * fade * Math.sin(phase);
    out.dev = p.startDir * p.dev * amp * fade * Math.sin(phase - p.lag);
    out.flex = p.flex * amp * fade * (0.5 + 0.5 * Math.sin(phase - p.lag - Math.PI / 2));
    const wh = Math.min(smoother((t - p.headLead) / (p.raise * 1.2)), down);
    out.head.roll = sideSign * p.headTilt * wh;
    out.head.pitch = -p.headLift * wh + p.headBob * amp * Math.sin(phase * 2 + 0.6) * 0.5;
    out.head.yaw = -sideSign * p.headTilt * 0.35 * wh;
    out.torso.roll = -sideSign * p.torsoLean * out.w + sideSign * p.elbowSway * out.swing * 0.12;
    out.torso.yaw = sideSign * p.torsoTwist * out.w + p.elbowSway * out.swing * 0.25;
    out.shoulder[p.side] = p.shoulder * out.w;
    out.fingers = {
      spread: p.fingerSpread * out.w, open: p.fingerOpen * out.w,
      ripple: [0, 1, 2, 3].map((i) => p.fingerRipple * amp * Math.sin(phase - p.lag - i * p.fingerLag)),
    };
  } else if (p.name === 'nod') {
    let acc = 0, i = 0;
    while (i < p.count && t >= acc + p.periods[i]) { acc += p.periods[i]; i++; }
    let pitch = 0;
    if (i < p.count) {
      const x = (t - acc) / p.periods[i];
      pitch = p.depth * p.decay ** i * Math.sin(Math.PI * x) ** 2;
    }
    const env = smoother(t / 0.2) * (1 - smoother((t - (p.duration - 0.2)) / 0.2));
    pitch -= p.lift * env * (1 - Math.min(1, pitch / (p.depth * 0.4)));
    out.head.pitch = pitch * (1 - p.neckShare);
    out.head.roll = p.tilt * env;
    out.head.yaw = p.turn * env;
    out.neckPitch = pitch * p.neckShare;
    out.torso.pitch = p.chest * Math.min(1, pitch / p.depth) * env;
    out.w = env;
  } else if (p.name === 'shake') {
    const T = p.halves * p.half;
    const ramp = smoother(t / (0.5 * p.half)) * (1 - smoother((t - (T - 0.5 * p.half)) / (0.5 * p.half)));
    const yaw = t < T ? p.startDir * p.amp * p.decay ** (t / p.half) * Math.sin(Math.PI * t / p.half) * ramp : 0;
    const env = smoother(t / 0.15) * (1 - smoother((t - (p.duration - 0.25)) / 0.25));
    out.head.yaw = yaw * (1 - p.neckShare);
    out.neckYaw = yaw * p.neckShare;
    out.head.pitch = p.chinDown * env;
    out.head.roll = p.tilt * env;
    out.w = env;
  } else if (p.name === 'shrug') {
    const up = smoother(t / p.raise);
    const down = 1 - smoother((t - p.raise - p.hold) / p.lower);
    const w = Math.min(up, down);
    out.w = w * p.arms;
    const heavy = p.heavySide;
    out.shoulder.left = p.shoulder * w * (heavy === 'left' ? 1 : 1 - p.asym);
    out.shoulder.right = p.shoulder * w * (heavy === 'right' ? 1 : 1 - p.asym);
    const wh = Math.min(smoother((t - 0.05) / (p.raise * 1.4)), down);
    out.head.roll = p.tilt * wh;
    out.head.pitch = p.chin * wh;
    out.torso.pitch = p.lean * w;
  }
  return out;
}

// ---------- the layer ----------

export function createGestureLayer({ THREE, getBone, root, rest, front = null, focus = () => null }) {
  const V = THREE.Vector3, Q = THREE.Quaternion;
  const UP = new V(0, 1, 0);
  const fwdL = (front ? front.clone() : new V(0, 0, 1)).setY(0).normalize();   // her forward, in her own frame
  const leftL = new V().crossVectors(UP, fwdL).normalize();                    // her left, in her own frame
  const outSign = {};
  const axes = {};
  for (const side of ['left', 'right']) {
    const p = (b) => rest[`${side}${b}`];
    if (!p('UpperArm') || !p('LowerArm') || !p('Hand') || !rest.hips) continue;
    outSign[side] = Math.sign(p('UpperArm').clone().sub(rest.hips).dot(leftL)) || (side === 'left' ? 1 : -1);
    const upper = p('LowerArm').clone().sub(p('UpperArm')).normalize();
    const fore = p('Hand').clone().sub(p('LowerArm')).normalize();
    const finger = (p('MiddleProximal') ? p('MiddleProximal').clone().sub(p('Hand')) : fore.clone()).normalize();
    const hinge = new V().crossVectors(fore, fwdL).normalize();     // elbow flexion axis (joint_limits.js does the same)
    const palm = new V(0, -1, 0);                                   // T-pose: palms down
    palm.addScaledVector(finger, -palm.dot(finger)).normalize();
    const handLen = p('MiddleProximal') ? p('MiddleProximal').distanceTo(p('Hand')) * 2.2 : 0.18;   // wrist to fingertips
    axes[side] = { upper, fore, finger, hinge, palm, handLen };
  }
  // the middle of her face, from the head bone (between the eyes, a little forward)
  const faceOffset = rest.head && rest.leftEye && rest.rightEye
    ? rest.leftEye.clone().add(rest.rightEye).multiplyScalar(0.5).sub(rest.head).addScaledVector(fwdL, 0.02)
    : new V(0, 0.07, 0).addScaledVector(fwdL, 0.06);

  // a rotation that takes the local pair (a1, a2) onto the world pair (b1, b2) (a1 _|_ a2, b1 _|_ b2)
  const _m1 = new THREE.Matrix4(), _m2 = new THREE.Matrix4();
  function pairQuat(a1, a2, b1, b2, out) {
    const a3 = new V().crossVectors(a1, a2), b3 = new V().crossVectors(b1, b2);
    _m1.makeBasis(a1, a2, a3);
    _m2.makeBasis(b1, b2, b3);
    _m2.multiply(_m1.transpose());
    return out.setFromRotationMatrix(_m2);
  }
  const ortho = (v, axis) => v.addScaledVector(axis, -v.dot(axis)).normalize();

  // ---------- undo bookkeeping (the motion layer's pattern) ----------
  const written = new Map();   // bone -> { before, after }
  let frameTouched = new Map();
  function touch(bone) {
    if (!frameTouched.has(bone)) frameTouched.set(bone, bone.quaternion.clone());
  }
  function beforeFrame() {
    for (const [bone, rec] of written) {
      const q = bone.quaternion, w = rec.after;
      if (Math.abs(q.x - w.x) + Math.abs(q.y - w.y) + Math.abs(q.z - w.z) + Math.abs(q.w - w.w) < 1e-6) q.copy(rec.before);
    }
    written.clear();
  }
  function commitFrame() {
    for (const [bone, before] of frameTouched) written.set(bone, { before, after: bone.quaternion.clone() });
    frameTouched = new Map();
  }

  // ---------- helpers on her own frame ----------
  const rootQ = new Q();
  const dirW = (out, up, fwd, side, v = new V()) =>
    v.copy(leftL).multiplyScalar((outSign[side] ?? 1) * out).addScaledVector(UP, up).addScaledVector(fwdL, fwd).applyQuaternion(rootQ);
  const axisW = (axisL, v = new V()) => v.copy(axisL).applyQuaternion(rootQ);
  const pitchAxis = () => new V().crossVectors(UP, fwdL).normalize();   // her left: + rotation pitches the head down

  // rotate a bone about an axis of HER frame by deg (weighted); parents first, so world matrices are fresh
  const _pq = new Q(), _dq = new Q();
  function turn(name, axisL, deg) {
    const bone = getBone(name);
    if (!bone || Math.abs(deg) < 1e-4) return;
    touch(bone);
    bone.parent.updateWorldMatrix(true, false);
    bone.parent.getWorldQuaternion(_pq);
    const a = axisW(axisL).applyQuaternion(_pq.invert());
    bone.quaternion.premultiply(_dq.setFromAxisAngle(a, deg * DEG));
  }
  const ROLL_AXIS = () => fwdL.clone();   // + roll tips her toward her right (the motion layer's convention)
  function applyHeadTorso(s) {
    const pa = pitchAxis();
    const ya = UP, ra = ROLL_AXIS();
    // torso shared over the spine
    for (const [bone, k] of [['spine', 0.4], ['chest', 0.35], ['upperChest', 0.25]]) {
      turn(bone, pa, s.torso.pitch * k); turn(bone, ya, s.torso.yaw * k); turn(bone, ra, s.torso.roll * k);
    }
    turn('neck', pa, (s.neckPitch || 0) + s.head.pitch * 0.25);
    turn('neck', ya, (s.neckYaw || 0) + s.head.yaw * 0.25);
    turn('neck', ra, s.head.roll * 0.3);
    turn('head', pa, s.head.pitch * 0.75); turn('head', ya, s.head.yaw * 0.75); turn('head', ra, s.head.roll * 0.7);
  }
  function applyShoulders(s) {
    for (const side of ['left', 'right']) {
      const deg = s.shoulder[side];
      if (!deg || !axes[side]) continue;
      // raising the collarbone: about her forward axis, the way that lifts the outer end
      turn(`${side}Shoulder`, fwdL, outSign[side] * deg);
    }
  }

  // ---------- the arm ----------
  const S = new V(), E = new V(), W = new V(), T = new V(), P = new V();
  const qUpper = new Q(), qFore = new Q(), qHand = new Q(), qPar = new Q(), qTw = new Q(), qTmp = new Q();
  // Solve one arm so the hand is at T (world), the elbow toward pole (world dir), fingers along g, palm toward n.
  // Writes the bones blended by weight k from what they hold now.
  function solveArm(side, target, pole, fingerFn, palmDir, k, twistShare = 0.7) {
    const ax = axes[side];
    const upper = getBone(`${side}UpperArm`), lower = getBone(`${side}LowerArm`), hand = getBone(`${side}Hand`);
    if (!ax || !upper || !lower || !hand || k < 1e-3) return null;
    hand.updateWorldMatrix(true, false);
    upper.getWorldPosition(S); lower.getWorldPosition(E); hand.getWorldPosition(W);
    const a = E.distanceTo(S), b = W.distanceTo(E);
    T.copy(target);
    const toT = T.clone().sub(S);
    const dist = toT.length();
    if (dist < 1e-4 || a < 1e-4 || b < 1e-4) return null;
    const d = clamp(dist, Math.abs(a - b) + 1e-3, a + b - 1e-3);
    const dir = toT.divideScalar(dist);
    const x = (a * a - b * b + d * d) / (2 * d);
    const h = Math.sqrt(Math.max(0, a * a - x * x));
    const perp = pole.clone().addScaledVector(dir, -pole.dot(dir));
    if (perp.lengthSq() < 1e-8) perp.copy(UP).negate();
    perp.normalize();
    const Eo = S.clone().addScaledVector(dir, x).addScaledVector(perp, h);
    const Wo = S.clone().addScaledVector(dir, d);
    const u = Eo.clone().sub(S).normalize();
    const v = Wo.clone().sub(Eo).normalize();
    let f = v.clone().addScaledVector(u, -v.dot(u));
    if (f.lengthSq() < 1e-8) f = perp.clone().negate();
    f.normalize();
    const acrossL = new V().crossVectors(ax.hinge, ax.upper).normalize();
    pairQuat(ax.upper, acrossL, u, f, qUpper);
    const hingeW = ax.hinge.clone().applyQuaternion(qUpper);
    const acrossF = new V().crossVectors(hingeW, v).normalize();
    pairQuat(ax.fore, new V().crossVectors(ax.hinge, ax.fore).normalize(), v, acrossF, qFore);
    // the hand: fingers g, palm n (perpendicular to g)
    const g = fingerFn(v);
    const n = ortho(palmDir.clone(), g);
    pairQuat(ax.finger, ax.palm, g, n, qHand);
    // most of the twist the hand needs belongs to the forearm, not the wrist
    const rel = qTmp.copy(qFore).invert().multiply(qHand);
    const pr = ax.fore.clone().multiplyScalar(ax.fore.x * rel.x + ax.fore.y * rel.y + ax.fore.z * rel.z);
    qTw.set(pr.x, pr.y, pr.z, rel.w);
    if (qTw.lengthSq() > 1e-10) {
      qTw.normalize();
      qFore.multiply(new Q().slerp(qTw, twistShare));
    }
    // to local, blended
    upper.parent.getWorldQuaternion(qPar);
    const lu = qPar.clone().invert().multiply(qUpper);
    const ll = qUpper.clone().invert().multiply(qFore);
    const lh = qFore.clone().invert().multiply(qHand);
    touch(upper); touch(lower); touch(hand);
    upper.quaternion.slerp(lu, k);
    lower.quaternion.slerp(ll, k);
    hand.quaternion.slerp(lh, k);
    return { elbow: Eo, wrist: Wo };
  }

  function applyFingers(side, f, k) {
    if (!f || k < 1e-3) return;
    const sg = side === 'right' ? 1 : -1;   // right: + Z curls, + Y swings toward the thumb (hand_pose / FIST data)
    const names = ['Index', 'Middle', 'Ring', 'Little'];
    const spreadK = [-1, -0.3, 0.4, 1];
    names.forEach((nm, i) => {
      const prox = getBone(`${side}${nm}Proximal`), inter = getBone(`${side}${nm}Intermediate`);
      if (prox) {
        touch(prox);
        const curl = (-f.open + f.ripple[i]) * k;
        prox.quaternion.multiply(_dq.setFromEuler(new THREE.Euler(0, sg * spreadK[i] * -f.spread * k * DEG, sg * curl * DEG)));
      }
      if (inter) {
        touch(inter);
        inter.quaternion.multiply(_dq.setFromEuler(new THREE.Euler(0, 0, sg * (f.ripple[i] * 0.6 - f.open * 0.6) * k * DEG)));
      }
    });
  }

  // ---------- plays ----------
  const plays = [];            // { plan, t, fade, fadeRate, handFrom }
  const lastPlan = new Map();  // gesture -> its last plan (the next one is nudged away from it)
  let measure = null;

  function play(name, ctx = {}, seed) {
    const plan = planGesture(name, { ...ctx, last: lastPlan.get(name) }, seed ?? randomSeed());
    if (!plan) return null;
    if ((plan.name === 'wave' && !axes[plan.side])) return null;
    lastPlan.set(name, plan);
    for (const p of plays) { p.fadeRate = 1 / 0.25; }   // whatever was playing gives way
    plays.push({ plan, t: 0, fade: 1, fadeRate: 0 });
    return plan;
  }
  function stop(seconds = 0.3) { for (const p of plays) p.fadeRate = 1 / Math.max(0.05, seconds); }

  function handNow(side, v = new V()) {
    const hand = getBone(`${side}Hand`);
    if (!hand) return null;
    hand.updateWorldMatrix(true, false);
    return hand.getWorldPosition(v);
  }

  function applyWave(pl, s, k) {
    const p = pl.plan, side = p.side;
    const upper = getBone(`${side}UpperArm`), lower = getBone(`${side}LowerArm`), hand = getBone(`${side}Hand`);
    if (!upper || !lower || !hand) return;
    const w = s.w * k;
    const from = handNow(side);
    upper.getWorldPosition(S); lower.getWorldPosition(E);
    hand.getWorldPosition(W);
    const armLen = S.distanceTo(E) + E.distanceTo(W);
    // where the hand is going: the centre of the wave, then swung about the elbow in the plane of the palm
    const centre = S.clone().add(dirW(p.hand[0] * armLen, p.hand[1] * armLen, p.hand[2] * armLen, side));
    const pole = dirW(p.pole[0], p.pole[1], p.pole[2], side).normalize();
    // the palm: toward the person (the camera), never far off her own forward
    const fwdW = axisW(fwdL);
    const want = new V();
    const fp = focus();
    if (fp) want.copy(fp).sub(centre).setY(0).normalize(); else want.copy(fwdW);
    if (want.lengthSq() < 0.5 || want.dot(fwdW) < Math.cos(40 * DEG)) want.copy(fwdW);
    want.applyAxisAngle(UP, p.palmYaw * DEG * (outSign[side] ?? 1)).normalize();
    want.addScaledVector(UP, Math.sin(p.palmTilt * DEG)).normalize();
    // dry solve at the centre for the elbow, then swing the forearm about it
    const elbow = (() => {
      const toT = centre.clone().sub(S); const dist = toT.length();
      const a = S.distanceTo(E), b = armLen - a;
      const d = clamp(dist, Math.abs(a - b) + 1e-3, a + b - 1e-3);
      const dir = toT.divideScalar(dist);
      const x = (a * a - b * b + d * d) / (2 * d);
      const hh = Math.sqrt(Math.max(0, a * a - x * x));
      const perp = pole.clone().addScaledVector(dir, -pole.dot(dir)).normalize();
      return S.clone().addScaledVector(dir, x).addScaledVector(perp, hh);
    })();
    // The inward half of each swing is the smaller one (INWARD_SHARE): a hand swung in as far as out ends up on her own
    // face (seen in the render, 2026-11-26). And whatever the swing, the hand stays clear of her head (FACE_CLEAR).
    const outW = dirW(1, 0, 0, side);
    const swingAt = (deg) => centre.clone().sub(elbow).applyAxisAngle(want, deg * DEG * (outSign[side] ?? 1)).add(elbow);
    const inward = swingAt(1).sub(centre).dot(outW) < 0 ? 1 : -1;   // the sign of swing that moves the hand inward
    const swingDeg = Math.sign(s.swing) === inward ? s.swing * INWARD_SHARE : s.swing;
    const target = swingAt(swingDeg);
    target.addScaledVector(outW, p.elbowSway * armLen * 0.15 * Math.sin(swingDeg * DEG));
    // fingers carry on up from the forearm, bent by the wrist: side to side in the palm's plane, and toward it
    const bend = (v, devDeg, flexDeg) => {
      const g = v.clone();
      const n = ortho(want.clone(), g);
      g.applyAxisAngle(n, devDeg * DEG * (outSign[side] ?? 1));
      g.applyAxisAngle(new V().crossVectors(g, n).normalize(), flexDeg * DEG);
      return g.normalize();
    };
    const fingerFn = (v) => bend(v, s.dev, s.flex);
    // for keeping out of sight of her face: the fingers as far as the wrist bends them either way during this wave
    // (going by the forearm alone left the fingertips ~6 cm nearer her face than it thought, 2026-11-26)
    const fingerDirs = (v) => [bend(v, p.dev, s.flex), bend(v, -p.dev, s.flex)];
    const head = getBone('head');
    if (head) {
      head.updateWorldMatrix(true, false);
      const lateral = target.clone().sub(head.getWorldPosition(P)).dot(outW);
      const clear = FACE_CLEAR * armLen;
      // soft: from 1.5x the clearance in, the hand is eased outward so it never gets nearer than the clearance
      if (lateral < clear * 1.5) target.addScaledVector(outW, clear * 1.5 - lateral - (clear * 0.5) * Math.tanh((clear * 1.5 - lateral) / (clear * 0.5)));
      keepOutOfSight(target, elbow, outW, side, armLen, fingerDirs);
    }
    // The way up and back down: the hand travels from wherever it is now along an arc that bows out to her side (not
    // forward: blending the arm by rotation swung the forearm out in front of her chest, seen from the side and 3/4),
    // the IK carrying the arm the whole way; only the first and last stretch blends by rotation (ARM_TAKEOVER).
    const e = smoother(w);
    const path = from ? from.clone().lerp(target, e) : target.clone();
    // up: out to her side first; back down: a smaller bow, a touch forward (a big one swept the arm out sideways)
    const bow = pl.t < p.swingStart ? dirW(0.3, 0.06, -0.04, side) : dirW(0.1, 0, 0.06, side);
    path.add(bow.multiplyScalar(Math.sin(Math.PI * e) * armLen));
    const armK = smoother(w / ARM_TAKEOVER);
    // the way up and down stays out of sight of her face too: going back to a hand resting at her chest, the arc
    // passed in front of her face at 3/4 (7 cm from it, 2026-11-26). Faded with the arm's hand-over so it lets go cleanly.
    if (e < 1) {
      const kept = path.clone();
      keepOutOfSight(kept, elbow, outW, side, armLen, fingerDirs);
      path.lerp(kept, armK);
    }
    const res = solveArm(side, path, pole, fingerFn, want, armK);
    applyFingers(side, s.fingers, w);
    if (res) measure = { name: 'wave', side, w, target: target.clone(), path: path.clone(), swing: s.swing };
  }

  // Where her face is now, and how far (signed, + outward on the hand's side) the nearest point of a hand at `target`
  // (wrist, palm, fingertips, along each of the finger directions given) is from it as the camera sees it. Points behind
  // her face from the camera, or well above it, can't cover it and don't count. null: no camera, or it looks along her
  // side so moving the hand outward wouldn't change anything.
  function faceCentre(v = new V()) {
    const head = getBone('head');
    head.updateWorldMatrix(true, false);
    return head.getWorldPosition(v).add(faceOffset.clone().applyQuaternion(head.getWorldQuaternion(new Q())));
  }
  function sightGap(target, elbow, outW, side, armLen, fingerDirs = (v) => [v]) {
    const cam = focus();
    if (!cam || !getBone('head')) return null;
    const face = faceCentre();
    const toCam = cam.clone().sub(face).normalize();
    const outS = outW.clone().addScaledVector(toCam, -outW.dot(toCam));
    const k = outS.length();
    if (k < 0.3) return null;
    outS.divideScalar(k);
    const upS = new V().crossVectors(toCam, outS).normalize();
    if (upS.dot(UP) < 0) upS.negate();
    const dirs = fingerDirs(target.clone().sub(elbow).normalize());
    const R = FACE_SIGHT_CLEAR * armLen / 0.52;
    let gap = Infinity;
    for (const dir of dirs) for (const f of HAND_POINTS) {
      const rel = target.clone().addScaledVector(dir, f * axes[side].handLen).sub(face);
      if (rel.dot(toCam) < -0.03) continue;              // behind her face
      if (rel.dot(upS) > R * 1.2) continue;              // well above it
      gap = Math.min(gap, rel.dot(outS));
    }
    return { gap, k, R };
  }
  // Ease the hand outward until it no longer comes near her face from where the person is looking (soft, like the
  // clearance above: from 1.4x the clearance in, never nearer than about the clearance).
  function keepOutOfSight(target, elbow, outW, side, armLen, fingerDirs) {
    const sg = sightGap(target, elbow, outW, side, armLen, fingerDirs);
    if (!sg || sg.gap === Infinity) return;
    const want = sg.R * 1.4, x = want - sg.gap;
    if (x <= 0) return;
    const push = x - 0.4 * sg.R * Math.tanh(x / (0.4 * sg.R));
    target.addScaledVector(outW, Math.min(push / sg.k, armLen * 0.5));
  }

  function applyShrugArms(pl, s, k) {
    const p = pl.plan;
    const w = s.w * k;
    if (w < 1e-3) return;
    for (const side of ['left', 'right']) {
      const upper = getBone(`${side}UpperArm`), lower = getBone(`${side}LowerArm`), hand = getBone(`${side}Hand`);
      if (!upper || !lower || !hand || !axes[side]) continue;
      const from = handNow(side, new V());
      upper.getWorldPosition(S); lower.getWorldPosition(E); hand.getWorldPosition(W);
      const armLen = S.distanceTo(E) + E.distanceTo(W);
      const heavy = side === p.heavySide ? 1 : 1 - p.asym * 0.5;
      const target = S.clone().add(dirW(p.hand[0] * armLen * heavy, p.hand[1] * armLen, p.hand[2] * armLen, side));
      const pole = dirW(p.pole[0], p.pole[1], p.pole[2], side).normalize();
      const palm = UP.clone().applyQuaternion(rootQ).applyAxisAngle(axisW(fwdL), -(outSign[side]) * (90 - p.palmUp) * DEG);
      const e = smoother(w * heavy);
      const path = from.clone().lerp(target, e).add(dirW(0.08, 0, 0, side).multiplyScalar(Math.sin(Math.PI * e) * armLen));
      const fingerFn = (v) => v.clone().addScaledVector(dirW(1, 0, 0, side), 0.35).normalize();
      solveArm(side, path, pole, fingerFn, palm, smoother(w * heavy / ARM_TAKEOVER), 0.8);
    }
  }

  function afterFrame(dt) {
    if (!plays.length) { measure = null; return; }
    root.updateWorldMatrix(true, false);
    root.getWorldQuaternion(rootQ);
    for (let i = plays.length - 1; i >= 0; i--) {
      const pl = plays[i];
      pl.t += dt;
      if (pl.fadeRate) pl.fade -= pl.fadeRate * dt;
      if (pl.fade <= 0 || pl.t >= pl.plan.duration) plays.splice(i, 1);
    }
    for (const pl of plays) {
      const s = sampleGesture(pl.plan, pl.t);
      const k = Math.max(0, pl.fade);
      if (k < 1e-3) continue;
      const sk = scaleSample(s, k);
      applyHeadTorso(sk);
      applyShoulders(sk);
      if (pl.plan.name === 'wave') applyWave(pl, s, k);
      else if (pl.plan.name === 'shrug' && pl.plan.arms) applyShrugArms(pl, s, k);
    }
    commitFrame();
  }
  function scaleSample(s, k) {
    if (k >= 1) return s;
    const sc = (o) => ({ pitch: o.pitch * k, yaw: o.yaw * k, roll: o.roll * k });
    return { ...s, head: sc(s.head), torso: sc(s.torso), shoulder: { left: s.shoulder.left * k, right: s.shoulder.right * k },
      neckPitch: (s.neckPitch || 0) * k, neckYaw: (s.neckYaw || 0) * k };
  }

  return {
    play, stop, beforeFrame, afterFrame,
    // what's playing: the latest play's name, side, time and length (null when nothing is)
    get playing() {
      const pl = plays[plays.length - 1];
      return pl ? { name: pl.plan.name, side: pl.plan.side || null, t: pl.t, duration: pl.plan.duration, plan: pl.plan } : null;
    },
    // which arm(s) a play is using right now (the body's habits keep off them)
    usesArm(side) { return plays.some((pl) => (pl.plan.name === 'wave' && pl.plan.side === side) || (pl.plan.name === 'shrug' && pl.plan.arms)); },
    get measure() { return measure; },
    lastPlan: (name) => lastPlan.get(name) || null,
  };
}
