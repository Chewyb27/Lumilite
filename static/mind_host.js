// What Lumilite alone decides about the shared mind map (mind_map.js, the same file Lumi's own UI runs): which of its
// modules each kind of event lights, that the core takes the palette's colour (there is no mood here), the 30 fps cap,
// and wording that doesn't assume a gender (the companion can be anyone). Spread into createMindMap's options.

// The modules (luminite/*.py), as mindviz.PROCESSES names them.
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

export const mindHost = {
  procsFor,
  streamProc: "llm",
  coreFromPalette: true,
  maxFps: 30,   // it drifts slowly, and the display's full rate (often 120-165 Hz) was the GPU's busiest work in the window
  words: {
    "⇢ handed a task to her agent": "⇢ handed a task to the agent",
    "core: now · colour is her mood, breathing is how busy she is": "core: now · breathing is how busy the companion is",
    "herself": "self-knowledge",
    "closer to the core, bigger, brighter: more important to her": "closer to the core, bigger, brighter: more important to the companion",
    "her voice": "the voice",
    "her mind": "the mind",
    "Working with her agent": "Working with the agent",
    "on her way": "on the way",
    "her server isn't answering": "the server isn't answering",
    "someone she knows": "someone the companion knows",
    "a song she sings": "a song the companion sings",
  },
};
