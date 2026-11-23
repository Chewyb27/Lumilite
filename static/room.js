// The room: a circular floor grid and a ring of audio-visualizer bars, with the optional VRM avatar standing in
// the middle under a small studio's worth of light.
//   grid    dull idle colour; a slow sine wave rolls outward while thinking; a ripple flashes out from the
//           centre when something happens (a tool runs); a green ripple when a reply has finished
//   ring    48 bars, height from what's actually playing (the voice through the analyser); gentle sway when quiet
//   light   a warm key light from the front, a cool fill, two rim lights in the palette's colours from behind, a soft
//           pool of light and a contact shadow on the floor, and a backdrop that glows a little at the horizon
//   avatar  framed to fit the panel (from the knees up when the panel is short); how the avatar moves is
//           avatar_motion.js, and the arms are kept out of the body by body_collision.js
//   camera  an orbit camera: drag to go round, scroll (or pinch) to zoom, right-drag or Shift-drag to move the view,
//           double-click to put it back; it can drift back to the front by itself after a while
//   speed   renders at the display's rate while anything moves (voice, gestures, the camera, a ripple) and at a
//           lower rate (Settings -> Avatar -> Smoothness) while nothing much is happening; nothing while hidden
// Every colour comes from the palette (palettes.roomColors).

import * as THREE from "three";
import { createBodyCollision, measureBody } from "./body_collision.js";
import { createAvatarMotion } from "./avatar_motion.js";

const GRID_RADIUS = 2.6;
const RIPPLE_DURATION = 1.4;
const VIS_BAR_COUNT = 48;
const VIS_RADIUS = 2.55;
const VIS_BASE_HEIGHT = 0.03;
const VIS_MAX_AMPLITUDE = 0.9;
const SCREEN_PLANE = 0.8;       // where the "glass" sits, as a fraction of the way to the subject: the avatar stands just behind it
const HEAD_SMOOTHING = 14;      // how quickly the view follows the head (per second)
const HEAD_LIMIT = 0.6;         // furthest the eye may leave its resting spot, as a fraction of the viewing distance

