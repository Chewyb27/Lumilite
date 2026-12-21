// Depth: the view swings a little around Lumi as the viewer's head moves, using the device's own camera. This all runs
// in the browser showing Lumi -- the video only goes to the local worker, never to the server, and nothing is stored.

import * as THREE from 'three';

const FRAME_WIDTH = 640;      // a widescreen frame leaves the face small, so it needs more pixels than the model's input
const CAMERA_HFOV = 70;       // degrees, across the widescreen frame; webcams vary, and this only scales the effect
const NEUTRAL_FRAMES = 10;    // detections averaged into the resting position
const LOST_AFTER_MS = 1500;   // no face for this long and the view eases back to rest
const ORBIT_GAIN = 0.35;      // degrees of orbit for each degree the head moves, as seen from the camera
const ORBIT_LIMIT = 12;       // degrees; the swing eases towards this and never quite gets there
const HEAD_SMOOTHING = 40;    // how quickly the view catches up with the filtered head (per second)
const SMOOTH_POSITION = { minCutoff: 2, beta: 25 };   // One Euro: heavy smoothing when still, little when moving
const PREDICT_S = 0.06;       // how far ahead to aim, to win back part of the webcam's own delay
const PREDICT_MIN_SPEED = 0.15;   // angle (radians) per second; slower than this is just noise, so don't predict from it

// https://gery.casiez.net/1euro/ -- a low-pass filter whose cutoff rises with speed.
export function oneEuroFilter({ minCutoff, beta, derivativeCutoff = 4 }) {
  let value = null, speed = 0, last = 0;
  const alpha = (cutoff, dt) => 1 / (1 + 1 / (2 * Math.PI * cutoff * dt));
  return (x, t) => {
    if (value === null) { value = x; last = t; return x; }
    const dt = Math.max(1e-3, t - last);
    last = t;
    speed += alpha(derivativeCutoff, dt) * ((x - value) / dt - speed);
    value += alpha(minCutoff + beta * Math.abs(speed), dt) * (x - value);
    return Math.abs(speed) > PREDICT_MIN_SPEED ? value + speed * PREDICT_S : value;
  };
}

// The eyes' direction from the camera, relative to rest, in radians. Pure, so the sums can be checked without a camera.
export function headAngles(eyes, neutral, aspect) {
  const t = Math.tan((CAMERA_HFOV / 2) * Math.PI / 180);
  const angles = (e) => ({ x: Math.atan((0.5 - e.x) * 2 * t), y: Math.atan((0.5 - e.y) * 2 * t / aspect) });   // the camera faces the viewer
  const a = angles(eyes), rest = angles(neutral);
  return { x: a.x - rest.x, y: a.y - rest.y };
}

export async function startHeadTracking({ onHead, onLost, onError }) {
  const stream = await navigator.mediaDevices.getUserMedia({ audio: false,
    // widescreen: asking a 16:9 webcam for 4:3 crops the sides off, which narrows how far the head can be followed
    video: { width: { ideal: 1280 }, height: { ideal: 720 }, frameRate: { ideal: 30 }, facingMode: 'user' } });
  const video = document.createElement('video');
  video.muted = true;
  video.playsInline = true;
  video.srcObject = stream;
  await video.play();

  const worker = new Worker('/headtrack_worker.js');
  let stopped = false, busy = true, neutral = null, seen = [], lastFace = 0, wasLost = true;
  const filters = { x: oneEuroFilter(SMOOTH_POSITION), y: oneEuroFilter(SMOOTH_POSITION) };

  function stop() {
    stopped = true;
    worker.terminate();
    stream.getTracks().forEach((t) => t.stop());
    video.srcObject = null;
  }

  async function sendFrame() {
    if (stopped || busy || document.hidden || video.readyState < 2) return;
    busy = true;
    try {
      const frame = await createImageBitmap(video, { resizeWidth: FRAME_WIDTH,
        resizeHeight: Math.round(FRAME_WIDTH * video.videoHeight / video.videoWidth) });
      if (stopped) frame.close();
      else worker.postMessage({ frame }, [frame]);
    } catch { busy = false; }
  }

  worker.onerror = (e) => { stop(); onError(e.message || "the tracker didn't start"); };
  worker.onmessage = ({ data }) => {
    if (stopped) return;
    if (data.error) { stop(); onError(data.error); return; }
    busy = false;
    if (data.eyes) {
      lastFace = performance.now();
      wasLost = false;
      if (!neutral) {
        seen.push(data.eyes);
        if (seen.length === NEUTRAL_FRAMES) {
          neutral = Object.fromEntries(['x', 'y'].map((k) => [k, seen.reduce((s, e) => s + e[k], 0) / seen.length]));
        }
      } else {
        const h = headAngles(data.eyes, neutral, video.videoWidth / video.videoHeight), t = lastFace / 1000;
        onHead({ x: filters.x(h.x, t), y: filters.y(h.y, t) });
      }
    } else if (!wasLost && performance.now() - lastFace > LOST_AFTER_MS) {
      wasLost = true;
      onLost();
    }
  };
  const pump = () => { if (stopped) return; sendFrame(); video.requestVideoFrameCallback(pump); };
  video.requestVideoFrameCallback(pump);
  return { stop };
}

// Swings the whole camera rigidly around getFocus(), so she stays exactly where she is on screen and the room turns
// behind her, with an ordinary undistorted projection. Only the drawing sees this: render() puts the camera back
// afterwards, so OrbitControls, the camera follows and the occlusion checks keep working from the real camera.
export function createParallaxView(camera, getFocus) {
  const target = new THREE.Vector2(), head = new THREE.Vector2();
  const position = new THREE.Vector3(), rotation = new THREE.Quaternion(), focus = new THREE.Vector3();
  const up = new THREE.Vector3(), right = new THREE.Vector3(), swing = new THREE.Quaternion(), pitch = new THREE.Quaternion();
  const limit = THREE.MathUtils.degToRad(ORBIT_LIMIT);
  const soft = (v) => limit * Math.tanh(v * ORBIT_GAIN / limit);   // no hard stop for the view to bump into
  let lastDraw = performance.now();

  return {
    setHead({ x, y } = { x: 0, y: 0 }) { target.set(soft(x), soft(y)); },
    render(draw) {
      const now = performance.now();
      head.lerp(target, Math.min(1, (now - lastDraw) / 1000 * HEAD_SMOOTHING));
      lastDraw = now;
      if (head.lengthSq() < 1e-7) { draw(); return; }

      position.copy(camera.position);
      rotation.copy(camera.quaternion);
      focus.copy(getFocus());
      up.set(0, 1, 0).applyQuaternion(camera.quaternion);
      right.set(1, 0, 0).applyQuaternion(camera.quaternion);
      swing.setFromAxisAngle(up, head.x).multiply(pitch.setFromAxisAngle(right, -head.y));
      camera.position.sub(focus).applyQuaternion(swing).add(focus);
      camera.quaternion.premultiply(swing);
      camera.updateMatrixWorld();
      try {
        draw();
      } finally {
        camera.position.copy(position);
        camera.quaternion.copy(rotation);
        camera.updateMatrixWorld();
      }
    },
  };
}
