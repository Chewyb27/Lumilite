// node --test "tests/js/*.test.mjs"
// The avatar's hands, gestures and joint limits on a bare skeleton (no clips, no model file).
import test from "node:test";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import * as THREE from "../../static/vendor/three/build/three.module.js";
import { createBodyLayers } from "../../static/body_layers.js";

const SPINE = { hips: [null, [0, 0.9, 0]], spine: ["hips", [0, 0.08, 0]], chest: ["spine", [0, 0.1, 0]], upperChest: ["chest", [0, 0.1, 0]],
  neck: ["upperChest", [0, 0.13, 0]], head: ["neck", [0, 0.07, 0]] };
function skeleton() {
  const bones = { ...SPINE };
  for (const [side, x] of [["left", 1], ["right", -1]]) {
    Object.assign(bones, { [`${side}Shoulder`]: ["upperChest", [x * 0.03, 0.09, 0]], [`${side}UpperArm`]: [`${side}Shoulder`, [x * 0.09, 0, 0]],
      [`${side}LowerArm`]: [`${side}UpperArm`, [x * 0.23, 0, 0]], [`${side}Hand`]: [`${side}LowerArm`, [x * 0.21, 0, 0]],
      [`${side}UpperLeg`]: ["hips", [x * 0.08, -0.03, 0]], [`${side}LowerLeg`]: [`${side}UpperLeg`, [0, -0.38, 0]], [`${side}Foot`]: [`${side}LowerLeg`, [0, -0.4, 0]] });
    [["Index", 0.025], ["Middle", 0.005], ["Ring", -0.015], ["Little", -0.035]].forEach(([f, z]) => {
      bones[`${side}${f}Proximal`] = [`${side}Hand`, [x * 0.07, 0, z]];
      bones[`${side}${f}Intermediate`] = [`${side}${f}Proximal`, [x * 0.035, 0, 0]];
      bones[`${side}${f}Distal`] = [`${side}${f}Intermediate`, [x * 0.022, 0, 0]];
    });
    bones[`${side}ThumbMetacarpal`] = [`${side}Hand`, [x * 0.02, -0.01, 0.02]];
    bones[`${side}ThumbProximal`] = [`${side}ThumbMetacarpal`, [x * 0.03, 0, 0.02]];
    bones[`${side}ThumbDistal`] = [`${side}ThumbProximal`, [x * 0.025, 0, 0.01]];
  }
  const scene = new THREE.Group(), nodes = {}, normalizedRestPose = {};
  for (const [n, [parent, p]] of Object.entries(bones)) {
    nodes[n] = new THREE.Object3D();
    nodes[n].position.set(...p);
    (parent ? nodes[parent] : scene).add(nodes[n]);
    normalizedRestPose[n] = { position: p, rotation: [0, 0, 0, 1] };
  }
  scene.updateMatrixWorld(true);
  return { vrm: { scene, meta: { metaVersion: "1" }, humanoid: { normalizedRestPose, getNormalizedBoneNode: (n) => nodes[n] || null } }, nodes };
}

let clock = 1000;
performance.now = () => clock;
function rig() {
  const { vrm, nodes } = skeleton();
  const camera = new THREE.PerspectiveCamera();
  camera.position.set(0, 1.4, 2.4);
  const layers = createBodyLayers({ THREE, vrm, camera });
  const armsDown = () => { nodes.leftUpperArm.rotation.set(0, 0, -1.25); nodes.rightUpperArm.rotation.set(0, 0, 1.25); };
  const run = (s, ctx = {}, each) => {
    for (let i = 0; i < Math.round(s * 30); i++) {
      clock += 1000 / 30;
      layers.beforeFrame();
      armsDown();
      layers.afterPose(1 / 30, ctx);
      vrm.scene.updateMatrixWorld(true);
      each?.();
    }
  };
  return { layers, nodes, run };
}
const deg = (q) => 2 * Math.acos(Math.min(1, Math.abs(q.w))) * 180 / Math.PI;
const at = (n) => n.getWorldPosition(new THREE.Vector3());

