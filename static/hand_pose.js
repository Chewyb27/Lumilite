// Hands that look like hands: most of her clips (mocap and generated) carry no finger motion, so left alone her
// fingers sat dead straight. This poses every finger joint each frame from three shapes:
//
//   open      gesturing: fingers long and a little spread
//   relaxed   a hand at rest: each finger curled a bit more than the one before it (index least, little most), the
//             middle joint bent most, the thumb resting toward the palm
//   fist      the configured fist (RIGHT_FIST_BONES in app.js, tunable live)
//
// A curl of 0 is the open hand, 0.3 the relaxed one and 1 the fist, in between blended. With nothing configured for
// the pose the hand finds its own: relaxed while it's still, opening as the hand moves (a gesture opens the fingers;
// they settle again a moment after), each finger drifting on its own and now and then a small ripple of movement
// through them, so the two hands never match and never sit perfectly still. A configured curl (fist_override_poses)
// is where that hand rests in that pose instead of the relaxed shape, with the same life on top; a fist (the
// microphone hand while singing) is simply held.
//
//   const hands = createHands({ THREE, getBone, fist: () => ({ right: RIGHT_FIST_BONES, left: LEFT_FIST_BONES }) })
//   each frame, after the clip and before the layers that hold things: hands.update(dt, { left, right, talking })
//     left / right: a configured curl 0..1, or undefined to let that hand find its own,
//     or a hand shape (2026-12-25): { shape: 'hip' } (HAND_SHAPES below), { fingers: { index: 0.2, ... thumb }, spread },
//     either with touch: (fingertip in the world) => metres off what the hand rests on. With touch the fingers close
//     round it one by one until each tip meets it, within what the shape allows.

