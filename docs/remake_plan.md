# Lumi-Nite remake plan: images, screenshots, and a more reliable agent

Written 2026-11-16 by reading both codebases. Nothing in this file has been built yet.
"Lumi" = the large FastAPI server (read from the worktree `C:\Lumi\.claude\worktrees\hand-collision`, paths below are relative to it).
"Lumi-Nite" = this repo (`C:\git\Lumi-Nite`, paths relative to it).
Every `file:line` was read. Anything I inferred rather than read is marked **(inference)**.

---

## 1. Scope and rules

Goal: close the gaps between Lumi's Agent mode / vision code and Lumi-Nite, in this priority order:

1. Images and files in chat, routed to a free vision model when the chat model cannot see images.
2. The agent seeing screenshots of its own work.
3. Anything that makes coding sessions more reliable (fallback on 429/slow models, finishing a turn cleanly, not losing a prompt, Hermes approval and timeout handling).

Hard rules the implementation must keep:

- Not ported, ever: singing, room life, environments, the motion system, and Pi-only features (printer, Minecraft, Pi dashboard). Do not port them.
- Models: only free NVIDIA NIM models, or the user's own local / OpenAI-compatible endpoint. No paid APIs. Model ids in this plan are copied from Lumi's code (section 2.2); do not invent others.
- Approvals stay exactly as strict as now (`luminite/approvals.py`): per-tool allow/ask/deny, "always allow" only for the exact tool+key, destructive commands always ask and are never remembered, git freedom levels none/commit/branch/full unchanged. Every new tool needs a `DEFAULT_POLICY` entry in `approvals.py` and goes through `tools.call` -> gate -> `manager.check`.
- File reads stay inside the workspace sandbox (`tools.resolve`, `luminite/tools.py:33-43`). Uploaded files live under the data folder and are only reachable by a fixed-format id (see step 1).
- Server security in `luminite/server.py` stays: loopback only, per-launch token header on every `/api/` call (`server.py:41-60`), host check, size-capped uploads saved under server-chosen names (`server.py:381-408`), secrets never in settings (`settings.py:82-88`).
- Tests run offline against `tests/fake_llm.py`. No test may need a network, a real key, Chrome, or git beyond what `tests/conftest.py` already uses.

---

## 2. How each side works today

### 2.1 Lumi-Nite: one chat turn

1. UI: `static/app.js:411-417` the composer submit handler clears the textarea, then calls `send(text)` (`app.js:280`). `send` shows the user bubble and calls `stream("/api/chat", {text}, onEvent, signal)` (`app.js:292`). `stream` (`static/api.js:35-58`) POSTs JSON with the `X-Lumi-Token` header and parses server-sent events (`data: {...}\n\n`).
2. Route: `luminite/server.py:181-207` `POST /api/chat` takes `{"text": str}` (max 20000 chars, `server.py:186`), starts a daemon thread running `agent.run_turn(text, q.put)`, and streams whatever lands on a `queue.Queue`. `None` ends the stream. `Busy` becomes an `error` event (`server.py:193-194`). `POST /api/chat/stop` calls `agent.cancel()` (`server.py:210-213`).
3. Turn wrapper: `luminite/agent.py:47-81` `run_turn`. One turn at a time (`_turn_lock`, `agent.py:25,49`). It sets `approvals.manager.on_request` so approval requests become `{"type":"approval",...}` events (`agent.py:55`), recalls memories (`agent.py:58`), saves the user message to history **before** the model runs (`agent.py:59`), then runs the engine: `hermes.run` or `_builtin` (`agent.py:60-64`). Afterwards it saves the thought and reply, emits `done`, and may start a background reflection (`agent.py:65-71`). `LLMError` and any other exception become one `error` event (`agent.py:73-78`).
4. Builtin engine: `agent.py:84-152` `_builtin`.
   - Message list: `[system]` (from `persona.system_prompt`, `agent.py:88`) + `_past()` (last 30 history messages, each plain `{"role","content": str}`, `agent.py:24,39-44`) + the new user message as a plain string (`agent.py:89-90`). `ctx = {"workspace", "settings"}` (`agent.py:91`). Tools offered: all of `tools.TOOLS` if a workspace is set, else only `remember`/`recall` (`agent.py:87`).
   - Loop: up to `MAX_TOOL_ROUNDS = 24` (`agent.py:23,94`). Each round calls `client.stream(messages, tools.schemas(names), on_text, cancel)` (`agent.py:107`). `persona.ThoughtStream` strips the leading `<think>` block from streamed text (`agent.py:95-110`).
   - Tool calls: the assistant message with `tool_calls` is appended (`agent.py:121-123`); for each call the args are JSON-parsed (bad JSON gives `"Failed: the arguments weren't valid JSON."`, `agent.py:125-131`), a `tool` start event is emitted, `tools.call(name, args, ctx)` runs (`agent.py:137`), an `end` event is emitted with `output = result[:4000]` (`agent.py:141`), and the full result is appended as `{"role":"tool","tool_call_id","content": result}` (`agent.py:142`).
   - End: no tool calls -> stop (`agent.py:119-120`). Cancel -> `"(stopped)"` (`agent.py:116-118,143-148`). If the loop runs out of rounds, the reply gets a canned sentence and **no final model call is made** (`agent.py:149-151`).
5. LLM client: `luminite/llm.py`. One OpenAI-compatible `Client(kind, base_url, model, key)` (`llm.py:26-28`). `stream()` POSTs `{base_url}/chat/completions` with `stream: true`, `max_tokens 4096`, `temperature 0.6`, tools + `tool_choice:"auto"` (`llm.py:36-61`); for NIM it sends `chat_template_kwargs {thinking:false, enable_thinking:false}` (`llm.py:42-44`). Timeouts: connect 10 s, read 180 s (`llm.py:19`). HTTP >= 400 raises `LLMError(_explain(...))` (`llm.py:57-59`) - the message text only, **the status code is not kept**. A 429 says "Give it a moment" (`llm.py:117-118`) and the turn ends in an error. **There is no fallback model, no cooldown, and no retry.** Key isolation: `key_for` (`llm.py:123-132`).
6. Tools: `luminite/tools.py`. `TOOLS` maps name -> `(schema, runner, gate)` (`tools.py:273-311`). `tools.call` (`tools.py:318-336`) runs gate -> `manager.check(...)` -> runner and always returns `(ok, text)`; refusals read "Not done: ...", errors "Failed: ...". Output limits: `MAX_OUTPUT = 12_000` chars via `_clip` (`tools.py:21-22,50-51`), `MAX_READ = 200_000` bytes and a 60,000-char clip for `read_file` (`tools.py:66,74`), 400 dir entries, 500 glob hits, 300 search hits. A tool can only return text.
7. Approvals: `luminite/approvals.py`. `check()` order: hard refusal -> danger patterns (always ask, never "always") -> per-tool policy from `settings["approvals"]` or `DEFAULT_POLICY` (`approvals.py:105-119`) -> exact-key always-allow list. `_ask` blocks the tool thread up to 600 s and emits the card through `on_request` (`approvals.py:121-142`). Unknown tools default to `"ask"` (`approvals.py:111`). UI card: `static/app.js:254-277`; answered via `POST /api/approvals/{rid}` (`server.py:232-239`). On reload, `loadHistory` re-shows pending cards (`app.js:361-362`).
8. Git: `luminite/gitdrv.py` enforces the level inside every git function (`need()`, `gitdrv.py:56-59`); `approvals.git_allowed` applies the same levels to git typed into `run_command` (`approvals.py:54-91`, used at `tools.py:245`).
9. Events to the UI: `text`, `thought`, `tool` (start/end), `approval`, `done`, `error` (`agent.py:7-13`). The UI renders them at `app.js:292-334`.
10. `luminite/hermes.py` (the second engine): connects to a Hermes dashboard (token scrape for loopback, or password login + ws-ticket: `hermes.py:48-82`), waits for `gateway.ready`, sends `client.capabilities {server_requests:true}` (`hermes.py:211-213`), `session.create`, optional `config.set model` (`hermes.py:214-224`), then `prompt.submit` with the persona as a preamble (`hermes.py:225-229`). Events `message.delta`, `tool.start`, `tool.complete`, `message.complete`, `error`, `status` are mapped to the same UI events (`hermes.py:180-207`); `tool.complete` is always reported `ok: True` (`hermes.py:196`). Approval requests (`srq-approval`) go through `approvals.manager` and Hermes is only ever told `once` or `never` (`hermes.py:156-167`); sudo/secret/vault/connection requests are refused (`hermes.py:170`). Cancel sends `session.interrupt` (`hermes.py:231-238`). The turn times out 1800 s after it started, **not** after inactivity (`hermes.py:35,230,241-242`). Lumi-Nite sends **no attachments** to Hermes and **does not write** Hermes' config (approval mode, fallback models).
11. History: `mind_store.append_history` keeps 400 entries (`mind_store.py:27,218-223`). History entries have `role`, `content`, and for assistants `thought`, `tools`. `GET /api/history` returns the last 200 (`server.py:216-218`); the UI draws the last 60 (`app.js:357-360`).
12. Uploads today: only the avatar. `POST /api/avatar` reads the raw body with `_read_capped` (413 over the cap), checks the `glTF` magic bytes, and saves to a fixed name (`server.py:381-408`). `paths.sub(name)` creates a folder under the data dir (`paths.py:32-35`). Pillow is not a dependency (`requirements.txt`: pywebview, fastapi, uvicorn, httpx, keyring, websockets).
13. Tests: `tests/fake_llm.py` is a scripted OpenAI-compatible server. `_plan` reads the last user message as a **string** (`fake_llm.py:21-24`) and picks a reply from keywords ("write", "push --force", "commit", "outside", `fake_llm.py:29-40`). It always answers HTTP 200 (`fake_llm.py:55-86`). Fixtures: `home` (temp `LUMINITE_HOME`), `repo` (a git repo), `fake_llm` (url + recorded `calls`) in `tests/conftest.py`. Whole-turn tests use `agent.run_turn(text, emit)` with a collecting `emit` (`tests/test_agent.py:8-21`); API tests use `fastapi.testclient.TestClient` after `server.allow_port(0)` (`tests/test_agent.py:110-120`).

