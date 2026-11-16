# Lumi-Nite

A coding agent with a personality of its own, as a native Windows desktop app.

You name your AI, choose its pronouns, colours, optional avatar and voice, and give it a modest place to start its
personality (or none: it grows one from what it actually says). Then it works in your repositories -- reading code,
making edits, running commands and using git -- under approvals you control. It can think with a model on your own
PC or one in the cloud.

## Get it running

**Install:** run `Lumi-Nite-Setup-<version>.exe`. No admin rights, no Python needed. First-run setup walks through
five stages; only the name and the brain are required.

**Pick a brain** (the last setup stage, or Settings → Brain & engine):

- **On this PC, free and private:** choose **Ollama**. Lumi-Nite starts it, suggests a model that fits your graphics
  card and downloads it with a progress bar. LM Studio and llama.cpp's server work too. The step-by-step guide,
  model sizes and fixes for common problems are in **[docs/local_models.md](docs/local_models.md)**.
- **In the cloud:** NVIDIA NIM with a free key (setup shows where to get one), or any OpenAI-compatible service.

Press **Test the connection**. Then choose the folder your AI works in from the top bar and say hi.

## What it does

- **Works in your code, with your say-so.** Per-tool allow / ask / deny. An "ask" shows exactly what is about to
  happen (a real diff for file changes). "Always allow" is remembered for that exact command or file only.
  Destructive commands always ask and can never be remembered.
- **Git freedom levels.** Look only, commit, commit + branch, or commit + branch + push. Enforced on the git tools
  *and* on anything typed into a shell.
- **Sees its own work.** Attach images and text files in chat; the agent can take a screenshot of a local page or file
  it built and look at it.
- **Two engines.** A small built-in agent loop (default, nothing to install), or
  [Hermes Agent](https://github.com/NousResearch) driving the work while your AI stays themselves. Your approvals
  apply to both.
- **A personality that is its own.** A private one-line thought before each reply (shown dim, never spoken), and a
  personality sheet that grows from what your AI actually says: bounded, readable, editable, undoable.
- **Pronouns, both ways.** Choose your AI's pronouns, what they call you, and your own. Nothing is assumed.
- **An avatar that shows what is happening.** Load any VRM. It stands relaxed while idle, puts a hand to its chin while
  thinking, looks down at the work while a tool runs, turns to you when it needs your approval, and nods when done.
- **A mind map** of what your AI knows: memories as constellations, personality traits on the core, the app's own
  modules lighting up as they work, recalls and tool calls flying in and out live.
- **Voice, optional, designed in words.** Describe the voice ("calm and low, unhurried"); Qwen3-TTS VoiceDesign
  renders one sample and Chatterbox speaks every reply in it. Set up inside the app. Text-only is first-class.
- **Your memory, your hands.** Read, edit, pin, delete and mark-secret every memory, note and journal day.
- **Palettes.** Presets plus your own; one palette colours every panel, the room and the mind map.
- **Discord, optional.** Your AI can sit in a server with no tools, no files and no secrets on that side.

## The window

The top bar shows, left to right: your AI's name and what it is doing right now; the **folder** it works in and the
git branch; the **model** it thinks with; how far it may go with **git**; what the window shows (chat, mind map or
both); and Settings. Each one is a button that opens the place to change it.

## Security, briefly

The local API binds to 127.0.0.1 and only answers the window that launched it (a per-launch token plus a Host check,
no CORS, a strict Content-Security-Policy). Keys and secret memories live in Windows Credential Manager, never in
files. The tools are locked to the workspace you pick and cannot write inside `.git`. See
[docs/architecture.md](docs/architecture.md#security).

## Run from source

```bash
pip install -r requirements.txt
python -m luminite.main
```

Development in a normal browser: `python -m luminite.main --serve` (prints a one-time URL).

## Build the installer

```powershell
build.bat
```

Runs the tests, then produces `dist\Lumi-Nite-Setup-<version>.exe` (needs Inno Setup 6).

## Tests

```bash
pip install -r requirements-dev.txt
python -m pytest -q
```

They run offline: a scripted fake model (`tests/fake_llm.py`), a fake Hermes gateway and a fake Ollama stand in for
the network.

## Docs

- [docs/local_models.md](docs/local_models.md) -- running your AI on a local model, step by step
- [docs/architecture.md](docs/architecture.md) -- how it fits together, and the security model
- [docs/roadmap.md](docs/roadmap.md) -- what is built, what is verified, what is next

## Legal

MIT licensed. Dependencies are permissive only. Where each part of the code comes from is recorded in
[THIRD_PARTY.md](THIRD_PARTY.md).
