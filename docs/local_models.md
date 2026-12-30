# Running your AI on a local model

Lumilite can think with a model that runs on your own PC. It is free, private (nothing leaves the machine) and
works offline. No key is needed.

## The easiest way: Settings → This PC

Lumilite can run a model itself. Open **Settings → This PC** (it is also a stage of first-run setup), pick a model and
where it runs, and press **Download**, then **Start**. Bars at the top show what the setup takes from this PC right
now, with other programs counted:

- **Graphics memory** and **Memory**: each part's share (other programs, the chat model, the voice) against the limit.
  The limit keeps about 400 MB of the card free, because on Windows a model that doesn't fit doesn't fail: the
  driver quietly moves part of it into system memory and it runs five to ten times slower.
- **Chat speed** and **Voice**: estimates in words (Slow, Usable, Fast, Very fast; keeps up with talking or not),
  worked out from how fast the card and memory are. They are for comparing setups on the same PC, not promises.

Anything that wouldn't fit is greyed out with the reason, and the sliders stop where things stop fitting:

| Setting | What it changes |
| --- | --- |
| **Model** | Bonsai 2.5 27B (best on an 8 GB card), Qwen4 35B-A3B (the newest: a mixture of experts with a 1M context, whose 10.7 GB lookup table stays on the disk, so it fits in 32 GB of memory), Qwen4 35B-A3B Uncensored at Q5_K_XL (a community edit by DarkKitsune that refuses less; a 50 GB download; only in the personal editions, see editions.md), Qwen3.6 35B-A3B (a mixture of experts that can live in system memory), Qwen3.5 9B and 4B (smaller cards, or the processor). |
| **Graphics card / Card + memory / Processor** | Where the model runs. Card + memory keeps part of it in system memory: for Qwen3.6 that is its experts, which costs much less speed than it sounds. |
| **Context** | How much of the conversation and files the model keeps in mind. 16K is a good start; your AI sends 4-6K with every message. |
| **Context memory precision** | 4-bit lets the context grow furthest on the same card, at a slight cost in accuracy. |
| **Model loading** | **Auto** (default) reads the model file instead of memory-mapping it when every layer is on the card (`-lm none`), which saves several GB of memory (Bonsai: 5.9 GB → 0.8 GB, same speed). If that start fails (usually a small or disabled page file: it commits the model's full size), it is started again memory-mapped, once, with a note. **Low RAM** always uses `-lm none`, also with layers in system memory, and shows a failure as it is. **Memory-mapped** is the old way. Only builds whose `--help` lists `--load-mode` get the flag. |
| **Let it see images** | Only for models that can see (Qwen4). Downloads the model's 0.9 GB picture reader (Unsloth's `mmproj-BF16.gguf`, checksum-checked) and loads it with the model, so attached pictures and screenshots go to the model itself instead of being described by another model first. Off by default. On cards under 24 GB the reader runs on the processor (llama.cpp `--no-mmproj-offload`, Strata `--vision cpu`): about 1.2 GB of memory and none of the card. |
| **Voice** | Automatic puts the voice on the card when there is room left and on the processor otherwise. On the processor it is about four times slower, so there are short pauses between sentences. |

Qwen4 writes with its multi-token-prediction (MTP) head when it runs on the card (`--spec-type draft-mtp
--spec-draft-n-max 2`): the head guesses two tokens ahead and the model checks them in one pass, so the output is the
same, only faster. With Qwen's official head of 2026-12-07 on an RTX 3060 Ti with every expert in memory: 26.3 → 30.6
tokens/s, for about 540 MB more graphics memory. A copy downloaded before that update shows **Update** in Settings →
This PC; it keeps working meanwhile. `LUMINITE_NO_MTP=1` switches MTP off, for comparing. With thinking on, Qwen models
get Qwen's thinking-mode sampling (temperature 1.0, top-p 0.95, no presence penalty) instead of the server's defaults.

