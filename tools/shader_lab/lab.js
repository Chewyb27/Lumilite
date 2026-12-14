// Shader lab: one VRM, four looks.
//   A  Original MToon (as the model was authored)
//   B  MToon tuned: only VRM MToon settings + baked face normals, so it would export as a plain VRM
//   C  Ramp toon: our own shader, three-band ramp with warm shadows and outlines
//   D  HoYo-style: C + face shadow from the head shape, hair angel ring, depth rim, toon metal, bloom
import * as THREE from "three";
import { GLTFLoader } from "three/addons/loaders/GLTFLoader.js";
import { OrbitControls } from "three/addons/controls/OrbitControls.js";
import { VRMLoaderPlugin, VRMUtils } from "@pixiv/three-vrm";

const $ = (id) => document.getElementById(id);
const view = $("view"), status = $("status");

// ---------------------------------------------------------------- parameters (sliders write here)
const P = {
  az: 45, el: 35, spin: false, keyI: 1.5, roomAmb: 0, animate: true, talk: false, halos: false,
  faceOn: true, ringOn: true, rimOn: true, metalOn: true, outlineOn: true, bloomOn: true,
  band1: 0.02, band2: -0.45, soft: 0.03, warm: 0.65, depth: 0.92, amb: 0.18,
  faceBlend: 1.0, faceFlat: 0.85,
  ringPos: 0.42, ringWidth: 0.07, ringStrength: 0.45, ringFreq: 260,
  rimWidth: 3.5, rimStrength: 0.45, outlinePx: 1.9, outlineDark: 0.32,
  bloomStrength: 0.6, bloomThreshold: 1.02,
  // E
  aoOn: true, hairShOn: true, specOn: true,
  exposure: 1.0, crisp: 0.8, aoRadius: 0.035, aoStrength: 0.55, hairShPx: 18, specStr: 0.55, specExp: 60, specShift: 0.15,
  strandAxis: false, sss: 0.6, giLift: 0.35, sat: 1.1, contrast: 0.25, skinLit: 0.18, hairShade: 0.8,
};
const PRESETS = [
  { id: "A", name: "A · Original MToon", note: "the model exactly as authored" },
  { id: "B", name: "B · MToon tuned", note: "plain VRM settings only: exports anywhere" },
  { id: "C", name: "C · Ramp toon", note: "own shader: 3-band warm ramp + outlines" },
  { id: "D", name: "D · HoYo-style", note: "C + face shadow, angel ring, rim, metal, bloom" },
  { id: "E", name: "E · HoYo v2", note: "D + own character light, contact shadows, hair shadow on face, strand highlights, grade" },
];
const FEATURES_FOR = { C: { faceOn: false, ringOn: false, rimOn: false, metalOn: false, outlineOn: true, bloomOn: false },
                       D: { faceOn: true, ringOn: true, rimOn: true, metalOn: true, outlineOn: true, bloomOn: true },
                       E: { faceOn: true, ringOn: false, rimOn: true, metalOn: true, outlineOn: true, bloomOn: true, aoOn: true, hairShOn: true, specOn: true } };
let preset = "D";

// ---------------------------------------------------------------- renderer, scene, camera
const renderer = new THREE.WebGLRenderer({ antialias: true });
renderer.setPixelRatio(Math.min(devicePixelRatio, 2));
renderer.outputColorSpace = THREE.SRGBColorSpace;
renderer.toneMapping = THREE.NoToneMapping;
view.appendChild(renderer.domElement);

const scene = new THREE.Scene();
// ---------------------------------------------------------------- environments
// "room" and "portrait" copy Lumilite's static/room.js exactly: the same lights, numbers, shadow map, backdrop (Midnight
// palette, the default), floor grid, visualizer ring, tone mapping and eye/outfit glow. "lab" is the bright test light.
const MIDNIGHT = { bg: "#080b10", text: "#e6edf3", accent: "#42bbff" };
const labBg = (() => {
  const c = document.createElement("canvas"); c.width = 4; c.height = 256;
  const g = c.getContext("2d"), gr = g.createLinearGradient(0, 0, 0, 256);
  gr.addColorStop(0, "#c9d3ea"); gr.addColorStop(0.6, "#e9e4ef"); gr.addColorStop(1, "#d9d2e3");
  g.fillStyle = gr; g.fillRect(0, 0, 4, 256);
  const t = new THREE.CanvasTexture(c); t.colorSpace = THREE.SRGBColorSpace; return t;
})();
const roomBg = (() => {           // room.js applyLight(): bg darkened at the top, lifted toward the accent at the horizon
  const c = document.createElement("canvas"); c.width = 4; c.height = 256;
  const g = c.getContext("2d"), gr = g.createLinearGradient(0, 0, 0, 256);
  const bg = new THREE.Color(MIDNIGHT.bg), ac = new THREE.Color(MIDNIGHT.accent), hex = (x) => `#${x.getHexString()}`;
  gr.addColorStop(0, hex(bg.clone().multiplyScalar(0.75))); gr.addColorStop(0.55, hex(bg.clone().lerp(ac, 0.1)));
  gr.addColorStop(0.72, hex(bg.clone().lerp(ac, 0.04))); gr.addColorStop(1, hex(bg));
  g.fillStyle = gr; g.fillRect(0, 0, 4, 256);
  const t = new THREE.CanvasTexture(c); t.colorSpace = THREE.SRGBColorSpace; return t;
})();
scene.background = roomBg;
const camera = new THREE.PerspectiveCamera(30, 1, 0.05, 40);
const controls = new OrbitControls(camera, renderer.domElement);
controls.enableDamping = true;

const key = new THREE.DirectionalLight(0xffffff, 1.5);
const fill = new THREE.DirectionalLight(0xcfe2ff, 0);
const rimL = new THREE.DirectionalLight(0x9fd4ff, 0);
const ambientLight = new THREE.AmbientLight(0xffffff, 0);
const sky = new THREE.HemisphereLight(0xffffff, 0x222222, 0.5);
const PORTRAIT = { key: 2.4, keyColor: 0xfff3e6, fill: 0.25, rim: 0.8, ambient: 0.3, ambientColor: 0xdde6ff, sky: 0.3, skyColor: 0xd6e4ff, ground: 0x15181f };
const KEY_DIR = new THREE.Vector3(-0.55, 0.62, 0.78).normalize();
const FILL_DIR = new THREE.Vector3(0.8, 0.1, 0.6).normalize();
const RIM_DIR = new THREE.Vector3(0.6, 0.75, -0.9).normalize();
const lightAt = new THREE.Vector3(0, 0.9, 0);
const place = (l, dir, dist) => { l.target.position.copy(lightAt); l.position.copy(lightAt).addScaledVector(dir, dist); };
for (const [l, dir, dist] of [[key, KEY_DIR, 4], [fill, FILL_DIR, 1], [rimL, RIM_DIR, 1]]) { place(l, dir, dist); scene.add(l, l.target); }
key.castShadow = true;
key.shadow.mapSize.set(1024, 1024);
Object.assign(key.shadow.camera, { near: 0.5, far: 9, left: -1.6, right: 1.6, top: 1.6, bottom: -1.6 });
key.shadow.camera.updateProjectionMatrix();
key.shadow.bias = -0.002; key.shadow.normalBias = 0.02; key.shadow.radius = 2;
scene.add(ambientLight, sky);
renderer.shadowMap.type = THREE.PCFSoftShadowMap;
renderer.shadowMap.autoUpdate = false;          // as room.js: redrawn when asked (once a frame), never by the hair-only pass

