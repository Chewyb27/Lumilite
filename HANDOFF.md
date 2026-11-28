# HANDOFF — Lumilite remake

Written for a model that has never seen the original conversation. Keep it current after every milestone.

## Latest: 2026-11-28 (evening), Model loading: no memory-mapping when the model is all on the card

Why: the user measured the bundled llama-server holding ~5.9 GB of memory with Bonsai entirely on the GPU (the
mapped file stays in the working set on Windows); `-lm none` (this build's --load-mode, its --no-mmap) drops it to
0.8 GB with the same VRAM and speed, but commits the full model size, so it can fail with a small page file.

- `local.chat.load`: auto | low_ram | mmap (default auto; old settings files merge to auto; validated). Settings ->
  This PC, "Model loading" under the context controls.
- `local_server::no_mmap(load, all_on_gpu, supported)` and `args(m, cfg, no_mmap)` append `-lm none`. All on GPU =
  device gpu, or split with offload 0. `supports_load_mode` runs `--help` once per binary (path, size, mtime);
  the pinned build (`.build` ends with TAG) skips the check. `LUMINITE_LLAMA_SERVER` runs another llama-server
  (testing older/self-built builds; nothing in the UI sets it).
- Fallback (Auto only): `watch_low_ram` waits for /health; if the process stops first or isn't healthy in 240 s,
  it is restarted once without the flag on the same port (server.log keeps both attempts, setup.log the reason),
  and `status().note` carries a message the UI shows. While that retry is pending status says "starting", not
  "failed". `GEN` makes a watcher from an earlier start/stop do nothing. Low RAM failures get a page-file hint.

Verified on the 3060 Ti desktop (data copy in a scratch LUMINITE_HOME, Bonsai, ctx 4096, q4_0), started from the UI:
all on GPU Auto 0.81 GB working set (1.01 after generating), 7347 MiB VRAM, 54.6 tok/s vs Memory-mapped 5.86 GB,
7347 MiB, 52.9 tok/s; 14/64 layers in RAM: Auto = mmap 5.98 GB, Low RAM 2.10 GB. Fallback with a wrapper that fails
on `-lm none`: one restart, note shown (autostart and Start button); Low RAM showed the error, no retry. cargo
test 45. Not verified: a real page-file failure; an older build without --load-mode in the app (unit test only).

## Earlier: 2026-11-28 (later), new Neri/Ember avatars, 60 s backup wait, Retry, Fish Audio clip

- New `assets/avatars/neri.vrm` (30 MB) and `ember.vrm` (66 MB) from the user's updated Neri_cb2 / Mika_cb (same
  checks and `pack_avatar.py`). A character still wearing an earlier bundled avatar (size matches `preset_bytes` or
  `EARLIER_AVATARS`) gets the new one at startup; an avatar the user chose is never replaced.
- `llm::FIRST_TOKEN_S` 8 -> 60; Settings -> Brain shows 60. Once (`migrated.first_token_60`), a saved 8 in the shared
  or a character's provider becomes 60; other values (Reina's 120) stay.
- Chat errors get a Retry button (`addError` in app.js). `agent::run_turn` doesn't save the message again when the
  conversation's last entry is the same unanswered user message. For provider `local`, "No model is set" now says
  the model on this PC isn't running.
- Settings -> Voice: Fish Audio explains it's much better quality but needs a voice made on fish.audio from a clip,
  and where to get one. The voice designer has "Save a clip for Fish Audio": `tts::fish_reference_clip` reads
  FISH_LINES in the designed voice and joins them (~40 s, 24 kHz WAV), `POST /api/voice/fish-reference` saves it
  through a Save dialog (`LUMINITE_TEST_SAVE_DIR` skips the dialog in tests).

