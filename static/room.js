// The room: a circular floor grid and a ring of audio-visualizer bars, with the optional VRM avatar standing in
// the middle under a small studio's worth of light.
//   grid    dull idle colour; a slow sine wave rolls outward while thinking; a ripple flashes out from the
//           centre when something happens (a tool runs); a green ripple when a reply has finished
//   ring    48 bars, height from what's actually playing (the voice through the analyser); gentle sway when quiet
//   light   two styles (Settings -> Avatar -> Lighting). "room" is Lumi's main view: one key whose strength,
//           colour and direction are settings, an ambient, and a sky/ground fill -- no tone mapping, the model's own
//           toon shading. "portrait" is Lumi's home screen: a warm key, a faint fill, a cool rim, deepened toon
//           shade and neutral tone mapping. Shadows optional; eye / outfit glow for VRMs patched with
//           tools/vrm_glow (as in Lumi). A backdrop that glows a little at the horizon
//   look    "anime" (default): toon_look.js draws the avatar with a HoYo-style toon shader in place of the model's
//           MToon (lighter on phones); "model" keeps the model's own shading
//   avatar  framed to fit the panel (from the knees up when the panel is short); how the avatar moves is
//           avatar_anim.js (premade clips with a few procedural touches on top)
//   camera  an orbit camera: drag to go round, scroll (or pinch) to zoom, right-drag or Shift-drag to move the view,
//           double-click to put it back; it can drift back to the front by itself after a while
//   speed   renders at the display's rate while anything moves (voice, gestures, the camera, a ripple) and at a
//           lower rate (Settings -> Avatar -> Smoothness) while nothing much is happening; nothing while hidden.
//           Switched off with the top bar's Character button, the loop stops altogether (setActive)
// Every colour comes from the palette (palettes.roomColors).

import * as THREE from "three";
import { createAvatarAnimator } from "./avatar_anim.js";
import { createFace, vowelFeatures } from "./face.js";
import { createEyeAim, aimEyes, resetEyeAim } from "./eye_aim.js";
import { createToonLook } from "./toon_look.js";
import { startHeadTracking, createParallaxView } from "./headtrack.js";
import { api } from "./api.js";

const GRID_RADIUS = 2.6;
const RIPPLE_DURATION = 1.4;
const VIS_BAR_COUNT = 48;
const VIS_RADIUS = 2.55;
const VIS_BASE_HEIGHT = 0.03;
const VIS_MAX_AMPLITUDE = 0.9;

