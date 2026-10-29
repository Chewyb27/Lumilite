"""Design a voice from a written description: one sample clip, which then becomes Chatterbox's reference.

Runs with the voice-design venv's python (never inside the app, so PyTorch never loads in Lumi-Nite):

    <venv python> voice_design.py --instruct "A calm, low voice with a slight rasp" --text "Hi, I'm Nova..." --out x.wav

Uses Qwen3-TTS VoiceDesign (Qwen/Qwen3-TTS-12Hz-1.7B-VoiceDesign, Apache-2.0 code and weights), which turns a
natural-language description into speech. Chatterbox (MIT) then clones that clip for every reply, so the voice stays
the same from line to line -- designing each line afresh would drift.
"""

import argparse
import sys
import wave

MODEL = "Qwen/Qwen3-TTS-12Hz-1.7B-VoiceDesign"


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--instruct", required=True)
    ap.add_argument("--text", required=True)
    ap.add_argument("--out", required=True)
    ap.add_argument("--language", default="English")
    a = ap.parse_args()

    import numpy as np
    import torch
    from qwen_tts import Qwen3TTSModel

    gpu = torch.cuda.is_available()
    print(f"loading {MODEL} on {'the GPU' if gpu else 'the CPU (slow, a few minutes)'}", flush=True)
    model = Qwen3TTSModel.from_pretrained(MODEL, device_map="cuda:0" if gpu else "cpu",
                                          dtype=torch.bfloat16 if gpu else torch.float32)
    print("designing the voice", flush=True)
    wavs, sr = model.generate_voice_design(text=a.text[:600], language=a.language, instruct=a.instruct[:600])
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