Verified (copy of the user's data, `LUMINITE_HOME=D:\Bonsai\migrate-home`): Ember's old bundled avatar replaced, Neri's
own kept; 8 -> 60, 120 kept; error -> Retry -> one saved copy, one bubble; real Chatterbox clip 39.3 s with speech in
every second; screenshots of both voice sections; cargo test 42; full build, installer 99.8 MB. Not verified: the
Save dialog by hand; uploading the clip to fish.audio.

## Earlier: 2026-11-28, preset avatars, Ember, and a workspace per character

The user asked for Reina, Neri and Mika to come with their avatars (their builds Reina_cb, Neri_cb2, Mika_cb) and
voices, selected by default; Mika renamed Ember; and each character's workspace folder to be her own like her model.

- `assets/avatars/{reina,neri,ember}.vrm` (34 / 30 / 64 MB) made from the user's builds with `scripts/pack_avatar.py`:
  4K normal maps to 2K, thumbnail 512, PNGs recompressed (197 -> 128 MB); meta name set, redistribution and
  modification allowed with credit (the builds had VRoid's "no redistribution" defaults), sexual/violent/political
  use still not allowed; material/image names lose the builder's "Lumi_" prefix. Checked before bundling: metadata,
  material, mesh and image names hold only VRoid (N00_) and builder (CB_) parts, no file paths or unrelated terms.
  Installer: 97.6 MB (updater cap raised to 512 MB).
- Presets get `avatars/avatar.vrm` (the one file GET /api/avatar serves) and `voices/reference.wav` when created,
  and existing preset characters without their own get them at startup; one the user chose is never replaced.
- Mika -> Ember (`id`, name, palette, `assets/voices/ember.wav`); `migrate_mika` renames an existing folder once,
  keeps memories, conversations and a renamed name. The general "Ember" palette became "Cinder" in the same pass.
- `workspace` and `recent_workspaces` are character keys with a shared default (same as `provider`).

Verified: fresh install in an empty folder (three presets with avatar + voice, all three rendered in the room);
upgrade on a copy of the user's real data (Mika -> Ember with her memory file, voice, and the new avatar; Reina,
Neri and Vire kept their own avatars; characters_made updated); workspaces per character across switches;
cargo test 40 pass; full build + installer. Not verified: the Cinder move on a real install that used it.

## Earlier: 2026-11-27, Settings -> This PC: run a model locally, with memory and speed bars

Why: testing Bonsai 2.5 27B for Lumilite on the user's RTX 3060 Ti showed Bonsai (6.3 GB) and Chatterbox on CUDA
(~3.5 GB) don't share 8 GB, and that Windows silently spills instead of failing (100 -> 8.5 tokens/s once the avatar
took the last 110 MB). The user asked for a configurator in Settings and setup: bars for graphics memory, memory and
comparative speed, choices that don't fit disabled, CPU as its own option, sliders for context and MoE offload, and
Lumilite downloading and running the model itself from a curated list.

Done (branch `claude/local-configurator`, not pushed): `local_plan.rs` (catalog + estimate, fitted to
`llama-fit-params` dry runs within 10%; 11 tests), `local_server.rs` (Prism llama.cpp build pinned + SHA-checked,
model via model_fetch, start/stop in a kill-on-close job object, real-hardware check before every start, autostart
model-then-voice), provider kind `local`, `local.*` settings, voice device from the setup, `static/local_config.js`
in Settings ("This PC") and as setup stage 6. Docs: docs/local_models.md (top), docs/architecture.md.

Verified (separate copy, `LUMINITE_HOME=D:\Bonsai\nite-home`, its own components folder, `LUMINITE_FAKE_HW` for an
idle 8 GB / 32 GB PC): bars and legends; Bonsai GPU picked -> voice auto moves to the processor; context slider
stops at 16K with struck-out sizes; GPU voice disabled with "needs 3.2 GB more"; Qwen3.6 split offload refuses
below 29 of 40; per-option reasons; the server build download (GitHub, checksum, unpack, cleanup) in the app;
Start and autostart both refused on the real, busy GPU with a plain message; setup stage 6 renders; cargo test 40 pass.

