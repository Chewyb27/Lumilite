// Procedural motion layer: additive, per-limb movement applied ON TOP of
// whatever clip / pose / gaze code already wrote the bones this frame.
//
// Everything that moves her through this layer is a "track": a bone rotation
// target (Euler degrees), a "swing" (rotation about one of HER OWN axes --
// forward/up/side -- so "nod" or "lean" mean the same thing whatever pose the
// bone is currently in), or an arm "aim" (two-bone IK that puts the hand at a
// point relative to the shoulder), each with an attack/hold/release envelope.
// Tracks created by play() are "explicit" (deliberate movements she chose, e.g.
// via perform_movement): they use their own, more permissive gates, run at full
// strength regardless of the intensity setting, and pause the autonomous
// behaviours while they play. Tracks on different bones run at the same time; tracks on the
// same bone stack. The autonomous behaviours below (beat gestures, glances,
// weight shifts, fidgets) just create tracks, and play() lets anything else
// -- a future perform_movement tool, the debug console -- create the same
// kind of track, so there is exactly one mechanism for "move this limb".
//
// How it coexists with the rest of the frame: beforeFrame() puts every bone
// this layer touched back to the value it had before we modified it (only if
// nothing else has written it since), then the normal mixer / pose / gaze
// code runs against clean bones, then afterFrame() re-applies the layer.
// Nothing here ever needs to know whether a clip owns a bone.

const DEG = Math.PI / 180;

// Largest rotation (degrees, per axis) any track may ask of a bone. Keeps a
// bad request from folding the model through itself.
const LIMITS = {
  head: [28, 50, 22], neck: [22, 32, 16],
  leftEye: [12, 18, 0], rightEye: [12, 18, 0],
  hips: [5, 8, 5], spine: [12, 18, 12], chest: [10, 16, 10], upperChest: [8, 12, 8],
  leftShoulder: [12, 12, 14], rightShoulder: [12, 12, 14],
  leftUpperArm: [60, 60, 70], rightUpperArm: [60, 60, 70],
  leftLowerArm: [100, 40, 40], rightLowerArm: [100, 40, 40],
  leftHand: [40, 35, 45], rightHand: [40, 35, 45],
  leftUpperLeg: [30, 25, 25], rightUpperLeg: [30, 25, 25],
  leftLowerLeg: [60, 10, 10], rightLowerLeg: [60, 10, 10],
  leftFoot: [30, 20, 20], rightFoot: [30, 20, 20],
};

const GROUP_OF = {
  head: 'head', neck: 'head',
  leftEye: 'eyes', rightEye: 'eyes',
  hips: 'torso', spine: 'torso', chest: 'torso', upperChest: 'torso', leftShoulder: 'torso', rightShoulder: 'torso',
  leftUpperArm: 'arms', leftLowerArm: 'arms', leftHand: 'arms',
  rightUpperArm: 'arms', rightLowerArm: 'arms', rightHand: 'arms',
  leftUpperLeg: 'legs', leftLowerLeg: 'legs', leftFoot: 'legs',
  rightUpperLeg: 'legs', rightLowerLeg: 'legs', rightFoot: 'legs',
};

// Parents before children, so each swing sees its parent's final orientation.
const SWING_ORDER = [
  'hips', 'spine', 'chest', 'upperChest', 'neck', 'head', 'leftEye', 'rightEye',
  'leftShoulder', 'rightShoulder', 'leftUpperArm', 'leftLowerArm', 'leftHand',
  'rightUpperArm', 'rightLowerArm', 'rightHand',
  'leftUpperLeg', 'leftLowerLeg', 'leftFoot', 'rightUpperLeg', 'rightLowerLeg', 'rightFoot',
];
const ARM_POINTS = {
  forward: [0.05, 0.0, 0.98], up: [0.05, 0.98, 0.05], up_forward: [0.05, 0.62, 0.78],
  out: [0.98, 0.05, 0.0], down: [0.05, -0.98, 0.05],
};
// Deliberate movements were reported as jarring (too fast), so these are unhurried: a 20 degree head
// turn takes about a second to arrive on "normal". Arms sweep far further than a head or shoulder, so
// they get ARM_SLOWDOWN on top (an IK arm raise is ~130 degrees).
const SPEED = { slow: [1.7, 2.0], normal: [1.0, 1.3], quick: [0.6, 0.8] };
const ARM_SLOWDOWN = 2.0;

// Continuous low-level sway (degrees, per axis) -- the "never perfectly
// still" floor. Slow sums of sines, not random jitter.
const NOISE = {
  head: [1.1, 1.5, 0.9], neck: [0.7, 0.8, 0.6],
  spine: [0.0, 0.5, 0.7], chest: [0.0, 0.4, 0.5],
  leftShoulder: [0, 0, 0.6], rightShoulder: [0, 0, 0.6],
  leftHand: [1.6, 0, 1.6], rightHand: [1.6, 0, 1.6],
};

// Her hands while she talks, by style (her body director picks one, motion_director; 'open' by default). Hand targets
// relative to the shoulder, [out, up, forward] in metres; she moves between a style's poses, never back to the same
// one twice running, with her energy deciding how far up and out they go. `both`: chance the other hand joins in
// for a phrase. These replace a gesture per stressed syllable that raised a hand, held it 1.8 s and dropped it again:
// that read as separate actions. Now the hands keep moving through the phrase on springs, and only settle back to
// her sides once she has stopped talking for a moment.
export const TALK_STYLES = {
  // Hand targets are [out, up, forward] in metres from the shoulder (up is NEGATIVE below it), then how far the palm
  // turns up (degrees of wrist twist) and how curled the fingers are (hand_pose.js: 0 open, 0.3 relaxed).
  // Modelled on the reference the user picked for how she should move (2026-11-25): one hand out to her side at about
  // waist height, elbow near her ribs, palm up and open; both palms opening outward; a hand on her own chest; hands
  // loosely together at her belt. The old poses were all chest-high and 28 cm in front of her, palms unturned, and read
  // as a presenter's hands, not a person talking.
  open: { poses: [[0.2, -0.3, 0.17, 70, 0.08], [0.12, -0.26, 0.23, 45, 0.12], [0.1, -0.17, 0.25, 30, 0.16], [0.03, -0.16, 0.12, 0, 0.06]], both: 0.4 },
  together: { poses: [[0.04, -0.3, 0.18, 10, 0.25], [0.05, -0.22, 0.22, 20, 0.2], [0.06, -0.27, 0.2, 15, 0.22]], both: 1 },
  one_hand: { poses: [[0.2, -0.3, 0.17, 70, 0.08], [0.1, -0.2, 0.25, 35, 0.14], [0.15, -0.26, 0.2, 55, 0.1], [0.03, -0.16, 0.12, 0, 0.06]], both: 0 },
  big: { poses: [[0.28, -0.22, 0.16, 75, 0.04], [0.24, -0.1, 0.2, 60, 0.04], [0.3, -0.28, 0.12, 80, 0.04], [0.2, -0.05, 0.22, 50, 0.06]], both: 0.7 },
  counting: { poses: [[0.07, -0.15, 0.27, 15, 0.3], [0.06, -0.11, 0.28, 10, 0.32], [0.08, -0.18, 0.26, 20, 0.28]], both: 0.9 },
  still: { poses: [[0.08, -0.3, 0.14, 10, 0.3], [0.06, -0.28, 0.16, 0, 0.3]], both: 0, quiet: true },
};
// How long a talking pose holds (seconds): a stressed syllable may move the hand on once it has held this long, and
// with no beat it moves on after the second range. The reference holds each pose 1-2.5 s, with 0.3-0.6 s between.
const TALK_MIN_HOLD_S = 1.0;
const TALK_HOLD_S_RANGE = [1.4, 3.0];
// How restless she is standing about (also the director's): seconds between fidgets and between weight shifts, and
// which fidgets she leans toward.
export const IDLE_STYLES = {
  relaxed: { fidget: [8, 16], shift: [7, 14], favour: [] },
  restless: { fidget: [3.5, 8], shift: [3.5, 7], favour: ['sway', 'wristFlex', 'lookAround', 'shoulderRoll'] },
  still: { fidget: [14, 26], shift: [12, 22], favour: ['sigh', 'headTilt'] },
  look_around: { fidget: [5, 11], shift: [8, 14], favour: ['lookAround', 'lookDown', 'chinUp'] },
  stretchy: { fidget: [6, 12], shift: [7, 13], favour: ['neckStretch', 'shoulderRoll', 'sigh'] },
};
// A damped spring per value (omega rad/s, zeta damping): targets are followed with a little overshoot and settle,
// instead of easing from one held pose to the next.
function spring(state, target, dt, omega, zeta) {
  const n = Math.max(1, Math.ceil(dt / (1 / 120)));
  const h = dt / n;
  for (let i = 0; i < n; i++) {
    const a = omega * omega * (target - state.x) - 2 * zeta * omega * state.v;
    state.v += a * h;
    state.x += state.v * h;
  }
  return state.x;
}

