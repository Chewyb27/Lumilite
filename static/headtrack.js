// Head tracking for the room's parallax: the camera says where the viewer's eyes are, relative to where they were when
// tracking started. Video stays on this machine -- frames only go to the local worker, and nothing is stored or sent.

const FRAME_WIDTH = 256;      // the short-range model takes 128px input; no need to hand it more
const CAMERA_HFOV = 60;       // degrees; webcams vary, and this only scales the effect
const NEUTRAL_FRAMES = 10;    // detections averaged into the resting position
const LOST_AFTER_MS = 1500;   // no face for this long and the room eases back to rest

// The eyes' offset from rest as fractions of the resting distance. Pure, so the sums can be checked without a camera.
export function headOffset(eyes, neutral, aspect) {
  const t = Math.tan((CAMERA_HFOV / 2) * Math.PI / 180);
  const angles = (e) => ({ x: (0.5 - e.x) * 2 * t, y: (0.5 - e.y) * 2 * t / aspect });   // the camera faces the viewer
  const a = angles(eyes), rest = angles(neutral), depth = neutral.width / eyes.width;
  return { x: a.x * depth - rest.x, y: a.y * depth - rest.y, z: depth - 1 };
}

export async function startHeadTracking({ onHead, onLost, onError }) {
  const stream = await navigator.mediaDevices.getUserMedia({ audio: false,
    video: { width: { ideal: 640 }, height: { ideal: 480 }, frameRate: { ideal: 30 }, facingMode: "user" } });
  const video = document.createElement("video");
  video.muted = true;
  video.playsInline = true;
  video.srcObject = stream;
  await video.play();

  const worker = new Worker("/headtrack_worker.js");
  let stopped = false, busy = true, neutral = null, seen = [], lastFace = 0, wasLost = true;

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
          neutral = Object.fromEntries(["x", "y", "width"].map((k) => [k, seen.reduce((s, e) => s + e[k], 0) / seen.length]));
        }
      } else {
        onHead(headOffset(data.eyes, neutral, video.videoWidth / video.videoHeight));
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
