"""Design a voice from a written description: one sample clip, which then becomes Chatterbox's reference.

Runs with the voice-design venv's python (never inside the app, so PyTorch never loads in Lumi-Nite):

    <venv python> voice_design.py --instruct "A calm, low voice with a slight rasp" --text "Hi, I'm Nova..." --out x.wav
                                  [--device auto|cuda|cpu]

Uses Qwen3-TTS VoiceDesign (Qwen/Qwen3-TTS-12Hz-1.7B-VoiceDesign, Apache-2.0 code and weights), which turns a
natural-language description into speech. Chatterbox (MIT) then clones that clip for every reply, so the voice stays
the same from line to line -- designing each line afresh would drift.

If the graphics card can't take the model (not enough free memory), it carries on with the processor: slower, same
result. Lines starting with STAGE are shown to the user by the app.
"""

import argparse
import sys
import wave

MODEL = "Qwen/Qwen3-TTS-12Hz-1.7B-VoiceDesign"


def design(device: str, a):
    import torch
    from qwen_tts import Qwen3TTSModel
    gpu = device == "cuda"
    print(f"STAGE Loading the voice designer on {'the graphics card' if gpu else 'the processor (this takes a few minutes)'}",
          flush=True)
    model = Qwen3TTSModel.from_pretrained(a.model_dir or MODEL, device_map="cuda:0" if gpu else "cpu",
                                          dtype=torch.bfloat16 if gpu else torch.float32)
    print("STAGE Designing the voice", flush=True)
    return model.generate_voice_design(text=a.text[:600], language=a.language, instruct=a.instruct[:600])


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--instruct", required=True)
    ap.add_argument("--text", required=True)
    ap.add_argument("--out", required=True)
    ap.add_argument("--language", default="English")
    ap.add_argument("--device", default="auto", choices=("auto", "cuda", "cpu"))
    ap.add_argument("--model-dir", default="", help="load the model from this folder instead of the Hugging Face cache")
    a = ap.parse_args()

    import numpy as np
    import torch

    cuda = torch.cuda.is_available()
    order = ["cpu"] if a.device == "cpu" or not cuda else ["cuda", "cpu"]
    wavs = sr = None
    for i, d in enumerate(order):
        try:
            wavs, sr = design(d, a)
            break
        except Exception as e:   # noqa: BLE001 -- typically CUDA out of memory
            print(f"could not design on {d}: {type(e).__name__}: {str(e)[:300]}", flush=True)
            if i == len(order) - 1:
                return 1
            try:
                torch.cuda.empty_cache()
            except Exception:   # noqa: BLE001
                pass
    # plain 16-bit WAV through the standard library (no libsndfile: it's LGPL, and the project stays permissive-only)
    audio = wavs[0].detach().cpu().float().numpy() if hasattr(wavs[0], "detach") else wavs[0]
    pcm = (np.clip(np.asarray(audio, dtype=np.float32).reshape(-1), -1, 1) * 32767).astype("<i2").tobytes()
    with wave.open(a.out, "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(int(sr))
        w.writeframes(pcm)
    print(f"saved {a.out}", flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