### 2.2 Lumi: how the pieces fit

- **`server/process/uploads.py`** (files and images sent with a chat message). The browser sends each file inline as base64 in the chat request (`server/app.py:629-630`, field `attachments: [{"name","type","data"}]`). `uploads.prepare(attachments, folder)` (`uploads.py:82-131`): max 6 files (`:15`), max 10 MB each (`:16`), safe file names (`:31-34`), base64 decode with `validate=True` (`:37-41`), kind by mime/suffix (`:44-52`), saves a copy as `<12 hex>_<name>` in the conversation's uploads folder (`:105-109`), images become `data:` URLs for the vision step (`:111-114`), PDFs go through optional `pypdf` (`:55-64`), text files are decoded and capped at 15,000 chars each / 30,000 total (`:17-18,121-125`), unreadable files are described as "a file you can't open" (`:116-120`). Image bytes are never put in history, only the text and file entries (`:5-6`). `file_path(folder, id)` only serves ids matching `[0-9a-f]{12}_[\w.\- ()]+` (`:134-139`). `app.py:1224-1227` calls `prepare` and sends the client an `attachments` event listing saved files and errors; `app.py:4508-4513` serves a kept file back.
- **`server/static/attachments.js`** (client). Paperclip button, paste and drag-drop add chips to a tray (`:88-190`). Max 6 files (`:5`), 10 MB (`:6`). Images (jpeg/png/webp/bmp/heic/heif) are redrawn on a canvas, longest edge 1600 px, white background, JPEG quality 0.85 (`:7-8,19-31`); a browser that can't decode the image sends the raw file (`:43-44`). `take()` hands over the tray, `restore()` puts files back after a failed send (`:194-204`).
- **`server/process/sight.py`** (what the model actually sees). `view_for_turn` collects the shared-screen frame (Lumi-only) and images sent with the message (`:64-74`). `with_view(message, view)` turns the user message into an OpenAI content list: a text part (original text + a note "[They sent you an image ... You're seeing it yourself, not a description ...]", `:32-34,86`) plus, for each image, a text part `They sent: <name>` and `{"type":"image_url","image_url":{"url":"data:image/jpeg;base64,..."}}` (`:44-45,88-95`). The view only goes on the outgoing request, never into history (`:3-4`). `image_message(label, b64)` builds a user message with a text part and an image part, used for pictures **in the middle of a turn** because "a tool result can only be text" (`:98-100`). `without_images(messages)` rewrites image messages as plain text and adds an honest note ("you couldn't look at it this turn ... Don't describe it or guess", `:35-36,103-122`) for when no vision model answered. Tools: `look_at_screen` puts a frame in `budget["image"]` and returns "You look at the screen." (`:200-207`); `save_photo` / `look_at_photo` keep and reopen frames (`:150-197`, Lumi-specific).
- **Which free NIM models are used for vision** (copied, not invented):
  - `server/process/sight.py:24`: `DEFAULT_CHAT_VISION_MODELS = ("z-ai/glm-5.3-flash", "nvidia/nemotron-3.5-super-vl-120b-a12b", "meta/muse-glimmer-30b")`. Same list in `character_config.yaml:760-763` (`chat_vision_models`), with `chat_vision: true` at `:759`.
  - `character_config.yaml:755`: `vision_nim_model: nvidia/nemotron-3.5-super-vl-120b-a12b` (also `server/process/art.py:75`, `art_session.py:52`).
  - `deploy/hermes-pi/skills/ui-verify/scripts/uicheck.py:328`: default `UICHECK_VISION_MODELS = z-ai/glm-5.3-flash, meta/muse-glimmer-30b, minimaxai/minimax-m3.1-flash`.
  - `sight.py:25` warns: `nemotron-3-ultra` "rejects images outright (HTTP 400, 2026-11-02)", so the normal chat fallback chain cannot be reused for image turns.
  - Lumi-Nite's NIM default chat model `z-ai/glm-5.3-flash` (`luminite/settings.py:25`) is the **first** model in Lumi's vision list, so on default settings the chat model can look at images itself.
