"""Keep the motion files Lumilite shares with Lumi the same as Lumi's (static/hand_pose.js and friends).

They are Lumi's files, copied whole: change them there, then refresh them here. scripts/shared_motion.json holds the
hash of each copy (line endings aside) and where it came from, so an edit made here by mistake shows up.

    python scripts/sync_lumi_motion.py                                   check the copies against their hashes
    python scripts/sync_lumi_motion.py C:\\Lumi --ref upstream/main        take them from that commit of Lumi's repository
    python scripts/sync_lumi_motion.py C:\\Lumi\\server\\static             take them from a folder as it is now
    ... --check                                                          only say what differs (exit code 1)
"""
import argparse, hashlib, json, pathlib, subprocess, sys

FILES = ["hand_pose.js", "gestures.js", "joint_limits.js"]
ROOT = pathlib.Path(__file__).resolve().parent.parent
STATIC, MANIFEST = ROOT / "static", ROOT / "scripts" / "shared_motion.json"


def lf(data: bytes) -> bytes:
    return data.replace(b"\r\n", b"\n")


def sha(data: bytes) -> str:
    return hashlib.sha256(lf(data)).hexdigest()


def git(repo, *args) -> bytes:
    r = subprocess.run(["git", "-C", str(repo), *args], capture_output=True)
    if r.returncode:
        sys.exit(f"git {' '.join(args)}: {r.stderr.decode(errors='replace').strip()}")
    return r.stdout


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("source", nargs="?", help="Lumi's repository (with --ref) or its server/static folder")
    ap.add_argument("--ref", help="the commit or branch of Lumi's repository to read")
    ap.add_argument("--check", action="store_true", help="change nothing")
    a = ap.parse_args()
    have = json.loads(MANIFEST.read_text("utf-8")) if MANIFEST.exists() else {"from": None, "files": {}}
    edited = [f for f in FILES if (STATIC / f).exists() and have["files"].get(f) != sha((STATIC / f).read_bytes())]
    missing = [f for f in FILES if not (STATIC / f).exists()]
    if not a.source:
        for f in FILES:
            print(f"{f}: {'missing' if f in missing else 'changed here' if f in edited else 'ok'}")
        sys.exit(1 if edited or missing else 0)
    if a.ref:
        commit = git(a.source, "rev-parse", "--short=10", a.ref).decode().strip()
        want = {f: git(a.source, "show", f"{commit}:server/static/{f}") for f in FILES}
    else:
        commit = "working copy"
        want = {f: (pathlib.Path(a.source) / f).read_bytes() for f in FILES}
    differ = [f for f in FILES if f in missing or sha((STATIC / f).read_bytes()) != sha(want[f])]
    for f in FILES:
        print(f"{f}: {'differs from Lumi' if f in differ else 'same as Lumi'}{' (changed here since the last sync)' if f in edited else ''}")
    if a.check:
        sys.exit(1 if differ else 0)
    if edited and any(f in differ for f in edited):
        sys.exit("Not copied: a file was changed here. Move that change to Lumi (or git checkout it) first.")
    for f in differ:
        (STATIC / f).write_bytes(lf(want[f]))
    MANIFEST.write_text(json.dumps({"from": f"Lumi {commit}", "files": {f: sha(want[f]) for f in FILES}}, indent=2) + "\n", "utf-8", newline="\n")
    print(f"copied {len(differ)} file(s) from Lumi {commit}")


if __name__ == "__main__":
    main()
