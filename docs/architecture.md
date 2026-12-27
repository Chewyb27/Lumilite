# Lumilite architecture

One native process (Rust): a loopback API server (`tiny_http`, a thread per request, no async runtime) and a native
window (`wry`/`tao` -> WebView2) showing the UI. The UI is plain ES modules plus three.js -- no build step.

```
Lumilite.exe
  window (WebView2)                         static/
    app.js        layout, chat, audio         mind_map.js   the mind map renderer (vendored, capped at 30 fps)
    sessions.js   the conversations sidebar   room.js       floor, ring, Lumi's lights, orbit camera, VRM avatar
    task_bubbles.js  progress bubbles         avatar_anim.js  premade clips + procedural touches
    code_view.js  the live code panel         git_panel.js  the Git window
    setup.js / settings.js / forms.js         palettes.js / api.js
        |  HTTP, 127.0.0.1, X-LumiNite-Token
  src/server.rs (tiny_http)
    agent.rs ---- llm.rs (ureq) ----------> NIM | OpenAI-compatible | Ollama | LM Studio | llama.cpp
      |           \-- local_models.rs     find local servers, start Ollama, download a model
      |           \-- local_plan.rs       catalog + memory/speed estimate for Settings -> This PC (pure, tested)
      |           |-- local_server.rs     download, start and stop Lumilite's own llama-server
      |           \-- strata.rs           the optional Strata engine for Qwen4: install, start, stop, metrics
      |   \------ hermes.rs (tungstenite) -> Hermes dashboard (TUI gateway WebSocket)
      |-- persona.rs   prompt, thoughts, personality sheet, reflection
      |-- tools.rs --- approvals.rs         every tool call is approved first
      |      \-------- gitdrv.rs            git within the freedom level
      |-- git_ui.rs      the Git window: your own git (Lumi's agent_git.py, ported)
      |-- animations.rs  the avatar's FBX clips and their converted (baked) copies
      |      \-------- shots.rs             headless Edge over DevTools (tungstenite)
      |-- conversations.rs  the sessions: one file per conversation
      |-- mind_store.rs  memories, knowledge, journal, thoughts (JSON files)
      \-- events.rs      live feed for the mind map  <- mindviz.rs (nodes, meaning map)
    voice.rs + model_fetch.rs   voice setup (bundled uv), model downloads, the speech engine process
    zonos.rs   the voice copied from a clip: bin\zonos3\zonos3-server (ZONOS3-Mini, C++), on the processor
    tts.rs (engines/chatterbox_server.py | zonos.rs | Fish Audio)   discord.rs (gateway client) + guard.rs
    keystore.rs -> Windows Credential Manager (Win32)    storage.rs + paths.rs (where things go)
```

