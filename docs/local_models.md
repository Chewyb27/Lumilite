# Running your AI on a local model

Lumi-Nite can think with a model that runs on your own PC. It is free, private (nothing leaves the machine) and
works offline. No key is needed.

Three local servers are supported. Pick one:

| Server | Best for | Address Lumi-Nite uses |
| --- | --- | --- |
| **Ollama** | Most people. One installer; Lumi-Nite starts it and downloads a model for you. | `http://127.0.0.1:11434/v1` |
| **LM Studio** | You want a desktop app with a model browser. | `http://127.0.0.1:1234/v1` |
| **llama.cpp server** | You already run `llama-server`, or want every setting in your hands. | `http://127.0.0.1:8080/v1` |

## The short version (Ollama)

1. Install Ollama from <https://ollama.com/download>. It needs no admin rights.
2. In Lumi-Nite open **Settings → Brain & engine** (or the last stage of first-run setup) and choose **Ollama**.
3. If it says *Ollama is installed but not running*, press **Start Ollama**.
4. Press **Download** next to the suggested model. Lumi-Nite reads your graphics card and suggests one that fits. A
   progress bar shows the download; you can pause it and carry on later.
5. Press **Test the connection**. For a local model this sends one real message, so *Working* means replies will come.
   The first test also loads the model, which can take a minute.

That is all. Close Settings and say hi.

## Which model?

The model has to support **tool calling**, because your AI works by calling tools (read a file, run a command, use git).
A model without it can chat but cannot work in your folder; Lumi-Nite tells you so if you pick one.

Lumi-Nite suggests a starting point from your graphics card's memory:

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

Every turn, Lumi-Nite sends the model your AI's persona, the list of tools, what it remembers, and the files it has
read. That needs room: **16,000 tokens or more**. Many local servers default to far less, and then the model silently
forgets the start of the conversation.

- **Ollama started by Lumi-Nite** (the *Start Ollama* button): already set to 16,384.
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
4. In Lumi-Nite choose **LM Studio**, press **Check again**, pick the model, then **Test the connection**.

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
3. In Lumi-Nite choose **llama.cpp server**, press **Check again**, then **Test the connection**. The model name does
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

## What Lumi-Nite does for you

- Looks for the three servers at their usual addresses on this PC only.
- Starts Ollama if it is installed and not running, with a 16k context. Ollama keeps running after Lumi-Nite closes.
- Downloads Ollama models by name, with progress. A paused or failed download carries on from where it stopped.
- Switches off the model's own hidden "reasoning" for Ollama and llama.cpp. Your AI's short private thought is asked for
  in the prompt instead, and replies are many times faster. On the PC this was written on, one short reply went from
  82 seconds to 3.
- Sends no key to a local server, ever.

## Seeing images

A local chat model usually cannot look at images. Attached images are then described by a free NVIDIA NIM vision model
if you have added a NIM key, and otherwise your AI says it could not look. If your local model *can* see, set
`vision.local_model` to its name in `settings.json` and it is used directly.