// the floor: shadow catcher, grid and visualizer ring (idle) from room.js
const GRID_RADIUS = 2.6;
const floorShadow = new THREE.Mesh(new THREE.CircleGeometry(GRID_RADIUS, 96), new THREE.ShadowMaterial({ opacity: 0.35 }));
floorShadow.rotation.x = -Math.PI / 2; floorShadow.position.y = 0.001; floorShadow.receiveShadow = true;
const idle = new THREE.Color(MIDNIGHT.bg).lerp(new THREE.Color(MIDNIGHT.text), 0.28);
const grid = new THREE.Mesh(new THREE.CircleGeometry(GRID_RADIUS, 96), new THREE.ShaderMaterial({
  uniforms: { uBaseColor: { value: idle } }, transparent: true, depthWrite: false, side: THREE.DoubleSide,
  vertexShader: `varying vec2 vUv; void main() { vUv = uv; gl_Position = projectionMatrix * modelViewMatrix * vec4(position, 1.0); }`,
  fragmentShader: `uniform vec3 uBaseColor; varying vec2 vUv;
    void main() { vec2 c = vUv - 0.5; float dist = length(c) * 2.0; vec2 f = fract(c * 16.0); vec2 ld = min(f, 1.0 - f);
      float line = 1.0 - smoothstep(0.0, 0.06, min(ld.x, ld.y)); float fade = 1.0 - smoothstep(0.7, 1.0, dist);
      gl_FragColor = vec4(mix(uBaseColor, uBaseColor * 2.2, line), line * fade * 0.7); }`,
}));
grid.rotation.x = -Math.PI / 2;
const ring = new THREE.Group();
{
  const barGeo = new THREE.BoxGeometry(0.05, 1, 0.05);
  for (let i = 0; i < 48; i++) {
    const a = i / 48 * Math.PI * 2, h = 0.03 + 0.05 * (0.5 + 0.5 * Math.sin(i * 1.7));
    const m = new THREE.Mesh(barGeo, new THREE.MeshBasicMaterial({ color: idle, transparent: true, opacity: 0.85, blending: THREE.AdditiveBlending, depthWrite: false }));
    m.position.set(Math.cos(a) * 2.55, h / 2, Math.sin(a) * 2.55); m.scale.y = h; ring.add(m);
  }
}
scene.add(floorShadow, grid, ring);
let env = "room";
const ENVS = { room: "Lumilite room (default light)", portrait: "Lumilite portrait (home)", lab: "Lab (bright)" };

// ---------------------------------------------------------------- shared uniforms for our own shaders
const G = {
  ambient: { value: P.amb },
  band1: { value: P.band1 }, band2: { value: P.band2 }, soft: { value: P.soft },
  warm: { value: P.warm }, depth: { value: P.depth },
  faceOn: { value: 1 }, faceBlend: { value: 1 }, faceFlat: { value: 0.85 },
  worldToFace: { value: new THREE.Matrix4() }, faceToWorld: { value: new THREE.Matrix3() },
  faceCenter: { value: new THREE.Vector3() }, faceRadii: { value: new THREE.Vector3(0.08, 0.1, 0.09) },
  ringOn: { value: 1 }, ringPos: { value: P.ringPos }, ringWidth: { value: P.ringWidth }, ringStrength: { value: P.ringStrength }, ringFreq: { value: P.ringFreq },
  rimOn: { value: 1 }, rimWidth: { value: P.rimWidth }, rimStrength: { value: P.rimStrength },
  depthTex: { value: null }, resolution: { value: new THREE.Vector2(1, 1) },
  camNear: { value: camera.near }, camFar: { value: camera.far },
  metalOn: { value: 1 }, matcap: { value: null },
  outlinePx: { value: P.outlinePx }, outlineDark: { value: P.outlineDark },
  v2: { value: 0 }, exposure: { value: 1 }, crisp: { value: 0.8 }, projY: { value: 1 },
  aoOn: { value: 1 }, aoRadius: { value: 0.035 }, aoStrength: { value: 0.55 },
  hairDepthTex: { value: null }, hairShOn: { value: 1 }, hairShPx: { value: 18 },
  specOn: { value: 1 }, specStr: { value: 0.55 }, specExp: { value: 60 }, specShift: { value: 0.15 }, strandAxis: { value: 0 },
  sss: { value: 0.6 }, giLift: { value: 0.35 }, skinLit: { value: 0.18 }, hairShade: { value: 0.8 },
};

// toon metal matcap: dark body, a hard bright band and a small hot spot
G.matcap.value = (() => {
  const s = 256, c = document.createElement("canvas"); c.width = c.height = s;
  const g = c.getContext("2d");
  const bg = g.createLinearGradient(0, 0, 0, s);
  bg.addColorStop(0, "#9aa3b8"); bg.addColorStop(0.42, "#3a3f50"); bg.addColorStop(0.62, "#1a1c25"); bg.addColorStop(1, "#4a5266");
  g.fillStyle = bg; g.fillRect(0, 0, s, s);
  g.fillStyle = "#f4f6ff"; g.beginPath(); g.ellipse(s * 0.5, s * 0.3, s * 0.36, s * 0.07, 0, 0, Math.PI * 2); g.fill();
  g.fillStyle = "#ffffff"; g.beginPath(); g.ellipse(s * 0.36, s * 0.27, s * 0.06, s * 0.035, -0.4, 0, Math.PI * 2); g.fill();
  const rim = g.createRadialGradient(s / 2, s / 2, s * 0.38, s / 2, s / 2, s * 0.5);
  rim.addColorStop(0, "rgba(255,255,255,0)"); rim.addColorStop(1, "rgba(200,215,255,0.65)");
  g.fillStyle = rim; g.fillRect(0, 0, s, s);
  const t = new THREE.CanvasTexture(c); t.colorSpace = THREE.SRGBColorSpace; return t;
})();

// ---------------------------------------------------------------- material classes
function classify(name = "") {
  if (/EyeIris|EyeHighlight|EyeWhite|FaceBrow|FaceEyelash|FaceEyeline|FaceMouth/i.test(name)) return "flat";
  if (/Face_00_SKIN/i.test(name)) return "face";
  if (/SKIN/i.test(name)) return "skin";
  if (/HAIR/i.test(name)) return "hair";
  if (/Silver|DarkMetal|Glass|Buckle/i.test(name)) return "metal";
  return "cloth";
}

const VERT_COMMON = /* glsl */`
#include <common>
#include <morphtarget_pars_vertex>
#include <skinning_pars_vertex>
`;
const VERT_SKIN = /* glsl */`
  #include <morphinstance_vertex>
  #include <beginnormal_vertex>
  #include <morphnormal_vertex>
  #include <skinbase_vertex>
  #include <skinnormal_vertex>
  #include <defaultnormal_vertex>
  #include <begin_vertex>
  #include <morphtarget_vertex>
  #include <skinning_vertex>
  #include <project_vertex>
`;

const TOON_VERT = /* glsl */`
${VERT_COMMON}
#include <shadowmap_pars_vertex>
varying vec2 vUv;
varying vec3 vNormalW;
varying vec3 vNormalV;
varying vec3 vViewPos;
#ifdef CLS_FACE
uniform mat4 worldToFace; uniform mat3 faceToWorld; uniform vec3 faceCenter; uniform vec3 faceRadii; uniform float faceFlat;
varying vec3 vFaceN;
#endif
void main() {
  vUv = uv;
${VERT_SKIN}
  vec4 wp = modelMatrix * vec4(transformed, 1.0);
  vNormalW = normalize(mat3(modelMatrix) * objectNormal);
  vNormalV = normalize(transformedNormal);
  vViewPos = mvPosition.xyz;
  #include <worldpos_vertex>
  #include <shadowmap_vertex>
#ifdef CLS_FACE
  vec3 p = (worldToFace * wp).xyz - faceCenter;
  vec3 n = p / (faceRadii * faceRadii);
  n.y *= (1.0 - faceFlat);
  vFaceN = normalize(faceToWorld * normalize(n));
#endif
}`;

