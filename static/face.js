// Facial expression controller: one per character (the main avatar and each companion).
//
// The LLM still picks one of six moods per reply (avatar_state.EXPRESSIONS). Instead of turning that into one
// full-strength VRM preset (happy = Fcl_ALL_Joy, which is an open-mouthed, eyes-shut grin even at half weight),
// each mood is a handful of softer variants built from VRoid's separate eye / brow / mouth morphs (Fcl_EYE_*,
// Fcl_BRW_*, Fcl_MTH_*), and a new reply picks one of them. On top of that mood:
//   - accents: a line of speech that asks something, laughs, hesitates, sympathises or exclaims colours her face
//     for that line (sentence());
//   - emphasis: a stressed syllable after a pause lifts the brows a little (or narrows the eyes in a smile);
//   - micro-expressions: while she's quiet and calm, a small smile, a lip press or a brow lift now and then;
//   - drift: the mood's strength breathes a few percent, so a held face is never frozen;
//   - phrases: each phrase of her speech may open with a brow lift and settle afterwards (a lip press, a smile);
//   - eyes: eye_life.js runs here (saccades, look-aways while talking or thinking, flicks between a listener's
//     eyes), the caller adds face.eyes to wherever she looks; her lids follow the eyes down, big gaze jumps
//     often take a blink, and the blink rate follows mood and talking.
// Every channel is driven by a critically damped spring, so changes ease in and out instead of snapping.
//
// Lip sync stays amplitude-driven (the caller's mouth level is still the mouth's openness), but two rough vowel
// features of the voice (vowelFeatures) move part of that openness from "aa" into the I/E or O/U shapes: front
// vowels lean wide, round ones lean O with a little pucker. It reads as a more natural mouth, not a
// phoneme-perfect one.
//
// Models without VRoid's part morphs fall back to the old preset expressions at a reduced weight.

import { VRMExpression, VRMExpressionMorphTargetBind } from '@pixiv/three-vrm';
import { createEyeLife } from './eye_life.js';

const MOODS = ['neutral', 'happy', 'sad', 'angry', 'surprised', 'relaxed'];

// Weights are for VRoid's Fcl_ morphs, minus the prefix. Brows sit mostly under her fringe, so they can be
// generous; the eyes and mouth carry the expression and stay moderate.
const VARIANTS = {
  neutral: [
    { MTH_Neutral: 0.6 },
    { MTH_Neutral: 0.45, BRW_Surprised: 0.2, EYE_Spread: 0.08 },   // attentive
    { MTH_Neutral: 0.7, EYE_Fun: 0.12, BRW_Fun: 0.3 },              // soft
  ],
  happy: [
    { MTH_Fun: 0.7, EYE_Fun: 0.42, BRW_Fun: 0.5 },                  // warm smile
    { MTH_Fun: 0.5, MTH_Joy: 0.18, EYE_Joy: 0.3, BRW_Joy: 0.5 },    // bright
    { MTH_Fun: 0.55, EYE_Fun: 0.55, BRW_Joy: 0.4 },                 // beaming eyes
  ],
  relaxed: [
    { MTH_Fun: 0.45, EYE_Fun: 0.45, BRW_Fun: 0.4 },                 // content
    { MTH_Neutral: 0.7, EYE_Close: 0.25, BRW_Fun: 0.3 },            // dreamy, lidded
  ],
  sad: [
    { EYE_Sorrow: 0.4, BRW_Sorrow: 0.6, MTH_Angry: 0.2, MTH_Small: 0.2 },   // wistful
    { EYE_Sorrow: 0.65, BRW_Sorrow: 0.85, MTH_Angry: 0.4 },                  // upset
    { EYE_Sorrow: 0.3, BRW_Sorrow: 0.7, MTH_Neutral: 0.3, EYE_Close: 0.15 }, // downcast
  ],
  angry: [
    { EYE_Angry: 0.35, BRW_Angry: 0.6, MTH_Angry: 0.4 },                    // annoyed
    { EYE_Angry: 0.55, BRW_Angry: 0.85, MTH_Angry: 0.6, MTH_Small: 0.2 },   // cross
    { EYE_Angry: 0.25, BRW_Angry: 0.5, MTH_Small: 0.5, MTH_Angry: 0.3 },    // pout
  ],
  surprised: [
    { EYE_Spread: 0.25, BRW_Surprised: 0.6, MTH_Small: 0.3 },               // curious
    { EYE_Surprised: 0.5, BRW_Surprised: 0.9, MTH_Sorrow: 0.35 },            // surprised
    { EYE_Surprised: 0.3, BRW_Surprised: 0.7, MTH_Fun: 0.3 },                // pleasantly surprised
  ],
};

// Presets for a model without the part morphs (the old behaviour, a little softer).
const PRESET_FALLBACK = {
  neutral: { neutral: 1 }, happy: { happy: 0.4 }, relaxed: { relaxed: 0.7 },
  sad: { sad: 0.7 }, angry: { angry: 0.7 }, surprised: { surprised: 0.7 },
};

