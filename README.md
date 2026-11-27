# Lumi-Nite

A coding companion with a personality of its own, as a small native Windows app.

You name your AI, choose its pronouns, colours, optional avatar and voice, and give it a modest place to start its
personality (or none: it grows one from what it actually says). Then it works in your repositories -- reading code,
making edits, running commands and using git -- under approvals you control. It can think with a model on your own
PC or one in the cloud.

<p align="center"><img src="assets/icon/icon-256.png" width="96" alt="Lumi-Nite's icon: a crescent moon holding a spark"></p>

## Get it running

**Install:** run `Lumi-Nite-Setup-<version>.exe` (about 17 MB). No admin rights, nothing else to install. The
installer asks where the app goes. First-run setup then asks **where your companion's data and the (optional, large)
voice files should go**, and walks through the rest; only the name and the brain are required.

**Pick a brain** (the last setup stage, or Settings → Brain & engine):

- **On this PC, free and private:** choose **Ollama**. Lumi-Nite starts it, suggests a model that fits your graphics
  card and downloads it with a progress bar. LM Studio and llama.cpp's server work too. Step by step:
  **[docs/local_models.md](docs/local_models.md)**.
- **In the cloud:** NVIDIA NIM with a free key (setup shows where to get one), or any OpenAI-compatible service.

Press **Test the connection**. Then choose the folder your AI works in from the top bar and say hi.

## What it does

- **Small and quick.** One Rust process (8 MB exe) and the WebView2 that is already part of Windows. The backend
  idles at about 17 MB of memory (the Python version it replaces used about 61 MB) and the window opens at once.
- **Characters.** Reina (red, white and black), Neri (light blue, teal and green), Ember (white, brown and orange),
  Evan (blue) and Vire (pale gold) come with it, each with their own personality, colours and voice (Reina, Neri and
  Ember with their 3D avatars too); setup asks which to start with, or lets you create your own. Each keeps their own
  memories, conversations, avatar, voice, model and workspace folder. Switch
  from the name in the top bar.
- **Updates from inside the app.** Settings → About → Check for updates (and a pill in the top bar when one is
  waiting): every push to main is built and published; installing keeps your data and reopens the app.
- **Side by side.** Conversations, chat, the avatar and a panel with the **mind map or the live code**: watch the
  file your AI is changing as it types, with the changed lines marked.
- **Answers start quickly.** It thinks at a bounded effort, shows its thinking as it streams, starts speaking at the
  first finished sentence, and on NVIDIA NIM hands a reply that hasn't started in 8 s to a backup model.
- **A Git window** (the Git button): changes, diffs, commits, history, branches, stashes, tags, remotes, clone --
  Lumi's git, for your repositories.
- **Conversations in a sidebar.** Start a new one, switch between them, rename (double-click), delete one or several.
  Each remembers the folder it worked in. ☰ in the top bar (or Ctrl+B) hides the sidebar.
- **Shows its work as it happens.** Every step of a reply is a bubble in the chat with a progress bar and a clock:
  the model reading your message or a tool's result, forming its thought, writing a tool call, running each tool.
  Finished steps keep the result, the time taken and the full output. Estimates come from your own past runs. Each
  reply ends with the model, the time, the tools used and the context size; every message shows when it was sent.
- **Works in your code, with your say-so.** Per-tool allow / ask / deny. An "ask" shows exactly what is about to
  happen (a real diff for file changes). "Always allow" is remembered for that exact command or file only.
  Destructive commands always ask and can never be remembered.
- **Git freedom levels.** Look only, commit, commit + branch, or commit + branch + push. Enforced on the git tools
  *and* on anything typed into a shell.
- **Sees its own work.** Attach images and text files in chat; the agent can take a screenshot of a local page or
  file it built and look at it.
- **Two engines.** A small built-in agent loop (default), or [Hermes Agent](https://github.com/NousResearch) driving
  the work while your AI stays themselves. Your approvals apply to both.
- **An avatar** (any VRM), lit like Lumi's. Drag to look around them, scroll to zoom, double-click to reset. They
  play premade animations at the right moments -- idle, thinking, a wave at a "hi", a shrug at a "maybe", a stretch
  now and then -- and breathe, blink, look at you and move their mouth with the voice on top. The animations are
  Mixamo FBX files (Lumi's are copied over if Lumi is on the PC; add your own in Settings → Avatar).
- **A personality that is its own**, a **mind map** of what it knows, **voice designed in words** (Chatterbox and
  Qwen3-TTS, installed into the folder you choose), **your memory in your hands**, **palettes**, and optional
  **Discord** (built in; nothing to install) -- as before.

## Where things are kept

- **Data** (settings; each character's memories, conversations, avatar and voice under `characters\`; animations; small): `%APPDATA%\LumiNite` unless you chose another folder.
- **Voice** (engines, a private Python, models; about 16 GB): `%LOCALAPPDATA%\LumiNite\components` unless you chose
  another folder.
- **Keys:** Windows Credential Manager only.

Settings → Storage shows both and moves them (with progress) if you pick new folders.

## Security, briefly

The local API binds to 127.0.0.1 and only answers the window that launched it (a per-launch token plus a Host check,
no CORS, a strict Content-Security-Policy). Keys and secret memories live in Windows Credential Manager, never in
files. The tools are locked to the workspace you pick and cannot write inside `.git`. See
[docs/architecture.md](docs/architecture.md#security).

## Build from source

Needs the Rust toolchain (`winget install Rustlang.Rustup`, with the MSVC build tools) and, for the installer,
Inno Setup 6.

```powershell
cargo run -- --serve        # development: prints a URL to open in a browser
build.bat                   # tests, release build, dist\Lumi-Nite\ and dist\Lumi-Nite-Setup-<version>.exe
```

## Publishing a new version

Double-click `publish.bat` (or run it in a terminal). It shows what changed, asks for a one-line message, commits,
pushes to main, then follows the GitHub build until the release is out (about 10-15 minutes). Lumi-Nite then offers
the update (Settings -> About -> Check for updates, or the Update button in the top bar).

```powershell
.\publish.bat -Message "Fix the mouth timing"   # no question asked
.\publish.bat -Rebuild                          # build what's on GitHub again, no new commit
.\publish.bat -Version 0.2.0                    # also set the version number
.\publish.bat -NoWait                           # push and don't wait for the build
```

Any push to main publishes a build the same way; `publish.bat` just does the steps and tells you when it's ready.

## Tests

```powershell
$env:LUMINITE_FAKE_KEYRING = "1"; cargo test
```

End to end against a scripted model: start `python tests\fake_llm.py --port 8099`, run the app with
`--serve` and a throwaway `LUMINITE_HOME`, then `python tests\e2e_api.py <app log> <workspace>`.

## Docs

- [docs/local_models.md](docs/local_models.md) -- running your AI on a local model, step by step
- [docs/architecture.md](docs/architecture.md) -- how it fits together, and the security model
- [HANDOFF.md](HANDOFF.md) -- the current state of the work, measurements, what is verified and what is not

## Legal

MIT licensed. Dependencies are permissive only. Where each part of the code comes from is recorded in
[THIRD_PARTY.md](THIRD_PARTY.md).
