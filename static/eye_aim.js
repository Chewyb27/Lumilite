// Eye aim: points a VRM's eyes at a place in the world, as the LAST thing in the frame, after everything that
// moves her head (clips, gaze turns, the motion layer, gestures, joint limits). Real eyes hold what they look at
// while the head moves (the vestibulo-ocular reflex): a nod, a turn, the sway of an idle clip or a bob of the
// head while talking turns the eyes the other way inside the head, so the gaze stays put.
//
// With no real target (nothing to look at, thinking, singing) the eyes hold the direction the head was facing
// and follow it only slowly, so quick head movement is still compensated while a deliberate turn is followed.
// The eye-life offset (eye_life.js) and any eye movement another layer added this frame (motion_layer.js's look
// around / look down fidgets, which lead with the eyes) go on top.
//
// Angles are eye-BONE degrees, one to one with the head's (a bone turned 3 deg points the eye 3 deg), clamped to
// what each caller allows -- past a few degrees VRoid eyes look like they leave their sockets. Shared with
// Lumilite; keep the two copies identical.

import * as THREE from 'three';

const FOLLOW_HEAD_TAU = 0.7;   // seconds: how slowly a target-less gaze catches up with where the head faces

const _a = new THREE.Vector3(), _b = new THREE.Vector3(), _want = new THREE.Vector3(), _local = new THREE.Vector3();
const _headQ = new THREE.Quaternion(), _aim = new THREE.Quaternion(), _added = new THREE.Quaternion();
const _euler = new THREE.Euler();
const RAD = THREE.MathUtils.radToDeg, DEG = THREE.MathUtils.degToRad;
const clamp = THREE.MathUtils.clamp;

export function createEyeAim() {
  return {
    dir: null,     // smoothed world direction the eyes are aimed along
    yaw: 0,        // this frame's final eye angles inside the head (bone degrees, + her left / + up)
    pitch: 0,
  };
}

/** Forget the smoothed direction (the next frame aims straight at whatever it is given). */
export function resetEyeAim(st) { st.dir = null; }

/**
 * @param vrm    the avatar
 * @param st     createEyeAim() state, one per avatar
 * @param want   { point: Vector3 | null, yawLimit, pitchLimit, lag }  point: where to look in the world (null =
 *               hold the head's direction, following slowly); lag: 0..1 per-frame smoothing base for a point
 *               (as in 1 - lag^dt; 0 = no smoothing, the caller already smooths it)
 * @param offset eye-life offset { yaw, pitch } in bone degrees, or null
 * @param dt     seconds
 * @param layer  a motion layer with added(boneName, quaternion), whose eye movement this frame is kept
 */
export function aimEyes(vrm, st, want, offset, dt, layer = null) {
  const h = vrm?.humanoid;
  const head = h?.getNormalizedBoneNode('head');
  const left = h?.getNormalizedBoneNode('leftEye'), right = h?.getNormalizedBoneNode('rightEye');
  if (!head || !left || !right) return;
  // the bones' world matrices as they stand now, after everything else posed her this frame
  head.updateWorldMatrix(true, false);
  const eyes = left.getWorldPosition(_a).add(right.getWorldPosition(_b)).multiplyScalar(0.5);
  head.getWorldQuaternion(_headQ);
  const s = (vrm.lookAt?.faceFront?.z ?? 1) < 0 ? -1 : 1;   // VRM 0.x heads face -Z in their own frame

  if (want.point) _want.copy(want.point).sub(eyes);
  else _want.set(0, 0, s).applyQuaternion(_headQ);
  if (_want.lengthSq() < 1e-8) _want.set(0, 0, s).applyQuaternion(_headQ);
  _want.normalize();
  if (!st.dir) st.dir = _want.clone();
  const k = want.point ? 1 - Math.pow(want.lag ?? 0.001, dt) : 1 - Math.exp(-dt / FOLLOW_HEAD_TAU);
  st.dir.lerp(_want, Math.min(1, k)).normalize();

  // into the head's own frame (the eye bones' parent; normalized bones rest at identity)
  _local.copy(st.dir).applyQuaternion(_headQ.invert());
  if (s < 0) { _local.x = -_local.x; _local.z = -_local.z; }
  const yaw = clamp(RAD(Math.atan2(_local.x, _local.z)), -want.yawLimit, want.yawLimit);
  const pitch = clamp(RAD(Math.atan2(_local.y, Math.hypot(_local.x, _local.z))), -want.pitchLimit, want.pitchLimit);
  st.yaw = yaw + (offset?.yaw || 0);
  st.pitch = pitch + (offset?.pitch || 0);
  _aim.setFromEuler(_euler.set(DEG(-st.pitch * s), DEG(st.yaw), 0));

  for (const [name, bone] of [['leftEye', left], ['rightEye', right]]) {
    bone.quaternion.copy(_aim);
    if (layer?.added?.(name, _added)) bone.quaternion.multiply(_added);
  }
}
