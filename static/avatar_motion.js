// How the avatar moves. Nothing is played back from a file and no AI model drives it: a set of layers, each a few
// numbers chasing targets on springs, decides every bone every frame, and the targets come from what the agent is
// doing, what the voice sounds like right now, and the words being spoken.
//
//   posture     per agent state: idle stands relaxed; thinking looks up and to one side with a hand to the chin;
//               working looks down at the work with hands busy in front; waiting (an approval) turns to you, leans
//               in and clasps its hands; replying faces you
//   breathing   a slow rhythm in the chest and shoulders; quicker in-breaths before phrases while speaking
//   weight      the weight moves from leg to leg every few seconds: hips shift, the free knee bends, shoulders counter
//   life        slow noise on head, neck and spine; eye saccades and glances; blinks (more when attention moves)
//   habits      when idle for a while: look around, tilt the head, roll the shoulders, stretch, sigh, check a hand, and
//               settle into a resting pose (arms down, hands clasped, a hand on the hip) for a while
//   speech      beats (stressed syllables, found in the voice's loudness) give hand strokes and nods; the hands move
//               between talking poses on beats and hold between them (as in Lumi); the words give cues timed to when
//               they are said: a wave on a greeting, a shrug on "maybe", a hand to the chest on "I", an open palm on
//               "you", a head tilt on a question, a small shake on "no", a nod on "yes", counting on lists
//   mouth       mouth shapes (aa, ih, ou, ee, oh) from the voice's frequency bands
//   camera      the eyes and head follow the camera as you orbit, within what a neck can do; past that, the upper
//               body turns a little, and from behind it simply looks ahead
//
// The arms are aimed here (forward kinematics at rest, two-bone IK for gestures). room.js then runs the
// body-collision pass, so on any build of avatar the arms rest against the body instead of passing through it.

const TAU = Math.PI * 2;
const clamp = (v, lo, hi) => Math.max(lo, Math.min(hi, v));
const clamp01 = (v) => clamp(v, 0, 1);
const rand = (lo, hi) => lo + Math.random() * (hi - lo);
const pick = (arr) => arr[Math.floor(Math.random() * arr.length)];
const smoother = (x) => { x = clamp01(x); return x * x * x * (x * (x * 6 - 15) + 10); };

// Three slow sines that never line up: smooth, wandering, in -1..1.
function drift(t, seed) {
  return (Math.sin(t * 0.731 + seed * 12.9) + Math.sin(t * 0.419 + seed * 78.2) * 0.7 + Math.sin(t * 1.283 + seed * 37.7) * 0.4) / 2.1;
}

// A damped spring: x follows the target; omega is how quick, zeta how damped (1 = no overshoot).
class Spring {
  constructor(x = 0) { this.x = x; this.v = 0; }
  step(target, omega, dt, zeta = 1) {
    const n = Math.max(1, Math.ceil(dt / (1 / 120)));
    const h = dt / n;
    for (let i = 0; i < n; i++) {
      this.v += (omega * omega * (target - this.x) - 2 * zeta * omega * this.v) * h;
      this.x += this.v * h;
    }
    return this.x;
  }
  kick(v) { this.v += v; }
}
class Spring3 {
  constructor() { this.s = [new Spring(), new Spring(), new Spring()]; this.init = false; }
  step(t, omega, dt, zeta = 1) {
    if (!this.init) { this.s.forEach((s, i) => { s.x = t[i]; }); this.init = true; }
    return this.s.map((s, i) => s.step(t[i], omega, dt, zeta));
  }
}

// An envelope: rises over `attack`, holds, falls over `release` (seconds). value(t) in 0..1.
function envelope(start, attack, hold, release) {
  return {
    start, end: start + attack + hold + release,
    value(t) {
      const e = t - start;
      if (e < 0) return 0;
      if (e < attack) return smoother(e / attack);
      if (e < attack + hold) return 1;
      return 1 - smoother((e - attack - hold) / release);
    },
  };
}

// Each state's posture. Angles in radians; `side` (+1/-1) is picked when the state starts. gaze: [yaw toward side,
// pitch + down]; head: [yaw, pitch, roll]; hands: which hand pose (see handTargets) the arms take.
const POSES = {
  idle:     { gaze: [0, 0],        head: [0, 0, 0],          lean: 0,     twist: 0,    breath: 0.23, blink: [2.2, 6.0], hands: null },
  thinking: { gaze: [0.42, -0.22], head: [0.15, -0.08, 0.1], lean: -0.02, twist: 0.05, breath: 0.19, blink: [3.5, 8.0], hands: "chin" },
  working:  { gaze: [-0.08, 0.32], head: [-0.04, 0.2, 0],    lean: 0.05,  twist: 0,    breath: 0.27, blink: [2.5, 6.0], hands: "work" },
  waiting:  { gaze: [0, 0],        head: [0, 0.02, 0.11],    lean: 0.05,  twist: 0,    breath: 0.26, blink: [1.8, 4.5], hands: "clasp" },
  replying: { gaze: [0, 0],        head: [0, 0, 0.03],       lean: 0.02,  twist: 0,    breath: 0.26, blink: [2.0, 5.0], hands: null },
};

// Talking hand poses, [out, up, forward] in metres from the shoulder (for a 1.6 m avatar; scaled to the model).
// Around chest height and out from the body, so a gesture reads against the torso. (Lumi's "open" style.)
const TALK_POSES = [[0.12, -0.15, 0.27], [0.18, -0.12, 0.24], [0.09, -0.18, 0.26], [0.15, -0.09, 0.28], [0.06, -0.2, 0.25]];
const RESTS = ["down", "down", "clasp", "hip", "down", "behind"];
const HABITS = ["lookAround", "headTilt", "shoulderRoll", "sigh", "stretch", "checkHand", "neckStretch", "lookDown", "rock"];

