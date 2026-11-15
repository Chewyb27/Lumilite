"""Download one model's files from Hugging Face into a plain folder, resuming where it stopped.

Runs with a voice venv's python (never inside the app):

    <venv python> model_fetch.py --repo ResembleAI/chatterbox-turbo --dest <folder> --allow *.safetensors *.json

Prints lines the app reads (voice_setup.py):  TOTAL <bytes>   BYTES <bytes so far>   DONE

Why not huggingface_hub's own cache: it only resumes a partial file within one run. Close the app halfway through a
4 GB file and it starts that file again. Here every file is written to <name>.part and continued with an HTTP Range
request, across restarts, for as long as it takes; a stalled connection is dropped and picked up again; and each
large file is checked against the SHA-256 Hugging Face publishes before it is accepted. The engines then load from
the folder directly, so nothing else is ever fetched.
"""

import argparse
import fnmatch
import hashlib
import sys
import time
from pathlib import Path

CHUNK = 1024 * 1024
MAX_FAILS = 8          # consecutive attempts that made no progress at all


class FetchError(RuntimeError):
    pass


def fetch(client, url: str, dest: Path, size: int, sha256: str | None, progress=lambda n: None, sleep=time.sleep):
    """Download url to dest, continuing dest.part if it is there. progress(n) is called with bytes written so far."""
    import httpx
    if dest.is_file() and (not size or dest.stat().st_size == size):
        progress(dest.stat().st_size)
        return
    dest.parent.mkdir(parents=True, exist_ok=True)
    part = dest.with_name(dest.name + ".part")
    fails = 0
    while True:
        have = part.stat().st_size if part.exists() else 0
        if size and have > size:
            part.unlink()
            have = 0
        if size and have == size:
            break
        before = have
        try:
            headers = {"Range": f"bytes={have}-"} if have else {}
            with client.stream("GET", url, headers=headers, follow_redirects=True) as r:
                if r.status_code == 416:                     # asked past the end: the part file is not what we thought
                    part.unlink(missing_ok=True)
                    continue
                if r.status_code not in (200, 206):
                    raise FetchError(f"HTTP {r.status_code} for {dest.name}")
                resumed = have and r.status_code == 206
                if not resumed:
                    have = 0
                with open(part, "ab" if resumed else "wb") as f:
                    for chunk in r.iter_bytes(CHUNK):
                        f.write(chunk)
                        have += len(chunk)
                        progress(have)
            if not size:
                break
        except OSError as e:
            if getattr(e, "errno", None) == 28:              # disk full: retrying will not help
                raise
            fails = _failed(e, fails, have > before, dest, sleep)
        except (httpx.HTTPError, FetchError) as e:
            fails = _failed(e, fails, have > before, dest, sleep)
    if sha256:
        h = hashlib.sha256()
        with open(part, "rb") as f:
            for block in iter(lambda: f.read(8 * CHUNK), b""):
                h.update(block)
        if h.hexdigest() != sha256:
            part.unlink()
            raise FetchError(f"{dest.name} arrived damaged (checksum mismatch); it will be downloaded again")
    part.replace(dest)


def _failed(e, fails: int, progressed: bool, dest: Path, sleep) -> int:
    fails = 1 if progressed else fails + 1
    if fails > MAX_FAILS:
        raise FetchError(f"download failed: connection keeps dropping on {dest.name} ({type(e).__name__}: {e})")
    print(f"connection interrupted on {dest.name} ({type(e).__name__}); continuing in {min(30, 3 * fails)}s",
          flush=True)
    sleep(min(30, 3 * fails))
    return fails


def wanted(repo: str, allow: list[str]) -> tuple[str, list[dict]]:
    """(revision, [{name, size, sha256}]) for the files of repo that match allow (all files when allow is empty)."""
    from huggingface_hub import HfApi
    info = HfApi().model_info(repo, files_metadata=True)
    files = []
    for s in info.siblings:
        if allow and not any(fnmatch.fnmatch(s.rfilename, pat) for pat in allow):
            continue
        lfs = getattr(s, "lfs", None)
        sha = (lfs.get("sha256") if isinstance(lfs, dict) else getattr(lfs, "sha256", None)) if lfs else None
        files.append({"name": s.rfilename, "size": int(s.size or 0), "sha256": sha})
    return info.sha, files


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--repo", required=True)
    ap.add_argument("--dest", required=True)
    ap.add_argument("--allow", nargs="*", default=[])
    a = ap.parse_args()
    import httpx

    dest = Path(a.dest)
    last = None
    for attempt in range(4):                                  # the file list itself needs the network too
        try:
            revision, files = wanted(a.repo, a.allow)
            break
        except Exception as e:   # noqa: BLE001
            last = e
            print(f"could not reach Hugging Face ({type(e).__name__}); trying again in {5 * (attempt + 1)}s", flush=True)
            time.sleep(5 * (attempt + 1))
    else:
        print(f"error: connection failed: {type(last).__name__}: {str(last)[:300]}", flush=True)
        return 1
    print(f"TOTAL {sum(f['size'] for f in files)}", flush=True)

    done = 0
    shown = [0.0]

    def progress_for(base):
        def progress(n):
            now = time.time()
            if now - shown[0] >= 1.0:
                shown[0] = now
                print(f"BYTES {base + n}", flush=True)
        return progress

    try:
        with httpx.Client(timeout=httpx.Timeout(30.0, read=45.0)) as client:
            for f in sorted(files, key=lambda x: x["size"]):   # small files first: quick signs of life
                url = f"https://huggingface.co/{a.repo}/resolve/{revision}/{f['name']}"
                fetch(client, url, dest / f["name"], f["size"], f["sha256"], progress_for(done))
                done += f["size"]
                print(f"BYTES {done}", flush=True)
    except OSError as e:
        print(f"error: {type(e).__name__}: {e}", flush=True)
        return 1
    except FetchError as e:
        print(f"error: {e}", flush=True)
        return 1
    (dest / ".complete").write_text(revision, encoding="utf-8")
    print("DONE", flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
