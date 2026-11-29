import io, re
p = "static/app.js"
d = io.open(p, encoding="utf-8").read()
start = d.find('  if (speakBusy) return;')
end = d.find('  } catch (e) {', start)
assert start > 0 and end > start, f"anchors {start} {end}"
new = '''  if (speakBusy) return;
  speakBusy = true;
  // Keep a couple of clips fetching ahead of playback, so the voice never sits silent waiting for the
  // next clip to be generated -- including clips that arrive from a later message mid-stream.
  let inflight = [];
  const pump = () => {
    while (inflight.length < 2 && speakQueue.length) inflight.push(fetchSpeech(nextChunk()));
  };
  try {
    pump();
    while (inflight.length) {
      const r = await inflight.shift();
      pump();
      if (!r.ok) {
        let e = "";
        try { e = (await r.json()).error; } catch { /* */ }
        speakQueue.length = 0;
        speakQueue.spoken.length = 0;
        inflight.forEach((f) => f.catch(() => {}));
        inflight.length = 0;
        toast(e || "The voice isn't available right now. Open Settings \\u2192 Voice to see why.", 12000);
        break;
      }
      const audio = await r.arrayBuffer();
      const said = speakQueue.spoken.shift() || "";
      pump();
      await playAudio(audio, said);
      pump();
    }
  }
'''
d = d[:start] + new + d[end:]
io.open(p, "w", encoding="utf-8", newline="").write(d)
print("patched")