The two voice engines (`engines/chatterbox_server.py`, `engines/voice_design.py`) are the only Python left: they
run PyTorch models, in private environments that `uv` installs into the voice folder. The app itself has no Python.
The third, ZONOS3 (`src/zonos.rs`), is native: its server and tool ship in `bin\zonos3\` (built from a pinned commit by
`scripts/build_zonos3.ps1`) and only its model files are downloaded.

## A turn

**Context and compaction** (`agent.rs`): the window is `provider.context_window` (per persona; 0 = automatic: the
local model's `local.chat.ctx`, else 32K). Before each turn, if the system prompt + tool list + conversation would fill
75% of it, the older messages are summarized by the chat model into `<conversation>.summary.json` and the newest ~30%
of the window stays word for word; the model then reads the summary in place of those messages (the user's history is
untouched). It shows in the chat as a `compact_context` step. The chat's meter reads `GET /api/context`
(`{used, limit, summarized, compactable}`) and updates live from each round's `context_tokens`; its Compact button
(`POST /api/context/compact`) summarizes everything but the newest 4 messages. A tool result gets a share of the
window and says how to read on when it's cut (`result_max`, `tools::fit`). Within a turn, older tool results are cut
down once the request passes 80% of the window (or `agent.context_budget`, if smaller), the newest only when that isn't
enough. A request the model still refuses as too long is cut to 60% and sent once more (`shrink`). The meter counts the
project's notes and the to-do list too.

What stands beside a user's message (recalled memories, the project's notes, the to-do list) is kept in memory for the
conversation (`Beside`) and put back in the same place in later requests, so the last request is the start of the next
one and the provider can reuse it; the project's notes and the to-do list are sent again only when they changed. Work
the model did with tools is still shortened in later turns, so the start is shared up to there.

`agent::run_turn`: the message arrives (`hear` event) -> `mind_store::recall` pulls related memories, leaving out
those already in the prompt (every pinned memory and the newest 40 others are; a `recall` event lights those stars) -> `persona::system_prompt` builds the persona + who is who (pronouns, what to call the user) + work rules + what is known +
the private-thought instruction -> the engine runs:

- **builtin**: stream from the model with tool schemas; a `ThoughtStream` strips the leading `<think>` block live so
  the thought never reaches the reply; each tool call goes `tools::call` -> gate (describe + hard refusals) ->
  `approvals::MANAGER.check` (may block on the user) -> run. Up to `agent.max_rounds` (default 40) rounds; out of
  rounds, one last call asks for a summary. A round without a tool call ends the turn, unless `agent::stalled` says
  it stopped short (announced a step and didn't take it, claimed an edit no tool made, empty, or cut off by the
  output limit): then a bracketed `[Lumilite: ...]` user message nudges it on (at most 3 per turn, never twice in a
  row; it may answer just DONE, which is swallowed). Older tool results are cut down past `agent.context_budget`
  tokens (default 60k). Earlier replies go back to the model with a `[tools used for this reply: ...]` note.
  `llm.rs` races backups on NIM: past `first_token_s` the next model is asked too and the first to start answers.
  Text-form tool calls (GLM, Qwen `<tool_call>`, Nemotron `<TOOLCALL>`, Mistral `[TOOL_CALLS]`) are parsed.
- **hermes**: connect (token scrape or password login + ws-ticket), wait for `gateway.ready`, send
  `client.capabilities {server_requests: true}`, `session.create`, optional `config.set model`, `prompt.submit`
  with the persona as a preamble. Hermes' `srq-approval` requests go through the same approval manager; `sudo`,
  `secret`, `vault.*` and `connection` requests are refused.

Then the thought is stored (and shown dim under the reply), the reply saved, and every N turns a reflection falls due.
`reflect.rs` runs it once it has been quiet for 45 s (a model on this PC answers one request at a time); a new message
cuts it short and it waits for the next quiet spell, also across a restart (`mind\reflect.json`). It
(`persona::evolve`) rewrites the personality sheet (guarded against shrinking a real
sheet) and writes a journal line.

The UI receives the turn as server-sent events (each written as its own HTTP chunk, flushed at once): `phase`
(reading / thinking / writing a tool call / replying, with the model and an estimate of the context size), `text`,
`thought`, `tool` (start and end, with an id and how long it took), `approval`, `done` (with stats), `error`. The chat
turns phases and tools into progress bubbles (`task_bubbles.js`, from Lumi); typical durations are kept by the app
in `<data>/task_times.json`.

## Conversations

`conversations.rs`: an index (`<data>/mind/conversations/index.json`) and one file of messages per conversation. A
turn writes to the conversation it started in.

**Turns in the background** (`turns.rs`): a turn belongs to the character and conversation it started in and runs on
its own thread, pinned to that character (`paths::pin_character`: everything that reads `paths::active_character()`
on that thread -- settings, the mind, conversations -- reads hers, whoever the window shows) and to its folder. Its
events go into the turn's log; `POST /api/chat` and `GET /api/turns/<id>/stream?from=N` stream that log (what has
happened so far, a `live` marker, then each event as it comes). So switching conversations or characters mid-turn
only stops the window following: the turn carries on, and coming back replays it and follows it live again (the
voice and the avatar react only to what happens after `live`). One turn per conversation; turns in different
conversations, or of different characters, run side by side, each with its own Stop (`POST /api/chat/stop {turn}`)
and its own approvals (each request carries its turn and goes into that turn's log). `GET /api/turns` lists them; the
window polls it to keep the sidebar's dots and the character menu current and to say when one elsewhere finishes or
is waiting for an OK. Each conversation remembers its folder; activating it restores that
folder as the workspace. Memories, notes, thoughts and the personality are shared: it is one companion.

## The top bar and the agent's state

`app.js` `setAgentState(kind, detail)` is the one place the UI says what the agent is doing: `idle`, `thinking`,
`working` (a tool is running), `waiting` (an approval is open), `replying`, `error`. It sets the dot and words beside
the name in the top bar and calls `room.setState`, which `avatar_anim.js` turns into a clip (thinking, idle). There is no mood: the
avatar and the bar show the agent's state and nothing else.

## Characters

`characters.rs`: each character has `<data>\characters\<id>\` (mind\, avatars\, voices\, character.json). Her own
settings (`CHAR_KEYS`: name, pronouns, personality seed, palette, avatar, tagline; and voice reference / design prompt
/ Fish id) live in character.json and are laid over the shared settings.json by `settings::load`; `settings::update`
sends them back to her file. `paths::mind_dir()` and `paths::char_sub()` follow the active character
(`<data>\active_character`). Six presets (Reina, Neri, Ember, Rowan, Evan, Vire) are made once each (`characters_made`, so an
existing install gains a new preset once); their voices are `assets\voices\<id>.wav` where one has been designed, and
Reina, Neri, Ember and Rowan wear `assets\avatars\<id>.vrm` from the start (Rowan has no voice sample yet; Evan and Vire
have only their description so far).
A preset character with no voice or avatar of her own is given hers at startup; one the user chose is never replaced.
Her workspace folder and recent list are hers like her model (`CHAR_KEYS` + `SHARED_DEFAULTS`). Ember was Mika until
2026-11-28: `migrate_mika` moves that folder over once, and the general "Ember" palette became "Cinder" in the same pass.
The avatars are made with `scripts/pack_avatar.py` (normal maps to 2K, meta: redistribution allowed, neutral names). Setup's Name stage shows the presets as cards plus "Create your own",
which makes a blank character (removed again if a preset is picked while it is still unnamed). An install from before characters is moved into a character named after it. Switching
(`POST /api/characters/<id>/activate`, fine mid-turn: see Turns in the background) reloads the window. Deleting moves the folder to
`characters\.deleted`.

## Updates

There are three editions, public, personal and the Pi's, built from the same source and each updating to its own releases:
[editions.md](editions.md).

`update.rs` + `.github/workflows/release.yml`: see the module header.

## The window

Left to right: conversations, chat, the avatar's room, and a panel that shows the mind map or the code (Mind | Code
above it). The chat and the room sit side by side because both are tall. Drag bars between them; the top bar's
All / Chat / Panel choose what shows.
Its Character button switches the avatar's room off and on (settings `ui.room_open`): off, the space goes to the panel
(in the Chat view, to the chat), the render loop stops, and an avatar not yet loaded waits until the room is shown.

## The model, its thinking, and speed

`llm.rs` sends a bounded `reasoning_effort` (Settings -> Brain; "low" for short messages; off by default for local
servers). GLM 5.3 Flash on NIM thinks at "max" when the field is absent. The model's reasoning (`reasoning_content`)
streams to the chat as a thinking block (`reasoning` events) and is saved with the reply. Models that reason in
their own template (GLM, DeepSeek, Qwen3, Kimi...) don't get the prompted `<think>` thought, which breaks them.
GLM's text-form tool calls (`<tool_call>name<arg_key>...`) are parsed as real calls and never shown or spoken.

On NIM a reply that hasn't started within `first_token_s` (60 s; 8 s before 2026-11-28) is handed to the next of `fallback_models`
(Lumi's: Nemotron Ultra, Muse Glimmer, Mistral Large 4), and the slow or rate-limited model is asked last for two
minutes. The request runs on a helper thread so the deadline also covers a provider sitting on the request. Measured
2026-11-24: GLM's first byte took 29-60 s (Python requests saw the same: NIM's queue); with the fallback the first
word came at 9 s, and 1.4-2 s on the next turns. `Lumilite.exe --bench-llm` prints those timings. Streams ask for
no compression. The recalled memories go in their own message just before the new one, so the system prompt and
history stay the same between turns (prefix caching). So does a standing fact saved during a conversation: the prompt
keeps the facts the conversation opened with (`split_facts` in agent.rs), or one `remember` had a local model read the
whole chat again (12,000 tokens: 10 s). A fact that is deleted or reworded does make the prompt afresh.

The reply is spoken a sentence at a time as it streams in (app.js `speechFeeder`), not after the turn. The queue is
`speech_queue.js`: a clip that fails is asked for once more, then left out; three in a row and the rest is dropped.

## The code panel

While the model writes a write_file or edit_file call, `agent.rs` (`LiveCode`) reads the arguments as they stream
(`partial_json_str`) and sends `code` events: `open` (the file before), `live` (what's written so far), `done` /
`read` (the file now). `code_view.js` shows it with the changed lines marked; files touched stay as tabs.

## The Git window

`git_ui.rs`: one endpoint, `POST /api/gitui {action, repo, ...}`, for changes, history, branches, stashes, tags,
remotes and repositories. This is the user acting, so the companion's git level doesn't apply; destructive actions
are confirmed in the window. Failures that have a known way out come back with `recovery` buttons. A repository must
be the workspace, a recent workspace, or one added in the window.

## The avatar

`room.js` lights the scene as Lumi's basic room does (a white key of strength pi from (1, 1, 1), a 0.6 ambient, a
white/dark-grey hemisphere fill), frames the avatar to the panel as the orbit camera's "home", and renders at full
rate only while something moves, otherwise at the idle rate from Settings. Removing an avatar frees its geometry,
materials and textures (`VRMUtils.deepDispose`), and app.js loads the avatar again only when the file changes
(settings `avatar.rev`): reloading it on every settings save used to pile textures up into gigabytes.

`avatar_anim.js` plays premade clips: Mixamo FBX files in `<data>\animations` (`animations.rs`; copied once from
Lumi's `C:\Lumi\avatar\animations` when that exists). Each FBX is converted once to a clip for the normalized
humanoid bones (three-vrm's Mixamo retarget, as Lumi does it) and the server keeps the result (`baked\*.json`), so
later launches never parse an FBX. Idle loops (another idle now and then), thinking/working plays the thinking clip,
a quiet spell brings a stretch or a yawn. On top:
breathing, blinking, head and eyes following the camera, mouth shapes from the voice's frequency bands, nods on
stressed syllables, a smile when a reply is done. Without clips the arms rest at the sides.

`body_layers.js` adds Lumi's own hands, gestures and joint limits, with or without clips: fingers that rest curled and
open as the hand moves, a wave for a greeting in what is about to be said, a nod for a yes, a shake of the head for a
no, a shrug for a "maybe", and every joint held to a person's range. `hand_pose.js`, `gestures.js` and
`joint_limits.js` are copies of Lumi's files: change them in Lumi, then
`python scripts/sync_lumi_motion.py <Lumi's repository> --ref <commit>` (without arguments it checks the copies against
`scripts/shared_motion.json`). Each frame first takes off what the layers added last time, then poses clip, breathing
and head, hands, gestures, limits, the arms' clearance of the outfit, and last the face and eyes. `setEmbodiment` is
where Lumi's body control plugs in, between the gestures and the limits.

