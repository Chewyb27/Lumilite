// Body collision for a humanoid avatar's arms: forearms and hands rest on the body's surface instead of
// passing through it.
//
// It is a pass over the FINAL pose, after every layer that poses bones (clips, generated motion, the motion
// layer, breathing, room holds), so it does not care where the pose came from. Each frame it:
//   1. builds the body's shapes from where the bones are now: the torso as a chain of elliptical segments
//      (pelvis -> spine -> chest -> neck, wider than deep), the head, both thighs and the other upper arm
//      as round segments;
//   2. tests a few points down each forearm and hand against them;
//   3. where one is inside, moves the wrist (or, for the elbow end, the elbow) out to the surface and
//      re-solves the arm with two-bone IK, so the hand lies on her instead of in her;
//   4. eases the correction in and out, so it never pops.
// An arm that touches nothing is not written to at all.
//
// Sizes come from the avatar itself (measureBody reads its skinned meshes), not from fixed numbers, so the
// same code fits Lumi, Aria, Ciel or anyone's VRM. estimateBody is the fallback when there are no meshes to
// read (tests, or a model whose skinning can't be read): Lumi's measured table scaled by leg length.
//
// No dependency on three-vrm: it takes THREE and a getBone(name) that returns the normalized bone nodes.
// The same file is used by Lumi-Nite.

// Half width and half depth, metres, at each torso joint, measured from LumiMain (leg 0.844 m).
const REF_LEG_M = 0.844;
const REF = {
  levels: { hips: [0.134, 0.09], spine: [0.119, 0.09], chest: [0.095, 0.075], upperChest: [0.105, 0.1], neck: [0.055, 0.06], head: [0.1, 0.11] },
  thigh: [0.078, 0.055],     // radius at the hip joint and at the knee
  upperArm: 0.036, forearm: 0.03, hand: 0.032,
  pelvisDrop: 0.09,          // the pelvis reaches this far below the hips joint
  headUp: 0.12,              // the skull's centre line reaches this far above the head joint
};
const TORSO = ['hips', 'spine', 'chest', 'upperChest', 'neck'];
// A measurement stays within this of the estimate. The torso only ever reads wider, not thinner: on LumiMain the
// per-bone reading came out up to 30% narrower than her hand-measured table (the widest vertices at the waist are
// shared between two bones and counted for neither), and a torso read too thin lets hands sink into her.
const MEASURE_CLAMP = { torso: [0.9, 1.45], limb: [0.6, 1.6] };
const SKIN = 0.004;          // hands rest this far off the surface, so cloth doesn't flicker through
const ATTACK_S = 0.045, RELEASE_S = 0.16;
const ITERATIONS = 6;

const legLength = (rest) => (rest.leftUpperLeg && rest.leftFoot ? rest.leftUpperLeg.y - rest.leftFoot.y
  : rest.hips ? rest.hips.y * 0.9 : REF_LEG_M);

// Sizes for an avatar from its rest pose alone ({ boneName: Vector3 } in avatar space).
export function estimateBody(rest) {
  const k = Math.max(0.3, legLength(rest) / REF_LEG_M);
  const levels = {};
  for (const [bone, [w, d]] of Object.entries(REF.levels)) levels[bone] = [w * k, d * k];
  return { levels, thigh: REF.thigh.map((r) => r * k), upperArm: REF.upperArm * k, forearm: REF.forearm * k, hand: REF.hand * k,
    pelvisDrop: REF.pelvisDrop * k, headUp: REF.headUp * k, source: 'estimate' };
}

