// A mind as constellations around its core -- vendored from Lumi (server/static/mind_map.js), Chewyb27's
// own renderer, so Lumilite's mind map works the same as Lumi's. Lumilite changes, kept small and marked "Lumilite":
//   * procsFor names Lumilite's modules instead of Lumi's
//   * opts.palette is merged over PALETTE (and opts.palette.bg over BG), so the user's palette colours the map
//   * the legend lists only the kinds of star Lumilite has
//   * destroy() stops the frame loop and frees the renderer (the palette can change live)
//   * coreSphere copes with fewer than two points (a brand-new companion)
//   * neutral wording throughout (the companion can be any gender); the self-knowledge constellation is "Self"
//
// Everything on it means something:
//   the core      the present moment: colour = the palette's own (Lumilite: no mood), brightness steady,
//                 breathing = how busy the companion is right now
//   position      what a memory is about: alike memories sit together, so each
//                 constellation is a real topic (named by what it's about: mind_viz._named_groups)
//   distance      how important it is to the companion: standing memories, the self-knowledge and the
//                 people the companion cares about at the heart; what the companion recalls often drifts
//                 inward over time; songs and videos watched together at the edge
//   size, glow    importance too
//   lines         each memory to the ones it is most like
//   bright stars  memories the companion is recalling right now
//   pale links    associations: memories the companion recalled together (remembered per screen)
//   outer ring    the services the companion talks to; calls travel out (blue) and answers
//                 come back (amber). Faint ones are just health checks.
//   grey cloud    idle attention: when the companion acts, the core beams to one of these
//                 stars and it flies to the job; a new one fades in a few seconds later
//   ripples       the voice going out (pink); sound or a message coming in (cyan)
//   core sphere   the standing memories and personality traits on a slowly turning geodesic
//                 sphere around the core (it follows the personality sheet as it changes); it
//                 breathes with the core and swells when one of them is used. The self-knowledge
//                 sits just outside it
//   crystals      inside it, the main processes (the files that do the work), sized by how
//                 many others call them and linked by who calls whom in the code; outside it,
//                 the services the companion uses, in constellations by job facing the processes that use
//                 them and coloured by where they run (cloud / PC / laptop / Pi). A live event
//                 lights what did the work. The Aa button hides or shows all the names.
//
// createMindMap(host, { threeUrl, mode: "card" | "overlay", onClose, onMeta, voiceLevel })
//   voiceLevel  optional () => 0..1, the voice's loudness this frame (Lumi's UI passes its lip sync level)
//   onSplit     optional: adds a split-screen button to the overlay's controls and calls this when it's pressed
//   card     a card on a page; click/tap it for full screen with an orbit camera
//   overlay  already full screen inside host; the close button calls onClose
// .feed({ self, nodes, events }) with Lumi's /api/mind/graph + /api/hermes/activity +
// /api/version (lumi), /api/mind/nodes (nodes) and new /api/mind/events (events) --
// see Lumi's server/process/mind_viz.py and mind_events.py.

const BG = 0x080b10;

// ---------------------------------------------------------------- palette
// Each colour means one kind of thing. Lumi's own colours -- blues, a little teal, white -- carry what is closest to
// the companion; what is further from the companion (songs, videos, people) is allowed to wander off them. kb: knowledge stars take a
// hue per constellation from [centre, range, saturation, lightness].
// Lumi's own colours: silver-white with sky-blue ends (Lumi's hair), teal, deep blue. The sphere of standing memories and
// traits is white like its lattice, the self-knowledge bright sky blue just outside it, the processes teal inside
// it, everything else sky blue and blue, deepening to dark blue out at the edge (people stay gold).
const PALETTE = {
  store: { memory: 0xffffff, journal: 0x8fb4ff, thought: 0xbfeaff, idea: 0x5fe3cf, conversation: 0x3ea8ff,
    moment: 0x72c4ff, person: 0xffb35c, song: 0x3f5bff, video: 0x5468e8, sitting: 0x404fb4, game: 0x45d1c2, topic: 0x6a78ff },
  kb: [0.555, 0.035, 0.9, 0.65], trait: 0xe6f4ff, lattice: 0xffffff, self: 0x42bbff, proc: 0x4fe3cf, recall: 0xffffff, assoc: 0x9fd8ff,
  where: { cloud: 0x9fd4ff, PC: 0xb39bff, laptop: 0xffc47a, Pi: 0x6fe8b0 },
  label: "rgba(176,224,255,.82)",
};
const OUT_COLOR = 0x6fc8ff;      // leaving the companion
const IN_COLOR = 0xffb86b;       // coming back / arriving
const IDLE_COLOR = 0xc8ccd4;     // the idle cloud: light grey
const CAT_COLOR = {
  llm: 0xb69cff, voice: 0xff9fd2, senses: 0x7fe0ff, agent: 0x8796ff, data: 0x6fd8a8, media: 0xff7a7a,
  social: 0x8fa7ff, home: 0xf5c542, body: 0xffb36b, tool: 0xa9b8ff, probe: 0x56627a, other: 0x8d9aab,
};

const RING_R = 3.85;
const RING_TILT = 0.32;                   // the service ring is tilted so it frames the galaxy
const RING_SECTOR = {
  llm: 0, voice: 1.0, senses: 1.45, body: 1.75, agent: 2.15, tool: 2.75, data: 3.65,
  media: 4.45, social: 4.85, home: 5.25, other: 5.65, probe: 5.95,
};

// The idle cloud: a big sphere of grey stars, mostly toward its surface and none near the core,
// breathing with a slow noise pattern over the sphere.
const POOL = 1400, POOL_R = 4.0, POOL_SHELL = 0.14;  // radius from POOL_INNER to 1 of POOL_R, by u^POOL_SHELL (smaller = more at the surface)
const POOL_INNER = 0.45;
// Idle stars nearer the camera than the centre fade out: gone this far in front of it, whole again this close.
const POOL_NEAR_HIDE = [2.6, 1.1];
const POOL_GLOW = 0.46, POOL_SIZE = 0.034;
// While the companion thinks (a model call is open) or talks, the cloud brightens and breathes deeper.
const POOL_BUSY_GLOW = 0.9, POOL_BUSY_BREATH = 2.2;   // extra brightness / breathing depth at full stir
const RESPAWN_S = [3, 6], FADE_IN_S = 1.8;
const BEAM_S = 0.5, BEAM_LEAD_S = 0.22;               // the core's command beam, and when the star sets off

// ---------------------------------------------------------------- the pipeline
// When the server sends `processes` (mind_viz.pipeline): the standing memories and personality traits sit on a
// geodesic sphere around the core -- as many points as there are of them, joined to their nearest neighbours -- and
// the main processes (the files that do the work) float inside it as small turning crystals, linked by who calls
// whom in the code. A live event lights the process that did it and runs a pulse in along the link from whoever
// was just active and calls it, so a chat reads: app -> llm_scr -> context_store / knowledge_base -> tts.
const CORE_SPHERE_R = 0.9, PROC_R = 0.62;
const CORE_SPHERE_SPIN = 0.05;   // radians a second: the sphere of memories and traits turns slowly (about 2 min a turn)
// The sphere breathes with the core (same rhythm), and swells once when a standing memory or trait is in play.
const SHELL_BREATH = 0.022, SHELL_PULSE = 0.1;
// While the companion talks (or sings) the sphere and the core follow the voice's loudness, like the lip sync: how much bigger at
// full voice, and how fast they follow it up and settle back (seconds). Talking takes the sphere over from its breathing
// and pulses (TALK_IN_S / TALK_OUT_S to hand over and back); speech rarely gets past ~0.5, so the level is lifted
// (VOICE_GAIN) before it's used. The idle cloud breathes deeper with it (in and out) and brightens too.
const SHELL_VOICE = 0.16, VOICE_ATTACK_S = 0.035, VOICE_RELEASE_S = 0.12, VOICE_GAIN = 1.8;
const TALK_IN_S = 0.15, TALK_OUT_S = 0.7, TALK_HOLD_S = 0.35;
const POOL_VOICE_DEPTH = 2.6, POOL_VOICE_GLOW = 1.1;
// Its pattern also runs faster while the companion talks: up to this many times its resting speed (eased, so it never jumps).
const POOL_VOICE_SPEED = 3.5;
// How warm a process stays while the room activity uses it (0..1 heat; a live event lights it to 1).
const ACTIVITY_WARM = 0.28;
const STREAM_COLOR = 0xbfeaff;   // the reply streaming in from the model   // below the 0.3 that brings a process's name forward, so names don't flicker
// A faint glow in the colours filling the sphere: resting opacity, extra when it pulses, size (x its radius), colour.
const CORE_FILL = [0.2, 0.1, 2.25, 0x9fd6ff];
// The people the companion knows each wear a soft glow of their own: opacity at rest, extra while recalled, size (x importance).
const PERSON_GLOW = [0.24, 0.4, 0.7];
// Its lattice is drawn as thin tubes (WebGL lines are always one pixel), so it can be thicker than the other lines.
const LATTICE_R = 0.006, LATTICE_GLOW = 0.42;
// The far half of the sphere (lattice and stars) and of the processes inside it (crystals and links) dims on top of
// the depth fade, down to this much less at the very back, so the near half reads clearly over it.
const SHELL_BACK = 0.8;
// Lines (and crystals, glows) beyond the centre, seen from the camera, fade with depth so the far side doesn't
// clutter the near: full brightness up to the centre, a fifth or so at the back of the map. A black fog does it --
// with additive blending, fading toward black is just dimming. The stars' shaders do the same with uFade.
const DEPTH_FADE = 3.6;
const FADE_GLSL = `
  uniform vec2 uFade;   // where the fade starts (the centre's distance from the camera) and where it is complete
  float depthFade(float depth) { return 1.0 - clamp((depth - uFade.x) / (uFade.y - uFade.x), 0.0, 1.0); }`;
// The self-knowledge ("Self") sits just outside the sphere, keeping its own shape.
const SELF_FROM_R = CORE_SPHERE_R * (1 + SHELL_PULSE + 3 * SHELL_BREATH) + 0.06, SELF_SPREAD = 0.55;   // clear of the sphere at its fullest swell
// The services around the companion (mind_viz.SERVICES): constellations of crystals -- icosahedra, unlike the processes'
// octahedra -- coloured by where they run. Each constellation sits just outside the sphere, facing the processes it
// serves; every crystal is joined to the constellation's centre, and one line runs from the centre to each process.
const SVC_R = CORE_SPHERE_R + 0.95;
const SVC_HALO = [0.09, 0.22, 0.55];   // the glow at a constellation's centre: resting opacity, extra while in use, size
// Lumilite: the modules (luminite/*.py), as mindviz.PROCESSES names them.
function procsFor(e) {
  switch (e.kind) {
    case "svc":
      if (e.cat === "probe") return [];
      return [{ llm: "llm", voice: "tts", agent: "hermes", social: "discord_bot" }[e.cat] || "llm"];
    case "recall": return ["mind_store"];
    case "form": return ["mind_store"];
    case "thought": return ["persona"];
    case "idea": return ["persona"];
    case "tool": return ["tools", ...(e.phase === "ask" ? ["approvals"] : [])];
    case "step": return e.proc ? [e.proc] : ["agent"];
    case "stream": return ["llm"];
    case "speak": return ["tts"];
    case "hear": return [e.source === "discord" ? "discord_bot" : "server"];
    case "agent": return ["hermes"];
    default: return [];
  }
}