## Local models

`local_models.rs` looks for Ollama, LM Studio and llama.cpp's server at their usual loopback addresses, reads the
graphics card for a model suggestion, can start Ollama and download a model through Ollama's own API (progress is
polled by the UI), and turns the common local failures into plain words for `llm.rs`. For Ollama and llama.cpp the
model's hidden reasoning is switched off in the request. The guide for users is `docs/local_models.md`.

### The model Lumilite runs itself (Settings -> This PC)

`local_plan.rs` holds the catalog (Bonsai 2.5 27B, Qwen3.6 35B-A3B, Qwen3.5 9B/4B) with figures fitted to
`llama-fit-params` dry runs: weights on the card and in memory, KiB of cache per token at f16 (x0.531 for q8_0,
x0.281 for q4_0), a fixed recurrent state, compute buffers, and for offloading the MiB moved per expert layer or layer.
`plan()` adds what other programs use now (nvidia-smi's used figure, Windows' available memory) minus Lumilite's own
engines, against limits of card - margin (400 MB) and memory - 3 GB, and returns the bars, per-option fit with the
reason, and slider limits. Speed is bytes read per token / bandwidth (card table by name; RAM from speed x channels),
with efficiencies fitted to measured runs, shown only as words and bars. `local_server.rs` downloads Prism ML's
llama.cpp build (pinned tag + SHA-256; CUDA 13 for drivers 580+, 12.4 for 552+, else CPU) and the model through
`model_fetch`, starts llama-server on a random loopback port in a kill-on-close job object, and re-checks the real
hardware before every start (`LUMINITE_FAKE_HW` only changes what Settings shows, for testing). Provider kind
`local` resolves to that server in `llm::from_settings`. At launch `autostart()` starts the model, then the voice on
the device the setup says (`voice::start_service` reads `local.speech.device`).