const TOON_FRAG = /* glsl */`
#include <common>
#include <packing>
#include <lights_pars_begin>
#include <shadowmap_pars_fragment>
uniform sampler2D map; uniform vec3 baseColor; uniform float opacity; uniform float alphaCut;
uniform sampler2D shadeMap; uniform vec3 shadeColor; uniform float shift;
uniform float ambient;
uniform float band1; uniform float band2; uniform float soft; uniform float warm; uniform float depth;
uniform sampler2D emissiveMap; uniform vec3 emissive;
uniform float faceOn; uniform float faceBlend;
uniform float ringOn; uniform float ringPos; uniform float ringWidth; uniform float ringStrength; uniform float ringFreq;
uniform float rimOn; uniform float rimWidth; uniform float rimStrength; uniform sampler2D depthTex; uniform vec2 resolution;
uniform float camNear; uniform float camFar;
uniform float metalOn; uniform sampler2D matcap;
// E (v2)
uniform float v2; uniform float exposure; uniform float crisp; uniform float projY;
uniform float aoOn; uniform float aoRadius; uniform float aoStrength;
uniform sampler2D hairDepthTex; uniform float hairShOn; uniform float hairShPx;
uniform float specOn; uniform float specStr; uniform float specExp; uniform float specShift; uniform float strandAxis;
uniform float sss; uniform float giLift; uniform float skinLit; uniform float hairShade;
varying vec2 vUv; varying vec3 vNormalW; varying vec3 vNormalV; varying vec3 vViewPos;
float viewZAt(sampler2D t, vec2 uv) { return perspectiveDepthToViewZ(texture2D(t, uv).x, camNear, camFar); }
float hash12(vec2 p) { return fract(sin(dot(p, vec2(12.9898, 78.233))) * 43758.5453); }
#ifdef CLS_FACE
varying vec3 vFaceN;
#endif

vec3 hueWarm(vec3 c, float k) {          // shadow tint: pull toward a warm, more saturated version of the colour
  float l = dot(c, vec3(0.299, 0.587, 0.114));
  vec3 sat = mix(vec3(l), c, 1.35);
  vec3 warmT = sat * vec3(1.0, 0.80, 0.78);
  return mix(c, max(warmT, 0.0), k);
}

void main() {
  vec4 tex = texture2D(map, vUv);
  vec4 base = vec4(baseColor, opacity) * tex;
  if (base.a < alphaCut) discard;
  vec3 N = normalize(vNormalV);              // view space, like three's light directions
  if (!gl_FrontFacing) N = -N;
#ifdef CLS_FACE
  if (faceOn > 0.5) N = normalize(mix(N, normalize((viewMatrix * vec4(vFaceN, 0.0)).xyz), faceBlend));
#endif
  // the key light is directional light 0 (three puts shadow casters first); MToon divides light by PI, so do we
  vec3 L = vec3(0.0, 0.0, 1.0), keyCol = vec3(0.0); float shadow = 1.0;
#if NUM_DIR_LIGHTS > 0
  L = directionalLights[0].direction; keyCol = directionalLights[0].color * RECIPROCAL_PI;
  #if defined(USE_SHADOWMAP) && NUM_DIR_LIGHT_SHADOWS > 0
  if (receiveShadow) {
    DirectionalLightShadow ds = directionalLightShadows[0];
    shadow = getShadow(directionalShadowMap[0], ds.shadowMapSize, ds.shadowIntensity, ds.shadowBias, ds.shadowRadius, vDirectionalShadowCoord[0]);
  }
  #endif
#endif
  vec3 irr = ambientLightColor;
#if NUM_HEMI_LIGHTS > 0
  irr += getHemisphereLightIrradiance(hemisphereLights[0], N);
#endif
  irr *= RECIPROCAL_PI;
  vec2 suv = gl_FragCoord.xy / resolution;
  if (v2 > 0.5) {
    // HoYo-style: the character is lit on its own terms. The key's colour is kept, its strength is not: lit = full colour
    float km = max(keyCol.r, max(keyCol.g, keyCol.b));
    keyCol = (km > 1e-4 ? keyCol / km : vec3(1.0)) * exposure;
    shadow = mix(shadow, smoothstep(0.35, 0.65, shadow), crisp);
  }
  float ndl = dot(N, L);
  float s = ndl + shift;
  float ao = 0.0;
  if (v2 > 0.5 && aoOn > 0.5) {          // contact shadow from the depth prepass: what a painted lightmap would darken
    float myZ = vViewPos.z;
    float rpx = aoRadius * projY * 0.5 * resolution.y / max(-myZ, 0.1);
    for (int i = 0; i < 12; i++) {       // a fixed spiral: no per-pixel noise, so no grain on flat toon areas
      float fi = float(i);
      float ang = 0.4 + fi * 2.39996;
      float r = rpx * (0.25 + 0.75 * (fi + 0.5) / 12.0);
      float z = viewZAt(depthTex, suv + vec2(cos(ang), sin(ang)) * r / resolution);
      float dz = z - myZ;
      ao += smoothstep(0.004, 0.02, dz) * (1.0 - smoothstep(aoRadius * 1.5, aoRadius * 3.0, dz));
    }
    ao = smoothstep(0.28, 0.6, ao / 12.0);
    s -= ao * aoStrength;
  }
  float hairSh = 0.0;
#if defined(CLS_FACE) || defined(CLS_SKIN)
  if (v2 > 0.5 && hairShOn > 0.5) {      // hair shadow on skin: is hair between this point and the light, on screen?
    vec2 ld = L.xy; ld = length(ld) > 1e-3 ? normalize(ld) : vec2(0.0, 1.0);
    vec2 off = normalize(ld + vec2(0.0, 0.6)) * hairShPx / max(-vViewPos.z, 0.2) / resolution;
    float d = viewZAt(hairDepthTex, suv + off) - vViewPos.z;
    hairSh = smoothstep(0.002, 0.01, d) * (1.0 - smoothstep(0.08, 0.14, d));
  }
#endif
#if defined(CLS_SKIN)
  if (v2 > 0.5) s += skinLit;            // limbs stay mostly lit (HoYo paints this into the lightmap); hides noisy normals
#endif
  float sf = soft;
#if defined(CLS_SKIN)
  sf = soft * 2.5 + 0.03;                   // skin: wider edge, VRoid arm normals are noisy
#endif
  float t1 = smoothstep(band1 - sf, band1 + sf, s) * shadow * (1.0 - hairSh);
  float t2 = smoothstep(band2 - sf, band2 + sf, s) * mix(0.5, 1.0, shadow);

#ifdef HAS_SHADEMAP
  vec3 shadeBase = texture2D(shadeMap, vUv).rgb * shadeColor;
#else
  vec3 shadeBase = base.rgb * shadeColor;
#endif
  vec3 shade1 = hueWarm(shadeBase, warm) * depth;
  vec3 shade2 = hueWarm(shadeBase, min(1.0, warm * 1.3)) * depth * 0.78;
#if defined(CLS_FACE) || defined(CLS_SKIN)
  shade2 = shade1;                          // skin and face keep two tones only
#endif
#ifdef CLS_HAIR
  if (v2 > 0.5) { vec3 k = hairShade * vec3(0.93, 0.92, 1.0); shade1 *= k; shade2 *= k; }   // deeper, cooler hair shade
#endif
  shade1 = mix(shade1, base.rgb, ambient);
  shade2 = mix(shade2, base.rgb, ambient * 0.6);
  vec3 col = mix(shade2, shade1, t2);
  if (v2 > 0.5) col = mix(col, base.rgb, t1) * keyCol + base.rgb * irr * giLift;
  else col = mix(col, base.rgb, t1) * keyCol + base.rgb * irr;
#if defined(CLS_FACE) || defined(CLS_SKIN)
  if (v2 > 0.5) {                        // a warmer, redder line where skin turns from light to shade
    float band = clamp(t1 * (1.0 - t1) * 4.0, 0.0, 1.0);
    col = mix(col, col * vec3(1.12, 0.84, 0.8), band * sss);
  }
#endif
#if NUM_DIR_LIGHTS > 1
  for (int i = 1; i < NUM_DIR_LIGHTS; i++) {     // fill / rim lights: a soft wrap, no ramp
    float d = dot(N, directionalLights[i].direction);
    col += base.rgb * directionalLights[i].color * RECIPROCAL_PI * smoothstep(-0.1, 0.4, d);
  }
#endif

#ifdef CLS_FLAT
  col = base.rgb * (keyCol * mix(0.9, 1.0, t1) + irr);
#endif

#ifdef CLS_HAIR
  if (ringOn > 0.5) {
    vec3 nv = normalize(vNormalV);
    float band = 1.0 - smoothstep(0.0, ringWidth, abs(nv.y - ringPos));
    float facing = smoothstep(0.15, 0.55, nv.z);
    float st = 0.5 + 0.5 * sin(vUv.x * ringFreq + 3.0 * sin(vUv.x * ringFreq * 0.173));
    st = smoothstep(0.25, 0.85, st);
    float r = band * facing * st * mix(0.4, 1.0, t1);
    col += mix(base.rgb, vec3(1.0), 0.55) * r * ringStrength * min(1.2, max(keyCol.r, max(keyCol.g, keyCol.b)) * 1.3);
  }
#endif

#ifdef CLS_HAIR
  if (v2 > 0.5 && specOn > 0.5) {        // anisotropic toon highlight along the strands (tangent from the UVs)
    vec3 dpx = dFdx(vViewPos), dpy = dFdy(vViewPos);
    vec2 dux = dFdx(vUv), duy = dFdy(vUv);
    float det = dux.x * duy.y - dux.y * duy.x;
    vec3 Tu = (dpx * duy.y - dpy * dux.y) * sign(det);
    vec3 Tv = (dpy * dux.x - dpx * duy.x) * sign(det);
    vec3 T = strandAxis > 0.5 ? Tu : Tv;
    T = normalize(T - N * dot(N, T) + 1e-5);
    float jit = sin(vUv.x * ringFreq + 3.0 * sin(vUv.x * ringFreq * 0.173)) * 0.5 + (hash12(floor(vUv * vec2(ringFreq * 0.16, 1.0))) - 0.5) * 0.3;
    vec3 Ts = normalize(T + N * (specShift + jit * 0.25));
    vec3 V = normalize(-vViewPos);
    vec3 H = normalize(L + V);
    float th = dot(Ts, H);
    float sp = pow(max(0.0, sqrt(max(0.0, 1.0 - th * th))), specExp);
    sp = smoothstep(0.5, 0.62, sp) * smoothstep(-0.1, 0.35, ndl) * (1.0 - ao);
    col += mix(base.rgb, vec3(1.0), 0.55) * sp * specStr * max(keyCol.r, max(keyCol.g, keyCol.b));
  }
#endif

#ifdef CLS_METAL
  if (metalOn > 0.5) {
    vec3 nv = normalize(vNormalV);
    vec3 mc = texture2D(matcap, nv.xy * 0.48 + 0.5).rgb;
    float lvl = clamp(max(keyCol.r, max(keyCol.g, keyCol.b)) + max(irr.r, max(irr.g, irr.b)), 0.2, 1.2);
    col = mix(col, (base.rgb * mc * 1.5 + mc * 0.12) * lvl, 0.85);
  }
#endif

  if (rimOn > 0.5 && rimWidth > 0.0) {
    vec2 suv = gl_FragCoord.xy / resolution;
    float myZ = perspectiveDepthToViewZ(gl_FragCoord.z, camNear, camFar);
    vec3 nv = normalize(vNormalV);
    vec2 dir = normalize(nv.xy + 1e-5);
    float px = rimWidth * 1.6 / max(-myZ, 0.2);
    float d = texture2D(depthTex, suv + dir * px / resolution).x;
    float otherZ = perspectiveDepthToViewZ(d, camNear, camFar);
    float rim = step(0.06, myZ - otherZ);
    float side = mix(0.35, 1.0, smoothstep(-0.3, 0.4, ndl));
#ifdef CLS_FLAT
    rim = 0.0;
#endif
    float lvl = clamp(max(keyCol.r, max(keyCol.g, keyCol.b)) * 1.4, 0.25, 1.0);
    vec3 rc = clamp(mix(base.rgb, vec3(1.0), 0.35) * rim * rimStrength * side * lvl, 0.0, 1.0);
    col = 1.0 - (1.0 - min(col, vec3(1.0))) * (1.0 - rc);      // screen: brightens, never past white
  }

#ifdef HAS_EMISSIVE
  col += texture2D(emissiveMap, vUv).rgb * emissive;
#else
  col += emissive;
#endif
  gl_FragColor = vec4(col, base.a);
  #include <tonemapping_fragment>
  #include <colorspace_fragment>
}`;

