// Lumi's mind as constellations around her core -- one renderer shared by Lumi's own
// web UI (server/static/mind_view.js), the Pi Dashboard's Lumi tab (static/js/widgets/lumi-brain.js) and Lumilite's
// (static/mind_map.js). Keep the copies identical: what differs between hosts is passed in as options (below), and
// the layout the map draws comes from the server (mind_layout.py, also kept identical), never from this file.
//
// Everything on it means something:
//   the core      the present moment: colour = her mood, brightness = her energy,
//                 breathing = how busy she is right now
//   position      what a memory is about: alike memories sit together, so each
//                 constellation is a real topic (named by what it's about: mind_viz._named_groups)
//   distance      how important it is to her: standing memories, herself and the
//                 people she cares about at the heart; what she recalls often drifts
//                 inward over time; songs and videos watched together at the edge
//   size, glow    importance too
//   lines         each memory to the ones it is most like
//   bright stars  memories she is recalling right now
//   pale links    associations: memories she recalled together (remembered per screen)
//   outer ring    the services she talks to; calls travel out (blue) and answers
//                 come back (amber). Faint ones are just health checks.
//   grey cloud    idle attention: when she acts, the core beams to one of these
//                 stars and it flies to the job; a new one fades in a few seconds later
//   ripples       her voice going out (pink); sound or a message coming in (cyan)
//   core sphere   her standing memories and personality traits on a slowly turning geodesic
//                 sphere around the core (it follows the personality sheet as it changes); it
//                 breathes with her core and swells when one of them is used. Her self-knowledge
//                 sits just outside it
//   crystals      inside it, her main processes (the files that do the work), sized by how
//                 many others call them and linked by who calls whom in the code; outside it,
//                 the services she uses, in constellations by job facing the processes that use
//                 them and coloured by where they run (cloud / PC / laptop / Pi). A live event
//                 lights what did the work, and work still in flight keeps its crystal awake:
//                 the longer it runs, the faster it spins, until it gently pulses in and out.
//                 The Aa button hides or shows all the names.
//
// createMindMap(host, { threeUrl, mode: "card" | "overlay", onClose, onMeta, voiceLevel })
//   voiceLevel  optional () => 0..1, her voice's loudness this frame (Lumi's UI passes its lip sync level)
//   onSplit     optional: adds a split-screen button to the overlay's controls and calls this when it's pressed
//   onCharacter optional: called with a character's id when her chip is pressed (the chips come from setCharacters)
// Options for a host that isn't Lumi's own UI (all optional; Lumi's behaviour is the default):
//   fill            the map fills its pane and is live without a click (orbit, pan, zoom, hover), instead of a card that opens
//   background, outColor, inColor    hex strings or numbers: the background, a call going out, an answer coming back
//   procsFor, streamProc, serverProc translateEvent   which process each kind of event lights, the one a streaming
//                   reply runs through, the one every pulse starts from, and how a host's own events become the map's
//   avatarModules   async () => ({ GLTFLoader, VRMLoaderPlugin, VRMUtils }): lets loadAvatar() stand a VRM at the map's edge
//   onOpenEntry, openEntryStores   a star's card offers "open in memories" for these stores
//   centerInset     px at the right the host's panel covers: she is centred in the rest
//   palette         a palette object merged over the default one (a host whose user picks the colours); background is its bg
//   coreFromPalette the core takes the palette's own colour instead of the mood's (a host with no mood)
//   maxFps          draw at most this many frames a second (the map drifts slowly; a display's full rate is wasted work)
//   words           { "<a string this file shows>": "<what this host shows instead>" }: a host that doesn't say "her"
// and, on the returned map: feedEvents(list), setBusy(bool), loadAvatar(url), removeAvatar(), setCenterInset(px), destroy().
//   card     a card on a page; click/tap it for full screen with an orbit camera
//   overlay  already full screen inside host; the close button calls onClose
// .feed({ lumi, nodes, events }) with Lumi's /api/mind/graph + /api/hermes/activity +
// /api/version (lumi), /api/mind/nodes (nodes) and new /api/mind/events (events) --
// see Lumi's server/process/mind_viz.py and mind_events.py.

const BG = 0x080b10;

// What this file shows in words is Lumi's (she, her); a host that needs other words passes opts.words, keyed by the
// exact string, and createMindMap() installs it here.
let WORDS = {};
const say = (s) => WORDS[s] ?? s;
const isSelf = (name) => name === "Herself" || name === "Self";   // the constellation of self-knowledge

// ---------------------------------------------------------------- palette
// Each colour means one kind of thing. Her own colours -- blues, a little teal, white -- carry what is closest to
// her; what is further from her (songs, videos, people) is allowed to wander off them. kb: knowledge stars take a
// hue per constellation from [centre, range, saturation, lightness].
// Her own colours: silver-white with sky-blue ends (her hair), teal, deep blue. The sphere of standing memories and
// traits is white like its lattice, her self-knowledge bright sky blue just outside it, her processes teal inside
// it, everything else sky blue and blue, deepening to dark blue out at the edge (people stay gold).
// Every map's colours. A character's is her mind_palette (Characters window > Look), sent with her nodes. Ice is the
// one Lumi's map was settled on, and anyone who hasn't chosen. "where" isn't here: a service's colour says which
// machine it runs on, on every map.
const WHERE = { cloud: 0x9fd4ff, PC: 0xb39bff, laptop: 0xffc47a, Pi: 0x6fe8b0 };
const shades = (memory, journal, thought, idea, conversation, moment, person, song, video, sitting, game, topic) =>
  ({ memory, journal, thought, idea, conversation, moment, person, song, video, sitting, game, topic });
export const MIND_PALETTES = [{ id: "ice", name: "Ice",
  store: { memory: 0xffffff, journal: 0x8fb4ff, thought: 0xbfeaff, idea: 0x5fe3cf, conversation: 0x3ea8ff,
    moment: 0x72c4ff, person: 0xffb35c, song: 0x3f5bff, video: 0x5468e8, sitting: 0x404fb4, game: 0x45d1c2, topic: 0x6a78ff },
  kb: [0.555, 0.035, 0.9, 0.65], trait: 0xe6f4ff, lattice: 0xffffff, self: 0x42bbff, proc: 0x4fe3cf, recall: 0xffffff, assoc: 0x9fd8ff,
  where: WHERE, label: "rgba(176,224,255,.82)",
}, { id: "rose", name: "Rose",
  store: shades(0xfff0f5, 0xffa8c8, 0xffd0e2, 0xff8fa8, 0xff5c9a, 0xff8cb8, 0xffc27a, 0xa03c9c, 0xb0489c, 0x703070, 0xff7a8a, 0xc060c0),
  kb: [0.93, 0.035, 0.9, 0.68], trait: 0xffe6ef, lattice: 0xffd6e4, self: 0xff6fae, proc: 0xff9ec4, recall: 0xffffff, assoc: 0xffb8d4,
  where: WHERE, label: "rgba(255,200,222,.82)",
}, { id: "ember", name: "Ember",
  store: shades(0xfff4dc, 0xffc070, 0xffdca0, 0xffa040, 0xff8a2a, 0xffae5c, 0xffe07a, 0xb04a20, 0xa84428, 0x74301c, 0xff7040, 0xc86030),
  kb: [0.075, 0.035, 0.92, 0.62], trait: 0xffeed0, lattice: 0xffe0a8, self: 0xffb030, proc: 0xff8f4f, recall: 0xffffff, assoc: 0xffcf8f,
  where: WHERE, label: "rgba(255,216,160,.82)",
}, { id: "forest", name: "Forest",
  store: shades(0xf0ffe8, 0xa8e08c, 0xd0f4b8, 0x8fe870, 0x48c878, 0x7cdc9c, 0xffd070, 0x2c7c58, 0x348860, 0x20583c, 0x64d090, 0x4ca878),
  kb: [0.37, 0.04, 0.75, 0.6], trait: 0xe6ffe0, lattice: 0xd8ffd0, self: 0x6fe870, proc: 0xc8f07a, recall: 0xffffff, assoc: 0xb0f0b0,
  where: WHERE, label: "rgba(190,245,190,.82)",
}, { id: "violet", name: "Violet",
  store: shades(0xf6f0ff, 0xb8a0ff, 0xdcd0ff, 0xc088ff, 0x8a60ff, 0xa88cff, 0xffc27a, 0x5a3cc0, 0x6048c8, 0x402c88, 0xa070f0, 0x7858e0),
  kb: [0.73, 0.035, 0.85, 0.7], trait: 0xeee6ff, lattice: 0xe4dcff, self: 0xa878ff, proc: 0xe08cff, recall: 0xffffff, assoc: 0xc8b0ff,
  where: WHERE, label: "rgba(216,200,255,.82)",
}, { id: "mono", name: "Mono",
  store: shades(0xffffff, 0xc0c8d4, 0xdce0e8, 0xb0b8c4, 0x98a4b4, 0xb4bcc8, 0xf0f0f0, 0x586070, 0x606878, 0x404858, 0x8c98a8, 0x707c8c),
  kb: [0.6, 0.0, 0.12, 0.7], trait: 0xeef0f4, lattice: 0xffffff, self: 0xffffff, proc: 0xaab4c4, recall: 0xffffff, assoc: 0xd0d6e0,
  where: WHERE, label: "rgba(220,226,235,.82)",
}, { id: "aurora", name: "Aurora",
  store: shades(0xeafff6, 0x8ff0c8, 0xc4ffe6, 0xc48cff, 0x3fe0a0, 0x78f0c0, 0xffd27a, 0x7a48d8, 0x6c54d0, 0x46308c, 0x58e0d0, 0x8a70e8),
  kb: [0.44, 0.05, 0.8, 0.62], trait: 0xe0fff2, lattice: 0xd0ffec, self: 0x4ff0b0, proc: 0xb07cff, recall: 0xffffff, assoc: 0xa8f4d8,
  where: WHERE, label: "rgba(180,250,222,.82)",
}, { id: "sunset", name: "Sunset",
  store: shades(0xfff0e6, 0xffb09c, 0xffd4c0, 0xffc060, 0xff6a6a, 0xff9478, 0xffe08a, 0x8c3ca8, 0xa04098, 0x602878, 0xff8050, 0xb84c94),
  kb: [0.02, 0.04, 0.9, 0.66], trait: 0xffe8dc, lattice: 0xffdcc8, self: 0xff7a5c, proc: 0xffb84c, recall: 0xffffff, assoc: 0xffc0a8,
  where: WHERE, label: "rgba(255,206,186,.82)",
}, { id: "lagoon", name: "Lagoon",
  store: shades(0xe8fffc, 0x88e0dc, 0xbcf4f0, 0x9cf07c, 0x1fc4c0, 0x5cdcd4, 0xffc27a, 0x107888, 0x18808c, 0x0c5462, 0x48dca8, 0x2c9ca8),
  kb: [0.49, 0.03, 0.8, 0.58], trait: 0xdffcf8, lattice: 0xd0f8f4, self: 0x2fe0d8, proc: 0x8ce87c, recall: 0xffffff, assoc: 0xa0ece8,
  where: WHERE, label: "rgba(176,240,236,.82)",
}, { id: "gold", name: "Gold",
  store: shades(0xfffbe6, 0xf0d484, 0xfae8b0, 0xfff08a, 0xe0b030, 0xecc860, 0xfff4c8, 0x8c6418, 0x94701c, 0x5c4410, 0xd8c040, 0xb08c28),
  kb: [0.125, 0.025, 0.85, 0.6], trait: 0xfff6d8, lattice: 0xffeec0, self: 0xffcc33, proc: 0xfff08a, recall: 0xffffff, assoc: 0xf8e0a0,
  where: WHERE, label: "rgba(250,228,170,.82)",
}, { id: "neon", name: "Neon",
  store: shades(0xfff0ff, 0xff90e8, 0xffc8f4, 0x40f0ff, 0xff40c8, 0xff78dc, 0xfff060, 0x4830e8, 0x5c38e0, 0x341ca0, 0x30d8ff, 0x8038f0),
  kb: [0.86, 0.05, 1, 0.66], trait: 0xffe6fa, lattice: 0xffd8f8, self: 0xff4fd0, proc: 0x38e8ff, recall: 0xffffff, assoc: 0xffa8ec,
  where: WHERE, label: "rgba(255,190,240,.82)",
}];
const PALETTE = MIND_PALETTES[0];
const hexOf = (v) => `#${v.toString(16).padStart(6, "0")}`;
const mix = (a, b, t) => [16, 8, 0].reduce((out, s) =>
  out | (Math.round(((a >> s) & 255) * (1 - t) + ((b >> s) & 255) * t) << s), 0);

