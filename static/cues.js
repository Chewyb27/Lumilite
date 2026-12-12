// The two cues app.js plays when something waits on you or work finishes:
// playApprovalCue() and playTaskDoneCue(). Synthesised like the tool-call cue
// in Lumi's main app -- no audio files, and quiet on purpose: a short two-note
// up-down for "needs approval", a soft low-high chime for "task finished".
const CUE_CTX_KEY = 'lumi-cues';

function cueCtx() {
  let ctx = window[CUE_CTX_KEY];
  if (!ctx || ctx.state === 'closed') {
    const Ctx = window.AudioContext || window.webkitAudioContext;
    if (!Ctx) return null;
    ctx = new Ctx();
    window[CUE_CTX_KEY] = ctx;
  }
  if (ctx.state === 'suspended') ctx.resume().catch(() => {});
  return ctx;
}

// One note: freq Hz, at t seconds from now, held for `dur` seconds.
function cueNote(ctx, freq, t, dur, vol = 0.14, type = 'sine') {
  const osc = ctx.createOscillator();
  const gain = ctx.createGain();
  osc.type = type;
  osc.frequency.value = freq;
  gain.gain.setValueAtTime(0.0001, ctx.currentTime + t);
  gain.gain.exponentialRampToValueAtTime(vol, ctx.currentTime + t + 0.012);
  gain.gain.exponentialRampToValueAtTime(0.0001, ctx.currentTime + t + dur);
  osc.connect(gain).connect(ctx.destination);
  osc.start(ctx.currentTime + t);
  osc.stop(ctx.currentTime + t + dur + 0.05);
}

// Something is waiting for your decision: two rising notes, then a small down.
export function playApprovalCue() {
  try {
    const ctx = cueCtx();
    if (!ctx) return;
    cueNote(ctx, 660, 0, 0.13);
    cueNote(ctx, 880, 0.14, 0.13);
    cueNote(ctx, 660, 0.28, 0.18, 0.1);
  } catch { /* a cue never breaks the thing it's warning about */ }
}

// A task finished: two soft notes, low then high, like a small "all done".
export function playTaskDoneCue() {
  try {
    const ctx = cueCtx();
    if (!ctx) return;
    cueNote(ctx, 523.25, 0, 0.28, 0.12);
    cueNote(ctx, 783.99, 0.16, 0.4, 0.14);
  } catch { /* same */ }
}