const OUTLINE_VERT = /* glsl */`
${VERT_COMMON}
uniform float outlinePx; uniform float widthScale; uniform vec2 resolution;
varying vec2 vUv;
void main() {
  vUv = uv;
${VERT_SKIN}
  vec3 nv = normalize(transformedNormal);
  vec2 dir = normalize((projectionMatrix * vec4(nv, 0.0)).xy + 1e-6);
  float px = outlinePx * widthScale * clamp(1.4 / gl_Position.w, 0.35, 1.4);
  gl_Position.xy += dir * px * 2.0 / resolution * gl_Position.w;
}`;
const OUTLINE_FRAG = /* glsl */`
uniform sampler2D map; uniform vec3 baseColor; uniform float alphaCut; uniform float outlineDark; uniform float opacity;
varying vec2 vUv;
void main() {
  vec4 tex = texture2D(map, vUv);
  vec4 base = vec4(baseColor, opacity) * tex;
  if (base.a < alphaCut) discard;
  float l = dot(base.rgb, vec3(0.299, 0.587, 0.114));
  vec3 c = mix(vec3(l), base.rgb, 1.25) * vec3(0.9, 0.82, 1.0) * outlineDark;
  gl_FragColor = vec4(max(c, 0.0), 1.0);
  #include <tonemapping_fragment>
  #include <colorspace_fragment>
}`;

const WHITE = new THREE.DataTexture(new Uint8Array([255, 255, 255, 255]), 1, 1); WHITE.needsUpdate = true;

function makeToon(m, cls) {
  const defines = {};
  defines["CLS_" + cls.toUpperCase()] = 1;
  if (m.shadeMultiplyTexture) defines.HAS_SHADEMAP = 1;
  if (m.emissiveMap) defines.HAS_EMISSIVE = 1;
  const emiss = (m.emissive ? m.emissive.clone() : new THREE.Color(0, 0, 0)).multiplyScalar(m.emissiveIntensity ?? 1);
  const mat = new THREE.ShaderMaterial({
    name: m.name + " [toon]", defines,
    lights: true,
    uniforms: {
      ...THREE.UniformsUtils.merge([THREE.UniformsLib.lights]),
      ...G,
      map: { value: m.map || WHITE }, baseColor: { value: (m.color || new THREE.Color(1, 1, 1)).clone() },
      opacity: { value: m.opacity ?? 1 }, alphaCut: { value: m.alphaTest > 0 ? m.alphaTest : (m.transparent ? 0.001 : -1) },
      shadeMap: { value: m.shadeMultiplyTexture || WHITE },
      shadeColor: { value: (m.shadeColorFactor || new THREE.Color(0.8, 0.8, 0.8)).clone() },
      shift: { value: cls === "skin" || cls === "face" ? 0.0 : (m.shadingShiftFactor ?? 0) * 0.5 },
      emissiveMap: { value: m.emissiveMap || WHITE }, emissive: { value: emiss },
    },
    vertexShader: TOON_VERT, fragmentShader: TOON_FRAG,
    transparent: m.transparent, depthWrite: m.depthWrite, depthTest: m.depthTest, side: m.side,
  });
  mat.userData.cls = cls;
  mat.userData.baseEmissive = emiss.clone();
  mat.userData.src = m;
  if (m.map) mat.map = m.map;                       // the shadow pass cuts hair cards by these
  if (m.alphaTest > 0) mat.alphaTest = m.alphaTest;
  return mat;
}
function makeOutline(m) {
  const mat = new THREE.ShaderMaterial({
    name: m.name + " [outline]",
    uniforms: {
      map: { value: m.map || WHITE }, baseColor: { value: (m.color || new THREE.Color(1, 1, 1)).clone() },
      opacity: { value: 1 }, alphaCut: { value: m.alphaTest > 0 ? m.alphaTest : 0.5 },
      outlinePx: G.outlinePx, outlineDark: G.outlineDark, resolution: G.resolution,
      widthScale: { value: THREE.MathUtils.clamp((m.outlineWidthFactor || 0.0015) / 0.0015, 0.4, 1.4) },
    },
    vertexShader: OUTLINE_VERT, fragmentShader: OUTLINE_FRAG, side: THREE.BackSide,
  });
  mat.userData.isOutline = true;
  return mat;
}

// ---------------------------------------------------------------- load the model
let vrm = null, headBone = null, motion = null;
async function labApi(path, { method = "GET", body, raw = false } = {}) {
  const r = await fetch(path, { method, cache: "no-store", body: body === undefined ? undefined : JSON.stringify(body),
    headers: body === undefined ? {} : { "Content-Type": "application/json" } });
  if (raw) return r;
  let d = null; try { d = await r.json(); } catch { /* empty */ }
  if (!r.ok) throw new Error((d && (d.detail || d.error)) || `HTTP ${r.status}`);
  return d;
}
const meshes = [];             // { mesh, orig: material(s), toon: material(s), mtoonSaved }
const faceInfo = { mesh: null, origNormals: null, ellNormals: null, restHead: new THREE.Matrix4() };

