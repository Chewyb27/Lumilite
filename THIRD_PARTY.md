# Third-party notices, licensing and provenance

## Policy

Lumilite must be legally distributable in at least New Zealand, the United States and the European Union.

1. Code dependencies are permissive only: MIT, BSD, Apache-2.0 (or equivalent). No GPL/AGPL/LGPL code is linked or
   bundled.
2. Model weights follow the same rule. Anything non-commercial or restrictive is never bundled or downloaded by
   default, and the UI states the restriction where the user chooses it.
3. Every dependency in actual use is listed here, and the full licence and notice texts of everything compiled into
   or shipped with the app are in `THIRD_PARTY_LICENSES.txt`, which is installed next to `Lumilite.exe`
   (regenerate with `python scripts/third_party_licenses.py`; the build fails if it is out of date).
4. Original code in this repository is MIT licensed (`LICENSE`).

## Bundled with the app

| Package | License | Role |
| --- | --- | --- |
| Rust crates compiled into `Lumilite.exe` (full list: `cargo tree`) | MIT and/or Apache-2.0 for nearly all; also BSD-3-Clause, ISC, Zlib, Unlicense, Unicode-3.0 (ICU data, via `url`), CDLA-Permissive-2.0 (`webpki-roots`: the list of trusted TLS roots) | -- |
| wry, tao (Tauri) | MIT OR Apache-2.0 | The native window (WebView2 on Windows) |
| tiny_http | MIT OR Apache-2.0 | Local API server |
| ureq, rustls, ring | MIT OR Apache-2.0 (ring: Apache-2.0 AND ISC) | HTTP(S) client for model providers, Fish Audio, Hugging Face, Discord |
| tungstenite | MIT OR Apache-2.0 | WebSockets: Hermes gateway, Discord gateway, the screenshot browser |
| rfd | MIT | Native folder picker |
| windows-sys | MIT OR Apache-2.0 | Windows Credential Manager, memory and disk queries |
| serde, serde_json, regex, similar, walkdir, sha2, sha1_smol, base64, rand, chrono, url, percent-encoding | MIT and/or Apache-2.0 (sha1_smol: BSD-3-Clause) | Plumbing |
| three.js r169 (`static/vendor/three`) | MIT | 3D rendering (mind map, room) -- LICENSE kept alongside |
| GLTFLoader, BufferGeometryUtils (three.js examples) | MIT | Loading VRM/glTF avatars |
| FBXLoader, NURBSCurve/NURBSUtils (three.js examples), fflate (`examples/jsm/libs`) | MIT | Reading Mixamo FBX animation clips once, to convert them |
| KTX2Loader, WorkerPool (three.js examples), ktx-parse, zstddec (`examples/jsm/libs`) | MIT (zstddec's zstd: BSD-3-Clause) | Reading GPU-compressed avatar textures |
| Basis Universal transcoder (`examples/jsm/libs/basis`) | Apache-2.0 -- LICENSE kept alongside | Turning those textures into the graphics card's own format. Changed to work without `eval` (see the top of the file) |
| @pixiv/three-vrm (`static/vendor/three-vrm`) | MIT | VRM avatars -- LICENSE kept alongside |
| marked (`static/vendor/marked`) | MIT | Markdown in chat -- LICENSE kept alongside |
| DOMPurify (`static/vendor/dompurify`) | Apache-2.0 OR MPL-2.0 (used under Apache-2.0) | Sanitising rendered Markdown -- LICENSE kept alongside |
| CodeMirror 6 and its Lezer grammars (`static/vendor/codemirror`, built by `tools/codemirror`) | MIT | The code tab's editor and syntax colouring -- every bundled package's LICENSE kept alongside |

| uv (Astral, `bin/uv.exe`) | MIT OR Apache-2.0 | Sets up the optional voice engines with a private Python, so the user's PC needs none |
| ZONOS3-Mini server and tool (Zyphra, `bin/zonos3/`), with ggml (MIT) and zyphra-textnorm (Apache-2.0, ports NVIDIA NeMo grammars) | MIT | The voice copied from a clip (src/zonos.rs). Built from a pinned commit by `scripts/build_zonos3.ps1`; ships with the Microsoft C++ runtime DLLs it needs (Visual C++ redistributable files) |
| Preset voice samples (`assets/voices/reina.wav`, `neri.wav`, `ember.wav`) | Ours, MIT like the code | Synthetic: made from each preset's written description (`src/characters.rs`) with the Qwen3-TTS VoiceDesign model (Apache-2.0, whose outputs carry no restriction). No recording of any real person. |
| Preset avatars (`assets/avatars/reina.vrm`, `neri.vrm`, `ember.vrm`, `rowan.vrm`) | Ours (author: Chewy); VRM 1.0 licence fields set to: anyone may use, commercial use allowed, redistribution and modification allowed, credit required; sexual, violent, political and antisocial use not allowed | Made by the author: their own VRoid Studio exports (VRoid Studio's preset parts may be used in models for any purpose, commercial included), refined and repainted with the author's own Blender tools. Packed for shipping with `scripts/pack_avatar.py`, then their textures compressed with Lumi's `server/process/vrm_textures.py`. No third-party marketplace items. |

Build-time only: the Rust toolchain, Inno Setup (its own permissive licence; makes the installer) and winresource
(MIT; puts the icon in the exe). A few MPL-2.0 crates appear in `Cargo.lock` (cssparser, selectors, option-ext) but
are only for Linux builds of wry and are not compiled into the Windows app.

## Installed only when the user asks (Settings -> Voice), into the folder they chose

| Component | License | Note |
| --- | --- | --- |
| chatterbox-tts (Resemble AI) | MIT (code **and** weights) | Default local voice; runs in its own venv with PyTorch (BSD-3-Clause) |
| qwen-tts + Qwen/Qwen3-TTS-12Hz-1.7B-VoiceDesign (Alibaba Qwen) | Apache-2.0 (code **and** weights) | Voice design: turns the user's written description into the one sample Chatterbox clones; its own venv |
| Zyphra/ZONOS3-Mini model files (`backbone-ptq`, `zac-keep2`; `zac-encoder`, `ssl-teacher` only when copying a voice) | Apache-2.0 (weights) | The voice copied from a clip. Pinned Hugging Face revision, each file checked against its SHA-256. A voice copied from a Fish Audio clip stays under Fish Audio's non-commercial terms, and the UI says so |

## Downloaded only when the user asks (the code tab's "Get ..." button), into the components folder

| Component | License | Note |
| --- | --- | --- |
| clangd 23.1.0 (LLVM, github.com/clangd/clangd) | Apache-2.0 WITH LLVM-exception | C/C++ errors and semantic colours (src/lsp.rs). Pinned release, checked against its SHA-256 before it is unpacked |
| rust-analyzer 2026-12-07 (github.com/rust-lang/rust-analyzer) | MIT OR Apache-2.0 | Rust errors and semantic colours. Pinned release, SHA-256 checked |
| ty 1.3.0 (Astral, github.com/astral-sh/ty) | MIT | Python errors and semantic colours. Pinned release, SHA-256 checked |
| OmniSharp 2.0.0 (github.com/OmniSharp/omnisharp-roslyn) | MIT | C# errors and semantic colours. Pinned release, SHA-256 checked |
| .NET runtime 10.0.16 (Microsoft, builds.dotnet.microsoft.com) | MIT | Runs OmniSharp, which doesn't carry its own runtime. Used only by OmniSharp, never put on PATH. Pinned, SHA-256 checked (and matches Microsoft's published SHA-512) |

## Downloaded only when the user asks (Settings -> This PC), into the folder they chose

| Component | License | Note |
| --- | --- | --- |
| llama.cpp server, Prism ML build `prism-b12232-f702476` (github.com/PrismML-Eng/llama.cpp) | MIT | Runs the chosen model. Pinned release, checked against its SHA-256 before use. Its CUDA builds include NVIDIA's CUDA runtime libraries (cudart, cuBLAS), which NVIDIA's CUDA EULA allows to be redistributed with applications; Lumilite fetches Prism's release as published and doesn't ship them itself. |
| Strata: Control 0.1.94 (v0.2.42) and the q4-lite engine 0.1.97 (v0.2.45) for CUDA 13 or 12 (github.com/Niko1221/Strata) | MIT | Optional engine for Qwen4 35B-A3B. Pinned release assets, checked against their SHA-256 before use. Control carries its own Python runtime (PSF license); the engine builds include NVIDIA's CUDA runtime libraries, redistributable under NVIDIA's CUDA EULA. Lumilite fetches the releases as published and doesn't ship it. |
| DFlash2 drafter for Qwen4 35B-A3B (RadixArk/Qwen4-35B-A3B-Dflash2) | Apache-2.0 | Guesses ahead for Strata. Downloaded from Hugging Face by Strata's own command at its pinned revision, checksum-checked, and packed on the user's PC. |
| Ternary Bonsai 2.5 27B (prism-ml, from Qwen3.8-27B) | Apache-2.0 | Model weights, from Hugging Face, checksum-checked |
| Qwen4 35B-A3B (Alibaba Qwen, Qwen/Qwen4-35B-A3B; GGUF files by Unsloth, unsloth/Qwen4-35B-A3B-GGUF, UD-IQ3_XXS) | Apache-2.0 | Model weights, from Hugging Face, checksum-checked. Its files: the model with Qwen's official MTP head, its lookup table, and (only with "Let it see images" on) its picture reader `mmproj-BF16.gguf`. Strata, when chosen, writes prepared copies next to them on the user's PC; those stay under this licence. |
| Qwen3.6 35B-A3B, Qwen3.5 9B, Qwen3.5 4B (Alibaba Qwen; GGUF files by Unsloth) | Apache-2.0 | Model weights, from Hugging Face, checksum-checked |

## Used only if the user opts in, never bundled

| Component | License | Note |
| --- | --- | --- |
| Fish Audio (cloud API) | Fish Audio terms; fish-speech weights CC-BY-NC-SA 4.0 | **Non-commercial.** Needs the user's own key and an explicit "non-commercial" acknowledgement in Settings -> Voice. |
| Hermes Agent (NousResearch) | MIT | Optional agent engine the user installs themselves; Lumilite talks to it, never redistributes it. |
| Model providers (NVIDIA NIM, OpenAI-compatible services, Ollama, LM Studio, a llama.cpp server the user runs) | Their own terms | Reached with the user's own keys/servers; no model is bundled. |

## Provenance: what comes from Lumi, and the Riko check

Lumilite reuses parts of **Lumi**, the author's own project, written after Lumi diverged
from "Project Riko" (github.com/rayenfeng/riko_project):

| In Lumilite | From Lumi |
| --- | --- |
| `static/mind_map.js` | `server/static/mind_map.js`, vendored with small marked "Lumilite" edits |
| `static/room.js` grid shader + visualizer ring | `server/static/app.js` "Environment: floor grid + circular audio-visualizer wall" |
| `src/persona.rs` base prompt, thoughts addendum, sheet prompt | `character_config.yaml` persona, `thoughts.py`, `context_store.py` |
| `src/events.rs`, `src/mindviz.rs` | `server/process/mind_events.py`, `mind_viz.py` (event feed, meaning map), ported to Rust |
| `src/hermes.rs` protocol | `server/process/hermes_ws_bridge.py`, `static/hermes_tui_gateway_client.js` |
| `static/task_bubbles.js` | `server/static/task_bubbles.js` (progress bubbles), adapted |
| talking-hand poses and beat timing in `static/avatar_motion.js` | `server/static/motion_layer.js` (TALK_STYLES, beats); the rest of the motion is new |
| `static/sessions.js` (conversation sidebar) | the layout of Lumi's chat sidebar (`server/static/app.js` loadSidebar); written fresh |

**Nothing comes from Riko.** Checked on 2026-10-30 by comparing every Lumilite source file (vendor libraries
excluded) with the Riko repository: no shared line of 30+ characters and no shared 6-word run beyond generic library
idioms (`renderer.render(scene, camera)`, `self.send_header("Content-Length", ...)`, the three-vrm loader
registration from its own docs, Fish Audio's public API URL). Riko's prompts, pipeline and files are not used.

## What we deliberately do not use

- Anything from the riko_project lineage.
- Copyleft libraries, even at build time where avoidable (the designed voice sample is written with Python's own
  `wave` module rather than soundfile, whose bundled libsndfile is LGPL).
- Bundled model weights, avatars or voices made by anyone else, and any voice taken from a real person: the only
  bundled voices and avatars are the author's own preset ones above. Users bring their own avatars and voices (the UI
  asks them to use only ones they have the rights to), and models are downloaded from their publishers when asked.
