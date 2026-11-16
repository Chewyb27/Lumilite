# Lumi-Nite architecture

One Python process: a loopback API server (FastAPI on uvicorn, in a thread) and a native window (pywebview ->
WebView2) showing the UI. The UI is plain ES modules plus three.js -- no build step.

```
Lumi-Nite.exe
  window (WebView2)                         static/
    app.js        layout, chat, audio         mind_map.js   the mind map renderer (vendored)
    setup.js      the five stages             room.js       floor grid, visualizer ring, lights, VRM avatar
                                              avatar_motion.js  how the avatar moves, per agent state
    headtrack.js  camera -> head position for the room's parallax (headtrack_worker.js finds the face; opt-in, local)
    settings.js   tabs                        palettes.js   one palette -> CSS, room, mind map
    forms.js      shared by both              api.js        token + fetch/SSE helpers
        |  HTTP, 127.0.0.1, X-LumiNite-Token
  server.py  (FastAPI)
    agent.py ---- llm.py ------------------> NIM | OpenAI-compatible | Ollama | LM Studio | llama.cpp
      |           \-- local_models.py     find local servers, start Ollama, download a model
      |   \------ hermes.py --------------> Hermes dashboard (TUI gateway WebSocket)
      |-- persona.py   prompt, thoughts, personality sheet, reflection
      |-- tools.py --- approvals.py         every tool call is approved first
      |      \-------- gitdrv.py            git within the freedom level
      |-- mind_store.py  memories, knowledge, journal, thoughts, history (JSON files)
      \-- events.py      live feed for the mind map  <- mindviz.py (nodes, meaning map)
    tts.py (Chatterbox local server | Fish Audio)   discord_bot.py + guard.py
    keystore.py -> Windows Credential Manager       components.py (optional installs)
```

## A turn

`agent.run_turn`: the message arrives (`hear` event) -> `mind_store.recall` pulls related memories (a
`recall` event lights those stars) -> `persona.system_prompt` builds the persona + who is who (pronouns, what to call the user) + work rules + what is known +
the private-thought instruction -> the engine runs:

- **builtin**: stream from the model with tool schemas; a `ThoughtStream` strips the leading `<think>` block live so
  the thought never reaches the reply; each tool call goes `tools.call` -> gate (describe + hard refusals) ->
  `approvals.manager.check` (may block on the user) -> run. Up to 24 tool rounds.
- **hermes**: connect (token scrape or password login + ws-ticket), wait for `gateway.ready`, send
  `client.capabilities {server_requests: true}`, `session.create`, optional `config.set model`, `prompt.submit`
  with the persona as a preamble. Hermes' `srq-approval` requests go through the same approval manager; `sudo`,
  `secret`, `vault.*` and `connection` requests are refused.

Then the thought is stored (and shown dim under the reply), the reply saved, and every N turns a background
reflection (`persona.evolve`) rewrites the personality sheet (guarded against shrinking a real
sheet) and writes a journal line.

The UI receives the turn as server-sent events: `text`, `thought`, `tool`, `approval`, `done`, `error`.

## The top bar and the agent's state

`app.js` `setAgentState(kind, detail)` is the one place the UI says what the agent is doing: `idle`, `thinking`,
`working` (a tool is running), `waiting` (an approval is open), `replying`, `error`. It sets the dot and words beside
the name in the top bar and calls `room.setState`, which `avatar_motion.js` turns into a pose. There is no mood: the
avatar and the bar show the agent's state and nothing else.

## The avatar

`room.js` lights the scene (key, fill, two rim lights in the palette's colours, a pool of light and a contact shadow
on the floor) and frames the avatar to the panel. `avatar_motion.js` moves it without animation files: a few numbers
(gaze, head, lean, weight shift, each arm) chase per-state targets on critically damped springs, with slow noise on
top; the feet stay planted while the hips shift. `body_collision.js` then keeps the arms out of the body for any VRM.

## Local models

`local_models.py` looks for Ollama, LM Studio and llama.cpp's server at their usual loopback addresses, reads the
graphics card for a model suggestion, can start Ollama and download a model through Ollama's own API (progress is
polled by the UI), and turns the common local failures into plain words for `llm.py`. For Ollama and llama.cpp the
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
  outbound HTTP call, hooked into httpx), `agent`. Events never carry what anyone said.

## Security

The API can touch the user's files, so it is locked to its own window:

- **Loopback + random port.** uvicorn binds 127.0.0.1 only.
- **Per-launch token.** `server.TOKEN` (32 random bytes) is handed to the window in the URL fragment (never sent over
  the network, removed from the address bar on load) and required as `X-LumiNite-Token` on every `/api` call. A web page
  elsewhere cannot read it, and the custom header forces a CORS preflight that this server never approves.
- **Host check** against DNS rebinding: only `127.0.0.1:<port>` / `localhost:<port>`.
- **CSP**: `script-src 'self'` plus the exact sha256 of the import map; no eval, no framing, no plugins. Chat Markdown
  goes through DOMPurify.
- **Secrets**: keys go in through `/api/keys` and never come back; they live in Windows Credential Manager via
  keyring (no plaintext fallback). `settings.update` refuses anything key-shaped. The NIM key is only ever sent to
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

`%APPDATA%\LumiNite\` -- `settings.json`, `mind\` (memories, knowledge, journal, thoughts, history, personality sheet
and its undo, inner state, recall tally), `avatars\`, `voices\`, `components\`. Plain files the user can read, back up
or delete. Keys: Windows Credential Manager, service "LumiNite".

## Testing

`python -m pytest -q`: settings, keystore, approvals (policies, scoping, danger, timeouts), git levels on tools and on
shell commands, workspace locking, the API's token/host/CSP, uploads, the secret guard, thoughts, recall, the mind map
data (with and without numpy), whole turns against a scripted fake model, and the Hermes engine against a fake
gateway.