- **How chat uses it** (`server/process/llm_funcs/llm_scr.py`): sight tools are offered on the NVIDIA path only (`:3368-3369`); `_vision_call` walks `llm_health.order(sight.models(config))`, moving down on any request failure, and gives up after `SIGHTED_CHAIN_S = 30` (`:3380-3396`, `:1273-1275`); if no model works, images are stripped with `without_images` and the turn continues in text (`:3398-3403`); the last user message gets `with_view` (`:3512`); a tool that stored `budget["image"]` has its picture appended as the next message and the turn switches to the vision chain with a 60 s timeout (`:3590-3594`, `SIGHTED_CALL_TIMEOUT_S = 60` at `:1273`). For non-NVIDIA backends images are replaced by text saying it didn't see (`:4906-4910`). Images are looked at on the first reply to a message only (`app.py`, the `looked` set around lines 1229-1237).
- **`server/process/chat_files.py`**: the reverse direction (the character sends a file into chat, `chat_send_file`). Limits 4 files, 10 MB; sources restricted to her storage/gallery (`:21-22,51-68`). Not needed by the priorities: see section 5.
- **`server/process/lumi_mcp.py`**: an MCP server hosted inside Lumi so the separate Hermes container can call Lumi's memory, outfit, `look_around` and every chat tool (`:1-27,44-103`). Read-only memory on purpose (`:15-17`). `look_around` returns a **text description** of the shared screen (`:236-246`), not an image. Almost all of it is Lumi-only. Nothing to port; Lumi-Nite has no MCP server and its builtin engine calls tools directly.
- **`server/process/hermes_ws_bridge.py`**: Lumi's server relays the browser's WebSocket to Hermes (`:1-35`). Parts relevant here: the WebSocket has a 64 MB frame limit and a 60 s ping timeout because long Agent sessions broke on the defaults (`:80-87`); `sync_lumi_personality` writes Hermes' config over `PUT {base}/api/config` with `fallback_providers` (used on a 429 from the main model) and `approvals.mode` (`:869-889`), and the comment at `:886-888` explains why `manual` beats Hermes' default `smart` ("the guardian model returns nothing on NIM's reasoning models ... each approval only got slower"); `approvals_mode()` accepts manual/smart/off, default manual (`:825-830`); the config ships `hermes.fallback_models: minimaxai/minimax-m3.1-flash, nvidia/nemotron-3-ultra-550b-a55b` (`character_config.yaml:71-73`, `hermes-pi-config.yaml:23-26`) and `approvals_mode: manual` (`character_config.yaml:105`).
- **Agent-mode client (`server/static/app.js`, `hermes_tui_gateway_client.js`)**: attachments in Agent mode use Hermes' own RPCs: `image.attach_bytes {session_id, content_base64, filename}` -> `{path}`, `file.attach {session_id, data_url, name}` -> `{ref_text}`, `image.detach {session_id, path}` (`hermes_tui_gateway_client.js:204-216`). `attachFilesToHermes` (`app.js:3972-3990`) attaches images first, collects `ref_text` lines to append to the prompt, and detaches queued images if any attach fails. A failed attach restores the files to the tray and the text to the textbox (`app.js:4026-4035`). `hermesWorkChanged` keeps the Hermes connection open while a send or turn is in flight, so closing Agent mode mid-send no longer drops the prompt (`app.js:1687-1697`). A client watchdog warns after 2.5 minutes with no agent activity (`app.js:1672-1681`).
- **Reliability code in Lumi's own chat loop**: `MAX_TOOL_ROUNDS = 6` (`llm_scr.py:1524`); when the rounds run out it makes one more call with tools removed entirely so the model must answer (`:3646-3658`; the comment explains that `tool_choice:"none"` alone was not enough on one model). Model fallback: `NIM_FALLBACK_MODELS_DEFAULT` (`llm_scr.py:1292`), `with_model_fallback(models, send)` (`:1383-1398`) moves on after a 429, 5xx, timeout, dropped connection or a reply that never started, unless part of the reply was already passed on. `llm_health.py` keeps an in-memory cooldown per model: first 429 = 60 s, doubling to 300 s (`:25-26,78-92`), statuses that mean "this model right now" are 404, 410, 429, 500, 502, 503, 504, 529 (`:105`), and `order(models)` puts cooling models last without dropping them (`:167-170`). A slow-start deadline (`first_token_s: 8`) and a mid-stream stall limit (`stall_s: 20`) trigger the same fallback (`character_config.yaml:218-222`, `llm_scr.py:1334-1381`). **Loop breaking exists only for game "standing orders"** (`llm_scr.py:1562-1576,2365-2383`: an identical repeat of a standing-order tool returns the cached result); there is no general repeated-tool-call guard for coding, so that part of the plan is new design, not a port.
- **Screenshots of work**: Lumi's agent-side screenshot code is a skill script, `deploy/hermes-pi/skills/ui-verify/scripts/uicheck.py`. It finds Chrome/Edge (`find_chrome`, `:87-100`, includes Windows Program Files paths), drives it over the DevTools protocol using `websockets` (`Browser` class, `:103-190`), `screenshot(fmt="jpeg", quality=75)` calls `Page.captureScreenshot` (`:183-185`), and `review` sends the JPEG to the vision chain as a `data:` URL image part (`:315-340`). Console/page problems are collected by `page_problems` (`:193`). It is a CLI the Hermes agent runs, not a model tool.

---

## 3. Ranked gap list