// ---------------------------------------------------------------- helpers
function hash(str) {
  let h = 2166136261;
  for (let i = 0; i < str.length; i++) { h ^= str.charCodeAt(i); h = Math.imul(h, 16777619); }
  return h >>> 0;
}
function rng(seed) {
  let s = seed >>> 0 || 1;
  return () => { s = (Math.imul(s, 1664525) + 1013904223) >>> 0; return s / 4294967296; };
}
function gauss(r) {
  const u = Math.max(1e-6, r()), v = r();
  return Math.sqrt(-2 * Math.log(u)) * Math.cos(2 * Math.PI * v);
}
const clamp01 = (v) => Math.max(0, Math.min(1, v));
function esc(value) {
  return String(value ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
}

// The idle cloud's breathing: a smooth noise over the sphere, the same in the shader and here. The patches are a
// few tens of degrees across, so neighbouring stars rise and fall together while the rest of the sphere does
// something else. depth is 1 at rest and grows while the companion is thinking or talking.
const POOL_BREATH = 0.085;
const BREATH_DETAIL = 1.65;   // how fine the patches are (higher = smaller patches, more variety between neighbours)
const BF = [4.6, 6.4, 8.9].map((f) => f * BREATH_DETAIL);
function breathAt(x, y, z, t, depth = 1) {
  const a = Math.sin((x * 1.7 + y * 0.3 - z * 1.1) * BF[0] + t * 0.31);
  const b = Math.sin((-x * 0.6 + y * 1.4 + z * 0.8) * BF[1] - t * 0.27) * 0.6;
  const c = Math.sin((x * 0.9 - y * 1.2 + z * 1.5) * BF[2] + t * 0.23) * 0.4;
  return 1 + POOL_BREATH * depth * (a + b + c) / 2;
}
const BREATH_GLSL = `
  float breathAt(vec3 d, float t, float depth) {
    float a = sin(dot(d, vec3(1.7, 0.3, -1.1)) * ${BF[0].toFixed(3)} + t * 0.31);
    float b = sin(dot(d, vec3(-0.6, 1.4, 0.8)) * ${BF[1].toFixed(3)} - t * 0.27) * 0.6;
    float c = sin(dot(d, vec3(0.9, -1.2, 1.5)) * ${BF[2].toFixed(3)} + t * 0.23) * 0.4;
    return 1.0 + ${POOL_BREATH.toFixed(3)} * depth * (a + b + c) / 2.0;
  }`;

// Every memory star drifts a little: a smooth 3D vector field over space whose features are about one
// constellation across (STAR_DRIFT_SCALE per unit), so stars near each other move together while the next
// region over moves differently. amp grows a little while the companion thinks or talks.
const STAR_DRIFT = 0.018, STAR_DRIFT_SCALE = 2.0;   // stars 0.1 apart move nearly as one; 0.4 apart, quite differently
// Near the core (what matters most to the companion) stars hold almost still; the drift builds up toward the edge.
const DRIFT_NEAR = 0.15, DRIFT_FROM_R = 0.4, DRIFT_FULL_R = 2.6;
function driftAt(x, y, z, t, amp, out, k) {
  const f = STAR_DRIFT_SCALE;
  out[k] = (Math.sin((y * 1.6 + z * 1.15) * f + t * 0.37) + 0.6 * Math.sin((x * 2.3 - z * 1.3) * f + t * 0.53)) * amp;
  out[k + 1] = (Math.sin((z * 1.45 + x * 1.05) * f + t * 0.41 + 1.3) + 0.6 * Math.sin((y * 2.1 + x * 1.6) * f - t * 0.47)) * amp;
  out[k + 2] = (Math.sin((x * 1.7 + y * 0.9) * f + t * 0.33 + 2.1) + 0.6 * Math.sin((z * 2.4 - y * 1.1) * f + t * 0.59)) * amp;
}

// Soft light: a gaussian that reaches exactly zero at the edge, so nothing has a rim.
function lightTexture(THREE, kind = "glow") {
  const N = 128, c = document.createElement("canvas");
  c.width = c.height = N;
  const g = c.getContext("2d"), img = g.createImageData(N, N);
  for (let y = 0; y < N; y++) for (let x = 0; x < N; x++) {
    const dx = (x + 0.5) / N * 2 - 1, dy = (y + 0.5) / N * 2 - 1, r = Math.hypot(dx, dy);
    let v = 0;
    if (r < 1) {
      const edge = 1 - r * r;
      v = kind === "ring" ? Math.exp(-(((r - 0.78) / 0.09) ** 2)) * edge
        : kind === "fill" ? Math.pow(edge, 1.6)          // a broad, even glow, for filling a volume
        : (Math.exp(-r * r * 9) * 0.85 + Math.exp(-r * r * 2.6) * 0.25) * edge;
    }
    const i = (y * N + x) * 4;
    img.data[i] = img.data[i + 1] = img.data[i + 2] = 255;
    img.data[i + 3] = Math.round(255 * Math.min(1, v));
  }
  g.putImageData(img, 0, 0);
  return new THREE.CanvasTexture(c);
}

const STAR_FRAGMENT = `
  varying vec3 vColor; varying float vGlow;
  void main() {
    vec2 p = gl_PointCoord * 2.0 - 1.0;
    float r2 = dot(p, p);
    if (r2 >= 1.0) discard;
    float light = (exp(-r2 * 10.0) + 0.22 * exp(-r2 * 3.0)) * (1.0 - r2);
    gl_FragColor = vec4(vColor * light * vGlow, 1.0);
  }`;

// Stars: per-point colour, size (world units) and brightness, added onto the opaque scene.
function starMaterial(THREE) {
  return new THREE.ShaderMaterial({
    uniforms: { uScale: { value: 400 }, uFade: { value: new THREE.Vector2(8, 12) } },
    vertexShader: `
      attribute vec3 aColor; attribute float aSize; attribute float aGlow;
      varying vec3 vColor; varying float vGlow;
      uniform float uScale;
      ${FADE_GLSL}
      void main() {
        vec4 mv = modelViewMatrix * vec4(position, 1.0);
        vColor = aColor; vGlow = aGlow * depthFade(-mv.z);
        gl_PointSize = max(1.5, aSize * uScale / max(0.1, -mv.z));
        gl_Position = projectionMatrix * mv;
      }`,
    fragmentShader: STAR_FRAGMENT,
    transparent: true, depthWrite: false, depthTest: false, blending: THREE.AdditiveBlending,
  });
}

// A faint, wide halo around each memory star, drawn from the same points: alone it's barely there, but where a
// constellation's stars crowd together the halos add up, so a cluster glows softly in its own shape.
// The sphere's stars have none (the sphere has its own glow), and a halo is no bigger than a middling star's, so the
// big stars near the core don't merge into one ball of light.
const HALO_SIZE = 6, HALO_GLOW = 0.075, HALO_MAX_STAR = 0.09;
// New memories wear a brighter, slightly wider aura: up to (1 + NEW_AURA) on the day they formed, fading over days.
const NEW_AURA = 2.2, NEW_AURA_DAYS = 2.5;
// Memories the companion has recalled often glow brighter: full extra at RECALL_BRIGHT_AT recalls (log scale).
const RECALL_GLOW = 0.55, RECALL_BRIGHT_AT = 25;
function haloMaterial(THREE) {
  return new THREE.ShaderMaterial({
    uniforms: { uScale: { value: 400 }, uFade: { value: new THREE.Vector2(8, 12) } },
    vertexShader: `
      attribute vec3 aColor; attribute float aSize; attribute float aGlow; attribute float aHalo;
      varying vec3 vColor; varying float vGlow;
      uniform float uScale;
      ${FADE_GLSL}
      void main() {
        vec4 mv = modelViewMatrix * vec4(position, 1.0);
        vColor = aColor; vGlow = aHalo * min(aGlow, 1.5) * ${HALO_GLOW.toFixed(3)} * depthFade(-mv.z);
        gl_PointSize = step(0.001, aHalo) * (0.8 + 0.2 * aHalo) * min(aSize, ${HALO_MAX_STAR.toFixed(2)}) * ${HALO_SIZE.toFixed(1)} * uScale / max(0.1, -mv.z);
        gl_Position = projectionMatrix * mv;
      }`,
    fragmentShader: `
      varying vec3 vColor; varying float vGlow;
      void main() {
        vec2 p = gl_PointCoord * 2.0 - 1.0;
        float r2 = dot(p, p);
        if (r2 >= 1.0) discard;
        float e = 1.0 - r2;
        gl_FragColor = vec4(vColor * e * e * vGlow, 1.0);
      }`,
    transparent: true, depthWrite: false, depthTest: false, blending: THREE.AdditiveBlending,
  });
}

// The idle cloud: each star is a direction and a radius; the shader breathes it.
function poolMaterial(THREE) {
  return new THREE.ShaderMaterial({
    uniforms: { uScale: { value: 400 }, uTime: { value: 0 }, uColor: { value: new THREE.Color(IDLE_COLOR) },
                uStir: { value: 0 }, uVoice: { value: 0 }, uFade: { value: new THREE.Vector2(8, 12) } },
    vertexShader: `
      attribute float aRad; attribute float aGlow;
      uniform float uScale; uniform float uTime; uniform vec3 uColor; uniform float uStir; uniform float uVoice;
      varying vec3 vColor; varying float vGlow;
      ${BREATH_GLSL}
      ${FADE_GLSL}
      void main() {
        vec3 d = normalize(position);
        vColor = uColor;
        vGlow = aGlow * (0.75 + 0.25 * sin(dot(d, vec3(2.3, -1.7, 1.1)) * 3.0 + uTime * 0.4))
              * (1.0 + ${POOL_BUSY_GLOW.toFixed(2)} * uStir) * (1.0 + ${POOL_VOICE_GLOW.toFixed(2)} * uVoice);
        // the voice deepens its breathing, in and out alike, syllable by syllable
        float depth = 1.0 + ${POOL_BUSY_BREATH.toFixed(2)} * uStir + ${POOL_VOICE_DEPTH.toFixed(2)} * uVoice;
        vec4 mv = modelViewMatrix * vec4(d * aRad * breathAt(d, uTime, depth), 1.0);
        // and the ones between the camera and the centre go: they'd only sit over everything else
        vGlow *= depthFade(-mv.z) * smoothstep(uFade.x - ${POOL_NEAR_HIDE[0].toFixed(2)}, uFade.x - ${POOL_NEAR_HIDE[1].toFixed(2)}, -mv.z);
        gl_PointSize = max(1.0, ${POOL_SIZE.toFixed(3)} * uScale / max(0.1, -mv.z));
        gl_Position = projectionMatrix * mv;
      }`,
    fragmentShader: STAR_FRAGMENT,
    transparent: true, depthWrite: false, depthTest: false, blending: THREE.AdditiveBlending,
  });
}

// One line per event for the feed. Never says what anyone said -- events don't carry it.
function describe(e) {
  const t = (e.titles || [])[0];
  switch (e.kind) {
    case "svc":
      if (e.cat === "probe") return null;
      return e.dir === "out"
        ? ["out", `↗ ${e.service} · ${e.method || ""} ${e.path || ""}`]
        : ["in", `↙ ${e.service} · ${e.error ? e.error : e.status ?? ""} · ${e.ms ?? "?"} ms`];
    case "recall": {
      const where = { kb: "knowledge", journal: "journal", memory: "standing memories" }[e.store] || e.store;
      return ["recall", `✦ recalled ${(e.ids || []).length} from ${where}${t && e.store !== "memory" ? ` · ${t}` : ""}`];
    }
    case "form": return ["recall", `＋ new memory · ${e.title || ""}`];
    case "thought": return ["thought", `💭 ${e.source === "reply" ? "before replying: " : e.source === "tv" ? "watching: "
      : e.source && e.source !== "idle" ? `${e.source.replace(/_/g, " ")}: ` : ""}${e.text || ""}`];
    case "activity": return ["thought", `🏠 now ${e.label || String(e.activity || "").replace(/_/g, " ")}`];
    case "step": case "stream": return null;
    case "idea": return ["thought", `💡 idea · ${e.text || ""}`];
    case "tool": return e.phase === "start" ? ["out", `⚙ ${e.name}`] : ["in", `⚙ ${e.name} done · ${e.ms} ms${e.ok ? "" : " (failed)"}`];
    case "mcp": return e.phase === "start" ? ["in", `⇠ agent called ${e.name}`] : ["out", `⇢ ${e.name} answered · ${e.ms} ms`];
    case "speak": return e.phase === "start" ? ["voice", `🗣 speaking · ${e.chars} characters`] : null;
    case "hear": return ["in", e.source === "speech" ? (e.phase === "start" ? "👂 hearing speech" : null)
      : `👂 ${e.source === "discord" ? "Discord message" : "chat message"} arrived`];
    case "agent":
      if (e.type === "prompt") return ["out", "⇢ handed a task to the agent"];
      if (e.type === "tool.start") return ["in", `⚙ agent · ${e.name}`];
      if (e.type === "message.complete") return ["in", "⇠ agent replied"];
      return null;
    default: return null;
  }
}

// ---------------------------------------------------------------- layout
// Position is the meaning map from Lumi's server (mind_viz._meaning_map): a 3D
// layout of how alike the memories are -- alike memories form a constellation (named
// after its most central memory) -- where the distance from the core in the middle
// is how important a memory is to the companion (mind_viz._importance).
const LABEL_CHARS = 34;

function norm3(a) { const l = Math.hypot(...a) || 1; return a.map((x) => x / l); }

// How important a memory is to the companion (the server's importance score; older servers: a rough guess).
function presence(n) {
  if (n.importance !== undefined) return clamp01(n.importance);
  if (n.store === "memory") return 1;
  return clamp01(n.strength ?? 0.4);
}

function layout(data) {
  const list = data.nodes;
  for (const n of list) {
    // an older server without the map: a stable random spot, so it still draws
    if (!(Array.isArray(n.pos) && n.pos.length === 3)) {
      const r = rng(hash(n.id));
      n.pos = norm3([gauss(r), gauss(r) * 0.6, gauss(r)]).map((v) => v * (0.8 + 1.6 * (1 - presence(n))));
    }
  }
  const groups = (data.groups || []).map((g, gi) => {
    const members = list.filter((n) => n.grp === gi);
    const c = [0, 1, 2].map((k) => members.reduce((s_, m) => s_ + m.pos[k], 0) / Math.max(1, members.length));
    const out = norm3(c), dist = Math.hypot(...c);
    const name = String(g.name || "Related memories");   // the server names each one (mind_viz._named_groups)
    return {
      key: `g${gi}`, members, count: members.length, wave: Math.sin(gi * 2.3), heat: 0,
      name: name.length > LABEL_CHARS ? `${name.slice(0, LABEL_CHARS - 1)}…` : name,
      labelPos: out.map((v) => v * (dist + 0.22)),
    };
  });
  for (const n of list) n.group = groups[n.grp] || null;
  return groups;
}

// ---------------------------------------------------------------- styles (injected once; no page CSS needed)
const CSS = `
/* the card, legend and close button use the hidden attribute; their own display rules must not beat it */
.lumi-brain [hidden] { display: none !important; }
.lumi-brain { position: relative; flex: 1; min-height: 260px; overflow: hidden; cursor: zoom-in;
  border-radius: 8px; background: #080b10; font-family: system-ui, -apple-system, "Segoe UI", sans-serif;
  color: #e6edf3; -webkit-user-select: none; user-select: none; touch-action: none; }
.lumi-brain .lb-stage, .lumi-brain .lb-stage canvas { position: absolute; inset: 0; display: block; }
.lumi-brain.offline .lb-stage { opacity: .4; }
.lumi-brain .lb-labels { position: absolute; inset: 0; pointer-events: none; overflow: hidden; }
.lb-label { position: absolute; left: 0; top: 0; opacity: 0; white-space: nowrap; font-size: 6.8px; color: rgba(216,224,255,.7);
  text-shadow: 0 0 4px #000; transition: opacity .3s, color .3s; will-change: transform; }
.lb-label.group { font-size: 7.2px; letter-spacing: .02em; color: var(--lb-group, rgba(214,202,255,.78)); }
.lb-label.group.self { color: var(--lb-self, rgba(110,200,255,.95)); }
.lb-label.svc { color: rgba(150,164,210,.65); }
.lb-label.proc { font-family: ui-monospace, "SFMono-Regular", Consolas, monospace; color: var(--lb-proc, rgba(127,240,224,.75)); }
.lumi-brain.no-text .lb-labels { display: none; }
.lb-label.svcgroup { font-size: 7.4px; letter-spacing: .06em; text-transform: uppercase; color: rgba(200,214,240,.7); }
.lb-label.svc.crystal { color: rgba(205,215,235,.7); }
.lb-label.svc.faint { color: rgba(110,120,140,.5); font-size: 6px; }
.lb-label.lit { color: #fff; }
.lumi-brain .lb-hud { position: absolute; left: 10px; right: 10px; bottom: 8px; pointer-events: none;
  display: flex; flex-direction: column; gap: 1px; font-size: 7.6px; }
.lumi-brain .lb-top { display: flex; gap: 10px; color: #8d9aab; }
.lumi-brain .lb-top .lb-line { color: #e6edf3; opacity: .8; }
.lumi-brain .lb-feed { display: flex; flex-direction: column-reverse; gap: 1px; }
.lb-ev { white-space: nowrap; overflow: hidden; text-overflow: ellipsis; opacity: .85; color: #b9c4d6;
  animation: lb-in .4s ease-out; }
.lb-ev.out { color: #8fd3ff; } .lb-ev.in { color: #ffc98a; } .lb-ev.recall { color: #d9c2ff; }
.lb-ev.thought { color: #b6f6ff; } .lb-ev.voice { color: #ffb3dc; }
@keyframes lb-in { from { opacity: 0; transform: translateY(4px); } }
.lumi-brain .lb-fail { position: absolute; inset: 0; display: grid; place-items: center; color: #8d9aab;
  font-size: 12px; padding: 20px; text-align: center; }
.lumi-brain.full { position: fixed; inset: 0; z-index: 1000; border-radius: 0; cursor: grab; height: auto !important; }
.lumi-brain.full.overlay { position: absolute; z-index: auto; }
.lumi-brain.full:active { cursor: grabbing; }
.lumi-brain.full .lb-hud { left: 18px; bottom: 16px; right: auto; max-width: min(640px, 70%); font-size: 8.8px; }
.lumi-brain.full .lb-top { font-size: 9.2px; margin-bottom: 3px; }
.lumi-brain.full .lb-now { display: none; }      /* the state panel says it in full screen */
.lumi-brain .lb-state { position: absolute; right: 18px; bottom: 16px; max-width: min(360px, 40%); text-align: right;
  pointer-events: none; display: flex; flex-direction: column; gap: 3px; }
.lumi-brain:not(.full) .lb-state { display: none; }
.lb-state .lb-doing { font-size: 13px; letter-spacing: .02em; color: #e8f4ff; text-shadow: 0 0 10px rgba(110,200,255,.55); }
.lb-state .lb-doing i { display: inline-block; width: 7px; height: 7px; border-radius: 50%; margin-right: 7px; vertical-align: 1px;
  background: var(--c, #6ec8ff); box-shadow: 0 0 8px var(--c, #6ec8ff); animation: lb-beat 1.6s steps(19) infinite; }
.lb-state .lb-room { font-size: 9px; color: #9fb2c8; }
.lb-state .lb-detail { font-size: 8.4px; color: #7f91a8; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
/* Lumilite: stepped, about 12 changes a second. Smooth, it ran at the display's rate (144 Hz here) and each step of it
   redrew the window: most of what the map cost the GPU */
@keyframes lb-beat { 50% { opacity: .45; } }
/* narrow (a split screen, a phone): no legend; the state goes top left so it doesn't sit on the feed */
.lumi-brain.full { container-type: size; }
@container (max-width: 620px) {
  .lumi-brain.full .lb-legend { display: none; }
  .lumi-brain .lb-state { top: 16px; bottom: auto; left: 18px; right: 70px; max-width: none; text-align: left; }
  .lumi-brain.full .lb-hud { max-width: calc(100% - 36px); }
}
.lumi-brain .lb-close { position: absolute; top: 12px; right: 14px; width: 36px; height: 36px; border-radius: 50%;
  border: 1px solid #243040; background: rgba(19,26,34,.8); color: #e6edf3; font-size: 16px; cursor: pointer; z-index: 3; }
.lumi-brain .lb-close:hover { background: #212b37; }
.lumi-brain .lb-zoom { position: absolute; right: 14px; top: 50%; transform: translateY(-50%); z-index: 3;
  display: flex; flex-direction: column; gap: 8px; }
.lumi-brain .lb-zoom button { width: 44px; height: 44px; border-radius: 50%; border: 1px solid #243040;
  background: rgba(19,26,34,.8); color: #e6edf3; font-size: 20px; line-height: 1; cursor: pointer;
  touch-action: manipulation; }
.lumi-brain .lb-zoom button:active { background: #2a3648; }
.lumi-brain .lb-zoom button[data-zoom="text"] { font-size: 14px; }
.lumi-brain.no-text .lb-zoom button[data-zoom="text"] { opacity: .45; text-decoration: line-through; }
.lumi-brain .lb-zoom button[data-zoom="split"] { font-size: 15px; }
.lumi-brain .lb-zoom button[data-zoom="split"].on { background: #23415c; border-color: #3f7fb0; }
.lumi-brain .lb-legend { position: absolute; top: 14px; left: 18px; display: flex; flex-direction: column; gap: 4px;
  max-width: calc(100% - 80px); font-size: 7.6px; color: #8d9aab; pointer-events: none; }
.lb-key { display: flex; flex-wrap: wrap; gap: 3px 14px; }
.lb-legend i { display: inline-block; width: 7px; height: 7px; border-radius: 50%; margin-right: 4px;
  background: var(--c); box-shadow: 0 0 6px var(--c); }
.lb-legend em { font-style: normal; opacity: .7; }
.lumi-brain .lb-tip { position: absolute; z-index: 2; pointer-events: none; max-width: 300px; padding: 7px 9px;
  border-radius: 7px; background: rgba(19,26,34,.92); border: 1px solid #243040; font-size: 8.8px;
  display: flex; flex-direction: column; gap: 2px; }
.lumi-brain .lb-tip span { color: #8d9aab; font-size: 8px; }
.lumi-brain .lb-tip p { margin: 2px 0 3px; color: #c9d2e0; font-size: 8.4px; line-height: 1.45; }
`;
function injectCss() {
  if (document.getElementById("lumi-mind-map-css")) return;
  const style = document.createElement("style");
  style.id = "lumi-mind-map-css";
  style.textContent = CSS;
  document.head.appendChild(style);
}

// ---------------------------------------------------------------- the map
// The colour key in the legend, from the palette in use.
function legendKey(pal) {
  const hex = (v) => `#${v.toString(16).padStart(6, "0")}`;
  const kb = `hsl(${Math.round(pal.kb[0] * 360)} ${Math.round(pal.kb[2] * 100)}% ${Math.round(pal.kb[3] * 100)}%)`;
  const s = pal.store;
  const item = (c, text) => `<span><i style="--c:${c}"></i>${text}</span>`;
  return [
    item("#fff1c9", "core: now · breathing is how busy the companion is"),
    item(hex(s.memory), "standing memories"), item(hex(pal.trait), "personality traits"), item(hex(pal.self), "self-knowledge"),
    item(hex(pal.proc), "processes (files), lit when working"), item(kb, "knowledge"),
    item(hex(s.journal), "journal days"), item(hex(s.thought), "thoughts"), item("#c8ccd4", "idle attention"),
    `<span>services: ${Object.entries(pal.where).map(([w, c]) => `<i style="--c:${hex(c)}"></i>${w}`).join(" ")}</span>`,
  ].join("");
}

export function createMindMap(host, opts = {}) {
  injectCss();
  const overlayMode = opts.mode === "overlay";
  // Lumilite: the user's palette over Lumi's own colours
  const pal = { ...PALETTE, ...(opts.palette || {}), store: { ...PALETTE.store, ...((opts.palette || {}).store || {}) },
                where: { ...PALETTE.where, ...((opts.palette || {}).where || {}) } };
  const bg = pal.bg ?? BG;
  // the floating text (constellation, process and service names): on unless this screen turned it off
  const TEXT_KEY = "lumi-mind-text";
  let showText = true;
  try { showText = localStorage.getItem(TEXT_KEY) !== "off"; } catch { /* storage off */ }
  host.innerHTML = `
    <div class="lumi-brain${overlayMode ? " full overlay" : ""}${showText ? "" : " no-text"}" title="${overlayMode ? "" : "Click for full screen"}"
         style="background:#${bg.toString(16).padStart(6, "0")};--lb-group:${pal.label};--lb-self:#${pal.self.toString(16).padStart(6, "0")};--lb-proc:#${pal.proc.toString(16).padStart(6, "0")}c0">
      <div class="lb-stage"></div>
      <div class="lb-labels"></div>
      <div class="lb-hud">
        <div class="lb-top"><span class="lb-line"></span><span class="lb-now"></span></div>
        <div class="lb-feed"></div>
      </div>
      <div class="lb-state"><div class="lb-doing"></div><div class="lb-room"></div><div class="lb-detail"></div></div>
      <div class="lb-tip" hidden></div>
      <button class="lb-close" title="Close (Esc)" ${overlayMode ? "" : "hidden"}>✕</button>
      <div class="lb-zoom" ${overlayMode ? "" : "hidden"}>
        <button data-zoom="in" title="Zoom in" aria-label="Zoom in">＋</button>
        <button data-zoom="out" title="Zoom out" aria-label="Zoom out">－</button>
        <button data-zoom="home" title="Back to the whole map" aria-label="Reset view">⟲</button>
        <button data-zoom="text" title="Show or hide the names" aria-label="Show or hide the names">Aa</button>
        ${opts.onSplit ? `<button data-zoom="split" title="Split the screen" aria-label="Split the screen">◫</button>` : ""}
      </div>
      <div class="lb-legend" ${overlayMode ? "" : "hidden"}>
        <div class="lb-key">${legendKey(pal)}</div>
        <div class="lb-key">
          <span>together: alike</span><span>closer to the core, bigger, brighter: more important to the companion</span>
          <span>lines: most alike</span><span>bright: being recalled now</span>
          <span>pale links: recalled together</span>
          <span><i style="--c:#6fc8ff"></i>call going out</span><span><i style="--c:#ffb86b"></i>answer coming in</span>
          <span><i style="--c:#ff9fd2"></i>the voice</span><span><i style="--c:#7fe0ff"></i>something heard</span>
        </div>
        <em>drag to orbit · right-drag to pan · scroll, pinch, double-tap or ＋/－ to zoom · hover or tap a star · Esc to close</em>
      </div>
    </div>`;
  const wrap = host.firstElementChild;
  const stage = wrap.querySelector(".lb-stage");
  const labelsEl = wrap.querySelector(".lb-labels");
  const lineEl = wrap.querySelector(".lb-line");
  const nowEl = wrap.querySelector(".lb-now");
  const stateEls = { doing: wrap.querySelector(".lb-doing"), room: wrap.querySelector(".lb-room"),
                     detail: wrap.querySelector(".lb-detail") };
  let roomNow = null, agentNow = {}, thinkingNow = false, stateShown = "";
  const feedEl = wrap.querySelector(".lb-feed");
  const tipEl = wrap.querySelector(".lb-tip");
  const closeBtn = wrap.querySelector(".lb-close");
  const legendEl = wrap.querySelector(".lb-legend");
  const zoomEl = wrap.querySelector(".lb-zoom");

  let T = null, renderer = null, scene, camera, starMat, haloMat, poolMat, glowTex, ringTex, halos = null;
  let failed = false, visible = false, full = overlayMode;
  const pending = {};
  let online = true;

  // stars
  let nodesRev = null, nodes = [], byId = new Map(), groups = [], groupLabels = [], starGeo = null, stars = null, heat = null;
  let starNow = null;              // each star's position this frame (its place on the map + the drift)
  // the pipeline: processes inside the core sphere
  let procs = [], procByKey = new Map(), procGroup = null, procLinks = null, procLinkList = [], procPick = null;
  let svcCrystals = [], svcGroupLabels = [], svcLines = null, svcLineList = [], svcPick = null;
  const drift = new Float32Array(3);
  let lines = null, linePairs = [];
  // associations: memories recalled together, kept per screen
  const ASSOC_MAX = 300, ASSOC_KEY = "lumi-mind-assoc";
  const assoc = new Map();
  let assocLines = null, assocDirty = true;
  try { for (const [k, v] of JSON.parse(localStorage.getItem(ASSOC_KEY) || "[]")) assoc.set(k, v); } catch { /* none yet */ }
  // sparks
  const SPARKS = 320;
  let sparkGeo = null;
  const spark = [];
  // the idle cloud, and the core's command beams to it
  let poolGeo = null;
  const pool = { rad: null, glow: null, state: null, respawnAt: null, fadeAt: null };
  const BEAMS = 48;
  let beamGeo = null;
  const beam = [];
  const departures = [];          // [time, from, to, color, opts]: stars about to leave the cloud
  // outer ring
  const services = new Map();
  let corePin, coreGlow, coreHaze, coreFill;
  const ripples = [];
  let speaking = 0, hearing = 0, lastRipple = 0;
  // activity -> pulse
  let energy = 0, act = 0, phase = 0, flare = 0;
  let stir = 0;                   // 0..1: how much the companion is thinking/talking right now (the idle cloud follows it)
  let shellPulse = 0, shellScale = 1, shellLit = 0;   // the core sphere: a swell when a standing memory or trait is used
  let voice = 0;                  // 0..1: how loud the voice is right now (opts.voiceLevel, the lip sync's level)
  let talk = 0, voiceAt = -1e9;   // 0..1: how much the voice has taken the sphere over; when it was last heard
  let poolTime = 0, poolSpeed = 1;  // the idle cloud's own clock: its noise runs faster while the companion talks
  const scheduled = [];
  let seenEventId = 0, seenLast = 0;
  const feed = [];
  let clock = 0, lastMs = 0;
  let coreCol = null;

  const HOME_RADIUS = 8.4;
  let shellGroup = null;           // the core sphere's lattice tubes
  let personGlows = [];            // [node, sprite]: the glow around each person
  let camDir = null;               // unit vector from the centre toward the camera
  const orbit = { theta: 0.5, phi: 1.02, radius: HOME_RADIUS, zoomTo: HOME_RADIUS, tx: 0, ty: 0, tz: 0, vt: 0, vp: 0,
                  lastInput: -1e9 };
  const ZOOM_MIN = 1.5, ZOOM_MAX = 18;
  function zoomBy(factor) {          // < 1 closer, > 1 further
    orbit.zoomTo = Math.min(ZOOM_MAX, Math.max(ZOOM_MIN, orbit.zoomTo * factor));
    orbit.lastInput = clock;
  }
  const CORE = [0, 0, 0];

  // ------------------------------------------------------------ setup
  import(opts.threeUrl || "three").then((mod) => {
    T = mod;
    try {
      renderer = new T.WebGLRenderer({ antialias: true, alpha: false, powerPreference: "low-power" });
    } catch (err) {
      failed = true;
      stage.innerHTML = `<div class="lb-fail">This screen can't do WebGL, so the mind can't be drawn here.</div>`;
      return;
    }
    renderer.setClearColor(bg, 1);
    stage.appendChild(renderer.domElement);
    scene = new T.Scene();
    scene.fog = new T.Fog(0x000000, HOME_RADIUS, HOME_RADIUS + DEPTH_FADE);
    camera = new T.PerspectiveCamera(45, 1, 0.05, 100);
    glowTex = lightTexture(T);
    ringTex = lightTexture(T, "ring");
    starMat = starMaterial(T);
    haloMat = haloMaterial(T);
    poolMat = poolMaterial(T);
    coreCol = new T.Color(pal.self);   // Lumilite: the core takes the palette's colour; there is no mood
    camDir = new T.Vector3(0, 0, 1);

    const sprite = (opacity) => new T.Sprite(new T.SpriteMaterial({ map: glowTex, transparent: true, opacity,
      depthWrite: false, depthTest: false, blending: T.AdditiveBlending }));
    coreHaze = sprite(0.12); coreGlow = sprite(0.5); corePin = sprite(1);
    coreFill = sprite(CORE_FILL[0]);
    coreFill.material.map = lightTexture(T, "fill");
    coreFill.material.color.setHex(CORE_FILL[3]);
    coreFill.renderOrder = -1;
    scene.add(coreFill, coreHaze, coreGlow, corePin);

    // the service ring itself: a faint circle so the outer stars read as one ring
    const ringPts = [];
    for (let i = 0; i <= 160; i++) ringPts.push(new T.Vector3(...ringPoint((i / 160) * Math.PI * 2)));
    scene.add(new T.Line(new T.BufferGeometry().setFromPoints(ringPts),
      new T.LineBasicMaterial({ color: 0x2a3550, transparent: true, opacity: 0.5, depthWrite: false })));

    buildPool();

    beamGeo = new T.BufferGeometry();
    beamGeo.setAttribute("position", new T.BufferAttribute(new Float32Array(BEAMS * 6), 3));
    beamGeo.setAttribute("color", new T.BufferAttribute(new Float32Array(BEAMS * 6), 3));
    for (let i = 0; i < BEAMS; i++) beam.push({ alive: false });
    const beams = new T.LineSegments(beamGeo, new T.LineBasicMaterial({ vertexColors: true, transparent: true,
      depthWrite: false, depthTest: false, blending: T.AdditiveBlending }));
    beams.frustumCulled = false;
    beams.renderOrder = 2;
    scene.add(beams);

    sparkGeo = new T.BufferGeometry();
    sparkGeo.setAttribute("position", new T.BufferAttribute(new Float32Array(SPARKS * 3), 3));
    sparkGeo.setAttribute("aColor", new T.BufferAttribute(new Float32Array(SPARKS * 3), 3));
    sparkGeo.setAttribute("aSize", new T.BufferAttribute(new Float32Array(SPARKS), 1));
    sparkGeo.setAttribute("aGlow", new T.BufferAttribute(new Float32Array(SPARKS), 1));
    for (let i = 0; i < SPARKS; i++) spark.push({ alive: false });
    const sparkPts = new T.Points(sparkGeo, starMat);
    sparkPts.frustumCulled = false;
    sparkPts.renderOrder = 3;
    scene.add(sparkPts);

    bindInput();
    resize();
    apply(pending);
    requestAnimationFrame(frame);
  }).catch((err) => {
    failed = true;
    stage.innerHTML = `<div class="lb-fail">Couldn't load the 3D library (${esc(err.message || err)}).</div>`;
  });

  function ringPoint(a) {
    const x = Math.cos(a) * RING_R, z = Math.sin(a) * RING_R;
    return [x, z * Math.sin(RING_TILT), z * Math.cos(RING_TILT)];
  }

  // ------------------------------------------------------------ the idle cloud
  function placePoolStar(i, r) {
    const d = norm3([gauss(r), gauss(r), gauss(r)]);
    const rad = POOL_R * (POOL_INNER + (1 - POOL_INNER) * Math.pow(r(), POOL_SHELL));
    poolGeo.attributes.position.array.set(d, i * 3);
    pool.rad[i] = rad;
  }

  function buildPool() {
    poolGeo = new T.BufferGeometry();
    poolGeo.setAttribute("position", new T.BufferAttribute(new Float32Array(POOL * 3), 3));   // direction
    poolGeo.setAttribute("aRad", new T.BufferAttribute(new Float32Array(POOL), 1));
    poolGeo.setAttribute("aGlow", new T.BufferAttribute(new Float32Array(POOL), 1));
    pool.rad = poolGeo.attributes.aRad.array;
    pool.glow = poolGeo.attributes.aGlow.array;
    pool.state = new Uint8Array(POOL);          // 0 idle, 1 taken, 2 fading in
    pool.respawnAt = new Float32Array(POOL);
    pool.fadeAt = new Float32Array(POOL);
    const r = rng(20261025);
    for (let i = 0; i < POOL; i++) { placePoolStar(i, r); pool.glow[i] = POOL_GLOW; }
    const pts = new T.Points(poolGeo, poolMat);
    pts.frustumCulled = false;
    pts.renderOrder = 0;
    scene.add(pts);
  }

  function poolPosition(i) {
    const d = poolGeo.attributes.position.array, k = i * 3;
    const s = pool.rad[i] * breathAt(d[k], d[k + 1], d[k + 2], poolTime, 1 + POOL_BUSY_BREATH * stir + POOL_VOICE_DEPTH * voice * talk);
    return [d[k] * s, d[k + 1] * s, d[k + 2] * s];
  }

  // Takes the idle star nearest to where the job is (of a few picked at random).
  function takeFromPool(to) {
    let best = -1, bestD = Infinity;
    for (let tries = 0; tries < 18; tries++) {
      const i = (Math.random() * POOL) | 0;
      if (pool.state[i] !== 0) continue;
      const p = poolPosition(i);
      const d = (p[0] - to[0]) ** 2 + (p[1] - to[1]) ** 2 + (p[2] - to[2]) ** 2;
      if (d < bestD) { bestD = d; best = i; }
    }
    if (best < 0) return null;
    const from = poolPosition(best);
    pool.state[best] = 1;
    pool.glow[best] = 0;
    pool.respawnAt[best] = clock + RESPAWN_S[0] + Math.random() * (RESPAWN_S[1] - RESPAWN_S[0]);
    return from;
  }

  // The core beams to an idle star, as if telling it to act; a moment later it flies to the job.
  function dispatch(to, color, sparkOpts = {}) {
    const from = takeFromPool(to);
    if (!from) { launch(CORE, to, color, sparkOpts); return; }
    const k = beam.findIndex((b) => !b.alive);
    if (k >= 0) beam[k] = { alive: true, to: from, t0: clock };
    departures.push([clock + BEAM_LEAD_S, from, to, color, sparkOpts]);
  }

  // ------------------------------------------------------------ stars
  function colorFor(n) {
    const c = new T.Color();
    if (n.self) return c.setHex(pal.self);
    if (n.store === "trait") return c.setHex(pal.trait);
    if (pal.store[n.store]) return c.setHex(pal.store[n.store]);
    const [hue, range, sat, light] = pal.kb;   // knowledge: tinted by its group
    return c.setHSL((hue + range * (n.group ? n.group.wave : 0) + 1) % 1, n.group ? sat : sat * 0.6, light);
  }

  function buildStars(data) {
    if (stars) { scene.remove(stars, halos); starGeo.dispose(); }
    if (lines) { scene.remove(lines); lines.geometry.dispose(); lines.material.dispose(); }
    nodes = data.nodes.map((n) => ({ ...n }));
    const pipelineMode = Array.isArray(data.processes) && data.processes.length > 0;
    if (pipelineMode) {
      for (const t of data.traits || []) nodes.push({ ...t, store: "trait", importance: 0.85, cluster: "Personality" });
    }
    if (pipelineMode) {   // the self-knowledge, just outside the sphere: moved out along its own directions, keeping its shape
      const self = (data.groups || []).findIndex((g) => g.name === "Self");
      const members = nodes.filter((n) => self >= 0 && n.grp === self && Array.isArray(n.pos) && n.store !== "memory");
      const rMin = Math.min(...members.map((n) => Math.hypot(...n.pos)));
      for (const n of members) {
        n.self = true;
        const r = Math.hypot(...n.pos) || 1, want = SELF_FROM_R + (r - rMin) * SELF_SPREAD;
        n.pos = n.pos.map((v) => v / r * want);
      }
    }
    groups = layout({ ...data, nodes });
    let lattice = [];
    if (pipelineMode) lattice = coreSphere(nodes.filter((n) => n.store === "memory" || n.store === "trait"));
    byId = new Map();
    nodes.forEach((n, i) => {
      n.i = i;
      byId.set(n.id, n);
      for (const m of n.members || []) byId.set(m, n);       // a video's star answers for all its notes
    });

    const N = nodes.length;
    const pos = new Float32Array(N * 3), col = new Float32Array(N * 3), size = new Float32Array(N), glow = new Float32Array(N);
    heat = new Float32Array(N);
    starNow = pos;
    for (const n of nodes) {
      pos.set(n.pos, n.i * 3);
      n.color = colorFor(n);
      col.set([n.color.r, n.color.g, n.color.b], n.i * 3);
      // the more important a memory is to the companion, the bigger and brighter its star
      const imp = presence(n);
      n.baseSize = ({ memory: 0.16, person: 0.14, sitting: 0.06, moment: 0.08, trait: 0.1 }[n.store] ?? 0.1) * (0.55 + 0.6 * imp);
      n.rest = 0.32 + 0.75 * imp + (n.self ? 0.35 : 0);
      // what the companion keeps coming back to shines brighter (the core sphere is recalled every turn, so not those)
      n.often = clamp01(Math.log1p(n.recalls || 0) / Math.log1p(RECALL_BRIGHT_AT));
      if (!n.onSphere && n.store !== "memory") { n.rest += RECALL_GLOW * n.often; n.baseSize *= 1 + 0.25 * n.often; }
      if (n.onSphere) { n.baseSize *= 1.3; n.rest += 0.25; }   // the sphere's nodes: a little bigger and brighter
      size[n.i] = n.baseSize; glow[n.i] = n.rest;
    }
    starGeo = new T.BufferGeometry();
    starGeo.setAttribute("position", new T.BufferAttribute(pos, 3));
    starGeo.setAttribute("aColor", new T.BufferAttribute(col, 3));
    starGeo.setAttribute("aSize", new T.BufferAttribute(size, 1));
    starGeo.setAttribute("aGlow", new T.BufferAttribute(glow, 1));
    // the halo: none on the core sphere; stronger the newer a memory is (NEW_AURA, fading over NEW_AURA_DAYS)
    const nowS = Date.now() / 1000;
    starGeo.setAttribute("aHalo", new T.BufferAttribute(Float32Array.from(nodes, (n) => {
      if (n.onSphere) return 0;
      const age = n.t ? Math.max(0, nowS - n.t) / 86400 : Infinity;
      return 1 + NEW_AURA * Math.exp(-age / NEW_AURA_DAYS);
    }), 1));
    stars = new T.Points(starGeo, starMat);
    halos = new T.Points(starGeo, haloMat);
    halos.renderOrder = 0;
    scene.add(halos);
    stars.renderOrder = 2;
    scene.add(stars);

    // lines: each memory to the ones it is most like (brighter = more alike); standing memories to the core
    linePairs = [];
    for (const [i, j, sim] of data.links || []) {
      // the self-knowledge's own links draw brighter, like its stars
      if (nodes[i] && nodes[j]) linePairs.push({ a: nodes[i], b: nodes[j],
        base: (0.03 + 0.2 * clamp01((sim - 0.2) / 0.6)) * (nodes[i].self && nodes[j].self ? 2.2 : 1) });
    }
    if (!lattice.length) for (const n of nodes) if (n.store === "memory") linePairs.push({ a: n, b: null, base: 0.15 });
    buildLattice(lattice);
    for (const [, sp] of personGlows) { scene.remove(sp); sp.material.dispose(); }
    personGlows = nodes.filter((n) => n.store === "person").map((n) => {
      const sp = new T.Sprite(new T.SpriteMaterial({ map: glowTex, color: n.color, transparent: true, opacity: PERSON_GLOW[0],
        depthWrite: false, depthTest: false, blending: T.AdditiveBlending }));
      sp.scale.setScalar(PERSON_GLOW[2] * (0.6 + 0.6 * presence(n)));
      sp.renderOrder = 1;
      scene.add(sp);
      return [n, sp];
    });
    // one label per name: constellations the server named alike ("Videos from DougDoug") share one, at their middle
    for (const l of groupLabels) l.el.remove();
    const byName = new Map();
    for (const g of groups) {
      if (!byName.has(g.name)) byName.set(g.name, []);
      byName.get(g.name).push(g);
    }
    groupLabels = [...byName.entries()].map(([name, gs]) => {
      const el = document.createElement("div");
      el.className = `lb-label group${name === "Self" ? " self" : ""}`;
      el.textContent = name;
      labelsEl.appendChild(el);
      const w = gs.reduce((t, g) => t + g.count, 0);
      const pos = [0, 1, 2].map((k) => gs.reduce((t, g) => t + g.labelPos[k] * g.count, 0) / w);
      return { el, groups: gs, pos, count: w, heat: 0 };
    });
    const lp = new Float32Array(linePairs.length * 6);
    linePairs.forEach((l, j) => { lp.set(l.a.pos, j * 6); lp.set(l.b ? l.b.pos : CORE, j * 6 + 3); });
    const lg = new T.BufferGeometry();
    lg.setAttribute("position", new T.BufferAttribute(lp, 3));
    lg.setAttribute("color", new T.BufferAttribute(new Float32Array(linePairs.length * 6), 3));
    lines = new T.LineSegments(lg, new T.LineBasicMaterial({ vertexColors: true, transparent: true,
      depthWrite: false, depthTest: false, blending: T.AdditiveBlending }));
    lines.renderOrder = 1;
    scene.add(lines);
    assocDirty = true;
    buildProcesses(pipelineMode ? data : null);
  }

  // The sphere's lattice: a white tube per edge, all in one group that turns and breathes like the sphere's stars
  // (which hold still otherwise, so the tubes always meet them).
  function buildLattice(edges) {
    if (shellGroup) { scene.remove(shellGroup); shellGroup.children[0].geometry.dispose(); shellGroup.children[0].material.dispose(); shellGroup = null; }
    if (!edges.length) return;
    const geo = new T.CylinderGeometry(1, 1, 1, 6, 1, true);
    // its own shader: the depth fade, and dimmer on the sphere's far side (per vertex, so a tube running front to back
    // fades along its length)
    const mat = new T.ShaderMaterial({
      uniforms: { uColor: { value: new T.Color(pal.lattice) }, uOpacity: { value: LATTICE_GLOW },
                  uCam: { value: new T.Vector3(0, 0, 1) }, uFade: { value: new T.Vector2(8, 12) } },
      vertexShader: `
        uniform vec3 uCam;
        varying float vLight;
        ${FADE_GLSL}
        void main() {
          vec4 w = modelMatrix * instanceMatrix * vec4(position, 1.0);
          vec4 mv = viewMatrix * w;
          float back = clamp(-dot(w.xyz, uCam) / ${CORE_SPHERE_R.toFixed(2)}, 0.0, 1.0);
          vLight = depthFade(-mv.z) * (1.0 - ${SHELL_BACK.toFixed(2)} * back);
          gl_Position = projectionMatrix * mv;
        }`,
      fragmentShader: `
        uniform vec3 uColor; uniform float uOpacity;
        varying float vLight;
        void main() { gl_FragColor = vec4(uColor * uOpacity * vLight, 1.0); }`,
      transparent: true, depthWrite: false, depthTest: false, blending: T.AdditiveBlending,
    });
    const mesh = new T.InstancedMesh(geo, mat, edges.length);
    const m = new T.Matrix4(), q = new T.Quaternion(), up = new T.Vector3(0, 1, 0);
    edges.forEach(([a, b], k) => {
      const pa = new T.Vector3(...a.pos), pb = new T.Vector3(...b.pos), dir = pb.clone().sub(pa);
      q.setFromUnitVectors(up, dir.clone().normalize());
      m.compose(pa.clone().add(pb).multiplyScalar(0.5), q, new T.Vector3(LATTICE_R, dir.length(), LATTICE_R));
      mesh.setMatrixAt(k, m);
    });
    mesh.frustumCulled = false;
    mesh.renderOrder = 1;
    shellGroup = new T.Group();
    shellGroup.add(mesh);
    scene.add(shellGroup);
  }

  // The sphere around the core: one point per standing memory or trait (memories and traits taking turns), evenly
  // spread, each joined to its nearest few -- a geodesic look at any count, so it follows the sheet as it changes.
  function coreSphere(items) {
    const mem = items.filter((n) => n.store === "memory"), tr = items.filter((n) => n.store === "trait");
    const order = [];
    for (let i = 0; i < Math.max(mem.length, tr.length); i++) { if (mem[i]) order.push(mem[i]); if (tr[i]) order.push(tr[i]); }
    const N = order.length;
    if (N < 2) return [];   // Lumilite: a brand-new companion can have a single trait -- no lattice yet
    order.forEach((n, i) => {
      const y = 1 - (2 * (i + 0.5)) / N, r = Math.sqrt(1 - y * y), th = i * 2.399963;
      n.pos = [Math.cos(th) * r * CORE_SPHERE_R, y * CORE_SPHERE_R, Math.sin(th) * r * CORE_SPHERE_R];
      n.onSphere = true;
    });
    const edges = new Set(), out = [];
    const d2 = (a, b) => (a.pos[0] - b.pos[0]) ** 2 + (a.pos[1] - b.pos[1]) ** 2 + (a.pos[2] - b.pos[2]) ** 2;
    for (const a of order) {
      const near = order.filter((b) => b !== a).sort((x, y) => d2(a, x) - d2(a, y));
      const limit = d2(a, near[0]) * 2.4;                 // only real neighbours, so it reads as a lattice
      for (const b of near.slice(0, 5)) {
        if (d2(a, b) > limit) break;
        const key = a.id < b.id ? `${a.id}|${b.id}` : `${b.id}|${a.id}`;
        if (!edges.has(key)) { edges.add(key); out.push([a, b]); }
      }
    }
    return out;
  }

  // The processes: small turning wireframe crystals inside the sphere, placed by a little force layout over who
  // calls whom (so the busy middle of the pipeline sits together), with links between them.
  function buildProcesses(data) {
    if (procGroup) { scene.remove(procGroup); procGroup = null; }
    if (procLinks) { scene.remove(procLinks); procLinks.geometry.dispose(); procLinks = null; }
    if (procPick) { scene.remove(procPick); procPick = null; }
    for (const pr of procs) pr.label.remove();
    procs = []; procByKey = new Map(); procLinkList = [];
    if (!data) return;
    const r = rng(7);
    procs = data.processes.map((p, i) => ({ ...p, i, heat: 0,
      pos: norm3([gauss(r), gauss(r) * 0.7, gauss(r)]).map((v) => v * PROC_R) }));
    for (const pr of procs) procByKey.set(pr.key, pr);
    for (const [a, b] of data.process_links || []) {
      const pa = procs.find((x) => x.id === a), pb = procs.find((x) => x.id === b);
      if (pa && pb) procLinkList.push({ a: pa, b: pb, heat: 0 });
    }
    for (let step = 0; step < 300; step++) {          // springs along links, push apart, held in a shell
      const F = procs.map(() => [0, 0, 0]);
      for (const a of procs) for (const b of procs) {
        if (a === b) continue;
        const d = [0, 1, 2].map((k) => a.pos[k] - b.pos[k]), l = Math.hypot(...d) + 0.02;
        for (let k = 0; k < 3; k++) F[a.i][k] += d[k] / l ** 3 * 0.0016;
      }
      for (const { a, b } of procLinkList) {
        const d = [0, 1, 2].map((k) => b.pos[k] - a.pos[k]);
        for (let k = 0; k < 3; k++) { F[a.i][k] += d[k] * 0.01; F[b.i][k] -= d[k] * 0.01; }
      }
      for (const pr of procs) {
        for (let k = 0; k < 3; k++) pr.pos[k] += F[pr.i][k];
        const l = Math.hypot(...pr.pos) || 1, want = Math.min(PROC_R, Math.max(PROC_R * 0.45, l));
        pr.pos = pr.pos.map((v) => v / l * want);
      }
    }
    procGroup = new T.Group();
    const edges = new T.EdgesGeometry(new T.OctahedronGeometry(1));
    for (const pr of procs) {
      const callers = procLinkList.filter((l) => l.b === pr).length;
      pr.size = 0.03 + 0.004 * Math.min(callers, 10);
      pr.mesh = new T.LineSegments(edges, new T.LineBasicMaterial({ color: pal.proc, transparent: true, opacity: 0.55,
        depthWrite: false, depthTest: false, blending: T.AdditiveBlending }));
      pr.mesh.position.set(...pr.pos);
      pr.mesh.scale.setScalar(pr.size);
      pr.mesh.rotation.set(pr.i * 0.7, pr.i * 1.3, 0);
      pr.mesh.renderOrder = 3;
      pr.glow = new T.Sprite(new T.SpriteMaterial({ map: glowTex, color: pal.proc, transparent: true, opacity: 0,
        depthWrite: false, depthTest: false, blending: T.AdditiveBlending }));
      pr.glow.position.set(...pr.pos);
      pr.glow.scale.setScalar(0.18);
      procGroup.add(pr.mesh, pr.glow);
      pr.label = document.createElement("div");
      pr.label.className = "lb-label proc";
      pr.label.textContent = pr.file.split("/").pop();
      labelsEl.appendChild(pr.label);
    }
    scene.add(procGroup);
    const lp = new Float32Array(procLinkList.length * 6);
    procLinkList.forEach((l, j) => { lp.set(l.a.pos, j * 6); lp.set(l.b.pos, j * 6 + 3); });
    const lg = new T.BufferGeometry();
    lg.setAttribute("position", new T.BufferAttribute(lp, 3));
    lg.setAttribute("color", new T.BufferAttribute(new Float32Array(procLinkList.length * 6), 3));
    procLinks = new T.LineSegments(lg, new T.LineBasicMaterial({ vertexColors: true, transparent: true,
      depthWrite: false, depthTest: false, blending: T.AdditiveBlending }));
    procLinks.renderOrder = 1;
    scene.add(procLinks);
    // an invisible point per process, for hover/tap
    const pg = new T.BufferGeometry();
    pg.setAttribute("position", new T.BufferAttribute(new Float32Array(procs.flatMap((pr) => pr.pos)), 3));
    procPick = new T.Points(pg, new T.PointsMaterial({ size: 0, transparent: true, opacity: 0 }));
    scene.add(procPick);
    buildServices(data);
  }

  // Each constellation of services faces the processes it serves, just outside the sphere; constellations push each
  // other (and Self) apart, so they spread round the sphere instead of piling up on its busiest side.
  function svcAnchors(groups) {
    const d = (a, b) => Math.hypot(a[0] - b[0], a[1] - b[1], a[2] - b[2]);
    const self = nodes.filter((n) => n.group?.name === "Self");
    const selfAt = self.length ? norm3([0, 1, 2].map((k) => self.reduce((t, n) => t + n.pos[k], 0))) : null;
    const dirs = [...groups.entries()].map(([g, members]) => {
      const c = [0, 1, 2].map((k) => members.reduce((t, m) => t + (m.callerProc?.pos[k] ?? 0), 0));
      const r = rng(hash(g));
      return [g, norm3(Math.hypot(...c) > 1e-3 ? c.map((v) => v + 0.15 * gauss(r)) : [gauss(r), gauss(r), gauss(r)])];
    });
    for (let step = 0; step < 200; step++) {
      for (const [, a] of dirs) {
        const f = [0, 0, 0];
        for (const [, b] of dirs) {
          if (a === b) continue;
          const dd = d(a, b) + 0.01;
          if (dd < 0.9) for (let k = 0; k < 3; k++) f[k] += (a[k] - b[k]) / dd * (0.9 - dd) * 0.2;
        }
        if (selfAt) {
          const dd = d(a, selfAt) + 0.01;
          if (dd < 0.7) for (let k = 0; k < 3; k++) f[k] += (a[k] - selfAt[k]) / dd * (0.7 - dd) * 0.2;
        }
        const v = norm3(a.map((x, k) => x + f[k]));
        for (let k = 0; k < 3; k++) a[k] = v[k];
      }
    }
    return new Map(dirs.map(([g, dir]) => [g, dir.map((v) => v * SVC_R)]));
  }

  function buildServices(data) {
    for (const sv of svcCrystals) { scene.remove(sv.mesh, sv.sprite); sv.label.remove(); services.delete(sv.name); }
    for (const l of svcGroupLabels) { l.el.remove(); scene.remove(l.halo); l.halo.material.dispose(); }
    if (svcLines) { scene.remove(svcLines); svcLines.geometry.dispose(); svcLines = null; }
    if (svcPick) { scene.remove(svcPick); svcPick = null; }
    svcCrystals = []; svcGroupLabels = []; svcLineList = [];
    const list = (data?.services || []).map((m) => ({ ...m, callerProc: procs.find((x) => x.id === m.caller) || null }));
    if (!list.length) return;
    const groups = new Map();
    for (const sv of list) { if (!groups.has(sv.group)) groups.set(sv.group, []); groups.get(sv.group).push(sv); }
    const eg = new T.EdgesGeometry(new T.IcosahedronGeometry(1, 0));
    const crystal = (m, k, pos, scale) => {
      const color = pal.where[m.where] ?? 0xcfd6e6;
      const mesh = new T.LineSegments(eg, new T.LineBasicMaterial({ color, transparent: true, opacity: 0.5,
        depthWrite: false, depthTest: false, blending: T.AdditiveBlending }));
      mesh.position.set(...pos);
      mesh.scale.setScalar(scale);
      mesh.rotation.set(k * 0.9, k * 1.7, 0);
      mesh.renderOrder = 3;
      const sprite = new T.Sprite(new T.SpriteMaterial({ map: glowTex, color, transparent: true, opacity: 0,
        depthWrite: false, depthTest: false, blending: T.AdditiveBlending }));
      sprite.position.set(...pos);
      sprite.renderOrder = 2;
      scene.add(mesh, sprite);
      const label = document.createElement("div");
      label.className = "lb-label svc crystal";
      label.textContent = m.name;
      labelsEl.appendChild(label);
      const rec = { ...m, cat: m.group, pos, mesh, sprite, label, open: 0, glow: 0, crystal: true, scale };
      services.set(m.name, rec);     // live calls to this service now land on its crystal
      svcCrystals.push(rec);
      return rec;
    };
    const anchors = svcAnchors(groups);
    for (const [gname, members] of groups) {
      const centre = anchors.get(gname);
      const spread = 0.1 + 0.05 * Math.sqrt(members.length);
      const placed = members.map((m, k) => {
        if (members.length === 1) return crystal(m, k, centre.slice(), 0.04);   // a lone service is its constellation's centre
        const yy = members.length > 1 ? 1 - (2 * (k + 0.5)) / members.length : 0, rr = Math.sqrt(1 - yy * yy), th = k * 2.399963;
        return crystal(m, k, [centre[0] + Math.cos(th) * rr * spread, centre[1] + yy * spread, centre[2] + Math.sin(th) * rr * spread], 0.04);
      });
      // a spoke from every crystal to the centre, and one line from the centre to each process the constellation
      // talks to; calls travel crystal -> centre -> process and back
      for (const rec of placed) {
        if (placed.length > 1) svcLineList.push({ a: rec.pos, b: centre, members: [rec], kind: "spoke" });
        rec.via = centre;
      }
      const byProc = new Map();
      for (const rec of placed) if (rec.callerProc) {
        if (!byProc.has(rec.callerProc)) byProc.set(rec.callerProc, []);
        byProc.get(rec.callerProc).push(rec);
      }
      for (const [pr, recs] of byProc) svcLineList.push({ a: centre, b: pr.pos, members: recs, kind: "bundle" });
      const el = document.createElement("div");
      el.className = "lb-label svcgroup";
      el.textContent = gname;
      labelsEl.appendChild(el);
      // a faint, wide glow where the constellation's lines meet, in the mix of its devices' colours
      const mix = new T.Color(0, 0, 0);
      for (const rec of placed) mix.add(new T.Color(pal.where[rec.where] ?? 0xcfd6e6).multiplyScalar(1 / placed.length));
      const halo = new T.Sprite(new T.SpriteMaterial({ map: glowTex, color: mix, transparent: true, opacity: SVC_HALO[0],
        depthWrite: false, depthTest: false, blending: T.AdditiveBlending }));
      halo.position.set(...centre);
      halo.scale.setScalar(SVC_HALO[2] + spread * 2);
      halo.renderOrder = 0;
      scene.add(halo);
      svcGroupLabels.push({ el, halo, pos: [centre[0], centre[1] + spread + 0.12, centre[2]], members: placed });
    }
    const lp = new Float32Array(svcLineList.length * 6);
    svcLineList.forEach((l, j) => { lp.set(l.a, j * 6); lp.set(l.b, j * 6 + 3); });
    const lg = new T.BufferGeometry();
    lg.setAttribute("position", new T.BufferAttribute(lp, 3));
    lg.setAttribute("color", new T.BufferAttribute(new Float32Array(svcLineList.length * 6), 3));
    svcLines = new T.LineSegments(lg, new T.LineBasicMaterial({ vertexColors: true, transparent: true,
      depthWrite: false, depthTest: false, blending: T.AdditiveBlending }));
    svcLines.renderOrder = 1;
    scene.add(svcLines);
    const pg = new T.BufferGeometry();
    pg.setAttribute("position", new T.BufferAttribute(new Float32Array(svcCrystals.flatMap((x) => x.pos)), 3));
    svcPick = new T.Points(pg, new T.PointsMaterial({ size: 0, transparent: true, opacity: 0 }));
    scene.add(svcPick);
  }

  // A process just did something: it lights, and a pulse runs in from whoever was just active and calls it
  // (else from the web server, where everything starts).
  function lightProcess(key) {
    const pr = procByKey.get(key);
    if (!pr) return;
    const from = procLinkList.filter((l) => l.b === pr && l.a.heat > 0.25).sort((x, y) => y.a.heat - x.a.heat)[0]
      || procLinkList.find((l) => l.b === pr && l.a.key === "app");
    if (from) {
      from.heat = 1;
      launch(from.a.pos, pr.pos, pal.proc, { size: 0.045, dur: 0.45, lift: 0.04 });
    }
    pr.heat = 1;
  }

  function rememberTogether(ids) {
    const hit = [...new Set(ids.map((id) => byId.get(id)?.id).filter(Boolean))].slice(0, 6);
    if (hit.length < 2) return;
    for (let i = 0; i < hit.length; i++) for (let j = i + 1; j < hit.length; j++) {
      const key = hit[i] < hit[j] ? `${hit[i]}|${hit[j]}` : `${hit[j]}|${hit[i]}`;
      const v = assoc.get(key) || { n: 0 };
      v.n += 1; v.at = Date.now();
      assoc.delete(key); assoc.set(key, v);           // most recent last
    }
    while (assoc.size > ASSOC_MAX) assoc.delete(assoc.keys().next().value);
    assocDirty = true;
    try { localStorage.setItem(ASSOC_KEY, JSON.stringify([...assoc])); } catch { /* storage off */ }
  }

  function rebuildAssoc() {
    assocDirty = false;
    if (assocLines) { scene.remove(assocLines); assocLines.geometry.dispose(); assocLines.material.dispose(); assocLines = null; }
    const pairs = [];
    for (const [key, v] of assoc) {
      const [a, b] = key.split("|").map((id) => byId.get(id));
      if (a && b) pairs.push({ a, b, n: v.n });
    }
    if (!pairs.length) return;
    const p = new Float32Array(pairs.length * 6), c = new Float32Array(pairs.length * 6);
    const col = new T.Color(pal.assoc);
    pairs.forEach((pr, j) => {
      p.set(pr.a.pos, j * 6); p.set(pr.b.pos, j * 6 + 3);
      const v = 0.07 + 0.035 * Math.min(pr.n, 6);
      for (const o of [0, 3]) { c[j * 6 + o] = col.r * v; c[j * 6 + o + 1] = col.g * v; c[j * 6 + o + 2] = col.b * v; }
    });
    const g = new T.BufferGeometry();
    g.setAttribute("position", new T.BufferAttribute(p, 3));
    g.setAttribute("color", new T.BufferAttribute(c, 3));
    assocLines = new T.LineSegments(g, new T.LineBasicMaterial({ vertexColors: true, transparent: true,
      depthWrite: false, depthTest: false, blending: T.AdditiveBlending }));
    assocLines.renderOrder = 1;
    assocLines.userData.pairs = pairs;
    scene.add(assocLines);
  }

  // Where a star is this frame (its place, turned with the sphere if it's on it, plus the drift).
  function nowPos(n) {
    if (!starNow || n.i === undefined) return n.pos;
    const k = n.i * 3;
    return [starNow[k], starNow[k + 1], starNow[k + 2]];
  }

  // Moves every star by the drift field, and the ends of every line with it.
  function driftStars() {
    const amp = STAR_DRIFT * (1 + 0.4 * stir);
    const spin = clock * CORE_SPHERE_SPIN, cs = Math.cos(spin), sn = Math.sin(spin);
    for (const n of nodes) {
      const r = Math.hypot(n.pos[0], n.pos[1], n.pos[2]);
      const reach = DRIFT_NEAR + (1 - DRIFT_NEAR) * clamp01((r - DRIFT_FROM_R) / (DRIFT_FULL_R - DRIFT_FROM_R));
      driftAt(n.pos[0], n.pos[1], n.pos[2], clock, n.onSphere ? 0 : amp * reach, drift, 0);
      const k = n.i * 3;
      // the sphere of memories and traits turns slowly about the vertical (its lattice follows: lines use starNow)
      // and breathes: the whole sphere grows and shrinks a little with the core, more when it pulses
      const sc = n.onSphere ? shellScale : 1;
      const x = n.onSphere ? (n.pos[0] * cs - n.pos[2] * sn) * sc : n.pos[0];
      const z = n.onSphere ? (n.pos[0] * sn + n.pos[2] * cs) * sc : n.pos[2];
      starNow[k] = x + drift[0]; starNow[k + 1] = n.pos[1] * sc + drift[1]; starNow[k + 2] = z + drift[2];
    }
    starGeo.attributes.position.needsUpdate = true;
    const lp = lines.geometry.attributes.position.array;
    linePairs.forEach((l, j) => {
      const a = l.a.i * 3;
      lp[j * 6] = starNow[a]; lp[j * 6 + 1] = starNow[a + 1]; lp[j * 6 + 2] = starNow[a + 2];
      if (l.b) { const b = l.b.i * 3; lp[j * 6 + 3] = starNow[b]; lp[j * 6 + 4] = starNow[b + 1]; lp[j * 6 + 5] = starNow[b + 2]; }
    });
    lines.geometry.attributes.position.needsUpdate = true;
    if (assocLines) {
      const ap = assocLines.geometry.attributes.position.array;
      assocLines.userData.pairs.forEach((pr, j) => {
        const a = pr.a.i * 3, b = pr.b.i * 3;
        ap[j * 6] = starNow[a]; ap[j * 6 + 1] = starNow[a + 1]; ap[j * 6 + 2] = starNow[a + 2];
        ap[j * 6 + 3] = starNow[b]; ap[j * 6 + 4] = starNow[b + 1]; ap[j * 6 + 5] = starNow[b + 2];
      });
      assocLines.geometry.attributes.position.needsUpdate = true;
    }
  }

  // ------------------------------------------------------------ ring
  function service(name, cat) {
    let s = services.get(name);
    if (s) return s;
    const inSector = [...services.values()].filter((x) => x.cat === cat).length;
    const pos = ringPoint((RING_SECTOR[cat] ?? RING_SECTOR.other) + inSector * 0.2);
    const sprite = new T.Sprite(new T.SpriteMaterial({ map: glowTex, color: CAT_COLOR[cat] ?? CAT_COLOR.other,
      transparent: true, depthWrite: false, depthTest: false, blending: T.AdditiveBlending, opacity: 0.5 }));
    sprite.position.set(...pos);
    sprite.renderOrder = 2;
    scene.add(sprite);
    const label = document.createElement("div");
    label.className = `lb-label svc${cat === "probe" ? " faint" : ""}`;
    label.textContent = name;
    labelsEl.appendChild(label);
    s = { name, cat, pos, sprite, label, open: 0, glow: 0 };
    services.set(name, s);
    return s;
  }

  // A spark from -> to. One that left the idle cloud starts grey and takes on its colour on the way.
  // via: a point the path bends through (a constellation's centre, for its bundled line).
  function launch(from, to, color, { size = 0.08, dur = 0.9, lift = 0.3, glow = 1, fromIdle = false, via = null } = {}) {
    const k = spark.findIndex((p) => !p.alive);
    if (k < 0) return;
    // a quadratic curve passes halfway to its control point: aim the control past via so the curve meets it
    const mid = via ? [0, 1, 2].map((a) => 2 * via[a] - (from[a] + to[a]) / 2)
      : [(from[0] + to[0]) / 2, (from[1] + to[1]) / 2 + lift, (from[2] + to[2]) / 2];
    spark[k] = { alive: true, from, to, mid, t0: clock, dur, size, glow, color: new T.Color(color),
                 start: fromIdle ? new T.Color(IDLE_COLOR) : null };
  }

  function ripple(inward, color) {
    const m = new T.Sprite(new T.SpriteMaterial({ map: ringTex, color, transparent: true, opacity: 0,
      depthWrite: false, depthTest: false, blending: T.AdditiveBlending }));
    m.renderOrder = 0;
    scene.add(m);
    ripples.push({ m, t0: clock, dur: inward ? 1.6 : 2.2, inward });
  }

  // ------------------------------------------------------------ events
  function play(e) {
    for (const key of procsFor(e)) lightProcess(key);
    const line = describe(e);
    if (line && line[1]) {
      feed.unshift({ cls: line[0], text: line[1] });
      feed.length = Math.min(feed.length, 12);
      renderFeed();
    }
    switch (e.kind) {
      case "svc": {
        const s = service(e.service, e.cat);
        const faint = e.cat === "probe";
        energy += faint ? 0.02 : 0.25;
        if (s.crystal && s.callerProc) {   // one of the services: the call runs between it and the process using it
          if (e.dir === "out") { s.open++; launch(s.callerProc.pos, s.pos, OUT_COLOR, { size: faint ? 0.035 : 0.07, lift: 0.1, via: s.via }); }
          else {
            s.open = Math.max(0, s.open - 1); s.glow = Math.max(s.glow, faint ? 0.3 : 1);
            launch(s.pos, s.callerProc.pos, e.error ? 0xff6b6b : IN_COLOR, { size: faint ? 0.035 : 0.07, lift: 0.1, via: s.via });
          }
          break;
        }
        if (e.dir === "out") {
          s.open++;
          if (faint) launch(CORE, s.pos, OUT_COLOR, { size: 0.04, glow: 0.3 });   // a health check isn't worth a star
          else dispatch(s.pos, OUT_COLOR, { size: 0.1 });
        } else {
          s.open = Math.max(0, s.open - 1);
          s.glow = Math.max(s.glow, faint ? 0.3 : 1);
          const big = e.bytes ? Math.min(0.07, Math.log10(1 + e.bytes) * 0.013) : 0;
          launch(s.pos, CORE, e.error ? 0xff6b6b : IN_COLOR, { size: (faint ? 0.04 : 0.09) + big, glow: faint ? 0.3 : 1 });
        }
        break;
      }
      case "recall": {
        const ids = e.ids || [];
        energy += 0.15 + 0.03 * Math.min(ids.length, 10);
        ids.forEach((id, k) => {
          const n = byId.get(id);
          if (!n) return;
          heat[n.i] = Math.max(heat[n.i], 1);
          if (n.onSphere) shellPulse = 1;
          if (k < 24) setTimeout(() => launch(nowPos(n), CORE, pal.recall, { size: 0.07, dur: 1.2, lift: 0.12 }), k * 45);
        });
        if (e.store !== "memory") rememberTogether(ids);
        break;
      }
      case "form": {
        energy += 0.3;
        const n = byId.get(e.node);
        if (n) { heat[n.i] = 1.6; dispatch(nowPos(n), pal.recall, { size: 0.1 }); if (n.onSphere) shellPulse = 1; }
        break;
      }
      case "stream": {            // the reply streaming in: a quick spark from the model answering, in to the thinking
        energy += 0.04;
        const pr = procByKey.get("llm");   // Lumilite: the model client
        let src = null;
        for (const sv of services.values()) if (sv.crystal && sv.callerProc === pr && sv.open > 0) src = sv;
        const to = pr ? pr.pos : CORE;
        const n = Math.min(3, 1 + Math.floor((e.chars || 0) / 40));
        for (let k = 0; k < n; k++) {
          setTimeout(() => launch(src ? src.pos : CORE, to, STREAM_COLOR,
            { size: 0.03, dur: 0.55, lift: 0.02, glow: 0.9, via: src?.via }), k * 30);
        }
        if (src) src.glow = Math.max(src.glow, 0.7);
        if (pr) pr.heat = Math.max(pr.heat, 0.8);   // the thinking stays lit while the reply comes in
        break;
      }
      case "activity": {          // the companion started something new in the room: the room-life process sends a wave out
        energy += 0.3;
        const pr = procByKey.get("activities");
        if (pr) for (let k = 0; k < 5; k++) setTimeout(() => dispatch(pr.pos, pal.recall, { size: 0.06, lift: 0.05 * k }), k * 90);
        ripple(false, 0x6ec8ff);
        break;
      }
      case "thought":
      case "idea": {
        energy += 0.45; flare = 1;
        const n = e.node && byId.get(e.node);
        if (n) { heat[n.i] = 1.6; if (n.onSphere) shellPulse = 1; }
        const to = n ? nowPos(n) : [0.3, 0.05, 0.45];
        for (let k = 0; k < 4; k++) setTimeout(() => dispatch(to, pal.store[e.kind], { size: 0.07, lift: 0.06 + 0.06 * k }), k * 110);
        break;
      }
      case "tool": {
        const s = service(e.name, "tool");
        if (e.phase === "start") { s.open++; energy += 0.35; dispatch(s.pos, OUT_COLOR, { size: 0.1 }); }
        else { s.open = Math.max(0, s.open - 1); s.glow = 1; launch(s.pos, CORE, e.ok === false ? 0xff6b6b : IN_COLOR, { size: 0.1 }); }
        break;
      }
      case "mcp": {
        const h = service("Hermes", "agent"), s = service(e.name, "tool");
        if (e.phase === "start") { s.open++; h.glow = 1; energy += 0.35; launch(h.pos, CORE, IN_COLOR, { size: 0.1 }); }
        else { s.open = Math.max(0, s.open - 1); s.glow = 1; dispatch(h.pos, OUT_COLOR, { size: 0.1 }); }
        break;
      }
      case "agent": {
        const h = service("Hermes", "agent");
        h.glow = Math.max(h.glow, 0.8); energy += 0.2;
        if (e.type === "prompt") dispatch(h.pos, OUT_COLOR, { size: 0.1 });
        else if (e.type === "tool.start" || e.type === "message.complete") launch(h.pos, CORE, IN_COLOR, { size: 0.08 });
        break;
      }
      case "speak":
        if (e.phase === "start") { speaking++; energy += 0.4; ripple(false, 0xff9fd2); lastRipple = clock; }
        else speaking = Math.max(0, speaking - 1);
        break;
      case "hear":
        if (e.source === "speech") {
          if (e.phase === "start") { hearing++; ripple(true, 0x7fe0ff); } else hearing = Math.max(0, hearing - 1);
        } else ripple(true, 0x7fe0ff);
        energy += 0.3;
        break;
      default:
        energy += 0.05;
    }
  }

  // The state, bottom right: what the companion is doing this moment (from the live events: talking, listening, thinking, the
  // agent at work) over what the companion is doing in the room, for how long, with whom, and what's on the TV.
  function renderState() {
    if (!full) return;
    const r = roomNow || {};
    const busyAgent = agentNow.state === "tool" || agentNow.state === "working";
    const [doing, colour] = !online ? ["Away", "#5d6b7d"]
      : speaking || talk > 0.5 ? ["Talking", "#ff9fd2"]
      : hearing ? ["Listening", "#7fe0ff"]
      : thinkingNow ? ["Thinking", "#bfeaff"]
      : busyAgent ? ["Working with the agent", "#8796ff"]
      : r.activity ? [cap(r.label || String(r.activity).replace(/_/g, " ")), "#6ec8ff"]
      : ["Idle", "#8d9aab"];
    const mins = r.started ? Math.max(0, Math.round((Date.now() / 1000 - r.started) / 60)) : null;
    const room = r.activity
      ? [doing.toLowerCase() === String(r.label || "").toLowerCase() ? "" : cap(r.label || r.activity),
         r.arrived === false ? "on the way" : mins === null ? "" : mins < 1 ? "just started" : `for ${mins} min`,
         (r.with || []).length ? `with ${r.with.join(" & ")}` : ""].filter(Boolean).join(" · ")
      : "";
    const tv = r.tv && r.tv.title ? `${r.tv.playing === false ? "paused · " : "on the TV: "}${r.tv.title}${r.tv.channel ? ` — ${r.tv.channel}` : ""}` : "";
    const detail = [tv, agentNow.state === "tool" && agentNow.tool ? `agent: ${agentNow.tool}` : ""].filter(Boolean).join(" · ");
    const key = `${doing}|${colour}|${room}|${detail}`;
    if (key === stateShown) return;
    stateShown = key;
    stateEls.doing.innerHTML = `<i style="--c:${colour}"></i>${esc(doing)}`;
    stateEls.room.textContent = room;
    stateEls.detail.textContent = detail;
  }
  const cap = (t) => (t ? t[0].toUpperCase() + t.slice(1) : t);

  function renderFeed() {
    feedEl.innerHTML = feed.slice(0, full ? 10 : 3).map((f) => `<div class="lb-ev ${f.cls}">${esc(f.text)}</div>`).join("");
  }

  // A batch covers the last second; replay it with its real spacing.
  function queue(events) {
    if (!events.length) return;
    const first = events[0].at, base = clock + 0.05;
    for (const e of events) scheduled.push([base + Math.min(1.2, Math.max(0, e.at - first)), e]);
    scheduled.sort((a, b) => a[0] - b[0]);
  }

  // ------------------------------------------------------------ data in
  function apply(data) {
    if (data.self) {
      const d = data.self;
      const graph = d.graph || {};
      online = !!d.online;
      const ag = d.activity || {};
      const room = graph.activity && graph.activity.activity ? String(graph.activity.activity).replace(/_/g, " ") : "";
      lineEl.textContent = online ? "" : "the server isn't answering";
      nowEl.textContent = [room && `in the room: ${room}`,
        ag.state === "tool" ? `agent: ${ag.tool}` : ag.state === "working" ? "agent working" : ""].filter(Boolean).join(" · ");
      roomNow = graph.activity && !graph.activity.error ? graph.activity : null;
      agentNow = ag;
      opts.onMeta?.(online ? (d.version || "online") : "offline");
      wrap.classList.toggle("offline", !online);
    }
    const nd = data.nodes;
    if (nd && nd.rev && nd.rev !== nodesRev && nd.nodes?.length) { nodesRev = nd.rev; buildStars(nd); }
    const ev = data.events;
    if (ev && ev.online) {
      if (ev.last < seenLast) seenEventId = 0;     // the server restarted: ids began again
      seenLast = ev.last;
      const fresh = (ev.events || []).filter((e) => e.id > seenEventId);
      if (fresh.length) { seenEventId = fresh[fresh.length - 1].id; queue(fresh); }
    }
  }

  // ------------------------------------------------------------ input
  function bindInput() {
    const canvas = renderer.domElement;
    let drag = null;
    const pointers = new Map();
    canvas.addEventListener("click", () => { if (!full) open(); });
    canvas.addEventListener("contextmenu", (e) => full && e.preventDefault());
    canvas.addEventListener("pointerdown", (e) => {
      if (!full) return;
      try { canvas.setPointerCapture(e.pointerId); } catch { /* a pointer the browser no longer tracks */ }
      pointers.set(e.pointerId, [e.clientX, e.clientY]);
      drag = { x: e.clientX, y: e.clientY, pan: e.button === 2 || e.shiftKey, moved: 0, at: performance.now() };
      orbit.lastInput = clock;
    });
    canvas.addEventListener("pointermove", (e) => {
      if (!full) return;
      if (!drag) { if (e.pointerType === "mouse") { lastPointer = { x: e.clientX, y: e.clientY, at: clock }; showTipAt(lastPointer, false); } return; }
      const prev = pointers.get(e.pointerId);
      if (pointers.size === 2 && prev) {             // pinch to zoom
        const [a, b] = [...pointers.values()];
        const before = Math.hypot(a[0] - b[0], a[1] - b[1]);
        pointers.set(e.pointerId, [e.clientX, e.clientY]);
        const [c, d] = [...pointers.values()];
        const after = Math.hypot(c[0] - d[0], c[1] - d[1]);
        if (before > 0 && after > 0) {      // a pinch follows the fingers directly
          orbit.radius = orbit.zoomTo = Math.min(ZOOM_MAX, Math.max(ZOOM_MIN, orbit.radius * before / after));
        }
        drag.moved += 99;
        return;
      }
      pointers.set(e.pointerId, [e.clientX, e.clientY]);
      const dx = e.clientX - drag.x, dy = e.clientY - drag.y;
      drag.x = e.clientX; drag.y = e.clientY;
      drag.moved += Math.abs(dx) + Math.abs(dy);
      if (drag.moved < 6) return;                     // still a tap, not a drag
      orbit.lastInput = clock;
      if (drag.pan) {
        const s = orbit.radius * 0.0015;
        const right = new T.Vector3().setFromMatrixColumn(camera.matrix, 0);
        const up = new T.Vector3().setFromMatrixColumn(camera.matrix, 1);
        orbit.tx += (-right.x * dx + up.x * dy) * s;
        orbit.ty += (-right.y * dx + up.y * dy) * s;
        orbit.tz += (-right.z * dx + up.z * dy) * s;
      } else {
        orbit.vt = -dx * 0.005; orbit.vp = -dy * 0.005;
      }
      hideTip();
    });
    let lastTap = null;
    const end = (e) => {
      // a tap (no real movement, quick) with a finger or pen: show that star's card, or close it on empty space.
      // A mouse needs no tap: hovering already shows the card. Two taps in quick succession zoom in -- also for a
      // touchscreen that reports taps as a mouse (the Pi's can), where a pinch never arrives as two fingers.
      const isTap = drag && pointers.size === 1 && drag.moved < 6 && performance.now() - drag.at < 500;
      if (isTap) {
        const now = performance.now();
        if (lastTap && now - lastTap.at < 320 && Math.hypot(e.clientX - lastTap.x, e.clientY - lastTap.y) < 40) {
          zoomBy(0.6);
          lastTap = null;
        } else {
          lastTap = { at: now, x: e.clientX, y: e.clientY };
          if (e.pointerType !== "mouse") showTipAt({ x: e.clientX, y: e.clientY, at: clock, touch: true }, true);
        }
      }
      pointers.delete(e.pointerId);
      if (!pointers.size) drag = null;
    };
    canvas.addEventListener("pointerup", end);
    canvas.addEventListener("pointercancel", (e) => { pointers.delete(e.pointerId); if (!pointers.size) drag = null; });
    canvas.addEventListener("wheel", (e) => {
      if (!full) return;
      e.preventDefault();
      zoomBy(Math.exp(e.deltaY * 0.0012));
    }, { passive: false });
    canvas.addEventListener("pointerleave", (e) => { if (e.pointerType === "mouse") { lastPointer = null; if (!tipPinned) hideTip(); } });
    closeBtn.addEventListener("click", close);
    zoomEl.addEventListener("click", (e) => {
      const which = e.target.closest("button")?.dataset.zoom;
      if (which === "in") zoomBy(0.7);
      else if (which === "out") zoomBy(1 / 0.7);
      else if (which === "home") { orbit.zoomTo = HOME_RADIUS; orbit.tx = orbit.ty = orbit.tz = 0; orbit.lastInput = clock; }
      else if (which === "split") opts.onSplit?.();
      else if (which === "text") {
        showText = !showText;
        wrap.classList.toggle("no-text", !showText);
        try { localStorage.setItem(TEXT_KEY, showText ? "on" : "off"); } catch { /* storage off */ }
      }
    });
    document.addEventListener("keydown", (e) => { if (full && e.key === "Escape") close(); });
  }

  // The info card: a mouse shows it by hovering (re-checked every few frames, so a star turning away
  // under a still pointer takes its card with it); a finger shows it by tapping. Either way it goes by
  // itself after TIP_IDLE_S without any input, so it never sticks.
  const TIP_IDLE_S = 6;
  let caster = null, mouse = null, tipPinned = false, tipAt = 0, lastPointer = null, tipStar = null;
  function hideTip() { tipEl.hidden = true; tipPinned = false; tipStar = null; }
  function starAt(e) {
    if (!stars) return null;
    caster ||= new T.Raycaster();
    mouse ||= new T.Vector2();
    const r = renderer.domElement.getBoundingClientRect();
    mouse.set(((e.x - r.left) / r.width) * 2 - 1, -((e.y - r.top) / r.height) * 2 + 1);
    // a finger is bigger than a mouse pointer
    caster.params.Points.threshold = (e.touch ? 0.09 : 0.035) * orbit.radius / 8;
    caster.setFromCamera(mouse, camera);
    const hit = caster.intersectObject(stars)[0];
    return hit ? nodes[hit.index] : null;
  }

  function procAt(e) {
    if (!procPick) return null;
    const r = renderer.domElement.getBoundingClientRect();
    mouse.set(((e.x - r.left) / r.width) * 2 - 1, -((e.y - r.top) / r.height) * 2 + 1);
    caster.params.Points.threshold = (e.touch ? 0.08 : 0.05) * orbit.radius / 8;
    caster.setFromCamera(mouse, camera);
    const hit = caster.intersectObject(procPick)[0];
    return hit ? procs[hit.index] : null;
  }

  function svcAt(e) {
    if (!svcPick) return null;
    caster.params.Points.threshold = (e.touch ? 0.08 : 0.05) * orbit.radius / 8;
    const hit = caster.intersectObject(svcPick)[0];
    return hit ? svcCrystals[hit.index] : null;
  }

  function showTipAt(e, pin, recheck = false) {
    const pr = (caster ||= new T.Raycaster(), mouse ||= new T.Vector2(), procAt(e));
    const sv = !pr && svcAt(e);
    if (sv) {
      tipPinned = !!pin;
      if (!recheck) tipAt = clock;
      if (sv === tipStar && !tipEl.hidden && !pin) return;
      tipStar = sv;
      tipEl.innerHTML = `<b>${esc(sv.name)}</b><p>${esc(sv.role)}</p>`
        + `<span>${esc(`${sv.group} · runs on ${sv.where === "cloud" ? "the cloud" : `the ${sv.where}`}`)}</span>`
        + `<span>${esc(sv.callerProc ? `used by ${sv.callerProc.file.split("/").pop()}` : "")}</span>`;
      tipEl.hidden = false;
      const rr = renderer.domElement.getBoundingClientRect();
      const tw = tipEl.offsetWidth || 300, th = tipEl.offsetHeight || 110, x = e.x - rr.left, y = e.y - rr.top;
      tipEl.style.left = `${x + 14 + tw > rr.width ? Math.max(8, x - tw - 14) : x + 14}px`;
      tipEl.style.top = `${y + 10 + th > rr.height ? Math.max(8, y - th - 10) : y + 10}px`;
      return;
    }
    if (pr) {
      tipPinned = !!pin;
      if (!recheck) tipAt = clock;
      if (pr === tipStar && !tipEl.hidden && !pin) return;
      tipStar = pr;
      const calls = procLinkList.filter((l) => l.a === pr).map((l) => l.b.key);
      const callers = procLinkList.filter((l) => l.b === pr).map((l) => l.a.key);
      tipEl.innerHTML = `<b>${esc(pr.file)}</b><p>${esc(pr.role)}</p>`
        + `<span>${esc(callers.length ? `called by ${callers.join(", ")}` : "nothing calls it")}</span>`
        + `<span>${esc(calls.length ? `calls ${calls.join(", ")}` : "calls none of the others")}</span>`;
      tipEl.hidden = false;
      const rr = renderer.domElement.getBoundingClientRect();
      const tw = tipEl.offsetWidth || 300, th = tipEl.offsetHeight || 110, x = e.x - rr.left, y = e.y - rr.top;
      tipEl.style.left = `${x + 14 + tw > rr.width ? Math.max(8, x - tw - 14) : x + 14}px`;
      tipEl.style.top = `${y + 10 + th > rr.height ? Math.max(8, y - th - 10) : y + 10}px`;
      return;
    }
    const n = starAt(e);
    if (!n) { hideTip(); return; }
    tipPinned = !!pin;
    if (!recheck) tipAt = clock;                             // only real input keeps a card up
    if (n === tipStar && !tipEl.hidden && !pin) return;     // same star still under the pointer: leave the card be
    tipStar = n;
    const when = n.t ? new Date(n.t * 1000).toLocaleDateString(undefined, { day: "numeric", month: "short", year: "numeric" }) : "";
    const kind = { kb: "knowledge", memory: "standing memory", journal: "journal day", thought: "thought", idea: "idea",
      conversation: "conversation", moment: "part of a conversation", person: "someone the companion knows", song: "a song the companion sings",
      video: "watched together", sitting: "one sitting of a video", game: "game night", topic: "talked about with Aria & Ciel",
      trait: `personality · ${n.section || "trait"}` }[n.store] || n.store;
    const bits = [kind, n.count > 1 ? `${n.count} notes` : "", when, n.group ? `near “${n.group.name}”` : ""].filter(Boolean);
    tipEl.innerHTML = `<b>${esc(n.label || n.id)}</b>${n.detail && n.detail !== n.label ? `<p>${esc(n.detail)}</p>` : ""}<span>${esc(bits.join(" · "))}</span>`;
    tipEl.hidden = false;
    const r = renderer.domElement.getBoundingClientRect();
    const tw = tipEl.offsetWidth || 300, th = tipEl.offsetHeight || 110;
    const x = e.x - r.left, y = e.y - r.top;
    tipEl.style.left = `${x + 14 + tw > r.width ? Math.max(8, x - tw - 14) : x + 14}px`;
    tipEl.style.top = `${y + 10 + th > r.height ? Math.max(8, y - th - 10) : y + 10}px`;
  }

  let home = null;
  function open() {
    if (full || failed) return;
    full = true;
    home = wrap.parentElement;
    document.body.appendChild(wrap);
    wrap.classList.add("full");
    closeBtn.hidden = false; legendEl.hidden = false; zoomEl.hidden = false;
    orbit.lastInput = clock;
    renderFeed(); resize();
  }
  function close() {
    if (overlayMode) { hideTip(); opts.onClose?.(); return; }
    if (!full) return;
    full = false;
    home?.appendChild(wrap);
    wrap.classList.remove("full");
    closeBtn.hidden = true; legendEl.hidden = true; zoomEl.hidden = true; hideTip(); lastPointer = null;
    orbit.tx = orbit.ty = orbit.tz = 0; orbit.radius = orbit.zoomTo = HOME_RADIUS;
    renderFeed(); resize();
  }

  // ------------------------------------------------------------ frame
  function resize() {
    if (!renderer) return;
    const w = wrap.clientWidth || 300;
    const h = full ? (wrap.clientHeight || window.innerHeight) : Math.max(280, Math.min(w * 0.62, 400));
    wrap.style.height = full ? "" : `${h}px`;
    renderer.setPixelRatio(Math.min(window.devicePixelRatio || 1, 1.25));
    renderer.setSize(w, h, true);
    camera.aspect = w / h;
    camera.updateProjectionMatrix();
    const scale = (h * renderer.getPixelRatio()) / (2 * Math.tan((camera.fov * Math.PI) / 360));
    starMat.uniforms.uScale.value = scale;
    haloMat.uniforms.uScale.value = scale;
    poolMat.uniforms.uScale.value = scale;
  }

  // Labels go where their point is on screen; one that would land on a more
  // important label stays hidden this frame.
  const placed = [];
  function project(p, el, show = true) {
    const v = new T.Vector3(p[0], p[1], p[2]).project(camera);
    if (!show || v.z > 1 || v.z < -1) { el.style.opacity = "0"; return; }
    const w = renderer.domElement.clientWidth, h = renderer.domElement.clientHeight;
    const x = ((v.x + 1) / 2) * w, y = ((1 - v.y) / 2) * h;
    const half = (el.offsetWidth || 50) / 2 + 3;
    if (placed.some(([px, py, ph]) => Math.abs(px - x) < half + ph && Math.abs(py - y) < 11)) { el.style.opacity = "0"; return; }
    placed.push([x, y, half]);
    el.style.transform = `translate(${x}px, ${y}px) translate(-50%, -150%)`;
    el.style.opacity = "1";
  }

  let destroyed = false;   // Lumilite: destroy()
  const MAP_FPS = 30;
  function frame(ms) {
    if (destroyed) return;
    requestAnimationFrame(frame);
    // Lumilite: at most MAP_FPS frames a second -- it drifts slowly, and the display's full rate (often 120-165 Hz
    // here) was the GPU's busiest work in the whole window
    if (lastMs && ms - lastMs < 1000 / MAP_FPS - 1) return;
    const dt = Math.min(0.1, (ms - (lastMs || ms)) / 1000);
    lastMs = ms;
    clock += dt;
    if (!renderer || !(visible || full) || document.hidden) return;
    if (overlayMode && !wrap.offsetParent) return;      // overlay closed (hidden)

    while (scheduled.length && scheduled[0][0] <= clock) play(scheduled.shift()[1]);
    for (let i = departures.length - 1; i >= 0; i--) {
      if (departures[i][0] <= clock) {
        const [, from, to, color, o] = departures.splice(i, 1)[0];
        launch(from, to, color, { ...o, fromIdle: true });
      }
    }
    if (assocDirty && nodes.length) rebuildAssoc();

    // activity -> pulse. The phase accumulates, so a change of pace never jumps.
    if (speaking) energy += dt * 0.5;
    if (hearing) energy += dt * 0.3;
    energy *= Math.exp(-dt / 4);
    act += ((1 - Math.exp(-energy)) - act) * (1 - Math.exp(-dt / 1.2));
    const rate = 0.175 + 0.65 * act;         // breaths per second
    phase = (phase + dt * rate) % 1;
    const breath = 0.5 - 0.5 * Math.cos(phase * Math.PI * 2);    // 0..1, smooth at both ends
    const amp = 0.04 + 0.12 * act;
    flare *= Math.exp(-dt / 0.9);
    // the core sphere: breathes with that rhythm; a pulse swells it once (rises, then settles) and lights its lattice
    shellPulse *= Math.exp(-dt / 0.6);
    shellLit += (shellPulse - shellLit) * (1 - Math.exp(-dt / 0.25));
    // the voice, like the lip sync: the sphere and the core swell and brighten with each syllable
    const heard = Math.min(1, Math.max(0, opts.voiceLevel?.() || 0) * VOICE_GAIN);
    voice += (heard - voice) * (1 - Math.exp(-dt / (heard > voice ? VOICE_ATTACK_S : VOICE_RELEASE_S)));
    if (heard > 0.03) voiceAt = clock;
    const talking = clock - voiceAt < TALK_HOLD_S ? 1 : 0;
    talk += (talking - talk) * (1 - Math.exp(-dt / (talking > talk ? TALK_IN_S : TALK_OUT_S)));
    const resting = 1 + SHELL_BREATH * (2 * breath - 1) * (1 + 1.5 * act) + SHELL_PULSE * shellLit;
    shellScale = resting + (1 + SHELL_VOICE * voice - resting) * talk;   // talking overrides breathing and pulses
    if (shellGroup) {
      shellGroup.rotation.y = -clock * CORE_SPHERE_SPIN;      // the same turn driftStars gives the sphere's stars
      shellGroup.scale.setScalar(shellScale);
      shellGroup.children[0].material.uniforms.uOpacity.value = (online ? LATTICE_GLOW : LATTICE_GLOW * 0.4) * ((1 + 1.6 * shellLit) * (1 - talk) + (1 + 2.4 * voice) * talk);
    }

    // core: a small bright point, a glow around it, and a faint haze
    const pinCol = coreCol.clone().lerp(new T.Color(0xffffff), 0.7);
    const lit = online ? 0.87 : 0.2;
    corePin.scale.setScalar(0.22 * (1 + 0.5 * amp * breath) * (1 + 0.3 * voice));
    corePin.material.color.copy(pinCol);
    corePin.material.opacity = lit;
    coreGlow.scale.setScalar(0.85 * (1 + amp * breath) * (1 + 0.2 * flare) * (1 + 0.45 * voice));
    coreGlow.material.color.copy(coreCol);
    coreGlow.material.opacity = lit * (0.35 + 0.25 * act + 0.2 * flare + 0.35 * voice);
    coreHaze.scale.setScalar(2.1 * (1 + 0.5 * amp * breath));
    coreHaze.material.color.copy(coreCol);
    coreHaze.material.opacity = lit * (0.05 + 0.08 * act);
    // the glow that fills the sphere: breathes and swells with it, a little brighter while the companion is busy or it pulses
    coreFill.scale.setScalar(CORE_SPHERE_R * CORE_FILL[2] * shellScale);
    coreFill.material.opacity = lit * (CORE_FILL[0] + 0.05 * act + CORE_FILL[1] * shellLit + 0.14 * voice);

    if (speaking && clock - lastRipple > 0.6) { ripple(false, 0xff9fd2); lastRipple = clock; }
    for (let i = ripples.length - 1; i >= 0; i--) {
      const r = ripples[i], t = (clock - r.t0) / r.dur;
      if (t >= 1) { scene.remove(r.m); r.m.material.dispose(); ripples.splice(i, 1); continue; }
      const e = r.inward ? 1 - t : t;
      r.m.scale.setScalar(0.6 + e * 4.4);
      r.m.material.opacity = Math.sin(Math.PI * t) * 0.14;
    }

    // the idle cloud breathes in its shader, deeper and brighter while the companion thinks (a model call is open)
    // or talks; it eases in quickly and settles slowly. Taken stars come back: a new one fades in elsewhere.
    let thinking = false;
    for (const sv of services.values()) if (sv.cat === "llm" && sv.open > 0) { thinking = true; break; }
    thinkingNow = thinking;
    const stirTarget = Math.max(speaking ? 1 : 0, thinking ? 0.8 : 0, Math.min(1, flare), act * 0.5);
    stir += (stirTarget - stir) * (1 - Math.exp(-dt / (stirTarget > stir ? 0.6 : 2.5)));
    // its clock runs faster while the companion talks -- accumulated, so a change of speed never makes the pattern jump
    poolSpeed += (1 + POOL_VOICE_SPEED * talk * Math.min(1, 0.4 + voice) - poolSpeed) * (1 - Math.exp(-dt / 0.4));
    poolTime += dt * poolSpeed;
    poolMat.uniforms.uTime.value = poolTime;
    poolMat.uniforms.uStir.value = stir;
    poolMat.uniforms.uVoice.value = voice * talk;
    let poolMoved = false;
    const pr = rng((clock * 1000) | 0);
    for (let i = 0; i < POOL; i++) {
      const st = pool.state[i];
      if (st === 1 && clock >= pool.respawnAt[i]) {
        placePoolStar(i, pr); pool.state[i] = 2; pool.fadeAt[i] = clock; poolMoved = true;
      } else if (st === 2) {
        const f = (clock - pool.fadeAt[i]) / FADE_IN_S;
        pool.glow[i] = POOL_GLOW * Math.min(1, f);
        if (f >= 1) pool.state[i] = 0;
      }
    }
    if (poolMoved) { poolGeo.attributes.position.needsUpdate = true; poolGeo.attributes.aRad.needsUpdate = true; }
    poolGeo.attributes.aGlow.needsUpdate = true;   // taken stars go dark, returning ones fade in

    // the core's command beams: a quick line out to the idle star it picked, then gone
    if (beamGeo) {
      const bp = beamGeo.attributes.position.array, bc = beamGeo.attributes.color.array;
      for (let i = 0; i < BEAMS; i++) {
        const b = beam[i];
        const t = b.alive ? (clock - b.t0) / BEAM_S : 1;
        if (t >= 1) { b.alive = false; bc.fill(0, i * 6, i * 6 + 6); continue; }
        const reach = Math.min(1, t / 0.4);                          // shoots out fast...
        const fade = t < 0.4 ? 1 : 1 - (t - 0.4) / 0.6;              // ...then fades
        bp.set(CORE, i * 6);
        bp.set([b.to[0] * reach, b.to[1] * reach, b.to[2] * reach], i * 6 + 3);
        const v0 = 0.35 * fade, v1 = 0.9 * fade;
        bc.set([pinCol.r * v0, pinCol.g * v0, pinCol.b * v0, pinCol.r * v1, pinCol.g * v1, pinCol.b * v1], i * 6);
      }
      beamGeo.attributes.position.needsUpdate = true;
      beamGeo.attributes.color.needsUpdate = true;
    }

    if (svcLines) {
      const lc = svcLines.geometry.attributes.color.array, c = new T.Color();
      svcLineList.forEach((l, j) => {
        // the brightest crystal on it gives a line its colour (a bundle of mixed devices rests a neutral blue-grey)
        const top = l.members.reduce((x, y) => (y.glow > x.glow ? y : x));
        const mixed = new Set(l.members.map((m) => m.where)).size > 1;
        c.setHex(mixed && top.glow < 0.05 ? 0xb4c4dc : pal.where[top.where] ?? 0xcfd6e6);
        const h = top.glow;
        const v = (l.kind === "spoke" ? 0.12 : 0.09) + 0.6 * h;
        for (const o of [0, 3]) { lc[j * 6 + o] = c.r * v; lc[j * 6 + o + 1] = c.g * v; lc[j * 6 + o + 2] = c.b * v; }
      });
      svcLines.geometry.attributes.color.needsUpdate = true;
    }
    if (procs.length) {
      const k = Math.exp(-dt / 1.6), col = new T.Color(pal.proc);
      // what the companion is doing in the room keeps its processes gently awake for as long as it lasts (room life, and the
      // TV's player while it's on), so an ongoing activity shows between its occasional calls
      const busy = roomNow && roomNow.activity && online ? (roomNow.activity === "tv" && roomNow.tv ? ["activities", "youtube_video"] : ["activities"]) : [];
      for (const pr of procs) {
        pr.heat *= k;
        if (busy.includes(pr.key)) pr.heat = Math.max(pr.heat, ACTIVITY_WARM * (0.75 + 0.25 * Math.sin(clock * 1.3 + pr.i)));
        pr.mesh.rotation.y += dt * (0.25 + 1.5 * pr.heat);
        pr.mesh.rotation.x += dt * 0.12;
        pr.back = 1 - SHELL_BACK * clamp01(-(pr.pos[0] * camDir.x + pr.pos[1] * camDir.y + pr.pos[2] * camDir.z) / PROC_R);
        pr.mesh.material.opacity = (0.4 + 0.6 * pr.heat) * pr.back;
        pr.mesh.scale.setScalar(pr.size * (1 + 0.5 * pr.heat));
        pr.glow.material.opacity = 0.55 * pr.heat * pr.back;
      }
      const lc = procLinks.geometry.attributes.color.array;
      procLinkList.forEach((l, j) => {
        l.heat *= k;
        const v = 0.012 + 0.65 * l.heat;     // barely there until the call runs along it
        const va = v * l.a.back, vb = v * l.b.back;     // each end as bright as its process
        lc[j * 6] = col.r * va; lc[j * 6 + 1] = col.g * va; lc[j * 6 + 2] = col.b * va;
        lc[j * 6 + 3] = col.r * vb; lc[j * 6 + 4] = col.g * vb; lc[j * 6 + 5] = col.b * vb;
      });
      procLinks.geometry.attributes.color.needsUpdate = true;
    }

    // stars: they drift with the field; recall heat fades over a few seconds; otherwise each rests at its own strength
    if (stars) {
      driftStars();
      for (const [n, sp] of personGlows) {     // each person's glow follows its star and lights with it
        sp.position.set(...nowPos(n));
        sp.material.opacity = (online ? 1 : 0.4) * (PERSON_GLOW[0] + PERSON_GLOW[1] * Math.min(1, heat[n.i]));
      }
      const glow = starGeo.attributes.aGlow.array, size = starGeo.attributes.aSize.array;
      const k = Math.exp(-dt / 3);
      for (const g of groups) g.heat = 0;
      for (const n of nodes) {
        const h = (heat[n.i] *= k);
        // the sphere's stars are white and already swell with it: a recall lights them more gently
        glow[n.i] = (online ? n.rest : n.rest * 0.4) + (n.onSphere ? 0.6 * h + 0.4 * shellLit : 1.8 * h);
        if (n.onSphere) {      // the far half of the sphere dims, like its lattice
          const k3 = n.i * 3;
          const back = -(starNow[k3] * camDir.x + starNow[k3 + 1] * camDir.y + starNow[k3 + 2] * camDir.z) / CORE_SPHERE_R;
          glow[n.i] *= 1 - SHELL_BACK * clamp01(back);
        }
        size[n.i] = n.baseSize * (1 + (n.onSphere ? 0.35 : 1.2) * h);
        if (n.group && h > n.group.heat) n.group.heat = h;
      }
      starGeo.attributes.aGlow.needsUpdate = true;
      starGeo.attributes.aSize.needsUpdate = true;

      const lc = lines.geometry.attributes.color.array;
      linePairs.forEach((l, j) => {
        const soft = (n) => (n.onSphere ? 0.3 : 1);    // a recalled sphere star doesn't flood its links white
        const ha = heat[l.a.i] * soft(l.a), hb = l.b ? heat[l.b.i] * soft(l.b) : 0.4 * act;
        const c = l.a.color;
        const imp = l.b ? (presence(l.a) + presence(l.b)) / 2 : presence(l.a);   // links of what matters most draw brighter
        for (const [o, h] of [[0, ha], [3, hb]]) {
          const v = l.base * (0.25 + 0.9 * imp) + 0.9 * h;
          lc[j * 6 + o] = c.r * v; lc[j * 6 + o + 1] = c.g * v; lc[j * 6 + o + 2] = c.b * v;
        }
      });
      lines.geometry.attributes.color.needsUpdate = true;
    }

    if (sparkGeo) {
      const p = sparkGeo.attributes.position.array, c = sparkGeo.attributes.aColor.array;
      const s = sparkGeo.attributes.aSize.array, g = sparkGeo.attributes.aGlow.array;
      for (let i = 0; i < SPARKS; i++) {
        const sp = spark[i];
        if (!sp.alive) { s[i] = 0; continue; }
        const t = (clock - sp.t0) / sp.dur;
        if (t >= 1) { sp.alive = false; s[i] = 0; continue; }
        const e = t < 0.5 ? 2 * t * t : 1 - 2 * (1 - t) * (1 - t);
        const u = 1 - e;
        for (let a = 0; a < 3; a++) p[i * 3 + a] = u * u * sp.from[a] + 2 * u * e * sp.mid[a] + e * e * sp.to[a];
        if (sp.start) {        // left the idle cloud grey; takes on its colour on the way
          const m = clamp01(t / 0.45);
          c[i * 3] = sp.start.r + (sp.color.r - sp.start.r) * m;
          c[i * 3 + 1] = sp.start.g + (sp.color.g - sp.start.g) * m;
          c[i * 3 + 2] = sp.start.b + (sp.color.b - sp.start.b) * m;
          g[i] = sp.glow * (0.35 + 1.05 * Math.sin(Math.PI * Math.min(1, 0.5 + t * 0.6)));
        } else {
          c[i * 3] = sp.color.r; c[i * 3 + 1] = sp.color.g; c[i * 3 + 2] = sp.color.b;
          g[i] = sp.glow * 1.4 * Math.sin(Math.PI * Math.min(1, t * 1.1));
        }
        s[i] = sp.size;
      }
      for (const key of ["position", "aColor", "aSize", "aGlow"]) sparkGeo.attributes[key].needsUpdate = true;
    }

    for (const g of svcGroupLabels) {
      g.halo.material.opacity = SVC_HALO[0] + SVC_HALO[1] * Math.max(...g.members.map((m) => m.glow));
    }
    for (const sv of services.values()) {
      sv.glow += (Math.max(sv.open ? 1 : 0, sv.glow * Math.exp(-dt / 1.5)) - sv.glow) * Math.min(1, dt * 6);
      if (sv.crystal) {
        sv.mesh.rotation.y += dt * (0.2 + 1.4 * sv.glow);
        sv.mesh.rotation.x += dt * 0.1;
        sv.mesh.material.opacity = 0.45 + 0.55 * sv.glow;
        sv.mesh.scale.setScalar(sv.scale * (1 + 0.6 * sv.glow));
        sv.sprite.material.opacity = 0.6 * sv.glow;
        sv.sprite.scale.setScalar(sv.scale * 5);
        sv.label.classList.toggle("lit", sv.glow > 0.4);
        continue;
      }
      const faint = sv.cat === "probe";
      sv.sprite.material.opacity = (faint ? 0.15 : 0.32) + (faint ? 0.2 : 0.68) * sv.glow;
      sv.sprite.scale.setScalar((faint ? 0.16 : 0.26) * (1 + 0.45 * sv.glow));
      sv.label.classList.toggle("lit", sv.glow > 0.4);
    }

    const idle = clock - orbit.lastInput > (full ? 12 : 0);
    if (idle) orbit.theta += dt * 0.035;
    orbit.theta += orbit.vt; orbit.phi += orbit.vp;
    orbit.vt *= Math.exp(-dt * 6); orbit.vp *= Math.exp(-dt * 6);
    orbit.phi = Math.min(Math.PI - 0.15, Math.max(0.15, orbit.phi));
    orbit.radius += (orbit.zoomTo - orbit.radius) * (1 - Math.exp(-dt / 0.15));
    const sr = Math.sin(orbit.phi) * orbit.radius;
    camera.position.set(orbit.tx + sr * Math.sin(orbit.theta), orbit.ty + Math.cos(orbit.phi) * orbit.radius,
      orbit.tz + sr * Math.cos(orbit.theta));
    camera.lookAt(orbit.tx, orbit.ty, orbit.tz);
    scene.fog.near = camera.position.length();          // the camera's distance to the centre
    scene.fog.far = scene.fog.near + DEPTH_FADE;
    starMat.uniforms.uFade.value.set(scene.fog.near, scene.fog.far);
    haloMat.uniforms.uFade.value.set(scene.fog.near, scene.fog.far);
    camDir.copy(camera.position).normalize();
    if (shellGroup) {
      shellGroup.children[0].material.uniforms.uFade.value.set(scene.fog.near, scene.fog.far);
      shellGroup.children[0].material.uniforms.uCam.value.copy(camDir);
    }
    poolMat.uniforms.uFade.value.set(scene.fog.near, scene.fog.far);

    renderer.render(scene, camera);

    // the info card: follow the star under a still mouse as the map turns; let any card go after a quiet while
    if (!tipEl.hidden && clock - tipAt > TIP_IDLE_S) hideTip();
    else if (lastPointer && !tipPinned && full && clock - lastPointer.at <= TIP_IDLE_S
             && Math.floor(clock * 8) !== Math.floor((clock - dt) * 8)) {
      showTipAt(lastPointer, false, true);
    }

    if (Math.floor(clock * 4) !== Math.floor((clock - dt) * 4)) renderState();
    placed.length = 0;
    if (!showText) return;
    for (const pr of procs) if (pr.heat > 0.3) project(pr.pos, pr.label, true);
    for (const g of svcGroupLabels) project(g.pos, g.el, true);
    for (const sv of services.values()) if (sv.glow > 0.4) project(sv.pos, sv.label, true);   // busy right now first
    for (const l of groupLabels) l.heat = Math.max(...l.groups.map((g) => g.heat));
    for (const l of [...groupLabels].sort((a, b) => b.heat - a.heat || b.count - a.count)) {
      project(l.pos, l.el, full || l.count >= 4 || l.heat > 0.2);
    }
    for (const sv of services.values()) if (sv.glow <= 0.4) project(sv.pos, sv.label, full || (sv.cat !== "probe" && sv.cat !== "tool"));
    for (const pr of procs) if (pr.heat <= 0.3) project(pr.pos, pr.label, full);
  }

  const io = new IntersectionObserver((entries) => { visible = entries[0]?.isIntersecting || false; });
  io.observe(wrap);
  new ResizeObserver(() => resize()).observe(wrap);
  window.addEventListener("resize", () => full && resize());

  return {
    // Hand over the latest of any of: lumi (graph + activity + version), nodes, events.
    feed(data) {
      if (!T || !renderer) { Object.assign(pending, data); return; }
      apply(data);
    },
    open,
    close,
    resize: () => resize(),
    // Lumilite: stop drawing and free the GPU resources (the host builds a new map, e.g. for a new palette)
    destroy() {
      destroyed = true;
      io.disconnect();
      try { renderer?.dispose(); renderer?.forceContextLoss(); } catch { /* already gone */ }
      host.innerHTML = "";
    },
    // the host says whether the screen is split (its button shows it)
    setSplit: (on) => zoomEl.querySelector('[data-zoom="split"]')?.classList.toggle("on", !!on),
  };
}
