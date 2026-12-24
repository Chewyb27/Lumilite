// A body a person could have. Run on a character every frame after the clip, the motion stream, the motion layer and
// the body controller have posed her, it holds every joint to a human range of motion and takes the edge off sudden
// movement, whatever put the bone there: a generated window the model got wrong, an IK target behind her, two layers
// adding up, a clip made on a different body.
//
//   spine, chest   bend forward/back, lean to the side and twist, each a little (the three share a real spine's range)
//   neck, head     nod, tilt, turn -- about what a neck does, together a bit over 90 degrees of turn each way
//   shoulders      the collarbone barely moves; the upper arm can't swing far behind her back, and turns in its socket
//                  about as far as a shoulder does
//   elbow          a hinge: bends one way, 0-150 degrees, a few degrees of carrying angle, never backwards. An elbow
//                  bent out of its plane is first fixed by turning the upper arm about its own axis (swivel()), which
//                  leaves the hand exactly where it was
//   forearm        turns +-115 degrees about itself; wrist bends 75 toward the palm or back, 30 sideways, hardly twists
//                  (the twist belongs to the forearm, so any the clip put in the wrist moves there)
//   hips, knees,   the thigh raises 125 forward, 30 back, 50 out, 25 across; the knee is a hinge, 0-150, never backwards;
//   ankles         the foot tips and turns a little
//   smoothing      every joint above the hips follows its pose through a short lag, and none turns faster than a
//                  person's limb does: a window seam or a pose that snapped no longer jumps (the legs carry her feet and
//                  aren't smoothed)
//
// Measured on normalized VRM bones, which rest at identity in the T-pose, so a bone's local frame is the rest frame and
// its axes come straight from the rest positions and the way she faces (`front`). Bones another solver owns this frame
// (the body controller's IK reads back the pose she ended last frame in: correcting it too made the two fight in a
// 60-120 degree two-frame flicker) are left alone but still tracked, so there's no jump when it lets go.
//
//   const lim = createJointLimits({ THREE, getBone, rest, front })    rest: bone -> Vector3 (vrmRestPositions)
//   each frame: lim.undo() with the other layers' undos, lim.apply(dt, { skip }) after the posing layers
//
// Everything it changes is undone at the start of the next frame, the same way the grounding is, because the mixer
// only rewrites a bone when its clip value changes and a held pose would otherwise pile the correction up.

const DEG = Math.PI / 180;
export const JOINT_LIMITS = {
  // degrees
  spine: { pitch: [-22, 40], roll: 22, twist: 28 },        // pitch + = bending forward
  chest: { pitch: [-18, 30], roll: 18, twist: 30 },
  upperChest: { pitch: [-14, 24], roll: 14, twist: 20 },
  neck: { pitch: [-35, 45], roll: 28, twist: 45 },
  head: { pitch: [-40, 45], roll: 30, twist: 55 },
  shoulder: 30,                                            // collarbone: any direction (more spills to the arm)
  upperArmBehind: 50,                                      // how far behind her side the arm may swing
  // The upper arm turns about itself -110..+175 deg from the T-pose (left arm; the right is mirrored), +-142.5 about
  // +32.5. Her arms hang turned ~74 deg (left +, right -); +-120 about 0 left hands on hips (~160, 2026-12-18) out of
  // reach, and a hand to her chin needs ~-100 the other way. The back of the circle (-148) stays far outside it.
  upperArmTwist: 142.5, upperArmTwistCentre: 32.5,
  elbowFlex: [-6, 150], elbowOff: 14, forearmTwist: 115,
  wristFlex: 75, wristDeviate: 42, wristTwist: 25,
  thighFlex: [-30, 125], thighOut: [-25, 50], thighTwist: 45,  // flex + = leg forward; out + = away from her middle
  knee: [-3, 150], kneeOff: 14, kneeTwist: 32,              // a bent knee turns the shin a little
  foot: 70, footTwist: 45,
  // smoothing: lag (s) per group, and the fastest a bone may turn (deg/s)
  lag: { torso: 0.09, head: 0.07, shoulder: 0.08, upperArm: 0.06, lowerArm: 0.05, hand: 0.04 },
  speed: 900,
};
const SWIVEL_FROM = 6 * DEG, SWIVEL_FULL = 22 * DEG;   // elbow bend over which the swivel fades in
const SWIVEL_MAX = 110 * DEG;                          // about as far as an upper arm rotates in the shoulder