export function createRoom(canvas, { colors, getAnalyser }) {
  const renderer = new THREE.WebGLRenderer({ canvas, antialias: true, alpha: false, powerPreference: "low-power" });
  const opts = { orbit: true, autoReturn: true, fpsIdle: 30, pixelRatio: 1.5 };
  renderer.setPixelRatio(Math.min(window.devicePixelRatio, opts.pixelRatio));
  renderer.outputColorSpace = THREE.SRGBColorSpace;
  const scene = new THREE.Scene();
  const camera = new THREE.PerspectiveCamera(30, 1, 0.1, 40);

  const C = (h) => new THREE.Color(h);
  const read = (c) => ({ bg: C(c.bg), idle: C(c.idle), thinking: C(c.thinking), ripple: C(c.ripple), done: C(c.done),
    accent: C(c.accent || c.thinking), accent2: C(c.accent2 || c.thinking) });
  let col = read(colors);

  // ---- light: key (warm, front, a little to one side), fill (cool, the other side, low), two rims from behind in
  // the palette's colours so the avatar's outline separates from the dark room, and soft light from everywhere.
  const key = new THREE.DirectionalLight(0xfff1e0, 2.3);
  key.position.set(1.4, 2.6, 2.8);
  const fill = new THREE.DirectionalLight(0xdfe9ff, 0.7);
  fill.position.set(-2.2, 1.0, 1.8);
  const rimA = new THREE.DirectionalLight(0xffffff, 1.7);
  rimA.position.set(-1.8, 2.2, -2.4);
  const rimB = new THREE.DirectionalLight(0xffffff, 1.0);
  rimB.position.set(2.0, 1.4, -2.0);
  const sky = new THREE.HemisphereLight(0xffffff, 0x222222, 0.75);
  const ambient = new THREE.AmbientLight(0xffffff, 0.45);
  scene.add(key, fill, rimA, rimB, sky, ambient);

  // ---- backdrop: the palette's background, lifted a little towards the accent at the horizon
  const backdrop = document.createElement("canvas");
  backdrop.width = 4; backdrop.height = 256;
  const backdropTex = new THREE.CanvasTexture(backdrop);
  backdropTex.colorSpace = THREE.SRGBColorSpace;
  scene.background = backdropTex;

  // ---- the floor under the avatar: a soft pool of light and a contact shadow, so the feet sit on something
  function radialTexture(stops) {
    const cv = document.createElement("canvas");
    cv.width = cv.height = 128;
    const g = cv.getContext("2d"), grad = g.createRadialGradient(64, 64, 0, 64, 64, 64);
    for (const [at, a] of stops) grad.addColorStop(at, `rgba(255,255,255,${a})`);
    g.fillStyle = grad;
    g.fillRect(0, 0, 128, 128);
    return new THREE.CanvasTexture(cv);
  }
  const pool = new THREE.Mesh(new THREE.CircleGeometry(1.5, 48), new THREE.MeshBasicMaterial({
    map: radialTexture([[0, 0.5], [0.35, 0.2], [1, 0]]), transparent: true, depthWrite: false, blending: THREE.AdditiveBlending }));
  pool.rotation.x = -Math.PI / 2;
  pool.position.y = 0.003;
  const shadow = new THREE.Mesh(new THREE.CircleGeometry(0.42, 32), new THREE.MeshBasicMaterial({
    map: radialTexture([[0, 0.75], [0.5, 0.4], [1, 0]]), color: 0x000000, transparent: true, depthWrite: false }));
  shadow.rotation.x = -Math.PI / 2;
  shadow.position.y = 0.006;
  shadow.visible = false;
  scene.add(pool, shadow);

  function applyLight() {
    const g = backdrop.getContext("2d"), grad = g.createLinearGradient(0, 0, 0, 256);
    const hex = (c) => `#${c.getHexString()}`;
    grad.addColorStop(0, hex(col.bg.clone().multiplyScalar(0.75)));
    grad.addColorStop(0.55, hex(col.bg.clone().lerp(col.accent, 0.1)));
    grad.addColorStop(0.72, hex(col.bg.clone().lerp(col.accent, 0.04)));
    grad.addColorStop(1, hex(col.bg));
    g.fillStyle = grad;
    g.fillRect(0, 0, 4, 256);
    backdropTex.needsUpdate = true;
    rimA.color.copy(col.accent).lerp(C(0xffffff), 0.25);
    rimB.color.copy(col.accent2).lerp(C(0xffffff), 0.25);
    sky.color.copy(C(0xffffff)).lerp(col.accent, 0.12);
    sky.groundColor.copy(col.bg).lerp(col.accent, 0.25);
    pool.material.color.copy(col.accent).multiplyScalar(0.32);
  }
  applyLight();

  // ---- the floor grid: one flat circular shader plane
  const gridUniforms = {
    uTime: { value: 0 }, uBaseColor: { value: col.idle.clone() }, uRippleColor: { value: col.ripple.clone() },
    uRippleProgress: { value: -1 }, uThinking: { value: 0 }, uThinkingColor: { value: col.thinking.clone() },
  };
  const gridMaterial = new THREE.ShaderMaterial({
    uniforms: gridUniforms, transparent: true, depthWrite: false, side: THREE.DoubleSide,
    vertexShader: `
      varying vec2 vUv;
      void main() { vUv = uv; gl_Position = projectionMatrix * modelViewMatrix * vec4(position, 1.0); }`,
    fragmentShader: `
      uniform float uTime; uniform vec3 uBaseColor; uniform vec3 uRippleColor; uniform float uRippleProgress;
      uniform float uThinking; uniform vec3 uThinkingColor; varying vec2 vUv;
      void main() {
        vec2 centered = vUv - 0.5;
        float dist = length(centered) * 2.0;
        vec2 gridUv = centered * 16.0;
        vec2 gridFrac = fract(gridUv);
        vec2 lineDist = min(gridFrac, 1.0 - gridFrac);
        float line = 1.0 - smoothstep(0.0, 0.06, min(lineDist.x, lineDist.y));
        float edgeFade = 1.0 - smoothstep(0.7, 1.0, dist);
        float alpha = line * edgeFade * 0.7;
        vec3 color = mix(uBaseColor, uBaseColor * 2.2, line);
        if (uThinking > 0.001) {
          float wave = sin(dist * 10.0 - uTime * 1.8) * 0.5 + 0.5;
          color = mix(color, uThinkingColor, uThinking * wave);
          alpha = max(alpha, wave * 0.4 * uThinking * edgeFade);
        }
        if (uRippleProgress >= 0.0) {
          float ringDist = abs(dist - uRippleProgress);
          float ring = (1.0 - smoothstep(0.0, 0.12, ringDist)) * (1.0 - uRippleProgress);
          color = mix(color, uRippleColor, ring);
          alpha = max(alpha, ring * 0.9);
        }
        gl_FragColor = vec4(color, alpha);
      }`,
  });
  const grid = new THREE.Mesh(new THREE.CircleGeometry(GRID_RADIUS, 96), gridMaterial);
  grid.rotation.x = -Math.PI / 2;
  scene.add(grid);

  // ---- the visualizer ring (individual meshes: per-bar colour stays possible)
  const slots = Array.from({ length: VIS_BAR_COUNT }, (_, i) => i / VIS_BAR_COUNT);
  const barGeo = new THREE.BoxGeometry(0.05, 1, 0.05);
  const bars = slots.map(() => {
    const m = new THREE.Mesh(barGeo, new THREE.MeshBasicMaterial({ color: col.idle, transparent: true, opacity: 0.85,
      blending: THREE.AdditiveBlending, depthWrite: false }));
    scene.add(m);
    return m;
  });
  function setBar(i, h) {
    const a = slots[i] * Math.PI * 2;
    bars[i].position.set(Math.cos(a) * VIS_RADIUS, h / 2, Math.sin(a) * VIS_RADIUS);
    bars[i].scale.y = Math.max(h, 0.001);
  }

  // ---- state
  let state = "idle", thinkingBlend = 0, rippleColor = null, rippleStart = 0;
  const clock = new THREE.Clock();
  let freq = null;
  const visColor = new THREE.Color();

  // ---- the avatar (optional)
  let vrm = null, collision = null, motion = null, bodyHeight = 1.5, motionCfg = null;
  async function loadAvatar(blobUrl) {
    removeAvatar();
    if (!blobUrl) return;
    const [{ GLTFLoader }, { VRMLoaderPlugin, VRMUtils }] = await Promise.all([
      import("three/addons/loaders/GLTFLoader.js"), import("@pixiv/three-vrm")]);
    const loader = new GLTFLoader();
    loader.register((parser) => new VRMLoaderPlugin(parser));
    const gltf = await loader.loadAsync(blobUrl);
    vrm = gltf.userData.vrm;
    if (!vrm) throw new Error("that file has no VRM data");
    VRMUtils.removeUnnecessaryVertices?.(gltf.scene);
    VRMUtils.rotateVRM0?.(vrm);
    // Relaxed arms instead of a T-pose. Any VRM can be loaded here, slim or broad, so the arms aren't hung at
    // one fixed angle: they are aimed a little into the body and the collision pass (body_collision.js,
    // sized from this model's own meshes) brings them out until they rest against it.
    collision = createBodyCollision({ THREE, getBone: (n) => vrm.humanoid.getNormalizedBoneNode(n), body: measureBody(THREE, vrm) });
    relaxArms();
    scene.add(vrm.scene);
    vrm.scene.updateMatrixWorld(true);
    const headBone = vrm.humanoid.getNormalizedBoneNode("head");
    bodyHeight = headBone ? headBone.getWorldPosition(new THREE.Vector3()).y + 0.17 : 1.5;
    motion = createAvatarMotion({ THREE, vrm, scene, camera, armDown: ARM_DOWN, elbowBend: ELBOW_BEND });
    motion.setState(state);
    if (motionCfg) motion.configure(motionCfg);
    shadow.visible = true;
    frameCamera();
  }
  // The arms' resting aim, set afresh every frame before the collision pass corrects it: upper arms almost
  // straight down (about 8 degrees inside vertical), elbows a touch bent, so the hands come to rest on the thighs.
  const ARM_DOWN = 1.43, ELBOW_BEND = 0.22;
  function relaxArms() {
    const hum = vrm?.humanoid;
    for (const [side, s] of [["left", -1], ["right", 1]]) {
      const upper = hum?.getNormalizedBoneNode(`${side}UpperArm`), lower = hum?.getNormalizedBoneNode(`${side}LowerArm`);
      if (upper) upper.rotation.set(0, 0, s * ARM_DOWN);
      if (lower) lower.rotation.set(0, s * ELBOW_BEND, 0);
    }
  }
  function removeAvatar() {
    collision = null;
    motion?.dispose();
    motion = null;
    shadow.visible = false;
    if (!vrm) return;
    scene.remove(vrm.scene);
    vrm.scene.traverse((o) => { o.geometry?.dispose?.(); });
    vrm = null;
    frameCamera();
  }
  const restPosition = new THREE.Vector3();
  let screenDistance = 1;
  // ---- the orbit camera. "home" is the framing: the whole body when the panel is tall enough to show it at a fair
  // size, otherwise from above the knees up, wide enough for the arms either way. The camera eases towards `goal`,
  // which the pointer moves; reset (double-click, the button, or drifting back after a while) sets goal = home.
  const TALL_PANEL = 430;
  const RETURN_AFTER_MS = 25000;
  const home = { target: new THREE.Vector3(0, 0.35, 0), radius: 6.4, theta: 0, phi: Math.PI / 2 - 0.2 };
  const cur = { target: new THREE.Vector3(), radius: 1, theta: 0, phi: Math.PI / 2 };
  const goal = { target: new THREE.Vector3(), radius: 1, theta: 0, phi: Math.PI / 2 };
  const copyOrbit = (to, from) => { to.target.copy(from.target); to.radius = from.radius; to.theta = from.theta; to.phi = from.phi; };
  let custom = false, panned = false, curInit = false, lastTouch = -1e9, dragging = false;
  const resetBtn = canvas.parentElement?.querySelector(".cam-reset");
  const sph = new THREE.Vector3();

  function frameCamera() {
    if (vrm) {
      const top = bodyHeight * 1.05, bottom = canvas.clientHeight >= TALL_PANEL ? -0.04 : bodyHeight * 0.3;
      const half = (top - bottom) / 2, tan = Math.tan(THREE.MathUtils.degToRad(camera.fov / 2));
      const dist = Math.max(half / tan, 0.48 / (tan * Math.max(0.3, camera.aspect)));
      home.target.set(0, (top + bottom) / 2, 0);
      home.radius = Math.hypot(dist, dist * 0.035);
      home.phi = Math.acos((dist * 0.035) / home.radius);
    } else {
      home.target.set(0, 0.35, 0);
      home.radius = Math.hypot(1.55, 6.4);
      home.phi = Math.acos(1.55 / home.radius);
    }
    home.theta = 0;
    if (!custom) copyOrbit(goal, home);
    if (!curInit) { copyOrbit(cur, home); curInit = true; }
    placeCamera();
  }

  function placeCamera() {
    const sp = Math.sin(cur.phi);
    sph.set(cur.radius * sp * Math.sin(cur.theta), cur.radius * Math.cos(cur.phi), cur.radius * sp * Math.cos(cur.theta));
    camera.position.copy(cur.target).add(sph);
    camera.lookAt(cur.target);
    restPosition.copy(camera.position);
    screenDistance = cur.radius * SCREEN_PLANE;
  }

  function resetOrbit(now = false) {
    custom = false;
    panned = false;
    copyOrbit(goal, home);
    if (now) copyOrbit(cur, home);
    if (resetBtn) resetBtn.hidden = true;
  }

  function touched() {
    lastTouch = performance.now();
    if (!custom) { custom = true; if (resetBtn) resetBtn.hidden = false; }
  }

  const wrapAngle = (a) => Math.atan2(Math.sin(a), Math.cos(a));
  const orbitMoving = () => dragging || Math.abs(cur.radius - goal.radius) > 1e-3 || Math.abs(wrapAngle(cur.theta - goal.theta)) > 1e-3
    || Math.abs(cur.phi - goal.phi) > 1e-3 || cur.target.distanceToSquared(goal.target) > 1e-6;

  function updateOrbit(dt) {
    if (custom && opts.autoReturn && !dragging && performance.now() - lastTouch > RETURN_AFTER_MS) resetOrbit();
    const k = 1 - Math.exp(-dt * (dragging ? 14 : 5));
    cur.radius += (goal.radius - cur.radius) * k;
    cur.theta += wrapAngle(goal.theta - cur.theta) * k;
    cur.phi += (goal.phi - cur.phi) * k;
    cur.target.lerp(goal.target, k);
    placeCamera();
  }

  // close in and the view rises to the face; back out and it settles on the framing again
  function followZoom() {
    if (panned || !vrm) return;
    const near = THREE.MathUtils.clamp((home.radius * 0.9 - goal.radius) / (home.radius * 0.45), 0, 1);
    goal.target.set(home.target.x, THREE.MathUtils.lerp(home.target.y, bodyHeight * 0.92, near), home.target.z);
  }
  const limits = () => ({ min: Math.max(0.35, bodyHeight * 0.3), max: home.radius * 2.6 });

  // ---- pointer input: one pointer orbits (or pans with the right button / Shift), two pointers pinch to zoom
  const pointers = new Map();
  let mode = null, pinchStart = 0, pinchRadius = 0;
  canvas.addEventListener("contextmenu", (e) => e.preventDefault());
  canvas.addEventListener("pointerdown", (e) => {
    if (!opts.orbit) return;
    canvas.setPointerCapture(e.pointerId);
    pointers.set(e.pointerId, { x: e.clientX, y: e.clientY });
    if (pointers.size === 2) {
      const [a, b] = [...pointers.values()];
      mode = "pinch"; pinchStart = Math.hypot(a.x - b.x, a.y - b.y) || 1; pinchRadius = goal.radius;
    } else mode = e.button === 2 || e.button === 1 || e.shiftKey ? "pan" : "orbit";
    dragging = true;
    canvas.classList.add("dragging");
  });
  canvas.addEventListener("pointermove", (e) => {
    const p = pointers.get(e.pointerId);
    if (!p || !mode) return;
    const dx = e.clientX - p.x, dy = e.clientY - p.y;
    p.x = e.clientX; p.y = e.clientY;
    if (mode === "pinch" && pointers.size >= 2) {
      const [a, b] = [...pointers.values()];
      const { min, max } = limits();
      goal.radius = THREE.MathUtils.clamp(pinchRadius * pinchStart / (Math.hypot(a.x - b.x, a.y - b.y) || 1), min, max);
      followZoom();
    } else if (mode === "orbit") {
      goal.theta -= dx * 0.008;
      goal.phi = THREE.MathUtils.clamp(goal.phi - dy * 0.006, 0.35, 1.85);
    } else if (mode === "pan") {
      const s = cur.radius * 0.0016;
      const right = new THREE.Vector3().setFromMatrixColumn(camera.matrix, 0);
      const up = new THREE.Vector3().setFromMatrixColumn(camera.matrix, 1);
      goal.target.addScaledVector(right, -dx * s).addScaledVector(up, dy * s);
      // keep the view near the avatar: no losing them off into the dark
      const lim = Math.max(1, bodyHeight * 0.8);
      goal.target.x = THREE.MathUtils.clamp(goal.target.x, -lim, lim);
      goal.target.y = THREE.MathUtils.clamp(goal.target.y, 0, bodyHeight * 1.3);
      goal.target.z = THREE.MathUtils.clamp(goal.target.z, -lim, lim);
      panned = true;
    }
    if (dx || dy) touched();
  });
  const release = (e) => {
    pointers.delete(e.pointerId);
    if (pointers.size === 0) { mode = null; dragging = false; canvas.classList.remove("dragging"); }
    else if (pointers.size === 1) mode = "orbit";
  };
  canvas.addEventListener("pointerup", release);
  canvas.addEventListener("pointercancel", release);
  canvas.addEventListener("wheel", (e) => {
    if (!opts.orbit) return;
    e.preventDefault();
    const { min, max } = limits();
    goal.radius = THREE.MathUtils.clamp(goal.radius * Math.exp(e.deltaY * 0.0012), min, max);
    followZoom();
    touched();
  }, { passive: false });
  canvas.addEventListener("dblclick", () => resetOrbit());
  resetBtn?.addEventListener("click", () => resetOrbit());
  frameCamera();

  // ---- parallax: the canvas is a window into the room. The eye moves but keeps facing the same way, and the frustum
  // shears so its edges stay on the window's edges -- at rest that is exactly the normal view.
  const headTarget = new THREE.Vector3(), head = new THREE.Vector3(), eyeOffset = new THREE.Vector3();
  const headMoving = () => head.distanceToSquared(headTarget) > 1e-6;
  function applyParallax(delta) {
    head.lerp(headTarget, Math.min(1, delta * HEAD_SMOOTHING));
    eyeOffset.copy(head).multiplyScalar(screenDistance).applyQuaternion(camera.quaternion);
    camera.position.copy(restPosition).add(eyeOffset);
    const depth = screenDistance * (1 + head.z);
    const near = camera.near, scale = near / depth;
    const top = screenDistance * Math.tan(THREE.MathUtils.degToRad(camera.fov / 2)), right = top * camera.aspect;
    const eyeX = head.x * screenDistance, eyeY = head.y * screenDistance;
    camera.projectionMatrix.makePerspective((-right - eyeX) * scale, (right - eyeX) * scale,
      (top - eyeY) * scale, (-top - eyeY) * scale, near, camera.far);
    camera.projectionMatrixInverse.copy(camera.projectionMatrix).invert();
  }

  let binHz = 187.5;
  function voiceLevel() {
    const an = getAnalyser();
    if (!an) return 0;
    if (!freq || freq.length !== an.frequencyBinCount) freq = new Uint8Array(an.frequencyBinCount);
    an.getByteFrequencyData(freq);
    binHz = an.context.sampleRate / an.fftSize;
    let s = 0;
    const n = Math.floor(freq.length * 0.4);
    for (let i = 0; i < n; i++) s += freq[i];
    return Math.min(1, (s / Math.max(1, n)) / 140);
  }

  function resize() {
    const w = canvas.clientWidth, h = canvas.clientHeight;
    if (!w || !h) return;
    renderer.setSize(w, h, false);
    camera.aspect = w / h;
    camera.updateProjectionMatrix();
    frameCamera();
  }
  new ResizeObserver(resize).observe(canvas);

  let level = 0, stopped = false, lastRender = 0;
  function frame(now) {
    if (stopped) return;
    requestAnimationFrame(frame);
    if (document.hidden || !canvas.clientWidth) return;
    // full rate while anything moves; the idle rate otherwise (the avatar still breathes and blinks at 20-30 fps)
    const active = getAnalyser() || rippleColor || orbitMoving() || headMoving() || motion?.busy || state !== "idle";
    if (!active && now - lastRender < 1000 / opts.fpsIdle - 2) return;
    lastRender = now;
    const delta = Math.min(0.1, clock.getDelta());
    const time = clock.elapsedTime;
    gridUniforms.uTime.value = time;
    thinkingBlend += ((state !== "idle" ? 1 : 0) - thinkingBlend) * Math.min(1, delta * 3);
    gridUniforms.uThinking.value = thinkingBlend;
    if (rippleColor) {
      const p = (time - rippleStart) / RIPPLE_DURATION;
      if (p >= 1) { rippleColor = null; gridUniforms.uRippleProgress.value = -1; }
      else { gridUniforms.uRippleColor.value.copy(rippleColor); gridUniforms.uRippleProgress.value = p; }
    }
    // the ring
    const an = getAnalyser();
    if (an) {
      if (!freq || freq.length !== an.frequencyBinCount) freq = new Uint8Array(an.frequencyBinCount);
      an.getByteFrequencyData(freq);
    }
    for (let i = 0; i < VIS_BAR_COUNT; i++) {
      let h;
      if (an) {
        const bin = Math.floor((i / VIS_BAR_COUNT) * freq.length * 0.6);
        h = VIS_BASE_HEIGHT + Math.pow(freq[bin] / 255, 2.5) * VIS_MAX_AMPLITUDE;
      } else {
        h = VIS_BASE_HEIGHT + (Math.sin(time * 1.2 + slots[i] * 3) * 0.5 + 0.5) * 0.02;
      }
      setBar(i, h);
    }
    visColor.copy(col.idle).lerp(col.thinking, thinkingBlend);
    if (rippleColor) {
      const p = (time - rippleStart) / RIPPLE_DURATION;
      if (p < 1) visColor.lerp(rippleColor, (1 - p) * 0.85);
    }
    for (const b of bars) b.material.color.copy(visColor);
    // the avatar: avatar_motion.js poses it for what the agent is doing, then the arms come out of the body
    if (vrm) {
      level += ((an ? voiceLevel() : 0) - level) * Math.min(1, delta * 18);
      motion?.update(delta, { level, freq: an ? freq : null, binHz, replying: state === "replying" });
      collision?.resolve({ dt: delta });
      vrm.update(delta);
    }
    updateOrbit(delta);
    applyParallax(delta);
    renderer.render(scene, camera);
  }
  resize();
  requestAnimationFrame(frame);

  return {
    // idle | thinking | working | waiting | replying
    setState(s) { state = s; motion?.setState(s); },
    // what the voice is about to say and how long it lasts (null when it stops): gestures are timed to the words
    speak(text, duration) { motion?.speak(text, duration); },
    configure({ camera: cam = {}, motion: mot = {}, performance: perf = {} } = {}) {
      opts.orbit = cam.orbit !== false;
      opts.autoReturn = cam.auto_return !== false;
      opts.fpsIdle = Math.max(10, Math.min(60, +perf.fps_idle || 30));
      const ratio = Math.max(0.75, Math.min(2, +perf.pixel_ratio || 1.5));
      if (ratio !== opts.pixelRatio) { opts.pixelRatio = ratio; renderer.setPixelRatio(Math.min(window.devicePixelRatio, ratio)); resize(); }
      motionCfg = { energy: mot.energy, gestures: mot.gestures, idle_life: mot.idle_life };
      motion?.configure(motionCfg);
      if (!opts.orbit) resetOrbit(true);
    },
    ripple(kind = "ripple") { rippleColor = (col[kind] || col.ripple).clone(); rippleStart = clock.elapsedTime; },
    // a one-off reaction from the avatar: "done" (a nod and a smile), "error" (a wince), "notice"
    react(kind) { motion?.react(kind); },
    setColors(c) {
      col = read(c);
      applyLight();
      gridUniforms.uBaseColor.value.copy(col.idle);
      gridUniforms.uThinkingColor.value.copy(col.thinking);
    },
    setHead({ x, y, z } = { x: 0, y: 0, z: 0 }) {
      const clamp = THREE.MathUtils.clamp;
      headTarget.set(clamp(x, -HEAD_LIMIT, HEAD_LIMIT), clamp(y, -HEAD_LIMIT, HEAD_LIMIT), clamp(z, -0.5, 1));
    },
    loadAvatar, removeAvatar, voiceLevel: () => level || voiceLevel(),
    destroy() { stopped = true; renderer.dispose(); },
  };
}