// Sizes read from the avatar's own skinned meshes: for each body bone, how far the vertices it mainly
// drives sit from it in the bind pose. Clamped around the estimate, so a cape or a huge skirt weighted to
// the hips can't turn her into a barrel. Runs once per avatar (a few ms).
export function measureBody(THREE, vrm) {
  const rest = {};
  const names = [...TORSO, 'head', 'leftUpperLeg', 'rightUpperLeg', 'leftLowerLeg', 'rightLowerLeg', 'leftFoot',
    'leftUpperArm', 'rightUpperArm', 'leftLowerArm', 'rightLowerArm', 'leftHand', 'rightHand'];
  const rawToName = new Map();
  for (const n of names) {
    const raw = vrm.humanoid?.getRawBoneNode?.(n);
    if (raw) rawToName.set(raw, n);
  }
  const samples = {};   // name -> { x: [], z: [], r: [] }
  const bindPos = {};   // name -> bone position in bind space
  const v = new THREE.Vector3(), m = new THREE.Matrix4();
  const meshes = [];
  vrm.scene?.traverse?.((o) => { if (o.isSkinnedMesh && o.skeleton && o.geometry?.attributes?.skinIndex) meshes.push(o); });
  for (const mesh of meshes) {
    const { position, skinIndex, skinWeight } = mesh.geometry.attributes;
    const bones = mesh.skeleton.bones, inv = mesh.skeleton.boneInverses;
    const nameOf = bones.map((b) => rawToName.get(b));
    const posOf = bones.map((b, j) => (nameOf[j] ? new THREE.Vector3().setFromMatrixPosition(m.copy(inv[j]).invert()) : null));
    nameOf.forEach((n, j) => { if (n && !bindPos[n]) bindPos[n] = posOf[j]; });
    const step = Math.max(1, Math.floor(position.count / 20000));
    for (let i = 0; i < position.count; i += step) {
      let best = 0, bw = -1;
      for (let c = 0; c < 4; c++) {
        const w = skinWeight.getComponent(i, c);
        if (w > bw) { bw = w; best = skinIndex.getComponent(i, c); }
      }
      const n = nameOf[best];
      if (!n || bw < 0.5) continue;
      v.fromBufferAttribute(position, i).applyMatrix4(mesh.bindMatrix).sub(posOf[best]);
      const s = samples[n] ??= { p: [] };
      s.p.push(v.x, v.y, v.z);
    }
  }
  for (const n of names) if (bindPos[n]) rest[n] = bindPos[n];
  const vrmRest = vrm.humanoid?.normalizedRestPose;
  const est = estimateBody(Object.keys(rest).length >= 4 ? rest : restFromNormalized(THREE, vrm) || {});
  if (!meshes.length || !Object.keys(samples).length) return est;
  const pct = (arr, q) => { if (!arr.length) return null; const a = Float64Array.from(arr).sort(); return a[Math.min(a.length - 1, Math.floor(a.length * q))]; };
  const clamp = (x, ref, [lo, hi]) => (x == null || !Number.isFinite(x) ? ref : Math.min(ref * hi, Math.max(ref * lo, x)));
  const body = { ...est, levels: { ...est.levels }, source: 'mesh' };
  for (const bone of TORSO) {
    const s = samples[bone];
    if (!s || s.p.length < 90) continue;
    const xs = [], zs = [];
    for (let i = 0; i < s.p.length; i += 3) { xs.push(Math.abs(s.p[i])); zs.push(Math.abs(s.p[i + 2])); }
    body.levels[bone] = [clamp(pct(xs, 0.9), est.levels[bone][0], MEASURE_CLAMP.torso), clamp(pct(zs, 0.9), est.levels[bone][1], MEASURE_CLAMP.torso)];
  }
  // Limbs: distance from the bone's own line (bone -> its child), which works in a T-pose or an A-pose alike.
  const limbRadius = (bone, child, q) => {
    const s = samples[bone];
    if (!s || s.p.length < 90 || !bindPos[bone] || !bindPos[child]) return null;
    const axis = bindPos[child].clone().sub(bindPos[bone]);
    const len = axis.length();
    if (len < 1e-4) return null;
    axis.divideScalar(len);
    const near = [], far = [];
    for (let i = 0; i < s.p.length; i += 3) {
      v.set(s.p[i], s.p[i + 1], s.p[i + 2]);
      const t = v.dot(axis);
      if (t < 0 || t > len) continue;
      (t < len / 2 ? near : far).push(v.addScaledVector(axis, -t).length());
    }
    return [pct(near, q), pct(far, q)];
  };
  const both = (a, b, i) => { const xs = [a?.[i], b?.[i]].filter((x) => x != null); return xs.length ? xs.reduce((p, c) => p + c, 0) / xs.length : null; };
  const tl = limbRadius('leftUpperLeg', 'leftLowerLeg', 0.8), tr = limbRadius('rightUpperLeg', 'rightLowerLeg', 0.8);
  body.thigh = [clamp(both(tl, tr, 0), est.thigh[0], MEASURE_CLAMP.limb), clamp(both(tl, tr, 1), est.thigh[1], MEASURE_CLAMP.limb)];
  const ul = limbRadius('leftUpperArm', 'leftLowerArm', 0.75), ur = limbRadius('rightUpperArm', 'rightLowerArm', 0.75);
  body.upperArm = clamp(both(ul, ur, 1), est.upperArm, MEASURE_CLAMP.limb);
  const fl = limbRadius('leftLowerArm', 'leftHand', 0.75), fr = limbRadius('rightLowerArm', 'rightHand', 0.75);
  body.forearm = clamp(both(fl, fr, 1), est.forearm, MEASURE_CLAMP.limb);
  void vrmRest;
  return body;
}

