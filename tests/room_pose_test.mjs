// The room's relaxed pose on avatars of different builds, without a browser:
//
//   node tests/room_pose_test.mjs
//
// room.js aims the arms slightly into the body and lets static/body_collision.js bring them out. For a
// slim, a broad and a small avatar this checks the arms end up outside the body, close to it (resting,
// not sticking out), with bone lengths unchanged. Exits 1 on failure. Run by tests/test_room_pose.py.

import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const THREE = await import(pathToFileURL(path.join(ROOT, 'static/vendor/three/build/three.module.js')));
const { createBodyCollision, estimateBody } = await import(pathToFileURL(path.join(ROOT, 'static/body_collision.js')));

const ARM_DOWN = 1.43, ELBOW_BEND = 0.22;   // keep in step with static/room.js
const V = (x, y, z) => new THREE.Vector3(x, y, z);

// A T-pose skeleton from a few measurements (metres).
function restOf({ leg, hipHalf, shoulderHalf, torso, arm }) {
  const hipY = leg + 0.08;
  const r = {
    hips: V(0, hipY, 0), spine: V(0, hipY + torso * 0.2, 0), chest: V(0, hipY + torso * 0.45, 0),
    upperChest: V(0, hipY + torso * 0.7, 0), neck: V(0, hipY + torso, 0), head: V(0, hipY + torso + 0.08, 0),
  };
  for (const [side, s] of [['left', 1], ['right', -1]]) {
    r[`${side}UpperLeg`] = V(s * hipHalf, hipY - 0.04, 0);
    r[`${side}LowerLeg`] = V(s * hipHalf, hipY - 0.04 - leg * 0.5, 0);
    r[`${side}Foot`] = V(s * hipHalf, 0.08, 0);
    r[`${side}UpperArm`] = V(s * shoulderHalf, hipY + torso * 0.92, 0);
    r[`${side}LowerArm`] = V(s * (shoulderHalf + arm * 0.5), hipY + torso * 0.92, 0);
    r[`${side}Hand`] = V(s * (shoulderHalf + arm), hipY + torso * 0.92, 0);
  }
  return r;
}
const PARENT = { spine: 'hips', chest: 'spine', upperChest: 'chest', neck: 'upperChest', head: 'neck',
  leftUpperArm: 'upperChest', rightUpperArm: 'upperChest', leftLowerArm: 'leftUpperArm', rightLowerArm: 'rightUpperArm',
  leftHand: 'leftLowerArm', rightHand: 'rightLowerArm', leftUpperLeg: 'hips', rightUpperLeg: 'hips',
  leftLowerLeg: 'leftUpperLeg', rightLowerLeg: 'rightUpperLeg', leftFoot: 'leftLowerLeg', rightFoot: 'rightLowerLeg' };
function rigOf(rest) {
  const nodes = {}, root = new THREE.Group();
  for (const n of ['hips', ...Object.keys(PARENT)]) {
    const o = new THREE.Object3D();
    o.position.copy(rest[n]).sub(PARENT[n] ? rest[PARENT[n]] : V(0, 0, 0));
    (PARENT[n] ? nodes[PARENT[n]] : root).add(o);
    nodes[n] = o;
  }
  root.updateMatrixWorld(true);
  return { root, nodes };
}
function relaxArms(nodes) {   // as room.js does (+X is the avatar's left)
  for (const [side, s] of [['left', -1], ['right', 1]]) {
    nodes[`${side}UpperArm`].rotation.set(0, 0, s * ARM_DOWN);
    nodes[`${side}LowerArm`].rotation.set(0, s * ELBOW_BEND, 0);
  }
}

const BUILDS = {
  slim: { leg: 0.84, hipHalf: 0.07, shoulderHalf: 0.07, torso: 0.42, arm: 0.42, wide: 1 },
  broad: { leg: 0.9, hipHalf: 0.11, shoulderHalf: 0.19, torso: 0.5, arm: 0.55, wide: 1.4 },
  'broad hips, narrow shoulders': { leg: 0.8, hipHalf: 0.1, shoulderHalf: 0.08, torso: 0.4, arm: 0.42, wide: 1.4 },
  small: { leg: 0.45, hipHalf: 0.05, shoulderHalf: 0.06, torso: 0.28, arm: 0.26, wide: 1 },
};

let failed = 0;
const check = (ok, msg) => { if (!ok) { failed++; console.log(`  FAIL ${msg}`); } };
for (const [name, b] of Object.entries(BUILDS)) {
  const rest = restOf(b), { root, nodes } = rigOf(rest);
  const body = estimateBody(rest);
  for (const k of Object.keys(body.levels)) body.levels[k] = [body.levels[k][0] * b.wide, body.levels[k][1]];
  body.thigh = body.thigh.map((r) => r * b.wide);
  const col = createBodyCollision({ THREE, getBone: (n) => nodes[n] || null, body });
  const pos = (n) => new THREE.Vector3().setFromMatrixPosition(nodes[n].matrixWorld);
  relaxArms(nodes);
  root.updateMatrixWorld(true);
  const before = col.measure();
  // as the app runs it: the resting aim, then the eased pass, every frame
  let prev = null, step = 0;
  for (let f = 0; f < 60; f++) {
    relaxArms(nodes);
    root.updateMatrixWorld(true);
    col.resolve({ dt: 1 / 60 });
    root.updateMatrixWorld(true);
    const w = pos('leftHand');
    step = prev ? w.distanceTo(prev) : 0;
    prev = w;
  }
  const after = col.measure();
  const wrist = pos('leftHand');
  const outer = Math.max(body.levels.hips[0], b.hipHalf + body.thigh[0]);   // her widest point around the hips
  const gap = Math.abs(wrist.x) - outer;
  const lens = [pos('leftUpperArm').distanceTo(pos('leftLowerArm')), pos('leftLowerArm').distanceTo(wrist)];
  check(Math.max(after.left, after.right) < 0.006, `${name}: arms still ${(Math.max(after.left, after.right) * 100).toFixed(1)} cm inside`);
  check(gap < 0.09, `${name}: the hand hangs ${(gap * 100).toFixed(1)} cm out from the body instead of resting by it`);
  check(wrist.y < rest.leftUpperArm.y - b.arm * 0.7, `${name}: the arm is not hanging down`);
  check(Math.abs(lens[0] + lens[1] - b.arm) < 1e-3, `${name}: arm length changed`);
  check(step < 5e-4, `${name}: the pose has not settled (${step.toFixed(4)} m per frame)`);
  console.log(`  ${name.padEnd(30)} aimed ${(Math.max(before.left, before.right) * 100).toFixed(1)} cm inside -> ${(Math.max(after.left, after.right) * 100).toFixed(1)} cm; wrist ${(gap * 100).toFixed(1)} cm outside the hip line`);
}
console.log(failed ? `${failed} check(s) failed` : 'all checks passed');
process.exit(failed ? 1 : 0);