// A character's own colours: the four she picks stand for the rest, the same way a preset's shades lean on its main
// colour. Her stored mind_colors, or a preset's as a place to start from.
export const presetColors = (pal) => ({ main: hexOf(pal.self), accent: hexOf(pal.proc), deep: hexOf(pal.store.conversation), people: hexOf(pal.store.person) });
export function customPalette(colors) {
  const start = presetColors(PALETTE);
  const c = {};
  for (const k of Object.keys(start)) c[k] = parseInt((colors?.[k] || start[k]).slice(1), 16);
  const { main, accent, deep, people } = c;
  const white = 0xffffff;
  const [r, g, b] = [16, 8, 0].map((s) => ((main >> s) & 255) / 255);
  const hi = Math.max(r, g, b), lo = Math.min(r, g, b), span = hi - lo, light = (hi + lo) / 2;
  const hue = !span ? 0 : ((hi === r ? (g - b) / span + 6 : hi === g ? (b - r) / span + 2 : (r - g) / span + 4) / 6) % 1;
  const sat = span ? span / (1 - Math.abs(2 * light - 1)) : 0;
  const soft = mix(main, white, 0.6);
  return { id: "custom", name: "Custom",
    store: shades(mix(main, white, 0.88), mix(main, white, 0.35), soft, accent, main, mix(main, white, 0.2), people,
      deep, mix(deep, main, 0.15), mix(deep, 0x000000, 0.3), mix(accent, main, 0.3), mix(deep, main, 0.4)),
    kb: [hue, span ? 0.035 : 0, sat, Math.min(0.72, Math.max(0.55, light))], trait: mix(main, white, 0.85), lattice: mix(main, white, 0.75),
    self: main, proc: accent, recall: white, assoc: mix(main, white, 0.5), where: WHERE,
    label: `rgba(${(soft >> 16) & 255},${(soft >> 8) & 255},${soft & 255},.82)` };
}
const OUT_COLOR = 0x6fc8ff;      // leaving her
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
// While she thinks (a model call is open) or talks, the cloud brightens and breathes deeper.
const POOL_BUSY_GLOW = 0.9, POOL_BUSY_BREATH = 2.2;   // extra brightness / breathing depth at full stir
const RESPAWN_S = [3, 6], FADE_IN_S = 1.8;
const BEAM_S = 0.5, BEAM_LEAD_S = 0.22;               // the core's command beam, and when the star sets off

