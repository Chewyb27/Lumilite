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
// The aim is an angle in the HEAD's frame, written RELATIVE to each eye bone's rest rotation, frozen on the
// first frame this avatar's eyes are aimed: whatever pose the rig ships its eyes in stays in place and an aim of
// zero writes that pose back unchanged. (A VRM 1 rig can keep its T-pose in the node transforms, not identity
// -- the Lumi avatars' eye bones are not identity -- and an absolute write threw that rest away: the eyes ended
// up mirrored, crosseyed, and pinned at the wrong corner of the clamp.) The whole aim -- target, eye life, and
// whatever the motion layer added this frame -- is summed in DEGREES and clamped ONCE, before the quaternion is
// composed, so the clamp can never fire on a per-bone rebuild that would drop the rest rotation.
// Angles are eye-BONE degrees, one to one with the head's; past a few degrees VRoid eyes look like they leave
// their sockets. Shared with Lumilite; keep the two copies identical.

import * as THREE from 'three';

const _a = new THREE.Vector3(), _b = new THREE.Vector3(), _want = new THREE.Vector3(), _local = new THREE.Vector3();
const _headQ = new THREE.Quaternion();
const _aim = new THREE.Quaternion(), _inv = new THREE.Quaternion(), _final = new THREE.Quaternion();
const _added = new THREE.Quaternion();
const _euler = new THREE.Euler();
const RAD = THREE.MathUtils.radToDeg, DEG = THREE.MathUtils.degToRad;
const clamp = THREE.MathUtils.clamp;

export function createEyeAim() {
  return {
    dir: null,     // smoothed world direction of the gaze (a real target, or head-forward with no target)
    yaw: 0,        // this frame's final aim angle inside the head, clamped (bone degrees, + her left / + up)
    pitch: 0,
    rest: null,    // this avatar's eye-bone rest rotations { left, right }, frozen on the first frame aimed
  };
}

/** Forget the gaze smoothing and the rest (the next frames start over: straight ahead, rest re-read). */
export function resetEyeAim(st) { st.dir = null; st.rest = null; }

// Cursor tracking on screen: a soft, symmetric mapping from the cursor's position (0..1, y down) to an
// eye angle in bone degrees. Centre = 0; a square-root-ish roll-off keeps small movements small and
// stops the mapping saturating near the edges (the old world-bearing geometry pinned the eyes at the
// clamp for any motion once the cursor went past ~60% of the screen, which read as a snap -- user
// feedback, 17 Dec). Smoothed here so even a fast pointer move eases rather than jumps.
// 0.05 s: quick, the way eyes jump to something that moves, while a fast pointer still eases rather than jumps (it was
// 0.12 s, and another 0.12 s in app.js on top: her eyes visibly lagged the cursor -- user, 2026-12-17)
const CURSOR_SMOOTH_TAU = 0.05;   // seconds
// The eyes reach their limit this far toward the screen's edge (0..1 from the centre), not only at the very edge
// pixel: the canvas edge sits under the top bar and the dock, so the full turn was never reached (user, 2026-12-17).
const CURSOR_FULL_AT = 0.85;
const _cursor = { x: 0.5, y: 0.5, ready: false };
// Reset for a fresh avatar (createEyeAim's caller can resetEyeAim() this too).
export function resetCursorSmoothing() { _cursor.ready = false; }
function aimCursorNdc(c, want, dt) {
  if (!c) return null;
  const k = _cursor.ready ? 1 - Math.exp(-Math.min(dt, 0.1) / CURSOR_SMOOTH_TAU) : 1;
  _cursor.x += (c.x - _cursor.x) * k;
  _cursor.y += (c.y - _cursor.y) * k;
  _cursor.ready = true;
  const roll = (u, limit) => {
    const t = Math.max(-1, Math.min(1, (u * 2 - 1) / CURSOR_FULL_AT));   // -1..1, full turn near the edge
    const s = Math.sign(t) * Math.sqrt(Math.abs(t));   // soft at centre, gentle at edges
    return s * limit;
  };
  return {
    yaw: roll(_cursor.x, want.yawLimit ?? 5),
    pitch: -roll(_cursor.y, want.pitchLimit ?? 3.5),   // y down: screen up = +pitch
  };
}