const smooth = (x) => { x = Math.min(1, Math.max(0, x)); return x * x * (3 - 2 * x); };
// Quintic smootherstep: zero velocity AND acceleration at both ends, so a deliberate
// movement eases in/out of its pose instead of visibly starting/stopping (smoothstep
// above still has a non-zero acceleration jump there).
const smoother = (x) => { x = Math.min(1, Math.max(0, x)); return x * x * x * (x * (x * 6 - 15) + 10); };
const rand = (a, b) => a + Math.random() * (b - a);
const pick = (arr) => arr[Math.floor(Math.random() * arr.length)];
const sign = () => (Math.random() < 0.5 ? -1 : 1);

// Turns a canonical perform_movement spec (see server/process/movement.py for
// the vocabulary and sign conventions) into tracks for play(). Pure function --
// no avatar access -- so it can be unit-tested without a model loaded.
// Angles are about HER OWN axes: x = side (+ pitches forward/down), y = up
// (+ turns toward her left), z = forward (+ tips toward her right), which is
// why tilt and the right-hand/right-side signs are negated below.
export function compileMovement(spec) {
  const [attack, release] = SPEED[spec.speed] || SPEED.normal;
  const hold = spec.hold ?? 1.5;
  const tracks = [];
  const swing = (bone, axis, angle, extra = {}) => {
    if (!angle) return;
    tracks.push({ bone, swing: { axis, angle, ...extra }, attack, hold, release });
  };
  const parts = spec.parts || {};

  for (const bone of ['head', 'neck']) {
    const p = parts[bone];
    if (!p) continue;
    swing(bone, 'y', p.turn); swing(bone, 'x', p.nod); swing(bone, 'z', -(p.tilt || 0));
  }
  if (parts.eyes) {
    for (const bone of ['leftEye', 'rightEye']) { swing(bone, 'y', parts.eyes.turn); swing(bone, 'x', parts.eyes.nod); }
  }
  if (parts.torso) {
    const t = parts.torso;
    for (const [bone, share] of [['spine', 0.35], ['chest', 0.4], ['upperChest', 0.25]]) {
      swing(bone, 'x', (t.lean || 0) * share); swing(bone, 'y', (t.turn || 0) * share); swing(bone, 'z', -(t.tilt || 0) * share);
    }
  }
  if (parts.hips) { swing('hips', 'y', parts.hips.turn); swing('hips', 'z', -(parts.hips.tilt || 0)); }

  for (const side of ['left', 'right']) {
    const sgn = side === 'left' ? 1 : -1;
    const sh = parts[`${side}_shoulder`];
    if (sh) swing(`${side}Shoulder`, 'z', (sh.raise || 0) * sgn);

    const leg = parts[`${side}_leg`];
    if (leg) {
      swing(`${side}UpperLeg`, 'x', -(leg.raise || 0));
      swing(`${side}UpperLeg`, 'z', (leg.out || 0) * sgn);
      swing(`${side}LowerLeg`, 'x', leg.knee_bend);
      swing(`${side}Foot`, 'x', -(leg.foot_tilt || 0));
    }

    const arm = parts[`${side}_arm`];
    if (arm) {
      let rel = null;
      if (arm.point) rel = ARM_POINTS[arm.point];
      else if (arm.reach) rel = [arm.reach.out ?? 0, arm.reach.up ?? -1, arm.reach.forward ?? 0];
      if (rel) {
        const elbow = arm.elbow_out ?? 0;
        tracks.push({
          aim: { side, rel, unit: 'arm', pole: [Math.max(-0.4, 0.5 + elbow * 1.2), -0.85, -0.25] },
          attack: attack * ARM_SLOWDOWN, hold, release: release * ARM_SLOWDOWN,
        });
      }
      if (arm.wrist) {
        const hand = `${side}Hand`;
        swing(hand, 'hand', arm.wrist.bend, { handAxis: 'bend' });
        swing(hand, 'hand', arm.wrist.side, { handAxis: 'side' });
        swing(hand, 'hand', arm.wrist.twist, { handAxis: 'twist' });
      }
    }
  }
  return { tag: 'perform', tracks };
}