test("the fingers rest curled, each its own way, and a curl asked for closes them", () => {
  const { nodes, run } = rig();
  run(3);
  for (const side of ["left", "right"]) {
    const bends = ["Index", "Middle", "Ring", "Little"].map((f) => deg(nodes[`${side}${f}Proximal`].quaternion) + deg(nodes[`${side}${f}Intermediate`].quaternion));
    bends.forEach((b) => assert.ok(b > 12 && b < 110, `${side}: ${bends}`));
    assert.ok(Math.max(...bends) - Math.min(...bends) > 3, "not one flat paddle");
    assert.ok(at(nodes[`${side}MiddleDistal`]).y < at(nodes[`${side}Hand`]).y, "hanging");
  }
  const before = deg(nodes.leftMiddleIntermediate.quaternion);
  run(2, { curl: 0.8 });
  assert.ok(deg(nodes.leftMiddleIntermediate.quaternion) > before + 10);
});

test("a wave, a nod, a shake and a shrug play without any clips, then leave nothing behind", () => {
  const { layers, nodes, run } = rig();
  run(3);
  const body = ["hips", "spine", "chest", "neck", "head", "leftShoulder", "rightShoulder", "leftUpperArm", "rightUpperArm", "leftLowerArm", "rightLowerArm", "leftHand", "rightHand"];
  const rest = body.map((n) => nodes[n].quaternion.clone());
  const moved = {};
  for (const name of ["wave", "nod", "shake", "shrug"]) {
    assert.ok(layers.gesture(name, { energy: 0.6 }), name);
    assert.equal(layers.playing.name, name);
    let hand = -9, pitch = 0, yaw = 0, both = 0;
    run(5, {}, () => {
      hand = Math.max(hand, at(nodes.leftHand).y, at(nodes.rightHand).y);
      const e = new THREE.Euler().setFromQuaternion(nodes.head.quaternion, "YXZ");
      pitch = Math.max(pitch, Math.abs(e.x)); yaw = Math.max(yaw, Math.abs(e.y));
      both = Math.max(both, Math.min(at(nodes.leftHand).z, at(nodes.rightHand).z));
    });
    moved[name] = { hand, pitch, yaw, both };
    assert.equal(layers.playing, null, `${name} ended`);
  }
  assert.ok(moved.wave.hand > at(nodes.neck).y, "the waving hand comes up beside the head");
  assert.ok(moved.nod.pitch > 0.03 && moved.shake.yaw > 0.05, JSON.stringify(moved));
  assert.ok(moved.shrug.both > 0.08, "both hands open in front");
  run(2);
  body.forEach((n, i) => assert.ok(rest[i].angleTo(nodes[n].quaternion) < 0.02, `${n} came back (${rest[i].angleTo(nodes[n].quaternion)})`));
});

test("an unknown gesture is refused", () => assert.equal(rig().layers.gesture("backflip"), false));

test("an embodiment sits between the gestures and the limits, and keeps the hand it is using", () => {
  const { layers, nodes, run } = rig();
  const order = [];
  layers.setEmbodiment({
    beforeFrame: () => order.push("before"),
    update: () => { order.push("update"); nodes.head.rotation.set(0, 2.5, 0); },
    curl: (side) => (side === "left" ? 1 : null),
    handBusy: (side) => side === "right",
  });
  run(2);
  assert.deepEqual(order.slice(0, 4), ["before", "update", "before", "update"]);
  assert.ok(deg(nodes.head.quaternion) < 90, `the limits still hold the head: ${deg(nodes.head.quaternion)}`);
  assert.ok(deg(nodes.leftMiddleIntermediate.quaternion) > deg(nodes.rightMiddleIntermediate.quaternion) + 10);
  assert.ok(layers.gesture("wave"));
  assert.equal(layers.playing.side, "left");
});

test("the files shared with Lumi are unchanged copies", () => {
  const py = process.platform === "win32" ? "python" : "python3";
  execFileSync(py, [fileURLToPath(new URL("../../scripts/sync_lumi_motion.py", import.meta.url))], { stdio: "pipe" });
});