## The mind map

`static/mind_map.js` is a vendored renderer (see THIRD_PARTY.md) with a handful of marked edits (module names,
palette injection, `destroy()`, a guard for a brand-new companion). It is fed by three polls:

- `/api/mind/nodes` (every 15 s, and after each turn): memories, knowledge, journal days and thoughts as stars;
  positions from the meaning map (TF-IDF similarity -> links -> 3D force layout, distance = importance);
  constellations named by their shared words (no model call); traits from
  the personality sheet on the core sphere; the app's modules as process crystals; the services (model, voice, Hermes,
  Discord) around them.
- `/api/mind/graph` (every 5 s): whether the server is answering. The core takes the palette's colour.
- `/api/mind/events` (every 1 s): `hear`, `recall`, `form`, `thought`, `tool`, `stream`, `speak`, `svc` (every
  outbound HTTP call, emitted by net.rs), `agent`. Events never carry what anyone said.

## Security

The API can touch the user's files, so it is locked to its own window:

- **Loopback + random port.** The server binds 127.0.0.1 only.
- **Per-launch token.** `server.TOKEN` (32 random bytes) is handed to the window in the URL fragment (never sent over
  the network, removed from the address bar on load) and required as `X-LumiNite-Token` on every `/api` call. A web page
  elsewhere cannot read it, and the custom header forces a CORS preflight that this server never approves.
