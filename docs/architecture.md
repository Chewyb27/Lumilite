# Lumi-Nite architecture

One native process (Rust): a loopback API server (`tiny_http`, a thread per request, no async runtime) and a native
window (`wry`/`tao` -> WebView2) showing the UI. The UI is plain ES modules plus three.js -- no build step.

```
Lumi-Nite.exe
  window (WebView2)                         static/
    app.js        layout, chat, audio         mind_map.js   the mind map renderer (vendored)
    sessions.js   the conversations sidebar   room.js       floor, ring, lights, orbit camera, VRM avatar
    task_bubbles.js  progress bubbles         avatar_motion.js  procedural motion (no AI model)
    setup.js / settings.js / forms.js         palettes.js / api.js / headtrack.js
        |  HTTP, 127.0.0.1, X-LumiNite-Token
  src/server.rs (tiny_http)
    agent.rs ---- llm.rs (ureq) ----------> NIM | OpenAI-compatible | Ollama | LM Studio | llama.cpp
      |           \-- local_models.rs     find local servers, start Ollama, download a model
      |   \------ hermes.rs (tungstenite) -> Hermes dashboard (TUI gateway WebSocket)
      |-- persona.rs   prompt, thoughts, personality sheet, reflection
      |-- tools.rs --- approvals.rs         every tool call is approved first
      |      \-------- gitdrv.rs            git within the freedom level
      |      \-------- shots.rs             headless Edge over DevTools (tungstenite)
      |-- conversations.rs  the sessions: one file per conversation
      |-- mind_store.rs  memories, knowledge, journal, thoughts (JSON files)
      \-- events.rs      live feed for the mind map  <- mindviz.rs (nodes, meaning map)
    voice.rs + model_fetch.rs   voice setup (bundled uv), model downloads, the speech engine process
    tts.rs (engines/chatterbox_server.py | Fish Audio)   discord.rs (gateway client) + guard.rs
    keystore.rs -> Windows Credential Manager (Win32)    storage.rs + paths.rs (where things go)
```

The two voice engines (`engines/chatterbox_server.py`, `engines/voice_design.py`) are the only Python left: they
run PyTorch models, in private environments that `uv` installs into the voice folder. The app itself has no Python.

## A turn

`agent::run_turn`: the message arrives (`hear` event) -> `mind_store::recall` pulls related memories (a
`recall` event lights those stars) -> `persona::system_prompt` builds the persona + who is who (pronouns, what to call the user) + work rules + what is known +
the private-thought instruction -> the engine runs:

- **builtin**: stream from the model with tool schemas; a `ThoughtStream` strips the leading `<think>` block live so
  the thought never reaches the reply; each tool call goes `tools::call` -> gate (describe + hard refusals) ->
  `approvals::MANAGER.check` (may block on the user) -> run. Up to 24 tool rounds.
- **hermes**: connect (token scrape or password login + ws-ticket), wait for `gateway.ready`, send
  `client.capabilities {server_requests: true}`, `session.create`, optional `config.set model`, `prompt.submit`
  with the persona as a preamble. Hermes' `srq-approval` requests go through the same approval manager; `sudo`,
  `secret`, `vault.*` and `connection` requests are refused.

Then the thought is stored (and shown dim under the reply), the reply saved, and every N turns a background
reflection (`persona::evolve`) rewrites the personality sheet (guarded against shrinking a real
sheet) and writes a journal line.

The UI receives the turn as server-sent events (each written as its own HTTP chunk, flushed at once): `phase`
(reading / thinking / writing a tool call / replying, with the model and an estimate of the context size), `text`,
`thought`, `tool` (start and end, with an id and how long it took), `approval`, `done` (with stats), `error`. The chat
turns phases and tools into progress bubbles (`task_bubbles.js`, from Lumi); typical durations are kept by the app
in `<data>/task_times.json`.

## Conversations

`conversations.rs`: an index (`<data>/mind/conversations/index.json`) and one file of messages per conversation. A
turn writes to the conversation it started in. Each conversation remembers its folder; activating it restores that
folder as the workspace. Memories, notes, thoughts and the personality are shared: it is one companion.

## The top bar and the agent's state

`app.js` `setAgentState(kind, detail)` is the one place the UI says what the agent is doing: `idle`, `thinking`,
`working` (a tool is running), `waiting` (an approval is open), `replying`, `error`. It sets the dot and words beside
the name in the top bar and calls `room.setState`, which `avatar_motion.js` turns into a pose. There is no mood: the
avatar and the bar show the agent's state and nothing else.

## The avatar

`room.js` lights the scene (key, fill, two rim lights in the palette's colours, a pool of light and a contact shadow
on the floor), frames the avatar to the panel as the orbit camera's "home", and renders at full rate only while
something moves (voice, gestures, the camera, a ripple), otherwise at the idle rate from Settings.

`avatar_motion.js` moves the avatar without animation files or any AI model. Layers of springs: posture per agent
state, breathing, weight shifts with a bending knee, slow noise, saccades and blinks, idle habits and resting poses.
Hands use two-bone IK for poses and gestures. While the voice plays, beats found in its loudness (Lumi's onset rule)
give hand strokes and nods, the hands move between talking poses on beats and hold between them, and the words of
the clip (handed over by `app.js` with the clip's duration) schedule cues at the moment each word is said: wave,
shrug, hand to chest, open palm, nod, head shake, counting, wide and small gestures, a head tilt on questions. Mouth
shapes come from the voice's frequency bands. The head and eyes follow the orbiting camera within a neck's reach.
`body_collision.js` then keeps the arms out of the body for any VRM.

## Local models

`local_models.rs` looks for Ollama, LM Studio and llama.cpp's server at their usual loopback addresses, reads the
graphics card for a model suggestion, can start Ollama and download a model through Ollama's own API (progress is
polled by the UI), and turns the common local failures into plain words for `llm.rs`. For Ollama and llama.cpp the
model's hidden reasoning is switched off in the request. The guide for users is `docs/local_models.md`.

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
- **Uploads**: size-capped, saved under fixed names; avatars must be glTF binary.
- **Hermes**: Lumi-Nite never hands an agent credentials, sudo, vault codes or connections.

Residual risk, stated plainly: with `run_command` set to *allow*, a non-destructive-looking command can still do
anything the user's account can. That is why it defaults to *ask*.

## Data

Two folders, chosen at first-run setup (`paths.rs`, `storage.rs`; the choice is kept in the fixed
`%APPDATA%\LumiNite\locations.json`):

- data (default `%APPDATA%\LumiNite\`): `settings.json`, `mind\` (memories, knowledge, journal, thoughts,
  conversations, personality sheet and its undo, recall tally), `avatars\`, `voices\`, `uploads\`, `shots\`,
  `task_times.json`, `luminite.log`.
- voice (default `%LOCALAPPDATA%\LumiNite\components\`): `python\`, `chatterbox\`, `voicedesign\`, `cache\`,
  `models\{speech,design}\`, logs.

Plain files the user can read, back up or delete. Keys: Windows Credential Manager.

## Testing

`cargo test` (with `LUMINITE_FAKE_KEYRING=1`): settings, approvals (danger patterns, git levels on shell commands),
workspace locking, uploads' id sandbox and sniffing, the secret guard, thoughts, storage paths, conversation titles,
voice planning. `node tests/room_pose_test.mjs`: the relaxed pose on four body shapes. `tests/e2e_api.py` drives the
real server against `tests/fake_llm.py`: a turn with an approval, a refused git push, the mind map, reflection,
conversations.