async function load() {
  const loader = new GLTFLoader();
  loader.register((p) => new VRMLoaderPlugin(p));
  const gltf = await loader.loadAsync("/model.vrm", (e) => {
    if (e.total) status.textContent = `loading ${(e.loaded / e.total * 100).toFixed(0)}%`;
  });
  vrm = gltf.userData.vrm;
  VRMUtils.removeUnnecessaryVertices(gltf.scene);
  VRMUtils.combineSkeletons?.(gltf.scene);
  VRMUtils.rotateVRM0(vrm);
  scene.add(vrm.scene);
  vrm.scene.traverse((o) => { if (o.isMesh) { o.frustumCulled = false; o.castShadow = true; o.receiveShadow = true; } });

  const H = vrm.humanoid;
  vrm.update(0);
  vrm.scene.updateMatrixWorld(true);
  headBone = H.getRawBoneNode("head");
  faceInfo.restHead.copy(headBone.matrixWorld);

  vrm.scene.traverse((o) => {
    if (!o.isMesh) return;
    const mats = [].concat(o.material);
    const toon = mats.map((m) => m.isOutline || /Outline/.test(m.name) ? makeOutline(m) : makeToon(m, classify(m.name)));
    meshes.push({ mesh: o, orig: o.material, toon: Array.isArray(o.material) ? toon : toon[0] });
    if (mats.some((m) => !m.isOutline && /Face_00_SKIN/.test(m.name))) faceInfo.mesh = o;
  });
  setupFace();
  addEyeGlow(vrm);
  // Lumilite's own animator (static/avatar_anim.js): its idle clips, breathing, blinking, head and eyes on the camera
  if (vrm.lookAt) vrm.lookAt.target = camera;
  const { createAvatarAnimator } = await import("/static/avatar_anim.js");
  motion = createAvatarAnimator({ THREE, vrm, camera, api: labApi });
  motion.setState("idle");
  motion.ready?.then(() => { status.textContent = `animator: ${motion.hasClips ? "clips loaded" : "no clips (arms at rest)"} · drag to orbit, wheel to zoom`; });
  for (const e of meshes) for (const m of [].concat(e.orig)) saveMToon(m);
  frame("home");
  applyPreset(preset);
  status.textContent = `${meshes.length} meshes · drag to orbit, wheel to zoom`;
}

// face: an ellipsoid fitted to the face mesh, in the head's rest frame
function setupFace() {
  const f = faceInfo.mesh; if (!f) return;
  const pos = f.geometry.attributes.position, box = new THREE.Box3(), p = new THREE.Vector3();
  for (let i = 0; i < pos.count; i++) box.expandByPoint(p.fromBufferAttribute(pos, i).applyMatrix4(f.matrixWorld));
  const c = box.getCenter(new THREE.Vector3()), sz = box.getSize(new THREE.Vector3());
  // the face mesh reaches the ears; centre the ellipsoid a little behind the face front, over the cheeks
  G.faceCenter.value.set(c.x, c.y + sz.y * 0.05, box.max.z - sz.z * 0.55);
  G.faceRadii.value.set(sz.x * 0.5, sz.y * 0.55, sz.z * 0.55);
  // baked normals for preset B (plain VRM)
  const n = f.geometry.attributes.normal;
  faceInfo.origNormals = n.array.slice();
  const ell = new Float32Array(n.array.length), inv = new THREE.Matrix4().copy(f.matrixWorld).invert(), q = new THREE.Vector3();
  for (let i = 0; i < pos.count; i++) {
    p.fromBufferAttribute(pos, i).applyMatrix4(f.matrixWorld).sub(G.faceCenter.value);
    q.set(p.x / G.faceRadii.value.x ** 2, p.y / G.faceRadii.value.y ** 2 * 0.25, p.z / G.faceRadii.value.z ** 2).normalize().transformDirection(inv);
    ell.set([q.x, q.y, q.z], i * 3);
  }
  faceInfo.ellNormals = ell;
}
function setFaceNormals(baked) {
  const f = faceInfo.mesh; if (!f || !faceInfo.origNormals) return;
  const n = f.geometry.attributes.normal, o = faceInfo.origNormals, e = faceInfo.ellNormals;
  if (!baked) n.array.set(o);
  else for (let i = 0; i < n.array.length; i += 3) {
    const k = 0.85;  // keep a little of the real normals
    let x = o[i] * (1 - k) + e[i] * k, y = o[i + 1] * (1 - k) + e[i + 1] * k, z = o[i + 2] * (1 - k) + e[i + 2] * k;
    const l = Math.hypot(x, y, z) || 1; n.array[i] = x / l; n.array[i + 1] = y / l; n.array[i + 2] = z / l;
  }
  n.needsUpdate = true;
}

// ---------------------------------------------------------------- preset B: MToon settings only
const mtoonSaved = new Map();
const MT_KEYS = ["shadingToonyFactor", "shadingShiftFactor", "parametricRimFresnelPowerFactor", "parametricRimLiftFactor",
  "rimLightingMixFactor", "outlineWidthFactor", "outlineLightingMixFactor", "giEqualizationFactor"];
const MT_COLORS = ["shadeColorFactor", "parametricRimColorFactor", "outlineColorFactor", "matcapFactor"];
function saveMToon(m) {
  if (!m.isMToonMaterial || mtoonSaved.has(m)) return;
  const s = { matcapTexture: m.matcapTexture };
  for (const k of MT_KEYS) s[k] = m[k];
  for (const k of MT_COLORS) s[k] = m[k]?.clone?.();
  mtoonSaved.set(m, s);
}
function restoreMToon() {
  for (const [m, s] of mtoonSaved) {
    for (const k of MT_KEYS) if (s[k] !== undefined) m[k] = s[k];
    for (const k of MT_COLORS) if (s[k]) m[k].copy(s[k]);
    if (m.matcapTexture !== s.matcapTexture) { m.matcapTexture = s.matcapTexture; m.needsUpdate = true; }
  }
}
const avgCache = new Map();
function avgColor(tex) {
  if (!tex?.image) return new THREE.Color(0.5, 0.5, 0.5);
  if (avgCache.has(tex)) return avgCache.get(tex).clone();
  const c = document.createElement("canvas"); c.width = c.height = 32;
  const g = c.getContext("2d", { willReadFrequently: true }); g.drawImage(tex.image, 0, 0, 32, 32);
  const d = g.getImageData(0, 0, 32, 32).data; let r = 0, gg = 0, b = 0, n = 0;
  for (let i = 0; i < d.length; i += 4) if (d[i + 3] > 128) { r += d[i]; gg += d[i + 1]; b += d[i + 2]; n++; }
  const col = new THREE.Color().setRGB(r / n / 255, gg / n / 255, b / n / 255, THREE.SRGBColorSpace);
  avgCache.set(tex, col); return col.clone();
}
function tuneMToon() {
  restoreMToon();
  for (const [m] of mtoonSaved) {
    const cls = classify(m.name);
    if (m.isOutline || /Outline/.test(m.name)) {
      const base = avgColor(m.map); const hsl = {}; base.getHSL(hsl);
      m.outlineColorFactor.setHSL(hsl.h, Math.min(1, hsl.s * 1.3 + 0.1), Math.max(0.05, hsl.l * 0.35));
      m.outlineLightingMixFactor = 0.6; m.outlineWidthFactor *= 1.25;
      continue;
    }
    if (cls === "flat") continue;
    m.shadingToonyFactor = 0.96;
    m.giEqualizationFactor = 0.9;
    if (cls === "skin" || cls === "face") { m.shadeColorFactor.setRGB(1.0, 0.74, 0.70); m.shadingShiftFactor = -0.05; }
    else if (cls === "hair") { m.shadeColorFactor.multiplyScalar(0.86); m.shadeColorFactor.r *= 0.97; m.shadingShiftFactor = -0.15; }
    else { m.shadeColorFactor.multiplyScalar(0.9); m.shadingShiftFactor = -0.08; }
    m.parametricRimColorFactor.setRGB(0.35, 0.32, 0.4); m.parametricRimFresnelPowerFactor = 6; m.parametricRimLiftFactor = 0; m.rimLightingMixFactor = 1;
    if (cls === "metal") { m.matcapTexture = G.matcap.value; m.matcapFactor.setRGB(1, 1, 1); m.needsUpdate = true; }
  }
}

