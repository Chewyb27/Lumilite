"""Writes THIRD_PARTY_LICENSES.txt: the licence and notice texts of everything compiled into or shipped with the
Windows app, which MIT, BSD, ISC, Zlib and Apache-2.0 all ask to travel with the binary.

    python scripts/third_party_licenses.py           regenerate it (after changing Cargo.lock or a vendored library)
    python scripts/third_party_licenses.py --check   fail if it is out of date (the build runs this)

Crates come from `cargo metadata` for the Windows target, following normal (not build or dev) dependencies from
lumilite, so Linux-only and build-only crates are left out, matching what is in Lumilite.exe. Their texts are read
from the crate sources cargo already downloaded. Standard library only.
"""

import json, os, subprocess, sys, urllib.request

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
OUT = os.path.join(ROOT, "THIRD_PARTY_LICENSES.txt")
NAMES = ("license", "licence", "copying", "notice", "unlicense", "copyright")
# bundled outside Cargo: the vendored browser libraries (their LICENSE files also sit beside them in static/vendor)
VENDORED = [("three.js r169", "static/vendor/three/LICENSE"), ("@pixiv/three-vrm", "static/vendor/three-vrm/LICENSE"),
            ("Basis Universal transcoder", "static/vendor/three/examples/jsm/libs/basis/LICENSE"),
            ("marked", "static/vendor/marked/LICENSE.md"), ("DOMPurify (used under Apache-2.0)", "static/vendor/dompurify/LICENSE"),
            ("CodeMirror 6 and Lezer (the code tab's editor)", "static/vendor/codemirror/LICENSE")]
UV_VERSION = "0.13.7"  # keep in step with scripts/build_windows.ps1
ZONOS3_COMMIT = "77a3bafdeb2eb2b99d1c15d2bf3339b6062bfc74"  # keep in step with scripts/build_zonos3.ps1
GGML_COMMIT = "a05c9922613c6a2230dbb1d0de679519ecafb4f0"    # ZONOS3's ggml submodule at that commit
# texts fetched once and kept in scripts/.licenses_cache.json (so the build needs no network): uv, and crates whose
# published package has no licence file (webview2-com: MIT, the text from its repository)
FETCHED = {
    "uv": [("LICENSE-MIT", f"https://raw.githubusercontent.com/astral-sh/uv/{UV_VERSION}/LICENSE-MIT"),
           ("LICENSE-APACHE", f"https://raw.githubusercontent.com/astral-sh/uv/{UV_VERSION}/LICENSE-APACHE")],
    "webview2-com": [("LICENSE (from github.com/wravery/webview2-rs)", "https://raw.githubusercontent.com/wravery/webview2-rs/main/LICENSE")],
    # the voice server built by scripts/build_zonos3.ps1 (keep the commits in step with it): ZONOS3 itself, the parts
    # its NOTICE lists that are compiled into the server, ggml and the text normaliser
    "zonos3": [("LICENSE", f"https://raw.githubusercontent.com/Zyphra/ZONOS3-Mini/{ZONOS3_COMMIT}/LICENSE"),
               ("NOTICE", f"https://raw.githubusercontent.com/Zyphra/ZONOS3-Mini/{ZONOS3_COMMIT}/NOTICE"),
               ("nemo-Apache-2.0.txt", f"https://raw.githubusercontent.com/Zyphra/ZONOS3-Mini/{ZONOS3_COMMIT}/third_party/licenses/nemo-Apache-2.0.txt"),
               ("sacremoses-MIT.txt", f"https://raw.githubusercontent.com/Zyphra/ZONOS3-Mini/{ZONOS3_COMMIT}/third_party/licenses/sacremoses-MIT.txt"),
               ("unicode-3.0.txt", f"https://raw.githubusercontent.com/Zyphra/ZONOS3-Mini/{ZONOS3_COMMIT}/third_party/licenses/unicode-3.0.txt"),
               ("ggml LICENSE", f"https://raw.githubusercontent.com/ggml-org/ggml/{GGML_COMMIT}/LICENSE"),
               ("zyphra-textnorm LICENSE", "https://raw.githubusercontent.com/Zyphra/zyphra-textnorm/v0.3.2/LICENSE")],
}