The **think** picker under the chat offers the levels the chosen model takes, read from the model itself: a GGUF
model's chat template (Qwen4: Off, Low, High, Extra high; Bonsai 2.5: Off, Low, Medium, Extra high; Qwen3.x: Off, On),
Ollama's `/api/show` capabilities (a model that can't think hides the picker; gpt-oss: Low to High), or OpenRouter's
model list. Other services get Off to High. A saved level becomes the nearest one the next model has, and a model that
answers "supported efforts are ..." is believed from then on.

The model starts with Lumilite, before the voice, when there is room for both. If another program (a game, Blender)
has taken the room, it isn't started into a spill: Settings → This PC says why. Files go to the voice and models
folder (Settings → Storage), under `llama`.

**Delete** on a model's card removes it from this PC after asking: its files, a half-finished download of it, and what
Strata prepared from it (unless another downloaded model uses that too). A model that is running has to be stopped first.

### Strata, a faster engine for Qwen4

For Qwen4 35B-A3B, Settings → This PC offers a second **Engine**: [Strata](https://github.com/Niko1221/Strata)
(MIT). It keeps the experts the model uses most on the graphics card, holds the rest in system memory, and works on
the misses with the processor using its own kernels. On an RTX 3060 Ti 8 GB with a Ryzen 9 5950X and 48 GB of memory:

| | Writing speed | First word | Context |
| --- | --- | --- | --- |
| llama.cpp | about 26 tokens/s | 15-57 s on a long prompt | 128K |
| Strata | 72-82 tokens/s | 0.1-0.4 s (it reuses the conversation's earlier prompt) | 128K (77 tokens/s at 112K full) |

**Download Strata** fetches its Control program and the engine for the card (CUDA 13, or CUDA 12 on older drivers),
Control from release v0.2.42 and the engine (0.1.97) from v0.2.45, checked against their SHA-256, into `strata` under the voice and models folder, and the
DFlash2 drafter (0.8 GB, Apache-2.0, checked by Strata) into `llama\dflash2`. The
first **Start** prepares the model (it writes about 16 GB of prepared files next to it, in `llama\models\qwen4-35b-a3b\prepared`
and `llama\packs`) and takes several minutes; later starts take about a minute. Lumilite then talks to it like any
other local server, with thinking levels and tools unchanged.

Each model has its own prepared copy, about as big as the model's first file (26 GB for the 5-bit ones). Before v0.2.42
Strata kept one per size, so two 5-bit models took turns; Lumilite moves a copy from then to its new place instead of
having it made again, and clears away one that was cut off when a first start was stopped.

| Setting | What it changes |
| --- | --- |
| **Processor cores working on experts** | How many cores, one each, work on the experts not on the card. Default: half the physical cores, at most 8. All 16 on a 5950X froze one PC outright (no picture, power button only), most likely its board's power circuits (VRMs) overheating; 8 was as fast in practice. |
| **Graphics memory kept free** | What Strata leaves for Windows and other programs. 0.6 GB is the default: on an 8 GB card it holds about 150 more experts than 1 GB does. Choose 1 GB or more if games or Blender run beside it. |
| **Guessing ahead** | What guesses the next words for the model to check. **DFlash2** (default) guesses up to 6 ahead with a small model of its own and takes 0.4 GB of graphics memory. **The model's own** MTP head guesses 2 ahead for next to nothing, and is used until DFlash2 is downloaded. **The sidecar** guesses 3 ahead but takes about 1 GB, which on an 8 GB card pushes experts off it: 60 instead of 81 tokens/s. |

#### Memory and conversations

Lumilite asks Strata to keep up to 8 conversations (3 GB of memory) while another one runs, so going back to a long one
takes a moment instead of a full re-read, and small side jobs don't push it out. They stay in memory: Strata's own
default also writes the ones that don't fit to the disk, and Lumilite turns that off. It also asks Strata to leave 4 GB of memory
for Windows, not 8, because an arena that doesn't fit costs far more speed. Anything typed under **More launch arguments** wins over these.

Lumilite also marks, in each request, where the part that never changes ends (tools and system prompt), so Strata reads
it once for each kind of request and goes on from there: 6,000 tokens answered after 0.8 s instead of 1.6. Which
openings it has seen is kept in memory only.

While Strata runs, Lumilite looks at the card once a second. When a game or Blender takes graphics memory it has Strata
hand experts back so that the amount kept free stays free, and take them again afterwards. Without this Windows moves
Strata's memory off the card: with another program taking 1.2 GB, 3-9 tokens/s instead of 44-48 (3060 Ti).

Strata also wants free memory when it starts, for its own copy of the experts: about 21 GB for the 3-bit model and 27 GB for the 5-bit ones (about 14 GB of it is
page-locked, which Task Manager shows as **shared GPU memory**: the card reads the experts from there, by design). If
that much isn't free it still runs, reading the experts from the disk instead, but slower (47 instead of 72 tokens/s):
Settings → This PC then says so, and closing programs and pressing **Restart** fixes it.

Under the settings, a monitor shows the last reply's speed and first-word time, how many experts were found on the
card, how many drafts were accepted, the card's load, temperature and power, the processor and memory, small graphs
of the last minutes, and Strata's log. **Stop** stops it; it also stops when Lumilite closes. With Strata chosen, the
memory bars give way to that monitor, because Strata measures and places the model itself.

## Running your own server

Three servers you run yourself are supported too. Pick one:

| Server | Best for | Address Lumilite uses |
| --- | --- | --- |
| **Ollama** | Most people. One installer; Lumilite starts it and downloads a model for you. | `http://127.0.0.1:11434/v1` |
| **LM Studio** | You want a desktop app with a model browser. | `http://127.0.0.1:1234/v1` |
| **llama.cpp server** | You already run `llama-server`, or want every setting in your hands. | `http://127.0.0.1:8080/v1` |

## The short version (Ollama)

1. Install Ollama from <https://ollama.com/download>. It needs no admin rights.
2. In Lumilite open **Settings → Brain & engine** (or the last stage of first-run setup) and choose **Ollama**.
3. If it says *Ollama is installed but not running*, press **Start Ollama**.
4. Press **Download** next to the suggested model. Lumilite reads your graphics card and suggests one that fits. A
   progress bar shows the download; you can pause it and carry on later.
5. Press **Test the connection**. For a local model this sends one real message, so *Working* means replies will come.
   The first test also loads the model, which can take a minute.

That is all. Close Settings and say hi.

## Which model?

The model has to support **tool calling**, because your AI works by calling tools (read a file, run a command, use git).
A model without it can chat but cannot work in your folder; Lumilite tells you so if you pick one.

Lumilite suggests a starting point from your graphics card's memory:

| Graphics memory | Suggested Ollama model | Download |
| --- | --- | --- |
| none, or under 7 GB | `qwen3:4b` | 2.6 GB |
| 7 to 10 GB | `qwen3:8b` | 5.2 GB |
| 11 to 21 GB | `qwen3:14b` | 9.3 GB |
| 22 GB or more | `qwen3:30b` | 19 GB |

These are suggestions, not limits. Any model marked **tools** at <https://ollama.com/search?c=tools> works: type its
name into the box beside **Download**. Bigger models are better at multi-step coding work; small ones are fine for
questions and small edits. With no NVIDIA card the model runs on the processor, which works but is slow.

Only NVIDIA cards are detected for the suggestion. On an AMD or Intel card, pick by your card's memory from the table.

## Context length (why long tasks lose track)

Every turn, Lumilite sends the model your AI's persona, the list of tools, what it remembers, and the files it has
read. That needs room: **16,000 tokens or more**. Many local servers default to far less, and then the model silently
forgets the start of the conversation.

- **Ollama started by Lumilite** (the *Start Ollama* button): already set to 16,384.
- **Ollama you started yourself:** open the Ollama app's settings and raise **Context length** to 16k or more. Or set
  the environment variable `OLLAMA_CONTEXT_LENGTH=16384` before starting it.
- **LM Studio:** set **Context Length** in the model's load settings.
- **llama.cpp:** pass `-c 16384` (see below).

A larger window uses more graphics memory. If the model no longer fits and becomes slow, use the next smaller model.

## LM Studio

1. Install LM Studio from <https://lmstudio.ai/download> and open it.
2. In **Discover**, download a model that supports tool use (shown with a hammer icon). Use the table above for size.
3. Open the **Developer** tab, load the model, set its context length to 16,000 or more, and switch the server on. It
   should say *Running* on port 1234.
4. In Lumilite choose **LM Studio**, press **Check again**, pick the model, then **Test the connection**.

## llama.cpp server

1. Download a release from <https://github.com/ggml-org/llama.cpp/releases> (the `cuda` build for an NVIDIA card).
2. Start the server. This example downloads the model the first time it runs:

   ```
   llama-server -hf Qwen/Qwen3-8B-GGUF:Q4_K_M --jinja -c 16384 -ngl 99 --port 8080
   ```

   - `--jinja` turns on tool calling. Without it your AI cannot use tools.
   - `-c 16384` is the context length.
   - `-ngl 99` puts the model on the graphics card. Leave it out to run on the processor.
   - To use a file you already have, replace `-hf ...` with `-m path\to\model.gguf`.
3. In Lumilite choose **llama.cpp server**, press **Check again**, then **Test the connection**. The model name does
   not matter: the server serves the one model it was started with.

## Something else that speaks the OpenAI API

Choose **OpenAI-compatible**, type the server's address (ending in `/v1`) and the model name. Leave the key empty if
the server does not need one.

## When it does not work

| What you see | What to do |
| --- | --- |
| *Ollama isn't answering* | Press **Start Ollama** in Settings → Brain, or open the Ollama app. |
| *Ollama doesn't have a model called ...* | Download it in Settings → Brain, or run `ollama pull <name>`. |
| *... can't use tools* | Pick a model marked **tools**. |
| *llama-server was started without --jinja* | Start it again with `--jinja`. |
| *LM Studio has no model loaded* | Load a model in LM Studio's Developer tab, then **Check again**. |
| *took too long to answer* | The first reply after loading is slow. If every reply is slow, the model is too big for this PC: try a smaller one, and close other programs that use the graphics card. |
| *no longer fits in the model's context window* | Raise the context length (above), or clear the conversation in Settings → About. |
| Replies are much slower than expected | Something else may be using the graphics memory (a game, another model). Ollama then runs on the processor. |

## What Lumilite does for you

- Looks for the three servers at their usual addresses on this PC only.
- Starts Ollama if it is installed and not running, with a 16k context. Ollama keeps running after Lumilite closes.
- Downloads Ollama models by name, with progress. A paused or failed download carries on from where it stopped.
- Starts with the model's own reasoning switched off, because replies are many times faster: on the PC this was written
  on, one short reply went from 82 seconds to 3. Models that don't reason on their own are asked for a short private
  thought in the prompt instead; models that do (Qwen3, Qwen4, GLM, DeepSeek and the like, which includes every model in the
  This PC list) get no thinking at all while it is off. Tick **think** under the chat (or Settings → Brain → Thinking
  before answering → On) to switch it on for harder coding work. On this PC it is on or off: llama.cpp has no levels.
  The model's reasoning shows in the chat as it streams, and it comes out of the same 8,192-token budget as the reply.
- Sends no key to a local server, ever.

## Seeing images

The model Lumilite runs itself sees images when **Let it see images** is on in Settings → This PC (Qwen4 only for now):
pictures go straight to it, on llama.cpp or Strata. Measured on an RTX 3060 Ti 8 GB with Strata: a 640×400 picture with
text and shapes was read correctly in 4.4 s (a follow-up question about the same picture: 1.3 s), and writing stayed at
74 tokens/s, the same as without it. The reader uses every processor thread for the second or so it takes to read a
picture. Left to choose for itself, Strata's engine put the reader on the card, which took 0.9 GB from the experts
(56 tokens/s) and read the picture in 19.7 s, so Lumilite always names the processor on cards under 24 GB.

Otherwise, a local chat model usually cannot look at images. Attached images are then described by a free NVIDIA NIM vision model
if you have added a NIM key, and otherwise your AI says it could not look. If your local model *can* see, set
`vision.local_model` to its name in `settings.json` and it is used directly.