| # | Gap | What Lumi does | What Lumi-Nite has now | Verdict | Why | Size |
|---|---|---|---|---|---|---|
| 1 | Images and files in chat, vision routing | `uploads.py:82-131`, `attachments.js:19-208`, `sight.py:64-122`, `llm_scr.py:3380-3403,4906-4910`, vision ids `sight.py:24` | Text only: `server.py:183-187`, `agent.py:89-90`, `app.js:411-417`. Only avatar upload (`server.py:397-408`) | ADAPT | Biggest user-visible gap. Lumi sends base64 inline in the chat request and has no size/type check beyond 10 MB and mime; Lumi-Nite should upload separately with magic-byte checks, and add a describe-then-answer path for chat models that cannot see | L |
| 2 | Agent sees screenshots of its own work | `uicheck.py:87-190,315-340`, `sight.image_message` `sight.py:98-100`, append-image-after-tool `llm_scr.py:3590-3594` | No screenshot tool, tools return text only (`tools.py:318-336`) | ADAPT | Needs a new gated tool plus a way to hand an image back to the model; reuse the CDP code in `uicheck.py` | M |
| 3 | Fallback models, cooldown, slow-start handling | `llm_scr.py:1292,1383-1398,1334-1381`, `llm_health.py:25-26,78-92,105,167-170` | One model, a 429 ends the turn (`llm.py:117-118`, `agent.py:73-75`) | ADAPT | Free NIM models 429 for hours at a time (Lumi's own comments); this is the most common way a coding turn dies | M |
| 4 | Always end a turn with an answer when tool rounds run out | `llm_scr.py:3646-3658` (final call with tools removed) | Canned sentence, no model call (`agent.py:149-151`) | PORT | Small and mechanical | S |
| 5 | Push approval mode and fallback models into Hermes' config | `hermes_ws_bridge.py:869-889,825-830`, `character_config.yaml:71-73,105` | `hermes.py` never writes Hermes config; with Hermes' default `smart` mode every approval is delayed (Lumi's measurement, `hermes_ws_bridge.py:886-888`) | ADAPT | Real reliability win for the Hermes engine; needs an authenticated `PUT /api/config` | M |
| 6 | Attachments to Hermes | `hermes_tui_gateway_client.js:204-216`, `app.js:3972-3990,4026-4035` | None (`hermes.py:225-229` sends text only) | PORT | Same RPC names; small once step 1 exists | S |
| 7 | Do not lose the prompt on a failed send | `app.js:1687-1697,4026-4035` | Textarea cleared before send; `Busy`/network error loses the text (`app.js:413-417`, `server.py:193-194`) | ADAPT | Cheap, avoids retyping long prompts | S |
| 8 | Inactivity timeout for Hermes turns | client watchdog `app.js:1672-1681`; `llm_health.AGENT_QUIET_S` `llm_health.py:32` | Fixed 1800 s from start (`hermes.py:35,230,241-242`) | ADAPT | A dead gateway wastes 30 minutes; reset the deadline on every event instead | S |
| 9 | Repeated identical tool-call guard | Game-only (`llm_scr.py:1562-1576,2365-2383`) | None (`agent.py:94-148`) | ADAPT (new design) | A small model can burn 24 rounds re-reading the same file. Not a port: Lumi has no coding version | S |
| 10 | Keep long turns inside the context window | Not found in the files I was told to read. Only a comment about re-sending 8000-char fetches every round (`llm_scr.py:910`) **(inference: Lumi relies on a 6-round cap)** | Every tool result stays in `messages` for all 24 rounds (`agent.py:142`) | ADAPT (new design) | Needed because Lumi-Nite allows 24 rounds and results up to 60k chars | S |
| 11 | PDF text in uploads | `uploads.py:55-64` (optional `pypdf`) | n/a | ADAPT, later | Optional dependency; keep out of the first release | S |
| 12 | Lumi's MCP server | `lumi_mcp.py` | Not applicable | LEAVE | Lumi-only tools | - |
| 13 | Character sends files into chat | `chat_files.py` | Not applicable | LEAVE | Not one of the priorities | - |
| 14 | Photos (`save_photo`, `look_at_photo`), shared-screen frames, references | `sight.py:47-197` | Not applicable | LEAVE | Lumi's room/companion features | - |

---

## 4. Implementation steps

Do them in this order. Each step must end with `python -m pytest tests -q` green before starting the next.

### Step 1 - Images and files in chat (gap 1, plus the vision routing)

**New module `luminite/uploads.py`**

```python
MAX_FILES = 6                       # per message
MAX_IMAGE_BYTES = 6 * 1024 * 1024
MAX_DOC_BYTES = 2 * 1024 * 1024     # text files; PDFs later
TEXT_CHARS_PER_FILE = 15_000
TEXT_CHARS_TOTAL = 30_000
IMAGE_MIME = {"image/jpeg": ".jpg", "image/png": ".png", "image/webp": ".webp", "image/gif": ".gif"}
ID_RE = re.compile(r"[0-9a-f]{12}_[A-Za-z0-9_.\-]{1,120}")

class UploadError(ValueError): ...

def folder() -> Path                                   # paths.sub("uploads")
def safe_name(name: str) -> str                        # keep [A-Za-z0-9_.-], max 60 chars, same as server._safe_name (server.py:381-385) but without the extension rule
def sniff(data: bytes, name: str, claimed: str) -> tuple[str, str]
    # returns (kind, mime) where kind is "image" | "text"; raises UploadError(plain words) otherwise.
    # image: magic bytes decide, not the claimed type: JPEG b"\xff\xd8\xff", PNG b"\x89PNG\r\n\x1a\n",
    #   GIF b"GIF87a"/b"GIF89a", WebP b"RIFF" + 4 bytes + b"WEBP". Anything else with an image mime -> UploadError("That doesn't look like a real image.").
    # text: no NUL byte in the first 4096 bytes and decodes as UTF-8 (or UTF-16 with BOM), and suffix in TEXT_SUFFIXES
    #   (copy the set from Lumi uploads.py:24-26) or the claimed mime starts with "text/".
    # everything else (exe, zip, pdf for now, unknown binary) -> UploadError("I can't read that kind of file. Images and text files only.")
def save(data: bytes, name: str, claimed: str) -> dict
    # checks size by kind (image > MAX_IMAGE_BYTES -> "That image is over 6 MB. Shrink it first."; text > MAX_DOC_BYTES -> "That file is over 2 MB."),
    # writes folder()/f"{uuid.uuid4().hex[:12]}_{safe_name(name)}" via paths.write_atomic-style tmp+replace (binary),
    # returns {"id": <file name>, "name": safe_name, "type": mime, "kind": kind, "size": len(data)}
def path_for(file_id: str) -> Path | None
    # None unless ID_RE.fullmatch(file_id) and the file exists; never joins any other string (this is the whole sandbox for uploads; mirrors Lumi uploads.py:134-139)
def data_url(file_id: str) -> str                      # "data:<mime>;base64,..." for an image id
def text_of(file_id: str) -> str                       # decoded text, errors="replace"
def build_message_text(items: list[dict]) -> str
    # the block appended to the user's message. For each text file:
    #   "[File: name]\n```\n<text capped at TEXT_CHARS_PER_FILE, shrinking to what is left of TEXT_CHARS_TOTAL>\n```" + "\n[...the rest was cut off. read_upload with id <id> reads more]" when cut
    # for each image: "[Image: name]"
    # whole block is prefixed with "\n\n[Attached: a.png, b.py]\n"  (same marker idea as Lumi uploads.py:28,130)
```

**New routes in `luminite/server.py`** (next to the avatar routes, same `_read_capped` helper, `server.py:388-394`)

- `POST /api/uploads?name=<file name>&type=<mime>`: body is the raw file bytes (the same style as `/api/avatar`, so no base64 inflation and the cap is enforced while streaming: `_read_capped(request, MAX_IMAGE_BYTES)`). Response `200 {"id","name","type","kind","size"}`. Errors via `_bad`: 413 `"file is larger than 6 MB"` (from `_read_capped`), 415 with the `UploadError` text, 400 `"empty file"`. Needs the normal token header, so it is covered by `lock` (`server.py:41-60`).
- `GET /api/uploads/{file_id}`: `uploads.path_for(file_id)` or `_bad("no such file", 404)`; `FileResponse(path, media_type=<mime from extension map>, headers={"Content-Disposition": "inline"})`. Images only for `<img>`; the UI must fetch it with the token header and use `URL.createObjectURL` (the same pattern as the avatar, `app.js:144-147`), because an `<img src>` cannot send `X-Lumi-Token`.
- `POST /api/chat` changes: body `{"text": str, "attachments": [file_id, ...]}`. `attachments` optional, at most `MAX_FILES`, each must satisfy `ID_RE` and exist, else `_bad("unknown attachment", 400)`. Empty `text` is allowed when attachments exist (server substitutes `"Have a look at this."` / `"Have a look at these."`, as Lumi does at `app.js:4030`). Pass them on: `agent.run_turn(text, q.put, attachments=ids)`.

**Settings (`luminite/settings.py` DEFAULTS, `settings.py:29-53`)**

```python
"vision": {
    "enabled": True,
    "native": "auto",          # "auto" | "yes" | "no": can the chat model take images itself?
    "models": ["z-ai/glm-5.3-flash", "nvidia/nemotron-3.5-super-vl-120b-a12b", "meta/muse-glimmer-30b"],   # sight.py:24
    "local_model": "",         # for ollama/llamacpp/openai: a vision-capable model name on the user's own endpoint
    "describe_max_tokens": 700,
},
"fallback_models": [],         # step 3
```

`_validate` (`settings.py:91-111`): `vision.native` in `("auto","yes","no")`; `vision.models` a list of at most 6 non-empty strings; `fallback_models` same. Do not name any key with `key`, `token`, `password`, `secret` (`settings.py:56,85`).

**Routing logic - new module `luminite/vision.py`**

```python
def chat_model_sees(s: dict) -> bool
    # native == "yes" -> True; "no" -> False;
    # "auto": True only if provider.kind == "nim" and provider.model in vision.models (default settings: True, because the NIM default is z-ai/glm-5.3-flash, settings.py:25);
    #         for ollama/llamacpp/openai -> True only if vision.local_model == provider.model.
def clients(s: dict) -> list[llm.Client]
    # NIM provider: one Client("nim", provider.base_url, m, llm.key_for("nim", base_url)) per model in vision.models (health-ordered, step 3).
    # Non-NIM provider: [Client(kind, provider.base_url, vision.local_model, llm.key_for(kind, base_url))] if local_model else [].
    # Key isolation is unchanged because llm.key_for decides the key (llm.py:123-132).
def with_images(text: str, image_ids: list[str]) -> dict
    # user message {"role":"user","content":[{"type":"text","text": text + SENT_NOTE},
    #   {"type":"text","text":"They sent: <name>"}, {"type":"image_url","image_url":{"url": uploads.data_url(id)}}, ...]}
    # Same shape as Lumi sight.py:86-95. SENT_NOTE adapted from sight.py:32-34 (say "seeing it yourself").
def describe(s: dict, image_ids: list[str], question: str) -> tuple[str, str]
    # (description, model_used). Non-streamed completion to the first working vision client with content parts:
    # prompt = "Describe this image for a developer. Transcribe any visible text exactly. Mention layout, error messages, numbers and colours. Under 300 words." plus the user's question.
    # max_tokens = settings vision.describe_max_tokens, temperature 0.2. Raises llm.LLMError if every client fails.
def without_images(messages: list[dict], reason: str) -> list[dict]
    # as Lumi sight.py:103-122: image parts removed, and the text says "They sent an image, but you couldn't look at it this turn: {reason}. Tell them. Do not describe it or guess."
```

**`luminite/llm.py` changes**

- `class LLMError(RuntimeError)` gets `status: int | None` and `retryable: bool` (`llm.py:22-23`); the three raise sites (`llm.py:59,101,108`) pass `status=r.status_code`; the `httpx.HTTPError` sites (`llm.py:87,99`) set `status=None, retryable=True`. `_explain` adds: `400` when the request contained images -> `"That model can't take images (HTTP 400)."` (decide by a `had_images` flag passed in), `413` -> `"The provider says the image is too big (HTTP 413). Try a smaller one."`.
- `Client.complete_parts(parts: list[dict], max_tokens, temperature) -> str`: like `complete` (`llm.py:91-102`) but `messages=[{"role":"user","content": parts}]`.
- `Client._body` is unchanged; message `content` may now be a list.

**`luminite/agent.py` changes**

- `run_turn(text, emit, engine=None, attachments=None)` (signature at `agent.py:47`). After `recalled` (`agent.py:58`): resolve ids with `uploads.path_for`, build `files = [{"id","name","kind","size","type"}]`, `extra = uploads.build_message_text(files)`, `full_text = text + extra`. Save history as `{"role":"user","content": full_text, "attachments": files}` (`agent.py:59`) - ids and metadata only, never image bytes (matches Lumi uploads.py:5-6). Emit `{"type":"attachments","files": files}` first.
- `_builtin(text, s, recalled, emit, image_ids=None)`: the new user message (`agent.py:89-90`) becomes:
  - no images: unchanged.
  - images and `vision.enabled` and `chat_model_sees(s)`: `vision.with_images(...)`. Call the model with fallback over `vision.clients(s)` (any `LLMError` with `retryable` or status in {400,404,410,413,415,429,500,502,503,504} moves to the next client; stop trying after 30 s total, like `SIGHTED_CHAIN_S`, `llm_scr.py:1275`). If every client fails: `messages[-1] = vision.without_images(...)` and carry on in text. Only that **first** model call of the turn uses the image content; later rounds use the same message list (the images stay in `messages` for this turn only, never in history).
  - images and not `chat_model_sees`: `desc, model = vision.describe(...)`; user text becomes `full_text + "\n\n[Image <name> as seen by a vision model (<model>): <desc>]"` per image; on failure the text becomes the "couldn't look at it" note. Emit a `{"type":"tool","phase":"start","name":"look","summary":"Looking at <name> with <model>"}` / `end` pair so the UI shows something while this runs.
  - `vision.enabled` false: images are listed in the text as `[Image: name -- not looked at (vision is switched off)]`.
- `_past()` (`agent.py:39-44`) stays plain strings, so earlier images are remembered as "[Image: name]" text only.
- Hermes path: `hermes.run(text, s, recalled, emit, _cancel, files=files)` - see step 6.
- `read_upload` tool: see step 1b below.

**Step 1b - `read_upload` tool (`luminite/tools.py`)**

```python
def read_upload(a, ctx):   # args: {"id": str, "start_line": int?, "end_line": int?}
    p = uploads.path_for(a["id"])
    if p is None: raise ToolError("No uploaded file with that id.")
    # text only; same numbered-lines output and _clip as read_file (tools.py:62-74)
```

Register in `TOOLS` with gate `lambda a, ctx: {"summary": f"read upload {a.get('id')}", "key": a.get("id", "")}`. Add `"read_upload": "allow"` to `approvals.DEFAULT_POLICY` (`approvals.py:26-32`) - it is read-only and cannot leave the uploads folder because `path_for` only accepts the fixed id format. Do not add a "copy upload into the workspace" tool; saving a file into the workspace stays a `write_file` call the user approves (the model can pass the text it read).

**UI (`static/`)**

- New `static/attachments.js`, adapted from Lumi's file of the same name (`attachments.js:1-208`): keep the 6-file and 1600 px / JPEG 0.85 shrink (`:5-31`), the tray, paste and drop handling; change `prepareFile` to POST each file to `/api/uploads?name=..&type=..` (use `api()` with a `Blob` body, `static/api.js:16-29` already supports it) and keep the returned `{id,...}` plus a local object URL for the chip thumbnail; on a server error show the server's message in the tray note. Files over the cap are rejected in the browser first (6 MB images, 2 MB others). No base64 in the chat request.
- `static/index.html:38-46`: inside `.composer` add before the textarea `<div class="attach-tray" hidden></div>`; in `.composer-row` (`:40`) add `<button type="button" class="attach-btn" title="Attach images or text files">📎</button><input type="file" class="attach-input" multiple hidden accept="image/*,text/*,.md,.json,.py,.js,.ts,.html,.css,.yaml,.yml,.toml,.csv,.log">`. Add small styles in `static/style.css` (chips, `.msg-attachments` thumbnails, `.attach-drop` outline). CSP already allows `img-src 'self' data: blob:` (`server.py:57`).
- `static/app.js`: create the tray with `createAttachments({button, input, tray, dropTarget: $(".composer"), pasteTarget: $(".composer textarea")})` in `start()`. In the submit handler (`app.js:411-417`) allow an empty text if the tray has files, take the files, and call `send(text, files)`. `send` (`app.js:280`) shows the user bubble with a thumbnail list (`renderAttachmentList`, from Lumi `attachments.js:63-86`) and posts `{"text": text, "attachments": files.map(f => f.id)}`. Handle the `attachments` event (just ignore it or toast `errors`). `loadHistory` (`app.js:357-360`): for user entries with `attachments`, render the list; images are fetched through `api("/api/uploads/<id>", {raw:true})` -> blob URL.
- A tool `end` event may carry `image` (step 2); render a thumbnail inside the tool row the same way.

**Approvals:** no new approval for attaching - the user attached the file themselves. Vision calls are not tools. The only tool added here is `read_upload` (allow).

**Error messages (plain words):** "That image is over 6 MB. Shrink it first." / "That doesn't look like a real image." / "I can't read that kind of file. Images and text files only." / "You can attach up to 6 files." / "No vision model could look at that image, so I answered without it." / "Vision is switched off in Settings."

**Tests** (new `tests/test_uploads.py`, plus a new class of cases in `tests/test_agent.py`; all offline):

- `test_upload_roundtrip`: `TestClient` (pattern at `test_agent.py:110-120`), POST a tiny valid PNG (build bytes in the test: the 8-byte signature + anything) to `/api/uploads?name=a.png&type=image/png`; 200, `kind == "image"`; GET returns the same bytes; file is under `LUMINITE_HOME/uploads`.
- `test_upload_rejects_wrong_magic`: bytes `b"MZ..."` with type `image/png` -> 415.
- `test_upload_rejects_binary_and_unknown`: a zip header and an `.exe` name -> 415.
- `test_upload_size_cap`: 6 MB + 1 image -> 413; nothing saved.
- `test_upload_name_is_sanitised`: name `../../evil.png` -> the saved id matches `ID_RE` and the file is inside `uploads/`.
- `test_upload_get_rejects_bad_ids`: `../x`, `abc`, a valid-looking id that doesn't exist -> 404.
- `test_upload_requires_token`: no header -> 401 (same as `tests/test_security.py` style).
- `test_text_attachment_goes_into_the_message`: upload `notes.md`, run a turn with `attachments=[id]` against `fake_llm`; `calls[0]["body"]["messages"][-1]["content"]` (a string) contains the file text; history entry has `attachments` and no base64.
- `test_text_cap`: a 40,000-char file -> message contains the cut marker and not the whole text.
- `test_image_goes_to_a_vision_chat_model`: settings provider model `fake-vision` with `vision.native="yes"`; the last user message sent to the fake server is a list with an `image_url` part; reply mentions the image; `mind_store.history()` has no `data:image` text anywhere.
- `test_image_described_when_chat_model_cannot_see`: provider model `fake-model`, `vision.native="no"`, `vision.models=["fake-vision"]`, base URL the fake server (use provider kind `llamacpp` and `vision.local_model="fake-vision"`); the chat request contains `"seen by a vision model"` text and no image part; the describe request had an image part.
- `test_all_vision_models_fail_is_honest`: fake server answers 400 for image requests on every model; the chat model's message contains "couldn't look at it" and the reply does not claim to see it.
- `test_vision_off`: `vision.enabled=False` -> no image part, text says not looked at.
- `test_read_upload_is_sandboxed`: `tools.call("read_upload", {"id": "../../settings.json"}, ctx)` -> `(False, ...)`; a real id returns numbered lines; `approvals.DEFAULT_POLICY["read_upload"] == "allow"`.

**Extending `tests/fake_llm.py`** (needed by this step and the next):

- Add helpers: `_text(content)` = the string, or the joined `text` parts of a list; `_images(msgs)` = list of `image_url` parts in the **last** user message.
- Replace `last_user` (`fake_llm.py:23`) with `_text(last user content)` so list content doesn't crash.
- Model behaviour keyed on `body["model"]`:
  - `fake-vision`: if the last user message has an image part, reply `"<think>Nice picture.</think>I can see an image: N image(s), first starts with <first 12 chars of the data URL>"`.
  - `fake-model`: if any message has an `image_url` part, answer HTTP 400 with JSON `{"error": "this model does not accept images"}` (this is the real NIM behaviour for `nemotron-3-ultra`, `sight.py:25`).
  - `fake-busy`: always HTTP 429 (for step 3); `fake-slow`: sleep 2 s before the first byte (step 3; tests lower `first_token_s`).
  - A user text containing `describe this image` (the describe prompt) -> plain `"A red square with the text HELLO."` so tests can assert it is quoted back.
- Make `do_POST` able to return a status other than 200 by letting `_plan` return `{"status": 400, "body": {...}}`; send that before the stream headers (`fake_llm.py:57-66`).
- Keep `calls` recording the whole body (`fake_llm.py:57`) so tests can inspect `messages`.

### Step 2 - Screenshots the agent can look at (gap 2)

**New module `luminite/shots.py`** (port of Lumi's `uicheck.py:87-190`, kept small)

```python
MAX_SHOT_BYTES = 4 * 1024 * 1024
JPEG_QUALITY = 75                                  # uicheck.py:183
def find_browser() -> str | None                   # Edge/Chrome, same search list as uicheck.find_chrome (uicheck.py:87-100) but return None instead of exiting; env LUMINITE_CHROME overrides
def target_url(ctx, target: str) -> str
    # http(s) URL: host must be exactly 127.0.0.1, localhost or [::1] (any port), else Refused("I only take screenshots of pages on this computer (localhost) or files in the workspace.")
    # anything else is a workspace-relative path: tools.resolve(ctx, target) (raises Refused outside the workspace), must be a file with suffix in {.html,.htm,.svg,.png,.jpg,.jpeg,.gif,.webp}, returned as Path.as_uri()
def capture(ctx, target: str, width: int = 1280, height: int = 800, wait_ms: int = 800) -> dict
    # clamps width 320..2560, height 200..2000, wait_ms 0..5000; launches the browser headless with a throwaway --user-data-dir, --remote-debugging-port=0 style CDP exactly like uicheck.Browser, loads the URL, waits, Page.captureScreenshot format=jpeg quality=75, kills the browser and deletes the profile in a finally block, total timeout 30 s.
    # Extra safety flags (verify in the test run, **inference** that these flag names are right): --disable-extensions, --no-first-run, --disable-sync, and --host-resolver-rules="MAP * ~NOTFOUND, EXCLUDE localhost, EXCLUDE 127.0.0.1" so a page cannot call out to the internet. Never pass --allow-file-access-from-files.
    # saves the JPEG to paths.sub("shots")/<12 hex>.jpg (delete files older than 24 h on each call) and returns {"id": "<12 hex>", "path": Path, "width", "height", "problems": [console errors, from uicheck.page_problems, uicheck.py:193, max 10]}.
    # JPEG larger than MAX_SHOT_BYTES -> ToolError("The screenshot is too big. Try a smaller width or height.")
```

Use `websockets.sync.client.connect` (already a dependency, used at `hermes.py:89`). Copy the connection/`send`/`drain` structure from `uicheck.py:103-190`; do not copy its census/click/replay code.

**New tool in `luminite/tools.py`**

```python
"screenshot": (_fn("screenshot", "Take a screenshot of a web page on localhost or of an HTML/SVG/image file in the workspace and look at it. Use it after you change something visual. width/height in pixels (default 1280x800), wait_ms to let the page settle (default 800).",
                   {"target": S, "width": I, "height": I, "wait_ms": I}, ["target"]), screenshot, _gate_screenshot)
```

`_gate_screenshot(a, ctx)`: calls `shots.target_url` (so a bad target is refused before any card), returns `{"summary": f"screenshot {a['target']}", "detail": f"Opens {url} in a hidden browser window at {w}x{h}. Pages can run their own scripts.", "key": a["target"]}`.
`screenshot(a, ctx)` runs `shots.capture`, stores the image for the agent loop with `ctx.setdefault("images", []).append({"id": r["id"], "label": f"Screenshot of {target} ({w}x{h})"})`, and returns text: `"Took a screenshot of <target> at WxH. The picture follows."` plus, if there are console problems, `"\nPage problems:\n- ..."`.

**Approvals:** `DEFAULT_POLICY["screenshot"] = "ask"` (`approvals.py:26-32`) - it starts a browser and runs page scripts, so it asks the first time; the user may choose "Always allow this" for that exact target only (existing scoped key `screenshot:<target>`, `approvals.py:112`). No danger pattern needed. It is hidden from the model when `shots.find_browser()` is None: in `agent._builtin` filter `names` (`agent.py:87`).

**Handing the image to the model (`luminite/agent.py`)**

- After the tool message is appended (`agent.py:142`), drain `ctx.pop("images", [])`. For each: if `vision.enabled` and `vision.chat_model_sees(s)`: append `{"role":"user","content":[{"type":"text","text": label},{"type":"image_url","image_url":{"url": data_url_of_jpeg}}]}` - exactly the idea of `sight.image_message` (`sight.py:98-100`) and Lumi's "next message" trick (`llm_scr.py:3590-3591`), because a tool result can only be text. Else call `vision.describe` and append the description as one more `user` text message `"[Screenshot description from a vision model (<model>): ...]"`. If both fail, append `"[The screenshot was taken but could not be looked at: <reason>. Say so; do not guess what it shows.]"`.
- Keep at most the **latest 2** image messages in `messages`; replace older ones with the text `"[earlier screenshot omitted]"` (own design, to cap context and request size; **inference** that this is needed on 24-round turns).
- The `tool` end event gets an extra `"image": "<shot id>"`; the UI shows a thumbnail fetched from a new `GET /api/shots/{id}` (id must match `[0-9a-f]{12}`, serves `paths.sub("shots")/<id>.jpg`, token required).
- Persona: when the tool is available, add one sentence to `persona.WORK_PROMPT` (`persona.py:40-47`): "After you change something people look at, take a screenshot and check it before you say it's done." Keep it conditional, like `with_tools` at `persona.py:184`.
- The Hermes engine is not given this tool (Hermes has its own browser/tools). Nothing to do there.

**Not doing:** capturing the Lumi-Nite window itself. pywebview has no screenshot API and Pillow is not a dependency. Open question 3 covers it.

**Tests** (new `tests/test_shots.py`; no real browser):

- `test_target_url_rules`: `http://127.0.0.1:8000/` ok; `http://localhost:3000/x` ok; `http://example.com` -> `Refused`; `file:///C:/Windows/win.ini` -> `Refused`; `../secret.html` -> `Refused`; `app.exe` -> `Refused` (suffix); a real `index.html` in the `repo` fixture -> a `file:` URL.
- `test_screenshot_is_asked_by_default`: `approvals.DEFAULT_POLICY["screenshot"] == "ask"`; `tools.call` with an `ApprovalManager` whose `on_request` answers `deny` -> `(False, "Not done: ...")` and `shots.capture` is never called (monkeypatch it to raise).
- `test_screenshot_tool_result_and_image_queue`: monkeypatch `shots.find_browser` -> `"x"` and `shots.capture` -> writes a small JPEG-magic file and returns the dict; `tools.call` -> `(True, text)` and `ctx["images"]` has one entry.
- `test_turn_shows_the_screenshot_to_a_vision_model`: provider model `fake-vision`, `vision.native="yes"`, user text "take a screenshot of index.html" (add this keyword to `fake_llm._plan`: returns tool `screenshot {"target":"index.html"}`); after the tool result, the next request's last message is a list with an `image_url` part; final reply mentions the image; `answer="once"` approves.
- `test_turn_describes_the_screenshot_for_a_blind_model`: `fake-model`, `native="no"`; the next request has a text message starting `[Screenshot description` and no image part.
- `test_old_screenshots_are_dropped`: run a scripted multi-screenshot turn (fake plan loops three times; add `"screenshots x3"` keyword) and assert at most 2 image parts in the last request.
- `test_no_browser_hides_the_tool`: `find_browser -> None` -> the `tools` list in the request has no `screenshot`.
- `test_shots_route`: valid id served, bad id 404, no token 401.

### Step 3 - Fallback models and cooldown (gap 3)

**New `luminite/model_health.py`** (port of `llm_health.py:25-26,78-92,105,145-170`, trimmed)

```python
COOL_BASE_S = 60; COOL_MAX_S = 300
UNAVAILABLE_STATUSES = {404, 410, 429, 500, 502, 503, 504, 529}
def note_failure(model: str, err: llm.LLMError) -> bool    # True if err.status in UNAVAILABLE_STATUSES or err.retryable; sets cooldown 60 s doubling to 300 s per streak; False for 400/401/403 (a bad request or key fails on every model)
def note_ok(model: str) -> None
def cooling(model: str) -> bool
def order(models: list[str]) -> list[str]                  # free models first, cooling ones last, none dropped (llm_health.py:167-170)
def reset() -> None                                        # tests call it; also add it to tests/conftest.py `home` fixture
```

In memory only, thread-safe (a `threading.Lock`).

**`luminite/llm.py`**: new `def stream_chain(s: dict, messages, tools, on_text, cancel, models: list[str]) -> dict`. For each model in `model_health.order(models)`: build a `Client` with the same kind/base_url/key, call `.stream(...)`; on `LLMError` that `note_failure` accepts and is not the last model **and no text has been passed to `on_text` yet** (track with a flag, like Lumi's `partial_reply`, `llm_scr.py:1393`), try the next; otherwise raise. Return the result plus `result["model"]`. Models list = `[provider.model] + settings["fallback_models"]`. Defaults: `fallback_models` empty for non-NIM providers; for NIM the default in DEFAULTS is Lumi's list `["nvidia/nemotron-3-ultra-550b-a55b", "meta/muse-glimmer-30b", "mistralai/mistral-large-4-1t-a52b"]` (`llm_scr.py:1292-1293`). Image turns use `vision.models` as their chain instead (do not reuse `fallback_models`: `nemotron-3-ultra` rejects images, `sight.py:25`).

Slow-start: add `first_token_s` (default 8, 0 = off, `character_config.yaml:218`) and `stall_s` (default 20, `:222`) to `Client.stream` as read-deadline checks on the SSE iterator: raise `LLMError(..., retryable=True)` if no line arrives within `first_token_s` before the first content/tool delta, or within `stall_s` afterwards. Apply both only when another model remains in the chain (Lumi: "not used ... for the last model in the chain", `character_config.yaml:216`). New settings: `"first_token_s": 8, "stall_s": 20` at top level of DEFAULTS. Note `httpx` read timeout is per read, so implement the deadline with `httpx.Timeout(read=first_token_s)` for the first read is not enough once streaming starts; simplest is to run the iteration in the same thread and check `time.monotonic()` between lines, and set the httpx read timeout to `min(180, stall_s)` while a fallback remains **(inference, verify with a fake slow server)**.

`agent._builtin` (`agent.py:107`) calls `llm.stream_chain(...)` instead of `client.stream`. Emit one new event `{"type":"notice","text":"<model> was busy, so <next model> answered."}` (UI shows it as a dim line) when a fallback answers; add the case to `app.js:293-333`.

`_explain` 429 text becomes: "Every model I could ask is busy right now (HTTP 429). Try again in a minute." when the chain is exhausted.

**Tests** (new `tests/test_fallback.py`):

- `test_busy_model_falls_back`: `fallback_models=["fake-model"]`, provider model `fake-busy` (always 429) -> the turn finishes with the normal reply; `calls` show `fake-busy` first, `fake-model` second; a `notice` event was emitted.
- `test_cooldown_skips_the_busy_model`: second turn goes straight to `fake-model` (only one new call recorded for `fake-busy`... i.e. none).
- `test_bad_key_does_not_fall_back`: fake returns 401 for model `fake-401` -> error event, `fallback` model never called.
- `test_no_fallback_after_text_started`: fake model that streams text then drops the connection -> error raised, second model not called.
- `test_slow_first_token_falls_back`: `first_token_s=0.3`, `fake-slow` sleeps 2 s -> falls back; last model in the chain is never cut short.
- `test_health_order`: unit test for `order`/cooldown doubling/`reset`.

### Step 4 - Always finish with an answer (gap 4)

In `agent._builtin`, replace the `for/else` branch (`agent.py:149-151`): when the rounds are used up, make **one more** call with `tools=None` (tools removed entirely, not `tool_choice:"none"`, as Lumi did and explained at `llm_scr.py:3646-3658`) after appending `{"role":"user","content":"[You've used all your tool steps for this message. Tell your user what you did, what's still not done, and what you'd do next. No more tools.]"}`; stream it into `said` and `emit`. Keep the old canned sentence only if that call fails. Lower `MAX_TOOL_ROUNDS` is **not** part of this plan.

Tests (in `tests/test_agent.py`): `test_round_limit_still_answers` - monkeypatch `agent.MAX_TOOL_ROUNDS = 2`, use a fake plan keyword `"loop forever"` that always returns a `read_file` call unless the request has no `tools` key, in which case it answers `"Here's where I got to."`; assert the final reply contains that text and the last request has no `tools`.

### Step 5 - Hermes: approval mode and fallback models (gap 5)

In `luminite/hermes.py` add `def sync_config(s: dict) -> dict` that reuses the login logic in `credential_url` (`hermes.py:48-82`). Refactor: extract `_authed_client(s) -> (httpx.Client, base)` returning the logged-in client (cookies kept) so both functions use it. Then `PUT {base}/api/config` with body (same shape as Lumi `hermes_ws_bridge.py:869-889`):

```json
{"config": {"fallback_providers": [{"provider": "<HERMES_PROVIDER_IDS[kind]>", "model": "<m>"}, ...],
            "approvals": {"mode": "manual"}}}
```

Do **not** send `personalities` or `mcp_servers` (Lumi-Nite has no use for them). Call `sync_config` at the start of `hermes.run` before `session.create`, at most once per 10 minutes per URL (module-level timestamp), and swallow failures into a one-line `notice` event ("Couldn't update Hermes' settings (HTTP 403). Carrying on."). Do not fail the turn.

Settings (`hermes` block, `settings.py:37`): add `"approvals_mode": "manual"` (validated: manual/smart/off, default manual as Lumi `hermes_ws_bridge.py:825-830`) and `"fallback_models": ["minimaxai/minimax-m3.1-flash", "nvidia/nemotron-3-ultra-550b-a55b"]` (`hermes-pi-config.yaml:23-26`). Reject `"off"` unless it is explicitly chosen by the user in Settings; Lumi-Nite's own approval layer still answers every `srq-approval` (`hermes.py:156-167`), so `off` would make Hermes stop asking us entirely: **do not offer `off` in the UI**; validate only `manual` and `smart`. This keeps approvals as strict as today.

Tests (extend `tests/test_hermes.py`, which already has a fake gateway): `test_sync_config_sends_manual_and_fallbacks` (fake dashboard records the PUT body), `test_sync_config_failure_does_not_stop_the_turn`, `test_sync_config_rate_limited`. **I did not read `tests/test_hermes.py`; the implementer must look at how its fake gateway is built before writing these.**

### Step 6 - Attachments through Hermes (gap 6)

In `hermes.run` after `session.create` and before `prompt.submit` (`hermes.py:214,229`): for each image in `files`: `gw.rpc("image.attach_bytes", {"session_id", "content_base64": <b64 of the file>, "filename": name})` -> `{"path"}`; for each text file: `gw.rpc("file.attach", {"session_id", "data_url": "data:<mime>;base64,...", "name": name})` -> `{"ref_text"}`, appended to the prompt text on new lines. If any attach fails: `gw.rpc("image.detach", {"session_id", "path"})` for the images already queued, then raise `HermesError("Couldn't give the files to Hermes (<reason>).")` (same recovery as `app.js:3972-3990`). These RPC names come from Lumi's client (`hermes_tui_gateway_client.js:204-216`); I did not see Hermes' own source. Text-file contents are already inlined in the message by step 1, so for text files you may skip `file.attach` entirely and only send images; choose that (simpler) unless a file was cut at the 15,000-char cap, in which case use `file.attach`.

Tests: in `tests/test_hermes.py` extend the fake gateway to answer `image.attach_bytes` with `{"path": "/tmp/x.png"}` and record calls; assert the attach happens before `prompt.submit`, and that a failing attach produces `image.detach` and an error event.

### Step 7 - Don't lose the prompt (gap 7)

`static/app.js`: keep the sent text in a variable. In the submit handler (`app.js:411-417`), do not clear the textarea until the first stream event arrives; in `send`, on an `error` event received **before any text/tool event**, or on a caught fetch error, put the text back into the textarea if it is empty (Lumi does the same for failed attaches, `app.js:4033-4035`) and restore the tray files (`restore()` in the new `attachments.js`). Also keep the unsent draft in `sessionStorage` (wrapped in try/catch like `api.js:7-11`) so a reload keeps it. Server side nothing changes: the user message is already saved to history before the model runs (`agent.py:59`); change it so a `Busy` rejection happens before that (it does, `agent.py:49-50`).

Tests: JS has no test harness in this repo, so verify by hand (section 6). Add one server test: `test_busy_turn_does_not_write_history` (hold `agent._turn_lock`, POST `/api/chat`, expect an `error` event and no new history entry).

### Step 8 - Hermes inactivity timeout (gap 8)

`hermes.run` (`hermes.py:230-242`): keep `TURN_TIMEOUT_S` as the hard cap, but track `last_event = time.time()` updated in `on_event` for every event, and raise `HermesError("Hermes went quiet for 10 minutes, so I stopped waiting.")` when `time.time() - last_event > INACTIVITY_S` (600, the same as `run_command`'s maximum timeout, `tools.py:159`). Tests: `test_hermes_inactivity` with a fake gateway that sends `gateway.ready` then nothing, with `hermes.INACTIVITY_S` monkeypatched to 0.5; expect an error event within a few seconds.

### Step 9 - Repeated tool-call guard (gap 9, new design)

In `agent._builtin`, keep `seen = {}` per turn keyed by `(name, json.dumps(args, sort_keys=True))` for tools whose **default policy is "allow"** only (`approvals.DEFAULT_POLICY`, read-only tools). When the same key is called a 3rd time in one turn, skip running it and return: `"You already ran this exact call twice and got the same result. Use that result, or try something different."` (still emitted as a tool event, still counted in `used`). Never apply it to tools whose policy is ask/deny, so it cannot change what approvals see. Test: fake plan keyword `"read the same file"` returns the identical `read_file` call every round; assert the third call's tool result is the guard text.

### Step 10 - Context cap inside one turn (gap 10, new design)

Before each `client.stream` in `_builtin`: if the sum of `len(content)` of all `tool` messages in `messages` exceeds `CONTEXT_TOOL_CHARS = 120_000`, replace the content of the **oldest** tool results (keeping the last 3 intact) with `result[:1500] + "\n[... older output shortened to save space]"` until under the limit. The emitted UI events and history are unaffected. Test: build `messages` directly and call the helper `_compact(messages)`; assert order, that the last 3 tool messages are untouched, and the total shrinks.

### Step 11 (later, optional) - PDF text

`uploads.sniff` accepts `%PDF` magic only if `import pypdf` works; text extraction with at most 30 pages (`uploads.py:19,55-64`). Do not add `pypdf` to `requirements.txt`; offer it as a component in `luminite/components.py` **(I did not read components.py; check how it installs optional parts before doing this)**. If missing, the error stays "I can't read that kind of file. Images and text files only."

---

## 5. What to leave, and why

- `lumi_mcp.py` and the whole MCP bridge: every tool in it is a Lumi feature (outfits, rooms, art, games, Pi). Lumi-Nite's builtin engine dispatches tools directly (`agent.py:137`), and its Hermes engine uses Hermes' own tools.
- Singing, room life, environments, motion, printer, Minecraft, Pi dashboard: out of scope for Lumi-Nite by decision.
- `chat_files.py` (the character sending files into chat): not in the priorities, and it relies on Lumi's storage folders.
- `sight.py` shared-screen frames, reference images, `save_photo`, `look_at_photo`: companion/room features.
- Lumi's NIM rate limiter (`NVIDIA_NIM_RATE_LIMITER`, a "40 per minute" key budget, defined a little above `llm_scr.py:1273`; I did not read its exact lines): Lumi serves several callers at once. Lumi-Nite has one turn at a time; the cooldown in step 3 is enough.
- Lumi's `MAX_TOOL_ROUNDS = 6` (`llm_scr.py:1524`): chat-sized; coding needs Lumi-Nite's 24.
- Hermes personality sync and the `mcp_servers` config entry (`hermes_ws_bridge.py:869-889`): Lumi-Nite sends its persona as a prompt preamble (`hermes.py:225-229`) and has no MCP server.
- Inline base64 in the chat request (Lumi's way, `app.py:629-630`): replaced by a separate capped upload route, which keeps `/api/chat`'s small JSON body and the existing `_read_capped` pattern.
- Capturing the Lumi-Nite window itself, and any Pillow dependency: not available without a new dependency; see open question 3.

---

## 6. Order of work and how to verify each step

Always: `python -m pytest tests -q` must pass before moving on. Then run the real app against a scratch data folder so settings and uploads never touch the real one:

```
set LUMINITE_HOME=C:\temp\lumi-nite-test
python -u -m luminite.main --serve
```

(`--serve` runs the server without the native window; if `main.py` prints a URL with `#t=<token>`, open it in a normal browser tab - the API only answers when the token is in the page. I did not read `luminite/main.py` fully: check its `--serve` output.) For a model, either run `python tests/fake_llm.py --port 8099` and set provider `llamacpp`, base URL `http://127.0.0.1:8099/v1`, model `fake-vision`, or use the user's own NIM key (free models only).

| Step | Tests to run | What to look at in the UI |
|---|---|---|
| 1 uploads + vision | `pytest tests/test_uploads.py tests/test_agent.py -q` | Click the paperclip, attach a PNG and a .md file: chips show with thumbnails; send: the user bubble shows the thumbnail; reply mentions the image (fake-vision) ; reload the window: the thumbnail comes back from history. Attach a .exe: the tray shows "I can't read that kind of file". Attach a 7 MB image: refused with the size message. Set model `fake-model` + vision native "no": a dim "Looking at ... with ..." tool row appears and the reply quotes the description. Check `LUMINITE_HOME\uploads` has only `<12hex>_<name>` files. |
| 2 screenshots | `pytest tests/test_shots.py -q` | With a workspace holding `index.html`, say "take a screenshot of index.html": an approval card appears (tool `screenshot`, detail says it opens a hidden browser); allow once; the tool row shows a thumbnail; the reply describes it. Try "screenshot http://example.com": refused with the localhost message and no card. Confirm no leftover browser processes and an empty profile folder after. |
| 3 fallback | `pytest tests/test_fallback.py -q` | Provider model `fake-busy`, fallback `fake-model`: the reply arrives, with a dim notice line saying which model answered. A second message goes straight to the fallback. |
| 4 round limit | `pytest tests/test_agent.py -q -k round_limit` | Say "loop forever" with the limit lowered in a scratch run: the turn ends with a real summary, not the canned sentence. |
| 5-6, 8 Hermes | `pytest tests/test_hermes.py -q` | Needs a real Hermes dashboard to see for real; otherwise state "not checked against a real Hermes" in the commit message. |
| 7 prompt kept | manual | Start a turn, send a second message while busy: the second text reappears in the box with a "Still working on the last message." error. Kill the server mid-send: text is restored on error. |
| 9-10 loop guard, compaction | `pytest tests/test_agent.py -q` | Scripted run only; no UI change. |

End each step with `python -m pytest tests -q` and a short commit. Do not touch the user's real `%APPDATA%\LumiNite` folder while testing.

---

## 7. Open questions

1. **Inline image size limits on NIM.** Lumi sends 1600 px JPEGs (quality 0.85) inline as `data:` URLs to `z-ai/glm-5.3-flash` and the other vision models (`attachments.js:7-8`, `sight.py:44`) and that works for Lumi, but I found no documented per-model size limit in the code. The 6 MB upload cap is a Lumi-Nite choice; the request itself may need a lower edge (e.g. 1280 px) if a model rejects large bodies. Test with real models.
2. **Do the three ids actually take images today?** I only know what Lumi's code and comments say (`sight.py:24`, `character_config.yaml:755,760-763`, `uicheck.py:328`); comments are dated late October/early November 2026. I did not call NIM. `minimaxai/minimax-m3.1-flash` appears as a vision fallback only in `uicheck.py:328`, so it is not in the default list here.
3. **Screenshot of the Lumi-Nite window itself.** Not planned. Options without Pillow: `pywebview` has no capture call that I know of **(inference)**; a Windows-only route (PowerShell `System.Drawing`) would be an extra gated tool and I did not design it. Decide whether it matters.
4. **Which browser is on the user's machine.** `find_browser` assumes Edge or Chrome in Program Files, copied from `uicheck.py:92-97`. Edge ships with Windows 11, but I did not check the packaged `Lumi-Nite.exe` environment.
5. **`--host-resolver-rules` and the other Chrome flags in step 2** are from memory, not from Lumi's code (`uicheck.py` does not use them). Verify them in a manual run.
6. **Hermes `tool.complete` has no `ok` field read.** Lumi-Nite always reports success (`hermes.py:196`); I did not find the real payload shape, so I did not plan a fix.
7. **`tests/test_hermes.py`, `luminite/main.py`, `luminite/components.py`, `luminite/persona.py` (beyond `system_prompt`) and `static/style.css`** were not read in full; steps that touch them say where to look first.
8. **Whether `vision.native = "auto"` is right for users on a local model.** Ollama vision-capable models cannot be detected from `/models` in the code I read; the plan makes the user set `vision.local_model` explicitly.
9. **Images in group-style follow-ups** (Lumi looks at images only on the first reply, `app.py` around lines 1229-1237) do not apply here: one turn, one speaker.
10. **Body size of `POST /api/uploads`**: `_read_capped` stops reading at the cap but uvicorn may already have buffered some; fine at 6 MB, but I did not measure it.
