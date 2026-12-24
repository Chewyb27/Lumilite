// The voice's queue: a reply is spoken a clip (a sentence or two) at a time, and the next clips are fetched while one
// plays. app.js gives it the fetching, the playing and the telling; nothing here touches the page.
//
//   fetchClip(text)      -> the clip's audio, or throws an Error saying why not
//   play(audio, text)    -> resolves when it has finished playing
//   onProblem(message)   one clip was left out, or the voice was given up on; at most once per spell of speaking
//   onChange()           something started, stopped or was dropped (the Skip button)
//
// A clip that fails is asked for once more, then left out: the rest is still spoken. Only when GIVE_UP clips in a row
// fail (the voice isn't running) is the rest dropped, so a long reply doesn't knock on a closed door sentence by
// sentence.

const AHEAD = 2;        // clips being fetched or waiting to play, besides the one playing
const GIVE_UP = 3;

export function createSpeechQueue({ fetchClip, play, onProblem = () => {}, onChange = () => {} }) {
  // each clip is {text, msg}: msg says which chat message it belongs to, so skip can drop the rest of one message
  // (every clip of it: queued, being fetched, or still to be written) and carry on with the next
  const queue = [], inflight = [];
  const skipped = new Set();
  // running: the promise of the spell of speaking going on now; now: the clip whose turn it is; playing: it can be heard
  let running = null, now = null, playing = false;

  const ask = (clip) => {
    clip.audio = Promise.resolve().then(() => fetchClip(clip.text));
    clip.audio.catch(() => {});       // looked at when its turn comes
  };
  const pump = () => {
    while (inflight.length < AHEAD && queue.length) {
      const clip = queue.shift();
      if (skipped.has(clip.msg)) continue;
      ask(clip);
      inflight.push(clip);
    }
  };
  const drop = (gone) => {
    for (const list of [queue, inflight]) for (let i = list.length - 1; i >= 0; i--) if (gone(list[i])) list.splice(i, 1);
  };

  async function run() {
    let failed = 0, told = false;
    const tell = (m) => { if (!told) { told = true; onProblem(m); } };
    try {
      for (pump(); inflight.length; pump()) {
        const clip = now = inflight.shift();
        pump();
        try {
          let audio;
          try { audio = await clip.audio; } catch {
            if (skipped.has(clip.msg)) continue;
            ask(clip);
            audio = await clip.audio;
          }
          if (!skipped.has(clip.msg)) {
            playing = true;
            onChange();
            await play(audio, clip.text);
          }
          failed = 0;
        } catch (e) {
          if (skipped.has(clip.msg)) continue;
          failed++;
          console.warn("voice: left out a clip:", e?.message || e);
          if (failed >= GIVE_UP) drop(() => true);
          tell(e?.message || String(e));
        } finally {
          now = null;
          playing = false;
        }
        onChange();
      }
    } finally {
      running = null;
      onChange();
    }
  }

  return {
    /** Speak these clips of message `msg`, after what is queued already. Resolves when everything has been said. */
    add(texts, msg) {
      if (skipped.has(msg)) return running;   // the rest of a message that was skipped while it was still being written
      queue.push(...texts.map((text) => ({ text, msg })));
      onChange();
      return (running ??= run());
    },
    /** Drop what is left of the message being spoken (or up next). Returns it, and whether it was playing. */
    skip() {
      const msg = now?.msg ?? inflight[0]?.msg ?? queue[0]?.msg;
      if (msg == null) return null;
      skipped.add(msg);
      const was = playing;
      drop((c) => c.msg === msg);
      onChange();
      return { msg, playing: was };
    },
    isSkipped: (msg) => skipped.has(msg),
    get waiting() { return !!running || queue.length > 0; },
  };
}