// Words that carry a gesture, by what they cue. Matched on whole words, case-insensitive.
const CUES = [
  ["wave", /^(hi|hello|hey|hiya|howdy|bye|goodbye|morning)$/],
  ["shrug", /^(maybe|perhaps|probably|guess|dunno|unsure|whatever|possibly|hmm+|eh)$/],
  ["self", /^(i|i'm|i've|i'd|i'll|me|my|myself)$/],
  ["you", /^(you|you're|your|yours|yourself|you've|you'd)$/],
  ["no", /^(no|not|don't|never|can't|won't|nope|isn't|wasn't|doesn't|didn't|nothing|nobody)$/],
  ["yes", /^(yes|yeah|yep|sure|exactly|right|absolutely|definitely|agreed|totally|indeed|correct)$/],
  ["count", /^(first|firstly|second|secondly|third|then|next|finally|lastly|also|one|two|three)$/],
  ["wide", /^(everything|all|huge|massive|whole|entire|everywhere|lots|big|many|always)$/],
  ["small", /^(little|tiny|small|bit|slightly|minor|just|few)$/],
];

export function createAvatarMotion({ THREE, vrm, scene, camera, armDown, elbowBend }) {
  const hum = vrm.humanoid;
  const bone = (n) => hum.getNormalizedBoneNode(n);
  const B = {};
  for (const n of ["hips", "spine", "chest", "upperChest", "neck", "head", "leftShoulder", "rightShoulder",
    "leftUpperArm", "rightUpperArm", "leftLowerArm", "rightLowerArm", "leftHand", "rightHand",
    "leftUpperLeg", "rightUpperLeg", "leftLowerLeg", "rightLowerLeg", "leftFoot", "rightFoot"]) B[n] = bone(n);

  vrm.scene.updateMatrixWorld(true);
  const V = () => new THREE.Vector3();
  const hipsRest = B.hips ? B.hips.position.clone() : V();
  let legLen = 0.8;
  if (B.leftUpperLeg && B.leftFoot) legLen = Math.max(0.3, B.leftUpperLeg.getWorldPosition(V()).distanceTo(B.leftFoot.getWorldPosition(V())));
  const headY = B.head ? B.head.getWorldPosition(V()).y : 1.45;
  const scale = clamp(headY / 1.45, 0.5, 1.6);           // gesture distances were tuned on a 1.6 m avatar

  // the eyes follow a point in the room; three-vrm turns that into eye bones or eye expressions
  const gazePoint = new THREE.Object3D();
  scene.add(gazePoint);
  if (vrm.lookAt) vrm.lookAt.target = gazePoint;

  const S = {};
  for (const k of ["gazeYaw", "gazePitch", "headYaw", "headPitch", "headRoll", "lean", "twist", "sway", "camYaw", "camPitch", "bodyTurn",
    "nod", "shake", "tilt", "happy", "sad", "brows", "shoulderUp", "chestUp", "talk", "energyNow", "breathAmp",
    "aa", "ih", "ou", "ee", "oh", "kneeL", "kneeR"]) S[k] = new Spring();

  const cfg = { energy: 0.55, gestures: true, idle: true };
  let state = "idle", side = 1, t = 0, breathPhase = 0, stateSince = 0;
  // eyes
  let saccade = [0, 0], nextSaccade = rand(0.4, 1.5), glance = [0, 0], glanceUntil = 0, nextGlance = rand(2, 5);
  let blinkAt = rand(1, 3), blinkT = -1, blinkAgain = false;
  // weight
  let swayTarget = rand(0.01, 0.018) * (Math.random() < 0.5 ? -1 : 1), nextSway = rand(5, 10);
  // habits and resting poses
  let habit = null, nextHabit = rand(6, 12), rest = "down", nextRest = rand(18, 35), restW = new Spring();
  // reactions
  let glowHappy = 0, glowSad = 0;
  // speech
  const talk = { baseline: 0, nextBeatOk: 0, beatAt: -10, lastVoice: -10, phraseAt: -10, dominant: "right", breathIn: -10 };
  const arms = { left: makeArm("left"), right: makeArm("right") };
  let cues = [], speakingUntil = 0, sentenceEnergy = 1, synthBeatAt = 0;

  function makeArm(name) {
    return { name, s: name === "left" ? 1 : -1, w: new Spring(), pose: -1, poseAt: -10, nextPose: 0, target: null, pos: new Spring3(),
      beats: [], active: false, phase: Math.random() * TAU, override: null };
  }

  // ---------------------------------------------------------------- inputs
  function setState(s) {
    const next = POSES[s] ? s : "idle";
    if (next === state) return;
    state = next;
    stateSince = t;
    if (next === "thinking") side = Math.random() < 0.5 ? -1 : 1;
    glanceUntil = 0;
    nextGlance = t + rand(1.5, 4);
    blinkAt = Math.min(blinkAt, t + 0.15);          // people blink as their attention moves
    habit = null;
    nextHabit = t + rand(4, 9);
  }

  function react(kind) {
    if (kind === "done") { S.nod.kick(1.7); glowHappy = 2.4; }
    else if (kind === "error") { glowSad = 3; S.shake.kick(2.2); S.headRoll.kick(-0.4); }
    else if (kind === "notice") { S.brows.kick(2.5); S.lean.kick(0.15); blinkAt = Math.min(blinkAt, t + 0.1); }
  }

  // What is about to be said and how long it takes: gestures are scheduled at the moment each word is spoken
  // (a little early -- a gesture's stroke lands on its word, so it starts just before it).
  function speak(text, duration) {
    if (!text) { speakingUntil = Math.min(speakingUntil, t + 0.3); return; }
    const clean = String(text);
    const total = Math.max(1, clean.length);
    const now = t;
    speakingUntil = now + duration;
    talk.breathIn = now - 0.05;                     // a quick in-breath as a clip starts
    sentenceEnergy = /!/.test(clean) ? 1.35 : /\?/.test(clean) ? 1.1 : 1;
    const seen = new Set();
    const rx = /[A-Za-z']+|[?!.]/g;
    let m;
    while ((m = rx.exec(clean))) {
      const at = now + (m.index / total) * duration;
      const w = m[0].toLowerCase();
      if (w === "?") { cues.push({ kind: "question", at: at - 0.5 }); continue; }
      if (w === "!" || w === ".") continue;
      for (const [kind, re] of CUES) {
        if (!re.test(w)) continue;
        // one of each per clip (except counting), and greetings only near the start
        if (seen.has(kind) && kind !== "count") break;
        if (kind === "wave" && m.index / total > 0.25) break;
        if (kind === "self" && Math.random() < 0.45) break;      // not every "I" gets a hand to the chest
        if (kind === "you" && Math.random() < 0.35) break;
        seen.add(kind);
        cues.push({ kind, at: at - 0.18 });
        break;
      }
    }
    cues.sort((a, b) => a.at - b.at);
    if (cues.length > 12) cues = cues.slice(0, 12);
  }

  function configure(c = {}) {
    if (c.energy != null) cfg.energy = clamp01(+c.energy);
    if (c.gestures != null) cfg.gestures = !!c.gestures;
    if (c.idle_life != null) cfg.idle = !!c.idle_life;
  }

  // ---------------------------------------------------------------- IK helpers
  const tmp = { a: V(), b: V(), c: V(), d: V(), e: V(), q: new THREE.Quaternion(), q2: new THREE.Quaternion(), pq: new THREE.Quaternion() };

  // Turn `b` (weight w) so the direction to its child (childLocal) points along `dirWorld`.
  function aim(b, childLocal, dirWorld, w) {
    if (!b || !b.parent || w <= 0.001) return;
    b.parent.getWorldQuaternion(tmp.pq);
    const local = tmp.d.copy(dirWorld).applyQuaternion(tmp.pq.invert()).normalize();
    const rest = tmp.e.copy(childLocal).normalize();
    tmp.q.setFromUnitVectors(rest, local);
    b.quaternion.slerp(tmp.q, clamp01(w));
  }

  // Two-bone IK: put the hand of `arm` at `target` (world), elbow towards `pole` (world), blended by w.
  function solveArm(side, target, pole, w) {
    const upper = B[`${side}UpperArm`], lower = B[`${side}LowerArm`], hand = B[`${side}Hand`];
    if (!upper || !lower || !hand || w <= 0.001) return;
    upper.updateWorldMatrix(true, false);
    const sh = upper.getWorldPosition(tmp.a);
    const l1 = lower.position.length() * scaleOf(upper), l2 = hand.position.length() * scaleOf(lower);
    const dir = tmp.b.copy(target).sub(sh);
    const d = clamp(dir.length(), 0.02, (l1 + l2) * 0.999);
    dir.normalize();
    const a = (l1 * l1 - l2 * l2 + d * d) / (2 * d);
    const h = Math.sqrt(Math.max(0, l1 * l1 - a * a));
    const p = tmp.c.copy(pole).sub(sh);
    p.addScaledVector(dir, -p.dot(dir));
    if (p.lengthSq() < 1e-8) p.set(0, -1, 0);
    p.normalize();
    const elbow = V().copy(sh).addScaledVector(dir, a).addScaledVector(p, h);
    aim(upper, lower.position, V().copy(elbow).sub(sh), w);
    upper.updateWorldMatrix(false, true);
    const el = lower.getWorldPosition(V());
    const handTarget = V().copy(sh).addScaledVector(dir, d);
    aim(lower, hand.position, handTarget.sub(el), w);
    lower.updateWorldMatrix(false, true);
  }
  const _s = V();
  function scaleOf(b) { b.getWorldScale(_s); return _s.x || 1; }

  // A point relative to a shoulder: [out, up, forward] metres (scaled to the model), in world space.
  function fromShoulder(side, rel, out = V()) {
    const up = B[`${side}UpperArm`];
    if (!up) return out.set(0, 1, 0.2);
    up.getWorldPosition(out);
    const s = side === "left" ? 1 : -1;
    return out.add(tmp.e.set(s * rel[0] * scale, rel[1] * scale, rel[2] * scale));
  }
  function fromBone(name, off, out = V()) {
    const b = B[name] || B.chest || B.spine;
    b.getWorldPosition(out);
    return out.add(tmp.e.set(off[0] * scale, off[1] * scale, off[2] * scale));
  }
  function poleFor(side, out = V(), [x, y, z] = [0.32, -0.55, -0.28]) {
    return fromShoulder(side, [x, y, z], out);
  }

  // Where each hand goes for a held pose (world), with its own pole. null = hang at the side (no IK).
  function handTargets(kind, sideName) {
    const s = sideName === "left" ? 1 : -1;
    const near = (side > 0) === (sideName === "left");       // the hand on the side the state turned to
    switch (kind) {
      case "chin":
        if (near) return { target: fromBone("head", [s * 0.01, -0.06, 0.1]), pole: poleFor(sideName, V(), [0.25, -0.6, -0.1]), w: 1 };
        return { target: fromBone("hips", [-s * 0.05, 0.16, 0.15]), pole: poleFor(sideName, V(), [0.3, -0.5, -0.3]), w: 0.85 };   // arm across the waist
      case "clasp":
        return { target: fromBone("hips", [s * 0.035, 0.04, 0.17]), pole: poleFor(sideName, V(), [0.35, -0.5, -0.25]), w: 0.9 };
      case "hip":
        if (sideName === (side > 0 ? "left" : "right")) return { target: fromBone("hips", [s * 0.15, 0.08, 0.0]), pole: poleFor(sideName, V(), [0.45, -0.2, -0.45]), w: 0.9 };
        return null;
      case "behind":
        return { target: fromBone("hips", [s * 0.05, 0.0, -0.14]), pole: poleFor(sideName, V(), [0.35, -0.6, 0.1]), w: 0.75 };
      case "work":
        return { target: fromBone("hips", [s * 0.11, 0.14, 0.26]), pole: poleFor(sideName, V(), [0.35, -0.5, -0.25]), w: 0.9 };
      default:
        return null;
    }
  }

  // ---------------------------------------------------------------- habits (idle life)
  function startHabit(name) {
    const e = (a, h, r) => envelope(t, a, h, r);
    const dir = Math.random() < 0.5 ? -1 : 1;
    switch (name) {
      case "lookAround": return { name, env: e(0.9, rand(1.2, 2.2), 0.9), yaw: dir * rand(0.35, 0.55), pitch: rand(-0.08, 0.06) };
      case "headTilt": return { name, env: e(0.7, rand(1.5, 3), 0.8), roll: dir * rand(0.12, 0.2) };
      case "shoulderRoll": return { name, env: e(0.6, 0.4, 0.8), shoulders: 1 };
      case "sigh": return { name, env: e(1.0, 0.4, 1.4), sigh: 1 };
      case "stretch": return { name, env: e(1.1, rand(1.0, 1.6), 1.2), stretch: 1 };
      case "checkHand": return { name, env: e(0.8, rand(1.2, 2), 0.9), hand: dir > 0 ? "left" : "right" };
      case "neckStretch": return { name, env: e(0.8, 0.8, 0.8), roll: dir * 0.28, second: e(t + 2.3, 0.8, 0.8, 0.8) };
      case "lookDown": return { name, env: e(0.7, rand(1, 2), 0.8), yaw: dir * 0.1, pitch: 0.35 };
      case "rock": return { name, env: e(0.6, 1.6, 0.6), rock: 1 };
      default: return null;
    }
  }

  // ---------------------------------------------------------------- speech: beats, phrases, talking hands, cues
  function onBeat(amp) {
    talk.beatAt = t;
    if (Math.random() < 0.6) S.nod.kick(1.1 * amp * (0.6 + cfg.energy));
    if (amp > 0.8 && Math.random() < 0.4) S.brows.kick(1.2);
    for (const a of Object.values(arms)) if (a.active && a.w.x > 0.2) a.beats.push({ t0: t, amp: amp * (0.6 + 0.6 * cfg.energy) * sentenceEnergy });
  }

  function updateBeats(dt, level, speaking) {
    for (const a of Object.values(arms)) a.beats = a.beats.filter((b) => t - b.t0 < 1.2);
    if (!speaking) { talk.baseline *= Math.exp(-dt * 2); return; }
    talk.baseline += (level - talk.baseline) * Math.min(1, dt * 1.6);
    const onset = level > talk.baseline * 1.45 + 0.1 && level > 0.22;
    if (onset && t >= talk.nextBeatOk) {
      onBeat(clamp((level - talk.baseline) * 2.4, 0.35, 1));
      talk.nextBeatOk = t + rand(0.65, 1.1) / (0.7 + 0.6 * cfg.energy);
    }
  }

  function talkPoseFor(a) {
    let i = Math.floor(Math.random() * TALK_POSES.length);
    if (i === a.pose) i = (i + 1 + Math.floor(Math.random() * (TALK_POSES.length - 1))) % TALK_POSES.length;
    a.pose = i;
    a.poseAt = t;
    a.nextPose = t + rand(2.2, 4.5);
    return TALK_POSES[i];
  }

  function runCues() {
    while (cues.length && cues[0].at <= t) {
      const c = cues.shift();
      if (t - c.at > 0.6) continue;                  // stale (the clip was skipped or paused)
      const dom = arms[talk.dominant];
      const other = arms[talk.dominant === "left" ? "right" : "left"];
      const hold = (a, rel, secs, extra = {}) => { a.override = { rel, until: t + secs, start: t, ...extra }; };
      switch (c.kind) {
        case "wave": if (cfg.gestures) hold(arms.right, [0.2, 0.16, 0.12], 1.5, { wave: true }); S.happy.kick(1.2); break;
        case "shrug": S.shoulderUp.kick(1.4); S.tilt.kick(side * 1.4); if (cfg.gestures) { hold(dom, [0.22, -0.2, 0.2], 1.1, { palmUp: true }); hold(other, [0.22, -0.2, 0.2], 1.1, { palmUp: true }); } break;
        case "self": if (cfg.gestures) hold(dom, [-0.02, -0.16, 0.12], 1.0, { toChest: true }); break;
        case "you": if (cfg.gestures) hold(dom, [0.1, -0.12, 0.38], 0.9, { palmUp: true }); break;
        case "no": S.shake.kick(1.6 * (0.6 + cfg.energy)); break;
        case "yes": S.nod.kick(1.4 * (0.6 + cfg.energy)); break;
        case "count": if (cfg.gestures) { hold(dom, [0.05, -0.12, 0.3], 0.8); hold(other, [0.06, -0.15, 0.28], 0.8); } break;
        case "wide": if (cfg.gestures) { hold(dom, [0.3, -0.12, 0.2], 0.9, { palmUp: true }); hold(other, [0.3, -0.12, 0.2], 0.9, { palmUp: true }); } break;
        case "small": if (cfg.gestures) { hold(dom, [0.03, -0.14, 0.3], 0.8); hold(other, [0.03, -0.14, 0.3], 0.8); } break;
        case "question": S.tilt.kick(side * 1.8); S.brows.kick(2.2); S.lean.kick(0.12); break;
      }
    }
  }

  // ---------------------------------------------------------------- the frame
  function update(dt, { level = 0, freq = null, binHz = 187.5, replying = false } = {}) {
    dt = Math.min(dt, 0.05);
    t += dt;
    const P = POSES[state];
    const E = cfg.energy;
    const voiced = level > 0.05;
    if (voiced) talk.lastVoice = t;
    // speaking: the voice is playing (with a short hold through pauses between sentences)
    const speaking = voiced || t - talk.lastVoice < 0.9 || t < speakingUntil;
    // text replies with no voice still get a little life: soft beats at speech-like intervals
    let lvl = level;
    if (!speaking && replying && state === "replying" && cfg.gestures) {
      if (t > synthBeatAt) { synthBeatAt = t + rand(0.7, 1.4); talk.lastVoice = t; lvl = 0; onBeat(0.4); }
    }
    runCues();
    updateBeats(dt, lvl, speaking);

    // ---- where the camera is, relative to the avatar (who faces +Z)
    vrm.scene.updateMatrixWorld();
    const headWorld = B.head ? B.head.getWorldPosition(tmp.a) : tmp.a.set(0, 1.45, 0);
    const toCam = tmp.b.copy(camera.position).sub(headWorld);
    let camYaw = Math.atan2(toCam.x, toCam.z);
    const camPitch = Math.atan2(toCam.y, Math.hypot(toCam.x, toCam.z));
    // from behind there is nothing to look at: look ahead. In between, eyes + head + some upper body follow.
    const behind = Math.abs(camYaw) > 2.2;
    const follow = behind ? 0 : 1 - smoother((Math.abs(camYaw) - 1.4) / 0.8);
    const cy = S.camYaw.step(behind ? 0 : camYaw * follow, 2.2, dt);
    const cp = S.camPitch.step(behind ? 0 : clamp(camPitch, -0.6, 0.6) * follow, 2.2, dt);
    const bodyTurn = S.bodyTurn.step(clamp(cy - clamp(cy, -0.9, 0.9), -0.6, 0.6), 1.2, dt);   // the rest of the turn goes to the body

    // ---- eyes: the state's direction, with glances and tiny saccades
    if (t > nextGlance) {
      const away = state === "idle" ? Math.random() < 0.4 : Math.random() < 0.3;
      if (speaking) {         // while talking, a glance is small and unhurried (darting reads badly)
        glance = [rand(-0.12, 0.12), rand(-0.05, 0.05)];
        glanceUntil = t + rand(0.8, 1.8);
        nextGlance = glanceUntil + rand(5, 11);
      } else if (state === "idle" || state === "replying" || state === "waiting") {
        glance = away && state === "idle" ? [rand(-0.4, 0.4), rand(-0.1, 0.14)] : [rand(-0.04, 0.04), rand(-0.03, 0.03)];
        glanceUntil = t + (away ? rand(0.8, 2.2) : rand(1.5, 4));
        nextGlance = glanceUntil + rand(0.3, 3.5);
      } else {
        glance = away ? [-P.gaze[0] * side, -P.gaze[1]] : [rand(-0.08, 0.08), rand(-0.05, 0.05)];
        glanceUntil = t + (away ? rand(0.6, 1.3) : rand(1.5, 3.5));
        nextGlance = glanceUntil + rand(0.3, 2.5);
      }
      if (away && Math.random() < 0.6) blinkAt = Math.min(blinkAt, t + 0.05);
    }
    if (t > nextSaccade) { saccade = [rand(-0.035, 0.035), rand(-0.02, 0.02)]; nextSaccade = t + rand(0.3, 1.6); }
    const g = t < glanceUntil ? glance : [0, 0];
    let hYaw = 0, hPitch = 0, hRoll = 0, habitW = 0;
    if (habit) {
      habitW = habit.env.value(t);
      if (habit.yaw) hYaw = habit.yaw * habitW;
      if (habit.pitch) hPitch = habit.pitch * habitW;
      if (habit.roll) hRoll = habit.roll * habitW - (habit.second ? habit.roll * habit.second.value(t) * 2 : 0);
      if (habit.hand) hPitch = 0.4 * habitW, hYaw = (habit.hand === "left" ? 0.25 : -0.25) * habitW;
      if (t > (habit.second ? habit.second.end : habit.env.end)) habit = null;
    }
    const gazeYaw = S.gazeYaw.step(P.gaze[0] * side + g[0] + saccade[0] + hYaw * 0.8, 14, dt);
    const gazePitch = S.gazePitch.step(P.gaze[1] + g[1] + saccade[1] + hPitch * 0.8, 14, dt);

    // ---- the head follows the eyes part of the way, later and slower, plus the state's own set and the camera
    const nod = S.nod.step(0, 6, dt, 0.55);
    const shake = S.shake.step(0, 9, dt, 0.25);
    const tilt = S.tilt.step(0, 3.5, dt, 0.8);
    const headYaw = S.headYaw.step(P.head[0] * side + gazeYaw * 0.4 + hYaw * 0.6 + clamp(cy, -0.9, 0.9) * 0.55 + drift(t * 0.5, 1) * 0.035, 3.6, dt);
    const headPitch = S.headPitch.step(P.head[1] + gazePitch * 0.4 + hPitch * 0.5 - cp * 0.45 + drift(t * 0.45, 2) * 0.02, 3.6, dt);
    const headRoll = S.headRoll.step(P.head[2] * side + hRoll + drift(t * 0.35, 3) * 0.025, 3, dt);

    // ---- breathing: slower and deeper at rest, quick in-breaths at the start of phrases while speaking
    const restRate = P.breath * (0.9 + 0.2 * E);
    breathPhase += dt * TAU * (speaking ? restRate * 0.8 : restRate);
    if (t - talk.breathIn < 0.35) breathPhase += dt * TAU * 1.2;
    let breath = Math.sin(breathPhase);
    const sigh = habit?.sigh ? habit.env.value(t) : 0;
    const stretch = habit?.stretch ? habit.env.value(t) : 0;
    const shoulderRoll = habit?.shoulders ? habit.env.value(t) : 0;
    const breathAmp = S.breathAmp.step((speaking ? 0.7 : 1) + sigh * 1.6, 2, dt);
    breath *= breathAmp;

    // ---- weight from leg to leg, with the free knee bending
    if (t > nextSway) {
      const reach = state === "idle" ? rand(0.012, 0.022) : rand(0.005, 0.01);
      swayTarget = -Math.sign(swayTarget || 1) * reach;
      nextSway = t + rand(6, 14) / (0.75 + 0.5 * E);
    }
    const rock = habit?.rock ? Math.sin((t - habit.env.start) * 2.6) * 0.012 * habit.env.value(t) : 0;
    const sway = S.sway.step(swayTarget, 1.1, dt);
    const lean = S.lean.step(P.lean + rock + stretch * -0.04, 2.2, dt);
    const twist = S.twist.step(P.twist * side + drift(t * 0.3, 4) * 0.015, 2, dt) + bodyTurn;
    const hipRoll = sway * 2.4;
    const legSwing = Math.atan2(sway, legLen);
    // the leg the weight is off bends a little at the knee
    const kneeL = S.kneeL.step(sway < 0 ? clamp(-sway * 9, 0, 0.18) : 0, 2.5, dt);
    const kneeR = S.kneeR.step(sway > 0 ? clamp(sway * 9, 0, 0.18) : 0, 2.5, dt);
    if (B.hips) {
      B.hips.position.set(hipsRest.x + sway, hipsRest.y - Math.abs(sway) * 0.12 - (kneeL + kneeR) * 0.01, hipsRest.z);
      B.hips.rotation.set(lean * 0.3, twist * 0.3, hipRoll);
    }
    if (B.leftUpperLeg) B.leftUpperLeg.rotation.set(-lean * 0.3 - kneeL * 0.5, 0, -legSwing - hipRoll);
    if (B.rightUpperLeg) B.rightUpperLeg.rotation.set(-lean * 0.3 - kneeR * 0.5, 0, -legSwing - hipRoll);
    if (B.leftLowerLeg) B.leftLowerLeg.rotation.set(kneeL, 0, 0);
    if (B.rightLowerLeg) B.rightLowerLeg.rotation.set(kneeR, 0, 0);
    if (B.leftFoot) B.leftFoot.rotation.set(-kneeL * 0.5, 0, legSwing);
    if (B.rightFoot) B.rightFoot.rotation.set(-kneeR * 0.5, 0, legSwing);

    const chestUp = S.chestUp.step(stretch * 0.12 + sigh * 0.04, 3, dt);
    const shoulderUp = S.shoulderUp.step(stretch * 0.1 + shoulderRoll * 0.12 - sigh * 0.04, 4, dt, 0.7);
    if (B.spine) B.spine.rotation.set(lean * 0.5 - breath * 0.007 - chestUp * 0.3, twist * 0.4 + drift(t * 0.27, 5) * 0.01, -hipRoll * 0.9 + drift(t * 0.31, 6) * 0.012);
    if (B.chest) B.chest.rotation.set(lean * 0.3 - breath * 0.014 - chestUp * 0.5 + nod * 0.1, twist * 0.3, -hipRoll * 0.25);
    if (B.upperChest) B.upperChest.rotation.set(-breath * 0.012 - chestUp * 0.3, twist * 0.1, 0);
    const shoulderLift = breath * 0.014 + shoulderUp + shoulderRoll * Math.sin((t - (habit?.env.start || 0)) * 4) * 0.05;
    if (B.leftShoulder) B.leftShoulder.rotation.set(0, -shoulderRoll * 0.08, shoulderLift);
    if (B.rightShoulder) B.rightShoulder.rotation.set(0, shoulderRoll * 0.08, -shoulderLift);
    // the head stays level while the chest rises under it
    const tiltRoll = tilt * 0.6;
    const shakeYaw = shake * 0.35;
    const headX = headPitch + nod * 0.45 - stretch * 0.15;
    if (B.neck) B.neck.rotation.set(headX * 0.4 + breath * 0.012 - lean * 0.5, (headYaw + shakeYaw) * 0.4 - twist * 0.3, (headRoll + tiltRoll) * 0.35);
    if (B.head) B.head.rotation.set(headX * 0.6 + breath * 0.008, (headYaw + shakeYaw) * 0.6 - twist * 0.2, (headRoll + tiltRoll) * 0.65);

    // ---- arms: rest by forward kinematics, then IK for whatever the hands are doing
    vrm.scene.updateMatrixWorld();
    fkArms(breath, stretch);
    vrm.scene.updateMatrixWorld();
    armsIK(dt, speaking, lvl);

    // ---- habits and resting poses (idle only)
    if (state === "idle" && !speaking && cfg.idle) {
      if (!habit && t > nextHabit && t - stateSince > 3) {
        habit = startHabit(pick(HABITS));
        nextHabit = t + rand(7, 16) / (0.6 + 0.8 * E);
        if (habit && Math.random() < 0.5) blinkAt = Math.min(blinkAt, t + 0.2);
      }
      if (t > nextRest) {
        rest = pick(RESTS.filter((r) => r !== rest));
        nextRest = t + rand(20, 40);
      }
    } else if (state !== "idle") {
      rest = "down";
    }

    // ---- eyes: aim at the camera (or ahead), offset by the gaze
    if (B.head && vrm.lookAt) {
      const hw = B.head.getWorldPosition(tmp.c);
      const yaw = cy + gazeYaw, pitch = cp - gazePitch;
      gazePoint.position.set(hw.x + Math.sin(yaw) * Math.cos(pitch) * 2, hw.y + Math.sin(pitch) * 2, hw.z + Math.cos(yaw) * Math.cos(pitch) * 2);
    }

    // ---- face
    const em = vrm.expressionManager;
    if (em) {
      glowHappy = Math.max(0, glowHappy - dt);
      glowSad = Math.max(0, glowSad - dt);
      const happy = S.happy.step(clamp01(glowHappy) * 0.6 + (state === "replying" || speaking ? 0.1 : 0), 5, dt);
      const sad = S.sad.step(clamp01(glowSad) * 0.35, 4, dt);
      const brows = S.brows.step(state === "waiting" ? 0.22 : 0, 5, dt, 0.7);
      set(em, "happy", clamp01(happy));
      set(em, "sad", clamp01(sad));
      set(em, "surprised", clamp(brows, 0, 0.45));
      set(em, "relaxed", state === "idle" && !speaking ? 0.12 + sigh * 0.3 : 0);
      mouth(em, dt, level, freq, binHz, happy);
      blink(em, dt, P);
    }
  }

  function set(em, name, v) { try { em.setValue(name, v); } catch { /* the model has no such expression */ } }

  function fkArms(breath, stretch) {
    for (const [sideName, s] of [["left", -1], ["right", 1]]) {
      const upper = B[`${sideName}UpperArm`], lower = B[`${sideName}LowerArm`], hand = B[`${sideName}Hand`];
      const out = breath * 0.01 + stretch * 0.25;
      if (upper) upper.rotation.set(-stretch * 0.15, 0, s * (armDown - out));
      if (lower) lower.rotation.set(0, s * (elbowBend + stretch * -0.1), 0);
      if (hand) hand.rotation.set(drift(t * 0.6, sideName === "left" ? 7 : 8) * 0.04, 0, s * 0.06);
    }
  }

  function armsIK(dt, speaking, level) {
    const E = cfg.energy;
    const talkLevel = S.talk.step(speaking ? clamp01(level * 1.6) : 0, 5, dt, 0.9);
    // a phrase starts when the voice comes back after a pause: which hand leads, and whether the other joins
    const resumed = level > 0.05 && t - talk.lastVoice > 0.35;
    if ((resumed || (speaking && t - talk.phraseAt > 6)) && t - talk.phraseAt > 1.2) {
      talk.phraseAt = t;
      talk.dominant = Math.random() < 0.62 ? "right" : "left";
      const both = Math.random() < 0.55 + 0.2 * E;
      for (const a of Object.values(arms)) a.active = a.name === talk.dominant || both;
    }
    const held = POSES[state].hands || (state === "idle" ? (rest === "down" ? null : rest) : null);
    const beatAge = t - talk.beatAt;
    for (const a of Object.values(arms)) {
      const sideName = a.name;
      let goal = null, pole = null, w = 0, palmUp = 0, toChest = false;
      const o = a.override && t < a.override.until ? a.override : null;
      if (!o) a.override = null;
      // habits that use a hand
      if (habit?.hand === sideName) {
        const hv = habit.env.value(t);
        goal = fromBone("hips", [(sideName === "left" ? 1 : -1) * 0.12, 0.3, 0.3]);
        pole = poleFor(sideName);
        w = hv;
      }
      if (o) {
        const k = smoother((t - o.start) / 0.35) * (1 - smoother((t - (o.until - 0.35)) / 0.35));
        const rel = [...o.rel];
        if (o.wave) rel[0] += Math.sin((t - o.start) * 10) * 0.05;
        goal = o.toChest ? fromBone("upperChest", [(sideName === "left" ? 1 : -1) * 0.03, 0.02, 0.13]) : fromShoulder(sideName, rel);
        pole = poleFor(sideName);
        w = Math.max(w, k);
        palmUp = o.palmUp ? k : 0;
        toChest = !!o.toChest;
      } else if (speaking && a.active && cfg.gestures && state !== "thinking") {
        // talking hands: reposition ON a stressed syllable (once the pose has had time to read), hold between
        if (!a.target || t >= a.nextPose || (beatAge < 0.06 && t - a.poseAt > 0.7)) a.target = talkPoseFor(a);
        const lift = Math.min(1, 0.35 + 0.45 * E + 0.35 * talkLevel);
        const rel = [a.target[0] * (0.55 + 0.45 * lift), -0.36 + (a.target[1] + 0.36) * lift, 0.14 + (a.target[2] - 0.14) * (0.6 + 0.4 * lift)];
        // a slow wander keeps a held pose alive, quieter just after a stroke (stroke -> hold)
        const still = Math.max(0, 1 - beatAge / 0.5);
        const dr = (0.012 + 0.018 * E) * (1 - 0.75 * still);
        rel[0] += Math.sin(t * 0.83 + a.phase) * dr;
        rel[1] += Math.sin(t * 0.61 + a.phase * 1.7) * dr;
        rel[2] += Math.sin(t * 0.47 + a.phase * 0.6) * dr * 0.7;
        // beat strokes: a palm-down dip and push, landing on the accent
        for (const b of a.beats) {
          const e = (t - b.t0) / 0.45;
          if (e >= 0 && e < 1) { const bump = Math.sin(e * Math.PI) * b.amp; rel[1] -= 0.045 * bump; rel[2] += 0.03 * bump; rel[0] += 0.015 * bump; }
        }
        goal = fromShoulder(sideName, rel);
        pole = poleFor(sideName);
        w = 1;
      } else if (held && !speaking) {
        const h = handTargets(held, sideName);
        if (h) {
          goal = h.target; pole = h.pole; w = h.w;
          if (held === "work") {     // busy hands: small alternating taps, like typing or sorting things out
            const k = Math.sin(t * (sideName === "left" ? 6.1 : 5.3) + a.phase);
            goal.y += Math.max(0, k) * 0.012 * scale;
            goal.x += Math.sin(t * 0.7 + a.phase) * 0.02 * scale;
          }
          if (held === "chin" && (side > 0) === (sideName === "left")) goal.y += Math.max(0, Math.sin(t * 1.3)) * 0.006 * scale;   // a thoughtful tap
        }
      }
      const weight = clamp01(a.w.step(goal ? w : 0, goal ? 4.5 + 2 * E : 3.2, dt));
      if (goal) a.pos.step([goal.x, goal.y, goal.z], 6 + 3 * E, dt, 0.78);
      else if (a.pos.init) {
        // drift the remembered goal towards the hanging hand, so the next gesture starts from where the hand is
        const hand = B[`${sideName}Hand`];
        if (hand) { const hp = hand.getWorldPosition(V()); a.pos.step([hp.x, hp.y, hp.z], 3, dt); }
      }
      if (weight > 0.002 && a.pos.init) {
        const p = a.pos.s.map((s) => s.x);
        solveArm(sideName, tmp.d.set(p[0], p[1], p[2]).clone(), pole || poleFor(sideName), weight);
        const hand = B[`${sideName}Hand`];
        if (hand) {
          const s = sideName === "left" ? 1 : -1;
          // the wrist: relaxed, a little palm-in; palm up for open gestures; flat against the chest for "me"
          hand.rotation.x += (-s * 0.9 * palmUp) * weight;
          hand.rotation.z += s * (toChest ? 0.5 : 0.15) * weight;
        }
      }
    }
  }

  // Mouth shapes from the voice: how open from the loudness, which shape from where the energy sits.
  function mouth(em, dt, level, freq, binHz, happy) {
    let aa = 0, ih = 0, ou = 0, ee = 0, oh = 0;
    if (level > 0.02) {
      const open = clamp01(level * 1.5);
      let spread = 0, round = 0;
      if (freq && freq.length) {
        const band = (lo, hi) => {
          let sum = 0, n = 0;
          for (let i = Math.max(1, Math.floor(lo / binHz)); i <= Math.min(freq.length - 1, Math.ceil(hi / binHz)); i++) { sum += freq[i]; n++; }
          return n ? sum / n : 0;
        };
        const low = band(150, 700), mid = band(700, 1800), high = band(1800, 4500);
        const all = low + mid + high + 1e-3;
        spread = clamp01((high / all - 0.22) * 3.5);
        round = clamp01((low / all - 0.5) * 3) * (1 - spread);
      }
      aa = open * (1 - spread * 0.7 - round * 0.8);
      oh = open * round * 0.75;
      ou = open * round * 0.4 * (1 - open);
      ee = open * spread * 0.55;
      ih = open * spread * 0.45;
    }
    const sp = 22;
    set(em, "aa", clamp01(S.aa.step(aa, sp, dt)) * (1 - 0.35 * clamp01(happy)));
    set(em, "ih", clamp01(S.ih.step(ih, sp, dt)));
    set(em, "ou", clamp01(S.ou.step(ou, sp, dt)));
    set(em, "ee", clamp01(S.ee.step(ee, sp, dt)));
    set(em, "oh", clamp01(S.oh.step(oh, sp, dt)));
  }

  function blink(em, dt, P) {
    if (blinkT < 0 && t > blinkAt) blinkT = 0;
    if (blinkT >= 0) {
      blinkT += dt;
      // closes quicker than it opens
      const x = blinkT < 0.06 ? blinkT / 0.06 : 1 - (blinkT - 0.06) / 0.1;
      set(em, "blink", clamp01(x));
      if (blinkT > 0.16) {
        blinkT = -1;
        set(em, "blink", 0);
        blinkAgain = !blinkAgain && Math.random() < 0.18;       // now and then a double blink
        blinkAt = t + (blinkAgain ? 0.12 : rand(P.blink[0], P.blink[1]));
      }
    }
  }

  function dispose() {
    gazePoint.parent?.remove(gazePoint);
    if (vrm.lookAt && vrm.lookAt.target === gazePoint) vrm.lookAt.target = null;
  }

  return {
    update, setState, react, speak, configure, dispose,
    get state() { return state; },
    // true while something is moving enough that the room should render at full rate
    get busy() { return t < speakingUntil + 1 || !!habit || cues.length > 0 || Object.values(arms).some((a) => a.w.x > 0.01 && a.w.x < 0.99); },
  };
}