// A line of speech colours her face while it plays.
const ACCENTS = {
  question: { BRW_Surprised: 0.35, EYE_Spread: 0.1 },
  laugh: { EYE_Joy: 0.45, MTH_Fun: 0.35, BRW_Joy: 0.4 },
  ponder: { EYE_Fun: 0.15, MTH_Small: 0.3, BRW_Angry: 0.12 },
  concern: { BRW_Sorrow: 0.45, EYE_Sorrow: 0.2 },
  wow: { EYE_Surprised: 0.3, BRW_Surprised: 0.6 },
};

// Small one-offs while she's quiet, per mood: [recipe, seconds held, relative chance]. One side of a smile or a
// squint (the _L/_R eye morphs) keeps them from looking stamped on.
const SMILE = [{ MTH_Fun: 0.3, EYE_Fun: 0.15 }, 2.5, 3];
const HALF_SMILE = [{ MTH_Fun: 0.22, EYE_Joy_L: 0.16 }, 1.8, 1.5];
const LIP_PRESS = [{ MTH_Small: 0.35 }, 1.2, 2];
const BROW_LIFT = [{ BRW_Surprised: 0.3 }, 0.6, 1];
const SOFT_EYES = [{ EYE_Fun: 0.2 }, 2, 1];
const PURSE = [{ MTH_U: 0.12, MTH_Small: 0.25 }, 1.1, 1];
const FOCUS = [{ BRW_Angry: 0.16, EYE_Fun: 0.1 }, 1.6, 1];       // a thought: brows draw in, eyes narrow
const SIGH = [{ EYE_Close: 0.22, BRW_Sorrow: 0.12 }, 1.4, 0.7];
const IDLE_MICRO = {
  neutral: [SMILE, HALF_SMILE, LIP_PRESS, BROW_LIFT, SOFT_EYES, PURSE, FOCUS, SIGH],
  relaxed: [SMILE, HALF_SMILE, SOFT_EYES, SIGH, PURSE],
  happy: [[{ MTH_Fun: 0.25, EYE_Joy: 0.2 }, 1.8, 2], HALF_SMILE, [{ EYE_Joy_R: 0.18, BRW_Joy: 0.2 }, 1.2, 1], BROW_LIFT],
  sad: [LIP_PRESS, [{ BRW_Sorrow: 0.25, EYE_Sorrow: 0.12 }, 2, 2], SIGH, [{ MTH_Fun: 0.15, BRW_Sorrow: 0.1 }, 1.5, 0.6]],
  angry: [LIP_PRESS, [{ BRW_Angry: 0.2, EYE_Angry: 0.1 }, 1.4, 2], [{ MTH_Small: 0.3, MTH_Angry: 0.15 }, 1.2, 1]],
  surprised: [BROW_LIFT, [{ EYE_Spread: 0.12, BRW_Surprised: 0.2 }, 0.9, 1], PURSE],
};
// While someone else talks to her: small signs she's following.
const LISTEN_MICRO = [
  [{ MTH_Fun: 0.25, EYE_Fun: 0.18 }, 1.6, 3],   // a soft smile
  [{ BRW_Surprised: 0.28, EYE_Spread: 0.05 }, 0.7, 2],   // oh?
  [{ BRW_Sorrow: 0.18 }, 1.2, 1],               // sympathy
  [{ EYE_Fun: 0.22 }, 1.4, 1],                  // eyes soften
  [{ MTH_Small: 0.25 }, 0.9, 1],                // lip press
];

// Around a phrase of her own speech: its start lifts the brows and opens the eyes a little (the "here's the
// thing" onset), and after it ends her face settles per mood instead of just dropping back.
const PHRASE_ONSET = { BRW_Surprised: 0.24, EYE_Spread: 0.05 };
const PHRASE_SETTLE = {
  neutral: [{ MTH_Small: 0.22 }, { MTH_Fun: 0.2, EYE_Fun: 0.1 }],
  happy: [{ MTH_Fun: 0.35, EYE_Joy: 0.18 }, { MTH_Fun: 0.3, EYE_Fun: 0.2 }],
  relaxed: [{ MTH_Fun: 0.25, EYE_Fun: 0.15 }],
  sad: [{ MTH_Small: 0.22, BRW_Sorrow: 0.18 }],
  angry: [{ MTH_Small: 0.3, BRW_Angry: 0.15 }],
  surprised: [{ BRW_Surprised: 0.2, MTH_Small: 0.15 }],
};
// Cheeks while she talks in a mood: a real smile reaches the eyes (more on the louder words).
const TALK_CHEEKS = { happy: { EYE_Joy: 0.14, BRW_Joy: 0.1 }, relaxed: { EYE_Fun: 0.1 } };