// ---------------------------------------------------------------- environment switching
const SHADE_DEPTH = 0.82, SHADE_KEEP = /skin|face|eye|mouth|brow|lash|teeth|tongue/i;
const emissOrig = new Map();
function applyEnv() {
  const lum = env !== "lab";
  if (env === "portrait") {
    key.intensity = PORTRAIT.key; key.color.set(PORTRAIT.keyColor); place(key, KEY_DIR, 4);
    fill.intensity = PORTRAIT.fill; rimL.intensity = PORTRAIT.rim;
    ambientLight.intensity = PORTRAIT.ambient; ambientLight.color.set(PORTRAIT.ambientColor);
    sky.intensity = PORTRAIT.sky; sky.color.set(PORTRAIT.skyColor); sky.groundColor.set(PORTRAIT.ground);
    renderer.toneMapping = THREE.NeutralToneMapping;
  } else if (env === "room") {     // room.js: azimuth from the right round toward the front, elevation above the horizon
    key.intensity = P.keyI; key.color.set("#ffffff");
    fill.intensity = 0; rimL.intensity = 0;
    ambientLight.intensity = P.roomAmb; ambientLight.color.set("#ffffff");
    sky.intensity = 0.5; sky.color.copy(key.color); sky.groundColor.set("#222222");
    renderer.toneMapping = THREE.NoToneMapping;
  } else {
    key.intensity = Math.PI; key.color.set("#ffffff"); fill.intensity = 0; rimL.intensity = 0;
    ambientLight.intensity = 0.3 * Math.PI; ambientLight.color.set("#ffffff"); sky.intensity = 0;
    renderer.toneMapping = THREE.NoToneMapping;
  }
  scene.background = lum ? roomBg : labBg;
  floorShadow.visible = grid.visible = ring.visible = lum;
  if (renderer.shadowMap.enabled !== lum) {
    renderer.shadowMap.enabled = lum;
    for (const e of meshes) for (const m of [...[].concat(e.orig), ...[].concat(e.toon)]) m.needsUpdate = true;
  }
  renderer.shadowMap.needsUpdate = true;
  // Lumilite's glow (eye_glow 1, outfit_glow 1): iris emission x3, _CLOTH emission x2; the portrait deepens toon shade
  for (const e of meshes) {
    for (const m of [].concat(e.orig)) {
      if (!emissOrig.has(m)) emissOrig.set(m, m.emissiveIntensity);
      if (m.emissiveIntensity === undefined) continue;
      let k = emissOrig.get(m);
      if (lum && m.name?.includes("EyeIris") && m.emissiveMap) k = 3;
      else if (lum && m.name?.includes("_CLOTH") && m.emissiveMap) k = 2;
      m.emissiveIntensity = k;
    }
    for (const t of [].concat(e.toon)) {
      if (!t.userData.baseEmissive) continue;
      const src = t.userData.src; let k = 1;
      if (lum && src.name?.includes("EyeIris") && src.emissiveMap) k = 3 / (src.emissiveIntensity || 1);
      else if (lum && src.name?.includes("_CLOTH") && src.emissiveMap) k = 2 / (src.emissiveIntensity || 1);
      t.uniforms.emissive.value.copy(t.userData.baseEmissive).multiplyScalar(k);
    }
  }
  eyeHalos.forEach((h) => (h.visible = lum && P.halos));
  if (preset === "A" || preset === "B") {
    for (const [m, sv] of mtoonSaved) if (!SHADE_KEEP.test(m.name || "") && !m.isOutline)
      if (env === "portrait") m.shadeColorFactor.multiplyScalar(SHADE_DEPTH);
  }
}

// Lumi's addEyeGlow (room.js): a soft halo sprite on each eye, at the middle of that eye's iris vertices
const eyeHalos = [];
function addEyeGlow(v) {
  let irisMesh = null, iris = null;
  v.scene.traverse((o) => { if (!o.isMesh) return;
    for (const m of [].concat(o.material)) if (m?.name?.includes("EyeIris") && m.emissive && (m.emissive.r + m.emissive.g + m.emissive.b) > 0) { irisMesh = o; iris = m; } });
  if (!iris) return;
  const bones = ["leftEye", "rightEye"].map((n) => v.humanoid?.getNormalizedBoneNode(n)).filter(Boolean);
  if (bones.length < 2) return;
  v.scene.updateMatrixWorld(true); irisMesh.skeleton?.update();
  const bw = bones.map((b) => b.getWorldPosition(new THREE.Vector3()));
  const sums = bones.map(() => new THREE.Vector3()), counts = [0, 0], p = new THREE.Vector3();
  const geo = irisMesh.geometry, index = geo.index, mats = [].concat(irisMesh.material), used = new Set();
  for (const grp of geo.groups) { if (mats[grp.materialIndex] !== iris) continue;
    for (let i = grp.start; i < grp.start + grp.count; i++) used.add(index ? index.getX(i) : i); }
  if (!geo.groups.length) for (let i = 0; i < geo.attributes.position.count; i++) used.add(i);
  for (const i of used) {
    if (irisMesh.isSkinnedMesh) irisMesh.getVertexPosition(i, p); else p.fromBufferAttribute(geo.attributes.position, i);
    p.applyMatrix4(irisMesh.matrixWorld);
    const k = p.distanceToSquared(bw[0]) <= p.distanceToSquared(bw[1]) ? 0 : 1; sums[k].add(p); counts[k]++;
  }
  const color = avgColor(iris.map); const hsl = {}; color.getHSL(hsl); color.setHSL(hsl.h, Math.min(1, hsl.s * 1.2 + 0.1), Math.max(0.5, hsl.l));
  const cv = document.createElement("canvas"); cv.width = cv.height = 128;
  const g = cv.getContext("2d"), grad = g.createRadialGradient(64, 64, 0, 64, 64, 64);
  grad.addColorStop(0, "rgba(255,255,255,0.9)"); grad.addColorStop(0.25, "rgba(255,255,255,0.45)");
  grad.addColorStop(0.6, "rgba(255,255,255,0.12)"); grad.addColorStop(1, "rgba(255,255,255,0)");
  g.fillStyle = grad; g.fillRect(0, 0, 128, 128);
  const tex = new THREE.CanvasTexture(cv); tex.colorSpace = THREE.SRGBColorSpace;
  bones.forEach((bone, k) => {
    if (!counts[k]) return;
    const sp = new THREE.Sprite(new THREE.SpriteMaterial({ map: tex, color, transparent: true, opacity: 0.7, depthWrite: false }));
    sp.scale.setScalar(0.075); sp.renderOrder = 10;
    sp.position.copy(bone.worldToLocal(sums[k].divideScalar(counts[k]))); sp.position.z += 0.02;
    bone.add(sp); eyeHalos.push(sp);
  });
}

// ---------------------------------------------------------------- presets
function applyPreset(id) {
  preset = id;
  document.querySelectorAll(".presets button").forEach((b) => b.classList.toggle("on", b.dataset.id === id));
  $("tag").textContent = PRESETS.find((p) => p.id === id).name;
  const custom = id === "C" || id === "D" || id === "E";
  G.v2.value = id === "E" ? 1 : 0;
  $("custom").classList.toggle("dim", !custom);
  $("v2box").classList.toggle("dim", id !== "E");
  if (FEATURES_FOR[id]) for (const [k, v] of Object.entries(FEATURES_FOR[id])) { P[k] = v; $(k).checked = v; }
  for (const e of meshes) e.mesh.material = custom ? e.toon : e.orig;
  if (id === "A") { restoreMToon(); setFaceNormals(false); }
  if (id === "B") { tuneMToon(); setFaceNormals(true); }
  if (custom) setFaceNormals(false);
  applyEnv();
}

// ---------------------------------------------------------------- post: depth prepass for the rim, bloom
let depthRT = null, hairRT = null, sceneRT = null, bright = null, blurA = [], blurB = [];
const fsCam = new THREE.OrthographicCamera(-1, 1, 1, -1, 0, 1);
const fsScene = new THREE.Scene(), fsQuad = new THREE.Mesh(new THREE.PlaneGeometry(2, 2)); fsScene.add(fsQuad);
const FS_VERT = `varying vec2 vUv; void main(){ vUv = uv; gl_Position = vec4(position.xy, 0.0, 1.0); }`;
const brightMat = new THREE.ShaderMaterial({
  uniforms: { src: { value: null }, threshold: { value: 0.9 } }, vertexShader: FS_VERT,
  fragmentShader: `uniform sampler2D src; uniform float threshold; varying vec2 vUv;
    void main(){ vec3 c = texture2D(src, vUv).rgb; float l = max(c.r, max(c.g, c.b));
      gl_FragColor = vec4(c * smoothstep(threshold, threshold + 0.35, l), 1.0); }`, depthTest: false, depthWrite: false });
const blurMat = new THREE.ShaderMaterial({
  uniforms: { src: { value: null }, dir: { value: new THREE.Vector2() } }, vertexShader: FS_VERT,
  fragmentShader: `uniform sampler2D src; uniform vec2 dir; varying vec2 vUv;
    void main(){ vec3 c = texture2D(src, vUv).rgb * 0.227027;
      c += texture2D(src, vUv + dir * 1.3846).rgb * 0.3162162; c += texture2D(src, vUv - dir * 1.3846).rgb * 0.3162162;
      c += texture2D(src, vUv + dir * 3.2308).rgb * 0.0702703; c += texture2D(src, vUv - dir * 3.2308).rgb * 0.0702703;
      gl_FragColor = vec4(c, 1.0); }`, depthTest: false, depthWrite: false });