const FINGERS = ['Index', 'Middle', 'Ring', 'Little'];
const JOINTS = ['Proximal', 'Intermediate', 'Distal'];
// degrees, right-hand signs ([x, y, z]; z curls a finger toward the palm, y on the knuckle spreads it, + toward the
// thumb). The left hand mirrors y and z.
const SHAPES = {
  open: {
    Index: [[0, 4, 4], [0, 0, 6], [0, 0, 3]], Middle: [[0, 0, 5], [0, 0, 8], [0, 0, 4]],
    Ring: [[0, -4, 6], [0, 0, 9], [0, 0, 4]], Little: [[0, -9, 8], [0, 0, 10], [0, 0, 5]],
    ThumbProximal: [0, -6, 0], ThumbDistal: [0, -6, 0],
  },
  relaxed: {
    Index: [[0, 2, 14], [0, 0, 26], [0, 0, 12]], Middle: [[0, 0, 18], [0, 0, 32], [0, 0, 14]],
    Ring: [[0, -2, 23], [0, 0, 37], [0, 0, 16]], Little: [[0, -5, 28], [0, 0, 42], [0, 0, 18]],
    ThumbProximal: [0, -16, 0], ThumbDistal: [0, -18, 0],
  },
};
const RELAXED_CURL = 0.3;
// Hand shapes: each finger's curl (0 long, 0.3 relaxed, 1 fist), how far the fingers spread (-1 closed .. 1 wide), and
// for a hand resting on something, how much each finger may close or open from there to meet it (wrap).
// A resting hand used to get one curl of 0.08 for every place, which is a flat, straight-fingered hand: on her hips it
// looked like a paddle (the user, 2026-12-25).
const F = (thumb, index, middle, ring, little, spread = 0, wrap = 0) => ({ Thumb: thumb, Index: index, Middle: middle, Ring: ring, Little: little, spread, wrap });
export const HAND_SHAPES = {
  open: F(0.05, 0.02, 0.04, 0.06, 0.08, 0.3),
  spread: F(0, 0, 0, 0, 0.02, 1),
  flat: F(0.2, 0.04, 0.03, 0.04, 0.06, -0.6),
  relaxed: F(0.3, 0.26, 0.31, 0.36, 0.4),
  soft: F(0.24, 0.16, 0.22, 0.27, 0.32, 0.1),            // a gentle, half-open hand: offering, explaining
  cupped: F(0.4, 0.34, 0.36, 0.38, 0.42, -0.5),
  fist: F(1, 1, 1, 1, 1),
  loose_fist: F(0.7, 0.62, 0.68, 0.73, 0.78),
  point: F(0.75, 0, 0.8, 0.88, 0.92),
  peace: F(0.85, 0, 0.02, 0.9, 0.95, 0.9),
  thumbs_up: F(0, 1, 1, 1, 1),
  pinch: F(0.55, 0.5, 0.36, 0.3, 0.26),                  // thumb and index together, the rest loose
  // resting on something
  rest: F(0.2, 0.12, 0.15, 0.19, 0.24, 0.15, 0.16),      // on a table, the wall, her chest, her thigh
  hip: F(0.12, 0.24, 0.31, 0.38, 0.45, 0.1, 0.18),       // round the side of her waist, the little finger closing most
  hold: F(0.4, 0.36, 0.4, 0.44, 0.48, 0, 0.25),          // round an arm, a wrist, a shoulder
  chin: F(0.45, 0.5, 0.66, 0.74, 0.8, 0, 0),             // loosely closed under her chin, the index longest
  cheek: F(0.3, 0.2, 0.27, 0.34, 0.41, -0.1, 0.12),
  hair: F(0.25, 0.14, 0.2, 0.3, 0.4, 0.35),
};
const SPREAD_DEG = { Index: 9, Middle: 2, Ring: -6, Little: -13 };
const SHAPE_LAG_S = 0.16;         // how fast a hand takes a new shape
const TOUCH_GAP = 0.006;          // a fingertip this close is touching (its own flesh is about that deep)
const TOUCH_RATE = 1.4;           // curl per second while a finger feels for the surface
// how the hand finds its own curl
const OPEN_SPEED = [0.25, 1.0];   // m/s of the hand: from where a gesture starts opening it to fully open
const OPEN_LAG_S = 0.18, CLOSE_LAG_S = 0.9, HOLD_LAG_S = 0.2;   // a fist closes round what it holds quickly
const DRIFT = 0.07;               // each finger's own slow wander, in curl
const FIDGET_GAP_S = [5, 13];     // between little ripples through the fingers
const FIDGET_S = 0.9, FIDGET_CURL = 0.16;
const RIPPLE_S = { Index: 0, Middle: 0.07, Ring: 0.14, Little: 0.21, Thumb: 0.05 };