// What a stressed syllable does, per mood.
const EMPHASIS = {
  neutral: [{ BRW_Surprised: 0.3, EYE_Spread: 0.06 }, { BRW_Surprised: 0.2, EYE_Fun: 0.1 }, { BRW_Angry: 0.14, EYE_Fun: 0.08 }],
  happy: [{ EYE_Fun: 0.18, BRW_Joy: 0.3 }, { EYE_Joy_L: 0.2, BRW_Joy: 0.25 }, { BRW_Surprised: 0.25, EYE_Joy: 0.12 }],
  relaxed: [{ EYE_Fun: 0.15, BRW_Fun: 0.25 }],
  sad: [{ BRW_Sorrow: 0.25 }, { BRW_Sorrow: 0.2, EYE_Sorrow: 0.1 }],
  angry: [{ BRW_Angry: 0.25, EYE_Angry: 0.1 }, { BRW_Angry: 0.2, EYE_Joy_R: 0.12 }],
  surprised: [{ BRW_Surprised: 0.3, EYE_Spread: 0.08 }],
};

// Mouth shapes that fade while she talks (her lips are busy): a closed smile keeps about half of itself, an open
// one (which would otherwise stack with the lip-sync opening into a huge mouth) nearly all goes.
const MOUTH_TALK_FADE = {
  MTH_Neutral: 0.5, MTH_Fun: 0.5, MTH_Angry: 0.5, MTH_Small: 0.7, MTH_Large: 0.6,
  MTH_Joy: 0.9, MTH_Sorrow: 0.9, MTH_Surprised: 0.9,
};

// Mouth while she's quiet: now and then her lips rest a little apart (riding her breath) instead of shut.
const REST_LIPS = { every: [5, 14], partChance: 0.45, open: [0.03, 0.07] };
// Upper lids follow the eyes: looking down lowers them (EYE_Close per bone degree down), up opens them.
const LID_FOLLOW = { downPerDeg: 0.055, downMax: 0.22, upPerDeg: 0.03, upMax: 0.08 };
// Blink timing: seconds between blinks, faster while talking (people blink more when they speak) and in an
// alert mood, slower when calm or attentive.
const BLINK_EVERY = [2, 6];

// Spring speed (rad/s) per face region: brows are quick, the mouth a little slower.
const OMEGA = { BRW: 11, EYE: 9, MTH: 7.5 };

const VISEMES = ['aa', 'ih', 'ee', 'ou', 'oh'];
// How much of the opening a clear vowel moves out of "aa". Round vowels take nearly all of it: VRoid's O shape is
// barely narrower than A, so any A left in the blend -- especially with the mouth wide open on a loud syllable --
// turns the O back into a big A. Round is therefore all-or-nothing-ish (ROUND_ON: a smoothstep over roundness),
// and only clearly round frames get there.
const FRONT_MAX_SHARE = 0.45;
const ROUND_MAX_SHARE = 0.95;
const ROUND_ON = [0.12, 0.5];
// dB from her usual voice (see vowelFeatures) where a front / round vowel starts to count, and how much further
// it takes to count fully. Round starts just above her median "round" score: further up and an ordinary held
// sung vowel (which sits right at the median) gets a constant half-pucker.
const FRONT_DEADZONE = 4, FRONT_SPREAD = 14;
const ROUND_START = 2, ROUND_SPREAD = 12;
const VOWEL_START = { front: -12, round: -13 };   // her running-speech medians, before the face has heard anyone

const clamp01 = (x) => Math.min(1, Math.max(0, x));
const smoothstep = (a, b, x) => { const t = clamp01((x - a) / (b - a)); return t * t * (3 - 2 * t); };