export function createRoom(canvas, { colors, getAnalyser }) {
  const renderer = new THREE.WebGLRenderer({ canvas, antialias: true, alpha: false, powerPreference: "low-power" });
  const opts = { orbit: true, autoReturn: true, fpsIdle: 30, fpsActive: 60, pixelRatio: 1.5 };
  renderer.setPixelRatio(Math.min(window.devicePixelRatio, opts.pixelRatio));
  renderer.outputColorSpace = THREE.SRGBColorSpace;
  // one soft shadow map, redrawn only on every other rendered frame (and not at all while nothing is drawn)
  renderer.shadowMap.enabled = true;
  renderer.shadowMap.type = THREE.PCFSoftShadowMap;
  renderer.shadowMap.autoUpdate = false;
  const scene = new THREE.Scene();
  const camera = new THREE.PerspectiveCamera(30, 1, 0.1, 40);
  // full colour at the room light's default strength (1.5); an opaque canvas, so it can bloom
  const look = createToonLook(renderer, { keyRef: 1.5 / Math.PI, bloom: true });

  const C = (h) => new THREE.Color(h);
  const read = (c) => ({ bg: C(c.bg), idle: C(c.idle), thinking: C(c.thinking), ripple: C(c.ripple), done: C(c.done),
    accent: C(c.accent || c.thinking), accent2: C(c.accent2 || c.thinking) });
  let col = read(colors);

  // ---- light. Directions are fixed to the avatar's front (they face the camera's home), so orbiting shows them.
  const key = new THREE.DirectionalLight(0xffffff, 1.5);
  const fill = new THREE.DirectionalLight(0xcfe2ff, 0);
  const rim = new THREE.DirectionalLight(0x9fd4ff, 0);
  const ambient = new THREE.AmbientLight(0xffffff, 0);
  const sky = new THREE.HemisphereLight(0xffffff, 0x222222, 0.5);
  // Lumi's home screen portrait light (app.js applyHomeLighting), with its numbers
  const PORTRAIT = { key: 2.4, keyColor: 0xfff3e6, fill: 0.25, rim: 0.8, ambient: 0.3, ambientColor: 0xdde6ff, sky: 0.3, skyColor: 0xd6e4ff, ground: 0x15181f };
  const KEY_DIR = new THREE.Vector3(-0.55, 0.62, 0.78).normalize();
  const FILL_DIR = new THREE.Vector3(0.8, 0.1, 0.6).normalize();
  const RIM_DIR = new THREE.Vector3(0.6, 0.75, -0.9).normalize();
  const lightAt = new THREE.Vector3(0, 0.9, 0);
  const place = (l, dir, dist) => { l.target.position.copy(lightAt); l.position.copy(lightAt).addScaledVector(dir, dist); };
  for (const [l, dir, dist] of [[key, KEY_DIR, 4], [fill, FILL_DIR, 1], [rim, RIM_DIR, 1]]) {
    place(l, dir, dist);
    scene.add(l, l.target);
  }
  // the key's shadow: its camera tightened to the avatar's footprint so the map's pixels aren't spent on empty room
  key.castShadow = true;
  key.shadow.mapSize.set(1024, 1024);
  Object.assign(key.shadow.camera, { near: 0.5, far: 9, left: -1.6, right: 1.6, top: 1.6, bottom: -1.6 });
  key.shadow.camera.updateProjectionMatrix();
  key.shadow.bias = -0.002;
  key.shadow.normalBias = 0.02;
  key.shadow.radius = 2;
  scene.add(ambient, sky);
  // the defaults are the values Lumi's user tuned in Lumi's Settings -> Lighting (custom light on)
  const LIGHT_DEFAULTS = { style: "room", intensity: 1.5, color: "#ffffff", azimuth: 45, elevation: 35, ambient: 0, shadows: true, eye_glow: 1, outfit_glow: 1,
    look: "anime", look_quality: "auto" };
  let lighting = { ...LIGHT_DEFAULTS };
  const keyDir = new THREE.Vector3();
  function applyLighting() {
    const L = lighting;
    if (L.style === "portrait") {
      key.intensity = PORTRAIT.key; key.color.set(PORTRAIT.keyColor); place(key, KEY_DIR, 4);
      fill.intensity = PORTRAIT.fill; rim.intensity = PORTRAIT.rim;
      ambient.intensity = PORTRAIT.ambient; ambient.color.set(PORTRAIT.ambientColor);
      sky.intensity = PORTRAIT.sky; sky.color.set(PORTRAIT.skyColor); sky.groundColor.set(PORTRAIT.ground);
      renderer.toneMapping = THREE.NeutralToneMapping;   // as Lumi's home: light outfits keep their shading
    } else {
      // Lumi's main view with custom light (applyLightingSettings / setLightDirection): azimuth from the right, round
      // towards the front; height above the horizon
      const az = THREE.MathUtils.degToRad(+L.azimuth || 0), el = THREE.MathUtils.degToRad(+L.elevation || 0);
      keyDir.set(Math.cos(el) * Math.cos(az), Math.sin(el), Math.cos(el) * Math.sin(az));
      key.intensity = +L.intensity; key.color.set(L.color || "#ffffff"); place(key, keyDir, 4);
      fill.intensity = 0; rim.intensity = 0;
      ambient.intensity = +L.ambient; ambient.color.set("#ffffff");
      sky.intensity = 0.5; sky.color.copy(key.color); sky.groundColor.set("#222222");
      renderer.toneMapping = THREE.NoToneMapping;
    }
    look.setEnabled(L.look !== "model");
    look.setQuality(L.look_quality);
    const shadows = L.shadows !== false;
    if (renderer.shadowMap.enabled !== shadows) {
      renderer.shadowMap.enabled = shadows;
      scene.traverse((o) => { for (const m of [].concat(o.material || [])) m.needsUpdate = true; });   // recompile with/without shadows
    }
    shadow.visible = shadows && !!vrm;
    if (vrm) { applyShading(vrm); applyGlow(vrm); }
    renderer.shadowMap.needsUpdate = true;
  }

  // ---- backdrop: the palette's background, lifted a little towards the accent at the horizon
  const backdrop = document.createElement("canvas");
  backdrop.width = 4; backdrop.height = 256;
  const backdropTex = new THREE.CanvasTexture(backdrop);
  backdropTex.colorSpace = THREE.SRGBColorSpace;
  scene.background = backdropTex;

  // ---- the floor takes the avatar's shadow: an invisible plane that only shows where a shadow falls (as in Lumi)
  const shadow = new THREE.Mesh(new THREE.CircleGeometry(GRID_RADIUS, 96), new THREE.ShadowMaterial({ opacity: 0.35 }));
  shadow.rotation.x = -Math.PI / 2;
  shadow.position.y = 0.001;
  shadow.receiveShadow = true;
  shadow.visible = false;
  scene.add(shadow);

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
  let td = null;   // the analyser's time-domain data (voiceLevel's RMS)
  let freqDb = null;   // the same analyser's frequency data in dB (for face.js's vowel shaping)
  const visColor = new THREE.Color();

  // ---- the avatar (optional)
  let vrm = null, motion = null, bodyHeight = 1.5, motionCfg = null, disposeVRM = null;
  // the face (face.js): moods, blinks, brows, eye life -- and the eyes' aim in the world (eye_aim.js), aimed
  // after the animator's head work. Both stay null when the face can't drive them.
  let face = null, eyeAim = null;
  const gaze = { point: null, yawLimit: 5, pitchLimit: 3.5, lag: 0.001 };   // eye_aim: where the eyes hold while she looks at the camera
  let eyePitch = 0;   // the last frame's eye pitch (bone degrees), for the lids to follow
  // Cursor tracking (Lumi's): her eyes follow the pointer anywhere on the page, in the room canvas's own
  // normalized coords (0..1, y down). The rect is cached, not read per move (getBoundingClientRect forces a
  // synchronous layout reflow, and mousemove fires far above 60/s). Touch and a pointer that leaves the page
  // switch it off -- she looks straight ahead again rather than staring at where it exited.
  const cursor = { x: 0.5, y: 0.5, active: false, at: 0 };
  let canvasRect = null;
  const cursorClamp01 = (v) => Math.min(1, Math.max(0, v));
  window.addEventListener("pointermove", (e) => {
    if (e.pointerType === "touch") return;
    if (!canvasRect || !canvasRect.width || !canvasRect.height) canvasRect = canvas.getBoundingClientRect();
    const rect = canvasRect;
    if (!rect || !rect.width || !rect.height) return;
    cursor.x = cursorClamp01((e.clientX - rect.left) / rect.width);
    cursor.y = cursorClamp01((e.clientY - rect.top) / rect.height);
    cursor.active = true;
    cursor.at = performance.now();
  }, { passive: true });
  document.addEventListener("mouseout", (e) => { if (!e.relatedTarget && !e.toElement) cursor.active = false; });
  window.addEventListener("blur", () => { cursor.active = false; });
  // The view swings around her head as the viewer moves their own head (headtrack.js): she holds still on
  // screen and the room turns behind her. Off every load; the camera only runs while it is on.
  const parallaxFocus = new THREE.Vector3();
  const parallaxView = createParallaxView(camera, () => {
    const head = vrm?.scene.visible && vrm.humanoid?.getNormalizedBoneNode("head");
    return head ? head.getWorldPosition(parallaxFocus) : goal.target;
  });
  let headTracking = null;
  // something that takes over the avatar's motion (Lumi's own body, lumi_link.js): wrap(base) -> an animator
  let motionWrap = null, baseMotion = null;
  function wrapMotion() {
    if (!baseMotion) return;
    motion = motionWrap ? motionWrap({ THREE, vrm, motion: baseMotion }) : baseMotion;
  }
  async function loadAvatar(blobUrl) {
    removeAvatar();
    shadeOrig.clear();
    if (!blobUrl) return;
    const [{ GLTFLoader }, { VRMLoaderPlugin, VRMUtils }, { bindPartMorphs }] = await Promise.all([
      import("three/addons/loaders/GLTFLoader.js"), import("@pixiv/three-vrm"), import("./face.js")]);
    disposeVRM = VRMUtils.deepDispose;
    const loader = new GLTFLoader();
    loader.register((parser) => new VRMLoaderPlugin(parser));
    const gltf = await loader.loadAsync(blobUrl);
    vrm = gltf.userData.vrm;
    if (!vrm) throw new Error("that file has no VRM data");
    // the part morphs must be registered before any morph-combining step folds the meshes down
    bindPartMorphs(vrm);
    VRMUtils.removeUnnecessaryVertices?.(gltf.scene);
    VRMUtils.combineSkeletons?.(gltf.scene);
    VRMUtils.rotateVRM0?.(vrm);
    vrm.scene.traverse((o) => {
      if (o.isMesh) { o.frustumCulled = false; o.castShadow = true; o.receiveShadow = true; }
    });
    addEyeGlow(vrm);
    scene.add(vrm.scene);
    look.attach(vrm);
    vrm.scene.updateMatrixWorld(true);
    const headBone = vrm.humanoid.getNormalizedBoneNode("head");
    bodyHeight = headBone ? headBone.getWorldPosition(new THREE.Vector3()).y + 0.17 : 1.5;
    // The eyes are aimed by eye_aim.js at the end of the frame (aimEyes), not by three-vrm's lookAt:
    // its range map shrinks the gaze, and written inside vrm.update() after the aim it would override the
    // counter-rotation that keeps her gaze put while her head moves (the eyes riding the head instead).
    if (vrm.lookAt) { vrm.lookAt.autoUpdate = false; vrm.lookAt.target = null; }
    try { face = createFace({ vrm }); } catch (e) { face = null; console.warn("face:", e); }
    try { eyeAim = createEyeAim(); } catch (e) { eyeAim = null; console.warn("eye aim:", e); }
    baseMotion = createAvatarAnimator({ THREE, vrm, camera, api, gaze });
    baseMotion.setState(state);
    if (motionCfg) baseMotion.configure(motionCfg);
    wrapMotion();
    applyLighting();
    frameCamera();
  }
  // The portrait style (Lumi's home screen) deepens the toon shade of hair and clothes a little: most VRMs are made
  // with very soft shading (the shaded side only 10-15% darker). Skin, face and eyes keep the model's own. The room
  // style keeps every material as the model made it.
  const SHADE_DEPTH = 0.82, SHADE_KEEP = /skin|face|eye|mouth|brow|lash|teeth|tongue/i;
  const shadeOrig = new Map();
  function applyShading(v) {
    const k = lighting.style === "portrait" && lighting.look === "model" ? SHADE_DEPTH : 1;   // the anime look has its own
    v.scene.traverse((o) => {
      for (const m of [].concat(o.material || [])) {
        const shade = m.shadeColorFactor ?? m.uniforms?.shadeColorFactor?.value;
        if (!shade?.isColor || SHADE_KEEP.test(m.name || "")) continue;
        if (!shadeOrig.has(m)) shadeOrig.set(m, shade.clone());
        shade.copy(shadeOrig.get(m)).multiplyScalar(k);
      }
    });
  }
  // Eye / outfit glow (Lumi's Settings -> Lighting). Only VRMs patched with tools/vrm_glow have it: an emissive iris
  // (scaled, plus a soft halo sprite on each eye) and clothing materials (_CLOTH) with an emissive map.
  const EYE_GLOW_SIZE = 0.075, EYE_GLOW_OPACITY = 0.7, EYE_GLOW_FORWARD = 0.02, EYE_EMISSION_GAIN = 3, OUTFIT_EMISSION_GAIN = 2;
  let glowFound = { eye: false, outfit: false };
  function applyGlow(v) {
    const found = { eye: false, outfit: false };
    const eye = Math.max(0, +lighting.eye_glow || 0), outfit = Math.max(0, +lighting.outfit_glow || 0);
    v.scene.traverse((o) => {
      if (o.isSprite && o.name === "eyeGlowHalo") { o.visible = eye > 0; o.material.opacity = Math.min(1, EYE_GLOW_OPACITY * eye); return; }
      if (!o.isMesh) return;
      for (const m of [].concat(o.material || [])) {
        if (!m || m.emissiveIntensity === undefined) continue;
        if (m.name?.includes("EyeIris") && m.emissiveMap) { m.emissiveIntensity = eye * EYE_EMISSION_GAIN; found.eye = true; }
        else if (m.name?.includes("_CLOTH") && m.emissiveMap) { m.emissiveIntensity = outfit * OUTFIT_EMISSION_GAIN; found.outfit = true; }
      }
    });
    glowFound = found;
  }
  function irisGlowColor(mat) {
    try {
      const img = mat.map?.image; if (!img) return null;
      const c = document.createElement("canvas"); c.width = c.height = 32;
      const g = c.getContext("2d", { willReadFrequently: true }); g.drawImage(img, 0, 0, 32, 32);
      const px = g.getImageData(0, 0, 32, 32).data; let r = 0, gr = 0, b = 0, n = 0;
      for (let i = 0; i < px.length; i += 4) {
        if (px[i + 3] < 128) continue;
        if (Math.max(px[i], px[i + 1], px[i + 2]) < 60) continue;   // skip the pupil and the dark ring
        r += px[i]; gr += px[i + 1]; b += px[i + 2]; n++;
      }
      if (!n) return null;
      const col = new THREE.Color(r / n / 255, gr / n / 255, b / n / 255), hsl = {};
      col.getHSL(hsl); col.setHSL(hsl.h, Math.min(1, hsl.s * 1.2 + 0.1), Math.max(0.5, hsl.l));
      return col;
    } catch { return null; }
  }
  // Lumi's addEyeGlow: a halo sprite on each eye bone, at the middle of that eye's iris vertices
  function addEyeGlow(v) {
    let irisMesh = null, iris = null;
    v.scene.traverse((o) => {
      if (!o.isMesh) return;
      for (const m of [].concat(o.material)) {
        if (m?.name?.includes("EyeIris") && m.emissive && (m.emissive.r + m.emissive.g + m.emissive.b) > 0) { irisMesh = o; iris = m; }
      }
    });
    if (!iris) return;
    const bones = ["leftEye", "rightEye"].map((n) => v.humanoid?.getNormalizedBoneNode(n)).filter(Boolean);
    if (bones.length < 2) return;
    v.scene.updateMatrixWorld(true);
    irisMesh.skeleton?.update();
    const bw = bones.map((b) => b.getWorldPosition(new THREE.Vector3()));
    const sums = bones.map(() => new THREE.Vector3()), counts = bones.map(() => 0), p = new THREE.Vector3();
    const geo = irisMesh.geometry, index = geo.index, mats = [].concat(irisMesh.material), used = new Set();
    for (const grp of geo.groups) {
      if (mats[grp.materialIndex] !== iris) continue;
      for (let i = grp.start; i < grp.start + grp.count; i++) used.add(index ? index.getX(i) : i);
    }
    for (const i of used) {
      if (irisMesh.isSkinnedMesh) irisMesh.getVertexPosition(i, p); else p.fromBufferAttribute(geo.attributes.position, i);
      p.applyMatrix4(irisMesh.matrixWorld);
      const k = p.distanceToSquared(bw[0]) <= p.distanceToSquared(bw[1]) ? 0 : 1;
      sums[k].add(p); counts[k]++;
    }
    const color = irisGlowColor(iris) || new THREE.Color(0.3, 0.7, 1);
    const cv = document.createElement("canvas"); cv.width = cv.height = 128;
    const g = cv.getContext("2d"), grad = g.createRadialGradient(64, 64, 0, 64, 64, 64);
    grad.addColorStop(0, "rgba(255,255,255,0.9)"); grad.addColorStop(0.25, "rgba(255,255,255,0.45)");
    grad.addColorStop(0.6, "rgba(255,255,255,0.12)"); grad.addColorStop(1, "rgba(255,255,255,0)");
    g.fillStyle = grad; g.fillRect(0, 0, 128, 128);
    const tex = new THREE.CanvasTexture(cv); tex.colorSpace = THREE.SRGBColorSpace;
    bones.forEach((bone, k) => {
      if (!counts[k]) return;
      const sp = new THREE.Sprite(new THREE.SpriteMaterial({ map: tex, color, transparent: true, opacity: EYE_GLOW_OPACITY,
        blending: THREE.NormalBlending, depthWrite: false, depthTest: true }));   // normal blend: additive just whitens pale skin
      sp.name = "eyeGlowHalo"; sp.scale.setScalar(EYE_GLOW_SIZE); sp.renderOrder = 10;
      sp.position.copy(bone.worldToLocal(sums[k].divideScalar(counts[k]))); sp.position.z += EYE_GLOW_FORWARD;
      bone.add(sp);
    });
  }
  // Everything the model put on the GPU goes with it: geometry, materials and textures. (Only the geometry used to be
  // freed, and the avatar was loaded again on every settings change: its textures piled up into gigabytes.)
  function removeAvatar() {
    motion?.dispose();
    motion = null;
    baseMotion = null;
    shadow.visible = false;
    if (!vrm) return;
    face = null; eyeAim = null; eyePitch = 0;
    gaze.point = null;
    scene.remove(vrm.scene);
    look.detach(vrm);
    if (disposeVRM) disposeVRM(vrm.scene);
    else vrm.scene.traverse((o) => {
      o.geometry?.dispose?.();
      for (const m of [].concat(o.material || [])) { for (const v of Object.values(m)) if (v?.isTexture) v.dispose(); m.dispose?.(); }
    });
    vrm = null;
    renderer.renderLists.dispose();
    frameCamera();
  }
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

  let binHz = 187.5;
  function voiceLevel() {
    const an = getAnalyser();
    if (!an) return 0;
    // the analyser's default smoothing (0.8) keeps energy alive well past the end of a word, which is why the
    // mouth never shut between words; the mouth needs the true envelope, the visualizer bars don't mind
    if (an.smoothingTimeConstant > 0.5) an.smoothingTimeConstant = 0.45;
    // Lumi's level: time-domain RMS * 6 (app.js _rmsOf). face.js's vowel medians and emphasis thresholds were
    // calibrated on it; a spectral-band average reads different and the shapes drift off.
    if (!td || td.length !== an.fftSize) td = new Uint8Array(an.fftSize);
    an.getByteTimeDomainData(td);
    let sum = 0;
    for (let i = 0; i < td.length; i++) { const v = (td[i] - 128) / 128; sum += v * v; }
    return Math.min(1, Math.sqrt(sum / td.length) * 6);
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

  let level = 0, stopped = false, shown = true, raf = 0, lastRender = 0, shadowFlip = false;
  function frame(now) {
    if (stopped || !shown) return;
    raf = requestAnimationFrame(frame);
    if (document.hidden || !canvas.clientWidth) return;
    // the moving rate while anything moves (speech, a gesture, the camera, a ripple); the idle rate otherwise (the avatar
    // still breathes and blinks at 20-30 fps). Never the display's own rate: each frame the window shows costs the GPU a
    // whole-window redraw, and at 144 Hz that redraw alone was half of what the character cost (more than the 3D itself)
    const active = getAnalyser() || rippleColor || orbitMoving() || motion?.busy;
    if (now - lastRender < 1000 / (active ? opts.fpsActive : opts.fpsIdle) - 2) return;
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
      // Where she looks (Lumi's updateIdleLook, simplified to the states this window has). Talking: head and
      // eyes on the camera. Thinking, not speaking: the eyes drop away (eye_life's think mode) and the head
      // follows a little. Otherwise: the cursor when it is fresh and moving, the camera between times. The
      // head itself stays the animator's business; the eyes are aimed at the end of the frame (eye_aim).
      const cursorFresh = cursor.active && performance.now() - cursor.at < 4000;
      let gazeMode = "rest";
      if (an) {
        gaze.point = null;                       // eyes on the camera, held while her head moves
        gaze.yawLimit = 5; gaze.pitchLimit = 3.5; gaze.lag = 0.001;
        gazeMode = "contact";
      } else if (state === "thinking" || state === "working" || state === "waiting") {
        gaze.point = null;                       // nowhere in particular: the look-away is the face's eye life
        gaze.yawLimit = 5; gaze.pitchLimit = 3.5; gaze.lag = 0.001;
        gazeMode = "think";
      } else if (cursorFresh) {
        gaze.point = null;
        gaze.cursorNdc = cursor;                 // eye_aim: soft on-screen mapping, smoothed once
        gaze.yawLimit = 7; gaze.pitchLimit = 5;
        gazeMode = "busy";
      } else {
        gaze.point = null;
        gaze.yawLimit = 5; gaze.pitchLimit = 3.5; gaze.lag = 0.001;
        gazeMode = "rest";
      }
      // the face rides the voice's vowel shape (the analyser's frequency data, in dB, for the front/round guess)
      let vowel = null;
      if (an) {
        if (!freqDb || freqDb.length !== an.frequencyBinCount) freqDb = new Float32Array(an.frequencyBinCount);
        vowel = vowelFeatures(an);   // null without an analyser; the smoothing is its own
      }
      // the face first: its eye life produces this frame's look-away, which the head follows a little
      face?.update(delta, { mouth: level, vowel, speaking: !!an, gazeMode, eyePitch });
      motion?.update(delta, { level, speaking: !!an, gazeMode, eyes: face?.eyes ?? null });
      // the eyes hold their point while the head moves (the last thing that touches them)
      if (face && eyeAim) {
        aimEyes(vrm, eyeAim, gaze, face.eyes, delta, motion?.added);
        eyePitch = eyeAim.pitch;
      } else eyePitch = face?.eyes.pitch || 0;
      vrm.update(delta);
    }
    updateOrbit(delta);
    if (vrm && (shadowFlip = !shadowFlip)) renderer.shadowMap.needsUpdate = true;
    parallaxView.render(() => look.draw(camera, () => renderer.render(scene, camera)));
  }
  resize();
  raf = requestAnimationFrame(frame);

  // The room switched off or back on. Off: no frames are scheduled at all; the model stays loaded.
  function setActive(on) {
    if (on === shown) return;
    shown = on;
    cancelAnimationFrame(raf);
    // level: the mind map reads voiceLevel(), which would otherwise keep the last frame's
    level = 0;
    rippleColor = null;
    gridUniforms.uRippleProgress.value = -1;
    if (!on) return;
    renderer.shadowMap.needsUpdate = true;
    raf = requestAnimationFrame(frame);
  }

  return {
    // idle | thinking | working | waiting | replying
    setState(s) { state = s; motion?.setState(s); },
    // what the voice is about to say and how long it lasts (null when it stops): gestures are timed to the words
    // (one-off gestures asked for while switched off are dropped, not saved up for later)
    speak(text, duration) { if (shown || !text) motion?.speak(text, duration); },
    configure({ camera: cam = {}, motion: mot = {}, performance: perf = {} } = {}) {
      opts.orbit = cam.orbit !== false;
      opts.autoReturn = cam.auto_return !== false;
      opts.fpsIdle = Math.max(10, Math.min(60, +perf.fps_idle || 30));
      opts.fpsActive = Math.max(opts.fpsIdle, Math.min(240, +perf.fps_active || 60));
      const ratio = Math.max(0.75, Math.min(2, +perf.pixel_ratio || 1.5));
      if (ratio !== opts.pixelRatio) { opts.pixelRatio = ratio; renderer.setPixelRatio(Math.min(window.devicePixelRatio, ratio)); resize(); }
      motionCfg = { energy: mot.energy, gestures: mot.gestures, idle_life: mot.idle_life };
      motion?.configure(motionCfg);
      if (!opts.orbit) resetOrbit(true);
    },
    // Settings -> Avatar -> Lighting (also a live preview while a slider moves)
    setLighting(l = {}) { lighting = { ...LIGHT_DEFAULTS, ...l }; applyLighting(); },
    // does this avatar have glowing eyes / lit trim for the glow sliders to change?
    glowFound: () => ({ ...glowFound }),
    ripple(kind = "ripple") { if (!shown) return; rippleColor = (col[kind] || col.ripple).clone(); rippleStart = clock.elapsedTime; },
    // a one-off reaction from the avatar: "done" (a nod and a smile), "error" (a wince), "notice"
    react(kind) { if (shown) motion?.react(kind); },
    setColors(c) {
      col = read(c);
      applyLight();
      gridUniforms.uBaseColor.value.copy(col.idle);
      gridUniforms.uThinkingColor.value.copy(col.thinking);
    },
    setMotionWrap(fn) { if (fn === motionWrap) return; motionWrap = fn; if (vrm) vrm.scene.visible = true; wrapMotion(); },
    setActive, loadAvatar, removeAvatar, voiceLevel: () => level || voiceLevel(),
    // the face for the console (and checks): mood, sentence accents, eye life; setGazePoint aims the eyes somewhere
    get face() { return face; },
    get eyes() { return face?.eyes ?? null; },
    setGazePoint(p) { gaze.point = p || null; if (eyeAim) resetEyeAim(eyeAim); },
    // Depth (head tracking): the camera swings the view around her as the viewer moves their own head.
    // The video never leaves this device. Returns false when the camera can't run, with the reason.
    async toggleDepth() {
      if (headTracking) { headTracking.stop(); headTracking = null; parallaxView.setHead(); return true; }
      if (!navigator.mediaDevices?.getUserMedia) return "needs an HTTPS address -- this page was opened over plain HTTP";
      try {
        headTracking = await startHeadTracking({
          onHead: (h) => parallaxView.setHead(h),
          onLost: () => parallaxView.setHead(),
          onError: (e) => { headTracking = null; parallaxView.setHead(); throw new Error(e); },
        });
        return true;
      } catch (e) { headTracking = null; return e?.name === "NotAllowedError" ? "camera blocked -- allow it for this site" : `camera error: ${e?.message || e}`; }
    },
    get gazeMode() { return face?.gazeMode ?? null; },
    destroy() { stopped = true; removeAvatar(); look.dispose(); renderer.dispose(); },
  };
}
