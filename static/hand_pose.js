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
//     left / right: a configured curl 0..1, or undefined to let that hand find its own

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

  function write(side, finger, j, c, fistTable) {
    const node = getBone(`${side}${finger}${JOINTS[j]}`);
    if (!node) return;
    const v = jointAt(Math.min(1, Math.max(0, c)), finger, j, fistTable, side, a);
    if (!v) return;
    const m = side === 'left' ? -1 : 1;
    node.quaternion.setFromEuler(e.set(v[0] * Math.PI / 180, v[1] * m * Math.PI / 180, v[2] * m * Math.PI / 180));
  }

  function update(dt, { left, right, talking = false } = {}) {
    dt = Math.min(0.1, Math.max(0, dt || 0));
    time += dt;
    const tables = fist?.() || {};
    for (const side of ['left', 'right']) {
      const s = state[side];
      const configured = side === 'left' ? left : right;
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
      // life on top: each finger's drift and the odd ripple, none in a held fist
      const life = held ? 0 : 1;
      if (life > 0) {
        if (s.fidgetT < 0 && (s.fidgetAt -= dt) <= 0) { s.fidgetT = 0; s.fidgetAt = rand(...FIDGET_GAP_S); }
        if (s.fidgetT >= 0 && (s.fidgetT += dt) > FIDGET_S + 0.3) s.fidgetT = -1;
      }
      const fingerCurl = (finger, k) => {
        let c = s.curl + drift(s, k) * life;
        if (s.fidgetT >= 0) {
          const u = (s.fidgetT - (RIPPLE_S[finger] ?? 0)) / FIDGET_S;
          if (u > 0 && u < 1) c += FIDGET_CURL * Math.sin(u * Math.PI) * life;
        }
        return c;
      };
      FINGERS.forEach((finger, k) => {
        const c = fingerCurl(finger, k);
        for (let j = 0; j < 3; j++) write(side, finger, j, c, tables[side]);
      });
      const ct = fingerCurl('Thumb', 4) * 0.9 + 0.1 * s.curl;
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

  return { update, shapeAt, state, SHAPES };
}
