# Lumi-Nite

A small, distributable coding companion -- a lightweight [Lumi](https://github.com/Chewyb27/Lumi) that runs natively
on Windows as a desktop app.

Lumi-Nite is personality-first: you give her a name, colours, an optional avatar and voice, a modest place to start
her personality (or none -- Lumi grew her own), and a key for her brain. Then she works in your repositories --
reading code, making edits, running commands and using git -- under approvals you control. Her mind map is the main
display, and it is Lumi's own: the same renderer, the same meaning, fed by the same kind of live events.

## Highlights

- **Native Windows app** -- a real window (pywebview / WebView2), not a browser tab. One process, no admin rights.
- **Lumi's mind map** -- her memories as constellations around her core, her traits on the core sphere, her own
  modules as crystals that light up as they work, services on the outer ring, recalls and tool calls flying in and
  out live. Next to it, Lumi's no-environment room: the circular floor grid and the audio-visualizer ring.
- **Bring your own brain** -- NVIDIA NIM by default (your free key), any OpenAI-compatible endpoint, Ollama or
  llama.cpp. Each key only ever goes to its own provider.
- **Two engines** -- a small built-in agent loop (default, nothing to install), or [Hermes Agent](https://github.com/NousResearch)
  driving the work while she stays herself. Your approvals apply to both.
- **Approvals that mean it** -- per-tool allow / ask / deny; an "ask" shows exactly what she wants to do (a real diff
  for file changes); "always allow" is remembered for that exact command or file only; destructive commands always
  ask and can never be remembered.
- **Git freedom levels** -- look only, commit, commit + branch, commit + branch + push. Enforced on her git tools *and*
  on anything she types into a shell.
- **She is Lumi-shaped** -- Lumi's persona, her private one-line thought before each reply (shown dim, never spoken),
  her mood model, and her personality sheet that grows from what she actually says (bounded, readable, editable,
  undoable).
- **Palettes** -- presets plus your own; one palette colours the mind map, the room and every panel.
- **Staged setup** -- name & colours -> avatar -> voice -> personality -> keys, back and forth freely.
- **Voice, optional** -- Chatterbox (MIT code and weights) cloned from a sample you choose; Fish Audio as an opt-in,
  clearly labelled non-commercial. Text-only is first-class.
- **Your memory, your hands** -- read, edit, pin, delete and mark-secret every memory, note and journal day.
- **Discord, optional** -- she can join a server and chat with other people's Lumis, with no tools, no files and no
  secrets on that side, and an outbound check on every message.

## Security, briefly

The local API binds to 127.0.0.1 and only answers the window that launched it (a per-launch token plus a Host check,
no CORS, a strict Content-Security-Policy). Keys and secret memories live in Windows Credential Manager, never in
files. Her tools are locked to the workspace you pick and cannot write inside `.git`. See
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