const compMat = new THREE.ShaderMaterial({
  uniforms: { src: { value: null }, b0: { value: null }, b1: { value: null }, b2: { value: null }, strength: { value: 0.5 },
    sat: { value: 1 }, contrast: { value: 0 } },
  vertexShader: FS_VERT,
  fragmentShader: `uniform sampler2D src, b0, b1, b2; uniform float strength, sat, contrast; varying vec2 vUv;
    void main(){ vec3 c = texture2D(src, vUv).rgb;
      vec3 b = texture2D(b0, vUv).rgb * 0.5 + texture2D(b1, vUv).rgb * 0.8 + texture2D(b2, vUv).rgb * 1.0;
      c += b * strength;
      float l = dot(c, vec3(0.2126, 0.7152, 0.0722));
      c = max(mix(vec3(l), c, sat), 0.0);                                    // grade: saturation
      vec3 sc = clamp(c, 0.0, 1.0); c = mix(c, c + (sc * sc * (3.0 - 2.0 * sc) - sc), contrast);   // and a gentle S-curve
      gl_FragColor = vec4(c, 1.0);
      #include <tonemapping_fragment>
      #include <colorspace_fragment>
    }`, depthTest: false, depthWrite: false });

function makeTargets(w, h) {
  [depthRT, hairRT, sceneRT, bright, ...blurA, ...blurB].forEach((t) => t?.dispose());
  depthRT = new THREE.WebGLRenderTarget(w, h, { depthTexture: new THREE.DepthTexture(w, h, THREE.UnsignedIntType) });
  hairRT = new THREE.WebGLRenderTarget(w, h, { depthTexture: new THREE.DepthTexture(w, h, THREE.UnsignedIntType) });
  sceneRT = new THREE.WebGLRenderTarget(w, h, { type: THREE.HalfFloatType, samples: 4 });
  bright = new THREE.WebGLRenderTarget(w >> 1, h >> 1, { type: THREE.HalfFloatType });
  blurA = []; blurB = [];
  for (let i = 0; i < 3; i++) {
    const s = 2 << i;
    blurA.push(new THREE.WebGLRenderTarget(Math.max(1, w / s | 0), Math.max(1, h / s | 0), { type: THREE.HalfFloatType }));
    blurB.push(new THREE.WebGLRenderTarget(Math.max(1, w / s | 0), Math.max(1, h / s | 0), { type: THREE.HalfFloatType }));
  }
  G.depthTex.value = depthRT.depthTexture; G.hairDepthTex.value = hairRT.depthTexture;
}
function pass(mat, target) { fsQuad.material = mat; renderer.setRenderTarget(target); renderer.render(fsScene, fsCam); }

function renderFrame() {
  const custom = preset === "C" || preset === "D" || preset === "E", v2 = preset === "E";
  const outlines = [];
  if (custom) {
    for (const e of meshes) for (const m of [].concat(e.toon)) if (m.userData.isOutline) { m.visible = P.outlineOn; outlines.push(m); }
  }
  G.projY.value = camera.projectionMatrix.elements[5];
  G.aoOn.value = v2 && P.aoOn ? 1 : 0; G.hairShOn.value = v2 && P.hairShOn ? 1 : 0; G.specOn.value = v2 && P.specOn ? 1 : 0;
  const needDepth = custom && (P.rimOn || (v2 && P.aoOn)), needHair = v2 && P.hairShOn;
  const aoKeep = G.aoOn.value, hsKeep = G.hairShOn.value;
  if (needDepth || needHair) { G.rimOn.value = 0; G.aoOn.value = 0; G.hairShOn.value = 0; G.depthTex.value = WHITE; G.hairDepthTex.value = WHITE; }  // no feedback loops
  if (needDepth) {                  // depth of everything except outlines, alpha-tested like the real pass (this one also redraws the shadow map)
    outlines.forEach((m) => (m.visible = false));
    renderer.setRenderTarget(depthRT); renderer.render(scene, camera);
    outlines.forEach((m) => (m.visible = P.outlineOn));
  }
  if (needHair) {                   // depth of the hair alone, for its shadow on the face and skin
    const hide = [grid, ring, floorShadow, ...eyeHalos].filter((o) => o.visible);
    hide.forEach((o) => (o.visible = false));
    const mats = meshes.flatMap((e) => [].concat(e.toon));
    mats.forEach((m) => (m.visible = m.userData.cls === "hair"));
    const su = renderer.shadowMap.needsUpdate; renderer.shadowMap.needsUpdate = false;
    renderer.setRenderTarget(hairRT); renderer.render(scene, camera);
    renderer.shadowMap.needsUpdate = su;
    mats.forEach((m) => (m.visible = m.userData.isOutline ? P.outlineOn : true));
    hide.forEach((o) => (o.visible = true));
  }
  G.rimOn.value = custom && P.rimOn ? 1 : 0; G.aoOn.value = aoKeep; G.hairShOn.value = hsKeep;
  G.depthTex.value = depthRT.depthTexture; G.hairDepthTex.value = hairRT.depthTexture;

  if (custom && P.bloomOn) {
    renderer.setRenderTarget(sceneRT); renderer.render(scene, camera);
    brightMat.uniforms.src.value = sceneRT.texture; brightMat.uniforms.threshold.value = P.bloomThreshold; pass(brightMat, bright);
    let src = bright;
    for (let i = 0; i < 3; i++) {
      blurMat.uniforms.src.value = src.texture; blurMat.uniforms.dir.value.set(1 / blurA[i].width, 0); pass(blurMat, blurA[i]);
      blurMat.uniforms.src.value = blurA[i].texture; blurMat.uniforms.dir.value.set(0, 1 / blurA[i].height); pass(blurMat, blurB[i]);
      src = blurB[i];
    }
    Object.assign(compMat.uniforms, {});
    compMat.uniforms.src.value = sceneRT.texture; compMat.uniforms.b0.value = blurB[0].texture;
    compMat.uniforms.b1.value = blurB[1].texture; compMat.uniforms.b2.value = blurB[2].texture; compMat.uniforms.strength.value = P.bloomStrength;
    compMat.uniforms.sat.value = v2 ? P.sat : 1; compMat.uniforms.contrast.value = v2 ? P.contrast : 0;
    pass(compMat, null);
  } else {
    renderer.setRenderTarget(null); renderer.render(scene, camera);
  }
}

// ---------------------------------------------------------------- camera framing, resize, loop
function frame(which) {
  const head = vrm?.humanoid.getNormalizedBoneNode("head")?.getWorldPosition(new THREE.Vector3()) || new THREE.Vector3(0, 1.4, 0);
  const v = {
    full: [new THREE.Vector3(0, head.y * 0.55, 0), new THREE.Vector3(0.0, head.y * 0.6, head.y * 2.9)],
    bust: [new THREE.Vector3(0, head.y - 0.12, 0), new THREE.Vector3(0.0, head.y - 0.06, 1.25)],
    face: [new THREE.Vector3(0, head.y + 0.05, 0.03), new THREE.Vector3(0.0, head.y + 0.07, 0.62)],
  }[which];
  if (which === "home") {          // room.js frameCamera() for a tall panel
    const top = (head.y + 0.17) * 1.05, bottom = -0.04, half = (top - bottom) / 2, tan = Math.tan(THREE.MathUtils.degToRad(camera.fov / 2));
    const dist = Math.max(half / tan, 0.48 / (tan * Math.max(0.3, camera.aspect)));
    controls.target.set(0, (top + bottom) / 2, 0); camera.position.set(0, (top + bottom) / 2 + dist * 0.035, dist); controls.update(); return;
  }
  controls.target.copy(v[0]); camera.position.copy(v[1]); controls.update();
}
function resize() {
  const w = view.clientWidth, h = view.clientHeight;
  renderer.setSize(w, h, false); camera.aspect = w / h; camera.updateProjectionMatrix();
  const pw = Math.floor(w * renderer.getPixelRatio()), ph = Math.floor(h * renderer.getPixelRatio());
  G.resolution.value.set(pw, ph); makeTargets(pw, ph);
}
addEventListener("resize", resize);

