# Lumilite

<p align="center"><img src="assets/icon/icon-256.png" width="96" alt="Lumilite's icon: a crescent moon holding a spark"></p>

An AI coding assistant for Windows that works in your own projects: it reads code, makes edits, runs commands and
uses git, with you approving what it does. It can run on a model on your own PC (free, private, offline) or a cloud
model.

## Why Lumilite

**Personas for different jobs.** Create as many personas as you like, each set up to help you in its own way. Every
persona has its **own model, knowledge, memories, conversations and project folder**, so a careful code reviewer on
a big cloud model and a quick helper on a small local one never mix. A few ready-made personas come with it, or you
can start from scratch. Switch between them from the top bar.

**You always see what's happening.** Everything streams to the chat as it happens: the model's thinking, each tool
it calls, the commands it runs and their output, and the reply. Each step shows a progress bar and how long it's
taken, and a side panel can show the file being edited live, with the changed lines marked. You're never left
watching a spinner and wondering whether it's stuck.

**An avatar for each persona.** Every persona can have an animated VRM avatar that speaks — like having your own
Jarvis running locally on your PC — so you can run it in the background or on a second monitor getting regular
updates through speech.

**A mind map of what each persona knows.** The mind map shows the current state of each persona's knowledge and
memory bank, plus the individual processes running at that moment — so you can watch exactly what the app's code is
doing, not just read about it.

## Install

1. Download `Lumilite-Setup-<version>.exe` from the
   [latest release](https://github.com/Chewyb27/Lumilite/releases/latest) and run it. No administrator rights are
   needed. Windows 10 or 11, 64-bit.
2. First-run setup asks where to keep your data, which persona to start with, and which model to use.
3. Choose the folder to work in from the top bar and say hi.

Lumilite updates itself: when a new version is out, an **Update** button appears in the top bar (or use
Settings → About → Check for updates). Your data is kept.

## Choosing a model

- **Run one on this PC (Settings → This PC).** Pick a model and press Download, then Start. Lumilite shows how much
  graphics memory and RAM the setup will use before you commit, and greys out anything that won't fit. Models
  included today: Bonsai 2.5 27B, Qwen3.6 35B-A3B, Qwen3.5 9B and Qwen3.5 4B. More will be added.
- **Bring your own local model** with [Ollama](https://ollama.com), [LM Studio](https://lmstudio.ai) or a
  [llama.cpp](https://github.com/ggml-org/llama.cpp) server. Step by step: [docs/local_models.md](docs/local_models.md).
- **Use a cloud model:** NVIDIA NIM (free key; setup shows where to get one) or any OpenAI-compatible service, with
  your own key.

### PC requirements for local models

| | Graphics card memory (VRAM) | System memory (RAM) |
| --- | --- | --- |
| **Recommended** | 12 GB | 32 GB |
| **Minimum** | 8 GB | 16 GB |

Tested on an NVIDIA RTX 3060 Ti with 32 GB of DDR4 memory. Cloud models have no special requirements.

## What else it does

- **Approvals you control.** Each tool can be allowed, asked about or denied. When it asks, you see exactly what is
  about to happen, with a real diff for file changes. Destructive commands always ask. Git has four levels, from
  "look only" up to "commit, branch and push", and they apply to anything typed into a shell too.
- **Stays in your project.** Its file tools are locked to the folder you choose and can't write inside `.git`.
- **Searches the web and reads pages** (DuckDuckGo, no key needed): it finds documentation, error messages and
  library versions, then reads the pages themselves as clean text, long ones in parts. It can't open addresses on your
  PC or local network. You can set either to ask first, or turn them off, in Settings → Approvals.
- **Uses tools in other programs (MCP).** Settings → Connections links it to any MCP server on your PC, with
  Unreal Engine 5.9's editor tools one click away: [docs/mcp.md](docs/mcp.md). Each tool goes through the same
  approvals as the built-in ones.
- **Sees its own work.** Attach images and text files in the chat, and it can screenshot a page it built to check it.
- **A Git window** for changes, diffs, commits, history, branches, stashes and remotes.
- **Conversations in a sidebar** that you can rename, switch between and delete. Each remembers its folder.
- **A context bar** above the message box shows how much of the model's context the conversation fills. Long
  conversations are compacted automatically before they run out (older messages are summarized for the model and
  stay visible to you), or press **Compact** yourself. Set your model's real limit in Settings → Brain.
- **Optional extras:** a voice you design by describing it in words (runs on your PC), a 3D avatar (any VRM model),
  a map of what each persona knows and remembers, colour palettes, and Discord.

## Your data

- **Data** (settings, and each persona's memories and conversations): `%APPDATA%\LumiNite` unless you chose another
  folder during setup.
- **Voice engines and models** (large; only if you turn them on): `%LOCALAPPDATA%\LumiNite\components` unless you
  chose another folder.
- **Keys** are kept in Windows Credential Manager, never in files.

Settings → Storage shows both folders and can move them. Nothing is sent anywhere except to the model provider you
choose and, when your AI searches the web, the search words it writes to DuckDuckGo and requests for the pages it reads (a search or address containing one of
your keys or secret memories is never sent). With a local model and web search turned off, everything stays on your PC.

## More

- [docs/local_models.md](docs/local_models.md): running a model on your own PC
- [docs/architecture.md](docs/architecture.md): how it works, including the security model

## Licence

MIT. Third-party parts and their licences are listed in [THIRD_PARTY.md](THIRD_PARTY.md).