// ---------------------------------------------------------------- the pipeline
// When the server sends `processes` (mind_viz.pipeline): her standing memories and personality traits sit on a
// geodesic sphere around the core -- as many points as there are of them, joined to their nearest neighbours -- and
// her main processes (the files that do the work) float inside it as small turning crystals, linked by who calls
// whom in the code. A live event lights the process that did it and runs a pulse in along the link from whoever
// was just active and calls it, so a chat reads: app -> llm_scr -> context_store / knowledge_base -> tts.
const CORE_SPHERE_R = 0.9, PROC_R = 0.62;
const CORE_SPHERE_SPIN = 0.05;   // radians a second: the sphere of memories and traits turns slowly (about 2 min a turn)
// The sphere breathes with her core (same rhythm), and swells once when a standing memory or trait is in play.
const SHELL_BREATH = 0.022, SHELL_PULSE = 0.1;
// While she talks (or sings) the sphere and the core follow her voice's loudness, like her lip sync: how much bigger at
// full voice, and how fast they follow it up and settle back (seconds). Talking takes the sphere over from its breathing
// and pulses (TALK_IN_S / TALK_OUT_S to hand over and back); speech rarely gets past ~0.5, so the level is lifted
// (VOICE_GAIN) before it's used. The idle cloud breathes deeper with it (in and out) and brightens too.
const SHELL_VOICE = 0.16, VOICE_ATTACK_S = 0.035, VOICE_RELEASE_S = 0.12, VOICE_GAIN = 1.8;
const TALK_IN_S = 0.15, TALK_OUT_S = 0.7, TALK_HOLD_S = 0.35;
const POOL_VOICE_DEPTH = 2.6, POOL_VOICE_GLOW = 1.1;
// Its pattern also runs faster while she talks: up to this many times its resting speed (eased, so it never jumps).
const POOL_VOICE_SPEED = 3.5;
// Held work ramps a process up over this many seconds (and lets it fall back over SUSTAIN_FALL_S): the heat
// floor climbs toward full, the spin keeps accelerating, and a gentle in-out pulse grows in -- a long model
// call or agent task reads as alive the whole way instead of a flash going dark.
const SUSTAIN_RAMP_S = 9, SUSTAIN_FALL_S = 4;
const STREAM_COLOR = 0xbfeaff;   // her reply streaming in from the model   // below the 0.3 that brings a process's name forward, so names don't flicker
// A faint glow in her colours filling the sphere: resting opacity, extra when it pulses, size (x its radius), colour.
const CORE_FILL = [0.2, 0.1, 2.25, 0x9fd6ff];
// The people she knows each wear a soft glow of their own: opacity at rest, extra while recalled, size (x importance).
const PERSON_GLOW = [0.24, 0.4, 0.7];
// Its lattice is drawn as thin tubes (WebGL lines are always one pixel), so it can be thicker than the other lines.
const LATTICE_R = 0.008, LATTICE_GLOW = 0.5;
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
// Her self-knowledge is a second shell, round the sphere and clear of it at its fullest swell: unlike the sphere (always
// whole, its points spread over however many there are), it is an even geodesic shell of fixed slots that fills in as
// she learns about herself. It grows as one piece from her oldest self-knowledge: each next memory (oldest first, so
// what she knew keeps its place) takes the free slot on the filled part's edge nearest the direction the meaning map
// gave it. A slot's lattice lines and faces appear once its neighbours are filled; empty slots show as faint points.
// When every slot is taken the shell grows a finer level (12, 42, 162, ... slots), which keeps the old slots.
const SELF_FROM_R = CORE_SPHERE_R * (1 + SHELL_PULSE + 3 * SHELL_BREATH) + 0.06;
const SELF_SHELL_R = SELF_FROM_R + 0.18;
const SELF_LATTICE = [0.32, 0.006], SELF_FACE = 0.14, SELF_LIT = 1.6;   // lattice glow and tube radius, face brightness, extra while recalled
const SELF_EMPTY = [0.05, 0.55];   // an empty slot's point: size, brightness
// Nothing else sits inside the shells: the meaning map keeps memories out past them (mind_viz IMPORTANT_R), and one an
// older server put inside waits just outside, up to INSIDE_OUT further the further out it was.
const LINE_CLEAR_R = SELF_SHELL_R + 0.05, INSIDE_OUT = 0.25;
// A link whose straight line would pass through the shells bends around them: ARC_SEGS pieces along the arc between
// its ends' directions, never nearer the core than LINE_CLEAR_R (except where it leaves a star on a shell).
const ARC_SEGS = 12;
// The services around her (mind_viz.SERVICES): constellations of crystals -- icosahedra, unlike the processes'
// octahedra -- coloured by where they run. Each constellation sits just outside the sphere, facing the processes it
// serves; every crystal is joined to the constellation's centre, and one line runs from the centre to each process.
const SVC_R = CORE_SPHERE_R + 0.95;
const SVC_OPEN_MAX_S = 180;            // a call with no return for this long has fallen out of the event feed
const SVC_HALO = [0.09, 0.22, 0.55];   // the glow at a constellation's centre: resting opacity, extra while in use, size
function procsFor(e) {
  switch (e.kind) {
    case "svc":
      if (e.cat === "probe") return [];
      return [{ llm: "llm_scr", voice: "tts_dispatch", agent: "hermes_ws_bridge" }[e.cat]
        || (e.service === "YouTube" ? "youtube_video" : "llm_scr")];
    case "recall":
      return [{ kb: "knowledge_base", journal: "journal", memory: "context_store", conversation: "context_store",
        person: "discord_bot", song: "songs" }[e.store] || "llm_scr"];
    case "form": return ["knowledge_base"];
    case "thought": return [e.source === "reply" ? "thoughts" : !e.source || e.source === "idle" ? "mind" : "activities"];
    case "activity": return e.activity === "tv" ? ["activities", "youtube_video"] : ["activities"];
    case "idea": return ["mind"];
    case "tool": return ["llm_scr"];
    case "mcp": return ["lumi_mcp"];
    case "step": return e.proc ? [e.proc] : [];
    case "speak": return ["tts_dispatch"];
    case "hear": return [e.source === "speech" ? "stt_dispatch" : e.source === "discord" ? "discord_bot" : "app"];
    case "agent": return ["hermes_ws_bridge"];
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
// something else. depth is 1 at rest and grows while she is thinking or talking.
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
// region over moves differently. amp grows a little while she thinks or talks.
const STAR_DRIFT = 0.018, STAR_DRIFT_SCALE = 2.0;   // stars 0.1 apart move nearly as one; 0.4 apart, quite differently
// Near the core (what matters most to her) stars hold almost still; the drift builds up toward the edge.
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
// A soft glow behind each constellation, in the mix of its own stars' colours and as wide as they really spread, so
// it reads as one region against the black: [resting opacity, extra the more the constellation matters to her, extra
// while one of its memories is recalled]; its size is REGION_SIZE times the members' spread, from REGION_MIN to
// REGION_MAX. Near the core they'd pile up into one wash over the sphere (which has its own glow), so a glow fades in
// from REGION_FROM_R to REGION_FULL_R out.
const REGION_GLOW = [0.07, 0.12, 0.16], REGION_SIZE = 2.4, REGION_MIN = 0.35, REGION_MAX = 1.1;
const REGION_FROM_R = 1.5, REGION_FULL_R = 2.3;
// Faces. A constellation face is a closed idea: three memories each linked to both others (a triangle in her links),
// filled only when even its weakest link is at least FACE_MIN_SIM alike -- brighter up to FACE_FULL_SIM -- in the mix
// of its corners' colours: [resting brightness, extra for the most alike, extra while a corner is recalled].
const FACE_MIN_SIM = 0.3, FACE_FULL_SIM = 0.8, FACE_GLOW = [0.03, 0.09, 0.16];
// ...and only where the three also sit together on the map (no side longer than FACE_MAX_SIDE): alike in words but
// far apart is an echo, not one closed idea.
const FACE_MAX_SIDE = 0.75;
// Focus: only the constellation under the pointer (or one she is recalling, or one the camera has come close to) shows
// its whole figure. At rest each draws just its backbone (the spanning tree, tier 0) dimly; the extra pairs (tier 1),
// the closed faces and the bridges to neighbouring topics (tier 2) come up with focus, and while one is hovered every
// other constellation's lines, faces, stars and name dim to FOCUS_DIM of what they were.
const FOCUS_REST = [0.4, 0.0, 0.2, 0.2];        // resting brightness of tier 0, tier 1, tier 2 lines, and faces
const FOCUS_DIM = 0.18, FOCUS_STAR_DIM = 0.5, FOCUS_EASE = 7;
// ...times FACE_DEPTH[0] for a face of the least important memories, out at the edge, up to FACE_DEPTH[1] for the most
// important, near the core: as her map fills, the faces she has most of (the edge's) stay quiet.
const FACE_DEPTH = [0.15, 2.4];
// A shell face is three neighbouring things she always carries. It is as solid as its least-carried corner: how often
// that standing memory has been recalled, full at SHELL_SETTLED recalls (log scale), so the plates around a new
// standing memory stay thin and fill in as she carries it. Traits have no recall count and stand at SHELL_TRAIT.
// [brightness when barely carried, extra when settled]
const SHELL_FACE = [0.014, 0.16], SHELL_SETTLED = 400, SHELL_TRAIT = 0.5;
// New memories wear a brighter, slightly wider aura: up to (1 + NEW_AURA) on the day they formed, fading over days.
const NEW_AURA = 2.2, NEW_AURA_DAYS = 2.5;
// Memories she has recalled often glow brighter: full extra at RECALL_BRIGHT_AT recalls (log scale).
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

// Faces: flat triangles in per-vertex colour (brightness already in it), with the depth fade, and dimmer on the core
// sphere's far side by uBack (0 for faces out among the constellations).
function faceMaterial(THREE, back = 0) {
  return new THREE.ShaderMaterial({
    uniforms: { uOpacity: { value: 1 }, uCam: { value: new THREE.Vector3(0, 0, 1) }, uFade: { value: new THREE.Vector2(8, 12) } },
    vertexShader: `
      attribute vec3 aColor;
      uniform vec3 uCam;
      varying vec3 vColor;
      ${FADE_GLSL}
      void main() {
        vec4 w = modelMatrix * vec4(position, 1.0);
        vec4 mv = viewMatrix * w;
        float back = clamp(-dot(w.xyz, uCam) / ${CORE_SPHERE_R.toFixed(2)}, 0.0, 1.0);
        vColor = aColor * depthFade(-mv.z) * (1.0 - ${back.toFixed(2)} * back);
        gl_Position = projectionMatrix * mv;
      }`,
    fragmentShader: `
      uniform float uOpacity;
      varying vec3 vColor;
      void main() { gl_FragColor = vec4(vColor * uOpacity, 1.0); }`,
    transparent: true, depthWrite: false, depthTest: false, side: THREE.DoubleSide, blending: THREE.AdditiveBlending,
  });
}

// Every triangle in a set of edges ([a, b, ...] pairs of anything): [a, b, c, the three edges' extras].
function triangles(edges, key = (n) => n) {
  const adj = new Map();
  const add = (a, b, e) => { if (!adj.has(a)) adj.set(a, new Map()); adj.get(a).set(b, e); };
  for (const e of edges) { add(e[0], e[1], e); add(e[1], e[0], e); }
  const out = [];
  for (const [a, na] of adj) for (const [b, eab] of na) {
    if (key(b) <= key(a)) continue;
    for (const [c, ebc] of adj.get(b)) if (key(c) > key(b) && na.has(c)) out.push([a, b, c, [eab, ebc, na.get(c)]]);
  }
  return out;
}

// An icosphere's unit corners and faces after `level` subdivisions (12, 42, 162, ... corners); each level keeps the
// last one's corners, in the same order, and adds the midpoints.
function icosphere(level) {
  const t = (1 + Math.sqrt(5)) / 2;
  const v = [[-1, t, 0], [1, t, 0], [-1, -t, 0], [1, -t, 0], [0, -1, t], [0, 1, t], [0, -1, -t], [0, 1, -t],
    [t, 0, -1], [t, 0, 1], [-t, 0, -1], [-t, 0, 1]].map(norm3);
  let f = [[0, 11, 5], [0, 5, 1], [0, 1, 7], [0, 7, 10], [0, 10, 11], [1, 5, 9], [5, 11, 4], [11, 10, 2], [10, 7, 6],
    [7, 1, 8], [3, 9, 4], [3, 4, 2], [3, 2, 6], [3, 6, 8], [3, 8, 9], [4, 9, 5], [2, 4, 11], [6, 2, 10], [8, 6, 7], [9, 8, 1]];
  for (let l = 0; l < level; l++) {
    const mid = new Map();
    const m = (a, b) => {
      const k = a < b ? `${a}_${b}` : `${b}_${a}`;
      if (!mid.has(k)) { mid.set(k, v.length); v.push(norm3(v[a].map((x, i) => x + v[b][i]))); }
      return mid.get(k);
    };
    f = f.flatMap(([a, b, c]) => { const ab = m(a, b), bc = m(b, c), ca = m(c, a); return [[a, ab, ca], [b, bc, ab], [c, ca, bc], [ab, bc, ca]]; });
  }
  return { v, f };
}

// Her self-knowledge on its shell (see SELF_SHELL_R): sets each member's pos and returns the lattice between filled
// slots ([a, b] edges) and the faces whose three slots are all filled ([a, b, c]), as members.
function placeSelfShell(members) {
  if (!members.length) return null;
  let level = 0;
  while (10 * 4 ** level + 2 < members.length && level < 4) level++;   // corners: 12, 42, 162, 642, 2562
  const { v, f } = icosphere(level);
  const slot = new Array(v.length).fill(null), next = v.map(() => new Set());
  for (const [a, b, c] of f) { next[a].add(b).add(c); next[b].add(a).add(c); next[c].add(a).add(b); }
  const order = [...members].sort((a, b) => (a.t || 0) - (b.t || 0) || (a.id < b.id ? -1 : 1));
  for (const n of order.slice(0, v.length)) {
    const d = norm3(n.pos), first = !slot.some(Boolean);
    let best = -1, bestDot = -2;
    v.forEach((u, k) => {
      if (slot[k] || (!first && ![...next[k]].some((j) => slot[j]))) return;   // the edge of what is filled
      const dot = u[0] * d[0] + u[1] * d[1] + u[2] * d[2];
      if (dot > bestDot) { bestDot = dot; best = k; }
    });
    slot[best] = n;
    n.pos = v[best].map((x) => x * SELF_SHELL_R);
    n.self = true;
    n.selfShell = true;
  }
  const edges = new Map(), tris = [];
  for (const [a, b, c] of f) {
    for (const [x, y] of [[a, b], [b, c], [c, a]]) if (slot[x] && slot[y]) edges.set(x < y ? `${x}_${y}` : `${y}_${x}`, [slot[x], slot[y]]);
    if (slot[a] && slot[b] && slot[c]) tris.push([slot[a], slot[b], slot[c]]);
  }
  return { edges: [...edges.values()], tris, members: slot.filter(Boolean),
    empty: v.filter((_, k) => !slot[k]).map((u) => u.map((x) => x * SELF_SHELL_R)) };
}

// Whether the straight line from pa to pb passes through the shells: nearer the core than LINE_CLEAR_R, or, from a
// star on a shell, back in under that star.
function crossesSphere(pa, pb) {
  const v = [0, 1, 2].map((k) => pb[k] - pa[k]), vv = v[0] ** 2 + v[1] ** 2 + v[2] ** 2 || 1;
  const t = clamp01(-(pa[0] * v[0] + pa[1] * v[1] + pa[2] * v[2]) / vv);
  const clear = Math.min(LINE_CLEAR_R, 0.98 * Math.min(Math.hypot(...pa), Math.hypot(...pb)));
  return Math.hypot(pa[0] + t * v[0], pa[1] + t * v[1], pa[2] + t * v[2]) < clear;
}

// The point t (0-1) along the arc from pa to pb around the core: the direction turns evenly between the ends' (through
// a sideways one when they face opposite ways), the distance goes from one end's to the other's, never under
// LINE_CLEAR_R away from the ends (an end on a shell is left from where it is, rising clear within a quarter).
function arcPoint(pa, pb, t, out, o) {
  const ra = Math.hypot(...pa) || 1, rb = Math.hypot(...pb) || 1;
  let ua = pa.map((v) => v / ra), ub = pb.map((v) => v / rb), s = t;
  let dot = ua[0] * ub[0] + ua[1] * ub[1] + ua[2] * ub[2];
  if (dot < -0.98) {   // nearly opposite: go round by a direction at right angles to both
    const side = norm3(Math.abs(ua[1]) < 0.9 ? [ua[2], 0, -ua[0]] : [0, -ua[2], ua[1]]);
    if (t < 0.5) { ub = side; s = t * 2; } else { ua = side; s = t * 2 - 1; }
    dot = ua[0] * ub[0] + ua[1] * ub[1] + ua[2] * ub[2];
  }
  const ang = Math.acos(Math.max(-1, Math.min(1, dot))), sn = Math.sin(ang) || 1;
  const wa = ang < 1e-4 ? 1 - s : Math.sin((1 - s) * ang) / sn, wb = ang < 1e-4 ? s : Math.sin(s * ang) / sn;
  const along = ra + (rb - ra) * t, rise = clamp01(Math.min(t, 1 - t) * 4);
  const r = Math.max(along, LINE_CLEAR_R * rise + along * (1 - rise));
  for (let k = 0; k < 3; k++) out[o + k] = (ua[k] * wa + ub[k] * wb) * r;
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
        // her voice deepens its breathing, in and out alike, syllable by syllable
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
      if (e.type === "prompt") return ["out", say("⇢ handed a task to her agent")];
      if (e.type === "tool.start") return ["in", `⚙ agent · ${e.name}`];
      if (e.type === "message.complete") return ["in", "⇠ agent replied"];
      return null;
    default: return null;
  }
}

// ---------------------------------------------------------------- layout
// Position is the meaning map from Lumi's server (mind_viz._meaning_map): a 3D
// layout of how alike her memories are -- alike memories form a constellation (named
// after its most central memory) -- where the distance from the core in the middle
// is how important a memory is to her (mind_viz._importance).
const LABEL_CHARS = 34;

function norm3(a) { const l = Math.hypot(...a) || 1; return a.map((x) => x / l); }

// How important a memory is to her (the server's importance score; older servers: a rough guess).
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
      key: `g${gi}`, members, count: members.length, wave: Math.sin(gi * 2.3), heat: 0, hov: 0, near: 0, focus: 0,
      name: name.length > LABEL_CHARS ? `${name.slice(0, LABEL_CHARS - 1)}…` : name,
      labelPos: out.map((v) => v * (dist + 0.22)),
    };
  });
  for (const n of list) {
    n.group = groups[n.grp] || null;
    n.alsoGroups = (n.also || []).map((g) => groups[g]).filter((g) => g && g !== n.group);   // a memory can belong to more than one
  }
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
.lumi-brain .lb-top .lb-mood { color: #e6edf3; opacity: .8; }
.lumi-brain .lb-feed { display: flex; flex-direction: column-reverse; gap: 1px; }
.lb-ev { white-space: nowrap; overflow: hidden; text-overflow: ellipsis; opacity: .85; color: #b9c4d6;
  animation: lb-in .4s ease-out; }
.lb-ev.out { color: #8fd3ff; } .lb-ev.in { color: #ffc98a; } .lb-ev.recall { color: #d9c2ff; }
.lb-ev.thought { color: #b6f6ff; } .lb-ev.voice { color: #ffb3dc; }
.lb-ev.stream { color: #a8ecff; animation: none; }   /* rebuilt several times a second: no fade-in flicker */
@keyframes lb-in { from { opacity: 0; transform: translateY(4px); } }
.lumi-brain .lb-fail { position: absolute; inset: 0; display: grid; place-items: center; color: #8d9aab;
  font-size: 12px; padding: 20px; text-align: center; }
.lumi-brain.full { position: fixed; inset: 0; z-index: 1000; border-radius: 0; cursor: grab; height: auto !important; }
.lumi-brain.full.overlay { position: absolute; z-index: auto; }
.lumi-brain.fill { position: absolute; inset: 0; height: auto !important; cursor: grab; }
.lumi-brain.fill:active { cursor: grabbing; }
.lumi-brain .lb-tip .lb-edit { pointer-events: auto; align-self: flex-start; margin-top: 3px;
  background: none; border: 1px solid #3a4658; border-radius: 5px; color: #9fb2c8; font: inherit; font-size: 8.6px; padding: 2px 7px; cursor: pointer; }
.lumi-brain .lb-tip .lb-edit:hover { border-color: #e8b64c; color: #e8b64c; }
.lumi-brain.full:active { cursor: grabbing; }
.lumi-brain.full .lb-hud { left: 18px; bottom: 16px; right: auto; max-width: min(640px, 70%); font-size: 8.8px; }
.lumi-brain.full .lb-top { font-size: 9.2px; margin-bottom: 3px; }
.lumi-brain.full .lb-now { display: none; }      /* the state panel says it in full screen */
.lumi-brain .lb-state { position: absolute; right: 18px; bottom: 16px; max-width: min(360px, 40%); text-align: right;
  pointer-events: none; display: flex; flex-direction: column; gap: 3px; }
.lumi-brain:not(.full) .lb-state { display: none; }
.lb-state .lb-doing { font-size: 13px; letter-spacing: .02em; color: #e8f4ff; text-shadow: 0 0 10px rgba(110,200,255,.55); }
.lb-state .lb-doing i { display: inline-block; width: 7px; height: 7px; border-radius: 50%; margin-right: 7px; vertical-align: 1px;
  background: var(--c, #6ec8ff); box-shadow: 0 0 8px var(--c, #6ec8ff); animation: lb-beat 1.6s ease-in-out infinite; }
.lb-state .lb-room { font-size: 9px; color: #9fb2c8; }
.lb-state .lb-detail { font-size: 8.4px; color: #7f91a8; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
@keyframes lb-beat { 50% { opacity: .45; } }
/* narrow (a split screen, a phone): no legend; her state goes top left so it doesn't sit on the feed */
.lumi-brain.full { container-type: size; }
@container (max-width: 620px) {
  .lumi-brain.full .lb-legend { display: none; }
  .lumi-brain .lb-state { top: 16px; bottom: auto; left: 18px; right: 70px; max-width: none; text-align: left; }
  .lumi-brain.full .lb-hud { max-width: calc(100% - 36px); }
  .lumi-brain.has-who .lb-state { top: 60px; }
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
.lumi-brain .lb-who { position: absolute; top: 12px; left: 18px; right: 66px; z-index: 3; display: flex; gap: 6px;
  overflow-x: auto; scrollbar-width: none; }
.lumi-brain .lb-who[hidden] { display: none; }
.lumi-brain .lb-who button { flex: none; display: inline-flex; align-items: center; gap: 7px; height: 36px; padding: 0 14px;
  border-radius: 18px; border: 1px solid #243040; background: rgba(19,26,34,.8); color: #9fb2c8; font: inherit;
  font-size: 13px; cursor: pointer; touch-action: manipulation; }
.lumi-brain .lb-who button i { width: 8px; height: 8px; border-radius: 50%; background: color-mix(in srgb, var(--c) 72%, #fff); }
.lumi-brain .lb-who button:hover { background: #212b37; color: #e6edf3; }
.lumi-brain .lb-who button:focus-visible { outline: 2px solid #6ec8ff; outline-offset: 2px; }
.lumi-brain .lb-who button[aria-pressed="true"] { color: #fff; border-color: color-mix(in srgb, var(--c) 72%, #fff); background: #1b2633; }
.lumi-brain .lb-who button[aria-pressed="true"] i { box-shadow: 0 0 8px color-mix(in srgb, var(--c) 72%, #fff); }
.lumi-brain.has-who .lb-legend { top: 60px; }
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
  const hex = hexOf;
  const kb = `hsl(${Math.round(pal.kb[0] * 360)} ${Math.round(pal.kb[2] * 100)}% ${Math.round(pal.kb[3] * 100)}%)`;
  const s = pal.store;
  // kind: the stores a star must be from for the key to list it (a mind with none of them doesn't show the entry)
  const item = (c, text, kind = "") => `<span${kind ? ` data-kind="${kind}"` : ""}><i style="--c:${c}"></i>${text}</span>`;
  return [
    item("#fff1c9", say("core: now · colour is her mood, breathing is how busy she is")),
    item(hex(s.memory), "standing memories", "memory"), item(hex(pal.trait), "personality traits", "trait"), item(hex(pal.self), say("herself"), "self"),
    item(hex(pal.proc), "processes (files), lit when working"), item(kb, "knowledge", "kb"), item(hex(s.person), "people", "person"),
    item(hex(s.conversation), "conversations &amp; their moments", "conversation moment"), item(hex(s.game), "game nights", "game"),
    item(hex(s.topic), "topics with Aria &amp; Ciel", "topic"), item(hex(s.journal), "journal days", "journal"),
    item(hex(s.thought), "thoughts", "thought"), item(hex(s.idea), "ideas", "idea"), item(hex(s.song), "songs", "song"),
    item(hex(s.video), "watched together", "video sitting"), item("#c8ccd4", "idle attention"),
    `<span>services: ${Object.entries(pal.where).map(([w, c]) => `<i style="--c:${hex(c)}"></i>${w}`).join(" ")}</span>`,
  ].join("");
}

export function createMindMap(host, opts = {}) {
  injectCss();
  const overlayMode = opts.mode === "overlay";
  const fillMode = !!opts.fill;     // a host's pane: live without a click, sized by the pane
  const hexNum = (v, dflt) => (typeof v === "string" && /^#[0-9a-fA-F]{6}$/.test(v) ? parseInt(v.slice(1), 16) : (typeof v === "number" ? v : dflt));
  const outCol = hexNum(opts.outColor, OUT_COLOR);   // a call going out
  const inCol = hexNum(opts.inColor, IN_COLOR);      // an answer coming back
  WORDS = opts.words || {};
  // the palette in use (setPalette): Lumi's, or a host's own colours over it
  const pal = { ...PALETTE, ...(opts.palette || {}), store: { ...PALETTE.store, ...((opts.palette || {}).store || {}) },
                where: { ...PALETTE.where, ...((opts.palette || {}).where || {}) } };
  let paletteId = PALETTE.id;
  const bg = hexNum(opts.background, pal.bg ?? BG);
  // the floating text (constellation, process and service names): on unless this screen turned it off
  const TEXT_KEY = "lumi-mind-text";
  let showText = true;
  try { showText = localStorage.getItem(TEXT_KEY) !== "off"; } catch { /* storage off */ }
  host.innerHTML = `
    <div class="lumi-brain${overlayMode ? " full overlay" : ""}${fillMode ? " fill" : ""}${showText ? "" : " no-text"}" title="${overlayMode || fillMode ? "" : "Click for full screen"}"
         style="background:#${bg.toString(16).padStart(6, "0")};--lb-group:${pal.label};--lb-self:#${pal.self.toString(16).padStart(6, "0")};--lb-proc:#${pal.proc.toString(16).padStart(6, "0")}c0">
      <div class="lb-stage"></div>
      <div class="lb-labels"></div>
      <div class="lb-hud">
        <div class="lb-top"><span class="lb-mood"></span><span class="lb-now"></span></div>
        <div class="lb-feed"></div>
      </div>
      <div class="lb-state"><div class="lb-doing"></div><div class="lb-room"></div><div class="lb-detail"></div></div>
      <div class="lb-tip" hidden></div>
      <div class="lb-who" role="group" aria-label="Whose mind" hidden></div>
      <button class="lb-close" title="Close (Esc)" ${overlayMode ? "" : "hidden"}>✕</button>
      <div class="lb-zoom" ${overlayMode ? "" : "hidden"}>
        <button data-zoom="in" title="Zoom in" aria-label="Zoom in">＋</button>
        <button data-zoom="out" title="Zoom out" aria-label="Zoom out">－</button>
        <button data-zoom="home" title="Back to the whole map" aria-label="Reset view">⟲</button>
        <button data-zoom="text" title="Show or hide the names" aria-label="Show or hide the names">Aa</button>
        ${opts.onSplit ? `<button data-zoom="split" title="Split the screen with Lumi" aria-label="Split the screen with Lumi">◫</button>` : ""}
      </div>
      <div class="lb-legend" ${overlayMode ? "" : "hidden"}>
        <div class="lb-key lb-colours">${legendKey(pal)}</div>
        <div class="lb-key">
          <span>together: alike</span><span>${say("closer to the core, bigger, brighter: more important to her")}</span>
          <span>lines: most alike</span><span>bright: being recalled now</span>
          <span>pale links: recalled together</span>
          <span><i style="--c:#6fc8ff"></i>call going out</span><span><i style="--c:#ffb86b"></i>answer coming in</span>
          <span><i style="--c:#ff9fd2"></i>${say("her voice")}</span><span><i style="--c:#7fe0ff"></i>something heard</span>
        </div>
        <em>drag to orbit · right-drag to pan · scroll, pinch, double-tap or ＋/－ to zoom · hover or tap a star · Esc to close</em>
      </div>
    </div>`;
  const wrap = host.firstElementChild;
  const stage = wrap.querySelector(".lb-stage");
  const labelsEl = wrap.querySelector(".lb-labels");
  const moodEl = wrap.querySelector(".lb-mood");
  const nowEl = wrap.querySelector(".lb-now");
  const stateEls = { doing: wrap.querySelector(".lb-doing"), room: wrap.querySelector(".lb-room"),
                     detail: wrap.querySelector(".lb-detail") };
  let roomNow = null, agentNow = {}, thinkingNow = false, stateShown = "";
  let streamLive = null;           // { who: "model" | "agent", chars, at }: a reply streaming in right now
  const feedEl = wrap.querySelector(".lb-feed");
  const tipEl = wrap.querySelector(".lb-tip");
  const closeBtn = wrap.querySelector(".lb-close");
  const legendEl = wrap.querySelector(".lb-legend");
  const zoomEl = wrap.querySelector(".lb-zoom");
  const whoEl = wrap.querySelector(".lb-who");
  whoEl.addEventListener("click", (e) => {
    const id = e.target.closest("button")?.dataset.who;
    if (id) opts.onCharacter?.(id);
  });
  // Another set of colours: everything built from pal is rebuilt with the stars.
  function setPalette(id, colors) {
    const next = id === "custom" ? customPalette(colors) : MIND_PALETTES.find((p) => p.id === id) || PALETTE;
    const key = id === "custom" ? `custom:${JSON.stringify(colors)}` : next.id;
    if (key === paletteId) return;
    paletteId = key;
    Object.assign(pal, next);
    wrap.style.setProperty("--lb-group", pal.label);
    wrap.style.setProperty("--lb-self", hexOf(pal.self));
    wrap.style.setProperty("--lb-proc", `${hexOf(pal.proc)}c0`);
    legendEl.querySelector(".lb-colours").innerHTML = legendKey(pal);
    nodesRev = null;
    syncLegend();
  }

  // the key lists the kinds of star this mind has (a young mind has a few)
  function syncLegend() {
    const have = new Set(nodes.map((n) => (n.about_self ? "self" : n.store)));
    for (const n of nodes) have.add(n.store);
    for (const el of legendEl.querySelectorAll("[data-kind]")) el.hidden = nodes.length > 0 && !el.dataset.kind.split(" ").some((k) => have.has(k));
  }

  let T = null, renderer = null, scene, camera, starMat, haloMat, poolMat, glowTex, ringTex, halos = null;
  let failed = false, visible = false, full = overlayMode;
  let destroyed = false, busyNow = false, vrm = null, sceneReady = false;   // destroy(), setBusy(), the optional VRM, the scene exists
  // the optional VRM's face (face.js) and the eyes' aim in the world (eye_aim.js), shared with room.js's avatar
  let face = null, eyeAim = null, eyePitch = 0;
  const gaze = { point: null, yawLimit: 5, pitchLimit: 3.5 };
  const live = () => full || fillMode;   // a pane's map answers the pointer without being opened
  const pending = {};
  let mood = { valence: 0.15, arousal: 0.35, energy: 0.7 };
  let online = true;

  // stars
  let focusMix = 0, nodesRev = null, nodes = [], byId = new Map(), groups = [], groupLabels = [], starGeo = null, stars = null, heat = null;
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
  let stir = 0;                   // 0..1: how much she is thinking/talking right now (the idle cloud follows it)
  let shellPulse = 0, shellScale = 1, shellLit = 0;   // the core sphere: a swell when a standing memory or trait is used
  let voice = 0;                  // 0..1: how loud her voice is right now (opts.voiceLevel, the lip sync's level)
  let talk = 0, voiceAt = -1e9;   // 0..1: how much her voice has taken the sphere over; when it was last heard
  let poolTime = 0, poolSpeed = 1;  // the idle cloud's own clock: its noise runs faster while she talks
  const scheduled = [];
  let seenEventId = 0, seenLast = 0;
  const feed = [];
  let clock = 0, lastMs = 0;
  let moodCol = null;

  const HOME_RADIUS = 8.4;
  let shellGroup = null;           // the core sphere's lattice tubes
  let selfGroup = null, selfMembers = [];   // her self-knowledge's shell: lattice and faces, and the stars on it
  let personGlows = [];            // [node, sprite]: the glow around each person
  let regionGlows = [];            // [group, sprite, its members off the sphere]: the soft glow behind each constellation
  let fillTex = null;
  let faceMesh = null, faceList = [];   // the constellations' closed ideas: [{ a, b, c, rest, color }]
  let camDir = null;               // unit vector from the centre toward the camera
  // ---- a search (mind_search.js): the stars found stay lit, everything else steps back
  let found = null, foundMix = 0;      // found: a Set of node ids, or null when nothing's being searched
  const FOUND_DIM = 0.07;              // how much of a star that wasn't found is left
  const isFound = (n) => !!n && !!found && (found.has(n.id));
  const unfound = (n) => 1 - (1 - FOUND_DIM) * foundMix * (isFound(n) ? 0 : 1);
  function goTo(id) {                  // bring one star to the middle and show its card
    const n = nodes.find((x) => x.id === id);
    if (!n) return false;
    [orbit.tx, orbit.ty, orbit.tz] = n.pos;
    orbit.zoomTo = 3.2;
    orbit.vt = orbit.vp = 0;
    orbit.lastInput = clock;
    const r = renderer.domElement.getBoundingClientRect();
    lastPointer = null;
    showCard(n, { x: r.left + r.width / 2, y: r.top + r.height / 2 }, true);
    return true;
  }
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
      stage.innerHTML = `<div class="lb-fail">This screen can't do WebGL, so ${say("her mind")} can't be drawn here.</div>`;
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
    moodCol = new T.Color(0xfff1c9);
    camDir = new T.Vector3(0, 0, 1);

    const sprite = (opacity) => new T.Sprite(new T.SpriteMaterial({ map: glowTex, transparent: true, opacity,
      depthWrite: false, depthTest: false, blending: T.AdditiveBlending }));
    coreHaze = sprite(0.12); coreGlow = sprite(0.5); corePin = sprite(1);
    coreFill = sprite(CORE_FILL[0]);
    fillTex = lightTexture(T, "fill");
    coreFill.material.map = fillTex;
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
    sceneReady = true;   // loadAvatar can go ahead now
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
    let selfShell = null;
    if (pipelineMode) {
      selfShell = placeSelfShell(nodes.filter((n) => n.about_self && n.store !== "memory" && Array.isArray(n.pos)));
      // anything else inside the shells (from an older server) waits just outside them
      for (const n of nodes) {
        const r = Array.isArray(n.pos) ? Math.hypot(...n.pos) : Infinity;
        if (n.self || n.store === "memory" || n.store === "trait" || r >= LINE_CLEAR_R) continue;
        const want = LINE_CLEAR_R + INSIDE_OUT * (r / LINE_CLEAR_R);
        n.pos = n.pos.map((v) => v / (r || 1) * want);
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
      // the more important a memory is to her, the bigger and brighter its star
      const imp = presence(n);
      n.baseSize = ({ memory: 0.16, person: 0.14, sitting: 0.06, moment: 0.08, trait: 0.1 }[n.store] ?? 0.1) * (0.55 + 0.6 * imp);
      n.rest = 0.32 + 0.75 * imp + (n.self ? 0.35 : 0);
      // what she keeps coming back to shines brighter (the core sphere is recalled every turn, so not those)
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
    for (const [i, j, sim, tier] of data.links || []) {
      if (!nodes[i] || !nodes[j]) continue;
      // what is on the shells is joined by the shells' own lattices, and only those: a line from a shell out to a memory
      // would have to bend round the shells (the sphere turns under it), and read as a tangle, not a link
      if (nodes[i].onSphere || nodes[i].selfShell || nodes[j].onSphere || nodes[j].selfShell) continue;
      linePairs.push({ a: nodes[i], b: nodes[j], tier: tier ?? 0, ga: nodes[i].group, gb: nodes[j].group, base: 0.03 + 0.2 * clamp01((sim - 0.2) / 0.6) });
    }
    if (!lattice.length) for (const n of nodes) if (n.store === "memory") linePairs.push({ a: n, b: null, base: 0.15 });
    buildLattice(lattice);
    buildSelfShell(selfShell);
    for (const [, sp] of personGlows) { scene.remove(sp); sp.material.dispose(); }
    personGlows = nodes.filter((n) => n.store === "person").map((n) => {
      const sp = new T.Sprite(new T.SpriteMaterial({ map: glowTex, color: n.color, transparent: true, opacity: PERSON_GLOW[0],
        depthWrite: false, depthTest: false, blending: T.AdditiveBlending }));
      sp.scale.setScalar(PERSON_GLOW[2] * (0.6 + 0.6 * presence(n)));
      sp.renderOrder = 1;
      scene.add(sp);
      return [n, sp];
    });
    for (const [, sp] of regionGlows) { scene.remove(sp); sp.material.dispose(); }
    regionGlows = groups.map((g) => {
      const ms = g.members.filter((n) => !n.onSphere);   // the sphere has its own glow
      if (ms.length < 2) return null;
      const color = new T.Color(0, 0, 0);
      for (const n of ms) color.add(n.color.clone().multiplyScalar(1 / ms.length));
      const c = [0, 1, 2].map((k) => ms.reduce((t, n) => t + n.pos[k], 0) / ms.length);
      const spread = Math.sqrt(ms.reduce((t, n) => t + (n.pos[0] - c[0]) ** 2 + (n.pos[1] - c[1]) ** 2 + (n.pos[2] - c[2]) ** 2, 0) / ms.length);
      g.matters = ms.reduce((t, n) => t + presence(n), 0) / ms.length;
      g.outward = clamp01((Math.hypot(...c) - REGION_FROM_R) / (REGION_FULL_R - REGION_FROM_R));
      const sp = new T.Sprite(new T.SpriteMaterial({ map: fillTex, color, transparent: true, opacity: REGION_GLOW[0],
        depthWrite: false, depthTest: false, blending: T.AdditiveBlending }));
      sp.scale.setScalar(Math.min(REGION_MAX, Math.max(REGION_MIN, spread * REGION_SIZE)));
      sp.position.set(...c);
      sp.renderOrder = -1;
      scene.add(sp);
      return [g, sp, ms];
    }).filter(Boolean);
    // one label per name: constellations the server named alike ("Videos from DougDoug") share one, at their middle
    for (const l of groupLabels) l.el.remove();
    const byName = new Map();
    for (const g of groups) {
      if (!byName.has(g.name)) byName.set(g.name, []);
      byName.get(g.name).push(g);
    }
    groupLabels = [...byName.entries()].map(([name, gs]) => {
      const el = document.createElement("div");
      el.className = `lb-label group${isSelf(name) ? " self" : ""}`;
      el.textContent = name;
      labelsEl.appendChild(el);
      const w = gs.reduce((t, g) => t + g.count, 0);
      const pos = selfShell && isSelf(name) ? [0, SELF_SHELL_R + 0.1, 0]   // her shell's name sits on top of it
        : [0, 1, 2].map((k) => gs.reduce((t, g) => t + g.labelPos[k] * g.count, 0) / w);
      return { el, groups: gs, pos, count: w, heat: 0 };
    });
    // a link that would cut through the shells goes round them in ARC_SEGS pieces (see arcPoint); l.o is its first piece
    let segs = 0;
    for (const l of linePairs) {
      l.segs = l.b && crossesSphere(l.a.pos, l.b.pos) ? ARC_SEGS : 1;
      l.o = segs;
      segs += l.segs;
    }
    const lp = new Float32Array(segs * 6);
    for (const l of linePairs) writeLine(l, lp, l.a.pos, l.b ? l.b.pos : CORE);
    const lg = new T.BufferGeometry();
    lg.setAttribute("position", new T.BufferAttribute(lp, 3));
    lg.setAttribute("color", new T.BufferAttribute(new Float32Array(segs * 6), 3));
    lines = new T.LineSegments(lg, new T.LineBasicMaterial({ vertexColors: true, transparent: true,
      depthWrite: false, depthTest: false, blending: T.AdditiveBlending }));
    lines.renderOrder = 1;
    scene.add(lines);
    // the closed ideas: a face wherever three memories are each linked to both others, all at least FACE_MIN_SIM alike
    if (faceMesh) { scene.remove(faceMesh); faceMesh.geometry.dispose(); faceMesh.material.dispose(); faceMesh = null; }
    // (never across the sphere: a face there would cover her processes with something they don't hold)
    // (and not her self-knowledge's: its shell has its own faces)
    const loose = (n) => n && !n.onSphere && !n.selfShell;
    const side = (a, b) => Math.hypot(a.pos[0] - b.pos[0], a.pos[1] - b.pos[1], a.pos[2] - b.pos[2]);
    faceList = triangles((data.links || []).filter(([i, j, sim]) => sim >= FACE_MIN_SIM && loose(nodes[i]) && loose(nodes[j])
      && side(nodes[i], nodes[j]) <= FACE_MAX_SIDE && !crossesSphere(nodes[i].pos, nodes[j].pos)))
      .map(([i, j, k, es]) => {
        const [a, b, c] = [nodes[i], nodes[j], nodes[k]];
        const color = new T.Color(0, 0, 0);
        for (const n of [a, b, c]) color.add(n.color.clone().multiplyScalar(1 / 3));
        const weakest = Math.min(...es.map((e) => e[2]));
        const matters = (presence(a) + presence(b) + presence(c)) / 3;   // the closed ideas nearest the core show most
        return { a, b, c, color, g: a.group, rest: (FACE_GLOW[0] + FACE_GLOW[1] * clamp01((weakest - FACE_MIN_SIM) / (FACE_FULL_SIM - FACE_MIN_SIM)))
          * (FACE_DEPTH[0] + (FACE_DEPTH[1] - FACE_DEPTH[0]) * matters) };
      });
    if (faceList.length) {
      const fg = new T.BufferGeometry();
      fg.setAttribute("position", new T.BufferAttribute(new Float32Array(faceList.length * 9), 3));
      fg.setAttribute("aColor", new T.BufferAttribute(new Float32Array(faceList.length * 9), 3));
      faceMesh = new T.Mesh(fg, faceMaterial(T));
      faceMesh.frustumCulled = false;
      faceMesh.renderOrder = 0;
      scene.add(faceMesh);
    }
    assocDirty = true;
    buildProcesses(pipelineMode ? data : null);
    syncLegend();
  }

  // The sphere's lattice: a white tube per edge, all in one group that turns and breathes like the sphere's stars
  // (which hold still otherwise, so the tubes always meet them).
  // A shell's lattice: a tube per edge ([a, b] stars), with its own shader: the depth fade, and dimmer on the shell's far
  // side (shellR its radius; per vertex, so a tube running front to back fades along its length).
  function tubeMesh(edges, color, glow, radius, shellR) {
    const geo = new T.CylinderGeometry(1, 1, 1, 6, 1, true);
    const mat = new T.ShaderMaterial({
      uniforms: { uColor: { value: new T.Color(color) }, uOpacity: { value: glow },
                  uCam: { value: new T.Vector3(0, 0, 1) }, uFade: { value: new T.Vector2(8, 12) } },
      vertexShader: `
        uniform vec3 uCam;
        varying float vLight;
        ${FADE_GLSL}
        void main() {
          vec4 w = modelMatrix * instanceMatrix * vec4(position, 1.0);
          vec4 mv = viewMatrix * w;
          float back = clamp(-dot(w.xyz, uCam) / ${shellR.toFixed(2)}, 0.0, 1.0);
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
      m.compose(pa.clone().add(pb).multiplyScalar(0.5), q, new T.Vector3(radius, dir.length(), radius));
      mesh.setMatrixAt(k, m);
    });
    mesh.frustumCulled = false;
    mesh.renderOrder = 1;
    return mesh;
  }

  // Her self-knowledge's shell (placeSelfShell): its lattice between filled slots and its faces where three are filled.
  // It holds still -- an even shell, unlike the turning sphere inside it -- and lights while she recalls herself.
  function buildSelfShell(shell) {
    if (selfGroup) { scene.remove(selfGroup); for (const c of selfGroup.children) { c.geometry.dispose(); c.material.dispose(); } selfGroup = null; }
    selfMembers = [];
    if (!shell) return;
    selfMembers = shell.members;
    selfGroup = new T.Group();
    if (shell.edges.length) selfGroup.add(tubeMesh(shell.edges, pal.self, SELF_LATTICE[0], SELF_LATTICE[1], SELF_SHELL_R));
    if (shell.tris.length) {
      const pos = new Float32Array(shell.tris.length * 9), col = new Float32Array(shell.tris.length * 9), c = new T.Color(pal.self);
      shell.tris.forEach((t, k) => t.forEach((n, j) => {
        pos.set(n.pos, k * 9 + j * 3); col.set([c.r * SELF_FACE, c.g * SELF_FACE, c.b * SELF_FACE], k * 9 + j * 3);
      }));
      const fg = new T.BufferGeometry();
      fg.setAttribute("position", new T.BufferAttribute(pos, 3));
      fg.setAttribute("aColor", new T.BufferAttribute(col, 3));
      const faces = new T.Mesh(fg, faceMaterial(T, SHELL_BACK));
      faces.frustumCulled = false;
      faces.renderOrder = 0;
      selfGroup.add(faces);
    }
    if (shell.empty.length) {   // the slots still to fill, so the shell reads whole while it grows
      const eg = new T.BufferGeometry(), c = new T.Color(pal.self), k = shell.empty.length;
      eg.setAttribute("position", new T.BufferAttribute(Float32Array.from(shell.empty.flat()), 3));
      eg.setAttribute("aColor", new T.BufferAttribute(Float32Array.from({ length: k * 3 }, (_, i) => [c.r, c.g, c.b][i % 3]), 3));
      eg.setAttribute("aSize", new T.BufferAttribute(new Float32Array(k).fill(SELF_EMPTY[0]), 1));
      eg.setAttribute("aGlow", new T.BufferAttribute(new Float32Array(k).fill(SELF_EMPTY[1]), 1));
      const pts = new T.Points(eg, starMaterial(T));
      pts.material.uniforms.uScale = starMat.uniforms.uScale;   // sized with the stars as the view resizes
      pts.renderOrder = 2;
      selfGroup.add(pts);
    }
    scene.add(selfGroup);
  }

  function buildLattice(edges) {
    if (shellGroup) { scene.remove(shellGroup); for (const c of shellGroup.children) { c.geometry.dispose(); c.material.dispose(); } shellGroup = null; }
    if (!edges.length) return;
    shellGroup = new T.Group();
    shellGroup.add(tubeMesh(edges, pal.lattice, LATTICE_GLOW, LATTICE_R, CORE_SPHERE_R));
    // its faces: each as solid as its least-carried corner (see SHELL_FACE)
    const carried = (n) => (n.store === "trait" ? SHELL_TRAIT : clamp01(Math.log1p(n.recalls || 0) / Math.log1p(SHELL_SETTLED)));
    const tris = triangles(edges, (n) => n.i);
    if (tris.length) {
      const pos = new Float32Array(tris.length * 9), col = new Float32Array(tris.length * 9), c = new T.Color(pal.lattice);
      tris.forEach(([a, b, cn], k) => {
        const v = SHELL_FACE[0] + SHELL_FACE[1] * Math.min(carried(a), carried(b), carried(cn));
        [a, b, cn].forEach((n, j) => { pos.set(n.pos, k * 9 + j * 3); col.set([c.r * v, c.g * v, c.b * v], k * 9 + j * 3); });
      });
      const fg = new T.BufferGeometry();
      fg.setAttribute("position", new T.BufferAttribute(pos, 3));
      fg.setAttribute("aColor", new T.BufferAttribute(col, 3));
      const faces = new T.Mesh(fg, faceMaterial(T, SHELL_BACK));
      faces.frustumCulled = false;
      faces.renderOrder = 0;
      shellGroup.add(faces);
    }
    scene.add(shellGroup);
  }

  // The sphere around the core: one point per standing memory or trait (memories and traits taking turns), evenly
  // spread, each joined to its nearest few -- a geodesic look at any count, so it follows the sheet as it changes.
  function coreSphere(items) {
    const mem = items.filter((n) => n.store === "memory"), tr = items.filter((n) => n.store === "trait");
    const order = [];
    for (let i = 0; i < Math.max(mem.length, tr.length); i++) { if (mem[i]) order.push(mem[i]); if (tr[i]) order.push(tr[i]); }
    const N = order.length;
    if (N < 2) return [];   // a brand-new mind can hold a single memory: no lattice yet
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
  // other (and Herself) apart, so they spread round the sphere instead of piling up on its busiest side.
  function svcAnchors(groups) {
    const d = (a, b) => Math.hypot(a[0] - b[0], a[1] - b[1], a[2] - b[2]);
    const self = nodes.filter((n) => isSelf(n.group?.name));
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
      const early = services.get(m.name);   // calls that came in before the nodes did put it on the outer ring
      if (early) { scene.remove(early.sprite); early.label.remove(); }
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
  // (else from the web server, where everything starts). hold keeps it awake for a moment after, so work
  // arriving in a steady drip (streaming, tool rounds) reads as one continuous effort, not separate flashes.
  function lightProcess(key, hold = 2.5) {
    const pr = procByKey.get(key);
    if (!pr) return;
    pr.holdUntil = Math.max(pr.holdUntil || 0, clock + hold);
    const from = procLinkList.filter((l) => l.b === pr && l.a.heat > 0.25).sort((x, y) => y.a.heat - x.a.heat)[0]
      || procLinkList.find((l) => l.b === pr && l.a.key === (opts.serverProc || "app"));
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

  // A link's line into the line buffer: one straight piece, or l.segs pieces round the sphere.
  function writeLine(l, lp, pa, pb) {
    let o = l.o * 6;
    if (l.segs === 1) { lp.set(pa, o); lp.set(pb, o + 3); return; }
    for (let s = 0; s < l.segs; s++, o += 6) { arcPoint(pa, pb, s / l.segs, lp, o); arcPoint(pa, pb, (s + 1) / l.segs, lp, o + 3); }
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
      driftAt(n.pos[0], n.pos[1], n.pos[2], clock, n.onSphere || n.selfShell ? 0 : amp * reach, drift, 0);   // the shells keep their shape
      const k = n.i * 3;
      // the sphere of memories and traits turns slowly about the vertical (its lattice follows: lines use starNow)
      // and breathes: the whole sphere grows and shrinks a little with her core, more when it pulses
      const sc = n.onSphere ? shellScale : 1;
      const x = n.onSphere ? (n.pos[0] * cs - n.pos[2] * sn) * sc : n.pos[0];
      const z = n.onSphere ? (n.pos[0] * sn + n.pos[2] * cs) * sc : n.pos[2];
      starNow[k] = x + drift[0]; starNow[k + 1] = n.pos[1] * sc + drift[1]; starNow[k + 2] = z + drift[2];
    }
    starGeo.attributes.position.needsUpdate = true;
    const lp = lines.geometry.attributes.position.array;
    for (const l of linePairs) writeLine(l, lp, nowPos(l.a), l.b ? nowPos(l.b) : CORE);
    lines.geometry.attributes.position.needsUpdate = true;
    if (faceMesh) {
      const fp = faceMesh.geometry.attributes.position.array;
      faceList.forEach((f, k) => {
        [f.a, f.b, f.c].forEach((n, j) => { const s = n.i * 3, o = k * 9 + j * 3; fp[o] = starNow[s]; fp[o + 1] = starNow[s + 1]; fp[o + 2] = starNow[s + 2]; });
      });
      faceMesh.geometry.attributes.position.needsUpdate = true;
    }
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
    // An in-flight service call keeps its PROCESS awake between the out and the
    // return (pr.open), the same signal the service crystal's own s.open uses --
    // a long LLM or TTS call used to read as one flash at each end and silence
    // in between, which is exactly the "inconsistent activity" the map had.
    for (const key of (opts.procsFor || procsFor)(e)) {
      lightProcess(key);
      if (e.kind === "svc" && e.cat !== "probe") {
        const pr = procByKey.get(key);
        if (pr) pr.open = Math.max(0, (pr.open || 0) + (e.dir === "out" ? 1 : -1));
      }
    }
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
        if (s.crystal && s.callerProc) {   // one of her services: the call runs between it and the process using it
          // a health check isn't work: it doesn't spin the crystal, and one that fails only marks the service down
          if (e.dir === "out") {
            if (faint && s.down) break;
            if (!faint) { s.open++; s.openAt = clock; }
            launch(s.callerProc.pos, s.pos, outCol, { size: faint ? 0.035 : 0.07, lift: 0.1, via: s.via });
          } else {
            if (faint || !e.error) s.down = !!e.error;
            if (faint && e.error) break;
            if (!faint) s.open = Math.max(0, s.open - 1);
            s.glow = Math.max(s.glow, faint ? 0.3 : 1);
            launch(s.pos, s.callerProc.pos, e.error ? 0xff6b6b : inCol, { size: faint ? 0.035 : 0.07, lift: 0.1, via: s.via });
          }
          break;
        }
        if (e.dir === "out") {
          s.open++;
          if (faint) launch(CORE, s.pos, outCol, { size: 0.04, glow: 0.3 });   // a health check isn't worth a star
          else dispatch(s.pos, outCol, { size: 0.1 });
        } else {
          s.open = Math.max(0, s.open - 1);
          s.glow = Math.max(s.glow, faint ? 0.3 : 1);
          const big = e.bytes ? Math.min(0.07, Math.log10(1 + e.bytes) * 0.013) : 0;
          launch(s.pos, CORE, e.error ? 0xff6b6b : inCol, { size: (faint ? 0.04 : 0.09) + big, glow: faint ? 0.3 : 1 });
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
      case "stream": {            // her reply streaming in: sparks from the model answering, in to her thinking
        energy += 0.12;
        const pr = procByKey.get(opts.streamProc || "llm_scr");
        let src = null;
        for (const sv of services.values()) if (sv.crystal && sv.callerProc === pr && sv.open > 0) src = sv;
        const to = pr ? pr.pos : CORE;
        const n = Math.min(3, 1 + Math.floor((e.chars || 0) / 60));
        for (let k = 0; k < n; k++) {
          setTimeout(() => launch(src ? src.pos : CORE, to, STREAM_COLOR,
            { size: 0.055, dur: 0.6, lift: 0.02, glow: 1.15, via: src?.via }), k * 26);
        }
        if (src) src.glow = Math.max(src.glow, 0.85);
        if (pr) { pr.heat = Math.max(pr.heat, 0.85); pr.holdUntil = Math.max(pr.holdUntil || 0, clock + 3); }
        streamLive = { who: "model", chars: (streamLive && streamLive.who === "model" && clock - streamLive.at < 2.5 ? streamLive.chars : 0) + (e.chars || 0), at: clock };
        renderFeed();             // the feed's own streaming line: chars count up while the reply lands
        break;
      }
      case "activity": {          // she started something new in the room: the room-life process sends a wave out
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
        if (e.phase === "start") { s.open++; energy += 0.35; dispatch(s.pos, outCol, { size: 0.1 }); }
        else { s.open = Math.max(0, s.open - 1); s.glow = 1; launch(s.pos, CORE, e.ok === false ? 0xff6b6b : inCol, { size: 0.1 }); }
        break;
      }
      case "mcp": {
        const h = service("Hermes", "agent"), s = service(e.name, "tool");
        if (e.phase === "start") { s.open++; h.glow = 1; energy += 0.35; launch(h.pos, CORE, inCol, { size: 0.1 }); }
        else { s.open = Math.max(0, s.open - 1); s.glow = 1; dispatch(h.pos, outCol, { size: 0.1 }); }
        break;
      }
      case "agent": {
        const h = service("Hermes", "agent");
        if (e.type === "message.delta") {   // her agent's reply streaming back: a spark per batch, Hermes -> bridge
          energy += 0.03;
          h.glow = Math.max(h.glow, 0.7);
          const pr = procByKey.get("hermes_ws_bridge");
          if (pr) launch(h.pos, pr.pos, STREAM_COLOR, { size: 0.06, dur: 0.5, lift: 0.08, glow: 1.1 });
          streamLive = { who: "agent", chars: (streamLive && streamLive.who === "agent" && clock - streamLive.at < 2.5 ? streamLive.chars : 0) + (e.chars || 0), at: clock };
          renderFeed();
          break;
        }
        h.glow = Math.max(h.glow, 0.8); energy += 0.2;
        if (e.type === "prompt") dispatch(h.pos, outCol, { size: 0.1 });
        else if (e.type === "tool.start" || e.type === "message.complete") launch(h.pos, CORE, inCol, { size: 0.08 });
        break;
      }
      case "speak":
        // Voice arrives in blocks (one synth chunk each); the counter DECREMENTS
        // lazily so consecutive blocks read as one continuous voice instead of
        // stuttering on/off per block. Each block still ripples on its own.
        if (e.phase === "start") { speaking++; energy += 0.4; ripple(false, 0xff9fd2); lastRipple = clock; }
        else setTimeout(() => { speaking = Math.max(0, speaking - 1); }, 1200);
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

  // Her state, bottom right: what she's doing this moment (from the live events: talking, listening, thinking, her
  // agent at work) over what she's doing in the room, for how long, with whom, and what's on the TV.
  function renderState() {
    if (!full) return;
    const r = roomNow || {};
    const busyAgent = agentNow.state === "tool" || agentNow.state === "working";
    const [doing, colour] = !online ? ["Away", "#5d6b7d"]
      : speaking || talk > 0.5 ? ["Talking", "#ff9fd2"]
      : hearing ? ["Listening", "#7fe0ff"]
      : thinkingNow ? ["Thinking", "#bfeaff"]
      : busyAgent ? [say("Working with her agent"), "#8796ff"]
      : r.activity ? [cap(r.label || String(r.activity).replace(/_/g, " ")), "#6ec8ff"]
      : ["Idle", "#8d9aab"];
    const mins = r.started ? Math.max(0, Math.round((Date.now() / 1000 - r.started) / 60)) : null;
    const room = r.activity
      ? [doing.toLowerCase() === String(r.label || "").toLowerCase() ? "" : cap(r.label || r.activity),
         r.arrived === false ? say("on her way") : mins === null ? "" : mins < 1 ? "just started" : `for ${mins} min`,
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
    const rows = feed.slice(0, full ? 10 : 3).map((f) => `<div class="lb-ev ${f.cls}">${esc(f.text)}</div>`);
    // the live line while a reply streams in (hers or her agent's): one row that counts up, not a row per batch
    if (streamLive && clock - streamLive.at <= 2) {
      rows.unshift(`<div class="lb-ev stream">⇠ ${streamLive.who === "agent" ? "agent" : "reply"} streaming · ${streamLive.chars.toLocaleString()} chars…</div>`);
    }
    feedEl.innerHTML = rows.join("");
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
    if (data.lumi) {
      const d = data.lumi;
      const graph = d.graph || {};
      online = !!d.online;
      if (graph.mood && !graph.mood.error) mood = graph.mood;
      const ag = d.activity || {};
      const room = graph.activity && graph.activity.activity ? String(graph.activity.activity).replace(/_/g, " ") : "";
      moodEl.textContent = online ? (mood.line || "") : say("her server isn't answering");
      nowEl.textContent = [room && `in the room: ${room}`,
        ag.state === "tool" ? `agent: ${ag.tool}` : ag.state === "working" ? "agent working" : ""].filter(Boolean).join(" · ");
      roomNow = graph.activity && !graph.activity.error ? graph.activity : null;
      agentNow = ag;
      opts.onMeta?.(online ? (d.version || "online") : "offline");
      wrap.classList.toggle("offline", !online);
    }
    const nd = data.nodes;
    if (nd?.palette) setPalette(nd.palette, nd.palette_colors);
    // a map that names its character may be empty (she has no memories yet); otherwise empty means nothing arrived
    if (nd && nd.rev && nd.rev !== nodesRev && (nd.nodes?.length || nd.who)) { nodesRev = nd.rev; buildStars(nd); }
    const ev = data.events;
    if (ev && ev.online) {
      if (ev.last < seenLast) seenEventId = 0;     // her server restarted: ids began again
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
    canvas.addEventListener("click", () => { if (!live()) open(); });
    canvas.addEventListener("contextmenu", (e) => live() && e.preventDefault());
    canvas.addEventListener("pointerdown", (e) => {
      if (!live()) return;
      try { canvas.setPointerCapture(e.pointerId); } catch { /* a pointer the browser no longer tracks */ }
      pointers.set(e.pointerId, [e.clientX, e.clientY]);
      drag = { x: e.clientX, y: e.clientY, pan: e.button === 2 || e.shiftKey, moved: 0, at: performance.now() };
      orbit.lastInput = clock;
    });
    canvas.addEventListener("pointermove", (e) => {
      if (!live()) return;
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
      if (!live()) return;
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
    showCard(n, e, pin, recheck);
  }

  function showCard(n, e, pin, recheck = false) {
    tipPinned = !!pin;
    if (!recheck) tipAt = clock;                             // only real input keeps a card up
    if (n === tipStar && !tipEl.hidden && !pin) return;     // same star still under the pointer: leave the card be
    tipStar = n;
    const when = n.t ? new Date(n.t * 1000).toLocaleDateString(undefined, { day: "numeric", month: "short", year: "numeric" }) : "";
    const kind = { kb: "knowledge", memory: "standing memory", journal: "journal day", thought: "thought", idea: "idea",
      conversation: "conversation", moment: "part of a conversation", person: say("someone she knows"), song: say("a song she sings"),
      video: "watched together", sitting: "one sitting of a video", game: "game night", topic: "talked about with Aria & Ciel",
      trait: `personality · ${n.section || "trait"}` }[n.store] || n.store;
    const bits = [kind, n.count > 1 ? `${n.count} notes` : "", when, n.group ? `near “${[n.group, ...(n.alsoGroups || [])].map((g) => g.name).join("” and “")}”` : ""].filter(Boolean);
    tipEl.innerHTML = `<b>${esc(n.label || n.id)}</b>${n.detail && n.detail !== n.label ? `<p>${esc(n.detail)}</p>` : ""}<span>${esc(bits.join(" · "))}</span>`;
    // a star you can act on: the host jumps to its row (Lumilite's Her-mind view)
    if (opts.onOpenEntry && (opts.openEntryStores || ["memory", "kb", "thought"]).includes(n.store)) {
      const edit = document.createElement("button");
      edit.className = "lb-edit";
      edit.textContent = "open in memories";
      edit.addEventListener("click", (ev) => { ev.stopPropagation(); hideTip(); opts.onOpenEntry(n); });
      tipEl.appendChild(edit);
    }
    // only on a card that was clicked, so passing over a star never offers it
    if (pin && opts.onRemoveEntry && opts.canRemoveEntry?.(n)) {
      const del = document.createElement("button");
      del.className = "lb-edit lb-del";
      del.textContent = "delete";
      del.addEventListener("click", (ev) => { ev.stopPropagation(); hideTip(); opts.onRemoveEntry(n); });
      tipEl.appendChild(del);
    }
    tipEl.hidden = false;
    const r = renderer.domElement.getBoundingClientRect();
    const tw = tipEl.offsetWidth || 300, th = tipEl.offsetHeight || 110;
    const x = e.x - r.left, y = e.y - r.top;
    tipEl.style.left = `${x + 14 + tw > r.width ? Math.max(8, x - tw - 14) : x + 14}px`;
    tipEl.style.top = `${y + 10 + th > r.height ? Math.max(8, y - th - 10) : y + 10}px`;
  }

  let home = null;
  // The optional VRM body, standing at the map's edge (the host supplies the loaders: a second three.js would break
  // the VRM instanceof checks, so they must share this module's).
  const AVATAR_POS = [3.1, 0, 2.6];
  async function loadAvatar(url) {
    for (let i = 0; i < 100 && !sceneReady && !failed; i++) await new Promise((r) => setTimeout(r, 50));
    if (!sceneReady || destroyed || !opts.avatarModules) {
      window.dispatchEvent(new CustomEvent("lumi-avatar", { detail: "error: the scene never started" }));
      return null;
    }
    try {
      const { GLTFLoader, VRMLoaderPlugin, VRMUtils } = await opts.avatarModules();
      const [{ createFace }, { createEyeAim }] = await Promise.all([import("./face.js"), import("./eye_aim.js")]);
      const loader = new GLTFLoader();
      loader.register((parser) => new VRMLoaderPlugin(parser));
      const gltf = await loader.loadAsync(url);
      const loaded = gltf.userData.vrm;
      if (!loaded) throw new Error("not a VRM file");
      try { VRMUtils.removeUnnecessaryVertices(loaded.scene); } catch { /* optional */ }
      loaded.scene.traverse((o) => { o.frustumCulled = false; });
      try { VRMUtils.rotateVRM0(loaded); } catch { /* VRM1 faces this way already */ }
      loaded.scene.position.set(...AVATAR_POS);
      loaded.scene.rotation.y = 0.35;
      loaded.scene.scale.setScalar(1);
      scene.add(loaded.scene);
      removeAvatar();
      vrm = loaded;
      try { face = createFace({ vrm }); } catch (e) { face = null; console.warn("face:", e); }
      try { eyeAim = createEyeAim(); } catch (e) { eyeAim = null; }
      window.dispatchEvent(new CustomEvent("lumi-avatar", { detail: "loaded" }));
      return loaded;
    } catch (err) {
      window.dispatchEvent(new CustomEvent("lumi-avatar", { detail: "error: " + err.message }));
      return null;
    }
  }

  function removeAvatar() {
    if (!vrm) return;
    face = null; eyeAim = null; eyePitch = 0;
    gaze.point = null;
    scene.remove(vrm.scene);
    vrm.scene.traverse((o) => {
      if (o.geometry) o.geometry.dispose();
      if (o.material) (Array.isArray(o.material) ? o.material : [o.material]).forEach((m) => m.dispose());
    });
    vrm = null;
  }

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
    const h = full ? (wrap.clientHeight || window.innerHeight)
      : fillMode ? (wrap.clientHeight || 300)          // the host's pane decides the size
      : Math.max(280, Math.min(w * 0.62, 400));
    if (!full && !fillMode) wrap.style.height = `${h}px`;
    else if (full) wrap.style.height = "";
    renderer.setPixelRatio(Math.min(window.devicePixelRatio || 1, full ? 2 : 1.5));
    renderer.setSize(w, h, true);
    camera.aspect = w / h;
    camera.updateProjectionMatrix();
    if (opts.centerInset) {
      // a panel covers the right edge: keep her centred in the visible part of the map, not in the whole window
      camera.setViewOffset(w, h, opts.centerInset / 2, 0, w, h);
      camera.updateProjectionMatrix();
    } else if (camera.view && camera.view.enabled) {
      camera.clearViewOffset();
    }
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

  function frame(ms) {
    requestAnimationFrame(frame);
    if (destroyed) return;
    if (opts.maxFps && lastMs && ms - lastMs < 1000 / opts.maxFps - 1) return;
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
    const rate = 0.14 + 0.1 * mood.arousal + 0.65 * act;         // breaths per second
    phase = (phase + dt * rate) % 1;
    const breath = 0.5 - 0.5 * Math.cos(phase * Math.PI * 2);    // 0..1, smooth at both ends
    const amp = 0.04 + 0.12 * act;
    flare *= Math.exp(-dt / 0.9);
    // the core sphere: breathes with that rhythm; a pulse swells it once (rises, then settles) and lights its lattice
    shellPulse *= Math.exp(-dt / 0.6);
    shellLit += (shellPulse - shellLit) * (1 - Math.exp(-dt / 0.25));
    // her voice, like her lip sync: the sphere and the core swell and brighten with each syllable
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
      const lit = (1 + 1.6 * shellLit) * (1 - talk) + (1 + 2.4 * voice) * talk;
      shellGroup.children[0].material.uniforms.uOpacity.value = (online ? LATTICE_GLOW : LATTICE_GLOW * 0.4) * lit;
      if (shellGroup.children[1]) shellGroup.children[1].material.uniforms.uOpacity.value = (online ? 1 : 0.4) * lit;
    }
    if (selfGroup && heat) {   // her self-knowledge's shell lights while she recalls any of it
      const h = Math.min(1, Math.max(0, ...selfMembers.map((n) => heat[n.i])));
      const lit = (online ? 1 : 0.4) * (1 + SELF_LIT * h);
      for (const c of selfGroup.children) if (c.material.uniforms.uOpacity) c.material.uniforms.uOpacity.value = (c.isInstancedMesh ? SELF_LATTICE[0] : 1) * lit;
    }

    // core: a small bright point, a mood-coloured glow around it, and a faint haze
    if (opts.coreFromPalette) moodCol.set(pal.self);   // no mood to show
    else moodCol.setHSL(0.6 - 0.52 * clamp01((mood.valence + 1) / 2), 0.8, 0.62);
    const pinCol = moodCol.clone().lerp(new T.Color(0xffffff), 0.7);
    const lit = online ? 0.55 + 0.45 * mood.energy : 0.2;
    corePin.scale.setScalar(0.22 * (1 + 0.5 * amp * breath) * (1 + 0.3 * voice));
    corePin.material.color.copy(pinCol);
    corePin.material.opacity = lit;
    coreGlow.scale.setScalar(0.85 * (1 + amp * breath) * (1 + 0.2 * flare) * (1 + 0.45 * voice));
    coreGlow.material.color.copy(moodCol);
    coreGlow.material.opacity = lit * (0.35 + 0.25 * act + 0.2 * flare + 0.35 * voice);
    coreHaze.scale.setScalar(2.1 * (1 + 0.5 * amp * breath));
    coreHaze.material.color.copy(moodCol);
    coreHaze.material.opacity = lit * (0.05 + 0.08 * act);
    // the glow that fills the sphere: breathes and swells with it, a little brighter while she's busy or it pulses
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

    // the idle cloud breathes in its shader, deeper and brighter while she thinks (a model call is open)
    // or talks; it eases in quickly and settles slowly. Taken stars come back: a new one fades in elsewhere.
    let thinking = busyNow;   // the host says a turn is running (setBusy)
    for (const sv of services.values()) if (sv.cat === "llm" && sv.open > 0) { thinking = true; break; }
    thinkingNow = thinking;
    const agentBusy = agentNow.state === "tool" || agentNow.state === "working";
    const stirTarget = Math.max(speaking ? 1 : 0, thinking ? 0.8 : 0, agentBusy ? 0.5 : 0, Math.min(1, flare), act * 0.5);
    stir += (stirTarget - stir) * (1 - Math.exp(-dt / (stirTarget > stir ? 0.6 : 2.5)));
    // its clock runs faster while she talks -- accumulated, so a change of speed never makes the pattern jump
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
      // what she's doing in the room keeps its processes gently awake for as long as it lasts (room life, and the
      // TV's player while it's on), so an ongoing activity shows between its occasional calls
      const busy = roomNow && roomNow.activity && online ? (roomNow.activity === "tv" && roomNow.tv ? ["activities", "youtube_video"] : ["activities"]) : [];
      for (const pr of procs) {
        pr.heat *= k;
        // what keeps a process awake between events: work actually in flight (a call between its out and its
        // return), the room activity, her voice going out or coming in, her agent mid-task -- and simply more
        // work arriving (lightProcess arms its own hold). Held work ramps up over SUSTAIN_RAMP_S: the floor
        // climbs, the spin keeps accelerating, and the crystal begins to pulse in and out -- "still happening".
        let holdS = 0;
        if ((pr.open || 0) > 0) holdS = 0.6;
        if (busy.includes(pr.key)) holdS = Math.max(holdS, 2.5);
        if (speaking > 0 && pr.key === "tts_dispatch") holdS = Math.max(holdS, 1.5);
        if (hearing > 0 && pr.key === "stt_dispatch") holdS = Math.max(holdS, 1.5);
        if (agentBusy && pr.key === "hermes_ws_bridge") holdS = Math.max(holdS, 7);
        if (holdS) pr.holdUntil = Math.max(pr.holdUntil || 0, clock + holdS);
        const held = clock < (pr.holdUntil || 0);
        pr.sustain = held ? Math.min(1, (pr.sustain || 0) + dt / SUSTAIN_RAMP_S)
                          : Math.max(0, (pr.sustain || 0) - dt / SUSTAIN_FALL_S);
        if (pr.sustain > 0) {
          const floor = (0.3 + 0.7 * pr.sustain) * (0.78 + 0.22 * Math.sin(clock * (1.6 + 1.2 * pr.sustain) + pr.i));
          pr.heat = Math.max(pr.heat, floor);
        }
        // processing reads as processing: a busy crystal spins much faster, and held work keeps speeding up
        pr.mesh.rotation.y += dt * (0.35 + 3.4 * pr.heat + 5 * pr.sustain * pr.sustain);
        pr.mesh.rotation.x += dt * (0.12 + 0.5 * pr.heat + 1.4 * pr.sustain * pr.sustain);
        pr.back = 1 - SHELL_BACK * clamp01(-(pr.pos[0] * camDir.x + pr.pos[1] * camDir.y + pr.pos[2] * camDir.z) / PROC_R);
        pr.mesh.material.opacity = (0.4 + 0.6 * pr.heat) * pr.back;
        const pulse = (0.5 - 0.5 * Math.cos(clock * (2.4 + 2.2 * pr.sustain) + pr.i * 2.1)) * pr.sustain;
        pr.mesh.scale.setScalar(pr.size * (1 + 0.5 * pr.heat + 0.14 * pr.heat * Math.sin(clock * 5.5 + pr.i * 2.1) + 0.22 * pulse));
        pr.glow.material.opacity = (0.55 * pr.heat + 0.3 * pulse) * pr.back * (0.85 + 0.15 * Math.sin(clock * 4.5 + pr.i));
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
      // focus: which constellation is under the pointer / being recalled / close to the camera (heat is last frame's)
      const hovered = (!tipEl.hidden && tipStar && tipStar.store !== undefined && tipStar.group) || null;
      focusMix = 0;
      const ease = Math.min(1, dt * FOCUS_EASE);
      foundMix += ((found ? 1 : 0) - foundMix) * ease;
      for (const g of groups) {
        g.hov += ((g === hovered ? 1 : 0) - g.hov) * ease;
        g.focus += (Math.max(g.hov, Math.min(1, g.heat * 1.4), 0.6 * g.near) - g.focus) * ease;
        focusMix = Math.max(focusMix, g.hov);
      }
      for (const [n, sp] of personGlows) {     // each person's glow follows its star and lights with it
        sp.position.set(...nowPos(n));
        sp.material.opacity = unfound(n) * (online ? 1 : 0.4) * (PERSON_GLOW[0] + PERSON_GLOW[1] * Math.min(1, heat[n.i]));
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
        if (n.group && !n.onSphere && focusMix > 0.01) {   // out of focus dims, the focused one swells a little
          const gh = n.alsoGroups.reduce((m, g) => Math.max(m, g.hov), n.group.hov);   // lit while any of its constellations is
          glow[n.i] *= 1 - (1 - FOCUS_STAR_DIM) * focusMix * (1 - gh) + 0.3 * gh;
        }
        size[n.i] = n.baseSize * (1 + (n.onSphere ? 0.35 : 1.2) * h);
        if (foundMix > 0.004) {
          glow[n.i] = glow[n.i] * unfound(n) + (isFound(n) ? 0.35 * foundMix : 0);
          if (isFound(n)) size[n.i] *= 1 + 0.35 * foundMix;
        }
        if (n.group && h > n.group.heat) n.group.heat = h;
      }
      starGeo.attributes.aGlow.needsUpdate = true;
      starGeo.attributes.aSize.needsUpdate = true;
      if (faceMesh) {   // a closed idea lights while any of its three memories is recalled
        const fc = faceMesh.geometry.attributes.aColor.array, dim = online ? 1 : 0.4;
        faceList.forEach((f, k) => {
          const gf = f.g ? f.g.focus : 0, gh = f.g ? f.g.hov : 0;
          const v = Math.min(unfound(f.a), unfound(f.b), unfound(f.c)) * dim * (f.rest * (FOCUS_REST[3] + (1 - FOCUS_REST[3]) * gf) * (1 - (1 - FOCUS_DIM) * focusMix * (1 - gh))
            + FACE_GLOW[2] * Math.min(1, Math.max(heat[f.a.i], heat[f.b.i], heat[f.c.i])));
          for (let j = 0; j < 3; j++) { const o = k * 9 + j * 3; fc[o] = f.color.r * v; fc[o + 1] = f.color.g * v; fc[o + 2] = f.color.b * v; }
        });
        faceMesh.geometry.attributes.aColor.needsUpdate = true;
      }
      for (const [g, sp, ms] of regionGlows) {   // each constellation's glow follows its drifting stars and lights with them
        let x = 0, y = 0, z = 0;
        for (const n of ms) { const k3 = n.i * 3; x += starNow[k3]; y += starNow[k3 + 1]; z += starNow[k3 + 2]; }
        sp.position.set(x / ms.length, y / ms.length, z / ms.length);
        g.near = clamp01(1.4 - sp.position.distanceTo(camera.position) / (orbit.radius * 0.6));   // zoomed in close: it shows more
        sp.material.opacity = (1 - 0.85 * foundMix) * (online ? 1 : 0.4) * g.outward * (REGION_GLOW[0] + REGION_GLOW[1] * g.matters + REGION_GLOW[2] * Math.min(1, g.heat));
      }

      const lc = lines.geometry.attributes.color.array;
      for (const l of linePairs) {
        const soft = (n) => (n.onSphere ? 0.3 : 1);    // a recalled sphere star doesn't flood its links white
        const ha = heat[l.a.i] * soft(l.a), hb = l.b ? heat[l.b.i] * soft(l.b) : 0.4 * act;
        const c = l.a.color;
        const imp = l.b ? (presence(l.a) + presence(l.b)) / 2 : presence(l.a);   // links of what matters to her draw brighter
        const fa = l.ga ? l.ga.focus : 0, fb = l.gb ? l.gb.focus : 0;
        const hov = l.ga ? Math.max(l.ga.hov, l.tier === 2 && l.gb ? l.gb.hov : 0) : 0;
        const f = l.tier === 2 ? Math.max(fa, fb) : fa;
        const rest = FOCUS_REST[Math.min(2, l.tier || 0)];
        const scale = l.b ? (rest + (1 - rest) * f) * (1 - (1 - FOCUS_DIM) * focusMix * (1 - hov)) : 1 - 0.5 * focusMix;
        const seen = foundMix > 0.004 ? Math.min(unfound(l.a), l.b ? unfound(l.b) : 1) : 1;
        const va = seen * (l.base * scale * (0.25 + 0.9 * imp) + 0.9 * ha), vb = seen * (l.base * scale * (0.25 + 0.9 * imp) + 0.9 * hb);
        for (let p = 0; p <= 2 * l.segs - 1; p++) {   // each piece's two ends, lit from a's end to b's
          const t = (Math.floor(p / 2) + (p % 2)) / l.segs, v = va + (vb - va) * t, o = l.o * 6 + p * 3;
          lc[o] = c.r * v; lc[o + 1] = c.g * v; lc[o + 2] = c.b * v;
        }
      }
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
        if (sv.open && clock - sv.openAt > SVC_OPEN_MAX_S) sv.open = 0;   // its return never reached this view
        // her agent mid-task keeps its service lit between events, breathing softly while it waits on the PC
        if (sv.name === "Hermes" && agentBusy) sv.glow = Math.max(sv.glow, 0.3 + 0.12 * Math.sin(clock * 1.7));
        sv.mesh.rotation.y += dt * (0.3 + 2.8 * sv.glow);
        sv.mesh.rotation.x += dt * (0.1 + 0.4 * sv.glow);
        sv.mesh.material.opacity = (sv.down ? 0.16 : 0.45) + 0.55 * sv.glow;
        sv.mesh.scale.setScalar(sv.scale * (1 + 0.6 * sv.glow + 0.12 * sv.glow * Math.sin(clock * 5 + sv.pos[0] * 7)));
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
    for (const m of [...(shellGroup?.children || []), ...(selfGroup?.children || []), ...(faceMesh ? [faceMesh] : [])]) {
      m.material.uniforms.uFade.value.set(scene.fog.near, scene.fog.far);
      m.material.uniforms.uCam?.value.copy(camDir);
    }
    poolMat.uniforms.uFade.value.set(scene.fog.near, scene.fog.far);

    renderer.render(scene, camera);

    if (vrm) {   // the avatar's idle sway
      const hips = vrm.humanoid?.getNormalizedBoneNode("hips");
      const head = vrm.humanoid?.getNormalizedBoneNode("head");
      if (hips) hips.position.y = Math.sin(clock * 1.1) * 0.008;
      if (head) head.rotation.y = Math.sin(clock * 0.5) * 0.12;
      // the face (expressions, eye life) and the eyes' aim, as the last thing before the update
      if (face) {
        face.update(dt, { mouth: Math.min(1, voice * 1.4), speaking: talk > 0.5, gazeMode: face.gazeMode });
        if (eyeAim) {
          aimEyes(vrm, eyeAim, { ...gaze, point: camera.position }, face.eyes, dt);
          eyePitch = eyeAim.pitch;
        }
      }
      vrm.update(dt);
    }

    // the info card: follow the star under a still mouse as the map turns; let any card go after a quiet while
    if (!tipEl.hidden && clock - tipAt > TIP_IDLE_S) hideTip();
    else if (lastPointer && !tipPinned && live() && clock - lastPointer.at <= TIP_IDLE_S
             && Math.floor(clock * 8) !== Math.floor((clock - dt) * 8)) {
      showTipAt(lastPointer, false, true);
    }

    if (Math.floor(clock * 4) !== Math.floor((clock - dt) * 4)) {
      renderState();
      // the streaming line leaves the feed once its stream has been quiet for a moment
      if (streamLive && clock - streamLive.at > 2) { streamLive = null; renderFeed(); }
    }
    placed.length = 0;
    if (!showText) return;
    for (const pr of procs) if (pr.heat > 0.3) project(pr.pos, pr.label, true);
    for (const g of svcGroupLabels) project(g.pos, g.el, true);
    for (const sv of services.values()) if (sv.glow > 0.4) project(sv.pos, sv.label, true);   // busy right now first
    for (const l of groupLabels) l.heat = Math.max(...l.groups.map((g) => g.heat));
    for (const l of [...groupLabels].sort((a, b) => b.heat - a.heat || b.count - a.count)) {
      project(l.pos, l.el, full || l.count >= 4 || l.heat > 0.2);
      if (focusMix > 0.01 && l.el.style.opacity === "1") l.el.style.opacity = String(0.2 + 0.8 * Math.max(...l.groups.map((g) => g.hov)));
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
    // a host's own events (each {at, ...}), turned into the map's by opts.translateEvent and replayed with their spacing
    feedEvents(events) {
      const mapped = (events || []).map((ev) => {
        const m = opts.translateEvent ? opts.translateEvent(ev) : ev;
        return m ? { at: ev.at, ...m } : null;
      }).filter(Boolean);
      if (mapped.length) queue(mapped);
    },
    // the host says when a turn is running: the idle cloud stirs and her model process lights
    setBusy(b) {
      const was = busyNow;
      busyNow = !!b;
      if (busyNow && !was) { lightProcess(opts.streamProc || "llm_scr"); energy += 0.25; }
    },
    loadAvatar,
    removeAvatar,
    setCenterInset(px) {
      opts.centerInset = Math.max(0, px | 0);
      resize();
    },
    // stop drawing and free the GPU resources (a host that rebuilds the map, e.g. for a new palette)
    destroy() {
      destroyed = true;
      io.disconnect();
      removeAvatar();
      try { renderer?.dispose(); renderer?.forceContextLoss(); } catch { /* already gone */ }
      host.innerHTML = "";
    },
    open,
    close,
    resize: () => resize(),
    // The characters whose minds can be shown, as chips (a single one needs no choosing).
    // for a host's search panel (mind_search.js): the stars, which ones to keep lit (a Set of ids, null = all), and one to fly to
    memories: () => nodes,
    highlight(ids) { found = ids; },
    goTo,
    setCharacters(list, current) {
      const many = list.length > 1;
      whoEl.hidden = !many;
      wrap.classList.toggle("has-who", many);
      whoEl.innerHTML = list.map((c) => `<button data-who="${esc(c.id)}" style="--c:${esc(c.color)}" aria-pressed="${c.id === current}"
        title="${esc(c.name)}'s mind"><i></i>${esc(c.name)}</button>`).join("");
    },
    // Another character's mind is about to be fed in: what's on screen and in the queue belongs to the last one.
    reset() {
      nodesRev = null;
      seenEventId = seenLast = 0;
      scheduled.length = feed.length = 0;
      streamLive = null;
      for (const k of Object.keys(pending)) delete pending[k];
      hideTip();
      renderFeed();
    },
    // the host says whether the screen is split (its button shows it)
    setSplit: (on) => zoomEl.querySelector('[data-zoom="split"]')?.classList.toggle("on", !!on),
  };
}
