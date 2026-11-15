// The room: Lumi's default no-environment look -- the circular floor grid and the ring of audio-visualizer bars --
// ported from Lumi's app.js ("Environment: floor grid + circular audio-visualizer wall"), with the optional VRM
// avatar standing in the middle. Same behaviour as Lumi's:
//   grid   dull idle colour; a slow sine wave rolls outward while thinking; a ripple flashes out from the
//          centre when something happens (a tool runs); a green ripple when a reply has finished
//   ring   48 bars, height from what's actually playing (the voice through the analyser); gentle sway when quiet
// Colours come from the palette (palettes.roomColors) instead of Lumi's fixed grey/blue/gold/green.

import * as THREE from "three";
import { createBodyCollision, measureBody } from "./body_collision.js";

const GRID_RADIUS = 2.6;
const RIPPLE_DURATION = 1.4;
const VIS_BAR_COUNT = 48;
const VIS_RADIUS = 2.55;
const VIS_BASE_HEIGHT = 0.03;
const VIS_MAX_AMPLITUDE = 0.9;
const SCREEN_PLANE = 0.8;       // where the "glass" sits, as a fraction of the way to the subject: Lumi stands just behind it
const HEAD_SMOOTHING = 14;      // how quickly the view follows the head (per second)
const HEAD_LIMIT = 0.6;         // furthest the eye may leave its resting spot, as a fraction of the viewing distance

export function createRoom(canvas, { colors, getAnalyser }) {
  const renderer = new THREE.WebGLRenderer({ canvas, antialias: true, alpha: false, powerPreference: "low-power" });
  renderer.setPixelRatio(Math.min(window.devicePixelRatio, 2));
  renderer.outputColorSpace = THREE.SRGBColorSpace;
  const scene = new THREE.Scene();
  const camera = new THREE.PerspectiveCamera(30, 1, 0.1, 40);
  const light = new THREE.DirectionalLight(0xffffff, Math.PI);
  light.position.set(1, 2, 2);
  scene.add(light, new THREE.AmbientLight(0xffffff, 0.6), new THREE.HemisphereLight(0xffffff, 0x333333, 0.5));

  const C = (h) => new THREE.Color(h);
  let col = { bg: C(colors.bg), idle: C(colors.idle), thinking: C(colors.thinking), ripple: C(colors.ripple), done: C(colors.done) };
  scene.background = col.bg;

  // ---- the floor grid: one flat circular shader plane (Lumi's, unchanged)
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

  // ---- the visualizer ring (individual meshes, as in Lumi: per-bar colour stays possible)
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
  let vrm = null, collision = null, mixerT = 0, blinkAt = 2, blinkT = -1;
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
    if (!vrm) return;
    scene.remove(vrm.scene);
    vrm.scene.traverse((o) => { o.geometry?.dispose?.(); });
    vrm = null;
    frameCamera();
  }
  const restPosition = new THREE.Vector3();
  let screenDistance = 1;
  function frameCamera() {
    if (vrm) { camera.position.set(0, 1.35, 3.1); camera.lookAt(0, 1.0, 0); }
    else { camera.position.set(0, 1.9, 6.4); camera.lookAt(0, 0.35, 0); }
    restPosition.copy(camera.position);
    screenDistance = camera.position.distanceTo(vrm ? new THREE.Vector3(0, 1, 0) : new THREE.Vector3(0, 0.35, 0)) * SCREEN_PLANE;
  }
  frameCamera();

  // ---- parallax: the canvas is a window into the room. The eye moves but keeps facing the same way, and the frustum
  // shears so its edges stay on the window's edges -- at rest that is exactly the normal view.
  const headTarget = new THREE.Vector3(), head = new THREE.Vector3(), eyeOffset = new THREE.Vector3();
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

  function voiceLevel() {
    const an = getAnalyser();
    if (!an) return 0;
    if (!freq || freq.length !== an.frequencyBinCount) freq = new Uint8Array(an.frequencyBinCount);
    an.getByteFrequencyData(freq);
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
  }
  new ResizeObserver(resize).observe(canvas);

  let level = 0, stopped = false;
  function frame() {
    if (stopped) return;
    requestAnimationFrame(frame);
    if (document.hidden || !canvas.clientWidth) return;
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
    // the avatar: breathing, a little sway, blinking, lips from the voice
    if (vrm) {
      mixerT += delta;
      const hum = vrm.humanoid;
      const chest = hum.getNormalizedBoneNode("chest") || hum.getNormalizedBoneNode("spine");
      if (chest) chest.rotation.x = Math.sin(mixerT * 1.6) * 0.02;
      const head = hum.getNormalizedBoneNode("head");
      if (head) { head.rotation.y = Math.sin(mixerT * 0.4) * 0.08; head.rotation.x = Math.sin(mixerT * 0.33) * 0.03 + thinkingBlend * 0.05; }
      level += ((an ? voiceLevel() : 0) - level) * Math.min(1, delta * 18);
      const em = vrm.expressionManager;
      if (em) {
        em.setValue("aa", Math.min(1, level * 1.4));
        if (blinkT < 0 && mixerT > blinkAt) blinkT = 0;
        if (blinkT >= 0) {
          blinkT += delta;
          em.setValue("blink", Math.sin(Math.min(1, blinkT / 0.16) * Math.PI));
          if (blinkT > 0.16) { blinkT = -1; blinkAt = mixerT + 2 + Math.random() * 4; em.setValue("blink", 0); }
        }
      }
      // arms: the resting aim, then out of the body (it breathes and sways, so this is solved every frame)
      relaxArms();
      collision?.resolve({ dt: delta });
      vrm.update(delta);
    }
    applyParallax(delta);
    renderer.render(scene, camera);
  }
  resize();
  requestAnimationFrame(frame);

  return {
    setState(s) { state = s; },
    ripple(kind = "ripple") { rippleColor = (col[kind] || col.ripple).clone(); rippleStart = clock.elapsedTime; },
    setColors(c) {
      col = { bg: C(c.bg), idle: C(c.idle), thinking: C(c.thinking), ripple: C(c.ripple), done: C(c.done) };
      scene.background = col.bg;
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