def crates():
    meta = json.loads(subprocess.run(["cargo", "metadata", "--format-version", "1", "--filter-platform", "x86_64-pc-windows-msvc"],
                                     cwd=ROOT, capture_output=True, text=True, encoding="utf-8", check=True).stdout)
    pk = {p["id"]: p for p in meta["packages"]}
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    root = meta["resolve"]["root"]
    seen, stack = set(), [root]
    while stack:
        i = stack.pop()
        if i in seen:
            continue
        seen.add(i)
        for d in nodes[i]["deps"]:
            if any(k["kind"] is None for k in d["dep_kinds"]):
                stack.append(d["pkg"])
    seen.discard(root)
    return sorted((pk[i] for i in seen), key=lambda p: (p["name"], p["version"]))


def texts_of(pkg):
    d = os.path.dirname(pkg["manifest_path"])
    out = []
    for f in sorted(os.listdir(d)):
        if f.lower().startswith(NAMES) and os.path.isfile(os.path.join(d, f)):
            out.append((f, open(os.path.join(d, f), encoding="utf-8", errors="replace").read().strip()))
    if pkg.get("license_file") and not out:
        p = os.path.join(d, pkg["license_file"])
        out.append((os.path.basename(p), open(p, encoding="utf-8", errors="replace").read().strip()))
    return out


def fetched(key):
    cache_path = os.path.join(ROOT, "scripts", ".licenses_cache.json")
    cache = json.load(open(cache_path, encoding="utf-8")) if os.path.exists(cache_path) else {}
    want = [u for _, u in FETCHED[key]]
    if [x[1] for x in cache.get(key, [])] != want:
        cache[key] = [[name, url, urllib.request.urlopen(url, timeout=30).read().decode("utf-8").strip()] for name, url in FETCHED[key]]
        with open(cache_path, "w", encoding="utf-8") as f:
            json.dump(cache, f, indent=1, sort_keys=True)
    return [(name, text) for name, _, text in cache[key]]


def build():
    parts = ["Third-party licences for Lumilite (Windows build)",
             "Generated by scripts/third_party_licenses.py. Lumilite's own code is MIT (LICENSE); what each part is for",
             "is in THIRD_PARTY.md. Identical licence texts are printed once and referred to after that.", ""]
    seen_text = {}
    missing = []

    def section(title, spdx, files):
        parts.append("=" * 100)
        parts.append(f"{title}{f'  --  {spdx}' if spdx else ''}")
        parts.append("=" * 100)
        if not files:
            missing.append(title)
            parts.append("(no licence file in the published package; licence as declared above)")
        for name, text in files:
            key = text.strip()
            if key in seen_text:
                parts.append(f"[{name}: same text as {seen_text[key]}]")
            else:
                seen_text[key] = f"{title} {name}"
                parts.append(f"--- {name}")
                parts.append(text)
        parts.append("")

    for p in crates():
        files = texts_of(p)
        if not files and p["name"].startswith("webview2-com"):
            files = fetched("webview2-com")
        section(f"{p['name']} {p['version']}", p.get("license") or "", files)
    for title, rel in VENDORED:
        section(title, "", [(os.path.basename(rel), open(os.path.join(ROOT, rel), encoding="utf-8").read().strip())])
    section(f"uv {UV_VERSION} (Astral; bundled as bin/uv.exe)", "MIT OR Apache-2.0", fetched("uv"))
    section(f"ZONOS3-Mini {ZONOS3_COMMIT[:7]} (Zyphra; bundled as bin/zonos3: zonos3-server, zonos3-cli, ggml)", "MIT", fetched("zonos3"))
    return "\n".join(parts).replace("\r\n", "\n") + "\n", missing


if __name__ == "__main__":
    text, missing = build()
    if "--check" in sys.argv:
        have = open(OUT, encoding="utf-8").read() if os.path.exists(OUT) else ""
        if have != text:
            sys.exit("THIRD_PARTY_LICENSES.txt is out of date: run  python scripts/third_party_licenses.py  and commit it")
        print("THIRD_PARTY_LICENSES.txt is up to date")
    else:
        open(OUT, "w", encoding="utf-8", newline="\n").write(text)
        print(f"wrote {OUT} ({len(text) // 1024} KB)")
    if missing:
        print("no licence file shipped by:", ", ".join(missing))
