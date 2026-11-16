# Lumi-Nite roadmap

## Built

- [x] Native window (pywebview/WebView2) + loopback API locked to it (token, Host check, CSP, no CORS)
- [x] Settings store (refuses secrets) + Windows Credential Manager for keys (no plaintext fallback)
- [x] One OpenAI-compatible client: NIM (default), OpenAI-compatible, Ollama, LM Studio, llama.cpp; per-provider key isolation
- [x] Local models made easy: the app finds local servers, starts Ollama, suggests a model for the graphics card and
      downloads it with progress; a real one-message connection test; a written guide (docs/local_models.md)
- [x] Builtin agent loop: streaming, tool calls, cancel, one turn at a time
- [x] Hermes engine over the TUI gateway: token or login + ws-ticket, capabilities handshake, approvals routed
      through ours, credential/sudo/vault/connection requests refused, persona preamble
- [x] Workspace-locked tools: read, list, glob, search, write, edit, delete, run_command, git, remember, recall
- [x] Approvals: allow/ask/deny per tool, exact-scope "always", destructive always asks, diff previews, timeout denies
- [x] Git freedom levels: none / commit / branch / full, enforced on git tools and shell commands
- [x] Persona, private thoughts (streamed stripping), personality sheet with reflection, journal, undo and reset
      (no mood: it is a coding agent, and shows the agent's state instead)
- [x] Memory and knowledge management UI; secret entries kept in the credential store
- [x] Mind map (vendored renderer) fed by nodes/graph/events, meaning map with optional numpy
- [x] The room: floor grid shader + 48-bar visualizer ring, thinking wave and ripples, studio lighting; VRM avatar
      framed to the panel, moving for the agent's state (idle, thinking, working, waiting, replying), with blinking,
      gaze and lip sync from the voice
- [x] Top bar: name + live state, folder + branch, model, git level, layout switch, settings
- [x] Palettes: five presets + custom, driving the UI, room and mind map
- [x] Staged setup (name, pronouns, what to call you & colours, avatar, voice, personality with a live hello, keys
      with a connection test)
- [x] Gender-neutral throughout: the companion's pronouns and the user's pronouns are chosen, never assumed; the UI
      uses the companion's name instead of pronouns; Discord prompts never say who the user is
- [x] Voice designed from a written description: Qwen3-TTS VoiceDesign renders one sample (own venv), Chatterbox
      speaks every reply in it; Fish Audio as an opt-in (non-commercial gate)
- [x] Discord bot with bot-to-bot chat, loop cap and the secret guard
- [x] Optional components installer (no admin rights)
- [x] PyInstaller build script (tests gate the build)
- [x] Offline test suite: fake model, fake Hermes gateway

## Verified here

- Every test passes (`python -m pytest -q`).
- The UI was driven end to end in a browser against the fake model: setup stages, palette switching, a write with an
  approval card and diff, a refused force push, the mind map rebuilding with traits and thoughts, secret memories
  absent from disk.

## Not verified yet (needs real hardware / accounts)

- A real NIM model through a full coding session. (Ollama: one real tool turn was run with qwen3:8b; not a long session.)
- LM Studio and llama.cpp's server with the new setup panel (only Ollama was run for real).
- A real Hermes install (protocol tested against a fake gateway).
- Chatterbox and the voice designer: install, model downloads, a designed voice end to end (the design job and
  endpoints are tested with the model faked). Fish Audio with a real key.
- A VRM avatar on a real GPU; the packaged exe on a clean Windows machine.
- Discord against a real server, and two Lumi-Nites talking.

## Next

- Compaction: summarise old history into the context instead of a sliding window
- Inno Setup installer, code signing, update check
- Multiple companions (profiles)