export function createMotionLayer({ THREE, getVrm, getState }) {
  const Q = THREE.Quaternion;
  const V = THREE.Vector3;
  const tmpEuler = new THREE.Euler();
  const qa = new Q(), qb = new Q(), qc = new Q(), qd = new Q();
  const va = new V(), vb = new V(), vc = new V(), vd = new V(), ve = new V(), vf = new V();

  let enabled = true;
  let intensity = 1.0;
  let nextId = 1;
  let tracks = [];
  const boneInfo = new Map(); // bone name -> { node, base, written, has, touched }
  const gates = { head: 0, eyes: 0, torso: 0, arms: 0, legs: 0 };
  const egates = { head: 0, eyes: 0, torso: 0, arms: 0, legs: 0 };   // deliberate (explicit) movements
  let lastNow = null;

  const beh = {
    nextWeightShift: 0, nextFidget: 0, nextGlance: 0, nextIdleLook: 0,
    beatBaseline: 0, lastBeat: -10, nextBeatOkAt: 0,
    follow: { spine: 0, chest: 0 },
    recentFidgets: [],
    level: { x: 0, v: 0 },          // her speech level, smoothed: how animated she is right now
    head: { pitch: { x: 0, v: 0 }, yaw: { x: 0, v: 0 }, yawTarget: 0, nextYaw: 0 },
    talk: { lastVoice: -10, phraseAt: -10, dominant: 'right', beatAt: -10 },
    arms: {
      left: { id: null, twistId: null, twist: { x: 0, v: 0 }, curl: null, beats: [], pos: null, vel: [0, 0, 0], w: { x: 0, v: 0 }, active: false, pose: -1, nextPose: 0, phase: Math.random() * 6.28 },
      right: { id: null, twistId: null, twist: { x: 0, v: 0 }, curl: null, beats: [], pos: null, vel: [0, 0, 0], w: { x: 0, v: 0 }, active: false, pose: -1, nextPose: 0, phase: Math.random() * 6.28 },
    },
  };
  // What her body director chose (setStyle): how energetic, how her hands talk, how restless she is standing about.
  const style = { energy: 0.55, arms: 'open', idle: 'relaxed', gazeHeld: false };
  // fidgets that send her eyes or head somewhere else; left out while her intent says where she is looking
  const GAZE_FIDGETS = new Set(['lookAround', 'lookDown', 'chinUp', 'neckStretch']);

  // ---------- helpers ----------

  function node(name) {
    return getVrm()?.humanoid?.getNormalizedBoneNode(name) || null;
  }

  function touch(name) {
    const n = node(name);
    if (!n) return null;
    let info = boneInfo.get(name);
    if (!info) {
      info = { node: n, base: new Q(), written: new Q(), has: false, touched: false };
      boneInfo.set(name, info);
    }
    info.node = n;
    if (!info.touched) {
      info.base.copy(n.quaternion);
      info.touched = true;
    }
    return info;
  }

  function clampEuler(bone, euler) {
    const lim = LIMITS[bone] || [30, 30, 30];
    return [
      Math.max(-lim[0], Math.min(lim[0], euler[0] || 0)),
      Math.max(-lim[1], Math.min(lim[1], euler[1] || 0)),
      Math.max(-lim[2], Math.min(lim[2], euler[2] || 0)),
    ];
  }

  function eulerQuat(out, euler, k) {
    tmpEuler.set(euler[0] * DEG * k, euler[1] * DEG * k, euler[2] * DEG * k);
    return out.setFromEuler(tmpEuler);
  }

  // ---------- track management ----------

  function addTrack(spec) {
    const t = {
      id: spec.id ?? nextId++,
      bone: spec.bone || null,
      euler: spec.bone && spec.euler ? clampEuler(spec.bone, spec.euler) : null,
      aim: spec.aim || null,
      swing: spec.swing || null,
      explicit: !!spec.explicit,
      attack: Math.max(0.01, spec.attack ?? 0.3),
      hold: spec.hold ?? 0.5,
      release: Math.max(0.01, spec.release ?? 0.4),
      start: (spec.now ?? lastNow ?? 0) + (spec.delay || 0),
      endAt: null, endW: 1,
      tag: spec.tag || null,
      weight: spec.weight ?? 1,
      from: spec.from || null,
      dead: false,
    };
    tracks.push(t);
    return t;
  }

  const easeOf = (t) => (t.tag === 'perform' ? smoother : smooth);

  // A track that took over from an earlier one on the same limb (see takeOver) starts from where that one
  // was instead of from rest. carryOf() is the fraction of the old value still being "carried" right now:
  // 1 at the start, easing to 0 as the attack completes (and fading out with the release if it is ended early).
  function carryOf(t, now) {
    if (!t.from) return 0;
    const ease = easeOf(t);
    if (t.endAt !== null) {
      const ended = 1 - ease(Math.min(1, (t.endAt - t.start) / t.attack));
      return ended * (1 - ease(Math.min(1, (now - t.endAt) / t.release)));
    }
    return 1 - ease(Math.min(1, (now - t.start) / t.attack));
  }

  function channelKey(x) {
    if (x.swing) return `s:${x.bone}:${x.swing.axis}:${x.swing.handAxis || ''}`;
    if (x.aim) return `a:${x.aim.side}`;
    return null;
  }

  // Before a new movement starts, find what is currently driving the same limb/axis, retire it, and
  // return its present value so the new track can ease from THERE. Without this the old movement kept
  // running on its own schedule and stacked with the new one: a held pose plus a new one doubled up,
  // and an old release dipped through rest while the new attack rose from zero -- the "reset" glitch.
  function takeOver(ts, now) {
    const key = channelKey(ts);
    if (!key) return null;
    let swingAngle = 0, found = false, bestAim = null;
    for (const t of tracks) {
      if (t.dead || channelKey(t) !== key) continue;
      const w = envelope(t, now);
      if (w < 0) continue;
      const c = carryOf(t, now);
      t.dead = true;
      found = true;
      if (t.swing) {
        swingAngle += t.swing.angle * w + (t.from?.angle || 0) * c;
      } else {
        const effW = Math.min(1, w + (t.from?.weight || 0) * c);
        if (!bestAim || effW > bestAim.weight) {
          let rel = t.aim.rel;
          if (t.from && c > 0.001) {
            // express both ends in this track's own unit before blending
            const fromRel = t.from.unit === t.aim.unit ? t.from.rel : null;
            if (fromRel) rel = rel.map((v, i) => v + (fromRel[i] - v) * c);
          }
          bestAim = { rel: rel.slice(), unit: t.aim.unit, weight: effW };
        }
      }
    }
    if (!found) return null;
    if (ts.swing) return { angle: swingAngle };
    return bestAim;
  }

  function envelope(t, now) {
    const dt = now - t.start;
    if (dt < 0) return 0;
    const ease = t.tag === 'perform' ? smoother : smooth;
    if (t.endAt !== null) {
      const rt = now - t.endAt;
      if (rt >= t.release) return -1;
      return t.endW * (1 - ease(rt / t.release));
    }
    if (dt < t.attack) return ease(dt / t.attack);
    if (dt < t.attack + t.hold) return 1;
    const rt = dt - t.attack - t.hold;
    if (rt >= t.release) return -1;
    return 1 - ease(rt / t.release);
  }

  function endTrack(t, now) {
    if (t.endAt !== null) return;
    t.endW = Math.max(0, envelope(t, now));
    t.endAt = now;
  }

  // Public: start a movement made of any number of simultaneous tracks.
  // spec = { tag?, tracks: [{ bone, euler:[x,y,z], attack, hold, release, delay } |
  //                        { aim:{ side, rel:[out,up,fwd], pole?:[out,up,fwd] }, attack, hold, release, delay }] }
  function play(spec) {
    const group = nextId++;
    const ids = [];
    const now = lastNow ?? 0;
    for (const ts of spec.tracks || []) {
      const from = takeOver(ts, now);
      if (ts.aim) yieldArm(ts.aim.side);
      const tr = addTrack({ explicit: true, ...ts, tag: spec.tag || ts.tag || null, from });
      tr.group = group;
      ids.push(tr.id);
    }
    return { group, ids };
  }

  // A deliberate arm movement takes the arm over from any autonomous gesture.
  function yieldArm(side) {
    const st = beh.arms[side];
    if (st && st.id !== null) {
      const tr = tracks.find((t) => t.id === st.id);
      if (tr && !tr.dead) endTrack(tr, lastNow ?? 0);   // (usually already retired by takeOver)
      st.id = null;
      st.w.x = 0; st.w.v = 0; st.active = false;
    }
  }

  function stop(group, release = 0.4) {
    const now = lastNow ?? 0;
    for (const t of tracks) {
      if (t.group === group) { t.release = Math.max(0.01, release); endTrack(t, now); }
    }
  }

  function clear() { tracks = []; }

  // ---------- frame hooks ----------

  function beforeFrame() {
    for (const info of boneInfo.values()) {
      if (info.has) {
        const q = info.node.quaternion;
        const w = info.written;
        if (Math.abs(q.x - w.x) + Math.abs(q.y - w.y) + Math.abs(q.z - w.z) + Math.abs(q.w - w.w) < 1e-6) {
          q.copy(info.base);
        }
        info.has = false;
      }
      info.touched = false;
    }
  }

  function updateGates(st, dt) {
    const blocked = !enabled || st.paused || st.singing || st.poseName === 'lying' || st.poseName === 'sleeping';
    const moving = st.walking || st.turning;
    const idle = st.poseName === 'idle';
    const target = {
      head: blocked ? 0 : 1,
      eyes: blocked ? 0 : 1,
      torso: blocked || moving ? 0 : 1,
      arms: blocked || moving || st.gestureActive || !idle ? 0 : 1,
      legs: 0,
    };
    // Deliberate movements are allowed in more situations than autonomous
    // ones: arms in sitting too, legs while standing. Still never while
    // walking/turning, singing, lying down, or while a gesture clip owns the arms.
    const armPose = st.poseName === 'idle' || st.poseName === 'sitting' || st.poseName === 'sittingtalking';
    const etarget = {
      head: blocked ? 0 : 1,
      eyes: blocked ? 0 : 1,
      torso: blocked || moving ? 0 : 1,
      arms: blocked || moving || st.gestureActive || !armPose ? 0 : 1,
      legs: blocked || moving || !idle ? 0 : 1,
    };
    const k = 1 - Math.exp(-dt * 5);
    for (const g of Object.keys(gates)) {
      gates[g] += (target[g] - gates[g]) * k;
      egates[g] += (etarget[g] - egates[g]) * k;
    }
  }

  // ---------- autonomous behaviours ----------

  function noiseEuler(bone, now, out) {
    const amp = NOISE[bone];
    const seed = bone.length * 1.7 + (bone.charCodeAt(0) % 7);
    for (let i = 0; i < 3; i++) {
      const f1 = 0.17 + 0.05 * i + (seed % 3) * 0.03;
      const f2 = 0.41 + 0.07 * i + (seed % 5) * 0.02;
      out[i] = amp[i] * (0.65 * Math.sin(now * f1 * 6.283 + seed + i * 2.1) + 0.35 * Math.sin(now * f2 * 6.283 + seed * 1.3 + i));
    }
    return out;
  }

  function spawnWeightShift(now, st) {
    if (st.poseName !== 'idle') return;
    const r = sign() * rand(1.0, 1.8);
    const attack = rand(2.2, 3.4), hold = rand(3.5, 8), release = rand(2.5, 3.5);
    const t = { attack, hold, release, tag: 'weightShift', now };
    addTrack({ ...t, bone: 'hips', euler: [0, 0, r] });
    addTrack({ ...t, bone: 'spine', euler: [0, 0, -r * 0.75] });
    addTrack({ ...t, bone: 'chest', euler: [0, 0, -r * 0.25] });
    addTrack({ ...t, bone: 'head', euler: [0, 0, r * 0.4] });
  }

  const FIDGETS = {
    headTilt(now) {
      const r = sign() * rand(3.5, 7);
      const t = { attack: rand(0.5, 0.9), hold: rand(1.2, 3), release: rand(0.8, 1.3), tag: 'fidget', now };
      addTrack({ ...t, bone: 'head', euler: [rand(-2, 3), 0, r] });
      addTrack({ ...t, bone: 'neck', euler: [0, 0, r * 0.35] });
    },
    lookAround(now) {
      const yaw = sign() * rand(12, 22);
      const t = { attack: rand(0.25, 0.4), hold: rand(1.2, 3), release: rand(0.5, 0.9), tag: 'fidget', now };
      addTrack({ ...t, bone: 'head', euler: [rand(-4, 3), yaw, 0] });
      addTrack({ ...t, bone: 'neck', euler: [0, yaw * 0.25, 0] });
      // The head leads this fidget, so the eyes only need to be a small nudge ahead of it: half the
      // old 0.5*yaw with a soft attack. The eyes used to swing up to 11 deg on a 0.12 s attack -- a
      // ballistic sideways yank far outside the eye-bone clamp, which read as the eyes snapping to
      // the corners while she tracked the cursor (user feedback, 17 Dec).
      addTrack({ ...t, bone: 'leftEye', euler: [0, yaw * 0.15, 0], attack: rand(0.4, 0.6) });
      addTrack({ ...t, bone: 'rightEye', euler: [0, yaw * 0.15, 0], attack: rand(0.4, 0.6) });
    },
    shoulderRoll(now) {
      const t = { attack: 0.45, hold: 0.1, release: 0.8, tag: 'fidget', now };
      addTrack({ ...t, bone: 'leftShoulder', euler: [0, 0, 7] });
      addTrack({ ...t, bone: 'rightShoulder', euler: [0, 0, -7] });
      addTrack({ ...t, bone: 'neck', euler: [-3, 0, 0] });
    },
    neckStretch(now) {
      const s = sign();
      const t = { attack: rand(0.7, 1.1), hold: rand(0.6, 1.4), release: rand(0.9, 1.4), tag: 'fidget', now };
      addTrack({ ...t, bone: 'neck', euler: [rand(-8, 6), s * rand(4, 9), s * rand(2, 5)] });
      addTrack({ ...t, bone: 'head', euler: [rand(-3, 3), 0, s * rand(2, 4)] });
    },
    wristFlex(now) {
      const side = pick(['left', 'right']);
      const t = { attack: 0.35, hold: 0.2, release: 0.6, tag: 'fidget', now };
      addTrack({ ...t, bone: `${side}Hand`, euler: [rand(-14, 14), 0, rand(-12, 12)] });
    },
    // a breath out: chest and shoulders rise, then drop a little lower than they started
    sigh(now) {
      const up = { attack: rand(0.9, 1.3), hold: rand(0.2, 0.5), release: rand(1.4, 2.0), tag: 'fidget', now };
      addTrack({ ...up, bone: 'chest', euler: [-2.5, 0, 0] });
      addTrack({ ...up, bone: 'leftShoulder', euler: [0, 0, 5] });
      addTrack({ ...up, bone: 'rightShoulder', euler: [0, 0, -5] });
      addTrack({ ...up, bone: 'head', euler: [-2, 0, 0] });
      const down = { attack: 1.0, hold: rand(0.6, 1.4), release: 1.4, tag: 'fidget', now: now + up.attack + up.hold };
      addTrack({ ...down, bone: 'head', euler: [rand(3, 6), 0, 0] });
      addTrack({ ...down, bone: 'spine', euler: [1.5, 0, 0] });
    },
    lookDown(now) {
      const t = { attack: rand(0.6, 0.9), hold: rand(1.2, 2.6), release: rand(0.8, 1.2), tag: 'fidget', now };
      const turn = rand(-8, 8);
      addTrack({ ...t, bone: 'head', euler: [rand(9, 15), turn, 0] });
      addTrack({ ...t, bone: 'neck', euler: [rand(3, 6), turn * 0.3, 0] });
      // Smaller and slower than the head's own drop (user feedback, 17 Dec): the eyes were swinging
      // 5-9 deg on a 0.3 s attack, which read as a snap to the bottom of the sockets.
      addTrack({ ...t, bone: 'leftEye', euler: [rand(2, 4.5), 0, 0], attack: rand(0.5, 0.8) });
      addTrack({ ...t, bone: 'rightEye', euler: [rand(2, 4.5), 0, 0], attack: rand(0.5, 0.8) });
    },
    chinUp(now) {
      const t = { attack: rand(0.5, 0.8), hold: rand(0.6, 1.4), release: rand(0.8, 1.1), tag: 'fidget', now };
      addTrack({ ...t, bone: 'head', euler: [-rand(5, 9), rand(-6, 6), sign() * rand(1, 3)] });
      addTrack({ ...t, bone: 'neck', euler: [-rand(2, 4), 0, 0] });
    },
    // a slow lean of her whole upper body to one side and back
    sway(now) {
      const r = sign() * rand(2, 3.5);
      const t = { attack: rand(1.4, 2.0), hold: rand(0.4, 1.2), release: rand(1.5, 2.2), tag: 'fidget', now };
      addTrack({ ...t, bone: 'hips', euler: [0, 0, r * 0.6] });
      addTrack({ ...t, bone: 'spine', euler: [0, rand(-3, 3), -r] });
      addTrack({ ...t, bone: 'head', euler: [0, 0, r * 0.5] });
    },
  };

  function spawnFidget(now, st, name) {
    const speaking = st.speaking;
    let pool = [];
    if (!speaking) pool.push('headTilt', 'lookAround', 'neckStretch', 'shoulderRoll', 'sigh', 'lookDown', 'chinUp', 'sway');
    if (style.gazeHeld) pool = pool.filter((f) => !GAZE_FIDGETS.has(f));
    if (!speaking && gates.arms > 0.5) pool.push('wristFlex');
    const fresh = pool.filter((f) => !beh.recentFidgets.includes(f));
    if (fresh.length) pool = fresh;
    // the style's favourites count three times over
    const fav = (IDLE_STYLES[style.idle] || IDLE_STYLES.relaxed).favour.filter((f) => pool.includes(f));
    const choice = name || pick([...pool, ...fav, ...fav, ...fav].length ? [...pool, ...fav, ...fav, ...fav] : ['headTilt']);
    FIDGETS[choice]?.(now);
    beh.recentFidgets.push(choice);
    if (beh.recentFidgets.length > 3) beh.recentFidgets.shift();
    return choice;
  }

  function spawnGlance(now, subtle = false) {
    // While she's talking a glance must stay small and unhurried, or it reads as
    // her eyes darting left and right the whole time she speaks (user feedback):
    // a slow, small look away, mostly head, now and then. Between turns the old
    // quicker glance is fine -- nobody is looking at her mouth then.
    const yaw = sign() * (subtle ? rand(3, 7) : rand(6, 13));
    const t = { attack: subtle ? rand(0.5, 0.9) : rand(0.18, 0.3), hold: subtle ? rand(0.8, 1.8) : rand(0.5, 1.3), release: rand(0.4, 0.8), tag: 'glance', now };
    addTrack({ ...t, bone: 'head', euler: [rand(-5, 2), yaw, 0] });
    // The eyes get a smaller share than before and a longer attack on the quick glance too: up to 11.7 deg
    // of bone yaw on a 0.1 s attack was a sideways dart past the eye clamp (user feedback, 17 Dec).
    addTrack({ ...t, bone: 'leftEye', euler: [0, yaw * (subtle ? 0.35 : 0.45), 0], attack: subtle ? 0.25 : rand(0.2, 0.35) });
    addTrack({ ...t, bone: 'rightEye', euler: [0, yaw * (subtle ? 0.35 : 0.45), 0], attack: subtle ? 0.25 : rand(0.2, 0.35) });
  }

  // ----- speech beats -----

  // ----- talking hands (see TALK_STYLES) -----

  const TALK_HOLD_S = 0.9;     // she stays animated through a pause this long
  function talkPose(side, a, now) {
    const st = TALK_STYLES[style.arms] || TALK_STYLES.open;
    let i = Math.floor(Math.random() * st.poses.length);
    if (st.poses.length > 1 && i === a.pose) i = (i + 1 + Math.floor(Math.random() * (st.poses.length - 1))) % st.poses.length;
    a.pose = i;
    a.poseAt = now;
    // the timer is only a fallback: pose changes are driven by speech beats (updateTalkArms), so the
    // hands reposition ON stressed syllables the way real beats do, and hold still between them
    a.nextPose = now + rand(...TALK_HOLD_S_RANGE) * (st.quiet ? 1.6 : 1);
    return st.poses[i];
  }
  function updateTalkArms(now, dt, st) {
    const talk = beh.talk;
    const voiced = st.speaking && (st.speechLevel || 0) > 0.05;
    // a phrase starts when her voice comes back after a pause between sentences
    const resumed = voiced && now - talk.lastVoice > 0.35;
    if (voiced) talk.lastVoice = now;
    const talking = st.speaking && now - talk.lastVoice < TALK_HOLD_S;
    if (resumed && now - talk.phraseAt > 1.2) {
      // a new phrase: which hand leads, and whether the other joins
      talk.phraseAt = now;
      talk.dominant = Math.random() < 0.62 ? 'right' : 'left';
      const both = Math.random() < (TALK_STYLES[style.arms] || TALK_STYLES.open).both;
      for (const side of ['left', 'right']) beh.arms[side].active = side === talk.dominant || both;
    }
    const level = spring(beh.level, st.speaking ? Math.min(1, (st.speechLevel || 0) * 1.6) : 0, dt, 5, 0.9);
    const energy = style.energy;
    const beatAge = now - talk.beatAt;   // how long ago the last stressed syllable fired
    for (const side of ['left', 'right']) {
      const a = beh.arms[side];
      const busy = tracks.some((t) => t.explicit && t.aim && t.aim.side === side && !t.dead);
      const want = talking && a.active && !busy && gates.arms > 0.3 ? 1 : 0;
      const w = Math.max(0, Math.min(1, spring(a.w, want, dt, 4, 1)));
      if (w < 0.003 && want === 0) {
        if (a.id !== null) { const tr = tracks.find((t) => t.id === a.id); if (tr) tr.dead = true; a.id = null; }
        if (a.twistId !== null) { const tr = tracks.find((t) => t.id === a.twistId); if (tr) tr.dead = true; a.twistId = null; }
        a.pos = null; a.curl = null; a.twist.x = 0; a.twist.v = 0;
        continue;
      }
      // reposition ON a stressed syllable (if the current pose has had time to read), so the hand
      // travels with the speech; the nextPose timer is just the fallback for quiet stretches
      if (!a.target || now >= a.nextPose || (beatAge < 0.06 && now - (a.poseAt || 0) > TALK_MIN_HOLD_S)) a.target = talkPose(side, a, now);
      // energy and how loud she is right now pull the hand up and out from a lower, closer version of the pose
      const lift = Math.min(1, 0.35 + 0.45 * energy + 0.35 * level);
      const goal = [
        a.target[0] * (0.55 + 0.45 * lift),
        -0.36 + (a.target[1] + 0.36) * lift,
        0.14 + (a.target[2] - 0.14) * (0.6 + 0.4 * lift),
      ];
      // a slow wander so even a held pose is alive -- but it quiets for ~0.5 s after a beat stroke,
      // so movement clusters on the accented syllables (stroke -> hold) instead of reading as waving
      const still = Math.max(0, 1 - beatAge / 0.5);
      // (it only eases a little now: cut by 3/4 for half a second, every beat read as the whole body pausing)
      const drift = (0.012 + 0.018 * energy) * (1 - 0.3 * still);
      goal[0] += Math.sin(now * 0.83 + a.phase) * drift;
      goal[1] += Math.sin(now * 0.61 + a.phase * 1.7) * drift;
      goal[2] += Math.sin(now * 0.47 + a.phase * 0.6) * drift * 0.7;
      if (!a.pos) { a.pos = goal.slice(); a.vel = [0, 0, 0]; }
      // the palm turns up with the pose (wrist twist, sprung like the hand), and the fingers open or rest as it says
      const palmUp = spring(a.twist, (a.target[3] ?? 0) * (0.6 + 0.4 * lift), dt, 6, 0.85);
      a.curl = a.target[4] ?? null;
      const omega = 5.5 + 3 * energy, zeta = 0.72;
      for (let k = 0; k < 3; k++) {
        const s1 = { x: a.pos[k], v: a.vel[k] };
        spring(s1, goal[k], dt, omega, zeta);
        a.pos[k] = s1.x; a.vel[k] = s1.v;
      }
      let tr = a.id !== null ? tracks.find((t) => t.id === a.id && !t.dead) : null;
      if (!tr) {
        tr = addTrack({ aim: { side, rel: a.pos.slice(), pole: [0.5, -0.85, -0.25], beats: a.beats }, attack: 0.01, hold: Infinity, release: 0.3, tag: 'talk', now });
        a.id = tr.id;
      }
      tr.aim.rel = a.pos.slice();
      tr.weight = w;
      let tw = a.twistId !== null ? tracks.find((t) => t.id === a.twistId && !t.dead) : null;
      if (!tw) {
        tw = addTrack({ bone: `${side}Hand`, swing: { axis: 'hand', handAxis: 'twist', angle: 0 }, attack: 0.01, hold: Infinity, release: 0.3, tag: 'talk', now });
        a.twistId = tw.id;
      }
      tw.swing.angle = palmUp;
      tw.weight = w;
    }
  }

  function onBeat(now, amp, state) {
    // On a stressed syllable the talking hands ALWAYS give a small stroke (solveArm's beat bump, scaled by her
    // energy), so the gesture lands on the accent. Her head and chest add an accent of their own, varied and centred
    // on level: a tilt toward the hand that's talking, a small lift of the chin, now and then a small nod, and the chest
    // turning a little toward that hand. It used to be a 3.2 deg forward nod on 3 beats in 5 (plus a chest dip); at
    // ~2 beats a second those piled up and her head just sank and looked down (the user, 2026-11-25).
    void state;
    const t = { attack: rand(0.13, 0.18), hold: rand(0.04, 0.1), release: rand(0.45, 0.6), tag: 'beat', now };
    const lead = beh.talk.dominant === 'left' ? 1 : -1;   // + = toward her left
    const r = Math.random();
    if (r < 0.4) addTrack({ ...t, bone: 'head', euler: [0, 0.6 * lead * amp, -2.4 * lead * amp] });   // tilt toward the hand
    else if (r < 0.7) addTrack({ ...t, bone: 'head', euler: [-1.8 * amp, rand(-1, 1), 0] });         // chin up a touch
    else if (r < 0.85) addTrack({ ...t, bone: 'head', euler: [1.5 * amp, rand(-1, 1), 0] });         // a small nod
    if (Math.random() < 0.6) addTrack({ ...t, bone: 'chest', euler: [0, 1.6 * lead * amp, 0] });      // turn toward it
    for (const side of ['left', 'right']) {
      const a = beh.arms[side];
      if (a.active && a.w.x > 0.2) a.beats.push({ t0: now, amp: amp * (0.6 + 0.6 * style.energy) });
    }
  }

  function updateBeats(now, dt, st) {
    for (const side of ['left', 'right']) {
      const s = beh.arms[side];
      for (let i = s.beats.length - 1; i >= 0; i--) if (now - s.beats[i].t0 >= 1.2) s.beats.splice(i, 1);
    }
    if (!st.speaking) { beh.beatBaseline *= Math.exp(-dt * 2); return; }
    const level = st.speechLevel || 0;
    beh.beatBaseline += (level - beh.beatBaseline) * Math.min(1, dt * 1.6);
    const onset = level > beh.beatBaseline * 1.45 + 0.1 && level > 0.22;
    if (onset && now >= beh.nextBeatOkAt) {
      const amp = Math.max(0.35, Math.min(1, (level - beh.beatBaseline) * 2.4));
      onBeat(now, amp, st);          // hands always stroke; the nod inside is probabilistic
      beh.lastBeat = now;
      beh.talk.beatAt = now;         // hand pose changes sync to the accent (updateTalkArms). (Was `talk.beatAt`: an
      // undefined name since 20f81f1, so every beat threw out of the frame before it was drawn and her whole body
      // hitched on each stressed syllable -- "the whole animation pauses on the beats", 2026-11-25.)
      // A nod now runs ~0.6-0.8 s end to end (see onBeat); this floor keeps a
      // new one from attacking on top of the previous one's release.
      beh.nextBeatOkAt = now + rand(0.65, 1.1);
    }
  }

  function runBehaviours(now, dt, st) {
    if (!enabled || gates.head < 0.05) return;
    updateBeats(now, dt, st);
    updateTalkArms(now, dt, st);
    if (tracks.some((t) => t.explicit)) return;   // she's moving on purpose -- don't layer fidgets on top
    if (now >= beh.nextGlance) {
      // Glances are a talking thing (they read as darting when she's just standing there --
      // the original behaviour; idle life comes from the fidgets and the motion stream).
      beh.nextGlance = now + (st.speaking ? rand(8, 15) : rand(2.5, 6));
      if (st.speaking) spawnGlance(now, true);
    }
    const idle = IDLE_STYLES[style.idle] || IDLE_STYLES.relaxed;
    if (now >= beh.nextFidget) {
      beh.nextFidget = now + rand(...idle.fidget);
      if (!st.speaking) spawnFidget(now, st);
    }
    if (now >= beh.nextWeightShift) {
      beh.nextWeightShift = now + rand(...idle.shift);
      spawnWeightShift(now, st);
    }
  }

  // ---------- arm IK ----------

  function rootDirToWorld(out, x, y, z) {
    const root = getVrm().scene;
    root.getWorldQuaternion(qd);
    return out.set(x, y, z).applyQuaternion(qd);
  }

  function solveArm(aim, weight, now, from = null, carry = 0) {
    const vrm = getVrm();
    const root = vrm.scene;
    const side = aim.side;
    const upper = node(`${side}UpperArm`), lower = node(`${side}LowerArm`), hand = node(`${side}Hand`);
    const hips = node('hips');
    if (!upper || !lower || !hand || !hips || weight < 0.002) return null;
    touch(`${side}UpperArm`); touch(`${side}LowerArm`);

    const S = upper.getWorldPosition(va);
    const E = lower.getWorldPosition(vb);
    const W = hand.getWorldPosition(vc);
    const a = E.distanceTo(S), b = W.distanceTo(E);
    if (a < 1e-4 || b < 1e-4) return null;

    const sLocal = root.worldToLocal(va.clone());
    const hLocal = root.worldToLocal(hips.getWorldPosition(vd));
    const outSign = Math.sign(sLocal.x - hLocal.x) || (side === 'left' ? 1 : -1);

    // hand target, in the avatar's frame, plus any live beat kicks and a slow drift
    // (unit 'arm' = fractions of this arm's full length, so callers need not know the avatar's scale)
    const unit = aim.unit === 'arm' ? a + b : 1;
    let [ro, ru, rf] = aim.rel.map((v) => v * unit);
    if (from && carry > 0.001) {
      // easing in from the previous hand position (taken over from an earlier movement or gesture)
      const fromUnit = from.unit === 'arm' ? a + b : 1;
      const [fo, fup, ff] = from.rel.map((v) => v * fromUnit);
      ro += (fo - ro) * carry; ru += (fup - ru) * carry; rf += (ff - rf) * carry;
    }
    if (aim.drift) {
      ro += Math.sin(now * 0.9 + aim.phase) * aim.drift;
      ru += Math.sin(now * 0.7 + aim.phase * 1.7) * aim.drift;
      rf += Math.sin(now * 0.6 + aim.phase * 0.6) * aim.drift;
    }
    if (aim.beats) {
      for (const bt of aim.beats) {
        const age = now - bt.t0;
        const bump = age < 0.08 ? age / 0.08 : Math.exp(-(age - 0.08) / 0.28);
        // a small downward, outward stroke of the open hand -- enough to read against the hold that follows it
        ro += 0.035 * bt.amp * bump;
        ru += -0.05 * bt.amp * bump;
        rf += 0.02 * bt.amp * bump;
      }
    }
    // keep the hand out of the torso: stay on its own side of centre and in front
    const tx = Math.max(0.03, ro);
    const tLocal = new V(sLocal.x + outSign * tx, sLocal.y + ru, sLocal.z + Math.max(aim.unit === 'arm' ? 0 : 0.12, rf));
    const T = root.localToWorld(tLocal);

    const pole = rootDirToWorld(ve, outSign * (aim.pole?.[0] ?? 0.5), aim.pole?.[1] ?? -0.85, aim.pole?.[2] ?? -0.25).clone();

    const toT = vf.copy(T).sub(S);
    const dist = toT.length();
    if (dist < 1e-4) return null;
    const d = Math.min(a + b - 1e-3, Math.max(Math.abs(a - b) + 1e-3, dist));
    const dir = toT.clone().divideScalar(dist);
    const x = (a * a - b * b + d * d) / (2 * d);
    const h = Math.sqrt(Math.max(a * a - x * x, 0));
    const perp = pole.sub(dir.clone().multiplyScalar(pole.dot(dir)));
    if (perp.lengthSq() < 1e-6) perp.set(0, -1, 0);
    perp.normalize();
    const Edes = S.clone().addScaledVector(dir, x).addScaledVector(perp, h);
    const Tcl = S.clone().addScaledVector(dir, d);

    // upper arm: rotate (shoulder->elbow) onto (shoulder->desired elbow)
    const vCur = E.clone().sub(S).normalize();
    const vDes = Edes.clone().sub(S).normalize();
    qa.setFromUnitVectors(vCur, vDes);
    upper.parent.getWorldQuaternion(qb);
    qc.copy(qb).invert().multiply(qa).multiply(qb);          // parent-frame rotation
    qc.multiply(upper.quaternion);                           // target local quaternion
    upper.quaternion.slerp(qc, weight);
    upper.updateWorldMatrix(false, true);

    // forearm: rotate (elbow->wrist) onto (elbow->target)
    const E2 = lower.getWorldPosition(vb);
    const W2 = hand.getWorldPosition(vc);
    const cur2 = W2.clone().sub(E2).normalize();
    const des2 = Tcl.clone().sub(E2).normalize();
    qa.setFromUnitVectors(cur2, des2);
    lower.parent.getWorldQuaternion(qb);
    qc.copy(qb).invert().multiply(qa).multiply(qb);
    qc.multiply(lower.quaternion);
    lower.quaternion.slerp(qc, weight);
    lower.updateWorldMatrix(false, true);
    return { target: T.clone() };
  }

  // ---------- swings (rotation about her own axes) ----------

  const ROOT_AXIS = { x: [1, 0, 0], y: [0, 1, 0], z: [0, 0, 1] };

  // Wrist axes derived from the finger/thumb bones so bend/side/twist mean the
  // same anatomical motion for both hands in any arm pose. Returns world vectors.
  function handAxes(side) {
    const hand = node(`${side}Hand`), mid = node(`${side}MiddleProximal`), thumb = node(`${side}ThumbProximal`), fore = node(`${side}LowerArm`);
    if (!hand || !mid || !thumb || !fore) return null;
    const p0 = hand.getWorldPosition(new V()), p1 = mid.getWorldPosition(new V()), p2 = thumb.getWorldPosition(new V());
    const finger = p1.sub(p0).normalize();
    const thumbDir = p2.sub(p0).normalize();
    const palmNormal = new V().crossVectors(finger, thumbDir).multiplyScalar(side === 'left' ? 1 : -1).normalize(); // out of the palm
    return {
      bend: new V().crossVectors(finger, palmNormal).normalize(),         // + curls fingers toward the palm
      side: palmNormal.clone().multiplyScalar(side === 'left' ? 1 : -1),  // + tilts toward the thumb
      twist: p0.clone().sub(fore.getWorldPosition(new V())).normalize(),
      palmNormal,
    };
  }

  function swingAxisWorld(t) {
    if (t.swing.axis === 'hand') {
      const side = t.bone.startsWith('left') ? 'left' : 'right';
      const ax = handAxes(side);
      if (!ax) return null;
      const v = ax[t.swing.handAxis];
      if (t.swing.handAxis === 'twist') {
        // + = palm turns up/forward; pick the sign once per track so it can't flicker mid-move
        if (t.twistSign === undefined) {
          const turn = new V().crossVectors(v, ax.palmNormal);
          t.twistSign = turn.dot(rootDirToWorld(new V(), 0, 1, 1)) >= 0 ? 1 : -1;
        }
        return v.clone().multiplyScalar(t.twistSign);
      }
      return v;
    }
    const a = ROOT_AXIS[t.swing.axis];
    return a ? rootDirToWorld(new V(), a[0], a[1], a[2]) : null;
  }

  function applySwings(swings, egatesNow) {
    for (const bone of SWING_ORDER) {
      const list = swings.get(bone);
      if (!list) continue;
      const nodeB = node(bone);
      if (!nodeB || !nodeB.parent) continue;
      const R = new Q();
      let any = false;
      for (const [t, w] of list) {
        const g = egatesNow[GROUP_OF[bone]] * t.weight;
        const lim = LIMITS[bone] ? Math.max(...LIMITS[bone]) : 45;
        const deg = Math.max(-lim, Math.min(lim, t.swing.angle * w + (t.from?.angle || 0) * carryOf(t, lastNow ?? 0)));
        if (Math.abs(deg * g) < 0.1) continue;
        const axis = swingAxisWorld(t);
        if (!axis) continue;
        const angle = deg * DEG * g;
        R.premultiply(qc.setFromAxisAngle(axis, angle));
        any = true;
      }
      if (!any) continue;
      touch(bone);
      nodeB.parent.getWorldQuaternion(qb);
      qa.copy(qb).invert().multiply(R).multiply(qb);     // world rotation -> parent frame
      nodeB.quaternion.premultiply(qa);
      nodeB.updateWorldMatrix(false, true);
    }
  }

  function afterFrame(dt, now) {
    const vrm = getVrm();
    lastNow = now;
    if (!vrm?.humanoid) return;
    const st = getState();
    st.now = now;
    updateGates(st, dt);
    runBehaviours(now, dt, st);

    // 1) accumulate rotation offsets per bone
    const offsets = new Map();
    const acc = (bone, q) => {
      const o = offsets.get(bone);
      if (o) o.multiply(q); else offsets.set(bone, q.clone());
    };

    const ne = [0, 0, 0];
    for (const bone of Object.keys(NOISE)) {
      const g = gates[GROUP_OF[bone]] * intensity * (st.speaking ? 0.6 + 0.6 * style.energy : 0.7 + 0.6 * style.energy);
      if (g < 0.002) continue;
      noiseEuler(bone, now, ne);
      acc(bone, eulerQuat(qa, ne, g));
    }

    // while she talks her head rides the speech: a little drift between phrases, and the pitch stays
    // inside a small band around level (slightly up on quiet stretches) so her GAZE STAYS ON THE
    // CAMERA -- the downward motion belongs to the beat nods, not a constant forward lean
    if (gates.head > 0.002) {
      const hd = beh.head;
      if (st.speaking && now >= hd.nextYaw) { hd.yawTarget = rand(-4, 4) * (0.6 + style.energy); hd.nextYaw = now + rand(1.2, 2.8); }
      if (!st.speaking) hd.yawTarget = 0;
      // (louder lifts her chin a touch; it used to lower it, which with the beat nods kept her looking down)
      const pitch = spring(hd.pitch, st.speaking ? Math.max(-1.2, Math.min(0.5, -(beh.level.x - 0.3) * 1.6 * (0.6 + style.energy))) : 0, dt, 6, 0.75);
      const yaw = spring(hd.yaw, hd.yawTarget, dt, 3, 0.85);
      const g = gates.head * intensity;
      if (Math.abs(pitch) + Math.abs(yaw) > 0.02) {
        acc('head', eulerQuat(qa, [pitch, yaw, yaw * -0.15], g));
        acc('neck', eulerQuat(qa, [pitch * 0.3, yaw * 0.3, 0], g));
      }
    }

    // torso follows head yaw a little; head counter-rotates so gaze stays true
    const headNode = node('head');
    let followComp = 0;
    if (headNode && gates.torso > 0.002) {
      tmpEuler.setFromQuaternion(headNode.quaternion, 'YXZ');
      const headYaw = tmpEuler.y / DEG;
      const k = 1 - Math.exp(-dt * 3);
      beh.follow.spine += (headYaw * 0.14 - beh.follow.spine) * k;
      beh.follow.chest += (headYaw * 0.2 - beh.follow.chest) * k;
      const g = gates.torso * intensity;
      acc('spine', eulerQuat(qa, [0, beh.follow.spine, 0], g));
      acc('chest', eulerQuat(qa, [0, beh.follow.chest, 0], g));
      followComp = -(beh.follow.spine + beh.follow.chest) * g;
    }
    if (headNode && Math.abs(followComp) > 1e-4) acc('head', eulerQuat(qa, [0, followComp, 0], 1));

    const aims = [];
    const swings = new Map();
    const alive = [];
    for (const t of tracks) {
      if (t.dead) continue;
      const w = envelope(t, now);
      if (w < 0) continue;
      alive.push(t);
      if (t.start > now) continue;
      if (t.aim) { aims.push([t, w]); continue; }
      if (t.swing) {
        if (!swings.has(t.bone)) swings.set(t.bone, []);
        swings.get(t.bone).push([t, w]);
        continue;
      }
      const grp = GROUP_OF[t.bone] || 'legs';
      const g = t.explicit ? egates[grp] * t.weight : gates[grp] * intensity * t.weight;
      if (g < 0.002) continue;
      acc(t.bone, eulerQuat(qa, t.euler, Math.min(1.4, w * g)));
    }
    tracks = alive;

    // 2) apply offsets
    for (const [bone, q] of offsets) {
      const info = touch(bone);
      if (!info) continue;
      info.node.quaternion.multiply(q);
    }

    // 3) swings (hierarchy order), then arm IK on top of the posed torso
    if (swings.size || aims.length) vrm.scene.updateMatrixWorld(true);
    if (swings.size) applySwings(swings, egates);
    if (aims.length) {
      if (swings.size) vrm.scene.updateMatrixWorld(true);
      for (const [t, w] of aims) {
        const c = carryOf(t, now);
        const effW = Math.min(1, w + (t.from?.weight || 0) * c);
        solveArm(t.aim, effW * (t.explicit ? egates.arms : gates.arms) * t.weight, now, t.from, c);
      }
    }

    // 4) remember what we wrote so beforeFrame() can undo exactly it
    for (const info of boneInfo.values()) {
      if (info.touched) { info.written.copy(info.node.quaternion); info.has = true; }
    }
  }

  // What this layer added to a bone this frame (its rotation on top of the bone as it found it), into `out`.
  // Returns false when it left the bone alone. eye_aim.js re-aims the eyes after this layer and keeps this on top.
  function added(name, out) {
    const info = boneInfo.get(name);
    if (!info?.touched || !info.has) return false;
    out.copy(info.base).invert().multiply(info.written);
    return true;
  }

  // ---------- public surface ----------

  return {
    beforeFrame, afterFrame, play, stop, clear, added,
    // Play a canonical perform_movement spec (the server already validated it).
    perform(spec) { return play(compileMovement(spec)); },
    // How curled a talking hand's fingers are in its current pose (hand_pose.js), or null when it isn't talking.
    handCurl(side) { const a = beh.arms[side]; return a && a.curl != null && a.w.x > 0.3 ? a.curl : null; },
    setEnabled(v) { enabled = !!v; },
    // Her body director's choices (motion_director): energy 0-1, arms one of TALK_STYLES, idle one of IDLE_STYLES.
    setStyle(next = {}) {
      if (typeof next.gazeHeld === 'boolean') style.gazeHeld = next.gazeHeld;
      if (Number.isFinite(next.energy)) style.energy = Math.max(0, Math.min(1, next.energy));
      if (TALK_STYLES[next.arms]) style.arms = next.arms;
      if (IDLE_STYLES[next.idle] && next.idle !== style.idle) {
        style.idle = next.idle;
        beh.nextFidget = Math.min(beh.nextFidget, (lastNow ?? 0) + rand(...IDLE_STYLES[next.idle].fidget) * 0.5);
      }
    },
    get style() { return { ...style }; },
    setIntensity(v) { intensity = Math.max(0, Math.min(1.5, Number(v) || 0)); },
    get enabled() { return enabled; },
    get intensity() { return intensity; },
    get gates() { return { ...gates }; },
    get activeTracks() { return tracks.map((t) => ({ id: t.id, bone: t.bone, aim: !!t.aim, side: t.aim?.side || null, tag: t.tag, explicit: t.explicit, ending: t.endAt !== null })); },
    // test hooks
    debug: {
      beat(amp = 0.8) { onBeat(lastNow ?? 0, amp, getState()); },
      fidget(name) { return spawnFidget(lastNow ?? 0, getState(), name); },
      glance() { spawnGlance(lastNow ?? 0); },
      weightShift() { spawnWeightShift(lastNow ?? 0, getState()); },
      armTarget(side = 'right') {
        const tr = tracks.find((t) => t.aim && t.aim.side === side);
        return tr ? tr.aim : null;
      },
      get lastBeat() { return beh.talk.beatAt; },
      talkArms() { return Object.fromEntries(['left', 'right'].map((s) => [s, { w: +beh.arms[s].w.x.toFixed(3), active: beh.arms[s].active, pos: beh.arms[s].pos?.map((v) => +v.toFixed(3)), palmUp: +beh.arms[s].twist.x.toFixed(1), curl: beh.arms[s].curl }])); },
    },
  };
  }
