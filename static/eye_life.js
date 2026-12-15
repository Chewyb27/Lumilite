// Eye life: what one character's eyes do on top of wherever the gaze code points them.
// Dependency-free so Lumilite can share it (keep the two copies identical).
//
// Real eyes never glide. They hold a point (a fixation, which slowly drifts and gets corrected by tiny
// micro-saccades), then jump to the next one in a ballistic saccade: 20-90 ms, faster the shorter the jump,
// with a smooth start and stop. Where they jump depends on what the person is doing:
//   rest     nothing to look at: a look around every few seconds, small and mostly level
//   contact  talking to someone: looks away at the start of a phrase (finding the words), back for its end;
//            while holding eye contact, flicks between the listener's two eyes and now and then to the mouth
//   listen   someone else talking (or the room is quiet and she's facing you): mostly eye contact with the same
//            flicks, a rare short glance away
//   think    forming a reply: the eyes leave to the side and down (up when recalling), hopping between a couple
//            of points there
//   busy     a real target holds the eyes (her phone, the TV, the cursor, a reflex): fixation life only
// Everything is in eye-BONE degrees (VRoid's eyes turn ~10 deg of bone for a full 90 deg of gaze, so a couple of
// degrees here is a clearly visible glance). pitch > 0 is up, yaw > 0 is toward her left.

export const EYE_MODES = ['rest', 'contact', 'listen', 'think', 'busy'];

const EYE = {
  // fixation
  microEvery: [0.35, 1.3], microAmp: [0.06, 0.22],   // micro-saccades: seconds apart, bone degrees
  driftSpeed: 0.35, driftPull: 1.6,                   // slow drift between them (deg/s noise, restoring 1/s)
  // saccade timing (main sequence): ms = base + perDeg * amplitude, capped
  saccadeBaseMs: 24, saccadePerDegMs: 9, saccadeMaxMs: 85,
  // rest: looking around
  restEvery: [2.2, 6], restYaw: 1.9, restPitch: 0.9, restHome: 0.4,
  // eye contact flicks between the viewer's eyes / to the mouth
  flickEvery: [0.7, 2], flickYaw: 0.32, mouthPitch: -0.55, mouthChance: 0.18,
  // contact while speaking: look-aways
  // (2026-12-16: the user found 55% a phrase too frequent -- now about one look-away every 4-5 s of talk at most)
  awayChance: 0.3, awayHold: [0.4, 1.2], awayYaw: [1.6, 3.6], awayPitch: [-1.6, 1.2],
  awayGap: 3.5,               // seconds after a look-away before the next can start (a "hmm" ponder still can)
  awayEveryQuiet: [6, 10],    // seconds of continuous talk without a phrase start before a look-away anyway
  // listen
  listenAwayEvery: [8, 16], listenAwayChance: 0.06, listenAwayHold: [0.3, 0.7],
  // think
  thinkYaw: [2.2, 4.4], thinkPitch: [-3, -1.2], thinkUpChance: 0.3, thinkHop: [0.7, 2.2],
};

const lerp = (a, b, t) => a + (b - a) * t;
const minJerk = (t) => t * t * t * (10 - 15 * t + 6 * t * t);