export function createHands({ THREE, getBone, fist }) {
  const V = THREE.Vector3;
  const e = new THREE.Euler(), a = [0, 0, 0], b = [0, 0, 0];
  const state = {};
  for (const side of ['left', 'right']) {
    state[side] = {
      curl: RELAXED_CURL, prevPos: null, speed: 0,
      own: { Thumb: RELAXED_CURL, Index: RELAXED_CURL, Middle: RELAXED_CURL, Ring: RELAXED_CURL, Little: RELAXED_CURL },   // each finger's curl as posed
      wrap: { Index: 0, Middle: 0, Ring: 0, Little: 0 }, spread: 0, shape: null, shaped: 0,
      seed: side === 'left' ? 1.7 : 4.3,
      fidgetAt: rand(...FIDGET_GAP_S), fidgetT: -1,
    };
  }
  let time = 0;
  const pos = new V();

  function rand(lo, hi) { return lo + Math.random() * (hi - lo); }
  const smooth = (x) => x * x * (3 - 2 * x);
  // two incommensurate slow sines per finger: never repeats, never still
  const drift = (s, k) => DRIFT * (0.6 * Math.sin(time * 0.43 + s.seed * 1.3 + k * 2.1) + 0.4 * Math.sin(time * 0.71 + s.seed * 0.7 + k * 3.7));

  // the [x, y, z] (right-hand degrees) of one joint at curl c
  function jointAt(c, finger, j, fistTable, side, out) {
    const pick = (shape) => (finger === 'Thumb' ? shape[`Thumb${JOINTS[j]}`] : shape[finger]?.[j]);
    let lo, hi, t;
    if (c <= RELAXED_CURL) { lo = pick(SHAPES.open); hi = pick(SHAPES.relaxed); t = c / RELAXED_CURL; }
    else {
      lo = pick(SHAPES.relaxed);
      const f = fistTable?.[`${side}${finger}${JOINTS[j]}`];
      // the fist tables are in each hand's own signs; bring the left one back to right-hand signs
      hi = f ? (side === 'left' ? [f[0], -f[1], -f[2]] : f) : lo;
      t = (c - RELAXED_CURL) / (1 - RELAXED_CURL);
    }
    if (!lo || !hi) return null;
    for (let i = 0; i < 3; i++) out[i] = lo[i] + (hi[i] - lo[i]) * t;
    return out;
  }

  function write(side, finger, j, c, fistTable, spread = 0) {
    const node = getBone(`${side}${finger}${JOINTS[j]}`);
    if (!node) return;
    const v = jointAt(Math.min(1, Math.max(0, c)), finger, j, fistTable, side, a);
    if (!v) return;
    const m = side === 'left' ? -1 : 1;
    if (spread && j === 0 && SPREAD_DEG[finger]) v[1] += SPREAD_DEG[finger] * spread;
    node.quaternion.setFromEuler(e.set(v[0] * Math.PI / 180, v[1] * m * Math.PI / 180, v[2] * m * Math.PI / 180));
  }

  // what was asked of a hand -> { fingers per finger, spread, wrap, touch, name } or null for a plain curl
  function shapeOf(want) {
    if (!want || typeof want !== 'object') return null;
    const b = HAND_SHAPES[want.shape] || HAND_SHAPES.relaxed;
    const out = { spread: want.spread ?? b.spread, wrap: want.wrap ?? b.wrap, touch: want.touch || null, name: want.shape || 'own' };
    for (const f of ['Thumb', ...FINGERS]) {
      const v = want.fingers?.[f.toLowerCase()];
      out[f] = Number.isFinite(v) ? Math.min(1, Math.max(0, v)) : b[f];
    }
    return out;
  }
  // where a finger's tip is now: past its last joint by about that joint's own length
  const tip = new V(), tipDir = new V();
  function tipOf(side, finger) {
    const d = getBone(`${side}${finger}Distal`);
    if (!d) return null;
    tipDir.copy(d.position).multiplyScalar(0.85);   // (its offset from the joint before it: along the finger)
    return tip.copy(tipDir).applyMatrix4(d.matrixWorld);
  }

  function update(dt, { left, right, talking = false } = {}) {
    dt = Math.min(0.1, Math.max(0, dt || 0));
    time += dt;
    const tables = fist?.() || {};
    for (const side of ['left', 'right']) {
      const s = state[side];
      const asked = side === 'left' ? left : right;
      const sh = shapeOf(asked);
      const configured = sh ? undefined : asked;
      // how fast the hand itself is moving (world), smoothed a little
      const hand = getBone(`${side}Hand`);
      if (hand && dt > 0) {
        hand.getWorldPosition(pos);
        if (s.prevPos) {
          const v = pos.distanceTo(s.prevPos) / dt;
          s.speed += (Math.min(v, 4) - s.speed) * (1 - Math.exp(-dt / 0.08));
        }
        (s.prevPos ??= new V()).copy(pos);
      }
      // a configured curl is where this hand rests in this pose; a fist (holding the microphone) is simply held
      const rest = configured ?? RELAXED_CURL;
      const held = rest >= 0.95;
      let target = rest;
      if (!held) {
        const open = smooth(Math.min(1, Math.max(0, (s.speed - OPEN_SPEED[0]) / (OPEN_SPEED[1] - OPEN_SPEED[0]))));
        target = rest - Math.max(0, rest - 0.06) * Math.max(open, talking ? 0.2 : 0);
      }
      const lag = held ? HOLD_LAG_S : target < s.curl ? OPEN_LAG_S : CLOSE_LAG_S;
      s.curl += (target - s.curl) * (1 - Math.exp(-dt / lag));
      // a shape blends in over the plain curl and out again, so taking or leaving one is a movement, not a switch
      const ks = 1 - Math.exp(-dt / SHAPE_LAG_S);
      s.shaped += ((sh ? 1 : 0) - s.shaped) * ks;
      if (!sh && s.shaped < 0.01) s.shaped = 0;
      s.spread += ((sh?.spread ?? 0) - s.spread) * ks;
      s.shape = sh?.name ?? null;
      // life on top: each finger's drift and the odd ripple, none in a held fist
      const life = held ? 0 : sh ? (sh.touch ? 0.25 : 0.4) : 1;   // (a shape made on purpose holds steadier; resting on something, steadier still)
      if (life > 0) {
        if (s.fidgetT < 0 && (s.fidgetAt -= dt) <= 0) { s.fidgetT = 0; s.fidgetAt = rand(...FIDGET_GAP_S); }
        if (s.fidgetT >= 0 && (s.fidgetT += dt) > FIDGET_S + 0.3) s.fidgetT = -1;
      }
      const fingerCurl = (finger, k) => {
        if (sh) {
          // feel for the surface: close while the tip is off it, open while it's in it, within the shape's reach
          if (sh.touch && sh.wrap && finger !== 'Thumb') {
            const t = tipOf(side, finger);
            const gap = t ? sh.touch(t) : null;
            if (Number.isFinite(gap)) {
              const off = gap - TOUCH_GAP;
              if (Math.abs(off) > 0.003) s.wrap[finger] += Math.max(-1, Math.min(1, off / 0.02)) * TOUCH_RATE * dt;
              s.wrap[finger] = Math.max(-sh.wrap, Math.min(sh.wrap, s.wrap[finger]));
            }
          } else if (finger !== 'Thumb') s.wrap[finger] *= Math.exp(-dt / 0.3);
          s.own[finger] += (sh[finger] + (finger === 'Thumb' ? 0 : s.wrap[finger]) - s.own[finger]) * ks;
        } else if (finger !== 'Thumb') s.wrap[finger] = 0;
        const base = s.curl + (s.own[finger] - s.curl) * s.shaped;
        if (!sh && !s.shaped) s.own[finger] = s.curl;
        let c = base + drift(s, k) * life;
        if (s.fidgetT >= 0) {
          const u = (s.fidgetT - (RIPPLE_S[finger] ?? 0)) / FIDGET_S;
          if (u > 0 && u < 1) c += FIDGET_CURL * Math.sin(u * Math.PI) * life;
        }
        return c;
      };
      FINGERS.forEach((finger, k) => {
        const c = fingerCurl(finger, k);
        for (let j = 0; j < 3; j++) write(side, finger, j, c, tables[side], s.spread);
      });
      const tc = fingerCurl('Thumb', 4);
      const ct = s.shaped > 0.5 ? tc : tc * 0.9 + 0.1 * s.curl;
      write(side, 'Thumb', 0, ct, tables[side]);
      write(side, 'Thumb', 2, ct, tables[side]);
    }
  }

  // the hand at a curl, for anything that wants the shape without the life (tests, a debug panel)
  function shapeAt(side, finger, j, c) {
    const tables = fist?.() || {};
    const v = jointAt(c, finger, j, tables[side], side, b);
    return v ? [...v] : null;
  }

  // how a hand is held right now, for her sense of her own body: { shape, curls: { Thumb, Index, ... }, spread }
  function read(side) {
    const s = state[side];
    return { shape: s.shape, spread: s.spread, curls: Object.fromEntries(['Thumb', ...FINGERS].map((f) => [f, s.shaped ? s.curl + (s.own[f] - s.curl) * s.shaped : s.curl])) };
  }

  return { update, shapeAt, state, SHAPES, read };
}