const clock = new THREE.Clock();
const tmpM = new THREE.Matrix4();
function updateUniforms(dt) {
  if (P.spin) { P.az = ((P.az + dt * 40 + 180) % 360) - 180; $("az").value = P.az; $("az").nextElementSibling.value = P.az.toFixed(0); }
  const az = THREE.MathUtils.degToRad(P.az), el = THREE.MathUtils.degToRad(P.el);
  if (env === "room") {
    place(key, new THREE.Vector3(Math.cos(el) * Math.cos(az), Math.sin(el), Math.cos(el) * Math.sin(az)), 4);
    key.intensity = P.keyI; ambientLight.intensity = P.roomAmb;
  } else if (env === "lab") place(key, new THREE.Vector3(Math.sin(az) * Math.cos(el), Math.sin(el), Math.cos(az) * Math.cos(el)), 4);
  if (vrm && env !== "lab") renderer.shadowMap.needsUpdate = true;
  for (const k of ["band1", "band2", "soft", "warm", "depth", "faceBlend", "faceFlat", "ringPos", "ringWidth", "ringStrength",
    "ringFreq", "rimWidth", "rimStrength", "outlinePx", "outlineDark",
    "exposure", "crisp", "aoRadius", "aoStrength", "hairShPx", "specStr", "specExp", "specShift", "sss", "giLift", "skinLit", "hairShade"]) G[k].value = P[k];
  G.strandAxis.value = P.strandAxis ? 1 : 0;
  G.ambient.value = P.amb; G.faceOn.value = P.faceOn ? 1 : 0; G.ringOn.value = P.ringOn ? 1 : 0; G.metalOn.value = P.metalOn ? 1 : 0;
  if (headBone) {          // world -> head rest frame, and the rotation back
    const delta = tmpM.copy(headBone.matrixWorld).multiply(new THREE.Matrix4().copy(faceInfo.restHead).invert());
    G.worldToFace.value.copy(delta).invert();
    G.faceToWorld.value.setFromMatrix4(delta);
  }
}
function loop() {
  requestAnimationFrame(loop);
  const dt = Math.min(clock.getDelta(), 0.05);
  controls.update();
  if (vrm) {
    if (motion && P.animate) motion.update(dt, { level: P.talk ? 0.25 + 0.25 * Math.sin(clock.elapsedTime * 11) * Math.sin(clock.elapsedTime * 3.1) : 0 });
    vrm.update(P.animate ? dt : 0); updateUniforms(dt);
  }
  renderFrame();
}

// ---------------------------------------------------------------- compare: the four presets side by side
async function compareAll() {
  const box = $("compare"), cv = $("cmp");
  if (box.classList.contains("on")) { box.classList.remove("on"); return; }
  const src = renderer.domElement, w = src.width, h = src.height;
  cv.width = w * 3; cv.height = h * 2;
  const g = cv.getContext("2d"), keep = preset;
  PRESETS.forEach((p, i) => {
    applyPreset(p.id); updateUniforms(0); renderFrame();
    const x = (i % 3) * w, y = (i / 3 | 0) * h;
    g.drawImage(src, x, y, w, h);
    g.fillStyle = "#000a"; g.fillRect(x + 10, y + 10, 330, 34);
    g.fillStyle = "#fff"; g.font = "bold 22px system-ui"; g.fillText(p.name, x + 20, y + 35);
  });
  applyPreset(keep);
  box.classList.add("on");
}

// ---------------------------------------------------------------- UI
for (const p of PRESETS) {
  const b = document.createElement("button"); b.dataset.id = p.id;
  b.innerHTML = `<b>${p.name}</b><span>${p.note}</span>`; b.onclick = () => { $("compare").classList.remove("on"); applyPreset(p.id); };
  $("presets").appendChild(b);
}
document.querySelectorAll(".row input").forEach((inp) => {
  const out = inp.nextElementSibling;
  inp.value = P[inp.id]; out.value = (+inp.value).toFixed(inp.step && inp.step < 1 ? 2 : 0);
  inp.oninput = () => { P[inp.id] = +inp.value; out.value = (+inp.value).toFixed(inp.step && inp.step < 1 ? 2 : 0); };
});
document.querySelectorAll("label.chk input").forEach((c) => { c.checked = P[c.id]; c.onchange = () => (P[c.id] = c.checked); });
document.querySelectorAll("[data-cam]").forEach((b) => (b.onclick = () => frame(b.dataset.cam)));
$("cmpBtn").onclick = compareAll;
$("halos").onchange = () => { P.halos = $("halos").checked; applyEnv(); };
document.querySelectorAll("[data-mo]").forEach((b) => (b.onclick = () => {
  if (!motion) return;
  const k = b.dataset.mo;
  if (k === "idle" || k === "thinking") motion.setState(k);
  else if (k === "wave") motion.speak("Hello there!");
  else if (k === "shrug") motion.speak("Maybe, I'm not sure.");
  else if (k === "done") motion.react("done");
}));
for (const [id, name] of Object.entries(ENVS)) { const o = document.createElement("option"); o.value = id; o.textContent = name; $("env").appendChild(o); }
$("env").value = env;
$("env").onchange = () => { env = $("env").value; applyPreset(preset); };
// ---------------------------------------------------------------- benchmark: whole frames, each forced to finish on the GPU
// (readPixels after every frame), so the time is CPU + GPU for one frame with nothing overlapped. Pessimistic, but fair
// between looks. Runs at a fixed drawing-buffer size; the visible canvas is put back afterwards.
function bench({ frames = 60, w = 1920, h = 1080, configs } = {}) {
  const gl = renderer.getContext(), px = new Uint8Array(4), keepPreset = preset, keepP = { ...P };
  const pr = renderer.getPixelRatio();
  renderer.setPixelRatio(1); renderer.setSize(w, h, false); camera.aspect = w / h; camera.updateProjectionMatrix();
  G.resolution.value.set(w, h); makeTargets(w, h);
  const step = () => { motion?.update(1 / 60); vrm.update(1 / 60); updateUniforms(1 / 60); renderFrame(); };
  const out = [];
  for (const c of configs) {
    applyPreset(c.preset); Object.assign(P, c.set || {});
    for (let i = 0; i < 8; i++) step();
    gl.readPixels(0, 0, 1, 1, gl.RGBA, gl.UNSIGNED_BYTE, px);
    renderer.info.autoReset = false; renderer.info.reset();
    const t0 = performance.now();
    for (let i = 0; i < frames; i++) { step(); gl.readPixels(0, 0, 1, 1, gl.RGBA, gl.UNSIGNED_BYTE, px); }
    const ms = (performance.now() - t0) / frames;
    out.push({ name: c.name, ms: +ms.toFixed(2), calls: Math.round(renderer.info.render.calls / frames), tris: Math.round(renderer.info.render.triangles / frames) });
    renderer.info.autoReset = true;
    Object.assign(P, keepP);
  }
  applyPreset(keepPreset); Object.assign(P, keepP);
  renderer.setPixelRatio(pr); resize();
  return out;
}

// GPU time only (EXT_disjoint_timer_query_webgl2): one query around each whole frame, results collected afterwards
async function gpuBench({ frames = 60, w = 1920, h = 1080, configs } = {}) {
  const gl = renderer.getContext(), ext = gl.getExtension("EXT_disjoint_timer_query_webgl2");
  if (!ext) return "no timer query";
  const keepPreset = preset, keepP = { ...P }, pr = renderer.getPixelRatio();
  renderer.setPixelRatio(1); renderer.setSize(w, h, false); camera.aspect = w / h; camera.updateProjectionMatrix();
  G.resolution.value.set(w, h); makeTargets(w, h);
  const step = () => { motion?.update(1 / 60); vrm.update(1 / 60); updateUniforms(1 / 60); renderFrame(); };
  const out = [];
  for (const c of configs) {
    applyPreset(c.preset); Object.assign(P, c.set || {});
    for (let i = 0; i < 8; i++) step();
    const qs = [];
    for (let i = 0; i < frames; i++) {
      const q = gl.createQuery(); gl.beginQuery(ext.TIME_ELAPSED_EXT, q); step(); gl.endQuery(ext.TIME_ELAPSED_EXT); qs.push(q);
      if (i % 10 === 9) await new Promise((r) => setTimeout(r, 0));
    }
    const vals = [];
    for (const q of qs) {
      for (let k = 0; k < 200 && !gl.getQueryParameter(q, gl.QUERY_RESULT_AVAILABLE); k++) await new Promise((r) => setTimeout(r, 5));
      if (!gl.getParameter(ext.GPU_DISJOINT_EXT)) vals.push(gl.getQueryParameter(q, gl.QUERY_RESULT) / 1e6);
      gl.deleteQuery(q);
    }
    vals.sort((a, b) => a - b);
    out.push({ name: c.name, gpuMs: +(vals[vals.length >> 1] || NaN).toFixed(3) });
    Object.assign(P, keepP);
  }
  applyPreset(keepPreset); Object.assign(P, keepP);
  renderer.setPixelRatio(pr); resize();
  return out;
}

window.lab = { bench, gpuBench,  P, G, applyPreset, frame, compareAll, meshes, key, renderer, get vrm() { return vrm; } };

resize();
loop();
load().catch((e) => { status.textContent = "load failed: " + e.message; console.error(e); });
