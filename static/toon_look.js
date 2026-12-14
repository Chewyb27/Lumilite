// The "anime" look for VRM avatars: a HoYo-style toon shader that stands in for the model's own MToon while a frame is
// drawn. Built and tuned in tools/shader_lab (look E). The same file is in Lumi (server/static/toon_look.js) and
// Lumilite (static/toon_look.js): keep them identical.
//
//   light     the character is lit on its own terms: the key light's colour is kept, its strength only up to keyRef
//             (a normal day's key) -- at or above that, lit = the texture's full colour; dimmer light dims her
//   ramp      two crisp bands with a warm, saturated shadow tint; skin keeps two tones and a warmer edge at the turn
//   face      shading from an ellipsoid fitted to the face (no blotchy nose/cheek shadows), following the head
//   hair      its own deeper, cooler shade, a highlight along the strands, and a shadow cast onto the face and skin
//             (a depth pass of the hair alone)
//   contact   darkening where surfaces nearly touch (collar, under the chin and bust, between locks), from a depth
//             pass of the avatars -- what HoYo's painted lightmaps do. Full quality only
//   rim       a thin edge light where she stands in front of something further away (depth pass) or, in lite
//             quality, from the view angle
//   other     toon metal (matcap) on metal materials, outlines from the model's outline width, a colour grade
//             (saturation and a soft S-curve), point and spot lights as a soft wrap, bloom (optional, opaque canvases)
//
// How it fits in: attach(vrm) once a model is loaded, then draw(camera, drawFn) where the app used to call
// renderer.render: the app's materials are swapped for the toon ones only for the length of drawFn, so everything
// that changes the model's MToon materials (glow sliders, tints, fades) keeps working and shows up here too.
// Materials that aren't MToon are left alone. Quality "lite" (auto on phones and tablets) skips the avatar depth pass,
// contact shadows and bloom: about 30% more GPU time than plain MToon instead of about 70%.
import * as THREE from "three";

const DEFAULTS = {
  band1: 0.02, band2: -0.45, soft: 0.03, warm: 0.65, depth: 0.92, ambient: 0.18,
  faceBlend: 1.0, faceFlat: 0.85,
  rimWidth: 3.5, rimStrength: 0.45, outlinePx: 1.9, outlineDark: 0.32,
  exposure: 1.0, crisp: 0.8, aoRadius: 0.035, aoStrength: 0.55, hairShPx: 18,
  specStr: 0.55, specExp: 60, specShift: 0.15, sss: 0.6, giLift: 0.35, skinLit: 0.18, hairShade: 0.8,
  sat: 1.1, contrast: 0.25, bloomStrength: 0.6, bloomThreshold: 1.02,
};