- **Host check** against DNS rebinding: only `127.0.0.1:<port>` / `localhost:<port>`.
- **CSP**: `script-src 'self'` plus the exact sha256 of the import map; no eval, no framing, no plugins. Chat Markdown
  goes through DOMPurify.
- **Secrets**: keys go in through `/api/keys` and never come back; they live in Windows Credential Manager (generic
  credentials "<name>@LumiNite", read and written through Win32; no plaintext fallback). `settings.update` refuses anything key-shaped. The NIM key is only ever sent to
  `*.nvidia.com`, the custom key only to its endpoint, local servers get none. Memories marked secret keep their text
  in the credential store too.
- **Tools**: every path resolves inside the workspace (symlinks and `..` included) and nothing writes inside `.git`.
  Commands run with no stdin, no window, a timeout, and `GIT_TERMINAL_PROMPT=0`.
- **Approvals**: hard refusals first (git beyond the level, also when typed into a shell), then destructive patterns
  that always ask and are never remembered, then the per-tool policy, then exact-match "always allow" keys. An
  unanswered approval denies after 10 minutes.
- **Discord**: no tools, no workspace, no private history, no secret memories in the prompt; every outgoing message
  passes `guard.check` (stored keys, credential patterns, secret memories verbatim or as a 5-word run), which redacts
  or blocks, and blocks if the check itself fails. Bot-to-bot replies are capped per channel.
- **Web search** (`websearch.rs`, built-in engine only): the query goes to DuckDuckGo's HTML results page by form POST,
  only after `guard::check` finds no stored key or secret memory in it (otherwise it is refused, not redacted). Results
  are handed to the model as titles, links and snippets, labelled as information, not instructions. Approval default:
  allow (Settings -> Approvals can make it ask or deny).
- **Reading pages** (`read_page`, `websearch::fetch`): public http(s) only. Every hop is checked -- the host must resolve
  only to public addresses (no loopback, private, link-local, CGNAT or reserved ranges), and redirects are followed by
  hand (at most 5) so a public page can't bounce into the local network. 5 MB cap, no binaries; the text comes in
  12,000-character parts labelled as web content. An address carrying a key or secret memory is refused.
- **Uploads**: size-capped, saved under fixed names; avatars must be glTF binary.
- **Hermes**: Lumilite never hands an agent credentials, sudo, vault codes or connections.

Residual risk, stated plainly: with `run_command` set to *allow*, a non-destructive-looking command can still do
anything the user's account can. That is why it defaults to *ask*.

## Data

Two folders, chosen at first-run setup (`paths.rs`, `storage.rs`; the choice is kept in the fixed
`%APPDATA%\LumiNite\locations.json`):

- data (default `%APPDATA%\LumiNite\`): `settings.json`, `mind\` (memories, knowledge, journal, thoughts,
  conversations, personality sheet and its undo, recall tally), `avatars\`, `voices\`, `uploads\`, `shots\`,
  `task_times.json`, `lumilite.log`.
- voice (default `%LOCALAPPDATA%\LumiNite\components\`): `python\`, `chatterbox\`, `voicedesign\`, `cache\`,
  `models\{speech,design}\`, `zonos3\` (ZONOS3 model files and its log), logs.

Plain files the user can read, back up or delete. Keys: Windows Credential Manager.

## Testing

`cargo test` (with `LUMINITE_FAKE_KEYRING=1`): settings, approvals (danger patterns, git levels on shell commands),
workspace locking, uploads' id sandbox and sniffing, the secret guard, thoughts, storage paths, conversation titles,
voice planning. `tests/e2e_api.py` drives the
real server against `tests/fake_llm.py`: a turn with an approval, a refused git push, the mind map, reflection,
conversations. `python tests/e2e_context.py` starts its own server and scripted model and checks what the model is really
sent. `node --test "tests/js/*.test.mjs"` covers the speech queue and the avatar's hands and gestures.
