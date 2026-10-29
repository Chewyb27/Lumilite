# Lumi-Nite

A small, distributable coding companion -- a lightweight [Lumi](https://github.com/Chewyb27/Lumi) that runs natively
on Windows as a desktop app.

Lumi-Nite is personality-first. You give your Lumi a name and pronouns (any gender -- or none), tell them what to
call you, pick colours, optionally add an avatar, describe a voice in words, give a modest place to start their
personality (or none -- Lumi grew one from scratch), and add a key for their brain. Then they work in your
repositories -- reading code, making edits, running commands and using git -- under approvals you control. The mind
map is the main display, and it is Lumi's own: the same renderer, the same meaning, fed by the same kind of live
events.

## Highlights

- **Native Windows app** -- a real window (pywebview / WebView2), not a browser tab. One process, no admin rights.
- **Lumi's mind map** -- memories as constellations around the core, personality traits on the core sphere, the app's
  own modules as crystals that light up as they work, services on the outer ring, recalls and tool calls flying in and
  out live. Next to it, Lumi's no-environment room: the circular floor grid and the audio-visualizer ring.
- **Bring your own brain** -- NVIDIA NIM by default (your free key), any OpenAI-compatible endpoint, Ollama or
  llama.cpp. Each key only ever goes to its own provider.
- **Two engines** -- a small built-in agent loop (default, nothing to install), or [Hermes Agent](https://github.com/NousResearch)
  driving the work while your Lumi stays themselves. Your approvals apply to both.
- **Approvals that mean it** -- per-tool allow / ask / deny; an "ask" shows exactly what your Lumi wants to do (a real diff
  for file changes); "always allow" is remembered for that exact command or file only; destructive commands always
  ask and can never be remembered.
- **Git freedom levels** -- look only, commit, commit + branch, commit + branch + push. Enforced on the git tools *and*
  on anything typed into a shell.
- **Lumi-shaped** -- Lumi's persona, the private one-line thought before each reply (shown dim, never spoken), the mood
  model, and a personality sheet that grows from what your Lumi actually says (bounded, readable, editable, undoable).
- **Pronouns, both ways** -- choose your Lumi's pronouns (she/her, he/him, they/them or your own), what they call you,
  and your own pronouns. Nothing is assumed: with no pronouns given, they use your name or they/them.
- **Palettes** -- presets plus your own; one palette colours the mind map, the room and every panel.
- **Staged setup** -- name, pronouns & colours -> avatar -> voice -> personality -> keys, back and forth freely.
- **Voice, optional, designed in words** -- describe the voice ("calm and low, unhurried, slight Irish lilt");
  Qwen3-TTS VoiceDesign (Apache-2.0) renders one sample from that description, and Chatterbox (MIT) speaks every reply
  in it, so it stays consistent. No recordings of anyone. Fish Audio is an opt-in, clearly labelled non-commercial.
  Text-only is first-class.
- **Your memory, your hands** -- read, edit, pin, delete and mark-secret every memory, note and journal day.
- **Discord, optional** -- your Lumi can join a server and chat with other people's Lumis, with no tools, no files and no
  secrets (or your name) on that side, and an outbound check on every message.

## Security, briefly

The local API binds to 127.0.0.1 and only answers the window that launched it (a per-launch token plus a Host check,
no CORS, a strict Content-Security-Policy). Keys and secret memories live in Windows Credential Manager, never in
files. The tools are locked to the workspace you pick and cannot write inside `.git`. See
[docs/architecture.md](docs/architecture.md#security).

## Run it

```bash
pip install -r requirements.txt
python -m luminite.main
```

Development in a normal browser: `python -m luminite.main --serve` (prints a one-time URL).

## Build a Windows bundle

```powershell
build.bat
```

Runs the tests, then produces `dist\Lumi-Nite\Lumi-Nite.exe` (a portable folder -- zip it to share).

## Tests

```bash
pip install -r requirements-dev.txt
python -m pytest -q
```

They run offline: a scripted fake model (`tests/fake_llm.py`) and a fake Hermes gateway stand in for the network.

## Legal

MIT licensed. Dependencies are permissive only, nothing from Riko is used, and the provenance check is recorded in
[THIRD_PARTY.md](THIRD_PARTY.md).

## Docs

- [docs/architecture.md](docs/architecture.md) -- how it fits together, and the security model
- [docs/roadmap.md](docs/roadmap.md) -- what is built, what is verified, what is next

## Credits

Lumi-Nite is a sibling of Lumi by Chewyb27. The mind map renderer, the room's grid and visualizer, the persona,
private thoughts, mood model, personality sheet and Hermes protocol come from Lumi's own code.