/**
 * @param vrm    the avatar
 * @param st     createEyeAim() state, one per avatar
 * @param want   { point: Vector3 | null, yawLimit, pitchLimit, lag }  point: where to look in the world (null =
 *               hold the gaze, following the head slowly); lag: 0..1 per-frame smoothing base for a point
 *               (as in 1 - lag^dt; 0 = no smoothing, the caller already smooths it)
 * @param offset eye-life offset { yaw, pitch } in bone degrees, or null
 * @param dt     seconds
 * @param layer  a motion layer with added(boneName, quaternion), whose eye movement this frame counts toward
 *               the clamp and rides on top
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

  // Where the gaze wants to be, in the HEAD's frame, smoothed in the WORLD so the eyes hold their target
  // while the head moves. With no target the gaze keeps its world direction and follows the head only as
  // fast as `noTargetFollow` allows, so a nod or a turn is compensated while a deliberate, slower turn is
  // eventually followed (the vestibulo-ocular reflex, and then some).
  // want.cursorNdc {x, y} (0..1, y down): cursor tracking -- aim the eyes at the cursor's position on
  // screen through a soft scale (aimCursorNdc), the same left/right and up/down. World-bearing geometry
  // made the horizontal mapping saturate at the screen edges while vertical stayed smooth (user feedback).
  let cursorAim = null;
  if (want.cursorNdc) {
    cursorAim = aimCursorNdc(want.cursorNdc, want, dt);
  }
  if (!cursorAim) {
    if (want.point) {
      _want.copy(want.point).sub(eyes);
      if (_want.lengthSq() < 1e-8) _want.set(0, 0, s).applyQuaternion(_headQ);
      _want.normalize();
      if (!st.dir) st.dir = _want.clone();
      const k = 1 - Math.pow(want.lag ?? 0.001, dt);
      st.dir.lerp(_want, Math.min(1, k)).normalize();
    } else {
      // Hold the gaze: keep the world direction, drift it toward head-forward slowly, so a nod or turn is
      // compensated while a deliberate, slower turn is eventually followed. Derived from the SMOOTHED
      // direction, never from the eyes' own current rotation, so nothing gets poisoned by an old wide pose.
      if (!st.dir) st.dir = new THREE.Vector3(0, 0, s).applyQuaternion(_headQ);
      _want.set(0, 0, s).applyQuaternion(_headQ);
      st.dir.lerp(_want, Math.min(1, (want.noTargetFollow ?? 1.4) * dt)).normalize();
    }
    _local.copy(st.dir).applyQuaternion(_headQ.invert());
    if (s < 0) { _local.x = -_local.x; _local.z = -_local.z; }
  }
  let yaw, pitch;
  if (cursorAim) {
    // The cursor branch: the angles come straight from the on-screen mapping, no world direction.
    yaw = cursorAim.yaw;
    pitch = cursorAim.pitch;
  } else {
    yaw = RAD(Math.atan2(_local.x, _local.z));
    pitch = RAD(Math.atan2(_local.y, Math.hypot(_local.x, _local.z)));
  }

  // Everything that adds to the eye angle this frame, summed in degrees and clamped ONCE: the raw aim,
  // the eye life, and what the motion layer moved. Clamping the sum (rather than the target alone) is what
  // keeps a lookAround fidget -- which can drive an eye 11 deg on its own -- from stacking past the socket
  // limits onto a target already at them (the cursor snap). The layer's contribution is counted through its
  // left eye only and applied to both: the motion layer's fidgets are written to the two bones in mirrored
  // order (its left/right bookkeeping), so reading one bone and applying it symmetrically is what keeps the
  // eyes agreeing instead of mirroring each other.
  let layerYaw = 0, layerPitch = 0;
  if (layer?.added?.('leftEye', _added)) {
    _euler.setFromQuaternion(_added, 'YXZ');
    layerYaw = RAD(_euler.y);
    layerPitch = -RAD(_euler.x) * s;
  }
  const totalYaw = yaw + (offset?.yaw || 0) + layerYaw;
  const totalPitch = pitch + (offset?.pitch || 0) + layerPitch;
  st.yaw = clamp(totalYaw, -want.yawLimit, want.yawLimit);
  st.pitch = clamp(totalPitch, -want.pitchLimit, want.pitchLimit);
  _aim.setFromEuler(_euler.set(DEG(-st.pitch * s), DEG(st.yaw), 0));

  // The rest is read from the bones as they are now -- the pose the rig ships its eyes in -- and frozen
  // per avatar on its state (never shared, or a freshly swapped avatar would inherit the old one's rest);
  // resetEyeAim clears it for a reset. Written BEFORE any other layer touches the bones this frame.
  if (!st.rest) st.rest = { left: left.quaternion.clone(), right: right.quaternion.clone() };

  for (const [name, bone, rest] of [['leftEye', left, st.rest.left], ['rightEye', right, st.rest.right]]) {
    // final = rest * aim * rest^-1: the aim expressed AROUND the bone's rest rotation, so at zero aim the
    // bone returns to exactly its rest, and an aimed bone rotates by the aim from there -- both eyes the
    // same way, never mirrored (the crosseye bug). The layer's contribution is ALREADY inside the clamped
    // aim above (it was summed in degrees), so it is not multiplied on top again -- that would bypass the
    // clamp and put the eyes back outside their sockets.
    _inv.copy(rest).invert();
    _final.copy(rest).multiply(_aim).multiply(_inv);
    bone.quaternion.copy(_final);
  }
}