const GROUP = {
  spine: 'torso', chest: 'torso', upperChest: 'torso', neck: 'head', head: 'head',
  leftShoulder: 'shoulder', rightShoulder: 'shoulder', leftUpperArm: 'upperArm', rightUpperArm: 'upperArm',
  leftLowerArm: 'lowerArm', rightLowerArm: 'lowerArm', leftHand: 'hand', rightHand: 'hand',
};
const TORSO = ['spine', 'chest', 'upperChest', 'neck', 'head'];
const LEGS = ['leftUpperLeg', 'leftLowerLeg', 'leftFoot', 'rightUpperLeg', 'rightLowerLeg', 'rightFoot'];
const ARMS = ['leftShoulder', 'leftUpperArm', 'leftLowerArm', 'leftHand', 'rightShoulder', 'rightUpperArm', 'rightLowerArm', 'rightHand'];

export function createJointLimits({ THREE, getBone, rest, front, limits = {} }) {
  const V = THREE.Vector3, Q = THREE.Quaternion;
  const L = { ...JOINT_LIMITS, ...limits, lag: { ...JOINT_LIMITS.lag, ...(limits.lag || {}) } };
  const up = new V(0, 1, 0);
  const fwd = front.clone().setY(0).normalize();
  const left = new V().crossVectors(up, fwd).normalize();   // her left
  const sides = {};
  for (const side of ['left', 'right']) {
    const p = (b) => rest[`${side}${b}`];
    if (!p('UpperArm') || !p('LowerArm') || !p('Hand')) continue;
    const fore = p('Hand').clone().sub(p('LowerArm')).normalize();          // the forearm's (and hand's) own axis
    const upper = p('LowerArm').clone().sub(p('UpperArm')).normalize();     // the upper arm's own axis
    const hinge = new V().crossVectors(fore, front).normalize();            // elbow flexion axis
    const across = new V().crossVectors(hinge, fore).normalize();           // flexing moves the forearm toward +across
    const thigh = p('LowerLeg') && p('UpperLeg') ? p('LowerLeg').clone().sub(p('UpperLeg')).normalize() : new V(0, -1, 0);
    const shin = p('Foot') && p('LowerLeg') ? p('Foot').clone().sub(p('LowerLeg')).normalize() : new V(0, -1, 0);
    const foot = p('Toes') && p('Foot') ? p('Toes').clone().sub(p('Foot')).normalize() : fwd.clone();
    sides[side] = { fore, upper, hinge, across, thigh, shin, foot, out: side === 'left' ? 1 : -1 };
  }
  const bones = [...TORSO, ...ARMS, ...LEGS].filter((b) => getBone(b));
  const undo = new Map();     // bone -> { node, before, after }
  const last = new Map();     // bone -> what we left last frame (the smoothing runs from there)
  const counts = { swivel: 0, elbow: 0, forearm: 0, wrist: 0, torso: 0, shoulder: 0, leg: 0, smooth: 0, speed: 0 };
  const clamped = {};         // bone -> degrees it wanted to turn in its last speed-limited frame (debugging)
  const qt = new Q(), qs = new Q(), qr = new Q(), va = new V();

  // q = swing * twist about unit axis `ax`; returns the twist angle and the swing as a rotation vector (radians)
  function decompose(q, ax, outSwing) {
    const p = ax.x * q.x + ax.y * q.y + ax.z * q.z;
    qt.set(ax.x * p, ax.y * p, ax.z * p, q.w);
    if (qt.lengthSq() < 1e-12) qt.set(0, 0, 0, 1); else qt.normalize();
    if (qt.w < 0) qt.set(-qt.x, -qt.y, -qt.z, -qt.w);
    const twist = 2 * Math.atan2(qt.x * ax.x + qt.y * ax.y + qt.z * ax.z, qt.w);
    qs.copy(q).multiply(qr.copy(qt).invert());
    if (qs.w < 0) qs.set(-qs.x, -qs.y, -qs.z, -qs.w);
    const ang = 2 * Math.acos(Math.min(1, qs.w));
    outSwing.set(qs.x, qs.y, qs.z);
    if (outSwing.lengthSq() > 1e-12) outSwing.normalize().multiplyScalar(ang); else outSwing.set(0, 0, 0);
    return twist;
  }
  function compose(out, swingVec, ax, twist) {
    const a = swingVec.length();
    if (a > 1e-9) qs.setFromAxisAngle(va.copy(swingVec).divideScalar(a), a); else qs.set(0, 0, 0, 1);
    qt.setFromAxisAngle(ax, twist);
    return out.copy(qs).multiply(qt);
  }
  const clamp = (v, lo, hi) => Math.min(hi, Math.max(lo, v));
  // over: label -> the furthest past its range a joint was asked to go (degrees, signed by the side it went over)
  const over = {};
  // A twist is read on a circle and placed within half a turn of the middle of its range, then clamped to the range.
  // (Plainly read and clamped around 0, an arm turned just past the back of the circle read as the far end and was
  // clamped to the OTHER limit, snapping 120 deg every frame, 2026-12-17; followed from read to read instead, a wrong
  // side once taken was kept and an arm at rest read -185. Placed about the middle, the back of the circle is far
  // outside the range on both sides.)
  function clampTwist(node, twist, lim, centre = 0) {
    let t = twist;
    while (t - centre > Math.PI) t -= 2 * Math.PI;
    while (t - centre < -Math.PI) t += 2 * Math.PI;
    return clamp(t, centre - lim, centre + lim);   // (turning by the result - twist lands on it whichever way twist was read)
  }
  const note = (k, rad) => { const d = rad / DEG; if (Math.abs(d) > 0.05 && Math.abs(d) > Math.abs(over[k] || 0)) over[k] = +d.toFixed(1); };
  const sw = new V(), tmp = new Q();
  const sym = (x) => [-x, x];

  // A joint as swing about two axes across its bone plus twist about the bone, each held to [lo, hi] (degrees).
  function limitSwingTwist(node, boneAxis, axA, rangeA, axB, rangeB, rangeT, kind, label = kind) {
    const q = node.quaternion;
    const twist = decompose(q, boneAxis, sw);
    const a = sw.dot(axA), b = sw.dot(axB);
    const a2 = clamp(a, rangeA[0] * DEG, rangeA[1] * DEG), b2 = clamp(b, rangeB[0] * DEG, rangeB[1] * DEG);
    const t2 = clamp(twist, rangeT[0] * DEG, rangeT[1] * DEG);
    if (Math.abs(a2 - a) + Math.abs(b2 - b) + Math.abs(t2 - twist) < 1e-4) return false;
    counts[kind]++;
    note(label + '.a', a - a2); note(label + '.b', b - b2); note(label + '.t', twist - t2);
    sw.copy(axA).multiplyScalar(a2).addScaledVector(axB, b2);
    compose(tmp, sw, boneAxis, t2);
    q.copy(tmp);
    return true;
  }

  // Elbow and wrist. `kind`: 'elbow' | 'wrist'. Returns the twist it moved out (radians, wrist only).
  function limitArmJoint(node, s, kind) {
    const q = node.quaternion;
    const twist = decompose(q, s.fore, sw);
    const aH = sw.dot(s.hinge), aX = sw.dot(s.across);
    let h, x, t, spill = 0;
    if (kind === 'elbow') {
      h = clamp(aH, L.elbowFlex[0] * DEG, L.elbowFlex[1] * DEG);
      x = clamp(aX, -L.elbowOff * DEG, L.elbowOff * DEG);
      t = clampTwist(node, twist, L.forearmTwist * DEG);
    } else {
      x = clamp(aX, -L.wristFlex * DEG, L.wristFlex * DEG);
      h = clamp(aH, -L.wristDeviate * DEG, L.wristDeviate * DEG);
      t = clamp(twist, -L.wristTwist * DEG, L.wristTwist * DEG);
      spill = twist - t;
    }
    if (Math.abs(h - aH) + Math.abs(x - aX) + Math.abs(t - twist) < 1e-4) return 0;
    const lb = (s.out > 0 ? 'left' : 'right') + (kind === 'elbow' ? 'Elbow' : 'Wrist');
    note(lb + '.hinge', aH - h); note(lb + '.across', aX - x); note(lb + '.t', twist - t);
    counts[kind === 'elbow' ? (Math.abs(t - twist) > 1e-4 && Math.abs(h - aH) + Math.abs(x - aX) < 1e-4 ? 'forearm' : 'elbow') : 'wrist']++;
    sw.copy(s.hinge).multiplyScalar(h).addScaledVector(s.across, x);
    compose(tmp, sw, s.fore, t);
    q.copy(tmp);
    return spill;
  }

  // An elbow bent out of its plane is nearly always the upper arm twisted wrong about its own axis. Turning the upper
  // arm about its axis and the forearm back by the same amount keeps the elbow, wrist and hand exactly where they were
  // and puts the bend back in the hinge's plane. Faded in as the elbow bends (a straight arm has no plane), and no
  // further than a shoulder rotates.
  const dd = new V(), dp = new V(), fp = new V(), cr = new V();
  function swivel(upB, lo, s) {
    dd.copy(s.fore).applyQuaternion(lo.quaternion);
    const bend = Math.acos(clamp(dd.dot(s.fore), -1, 1));
    const k = clamp((bend - SWIVEL_FROM) / (SWIVEL_FULL - SWIVEL_FROM), 0, 1);
    if (k <= 0) return;
    dp.copy(dd).addScaledVector(s.upper, -dd.dot(s.upper));
    fp.copy(s.across).addScaledVector(s.upper, -s.across.dot(s.upper));
    if (dp.lengthSq() < 1e-8 || fp.lengthSq() < 1e-8) return;
    dp.normalize(); fp.normalize();
    let phi = Math.atan2(cr.crossVectors(dp, fp).dot(s.upper), clamp(dp.dot(fp), -1, 1));
    phi = clamp(phi * k * k * (3 - 2 * k), -SWIVEL_MAX, SWIVEL_MAX);
    if (Math.abs(phi) < 1e-4) return;
    note((s.out > 0 ? 'left' : 'right') + 'Swivel', phi);
    upB.quaternion.multiply(tmp.setFromAxisAngle(s.upper, -phi));
    lo.quaternion.premultiply(tmp.setFromAxisAngle(s.upper, phi));
    counts.swivel++;
  }

  // The upper arm in its socket: not swung far behind her side (the arm's direction in her shoulder's frame), and not
  // turned about itself further than a shoulder turns.
  const ad = new V(), ad2 = new V(), rq = new Q();
  function limitUpperArm(node, s) {
    const q = node.quaternion;
    ad.copy(s.upper).applyQuaternion(q);
    const behind = -ad.dot(fwd), maxBehind = Math.sin(L.upperArmBehind * DEG);
    if (behind > maxBehind) {
      // keep the arm's height and side, bring it forward until it's only that far behind
      ad2.copy(ad).addScaledVector(fwd, -ad.dot(fwd));
      const r = ad2.length();
      if (r > 1e-6) {
        ad2.multiplyScalar(Math.sqrt(1 - maxBehind * maxBehind) / r).addScaledVector(fwd, -maxBehind);
        note((s.out > 0 ? 'left' : 'right') + 'UpperArm.behind', Math.asin(clamp(behind, -1, 1)) - L.upperArmBehind * DEG);
        q.premultiply(rq.setFromUnitVectors(ad, ad2.normalize()));
        counts.shoulder++;
      }
    }
    const twist = decompose(q, s.upper, sw);
    const t2 = clampTwist(node, twist, L.upperArmTwist * DEG, (s.out > 0 ? 1 : -1) * (L.upperArmTwistCentre || 0) * DEG);
    if (Math.abs(t2 - twist) > 1e-4) { note((s.out > 0 ? 'left' : 'right') + 'UpperArm.t', twist - t2); q.multiply(tmp.setFromAxisAngle(s.upper, t2 - twist)); counts.shoulder++; }
  }
  // The collarbone lifts and draws back only so far; past that (arms overhead in a stretch, a clip that put the raise
  // in the shoulder bone) the rest goes to the upper arm, which ends up pointing exactly where it did.
  const qc = new Q();
  function limitCollarbone(node, side, upperB) {
    const q = node.quaternion;
    const ang = 2 * Math.acos(clamp(Math.abs(q.w), 0, 1));
    const max = L.shoulder * DEG;
    if (ang <= max) return;
    note(side + 'Shoulder', ang - max);
    qc.copy(q);
    q.slerp(tmp.identity(), 1 - max / ang);
    // keep shoulder * upperArm: upper' = shoulder'^-1 * shoulder * upper
    if (upperB) upperB.quaternion.premultiply(qc).premultiply(tmp.copy(q).invert());
    counts.shoulder++;
  }

  function limitTorso(name, node) {
    const r = L[name];
    // pitch about her left (+ bends forward), roll about her front, twist about up
    limitSwingTwist(node, up, left, r.pitch, fwd, sym(r.roll), sym(r.twist), 'torso', name);
  }

  function limitLeg(side, s) {
    const thighB = getBone(`${side}UpperLeg`), shinB = getBone(`${side}LowerLeg`), footB = getBone(`${side}Foot`);
    // a leg swinging forward turns about her right (-left); out to the side about her front, signed per side
    if (thighB) limitSwingTwist(thighB, s.thigh, left, [-L.thighFlex[1], -L.thighFlex[0]], fwd,
      s.out > 0 ? L.thighOut : [-L.thighOut[1], -L.thighOut[0]], sym(L.thighTwist), 'leg', `${side}UpperLeg`);
    // the knee bends the shin back: about her left
    if (shinB) limitSwingTwist(shinB, s.shin, left, L.knee, fwd, sym(L.kneeOff), sym(L.kneeTwist), 'leg', `${side}LowerLeg`);
    if (footB) {
      const q = footB.quaternion;
      const twist = decompose(q, s.foot, sw);
      const ang = sw.length(), max = L.foot * DEG;
      const t2 = clamp(twist, -L.footTwist * DEG, L.footTwist * DEG);
      if (ang > max || Math.abs(t2 - twist) > 1e-4) {
        note(`${side}Foot.swing`, Math.max(0, ang - max)); note(`${side}Foot.t`, twist - t2);
        if (ang > max) sw.multiplyScalar(max / ang);
        compose(tmp, sw, s.foot, t2);
        q.copy(tmp);
        counts.leg++;
      }
    }
  }

  // skip: { left, right, torso } -- what another solver owns this frame (torso: the spine, head and legs). legs: false to leave the legs alone (lying
  // down, where the clip's legs are what the bed fitting was measured on). owner: true says another apply() is already
  // handling those same bones this frame (the arms after arm collision): the undo bracket then only covers what this
  // apply() changed, and nothing is smoothed twice.
  function apply(dt, { skip = null, smooth = true, legs = true, owner = false } = {}) {
    undo.clear();
    for (const name of bones) {
      const n = getBone(name);
      if (n) undo.set(name, { node: n, before: n.quaternion.clone(), after: null });
    }
    const owned = (name) => (TORSO.includes(name) ? !!(skip?.torso || owner)
      : name.startsWith('left') ? !!(skip?.left || owner) : name.startsWith('right') ? !!(skip?.right || owner) : false);
    if (!skip?.torso) for (const name of TORSO) { const n = getBone(name); if (n && L[name]) limitTorso(name, n); }
    for (const [side, s] of Object.entries(sides)) {
      if (legs && !skip?.torso) limitLeg(side, s);   // the body controller solves the hips and legs with the torso
      if (skip?.[side]) continue;
      const sh = getBone(`${side}Shoulder`), upperB = getBone(`${side}UpperArm`), lower = getBone(`${side}LowerArm`), hand = getBone(`${side}Hand`);
      if (sh) limitCollarbone(sh, side, upperB);
      if (upperB && lower) swivel(upperB, lower, s);
      if (upperB) limitUpperArm(upperB, s);
      if (hand) {
        const spill = limitArmJoint(hand, s, 'wrist');
        if (lower && Math.abs(spill) > 1e-4) lower.quaternion.multiply(tmp.setFromAxisAngle(s.fore, spill));
      }
      if (lower) limitArmJoint(lower, s, 'elbow');
    }
    // smoothing: from where each bone was left last frame, a short lag and a top speed (not the legs)
    const fdt = Math.min(0.1, Math.max(1 / 240, dt || 1 / 60));
    const maxStep = L.speed * DEG * fdt;
    for (const name of bones) {
      const u = undo.get(name);
      if (!u) continue;
      const q = u.node.quaternion, prev = last.get(name);
      const group = GROUP[name];
      if (smooth && prev && group && !(LEGS.includes(name)) && !owned(name)) {
        const lag = L.lag[group];
        if (lag > 0 && prev.angleTo(q) > 1e-4) {
          q.copy(tmp.copy(prev).slerp(q, 1 - Math.exp(-fdt / lag)));
          counts.smooth++;
        }
        const ang = prev.angleTo(q);
        if (ang > maxStep) { q.copy(tmp.copy(prev).slerp(q, maxStep / ang)); counts.speed++; clamped[name] = ang / DEG; }
      }
      last.set(name, q.clone());
      u.after = q.clone();
    }
  }

  // Put back what apply() changed last frame, wherever nothing else has rewritten it since.
  function undoFrame() {
    for (const u of undo.values()) {
      if (u.after && u.node.quaternion.equals(u.after)) u.node.quaternion.copy(u.before);
    }
    undo.clear();
  }

  return {
    apply, undo: undoFrame,
    reset() { last.clear(); undo.clear(); },   // after a teleport or a model swap: no smoothing from a stale pose
    counts, sides, clamped, over,
  };
}
