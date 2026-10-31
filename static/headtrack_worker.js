// Finds the viewer's face in camera frames, off the main thread. A classic worker because MediaPipe's WASM loader uses
// importScripts. This one file is served with 'wasm-unsafe-eval'; the page itself stays without it (server.py).

self.exports = {};
self.module = { exports: self.exports };
importScripts("/vendor/mediapipe/vision_bundle.js");
const { FaceDetector } = self.exports;

const BASE = "/vendor/mediapipe";
const fileset = { wasmLoaderPath: `${BASE}/vision_wasm_internal.js`, wasmBinaryPath: `${BASE}/vision_wasm_internal.wasm` };
const ready = FaceDetector.createFromOptions(fileset, {
  baseOptions: { modelAssetPath: `${BASE}/blaze_face_short_range.tflite`, delegate: "CPU" },
  runningMode: "IMAGE", minDetectionConfidence: 0.5,
});
ready.then(() => postMessage({ ready: true }), (e) => postMessage({ error: String(e?.message || e) }));

onmessage = async ({ data: { frame } }) => {
  try {
    const detector = await ready;
    const face = detector.detect(frame).detections[0];
    const [right, left] = face?.keypoints || [];
    postMessage(right && left ? { eyes: { x: (right.x + left.x) / 2, y: (right.y + left.y) / 2,
      width: Math.hypot((right.x - left.x) * frame.width, (right.y - left.y) * frame.height) / frame.width } } : { eyes: null });
  } catch (e) {
    postMessage({ error: String(e?.message || e) });
  } finally {
    frame.close();
  }
};
