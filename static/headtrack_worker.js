// Finds the viewer's face in camera frames, off the main thread. A classic worker because MediaPipe's WASM loader uses
// importScripts.

self.exports = {};
self.module = { exports: self.exports };
importScripts('/vendor/mediapipe/vision_bundle.js');
const { FaceLandmarker } = self.exports;

const BASE = '/vendor/mediapipe';
const RIGHT_EYE_CORNER = 33, LEFT_EYE_CORNER = 263;   // outer corners: unlike the irises, they don't move with her gaze
const fileset = { wasmLoaderPath: `${BASE}/vision_wasm_internal.js`, wasmBinaryPath: `${BASE}/vision_wasm_internal.wasm` };
const ready = FaceLandmarker.createFromOptions(fileset, {
  baseOptions: { modelAssetPath: `${BASE}/face_landmarker.task`, delegate: 'CPU' },
  runningMode: 'VIDEO', numFaces: 1,   // VIDEO follows the face between frames rather than searching for it in each one
  minFaceDetectionConfidence: 0.3, minFacePresenceConfidence: 0.3, minTrackingConfidence: 0.3,
});
ready.then(() => postMessage({ ready: true }), (e) => postMessage({ error: String(e?.message || e) }));

onmessage = async ({ data: { frame } }) => {
  try {
    const detector = await ready;
    const face = detector.detectForVideo(frame, performance.now()).faceLandmarks[0];
    const right = face?.[RIGHT_EYE_CORNER], left = face?.[LEFT_EYE_CORNER];
    postMessage({ eyes: right && left ? { x: (right.x + left.x) / 2, y: (right.y + left.y) / 2 } : null });
  } catch (e) {
    postMessage({ error: String(e?.message || e) });
  } finally {
    frame.close();
  }
};