Then verified on real hardware (user's Lumilite closed, another Chatterbox still on the card): Qwen3.5 4B downloaded
through the app (2.6 GB, two dropped connections resumed, checksum passed; single connection, ~12 min), started as
card + memory (6 of 32 layers on the card, 8K context, chosen by the page to fit), and Neri answered fib(10) = 55 via
read_file through provider `local` in 14 s (prompt 834 tokens/s, 9-10 tokens/s). Estimate vs real: card ~1.1 GB vs
1.1-1.4 GB. Speed for layers in memory was underestimated (6 vs 9.5): dense layers now use their own efficiency.
Force-killing the app ended llama-server and freed its memory (job object). Picking card + memory now starts at
the fewest layers in memory that fit (it started at all of them). Start refused twice when other programs' card use
rose between the page's estimate and the press: correct, but at the edge the page can show a fit that Start refuses.

Not verified: Chatterbox CPU/GPU switching via the setup; CUDA 12.4 and CPU-only builds; the Brain page's "The model
Lumilite runs" entry by eye; Bonsai or Qwen3.6 started through the app (no room on the card during the test).
Speech figures (3.5 GB card / 3.2 GB memory, 2x vs 0.5x real time) were measured on this PC only.

## Earlier: 2026-11-26, the avatar's hands stay out of the hips

The user reported the hands clipping through the outfit into the hips when the arms hang at the sides (the Mixamo
clips assume other proportions than a VRM's narrow shoulders). `avatar_anim.js` now measures the model's outline
from the knees to the waist once (its own skinned meshes, arms/head/hair left out, so skirts and holsters count) and
each frame swings an arm out at the shoulder, about the body's forward axis, just far enough for the lower forearm,
wrist and fingertips to clear it (at most 20 degrees, eased in and out). Hands in front of or behind the body are
left alone. Verified in the browser pane on copies of Neri and Reina with the user's clips: Neri's hands went from
buried in the shorts/holster to beside them (about 5-9 degrees); Reina's from inside the coat hem to beside it
(1-7 degrees). An earlier try that also tested the elbow over the whole torso swung Reina's arm out to the cap
(her idle sways the chest over the hips), hence waist-down only. Not checked: wave/shrug/thinking one-shots by eye.

## Earlier: 2026-11-25, the built-in agent keeps going, checks its work, and waits less

The user reported the built-in engine stopping after one of its first messages about a task. Their conversations
showed why: replies like "Let me read both files." with no tool call (the loop ended on any reply without one, and
WORK_PROMPT told it to "say in a sentence what you're about to do"), and one reply claiming a fix and a commit
that no tool made. Done:

- **Keeps going** (`agent.rs`): `stalled()` + a one-off nudge (see docs/architecture.md); WORK_PROMPT rewritten
  (act, don't announce; keep going; batch independent calls; never claim unmade changes; check before done).
  Round limit 24 -> `agent.max_rounds` 40 with a closing summary call; repeated identical calls get a note;
  context trimming; earlier replies carry a tools-used note so it knows what it did last turn.
- **Tool calls written as text**: Qwen / Nemotron / Mistral formats as well as GLM's, also found at the end of the
  reasoning when the reply is empty. max_tokens 4096 -> 8192 (back to 4096 for a model whose provider refuses it);
  a call cut off by the limit says so and suggests writing in parts.
- **Faster**: the NIM backup chain races instead of abandoning the slow request. Reina's `first_token_s` is 120 in
  her character.json, so for her the race only starts after 2 minutes: lowering it (8-15) is the user's call.
- **Checks its work** (`shots.rs`, `tools.rs`): screenshot takes `actions` (click, hover, type, press, scroll,
  wait, eval), `full_page`, `selector`; the result lists each step, the page title and visible text, script errors
  and failed requests (Network domain). SHOT_HINT says how to check UI, dev servers and renders.
- Verified: `cargo test` 25 pass; new `tests/e2e_agent.py` (announce -> nudge -> read_file; no nudge on a
  question; Nemotron text call; race answered by the backup in 1.1 s; type/click/eval on a page in headless Edge)
  and `tests/e2e_api.py` pass against `tests/fake_llm.py`. Not verified: a real NIM model end to end, the UI label
  "is carrying on" in the window.

## Earlier: 2026-11-24 (later), memory, speed, layout, animations, Git window, code panel

The user reported: 4-5 GB in each WebView2 process, slow "reading" on NIM GLM 5.3 Flash, almost no thinking text,
speech only at the end, chat and avatar stacked, poor procedural poses, the parallax camera. Asked for: fixes, a Git
window like Lumi's (Git button), a code panel swappable with the mind map, Lumi's lighting. All done:

- **Memory**: the avatar was reloaded on every Settings close and only its geometry freed (textures stayed on the
  GPU). Now `avatar.rev` keys reloads and `VRMUtils.deepDispose` frees everything. Mind map capped at 30 fps and
  pixel ratio 1.25. MediaPipe/parallax removed (headtrack*.js, vendor/mediapipe). Not measured in the real WebView2
  window yet: ask the user to check Task Manager after a while.
- **Speed**: NIM's queue (29-60 s to the first byte, same from Python). Lumi's fallback chain ported to `llm.rs`
  (first_token_s 8, fallback_models, 2-minute cool-down), bounded reasoning_effort, no gzip on streams, recalled
  memories moved out of the system prompt. `--bench-llm` measures.
- **Thinking/speech**: reasoning_content streams as `reasoning` events (thinking blocks in chat, saved with the
  reply); speech per sentence while streaming.
- **Layout**: conversations | chat | room | panel (Mind | Code).
- **Avatar**: `avatar_anim.js` + `animations.rs` (see docs/architecture.md); avatar_motion.js, body_collision.js and
  tests/room_pose_test.mjs removed. Lights = Lumi's basic room.
- **Git window**: `git_ui.rs` + `git_panel.js`. **Code panel**: `LiveCode` in agent.rs + `code_view.js`.
- **Voice**: environments are made with the real Python's `-m venv` (uv's venv launcher points at the 3.11 link,
  which some PCs refuse, os error 448); a venv whose python won't start is made again.
- Verified in the browser pane on a copy of the user's data: clips copied from Lumi and baked (7), wave and thinking
  clips play, a real NIM turn (GLM slow -> Nemotron answered), live code panel diff after an edit_file approval, Git
  window stage/commit/history in a scratch repo. `cargo test` 21 pass. Installer 15.3 MB.

## Earlier: 2026-11-24, the native rewrite (branch `remake`, not pushed)

The user asked for: a rewrite in something lighter (Rust), choosing the install location and where voice goes, an
orbit camera, natural procedural movement timed with speech (no AI model), Lumi's progress bubbles and extra chat
info, an icon, and (mid-way) Lumi-style conversations in a collapsible sidebar. All done; details below.

1. **Backend is Rust** (`src/`, 27 modules, `cargo build`). Same `/api` as the Python app, so the UI carried over.
   tiny_http (thread per request), ureq, tungstenite, wry/tao, rfd, windows-sys. No async runtime, no Python in the
   app. The Python package `luminite/` and its pytest suite are gone (history has them, commit `10bd33c`).
   Keys: Win32 Credential Manager, targets `<name>@LumiNite` (the names Python's keyring used, so old keys are
   found). Discord is a native gateway client (no discord.py). Voice model downloads are native
   (`model_fetch.rs`: Range resume, SHA-256). The two voice engines stay Python in `engines/`.
2. **Where things go.** `paths.rs` + `storage.rs`: data folder and voice ("components") folder, kept in
   `%APPDATA%\LumiNite\locations.json`. Setup stage 1 is Storage; Settings -> Storage moves folders (voice moves in
   the background with progress, then the venvs are reinstalled on Continue because they can't be moved). Upgrades:
   with no locations.json and an old `%APPDATA%\LumiNite\componentsoice_setup.json`, voice stays there. The
   installer's folder page always shows (`DisableDirPage=no`).
3. **Chat**: `static/task_bubbles.js` (from Lumi) driven by new SSE `phase` events and tool ids/durations; estimates
   in `<data>/task_times.json` (server-side because the window's origin changes each launch). Timestamps, a stats line
   per reply.
4. **Room**: orbit camera in `room.js` (drag / wheel / pinch / right- or Shift-drag pan / double-click or button reset /
   drift back after 25 s, optional), idle frame-rate cap, configurable pixel ratio.
5. **Motion**: `static/avatar_motion.js` rewritten (see its header). Two-bone IK, beat detection (Lumi's rule), word
   cues from the clip text (`app.js` passes each clip's text and duration through `room.speak`), visemes from
   frequency bands, camera-following head, idle habits and resting poses. Settings -> Avatar has energy / gestures /
   habits / camera / smoothness.
6. **Icon**: `assets/icon/` (SVG source, PNGs, multi-size ICO); exe resource id 1 (also the window icon), installer
   icon, favicon (`static/icon.svg`).
7. **Conversations**: `src/conversations.rs` + `static/sessions.js`. Old `history.json` becomes the first
   conversation (renamed to `history.before-conversations.json`). Each remembers its folder and restores it.

### Verified for real (this PC)
- `cargo test` 18 pass; `node tests/room_pose_test.mjs` passes; `tests/e2e_api.py` against `tests/fake_llm.py` passes
  (turn with approval, refused force push, mind map, reflection, memories, task times, conversations).
- In the browser pane with the user's VRM (copied into a throwaway `LUMINITE_HOME`): storage stage, chat bubbles
  through a write_file approval and a git commit, timestamps and stats, orbit drag and zoom, reset, thinking pose,
  waiting pose (clasped hands), a synthetic speech clip (talking hands, shrug cue, mouth), the sessions sidebar
  (new, switch, rename, collapse saved, multi-delete), migration of an old history.
- The release exe opens its WebView2 window with the icon and the companion's name as title (`docs/native_window.png`).
- Measurements: backend alone 16.8 MB working set / 2.1 MB private (Python backend from `10bd33c`, same data:
  60.9 MB / 49.3 MB); with the window host 34 MB / 5 MB; exe 8 MB; app folder 50.8 MB (uv is ~32 MB);
  installer 17.5 MB (was 42.9 MB).

### Not verified
- Anything voice on the Rust side: the setup steps, the native model downloader against Hugging Face, the speech
  engine and voice design were not run (they take ~16 GB and an hour). The code paths are ported 1:1 from the Python
  ones, but the HF API call (`/api/models/<repo>?blobs=true`) and Range resume through ureq's redirects are untested.
- Real audio driving the gestures (only a synthetic clip); a VRM 0.x model; another VRM build; a real NIM or local
  model with the Rust client (only the fake model); Hermes and Discord against real servers; the screenshot tool
  from the Rust side; Storage -> moving a real voice folder; the installer's wizard pages (built, not clicked through).
- `docs/roadmap.md` and `docs/remake_plan.md` still describe the Python code; they are history.

## Latest: 2026-11-16, five changes the user asked for (pushed to `origin/main` at their request)

1. **Mood removed.** `luminite/inner_state.py` is gone, with every call to it, the mood read in the reflection prompt,
   `mood` in `/api/state` and `/api/mind/graph`, and the mood line in the UI. The mind map's core takes the palette's
   colour. The top bar and avatar show the agent's state instead (`app.js` `setAgentState`).
2. **No "Lumi" as the AI's name.** The default name is empty; setup requires one (`settings.setup_complete`). Until
   then the UI says "your AI". Old settings keys are read under new names (`settings._migrate`: palette `lumi` ->
   `midnight`, `discord.talk_to_lumis` -> `talk_to_bots`, `max_lumi_turns` -> `max_bot_turns`). The API header is
   `X-LumiNite-Token`. `tests/test_local_models.py::test_nothing_calls_the_companion_lumi` guards prompts and UI.
   Left on purpose: THIRD_PARTY.md's provenance table and code comments that say which file a part was ported from.
3. **Local models.** `luminite/local_models.py` + the Brain form in `static/forms.js` + `docs/local_models.md`.
   Finds Ollama / LM Studio / llama.cpp, starts Ollama, suggests a model from the graphics card, downloads it with
   progress, and "Test the connection" sends a real message for local models. Hidden reasoning is switched off for
   Ollama (`reasoning_effort: none`) and llama.cpp. **Run for real here:** Start Ollama from the app, model list,
   connection test (10 s), one chat turn with a `list_dir` tool call on `qwen3:8b`. **Not run:** the download button
   against real Ollama (only a fake one in tests), LM Studio, llama.cpp's server, a PC without Ollama installed.
   Gotcha found: starting `ollama serve` with `DETACHED_PROCESS` makes it accept connections and never answer.
4. **Avatar viewport.** `static/room.js` lighting (key, fill, two palette-coloured rims, floor pool, contact shadow,
   gradient backdrop) and framing to the panel; `static/avatar_motion.js` moves the avatar per state. Looked at in
   the running app with LumiMain.vrm for idle, thinking, working, waiting. **Not looked at:** another VRM, a VRM 0.x
   model, the speaking gestures with real audio, the done/error reactions (they last about two seconds).
5. **Top bar.** It was 6 px tall because `.bar` was also the progress bar's class; it is `.topbar` now (progress bars
   are `.meter`). Name + live state, folder + branch, model, git level, Both / Chat / Mind map, Settings.

## Deadline and rules

- Budget ends Tuesday 17 November 2026, 8:59 PM NZ time. It may end sooner. Commit after every working step.
- Branch: `remake` (from local `main` at `9ca49a4`). Tag `comparison-2026-10-31` marks that commit. **Never push.** The user pushes.
- `origin/main` was at `953fab8` on 2026-11-15 (no new commits; local main is 1 ahead with `9ca49a4`, keep it).
- Lumilite leaves out: singing, room life, environments, the motion system, Pi-only features (printer, Minecraft, Pi dashboard).
- Run the real app for anything visible, screenshot it and look. Add a test with each fix or feature.
- Sister work: `C:\Lumi\.claude\worktrees\hand-collision` (branch `claude/hand-collision`, base `upstream/main` `67110e0`). It gets its own HANDOFF.md when Part 2 starts.

## Goal

### Part 1 (top priority): installs and runs easily
Someone with a normal Windows PC downloads one thing, runs it, and gets a working companion, with voice if their machine can handle it. Done when a clean install reaches a spoken reply with no terminal use, and text-only works without a GPU.

### Part 2 (Lumilite share)
`static/room.js` only sets a relaxed pose and breathing. Make that pose collision-aware for any user VRM: arms and hands rest against the body without passing through. Do not port Lumi's motion system.

### Part 3 (if budget remains)
Compare `luminite/agent.py`, `hermes.py`, `tools.py`, `approvals.py` with Lumi's `server/process/lumi_mcp.py`, `hermes_ws_bridge.py`, `sight.py`, `uploads.py`, `chat_files.py`. Write a ranked gap list in `docs/remake_plan.md` (what to port, what to leave, why), then implement from the top. Priorities: images/files in chat routed to a free vision model; the agent seeing screenshots of its own work; anything that makes coding sessions more reliable. Keep approvals and git freedom levels as strict as now.

## Part 1 — where a non-technical user got stuck before (the audit)

1. No installer: the build made a folder to zip. No shortcuts, no uninstall.
2. Voice needed a system Python 3.10+ on PATH ("Installing this needs Python 3.10 or newer").
3. `pip install chatterbox-tts` pulled CPU-only PyTorch from PyPI, so an NVIDIA card was never used.
4. Models (about 7.5 GB) downloaded silently on first use, inside a 120 s request timeout, with no progress.
5. The user had to find Settings -> Components, install two things, then start "the voice server" by hand, every launch. No recovery if it died.
6. Errors were raw pip logs. Toasts vanished after 3 s.
7. The Keys stage said only "Free key at build.nvidia.com".
8. A missing WebView2 runtime made the window silently not open.
9. The whole reply was synthesised before any audio played.
10. Discord install also needed system Python.

## Done

- `8f3f899` Voice sets itself up inside the app (new `luminite/voice_setup.py`, `luminite/model_fetch.py`; rewritten `chatterbox_server.py`, `voice_design.py`, `tts.py`, `components.py`; Voice form in `static/forms.js`; tests in `tests/test_voice_setup.py`).
- `2d4f85e` Build makes a one-file installer (`installer/Lumilite.iss`, `scripts/build_windows.ps1` bundles pinned uv 0.13.7); Keys stage has numbered steps.
- (next commit) "Start over" on a failed setup, damaged-files message, empty-chat hint hides.

### How voice setup works now (read `luminite/voice_setup.py` docstring first)
- `uv.exe` is bundled (`vendor/bin/uv.exe` at build time -> `bin/uv.exe` in the app). It installs a private Python 3.11 and two venvs under `<data>/components/` (`chatterbox`, `voicedesign`), pinned `chatterbox-tts==0.1.7`, `qwen-tts==0.1.1`, both on torch 2.6.0. `--torch-backend cu124` when an NVIDIA card with >= 4 GB is found (`nvidia-smi`), else `cpu`.
- Steps: python, chatterbox, voicedesign, model-speech, model-design, check. Finished steps are recorded in `<data>/components/voice_setup.json`; Continue skips them. Pause kills the process tree.
- Models go to `<data>/components/models` (HF_HOME) via `model_fetch.py` (prints TOTAL/BYTES for the progress bar). Engines then run with `HF_HUB_OFFLINE=1`.
- Speech engine process is owned by the app: `ensure_service()` starts it on a free port, waits for `/health` ready, restarts once; `tts.py` retries once; it is stopped during voice design and exits when the app's pid disappears (`--parent-pid`). `warm_up()` starts it at launch.
- Device at run time: speech uses the GPU if >= 3 GB VRAM is free, design if >= 6 GB free; both fall back to CPU on a load error.
- UI: Settings -> Voice (also setup stage 3). States: not started / running with per-step progress / failed or paused with Continue, Copy details, Start over / ready with the design UI, Repair voice, Remove voice.

- `474d932` Own resumable model downloader (`model_fetch.py`: `.part` files + HTTP Range across restarts, SHA-256 check), plain model folders `<data>/components/models/{speech,design}`, engines load with `--model-dir`.
- `4c51f25` `setuptools<81` added to the speech engine install (Chatterbox's watermarker needs `pkg_resources`).

### Part 1 proof (2026-11-16, installed build, fresh data folder, driven through the real UI in a browser via `Lumilite.exe --serve`)
- Installer ran silently, the native window opened on the first-run setup (screenshot looked at).
- Setup wizard -> llama.cpp brain -> first text reply.
- Settings -> Voice -> set up -> all six steps done -> designed a voice ("Warm and low...") -> kept it -> `/api/tts` returned audio/wav -> a chat reply was spoken (first sentence's audio 17 s after Send).
- Resume proven for real: a 651 MB model file was cut to a 300 MB `.part`; the step continued it from Hugging Face and the checksum passed.
- Failure UI proven for real (a broken environment): red step, message, Continue / Copy details.
- "Repair voice" on the final build: 80 s, ended ready, then spoke.
- Killing the app also ended the speech engine process.
- **Honest limits of this proof:** the voice run was not one uninterrupted pass. The packages were installed by the same code from a clean folder, but I then moved that folder (which breaks Python environments) and used Repair; the models were downloaded by the earlier huggingface_hub-based step and moved into the new folder layout, with one file re-downloaded by the new downloader. A single start-to-finish clean voice run on the final build has not been done. I cannot hear audio: I checked the sample is 7.9 s of non-silent sound, not what it sounds like.

- `117a285` Part 2 (Lumilite share): `static/room.js` aims the arms slightly into the body every frame (`ARM_DOWN` 1.43 rad, `ELBOW_BEND` 0.22) and `static/body_collision.js` brings them out to the surface. That file is a **copy** of Lumi's `server/static/body_collision.js` (branch `claude/hand-collision`); keep the two identical. Sizes come from the loaded VRM's meshes (`measureBody`). Checks: `tests/room_pose_test.mjs` (four synthetic builds) via `tests/test_room_pose.py`. Looked at in the running app with LumiMain.vrm: arms hang beside the hips, hands by the thighs (`docs/relaxed_pose_lumimain.png`). Not looked at: any other VRM, a VRM 0.x model.

## Doing now

- Part 3: `docs/remake_plan.md` is written (331 lines, drafted by a Sonnet helper, committed). **Nothing from it is implemented.** I spot-checked two of its citations (`sight.py:24` vision model ids, `agent.py:149` the canned tool-limit line) and its headings; the rest of its file:line claims are unchecked, so confirm each one as you reach its step. Its own "Open questions" section lists what it could not determine (NIM image size limits, whether the vision ids still work, some headless-Chrome flags written from memory).

- (this commit) **Plan step 1 built: images and text files in chat.**
  - `luminite/uploads.py`: `POST /api/uploads?name=&type=` (raw bytes, capped while streaming, type decided by magic bytes; images up to 6 MB, text up to 2 MB, 6 files a message) saves to `<data>/uploads/<12 hex>_<safe name>`; `GET /api/uploads/{id}`; `path_for()` accepts only that id format.
  - `POST /api/chat` takes `{"text", "attachments": [id]}`; text may be empty when there are attachments.
  - `agent.run_turn(..., attachments=ids)`: text files go into the message inline (15,000 chars a file, 30,000 a message, with a `read_upload` pointer when cut); history stores ids and names, never image bytes.
  - `luminite/vision.py` + `agent._look`: if the chat model can see (`settings.vision.native` auto/yes/no; auto = the NIM model is in `vision.models`, or equals `vision.local_model` on your own endpoint) the image goes in the message, and if it refuses, the other vision models are tried, then the turn carries on in words saying it could not look. If the chat model cannot see, a vision model describes the image first (shown as a "look" tool row). `vision.enabled: false` says so in the message.
  - `read_upload` tool (default policy allow; available without a workspace). No other approval changed.
  - UI: `static/attachments.js` (paperclip, paste, drag and drop onto the chat, client-side shrink to 1600 px JPEG), chips in the composer, thumbnails in the bubble and in reloaded history.
  - `llm.LLMError` now carries `.status`; `Client.complete_parts`.
  - Tests: `tests/test_uploads.py` (16), `tests/fake_llm.py` learned models `fake-vision` (sees images) and `fake-broken` (503); any other model answers 400 to an image.
  - Differences from the plan, on purpose: no health ordering or 30 s budget across vision models (plan step 3 owns fallback); Hermes turns get the text and a note that images can't be passed yet (plan step 6); no `{"type":"attachments"}` event (the UI already has the files).
  - Seen in the running app against the scripted model (`docs/chat_attachments.png`): tray with thumbnail, an `.exe` refused in plain words, the reply, and the bubble after a reload. **Not verified: any real vision model** (no NIM key here; the local llama.cpp model was not tried with an image), paste and drag-and-drop (only the file-input path was driven), Hermes with attachments.

- **Pushed:** `remake` was fast-forwarded into `main` and pushed to `origin/main` at `95ec3fd` on 2026-11-16, at the user's request. Later commits on `remake` are not pushed until the user says so.
- (this commit) **Plan step 2 built: the screenshot tool.**
  - `luminite/shots.py`: `capture()` starts a hidden Edge/Chrome (own throwaway profile, `--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE localhost` so the page cannot reach the internet), loads the target over the DevTools protocol, waits, saves one JPEG to `<data>/shots/<12 hex>.jpg` (kept 24 h), and returns the page's console/script errors. `target_url()` allows only http(s) on localhost / 127.0.0.1 / [::1] and workspace files ending .html .htm .svg .png .jpg .jpeg .gif .webp.
  - Tool `screenshot` (`tools.py`), default policy **ask**; a refused target never produces an approval card; "always allow" is per exact target, as for other tools.
  - `agent._builtin`: the picture is queued on `ctx["images"]` and appended as the next user message after the round's tool results (`_show`): the image itself if the model can see, a vision model's description if not, a plain "could not be looked at" note otherwise. Only the latest 2 pictures stay in a turn (`_keep_latest_shots`). If a model answers HTTP 400 to a request with pictures, they are replaced by notes and the call is retried once (`_in_words`). The tool and its prompt hint are left out when no browser is found.
  - `GET /api/shots/{id}`; the tool row in chat shows the thumbnail (click to enlarge).
  - Tests: `tests/test_shots.py` (11, no real browser).
  - Seen for real: `shots.capture` on a test page took 6.6 s, the picture was right, the page's `console.error` was reported and its two internet requests failed with ERR_NAME_NOT_RESOLVED. In the running app (scripted model): approval card, Allow once, real screenshot, thumbnail in the tool row, the model received the image.
  - **Not verified:** a localhost URL target in the running app (only a workspace file); a real vision model judging a screenshot; Chrome (only Edge is on this PC's path); the installed (frozen) build starting the browser.
  - Not done from the plan: the window itself cannot be captured (plan's open question).

## Exact next step

1. (done) plan committed; steps 1 and 2 built.
2. Next is plan step 3 (fallback models with a cooldown). Implement from the top of its ranked list (images/files in chat routed to a free vision model first), one item per commit, each with tests that run offline against `tests/fake_llm.py`. Keep approvals and git freedom levels exactly as strict as they are.
3. If time allows: one uninterrupted clean voice setup on the final build, timing each step (install to `%LOCALAPPDATA%\Temp\ln-install`, data in a fresh `LUMINITE_HOME`; uninstall and delete afterwards). All earlier test installs and `ln-*` temp folders were removed on 2026-11-16.

## Commands

- Tests: `$env:LUMINITE_FAKE_KEYRING="1"; cargo test` and `node tests/room_pose_test.mjs`; end to end: see README.
- Dev in a browser: `$env:LUMINITE_HOME="<fresh folder>"; $env:LUMINITE_FAKE_KEYRING="1"; cargo run -- --serve` (prints the URL with its token). Never test against the real `%APPDATA%\LumiNite` (the user's companion lives there).
- (The Python-era notes below are kept for history.)
- Build app + installer: `build.bat` (or `powershell -File scripts\build_windows.ps1 [-SkipTests] [-SkipInstaller]`). Needs Inno Setup 6 (`winget install JRSoftware.InnoSetup`, already installed per-user on this PC).
- Silent test install: `dist\Lumilite-Setup-0.1.0.exe /VERYSILENT /SUPPRESSMSGBOXES /NOICONS /TASKS="" /DIR="<folder>"`.
- Installed app in a browser: `$env:LUMINITE_HOME=...; <folder>\Lumilite.exe --serve`, then read the URL from `<data>\lumilite.log`.
- Backend-only setup driver used for debugging: scratch script that calls `voice_setup.start_setup()` and polls `status()`.

## Measurements so far (this PC: RTX 3060 Ti 8 GB, 32 GB RAM, Windows 11)

- Installer: 42.9 MB, one file. Silent install: 6 s. Installed size: 115 MB.
- Window appears 3.9 s after starting the installed app with a fresh data folder (first-run setup showing).
- First text reply in the installed app from a fresh data folder: about 9 s after pressing Send, using the local llama.cpp server on :8080 (no NIM key is stored on this PC and I must not handle the user's real key, so the NIM path was only checked with "Test the connection" logic in tests).
- Voice packages from a cold cache, fast network (about 50 MB/s): python 10 s, speech engine (PyTorch cu124) about 2 min, voice designer 20 s.
- Models: 3.0 GB speech + 4.5 GB design. On a good connection each took about 2 minutes; the connection here swung between 1 and 50 MB/s and stalled several times, so a first voice setup took anywhere from about 8 minutes (fast) to much longer.
- Disk for voice: about 16 GB by file sizes (PyTorch is hard-linked between the two environments, so real use is lower; not measured exactly).
- Voice engine start (model load) on the processor: about 35 s. The GPU was not used in any test: this PC's llama.cpp server held 7.3 of 8 GB VRAM, so the app correctly chose the processor. **The GPU speech path is therefore untested.**
- Voice design on the processor: 114 s. Speech on the processor: 5.7 s for a short sentence once warm; 39 s when the engine had to start first.
- First spoken reply in chat (processor voice + local LLM): first sentence's audio ready 17 s after Send.

## Decisions

- **uv, bundled** rather than embedding Python or asking for one: one 55 MB exe gives private Python + fast, cached installs; two venvs share torch through hard links.
- **Two venvs kept** (chatterbox pins transformers 5.x / numpy 1.26, qwen-tts pins transformers 4.57): one venv cannot satisfy both.
- **Plain HTTP model downloads (`HF_HUB_DISABLE_XET=1`)**: partial files stay on disk and resume. The xet transfer held about 2.5 GB in RAM and its resume was not proven. Cost: may be slower on some networks. Revisit if downloads are consistently slow.
- **Only the Turbo files are fetched** (skips an unused 1 GB `s3gen.safetensors`).
- **Inno Setup, per-user, no admin**; data stays in `%APPDATA%\LumiNite` across upgrades; uninstall asks before deleting it (default No).
- Voice engine choice is saved the moment it is clicked (no separate Save to find).
- Replies are split into sentences client-side (`speechChunks` in `static/app.js`) so the first sentence plays early.

## Not verified

- Speech and design on the GPU (VRAM was occupied; see Measurements).
- A machine with no NVIDIA card at all: none here. The processor path itself ran for real (with GPU PyTorch installed); the CPU-only PyTorch install (`--torch-backend cpu`) was never run.
- Pause button in the UI (the backend path is the same kill-and-continue that was exercised by killing runs).
- RTX 50-series cards: torch 2.6.0+cu124 may not support them; the engines should fall back to CPU, untested.
- WebView2-missing path in the installer and the message box in `main.py` (this PC has WebView2).
- Real NIM chat in the fresh install (no key available to me).
- Discord install through uv (`components.install`) was rewritten but not run.
- Installer was only run silently; the wizard pages were not looked at.
- SmartScreen will warn: the installer is unsigned.
