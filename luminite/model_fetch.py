"""Download one model from Hugging Face into the app's own model folder, reporting progress as it goes.

Runs with a voice venv's python (never inside the app):

    <venv python> model_fetch.py --repo ResembleAI/chatterbox-turbo --allow *.safetensors *.json

Prints lines the app reads (voice_setup.py):  TOTAL <bytes>   BYTES <bytes so far>   DONE
An interrupted download carries on from where it stopped: huggingface_hub keeps partial files and resumes them, and
finished files are never fetched twice. Short network blips are retried here before giving up.
"""

import argparse
import fnmatch
import sys
import threading
import time
from pathlib import Path


def folder_bytes(folder: Path) -> int:
    total = 0
    try:
        for p in folder.rglob("*"):
            try:
                if p.is_file() and not p.is_symlink():
                    total += p.stat().st_size
            except OSError:
                pass
    except OSError:
        pass
    return total


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--repo", required=True)
    ap.add_argument("--allow", nargs="*", default=[])
    a = ap.parse_args()

    from huggingface_hub import HfApi, snapshot_download
    from huggingface_hub.constants import HF_HUB_CACHE

    allow = a.allow or None
    try:
        info = HfApi().model_info(a.repo, files_metadata=True)
        sizes = [s.size or 0 for s in info.siblings
                 if not allow or any(fnmatch.fnmatch(s.rfilename, pat) for pat in allow)]
        print(f"TOTAL {sum(sizes)}", flush=True)
    except Exception as e:   # noqa: BLE001 -- the size is only for the progress bar
        print(f"could not read the model's size ({type(e).__name__}); downloading anyway", flush=True)

    folder = Path(HF_HUB_CACHE) / ("models--" + a.repo.replace("/", "--"))
    stop = threading.Event()

    def report():
        while not stop.wait(1.0):
            print(f"BYTES {folder_bytes(folder)}", flush=True)
    threading.Thread(target=report, daemon=True).start()

    last = None
    for attempt in range(5):
        try:
            snapshot_download(a.repo, allow_patterns=allow)
            stop.set()
            print(f"BYTES {folder_bytes(folder)}", flush=True)
            print("DONE", flush=True)
            return 0
        except Exception as e:   # noqa: BLE001
            last = e
            print(f"download interrupted ({type(e).__name__}: {str(e)[:200]}); retrying in {5 * (attempt + 1)}s",
                  flush=True)
            time.sleep(5 * (attempt + 1))
    stop.set()
    print(f"error: download failed after retries: {type(last).__name__}: {str(last)[:300]}", flush=True)
    return 1


if __name__ == "__main__":
    sys.exit(main())