// VRoid's material names (other models fall back to "cloth": the ramp, rim and outline, nothing face- or hair-specific)
function classify(name = "") {
  if (/EyeIris|EyeHighlight|EyeWhite|FaceBrow|FaceEyelash|FaceEyeline|FaceMouth|_EYE|Eye_/i.test(name)) return "flat";
  if (/Face_00_SKIN|FACE_SKIN|_Face_SKIN/i.test(name)) return "face";
  if (/SKIN|Body_00/i.test(name)) return "skin";
  if (/HAIR/i.test(name)) return "hair";
  if (/Silver|Metal|Glass|Buckle|Chain/i.test(name)) return "metal";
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
uniform float ambient; uniform float band1; uniform float band2; uniform float soft; uniform float warm; uniform float depth;
uniform sampler2D emissiveMap; uniform vec3 emissive;
uniform float faceOn; uniform float faceBlend;
uniform float rimOn; uniform float rimDepth; uniform float rimWidth; uniform float rimStrength;
uniform sampler2D depthTex; uniform vec2 resolution; uniform float camNear; uniform float camFar; uniform float projY;
uniform sampler2D matcap;
uniform float keyRef; uniform float exposure; uniform float crisp;
uniform float aoOn; uniform float aoRadius; uniform float aoStrength;
uniform sampler2D hairDepthTex; uniform float hairShOn; uniform float hairShPx;
uniform float specStr; uniform float specExp; uniform float specShift;
uniform float sss; uniform float giLift; uniform float skinLit; uniform float hairShade; uniform float sat; uniform float contrast;
varying vec2 vUv; varying vec3 vNormalV; varying vec3 vViewPos;
#ifdef CLS_FACE
varying vec3 vFaceN;
#endif
float viewZAt(sampler2D t, vec2 uv) { return perspectiveDepthToViewZ(texture2D(t, uv).x, camNear, camFar); }
float hash12(vec2 p) { return fract(sin(dot(p, vec2(12.9898, 78.233))) * 43758.5453); }
float maxc(vec3 c) { return max(c.r, max(c.g, c.b)); }
vec3 hueWarm(vec3 c, float k) {          // shadow tint: a warmer, more saturated version of the colour
  float l = dot(c, vec3(0.299, 0.587, 0.114));
  return mix(c, max(mix(vec3(l), c, 1.35) * vec3(1.0, 0.80, 0.78), 0.0), k);
}

void main() {
  vec4 base = vec4(baseColor, opacity) * texture2D(map, vUv);
  if (base.a < alphaCut) discard;
  vec3 N = normalize(vNormalV);              // view space, like three's light directions
  if (!gl_FrontFacing) N = -N;
#ifdef CLS_FACE
  if (faceOn > 0.5) N = normalize(mix(N, normalize((viewMatrix * vec4(vFaceN, 0.0)).xyz), faceBlend));
#endif
  // the key is directional light 0 (three puts shadow casters first)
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
  keyCol *= exposure / max(maxc(keyCol), keyRef);   // full colour at keyRef and above, dimmer below
  shadow = mix(shadow, smoothstep(0.35, 0.65, shadow), crisp);
  vec2 suv = gl_FragCoord.xy / resolution;
  float ndl = dot(N, L);
  float s = ndl + shift;
  float ao = 0.0;
  if (aoOn > 0.5) {                        // contact shadow from the avatars' depth: a fixed spiral, no grain
    float rpx = aoRadius * projY * 0.5 * resolution.y / max(-vViewPos.z, 0.1);
    for (int i = 0; i < 12; i++) {
      float fi = float(i), ang = 0.4 + fi * 2.39996, r = rpx * (0.25 + 0.75 * (fi + 0.5) / 12.0);
      float dz = viewZAt(depthTex, suv + vec2(cos(ang), sin(ang)) * r / resolution) - vViewPos.z;
      ao += smoothstep(0.004, 0.02, dz) * (1.0 - smoothstep(aoRadius * 1.5, aoRadius * 3.0, dz));
    }
    ao = smoothstep(0.28, 0.6, ao / 12.0);
    s -= ao * aoStrength;
  }
  float hairSh = 0.0;
#if defined(CLS_FACE) || defined(CLS_SKIN)
  if (hairShOn > 0.5) {                    // is hair between this point and the light, on screen?
    vec2 ld = length(L.xy) > 1e-3 ? normalize(L.xy) : vec2(0.0, 1.0);
    vec2 off = normalize(ld + vec2(0.0, 0.6)) * hairShPx / max(-vViewPos.z, 0.2) / resolution;
    float d = viewZAt(hairDepthTex, suv + off) - vViewPos.z;
    hairSh = smoothstep(0.002, 0.01, d) * (1.0 - smoothstep(0.08, 0.14, d));
  }
#endif
  float sf = soft;
#if defined(CLS_SKIN)
  s += skinLit;                             // limbs stay mostly lit (as a painted lightmap would); hides noisy normals
  sf = soft * 2.5 + 0.03;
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
  { vec3 k = hairShade * vec3(0.93, 0.92, 1.0); shade1 *= k; shade2 *= k; }
#endif
  shade1 = mix(shade1, base.rgb, ambient);
  shade2 = mix(shade2, base.rgb, ambient * 0.6);
  vec3 col = mix(mix(shade2, shade1, t2), base.rgb, t1) * keyCol + base.rgb * irr * giLift;
#if defined(CLS_FACE) || defined(CLS_SKIN)
  col = mix(col, col * vec3(1.12, 0.84, 0.8), clamp(t1 * (1.0 - t1) * 4.0, 0.0, 1.0) * sss);
#endif
  // other lights: a soft wrap, no ramp
#if NUM_DIR_LIGHTS > 1
  for (int i = 1; i < NUM_DIR_LIGHTS; i++)
    col += base.rgb * directionalLights[i].color * RECIPROCAL_PI * smoothstep(-0.1, 0.4, dot(N, directionalLights[i].direction));
#endif
  IncidentLight il;
#if NUM_POINT_LIGHTS > 0
  #pragma unroll_loop_start
  for (int i = 0; i < NUM_POINT_LIGHTS; i++) {
    getPointLightInfo(pointLights[i], vViewPos, il);
    col += base.rgb * il.color * RECIPROCAL_PI * smoothstep(-0.1, 0.4, dot(N, il.direction));
  }
  #pragma unroll_loop_end
#endif
#if NUM_SPOT_LIGHTS > 0
  #pragma unroll_loop_start
  for (int i = 0; i < NUM_SPOT_LIGHTS; i++) {
    getSpotLightInfo(spotLights[i], vViewPos, il);
    col += base.rgb * il.color * RECIPROCAL_PI * smoothstep(-0.1, 0.4, dot(N, il.direction));
  }
  #pragma unroll_loop_end
#endif
#ifdef CLS_FLAT
  col = base.rgb * (keyCol * mix(0.9, 1.0, t1) + irr);
#endif
#ifdef CLS_HAIR
  {                                         // a toon highlight along the strands (tangent from the UVs)
    vec3 dpx = dFdx(vViewPos), dpy = dFdy(vViewPos);
    vec2 dux = dFdx(vUv), duy = dFdy(vUv);
    float det = dux.x * duy.y - dux.y * duy.x;
    vec3 T = (dpy * dux.x - dpx * duy.x) * sign(det);
    T = normalize(T - N * dot(N, T) + 1e-5);
    float jit = sin(vUv.x * 260.0 + 3.0 * sin(vUv.x * 45.0)) * 0.5 + (hash12(floor(vUv * vec2(41.6, 1.0))) - 0.5) * 0.3;
    vec3 Ts = normalize(T + N * (specShift + jit * 0.25));
    float th = dot(Ts, normalize(L + normalize(-vViewPos)));
    float sp = pow(max(0.0, sqrt(max(0.0, 1.0 - th * th))), specExp);
    sp = smoothstep(0.5, 0.62, sp) * smoothstep(-0.1, 0.35, ndl) * (1.0 - ao);
    col += mix(base.rgb, vec3(1.0), 0.55) * sp * specStr * maxc(keyCol);
  }
#endif
#ifdef CLS_METAL
  {
    vec3 mc = texture2D(matcap, N.xy * 0.48 + 0.5).rgb;
    col = mix(col, (base.rgb * mc * 1.5 + mc * 0.12) * clamp(maxc(keyCol) + maxc(irr), 0.2, 1.2), 0.85);
  }
#endif
#ifndef CLS_FLAT
  if (rimOn > 0.5) {
    float rim;
    if (rimDepth > 0.5) {                   // in front of something further away, a few pixels across the edge
      float px = rimWidth * 1.6 / max(-vViewPos.z, 0.2);
      rim = step(0.06, vViewPos.z - viewZAt(depthTex, suv + normalize(N.xy + 1e-5) * px / resolution));
    } else rim = smoothstep(0.72, 0.86, 1.0 - max(N.z, 0.0));   // lite: from the view angle
    float side = mix(0.35, 1.0, smoothstep(-0.3, 0.4, ndl));
    vec3 rc = clamp(mix(base.rgb, vec3(1.0), 0.35) * rim * rimStrength * side * clamp(maxc(keyCol) * 1.4, 0.25, 1.0), 0.0, 1.0);
    col = 1.0 - (1.0 - min(col, vec3(1.0))) * (1.0 - rc);      // screen: brightens, never past white
  }
#endif
  float l = dot(col, vec3(0.2126, 0.7152, 0.0722));             // grade: saturation and a soft S-curve
  col = max(mix(vec3(l), col, sat), 0.0);
  vec3 sc = clamp(col, 0.0, 1.0); col = mix(col, col + (sc * sc * (3.0 - 2.0 * sc) - sc), contrast);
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
  vec2 dir = normalize((projectionMatrix * vec4(normalize(transformedNormal), 0.0)).xy + 1e-6);
  gl_Position.xy += dir * outlinePx * widthScale * clamp(1.4 / gl_Position.w, 0.35, 1.4) * 2.0 / resolution * gl_Position.w;
}`;
const OUTLINE_FRAG = /* glsl */`
uniform sampler2D map; uniform vec3 baseColor; uniform float alphaCut; uniform float outlineDark; uniform float opacity;
varying vec2 vUv;
void main() {
  vec4 base = vec4(baseColor, 1.0) * texture2D(map, vUv);
  if (base.a < alphaCut) discard;
  float l = dot(base.rgb, vec3(0.299, 0.587, 0.114));
  gl_FragColor = vec4(max(mix(vec3(l), base.rgb, 1.25) * vec3(0.9, 0.82, 1.0) * outlineDark, 0.0), opacity);
  #include <tonemapping_fragment>
  #include <colorspace_fragment>
}`;

const FS_VERT = `varying vec2 vUv; void main(){ vUv = uv; gl_Position = vec4(position.xy, 0.0, 1.0); }`;

function makeMatcap() {          // toon metal: dark body, a hard bright band and a small hot spot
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
}

// phones and tablets: a touch screen with no mouse
export function prefersLiteLook() {
  try { return matchMedia("(pointer: coarse)").matches && !matchMedia("(any-pointer: fine)").matches; } catch { return false; }
}

// keyRef: the key light (colour x intensity / PI, brightest channel) at which she shows her texture's full colour.
// bloom: only for an opaque canvas (it draws the frame through a render target).
export function createToonLook(renderer, { keyRef = 1.5 / Math.PI, bloom = false, quality = "auto" } = {}) {
  const P = { ...DEFAULTS };
  const WHITE = new THREE.DataTexture(new Uint8Array([255, 255, 255, 255]), 1, 1); WHITE.needsUpdate = true;
  const G = {
    resolution: { value: new THREE.Vector2(1, 1) }, camNear: { value: 0.1 }, camFar: { value: 40 }, projY: { value: 1 },
    depthTex: { value: WHITE }, hairDepthTex: { value: WHITE }, matcap: { value: makeMatcap() },
    keyRef: { value: keyRef }, rimOn: { value: 1 }, rimDepth: { value: 1 }, aoOn: { value: 1 }, hairShOn: { value: 1 },
  };
  for (const k of Object.keys(DEFAULTS)) G[k] = { value: DEFAULTS[k] };
  let enabled = true, quality_ = quality, lite = false;
  const avatars = new Map();     // vrm -> { root, entries: [{ mesh, orig, toon, depth }], face uniforms, head, headInv }

  // ---- materials. Uniforms read the MToon material's own values through getters, so changes to it show at once.
  function makeToon(m, cls, A) {
    const defines = { ["CLS_" + cls.toUpperCase()]: 1 };
    if (m.shadeMultiplyTexture) defines.HAS_SHADEMAP = 1;
    if (m.emissiveMap) defines.HAS_EMISSIVE = 1;
    const emiss = new THREE.Color(), white = new THREE.Color(1, 1, 1), grey = new THREE.Color(0.8, 0.8, 0.8);
    const live = (get) => ({ get value() { return get(); }, set value(_) { /* the MToon material owns it */ } });
    const mat = new THREE.ShaderMaterial({
      name: `${m.name} [toon]`, defines, lights: true,
      uniforms: {
        ...THREE.UniformsUtils.clone(THREE.UniformsLib.lights), ...G, ...A.face,
        map: live(() => m.map || WHITE), baseColor: live(() => m.color || white), opacity: live(() => m.opacity ?? 1),
        alphaCut: live(() => (m.alphaTest > 0 ? m.alphaTest : m.transparent ? 0.001 : -1)),
        shadeMap: live(() => m.shadeMultiplyTexture || WHITE), shadeColor: live(() => m.shadeColorFactor || grey),
        shift: live(() => (cls === "skin" || cls === "face" ? 0 : (m.shadingShiftFactor ?? 0) * 0.5)),
        emissiveMap: live(() => m.emissiveMap || WHITE),
        emissive: live(() => (m.emissive ? emiss.copy(m.emissive).multiplyScalar(m.emissiveIntensity ?? 1) : emiss.setRGB(0, 0, 0))),
      },
      vertexShader: TOON_VERT, fragmentShader: TOON_FRAG,
      transparent: m.transparent, depthWrite: m.depthWrite, depthTest: m.depthTest, side: m.side,
    });
    mat.userData.cls = cls;
    mat.map = m.map; if (m.alphaTest > 0) mat.alphaTest = m.alphaTest;   // the shadow pass cuts hair cards by these
    return mat;
  }
  function makeOutline(m) {
    const mat = new THREE.ShaderMaterial({
      name: `${m.name} [outline]`,
      uniforms: {
        map: { get value() { return m.map || WHITE; }, set value(_) {} },
        baseColor: { get value() { return m.color; }, set value(_) {} },
        opacity: { get value() { return m.opacity ?? 1; }, set value(_) {} },
        alphaCut: { value: m.alphaTest > 0 ? m.alphaTest : 0.5 },
        outlinePx: G.outlinePx, outlineDark: G.outlineDark, resolution: G.resolution,
        widthScale: { value: THREE.MathUtils.clamp((m.outlineWidthFactor || 0.0015) / 0.0015, 0.4, 1.4) },
      },
      vertexShader: OUTLINE_VERT, fragmentShader: OUTLINE_FRAG, side: THREE.BackSide, transparent: m.transparent,
    });
    mat.userData.isOutline = true;
    return mat;
  }
  // depth-only stand-ins for the avatar passes; transparent (blended) materials and outlines draw no depth
  function makeDepth(m, cls) {
    const d = new THREE.MeshDepthMaterial({ map: m.map || null, alphaTest: m.alphaTest > 0 ? m.alphaTest : 0, side: m.side, colorWrite: false });
    d.userData.cls = cls;
    d.userData.writes = !(m.isOutline || /Outline/.test(m.name || "")) && !(m.transparent && !(m.alphaTest > 0));
    return d;
  }
  const isMToon = (m) => m?.isMToonMaterial || m?.type === "MToonMaterial";

  function buildEntry(A, mesh) {
    const mats = [].concat(mesh.material);
    if (!mats.some(isMToon)) return null;
    const toon = [], depth = [];
    for (const m of mats) {
      if (!isMToon(m)) { toon.push(m); depth.push(makeDepth(m, "other")); continue; }
      const outline = m.isOutline || /Outline/.test(m.name || "");
      const cls = outline ? "outline" : classify(m.name);
      toon.push(outline ? makeOutline(m) : makeToon(m, cls, A));
      depth.push(makeDepth(m, cls));
    }
    const arr = Array.isArray(mesh.material);
    return { mesh, orig: mesh.material, toon: arr ? toon : toon[0], depth: arr ? depth : depth[0], list: toon, dlist: depth, srcs: mats };
  }
  function disposeEntry(e) { for (const m of [...e.list, ...e.dlist]) if (!e.srcs.includes(m)) m.dispose(); }

  // ---- the face: an ellipsoid fitted to the face mesh in its bind pose, carried along by the head bone every frame
  function setupFace(A, vrm) {
    A.face = {
      faceOn: { value: 0 }, worldToFace: { value: new THREE.Matrix4() }, faceToWorld: { value: new THREE.Matrix3() },
      faceCenter: { value: new THREE.Vector3() }, faceRadii: { value: new THREE.Vector3(0.08, 0.1, 0.09) },
    };
    let face = null;
    vrm.scene.traverse((o) => { if (o.isSkinnedMesh && [].concat(o.material).some((m) => !m.isOutline && classify(m.name) === "face")) face = o; });
    const head = vrm.humanoid?.getRawBoneNode?.("head");
    const idx = face && head ? face.skeleton.bones.indexOf(head) : -1;
    if (idx < 0) return;
    A.head = head; A.headInv = face.skeleton.boneInverses[idx];
    // in bind space: only the face material's vertices
    const geo = face.geometry, pos = geo.attributes.position, mats = [].concat(face.material), used = new Set();
    const isFace = (m) => !m.isOutline && classify(m.name) === "face";
    if (geo.groups.length) {
      for (const g of geo.groups) if (isFace(mats[g.materialIndex]))
        for (let i = g.start; i < g.start + g.count; i++) used.add(geo.index ? geo.index.getX(i) : i);
    } else for (let i = 0; i < pos.count; i++) used.add(i);
    const box = new THREE.Box3(), p = new THREE.Vector3();
    for (const i of used) box.expandByPoint(p.fromBufferAttribute(pos, i).applyMatrix4(face.bindMatrix));
    if (box.isEmpty()) return;
    const c = box.getCenter(new THREE.Vector3()), sz = box.getSize(new THREE.Vector3());
    const fwd = vrm.meta?.metaVersion === "0" ? -1 : 1;   // VRM 0.x models face -z in their own space, 1.0 face +z
    // the face mesh reaches the ears: centre the ellipsoid a little behind the face's front, over the cheeks
    A.face.faceCenter.value.set(c.x, c.y + sz.y * 0.05, (fwd > 0 ? box.max.z : box.min.z) - fwd * sz.z * 0.55);
    A.face.faceRadii.value.set(sz.x * 0.5, sz.y * 0.55, sz.z * 0.55);
    A.face.faceOn.value = 1;
  }
  const tmpM = new THREE.Matrix4();
  function updateFace(A) {
    if (!A.head) return;
    tmpM.multiplyMatrices(A.head.matrixWorld, A.headInv);      // bind space -> world, as the skinning does it
    A.face.faceToWorld.value.setFromMatrix4(tmpM);
    A.face.worldToFace.value.copy(tmpM).invert();
  }

  function attach(vrm) {
    if (!vrm || avatars.has(vrm)) return;
    const A = { vrm, entries: [] };
    setupFace(A, vrm);
    vrm.scene.traverse((o) => { if (o.isMesh) { const e = buildEntry(A, o); if (e) A.entries.push(e); } });
    avatars.set(vrm, A);
  }
  function detach(vrm) {
    const A = avatars.get(vrm); if (!A) return;
    for (const e of A.entries) { if (e.mesh.material === e.toon || e.mesh.material === e.depth) e.mesh.material = e.orig; disposeEntry(e); }
    avatars.delete(vrm);
  }

  // ---- render targets
  let depthRT = null, hairRT = null, sceneRT = null, bright = null, blurA = [], blurB = [], size = new THREE.Vector2(), tw = 0, th = 0;
  function targets(w, h) {
    if (w === tw && h === th) return;
    tw = w; th = h;
    [depthRT, hairRT, sceneRT, bright, ...blurA, ...blurB].forEach((t) => t?.dispose());
    const dt = () => new THREE.DepthTexture(w, h, THREE.UnsignedIntType);
    depthRT = new THREE.WebGLRenderTarget(w, h, { depthTexture: dt() });
    hairRT = new THREE.WebGLRenderTarget(w, h, { depthTexture: dt() });
    sceneRT = bright = null; blurA = []; blurB = [];
  }
  function bloomTargets() {
    if (sceneRT) return;
    sceneRT = new THREE.WebGLRenderTarget(tw, th, { type: THREE.HalfFloatType, samples: 4 });
    bright = new THREE.WebGLRenderTarget(tw >> 1, th >> 1, { type: THREE.HalfFloatType });
    for (let i = 0; i < 3; i++) {
      const s = 2 << i, w = Math.max(1, tw / s | 0), h = Math.max(1, th / s | 0);
      blurA.push(new THREE.WebGLRenderTarget(w, h, { type: THREE.HalfFloatType }));
      blurB.push(new THREE.WebGLRenderTarget(w, h, { type: THREE.HalfFloatType }));
    }
  }
  const fsCam = new THREE.OrthographicCamera(-1, 1, 1, -1, 0, 1);
  const fsScene = new THREE.Scene(), fsQuad = new THREE.Mesh(new THREE.PlaneGeometry(2, 2)); fsScene.add(fsQuad);
  const brightMat = new THREE.ShaderMaterial({
    uniforms: { src: { value: null }, threshold: { value: 1 } }, vertexShader: FS_VERT, depthTest: false, depthWrite: false,
    fragmentShader: `uniform sampler2D src; uniform float threshold; varying vec2 vUv;
      void main(){ vec3 c = texture2D(src, vUv).rgb; gl_FragColor = vec4(c * smoothstep(threshold, threshold + 0.35, max(c.r, max(c.g, c.b))), 1.0); }` });
  const blurMat = new THREE.ShaderMaterial({
    uniforms: { src: { value: null }, dir: { value: new THREE.Vector2() } }, vertexShader: FS_VERT, depthTest: false, depthWrite: false,
    fragmentShader: `uniform sampler2D src; uniform vec2 dir; varying vec2 vUv;
      void main(){ vec3 c = texture2D(src, vUv).rgb * 0.227027;
        c += (texture2D(src, vUv + dir * 1.3846).rgb + texture2D(src, vUv - dir * 1.3846).rgb) * 0.3162162;
        c += (texture2D(src, vUv + dir * 3.2308).rgb + texture2D(src, vUv - dir * 3.2308).rgb) * 0.0702703;
        gl_FragColor = vec4(c, 1.0); }` });
  const compMat = new THREE.ShaderMaterial({
    uniforms: { src: { value: null }, b0: { value: null }, b1: { value: null }, b2: { value: null }, strength: { value: 0.5 } },
    vertexShader: FS_VERT, depthTest: false, depthWrite: false,
    fragmentShader: `uniform sampler2D src, b0, b1, b2; uniform float strength; varying vec2 vUv;
      void main(){ vec3 b = texture2D(b0, vUv).rgb * 0.5 + texture2D(b1, vUv).rgb * 0.8 + texture2D(b2, vUv).rgb;
        gl_FragColor = vec4(texture2D(src, vUv).rgb + b * strength, 1.0);
        #include <tonemapping_fragment>
        #include <colorspace_fragment>
      }` });
  const pass = (mat, target) => { fsQuad.material = mat; renderer.setRenderTarget(target); renderer.render(fsScene, fsCam); };

  // ---- one frame
  function setMaterials(which, hairOnly = false) {
    for (const A of avatars.values()) for (const e of A.entries) {
      if (which === "orig") { e.mesh.material = e.orig; continue; }
      if (which === "depth") {
        for (const d of e.dlist) d.visible = d.userData.writes && (!hairOnly || d.userData.cls === "hair");
        e.mesh.material = e.depth;
        continue;
      }
      // toon: follow the original's visibility and blending, which the app may change (fades, hiding a part)
      e.srcs.forEach((m, i) => { const t = e.list[i]; if (t !== m) { t.visible = m.visible; t.transparent = m.transparent; t.depthWrite = m.depthWrite; } });
      e.mesh.material = e.toon;
    }
  }
  function depthPass(target, camera, hairOnly) {
    setMaterials("depth", hairOnly);
    const auto = renderer.autoClear;
    renderer.setRenderTarget(target); renderer.clear(true, true, false);
    renderer.autoClear = false;
    try { for (const A of avatars.values()) if (A.vrm.scene.visible && A.vrm.scene.parent) renderer.render(A.vrm.scene, camera); }
    finally { renderer.autoClear = auto; }
  }
  // drawFn draws the frame as the app always has (into whatever target is current)
  function draw(camera, drawFn) {
    const live = [...avatars.values()].filter((A) => A.vrm.scene.visible && A.vrm.scene.parent);
    if (!enabled || !live.length) { drawFn(); return; }
    // a model whose materials the app replaced since attach: build it again
    for (const A of live) if (A.entries.some((e) => e.mesh.material !== e.orig)) { const v = A.vrm; detach(v); attach(v); }
    lite = quality_ === "lite" || (quality_ === "auto" && prefersLiteLook());
    renderer.getDrawingBufferSize(size);
    targets(size.x, size.y);
    G.resolution.value.copy(size);
    G.camNear.value = camera.near; G.camFar.value = camera.far; G.projY.value = camera.projectionMatrix.elements[5];
    for (const A of live) { A.vrm.scene.updateWorldMatrix(true, true); updateFace(A); }
    const out = renderer.getRenderTarget();
    const useDepth = !lite && (P.rimStrength > 0 || P.aoStrength > 0);
    try {
      G.depthTex.value = WHITE; G.hairDepthTex.value = WHITE;
      if (useDepth) depthPass(depthRT, camera, false);
      if (P.hairShPx > 0) depthPass(hairRT, camera, true);
      G.depthTex.value = useDepth ? depthRT.depthTexture : WHITE;
      G.hairDepthTex.value = P.hairShPx > 0 ? hairRT.depthTexture : WHITE;
      G.rimDepth.value = useDepth ? 1 : 0; G.rimOn.value = P.rimStrength > 0 ? 1 : 0;
      G.aoOn.value = useDepth && P.aoStrength > 0 ? 1 : 0; G.hairShOn.value = P.hairShPx > 0 ? 1 : 0;
      setMaterials("toon");
      if (bloom && !lite && P.bloomStrength > 0) {
        bloomTargets();
        renderer.setRenderTarget(sceneRT); drawFn();
        brightMat.uniforms.src.value = sceneRT.texture; brightMat.uniforms.threshold.value = P.bloomThreshold; pass(brightMat, bright);
        let src = bright;
        for (let i = 0; i < 3; i++) {
          blurMat.uniforms.src.value = src.texture; blurMat.uniforms.dir.value.set(1 / blurA[i].width, 0); pass(blurMat, blurA[i]);
          blurMat.uniforms.src.value = blurA[i].texture; blurMat.uniforms.dir.value.set(0, 1 / blurA[i].height); pass(blurMat, blurB[i]);
          src = blurB[i];
        }
        Object.assign(compMat.uniforms.src, { value: sceneRT.texture });
        compMat.uniforms.b0.value = blurB[0].texture; compMat.uniforms.b1.value = blurB[1].texture; compMat.uniforms.b2.value = blurB[2].texture;
        compMat.uniforms.strength.value = P.bloomStrength;
        pass(compMat, out);
      } else {
        renderer.setRenderTarget(out); drawFn();
      }
    } finally {
      setMaterials("orig");
      renderer.setRenderTarget(out);
    }
  }

  return {
    attach, detach, draw,
    setEnabled(on) { enabled = !!on; },
    get enabled() { return enabled; },
    // "auto" (lite on touch-only devices), "full" or "lite"
    setQuality(q) { quality_ = q === "full" || q === "lite" ? q : "auto"; },
    get lite() { return lite; },
    setKeyRef(v) { G.keyRef.value = Math.max(1e-3, +v || keyRef); },
    set(params = {}) { for (const [k, v] of Object.entries(params)) if (k in P) { P[k] = +v; G[k].value = +v; } },
    params: () => ({ ...P }),
    dispose() {
      for (const v of [...avatars.keys()]) detach(v);
      [depthRT, hairRT, sceneRT, bright, ...blurA, ...blurB].forEach((t) => t?.dispose());
      [brightMat, blurMat, compMat].forEach((m) => m.dispose());
      G.matcap.value.dispose(); WHITE.dispose();
    },
  };
}