// Accent for one line of speech, or null.
export function accentFor(text) {
  if (!text) return null;
  const t = text.toLowerCase();
  if (/\b(?:ha){2,}|\bhehe|\blol\b|\bpfft/.test(t)) return 'laugh';
  if (/\b(?:wow|whoa|woah|no way)\b/.test(t) || /[!?]{2,}/.test(t)) return 'wow';
  if (/\b(?:sorry|that sucks|poor thing|i'm afraid)\b/.test(t)) return 'concern';
  if (/^\s*(?:hmm+|well|um+|uh+)\b|\.\.\.|\bi guess\b|\bmaybe\b/.test(t)) return 'ponder';
  if (/\?\s*$/.test(t)) return 'question';
  return null;
}

// Two rough vowel features of a voice, from three bands of its spectrum (in dB, so they don't depend on volume):
//   front = 1.8-4.5 kHz minus 1-1.8 kHz: high for I/E (a high second formant), low for A/O/U;
//   round = 1-1.8 kHz minus 250-1000 Hz: very low for O/U (both formants down low), high for A.
// Measured on Lumi's own sustained vowels (training_data/raw/sustained_*.wav) through a replica of this analyser:
//   a: front -25, round +6 | e: +10, -10 | i: +12, -31 | o: -18, -43 | u: -18, -44
// while her running speech sits around front -12 / round -13. Only meaningful against the same voice's own
// medians, which createFace keeps. Returns null without an analyser. Reads best with quicker spectrum
// smoothing than the 0.8 default (app.js uses 0.5), which would lag a short vowel by most of its length.
const _freqBuffers = new WeakMap();
export function vowelFeatures(analyser) {
  if (!analyser) return null;
  let data = _freqBuffers.get(analyser);
  if (!data || data.length !== analyser.frequencyBinCount) {
    data = new Float32Array(analyser.frequencyBinCount);
    _freqBuffers.set(analyser, data);
  }
  analyser.getFloatFrequencyData(data);
  const hz = analyser.context.sampleRate / analyser.fftSize;
  const band = (lo, hi) => {
    const a = Math.max(1, Math.round(lo / hz)), b = Math.min(data.length - 1, Math.round(hi / hz));
    let s = 0;
    for (let i = a; i <= b; i++) s += Math.max(-160, data[i]);   // silent bins are -Infinity
    return s / Math.max(1, b - a + 1);
  };
  const low = band(250, 1000), mid = band(1000, 1800), high = band(1800, 4500);
  return { front: high - mid, round: mid - low };
}

// Register VRoid's Fcl_* part morphs as custom expressions ("face:EYE_Fun"), one bind per mesh carrying them.
// Must run BEFORE VRMUtils.combineMorphs: that step rebuilds each mesh's morph targets from the expressions'
// binds and deletes every target no expression binds -- a VRM0 file registers the presets alone, so without
// this the Fcl_* targets are gone before createFace can detect them. With the binds registered, combineMorphs
// keeps each target, folds the mesh's duplicates into one, and re-binds the expression at the new index.
export function bindPartMorphs(vrm) {
  const manager = vrm.expressionManager;
  if (!manager) return 0;
  const meshes = [];
  vrm.scene.traverse((o) => { if (o.morphTargetDictionary && 'Fcl_MTH_A' in o.morphTargetDictionary) meshes.push(o); });
  if (!meshes.length || !('Fcl_EYE_Fun' in meshes[0].morphTargetDictionary)) return 0;   // not a part-morph model
  const names = new Set();
  for (const mesh of meshes) for (const name of Object.keys(mesh.morphTargetDictionary)) if (name.startsWith('Fcl_')) names.add(name);
  let count = 0;
  for (const name of names) {
    const expr = `face:${name.slice(4)}`;   // Fcl_EYE_Fun -> face:EYE_Fun
    if (manager.getExpression(expr)) continue;
    const expression = new VRMExpression(expr);
    for (const mesh of meshes) {
      // one bind per mesh: each primitive has its own copy of the target list
      if (name in mesh.morphTargetDictionary) {
        expression.addBind(new VRMExpressionMorphTargetBind({ primitives: [mesh], index: mesh.morphTargetDictionary[name], weight: 1 }));
      }
    }
    manager.registerExpression(expression);
    count++;
  }
  return count;
}

export function createFace({ vrm, random = Math.random }) {
  const manager = vrm.expressionManager;
  // Part-morph meshes: either VRoid's own Fcl_* keys (the model's morphs as they came off the loader), or the
  // face:* keys left by bindPartMorphs + combineMorphs -- the fold rebuilds each mesh's morph dictionary keyed by
  // the expression names bound to it, so a pre-bound Fcl_EYE_Fun target comes back as "face:EYE_Fun".
  const partKey = (o, ch) => o.morphTargetDictionary && (`Fcl_${ch}` in o.morphTargetDictionary || `face:${ch}` in o.morphTargetDictionary);
  const faceMeshes = [];
  vrm.scene.traverse((o) => { if (partKey(o, 'MTH_A')) faceMeshes.push(o); });
  const partsMode = faceMeshes.length > 0 && partKey(faceMeshes[0], 'EYE_Fun');

  // Each part morph becomes a custom expression ("face:EYE_Fun"), so it goes through the expression manager's
  // own clear-and-apply each frame alongside the presets (blink, visemes) instead of fighting it.
  const exprName = (ch) => (ch.includes('_') ? `face:${ch}` : ch);
  const registered = new Set();
  function ensureChannel(ch) {
    if (registered.has(ch)) return true;
    if (!manager) return false;
    if (!ch.includes('_')) {   // a preset
      if (!manager.getExpression(ch)) return false;
      registered.add(ch);
      return true;
    }
    const morph = `Fcl_${ch}`;
    if (!partsMode) return false;
    // already registered up front by bindPartMorphs (before the optimizer folded the meshes down): adopt it
    const existing = manager.getExpression(exprName(ch));
    if (existing) { registered.add(ch); return true; }
    if (!faceMeshes.every((m) => morph in m.morphTargetDictionary)) return false;
    const expression = new VRMExpression(exprName(ch));
    // one bind per mesh: each primitive has its own copy of the target list
    for (const mesh of faceMeshes) {
      expression.addBind(new VRMExpressionMorphTargetBind({ primitives: [mesh], index: mesh.morphTargetDictionary[morph], weight: 1 }));
    }
    manager.registerExpression(expression);
    registered.add(ch);
    return true;
  }

  const springs = new Map();   // channel -> { x, v }
  const spring = (ch) => { let s = springs.get(ch); if (!s) { s = { x: 0, v: 0 }; springs.set(ch, s); } return s; };

  let mood = 'neutral';
  let variantIndex = 0;
  let recipe = partsMode ? VARIANTS.neutral[0] : PRESET_FALLBACK.neutral;
  let moodScale = 1;        // per-line intensity (an exclamation is a little stronger)
  let slowRelease = 0;      // seconds left of a slower ease (settling back to neutral after a reply)
  const layers = [];        // { recipe, start, attack, hold, release, gain } -- accents, emphasis, micro-expressions
  let t = 0;
  const phase = [random() * 10, random() * 10];

  // blinking
  let nextBlinkAt = 1 + random() * 3, blinkStart = -1, doubleBlinkAt = -1;
  let blinkSpeed = 1, blinkFloor = 0;   // per-blink close/open scaling and the fraction closed it bottoms out at
  // emphasis detection
  let fastLevel = 0, slowLevel = 0, lastEmphasisAt = -10, talkEnvelope = 0, browTalkPhase = 0;
  // phrases of her own speech: a gap of quiet inside speaking splits them
  let quietFor = 1, phraseTalk = 0, inPhrase = false, lastSentenceAt = -10;
  // idle micro-expressions
  let nextMicroAt = 6 + random() * 8;
  // eyes: saccades, look-aways, fixation life (eye_life.js); the caller adds `eyes` to wherever she looks
  const eyeLife = createEyeLife({ random });
  let eyes = { yaw: 0, pitch: 0, shift: 0, away: 0, macroYaw: 0, macroPitch: 0 };
  // lips resting apart now and then while she's quiet
  let restLipsTarget = 0, restLips = 0, nextRestLipsAt = 2 + random() * 6;
  // vowel shaping
  const vowelMedian = { ...VOWEL_START };
  let voicedTime = 0, frontness = 0, roundness = 0, closeness = 0, syllablePeak = 0;

  function pickVariant(name, { forceNew = false } = {}) {
    const list = VARIANTS[name];
    if (!list) return 0;
    if (list.length === 1) return 0;
    if (!forceNew) return Math.floor(random() * list.length);
    let i = Math.floor(random() * (list.length - 1));
    if (i >= variantIndex) i++;
    return i;
  }

  function addLayer(r, { hold = 1, attack = 0.25, release = 0.6, gain = 1 } = {}) {
    layers.push({ recipe: r, start: t, attack, hold, release, gain });
    if (layers.length > 8) layers.shift();
  }

  // How much a blink shuts: a fraction of fully closed. Happy squints (EYE_Joy) and drowsy lidded eyes
  // (EYE_Close) come through the springs at b, so the blink always reads on top of the mood.
  function blink(depth = 1) {
    if (blinkStart >= 0 && t - blinkStart < 0.3) return;
    blinkSpeed = 0.7 + random() * 0.7;
    blinkFloor = depth >= 1 ? 0 : depth * (0.55 + 0.45 * random());
    blinkStart = t;
  }

  function setMood(name, { variant } = {}) {
    const next = MOODS.includes(name) ? name : 'neutral';
    const prev = mood;
    if (!partsMode) {
      mood = next;
      recipe = PRESET_FALLBACK[next];
      return;
    }
    if (typeof variant === 'number') variantIndex = Math.min(variant, VARIANTS[next].length - 1);
    else if (variant === 'next') variantIndex = (next === prev ? variantIndex + 1 : 0) % VARIANTS[next].length;
    else if (next !== prev) variantIndex = pickVariant(next);
    else if (random() < 0.5) variantIndex = pickVariant(next, { forceNew: true });   // the same mood again: often a different take on it
    // Settling back to neutral after a warm reply keeps a softer face than the plain one.
    if (next === 'neutral' && (prev === 'happy' || prev === 'relaxed') && variant === undefined) variantIndex = 2;
    mood = next;
    recipe = VARIANTS[next][variantIndex];
    moodScale = 1;
    slowRelease = next === 'neutral' && prev !== 'neutral' ? 1.5 : 0;
    if (next !== prev && random() < 0.6) blink();   // people tend to blink as their face changes
  }

  // A line of speech just started playing.
  function sentence(text) {
    if (!partsMode || !text) return;
    moodScale = /!/.test(text) ? 1.2 : /\.\.\./.test(text) ? 0.85 : 1;
    if (mood !== 'neutral' && random() < 0.3) {
      variantIndex = pickVariant(mood, { forceNew: true });
      recipe = VARIANTS[mood][variantIndex];
    }
    const accent = accentFor(text);
    if (accent) addLayer(ACCENTS[accent], { hold: Math.min(2.5, 0.6 + text.length * 0.03), attack: 0.3, release: 0.7 });
    // a new line is a new phrase: the eyes may go looking for the words (up/aside on a "hmm, well...")
    // (a surprise keeps them on you)
    if (accent !== 'wow') eyeLife.phraseStart({ ponder: accent === 'ponder' });
    inPhrase = true;
    quietFor = 0;
    lastSentenceAt = t;
    if (random() < 0.35) blink();
  }

  function pick(list) { return list[Math.floor(random() * list.length)]; }
  function pickWeighted(list) {
    const total = list.reduce((a, m) => a + m[2], 0);
    let r = random() * total;
    return list.find((m) => (r -= m[2]) < 0) || list[0];
  }

  function layerWeight(l) {
    const dt = t - l.start;
    if (dt < l.attack) return smoothstep(0, l.attack, dt) * l.gain;
    if (dt < l.attack + l.hold) return l.gain;
    return (1 - smoothstep(0, l.release, dt - l.attack - l.hold)) * l.gain;
  }

  // Blink curve, scaled by the last blink's speed: ~60 ms to shut, ~110 ms to open, lidded moods slower.
  function blinkCurve() {
    if (blinkStart < 0) return 0;
    const dt = (t - blinkStart) / blinkSpeed;
    if (dt < 0.06) return dt / 0.06;
    if (dt < 0.1) return 1;
    if (dt < 0.21) return 1 - (dt - 0.1) / 0.11;
    blinkStart = -1;
    blinkFloor = 0;
    return 0;
  }

  /**
   * @param {number} dt seconds
   * @param {object} s  mouth: 0..1 opening (the existing lip-sync level); vowel: vowelFeatures() of the voice or null;
   *                    speaking: she's the one talking/singing; asleep: eyes stay shut;
   *   gazeMode: what her eyes are doing (eye_life.js EYE_MODES): 'rest' nothing to look at, 'contact' talking to
   *   someone, 'listen' facing someone (talking to her or not), 'think' forming a reply, 'busy' a real target
   *   holds them. eyePitch: where her eyes actually point (bone degrees, + up) for the lids to follow; defaults to
   *   the eye-life offset alone.
   */
  function update(dt, { mouth = 0, vowel = null, speaking = false, asleep = false, gazeMode = 'rest', eyePitch = null } = {}) {
    if (!manager) return;
    dt = Math.min(dt, 0.1);
    t += dt;
    if (slowRelease > 0) slowRelease -= dt;

    // talking envelope: quick to rise, slow to fall, so the smile doesn't flicker syllable to syllable
    talkEnvelope += (mouth - talkEnvelope) * (1 - Math.pow(mouth > talkEnvelope ? 0.001 : 0.15, dt));

    // phrases: a pause of a quarter second or more inside her speech ends one; the next sound starts the next
    if (mouth < 0.06) quietFor += dt;
    else if (mouth > 0.15) {
      if (speaking && !inPhrase && quietFor > 0.25 && t - lastSentenceAt > 1) {
        inPhrase = true;
        phraseTalk = 0;
        eyeLife.phraseStart();
        if (partsMode && random() < 0.45) addLayer(PHRASE_ONSET, { hold: 0.3, attack: 0.12, release: 0.5 });
      }
      quietFor = 0;
    }
    if (inPhrase) phraseTalk += dt;
    if (inPhrase && quietFor > 0.25) {
      inPhrase = false;
      // a phrase of a second or more just ended: her face settles (a lip press, a small smile)
      if (partsMode && phraseTalk > 1 && random() < 0.4) {
        addLayer(pick(PHRASE_SETTLE[mood] || PHRASE_SETTLE.neutral), { hold: 0.5, attack: 0.25, release: 0.7 });
      }
    }

    if (partsMode) {
      // emphasis: a jump in loudness well above the recent average
      fastLevel += (mouth - fastLevel) * (1 - Math.pow(0.0005, dt));
      slowLevel += (mouth - slowLevel) * (1 - Math.pow(0.3, dt));
      if (speaking && fastLevel > 0.4 && fastLevel - slowLevel > 0.22 && t - lastEmphasisAt > 1.1) {
        lastEmphasisAt = t;
        if (random() < 0.65) addLayer(pick(EMPHASIS[mood] || EMPHASIS.neutral), { hold: 0.25, attack: 0.12, release: 0.45 });
      }
      // idle micro-expressions (and small signs she's following, when someone's talking to her)
      const listening = gazeMode === 'listen' && !speaking;
      if (!speaking && !asleep && t > nextMicroAt) {
        const m = pickWeighted(listening ? LISTEN_MICRO : IDLE_MICRO[mood] || IDLE_MICRO.neutral);
        addLayer(m[0], { hold: m[1], attack: 0.45, release: 0.8 });
        nextMicroAt = t + (listening ? 3.5 + random() * 5 : 6 + random() * 8);
      } else if (speaking) {
        nextMicroAt = Math.max(nextMicroAt, t + 3);
      }
    }
    while (layers.length && t - layers[0].start > layers[0].attack + layers[0].hold + layers[0].release) layers.shift();

    // eyes: saccades and look-aways; a big jump often takes a blink with it (people blink on large gaze shifts)
    eyes = asleep ? { yaw: 0, pitch: 0, shift: 0, away: 0, macroYaw: 0, macroPitch: 0 }
      : eyeLife.update(dt, { mode: gazeMode, speaking });
    if (eyes.shift > 1.2 && random() < Math.min(0.6, 0.15 + 0.12 * eyes.shift)) blink();

    // targets
    const drift = 1 + 0.07 * Math.sin(t * 0.37 + phase[0]) + 0.04 * Math.sin(t * 0.93 + phase[1]);
    const targets = new Map();
    const add = (r, w) => { for (const [ch, v] of Object.entries(r)) targets.set(ch, (targets.get(ch) || 0) + v * w); };
    add(recipe, partsMode ? moodScale * drift : 1);
    for (const l of layers) add(l.recipe, layerWeight(l));
    // While she talks her mouth can't hold the expression, so her eyes and brows carry a little more of it.
    const talking = clamp01(talkEnvelope * 2);
    for (const [ch, v] of targets) {
      if (ch in MOUTH_TALK_FADE) targets.set(ch, v * (1 - MOUTH_TALK_FADE[ch] * talking));
      else if (partsMode && ch !== 'EYE_Close') targets.set(ch, v * (1 + 0.2 * talking));
    }
    // Speaking also stirs her brows: they rise with the louder stretches of a phrase (the voice's own rise and
    // fall) and keep a small slow movement of their own, so the eyebrows move with the speech instead of only
    // reacting to stressed syllables.
    if (partsMode && speaking) {
      browTalkPhase += dt * 2.1;
      const w = clamp01(talkEnvelope * 3) * (0.6 + 0.4 * Math.sin(browTalkPhase * 0.53 + phase[1]));
      const lift = clamp01((fastLevel - slowLevel) * 1.6);
      if (w > 0.05) add({ BRW_Surprised: w * (0.06 * (0.5 + 0.5 * Math.sin(browTalkPhase)) + 0.16 * lift) }, 1);
      const cheeks = TALK_CHEEKS[mood];
      if (cheeks) add(cheeks, clamp01(talkEnvelope * 2) * (0.6 + 0.6 * clamp01(fastLevel)));
    }
    if (partsMode && !asleep) {
      // upper lids ride the eyes: lower when she looks down, a touch wider looking up
      const pitch = eyePitch ?? eyes.pitch;
      if (pitch < 0) add({ EYE_Close: Math.min(LID_FOLLOW.downMax, -pitch * LID_FOLLOW.downPerDeg) }, 1);
      else add({ EYE_Spread: Math.min(LID_FOLLOW.upMax, pitch * LID_FOLLOW.upPerDeg) }, 1);
      // and their resting height wanders a little, heavier when calm or low, never while surprised
      const heavy = mood === 'relaxed' || mood === 'sad' ? 0.07 : mood === 'surprised' ? 0 : 0.035;
      add({ EYE_Close: heavy * (0.5 + 0.5 * Math.sin(t * 0.21 + phase[0] * 3)) }, 1);
    }

    // springs
    const slow = slowRelease > 0 ? 0.55 : 1;
    for (const ch of new Set([...springs.keys(), ...targets.keys()])) {
      if (!ensureChannel(ch)) continue;
      const s = spring(ch);
      const target = Math.min(1, targets.get(ch) || 0);
      const omega = (OMEGA[ch.slice(0, 3)] || 8) * slow;
      s.v += (omega * omega * (target - s.x) - 2 * omega * s.v) * dt;
      s.x += s.v * dt;
      if (s.x < 0) { s.x = 0; s.v = Math.max(0, s.v); }
      manager.setValue(exprName(ch), Math.min(1, s.x));
    }

    // lip sync: openness from the caller, shape from the voice's vowel features. The baselines are running medians
    // of her open-mouthed frames, not means: consonant onsets are far brighter than any vowel and would drag a mean.
    let f = 0, r = 0, c = 0;
    if (partsMode && vowel) {
      if (mouth > 0.25) {
        // quick to settle on a new voice's first couple of seconds, then slow (~3 dB/s), so a long sung "oh" stays
        // an "oh" instead of becoming her new normal
        const step = voicedTime < 2 ? 8 : 0.5;
        voicedTime += dt;
        for (const k of ['front', 'round']) {
          vowelMedian[k] += Math.max(-step, Math.min(step, vowel[k] - vowelMedian[k])) * Math.min(1, dt * 6);
        }
      }
      if (mouth > 0.08) {
        // Relative to her medians, in running speech (Chatterbox phrases full of each vowel, middle frames):
        //   a (-6, +13) | o (-7, +5) | u (+3, -3) | i (+17, -7)    as (front, round)
        // A spoken "o" is a glide toward "u" and sits barely below her average, so rounding starts a little ABOVE
        // the median; I also has a low round score, so brightness cancels it.
        const df = vowel.front - vowelMedian.front, dr = vowel.round - vowelMedian.round;
        f = clamp01((df - FRONT_DEADZONE) / FRONT_SPREAD);
        r = clamp01((ROUND_START - dr - 2.5 * Math.max(0, df - 3)) / ROUND_SPREAD);
        c = clamp01(-dr / 12);   // how closed the low formants are: I more than E
      }
    }
    const k = 1 - Math.exp(-dt / 0.045);   // ~45 ms smoothing: quick enough for a short vowel, no frame-to-frame flicker
    frontness += (f - frontness) * k;
    closeness += (c - closeness) * k;
    // A spoken "oh" starts open like "a" and only rounds acoustically in its quieter tail ("oʊ"), while real lips
    // round for the whole syllable. So roundness lingers (~150 ms release), and the round shape is sized from the
    // syllable's recent peak opening rather than the fading tail -- otherwise the O only ever shows as a tiny dot.
    roundness += (r - roundness) * (r > roundness ? k : 1 - Math.exp(-dt / 0.15));
    syllablePeak = Math.max(mouth, syllablePeak * Math.exp(-dt / 0.15));
    // quiet: now and then her lips rest slightly apart, opening a touch with each breath
    if (!speaking && !asleep && t > nextRestLipsAt) {
      restLipsTarget = random() < REST_LIPS.partChance ? REST_LIPS.open[0] + random() * (REST_LIPS.open[1] - REST_LIPS.open[0]) : 0;
      nextRestLipsAt = t + REST_LIPS.every[0] + random() * (REST_LIPS.every[1] - REST_LIPS.every[0]);
    }
    const restWant = speaking || asleep ? 0 : restLipsTarget * (0.75 + 0.25 * Math.sin(t * 1.7));
    restLips += (restWant - restLips) * (1 - Math.exp(-dt / 0.6));
    let open = Math.max(mouth, restLips);
    if (!partsMode && manager.getExpression('happy')) open *= 1 - manager.getValue('happy') * 1.2;
    const roundOn = smoothstep(ROUND_ON[0], ROUND_ON[1], roundness);
    // Until the medians have heard a second or so of this voice they can be far off (a darker voice than
    // VOWEL_START reads as all O), so the shapes fade in as they learn.
    const learned = smoothstep(0.3, 1.5, voicedTime);
    let frontShare = FRONT_MAX_SHARE * frontness * learned, roundShare = ROUND_MAX_SHARE * roundOn * learned;
    if (frontShare + roundShare > 1) { const s = 1 / (frontShare + roundShare); frontShare *= s; roundShare *= s; }
    // a real O opens a little less than an A at the same loudness
    const roundOpen = Math.max(open, 0.8 * syllablePeak) * (open > 0.03 ? 1 : open / 0.03) * (1 - 0.12 * roundOn);
    const wide = smoothstep(0.35, 0.75, roundOpen);
    const front = open * frontShare, round = roundOpen * roundShare;
    const ih = clamp01(0.5 * (1 - smoothstep(0.35, 0.75, open)) + 0.6 * closeness);   // I when nearly closed or the low formants are down
    const pucker = 0.35 + 0.3 * (1 - wide);                   // a small O is mostly U; a big one mostly O, still narrowed
    const vis = {
      aa: open * Math.max(0, 1 - frontShare - roundShare),
      ih: front * ih * 0.9, ee: front * (1 - ih) * 0.8,
      ou: round * pucker, oh: round * (1 - pucker),
    };
    for (const v of VISEMES) if (manager.getExpression(v)) manager.setValue(v, vis[v]);

    // blinking: a smooth close/open every few seconds, sometimes twice; shut while asleep. The rhythm follows
    // the mood (a surprise or anger blinks quicker, calm and low slower) and what she's doing (more while she
    // talks, fewer while she listens closely).
    const rhythm = (mood === 'surprised' ? 1.3 : mood === 'angry' ? 1.25 : mood === 'relaxed' || mood === 'sad' ? 0.7 : 1)
      * (speaking ? 1.35 : gazeMode === 'listen' ? 0.85 : 1);
    if (t > nextBlinkAt) {
      blink();
      if (random() < 0.15) doubleBlinkAt = t + 0.28;
      nextBlinkAt = t + (BLINK_EVERY[0] + random() * (BLINK_EVERY[1] - BLINK_EVERY[0])) / rhythm;
    }
    if (doubleBlinkAt > 0 && t > doubleBlinkAt) { blink(); doubleBlinkAt = -1; }
    const lid = springs.get('EYE_Close')?.x || 0;
    const joy = springs.get('EYE_Joy')?.x || 0;
    let b = asleep ? 1 : blinkCurve() * (1 - joy * 0.8);
    // A sleepy blink still bottoms out where the mood holds the lids.
    if (blinkFloor > 0) b = Math.max(b, blinkFloor);
    b = Math.min(b, 1 - lid);
    if (manager.getExpression('blink')) manager.setValue('blink', b);
    if (asleep && registered.has('EYE_Joy')) manager.setValue(exprName('EYE_Joy'), 0);
  }

  // Clean slate for the presets this replaces (the loader leaves neutral etc. at 0 already, but a model swapped
  // in mid-session may not).
  if (partsMode && manager) for (const m of MOODS) if (manager.getExpression(m)) manager.setValue(m, 0);
  setMood('neutral', { variant: 0 });

  return {
    setMood,
    sentence,
    update,
    blink,
    // this frame's eye-life offset (bone degrees, + up / + her left) to add to wherever she's looking, and the
    // macro part of it (a look-away) for a head that follows a little
    get eyes() { return eyes; },
    get gazeMode() { return eyeLife.mode; },
    glance: (scale) => eyeLife.glance(scale),
    get mood() { return mood; },
    get variant() { return variantIndex; },
    get partsMode() { return partsMode; },
    // lip-sync shape state, for the console: her learned medians and the current front/round amounts
    get vowel() { return { median: { ...vowelMedian }, voicedTime, frontness, roundness }; },
  };
}

export { MOODS };