export function createEyeLife({ random = Math.random } = {}) {
  const rr = (a, b) => lerp(a, b, random());
  const sign = () => (random() < 0.5 ? -1 : 1);

  let t = 0;
  let mode = 'rest';
  // macro fixation point (bone degrees from the real target) and the saccade carrying the eyes there
  const fix = { yaw: 0, pitch: 0 };
  const sac = { fromYaw: 0, fromPitch: 0, toYaw: 0, toPitch: 0, start: -1, dur: 0 };
  const pos = { yaw: 0, pitch: 0 };          // where the macro saccade has the eyes right now
  const micro = { yaw: 0, pitch: 0 };        // fixation jitter (drift + micro-saccade steps)
  let nextMicroAt = rr(...EYE.microEvery);
  let nextMacroAt = rr(...EYE.restEvery);
  let awayUntil = -1;                        // contact/listen: when a look-away comes back
  let thinkSide = sign();
  let lastShift = 0;                         // amplitude of the macro saccade that started this frame (for blinks)
  let talkSincePhrase = 0;
  let pendingPhrase = null;
  let lastAwayAt = -10;                      // when the last look-away started                  // a phrase that started a moment before she turned to talk

  function saccadeTo(yaw, pitch) {
    const amp = Math.hypot(yaw - pos.yaw, pitch - pos.pitch);
    fix.yaw = yaw; fix.pitch = pitch;
    if (amp < 0.02) return;
    sac.fromYaw = pos.yaw; sac.fromPitch = pos.pitch;
    sac.toYaw = yaw; sac.toPitch = pitch;
    sac.start = t;
    sac.dur = Math.min(EYE.saccadeMaxMs, EYE.saccadeBaseMs + EYE.saccadePerDegMs * amp) / 1000;
    lastShift = Math.max(lastShift, amp);
  }

  function lookAway(scale = 1) {
    lastAwayAt = t;
    const yaw = sign() * rr(...EYE.awayYaw) * scale;
    const pitch = rr(...EYE.awayPitch) * scale;
    saccadeTo(yaw, pitch);
  }

  function flick() {
    // between the viewer's two eyes, or down to the mouth now and then
    if (random() < EYE.mouthChance) saccadeTo(rr(-0.1, 0.1), EYE.mouthPitch);
    else saccadeTo((fix.yaw > 0 ? -1 : 1) * EYE.flickYaw * rr(0.6, 1), rr(-0.08, 0.08));
  }

  function enterMode(next) {
    mode = next;
    awayUntil = -1;
    if (next === 'think') {
      thinkSide = sign();
      saccadeTo(thinkSide * rr(...EYE.thinkYaw), random() < EYE.thinkUpChance ? rr(1, 2.2) : rr(...EYE.thinkPitch));
      nextMacroAt = t + rr(...EYE.thinkHop);
    } else if (next === 'busy') {
      saccadeTo(0, 0);
      nextMacroAt = Infinity;
    } else if (next === 'rest') {
      nextMacroAt = t + rr(0.4, 1.6);
    } else {
      // turning to someone: straight onto them
      saccadeTo(0, 0);
      nextMacroAt = t + rr(...EYE.flickEvery);
      // her first line usually starts a frame or two before the gaze code says she's talking
      if (next === 'contact' && pendingPhrase && t - pendingPhrase.at < 0.8) phraseStart(pendingPhrase);
    }
    pendingPhrase = null;
  }

  /**
   * A new phrase of her own speech started (after a pause, or a new subtitle line). While talking to someone
   * she often looks away to find the words, coming back for the phrase's end.
   */
  function phraseStart({ ponder = false } = {}) {
    talkSincePhrase = 0;
    if (mode !== 'contact') { pendingPhrase = { at: t, ponder }; return; }
    if (ponder) {   // "hmm, well..." -- the thinking look: up or down to the side
      saccadeTo(sign() * rr(...EYE.thinkYaw) * 0.8, random() < 0.5 ? rr(1, 2) : rr(-2.4, -1.2));
      awayUntil = t + rr(0.9, 1.8);
    } else if (t - lastAwayAt > EYE.awayGap && random() < EYE.awayChance) {
      lookAway();
      awayUntil = t + rr(...EYE.awayHold);
    }
  }

  /** A brief glance off and back (a face.js accent can ask for it). */
  function glance(scale = 1) {
    if (mode === 'busy') return;
    lookAway(scale);
    awayUntil = t + rr(0.35, 0.8);
  }

  /**
   * @param {number} dt seconds
   * @param {object} s  mode: one of EYE_MODES; speaking: she's the one talking
   * @returns {{yaw:number, pitch:number, shift:number, away:number}} offset to add to the real gaze (bone
   *   degrees), the amplitude of a saccade that started this frame (0 if none), and how far the macro gaze is
   *   from the target (for a head that follows a look-away a little)
   */
  function update(dt, { mode: want = 'rest', speaking = false } = {}) {
    dt = Math.min(dt, 0.1);
    t += dt;
    lastShift = 0;
    if (!EYE_MODES.includes(want)) want = 'rest';
    if (want !== mode) enterMode(want);
    if (speaking) talkSincePhrase += dt;

    // macro: what the eyes do next
    if (awayUntil > 0 && t >= awayUntil) {
      awayUntil = -1;
      saccadeTo(rr(-0.15, 0.15), rr(-0.1, 0.1));   // back onto them
      nextMacroAt = t + rr(...EYE.flickEvery);
    } else if (awayUntil < 0 && t >= nextMacroAt) {
      if (mode === 'rest') {
        // a new point nearby, drawn home now and then so the eyes don't end up parked to one side
        if (random() < EYE.restHome) saccadeTo(rr(-0.4, 0.4), rr(-0.25, 0.25));
        else saccadeTo(rr(-1, 1) * EYE.restYaw, rr(-1, 0.7) * EYE.restPitch);
        nextMacroAt = t + rr(...EYE.restEvery);
      } else if (mode === 'think') {
        if (random() < 0.25) thinkSide = -thinkSide;
        saccadeTo(thinkSide * rr(...EYE.thinkYaw), fix.pitch > 0 ? rr(0.8, 2.2) : rr(...EYE.thinkPitch));
        nextMacroAt = t + rr(...EYE.thinkHop);
      } else if (mode === 'contact') {
        if (speaking && talkSincePhrase > rr(...EYE.awayEveryQuiet) && t - lastAwayAt > EYE.awayGap) {
          talkSincePhrase = 0;
          lookAway(0.8);
          awayUntil = t + rr(...EYE.awayHold);
        } else {
          flick();
          nextMacroAt = t + rr(...EYE.flickEvery);
        }
      } else if (mode === 'listen') {
        if (random() < EYE.listenAwayChance) {
          lookAway(0.6);
          awayUntil = t + rr(...EYE.listenAwayHold);
          nextMacroAt = t + rr(...EYE.listenAwayEvery);
        } else {
          flick();
          nextMacroAt = t + rr(...EYE.flickEvery);
        }
      }
    }

    // the saccade in flight
    if (sac.start >= 0) {
      const k = Math.min(1, (t - sac.start) / sac.dur);
      const s = minJerk(k);
      pos.yaw = lerp(sac.fromYaw, sac.toYaw, s);
      pos.pitch = lerp(sac.fromPitch, sac.toPitch, s);
      if (k >= 1) sac.start = -1;
    } else {
      pos.yaw = fix.yaw; pos.pitch = fix.pitch;
    }

    // fixation: drift wanders off, a micro-saccade snaps most of the way back (and a little past)
    micro.yaw += ((random() * 2 - 1) * EYE.driftSpeed - micro.yaw * EYE.driftPull) * dt;
    micro.pitch += ((random() * 2 - 1) * EYE.driftSpeed * 0.6 - micro.pitch * EYE.driftPull) * dt;
    if (t >= nextMicroAt) {
      const amp = rr(...EYE.microAmp), a = random() * Math.PI * 2;
      micro.yaw = -micro.yaw * 0.3 + Math.cos(a) * amp;
      micro.pitch = -micro.pitch * 0.3 + Math.sin(a) * amp * 0.6;
      nextMicroAt = t + rr(...EYE.microEvery);
    }

    return {
      yaw: pos.yaw + micro.yaw,
      pitch: pos.pitch + micro.pitch,
      shift: lastShift,
      away: Math.hypot(pos.yaw, pos.pitch),
      macroYaw: pos.yaw,
      macroPitch: pos.pitch,
    };
  }

  return {
    update,
    phraseStart,
    glance,
    get mode() { return mode; },
  };
}