function restFromNormalized(THREE, vrm) {
  const out = {};
  for (const n of ['hips', 'leftUpperLeg', 'leftFoot']) {
    const node = vrm.humanoid?.getNormalizedBoneNode?.(n);
    if (!node) return null;
    out[n] = node.getWorldPosition(new THREE.Vector3());
  }
  return out;
}

export function createBodyCollision({ THREE, getBone, body }) {
  const V = () => new THREE.Vector3(), Q = () => new THREE.Quaternion();
  const sides = ['left', 'right'];
  const state = { left: { offW: V(), offE: V(), active: false }, right: { offW: V(), offE: V(), active: false } };
  // scratch
  const t0 = V(), t1 = V(), t2 = V(), t3 = V(), ax = V(), lx = V(), lz = V(), push = V(), bestPush = V();
  const q0 = Q(), q1 = Q(), q2 = Q(), hipsQ = Q(), hipsQi = Q();
  const P = {};   // bone -> world position this frame
  const pos = (name) => {
    const node = getBone(name);
    if (!node) return null;
    return (P[name] ??= V()).setFromMatrixPosition(node.matrixWorld);
  };
  const shapes = [];   // { a, b, wa, da, wb, db, q (frame for the ellipse, or null = round), owner }
  let shapeCount = 0;
  const shape = (a, b, wa, da, wb, db, q, owner) => {
    const s = shapes[shapeCount] ??= { a: V(), b: V(), q: Q(), round: true };
    s.a.copy(a); s.b.copy(b); s.wa = wa; s.da = da; s.wb = wb; s.db = db; s.owner = owner;
    s.round = !q;
    if (q) s.q.copy(q);
    shapeCount++;
  };

  let scale = 1;
  function build() {
    shapeCount = 0;
    for (const k of Object.keys(P)) delete P[k];
    const hips = getBone('hips');
    if (!hips) return false;
    hips.parent?.updateWorldMatrix(true, false);
    hips.updateMatrixWorld(true);
    hips.getWorldQuaternion(hipsQ);
    hipsQi.copy(hipsQ).invert();
    hips.getWorldScale(t0);
    scale = t0.y || 1;
    const L = body.levels, k = scale;
    const present = TORSO.filter((b) => getBone(b));
    // the pelvis, below the hips joint
    const hp = pos('hips');
    t1.set(0, -body.pelvisDrop * k, 0).applyQuaternion(hipsQ).add(hp);
    shape(t1, hp, L.hips[0] * k * 0.92, L.hips[1] * k, L.hips[0] * k, L.hips[1] * k, hipsQ, 'torso');
    for (let i = 0; i < present.length - 1; i++) {
      const a = present[i], b = present[i + 1];
      getBone(a).getWorldQuaternion(q0);
      shape(pos(a), pos(b), L[a][0] * k, L[a][1] * k, L[b][0] * k, L[b][1] * k, q0, 'torso');
    }
    const head = getBone('head');
    if (head) {
      head.getWorldQuaternion(q0);
      t1.set(0, body.headUp * k, 0).applyQuaternion(q0).add(pos('head'));
      const top = present[present.length - 1];
      if (top) shape(pos(top), pos('head'), L[top][0] * k, L[top][1] * k, L.neck[0] * k, L.neck[1] * k, q0, 'torso');
      shape(pos('head'), t1, L.head[0] * k, L.head[1] * k, L.head[0] * k, L.head[1] * k, q0, 'head');
    }
    for (const side of sides) {
      const a = pos(`${side}UpperLeg`), b = pos(`${side}LowerLeg`);
      if (a && b) shape(a, b, body.thigh[0] * k, 0, body.thigh[1] * k, 0, null, 'thigh');
      const s = pos(`${side}UpperArm`), e = pos(`${side}LowerArm`);
      if (s && e) shape(s, e, body.upperArm * k, 0, body.upperArm * k, 0, null, `${side}Arm`);
    }
    return true;
  }

  // How far `p` (a ball of radius `r`) is inside shape `s`: 0 when clear. Writes the way out into `out`.
  function depthIn(s, p, r, out) {
    ax.copy(s.b).sub(s.a);
    const len2 = ax.lengthSq();
    const t = len2 > 1e-10 ? t0.copy(p).sub(s.a).dot(ax) / len2 : 0;
    const u = Math.max(0, Math.min(1, t));
    t1.copy(s.a).addScaledVector(ax, u);          // nearest point on the centre line
    t2.copy(p).sub(t1);                           // from it to the point
    if (s.round) {
      const rad = s.wa + (s.wb - s.wa) * u + r;
      const d = t2.length();
      if (d >= rad) return 0;
      if (d < 1e-5) { out.set(0, 0, 1).applyQuaternion(hipsQ).multiplyScalar(rad); return rad; }
      out.copy(t2).multiplyScalar(rad / d - 1);
      return rad - d;
    }
    const w = s.wa + (s.wb - s.wa) * u + r, d = s.da + (s.db - s.da) * u + r, h = Math.min(w, d);
    const axLen = Math.sqrt(len2) || 1;
    ax.divideScalar(axLen);
    lx.set(1, 0, 0).applyQuaternion(s.q);
    lx.addScaledVector(ax, -lx.dot(ax)).normalize();   // sideways, square to the centre line
    lz.crossVectors(lx, ax);                           // front-back
    const x = t2.dot(lx), z = t2.dot(lz), y = t2.dot(ax);
    const n = Math.sqrt((x / w) ** 2 + (z / d) ** 2 + (y / h) ** 2);
    if (n >= 1) return 0;
    if (n < 0.04) {                                    // on the centre line: out through the front
      out.set(0, 0, 1).applyQuaternion(s.q).multiplyScalar(d);
      return d;
    }
    const f = 1 / n - 1;                               // straight out from the centre line to the surface
    out.set(0, 0, 0).addScaledVector(lx, x * f).addScaledVector(lz, z * f).addScaledVector(ax, y * f);
    return out.length();
  }

  // The arm's test points for an elbow E and wrist W (hand offset `handOff` from the wrist): index, point, radius.
  const samplePts = [V(), V(), V(), V(), V()];
  const sampleR = [0, 0, 0, 0, 0];
  function samples(E, W, handOff) {
    const fr = body.forearm * scale + SKIN, hr = body.hand * scale + SKIN;
    samplePts[0].copy(E); sampleR[0] = fr;
    samplePts[1].copy(E).lerp(W, 1 / 3); sampleR[1] = fr;
    samplePts[2].copy(E).lerp(W, 2 / 3); sampleR[2] = fr;
    samplePts[3].copy(W); sampleR[3] = fr;
    samplePts[4].copy(W).add(handOff); sampleR[4] = hr;
  }
  // Deepest penetration of the arm; fills bestPush and returns { depth, index }.
  function deepest(side, E, W, handOff, from = 0) {
    samples(E, W, handOff);
    let depth = 0, index = -1;
    const own = `${side}Arm`;
    for (let i = from; i < 5; i++) {
      for (let j = 0; j < shapeCount; j++) {
        const s = shapes[j];
        if (s.owner === own) continue;
        // her own elbow always sits against her side a little, and the shoulder end of the other arm is the chest's business
        if (i === 0 && s.owner !== 'torso' && s.owner !== 'thigh') continue;
        const d = depthIn(s, samplePts[i], sampleR[i], push);
        if (d > depth) { depth = d; index = i; bestPush.copy(push); }
      }
    }
    return { depth, index };
  }

  // Two-bone reach: elbow for shoulder S, wrist goal G, bending toward `hint`. Clamps G to what the arm can reach.
  function solve(S, G, hint, l1, l2, outE, outW) {
    t0.copy(G).sub(S);
    const dist = t0.length();
    const reach = Math.max(Math.abs(l1 - l2) + 1e-4, Math.min(dist, (l1 + l2) * 0.999));
    if (dist < 1e-6) t0.set(0, -1, 0); else t0.divideScalar(dist);
    const cosA = Math.max(-1, Math.min(1, (l1 * l1 + reach * reach - l2 * l2) / (2 * l1 * reach)));
    t1.copy(hint).sub(S);
    t1.addScaledVector(t0, -t1.dot(t0));
    if (t1.lengthSq() < 1e-8) { t1.set(0, 0, -1).applyQuaternion(hipsQ); t1.addScaledVector(t0, -t1.dot(t0)); }
    t1.normalize();
    outE.copy(S).addScaledVector(t0, l1 * cosA).addScaledVector(t1, l1 * Math.sqrt(Math.max(0, 1 - cosA * cosA)));
    outW.copy(S).addScaledVector(t0, reach);
  }

  const S = V(), E0 = V(), W0 = V(), E = V(), W = V(), hint = V(), handOff = V(), tgtW = V(), tgtE = V(), fE = V(), fW = V();
  const upW = Q(), loW = Q(), parW = Q(), dU = Q(), dL = Q();

  function resolveArm(side, dt, measureOnly) {
    const st = state[side];
    const upper = getBone(`${side}UpperArm`), lower = getBone(`${side}LowerArm`), hand = getBone(`${side}Hand`);
    if (!upper || !lower || !hand) return 0;
    S.copy(pos(`${side}UpperArm`)); E0.copy(pos(`${side}LowerArm`)); W0.copy(pos(`${side}Hand`));
    const l1 = S.distanceTo(E0), l2 = E0.distanceTo(W0);
    if (l1 < 1e-5 || l2 < 1e-5) return 0;
    const tip = getBone(`${side}MiddleProximal`);
    if (tip) handOff.setFromMatrixPosition(tip.matrixWorld).sub(W0).multiplyScalar(0.75);
    else handOff.copy(W0).sub(E0).normalize().multiplyScalar(0.07 * scale);
    const first = deepest(side, E0, W0, handOff);
    if (measureOnly) return first.depth;

    // Where the arm should be: push the deepest point out, re-solve, repeat a few times.
    E.copy(E0); W.copy(W0); hint.copy(E0);
    let hit = first;
    for (let it = 0; it < ITERATIONS && hit.depth > 1e-4; it++) {
      // How bent the arm is: a bent arm clears its elbow end by swinging the elbow round, which leaves the
      // hand where it was; a straight one has no elbow to swing, so the whole arm moves from the shoulder.
      const straight = Math.min(1, Math.max(0, (S.distanceTo(W) / (l1 + l2) - 0.9) / 0.09));
      if (hit.index <= 1) {
        hint.addScaledVector(bestPush, 1.6);
        W.addScaledVector(bestPush, straight * (hit.index === 0 ? 2 : 1.5));
      } else if (hit.index === 2) { W.addScaledVector(bestPush, 0.75 + 0.4 * straight); hint.addScaledVector(bestPush, 0.75); }
      else W.add(bestPush);                                               // wrist or hand: move the hand out
      solve(S, W, hint, l1, l2, E, W);
      hit = deepest(side, E, W, handOff);
    }
    // Ease the correction (kept in the hips' frame, so it rides along when she turns).
    tgtW.copy(W).sub(W0).applyQuaternion(hipsQi);
    tgtE.copy(E).sub(E0).applyQuaternion(hipsQi);
    const growing = tgtW.lengthSq() + tgtE.lengthSq() >= st.offW.lengthSq() + st.offE.lengthSq();
    const k = dt > 0 && Number.isFinite(dt) ? 1 - Math.exp(-dt / (growing ? ATTACK_S : RELEASE_S)) : 1;
    st.offW.lerp(tgtW, k);
    st.offE.lerp(tgtE, k);
    if (st.offW.lengthSq() < 1e-9 && st.offE.lengthSq() < 1e-9) { st.offW.set(0, 0, 0); st.offE.set(0, 0, 0); st.active = false; return first.depth; }
    st.active = true;
    fW.copy(st.offW).applyQuaternion(hipsQ).add(W0);
    hint.copy(st.offE).applyQuaternion(hipsQ).add(E0);
    solve(S, fW, hint, l1, l2, fE, fW);

    // Write it: swing the upper arm so the elbow lands, then the forearm so the wrist lands. Twist is kept.
    st.upper = upper; st.lower = lower;
    (st.preU ??= Q()).copy(upper.quaternion);
    (st.preL ??= Q()).copy(lower.quaternion);
    upper.getWorldQuaternion(upW);
    lower.getWorldQuaternion(loW);
    (upper.parent ? upper.parent.getWorldQuaternion(parW) : parW.identity());
    dU.setFromUnitVectors(t0.copy(E0).sub(S).normalize(), t1.copy(fE).sub(S).normalize());
    q0.copy(dU).multiply(upW);                                   // the upper arm's new world rotation
    upper.quaternion.copy(q1.copy(parW).invert()).multiply(q0);
    t2.copy(W0).sub(E0).normalize().applyQuaternion(dU);         // where the forearm points after that
    dL.setFromUnitVectors(t2, t3.copy(fW).sub(fE).normalize());
    q2.copy(dL).multiply(dU).multiply(loW);                      // the forearm's new world rotation
    lower.quaternion.copy(q1.copy(q0).invert()).multiply(q2);
    (st.leftU ??= Q()).copy(upper.quaternion);
    (st.leftL ??= Q()).copy(lower.quaternion);
    st.wrote = true;
    return first.depth;
  }

  // Take last frame's correction back off, if the bones are still as it left them. Layers that add to a
  // bone and undo themselves next frame (the motion layer, the inertial blend) expect to find what they
  // wrote; call this where they undo, after any layer that ran later than resolve() has undone itself.
  function undo() {
    for (const side of sides) {
      const st = state[side];
      if (!st.wrote) continue;
      st.wrote = false;
      if (st.upper.quaternion.angleTo(st.leftU) < 1e-3 && st.lower.quaternion.angleTo(st.leftL) < 1e-3) {
        st.upper.quaternion.copy(st.preU);
        st.lower.quaternion.copy(st.preL);
      }
    }
  }

  return {
    body,
    undo,
    // Correct both arms for this frame. skip: { left, right } leaves an arm alone (a layer is placing that
    // hand on purpose). dt in seconds eases the correction; omit it to apply it in full at once.
    // Returns how deep each arm was before correcting, metres.
    resolve({ dt, skip } = {}) {
      const out = { left: 0, right: 0 };
      if (!build()) return out;
      for (const side of sides) {
        if (skip?.[side]) { state[side].offW.set(0, 0, 0); state[side].offE.set(0, 0, 0); state[side].active = false; continue; }
        out[side] = resolveArm(side, dt, false);
      }
      return out;
    },
    // How deep each arm is in the body right now, metres, without changing anything.
    measure() {
      const out = { left: 0, right: 0 };
      if (!build()) return out;
      for (const side of sides) out[side] = resolveArm(side, 0, true);
      return out;
    },
    reset() { for (const side of sides) { state[side].offW.set(0, 0, 0); state[side].offE.set(0, 0, 0); state[side].active = false; } },
    get active() { return { left: state.left.active, right: state.right.active }; },
    // For a debug overlay: the shapes as they were last built.
    shapes() { return shapes.slice(0, shapeCount).map((s) => ({ a: s.a.clone(), b: s.b.clone(), wa: s.wa, da: s.da, wb: s.wb, db: s.db, round: s.round, owner: s.owner })); },
  };
}
