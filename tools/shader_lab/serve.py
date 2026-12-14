"""Shader lab: a local page for comparing toon shaders on a VRM.
    python tools/shader_lab/serve.py [--port 8765] [--vrm C:/Lumi/avatar/LumiDetailed.vrm]
Serves on 127.0.0.1 only: the lab page from this folder, three.js / three-vrm from static/vendor, OrbitControls from
Lumi's vendor copy (same three r169), the one VRM at /model.vrm, Lumilite's static/ (for avatar_anim.js) and a
read-only stand-in for Lumilite's /api/animations (the clip list and the clips it has already baked)."""
import argparse, os, mimetypes, json
from urllib.parse import unquote
from http.server import ThreadingHTTPServer, SimpleHTTPRequestHandler

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.abspath(os.path.join(HERE, "..", ".."))
VENDOR = os.path.join(REPO, "static", "vendor")
CONTROLS = r"C:\Lumi\server\static\vendor\three\examples\jsm\controls"
STATIC = os.path.join(REPO, "static")
ANIMS = r"C:\LumiNite-Sandbox\Data\animations"          # Lumilite's animations folder (FBX + baked/*.json)
mimetypes.add_type("text/javascript", ".js")


def clip_list():
    out = []
    for f in sorted(os.listdir(ANIMS)) if os.path.isdir(ANIMS) else []:
        if not f.lower().endswith(".fbx"):
            continue
        stem = f[:-4]
        out.append({"file": f, "name": stem.split("_")[0].lower(), "baked": os.path.exists(os.path.join(ANIMS, "baked", f + ".json"))})
    return {"clips": out}


def make_handler(vrm):
    class H(SimpleHTTPRequestHandler):
        def send_json(self, code, obj):
            b = json.dumps(obj).encode()
            self.send_response(code); self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(b))); self.end_headers(); self.wfile.write(b)

        def do_GET(self):
            path = self.path.split("?", 1)[0]
            if path == "/api/animations":
                return self.send_json(200, clip_list())
            for kind in ("baked", "fbx"):
                pre = f"/api/animations/{kind}/"
                if path.startswith(pre):
                    name = os.path.basename(unquote(path[len(pre):]))
                    full = os.path.join(ANIMS, "baked", name + ".json") if kind == "baked" else os.path.join(ANIMS, name)
                    if not os.path.isfile(full):
                        return self.send_json(404, {"error": "not baked yet" if kind == "baked" else "no such animation"})
                    data = open(full, "rb").read()
                    self.send_response(200)
                    self.send_header("Content-Type", "application/json" if kind == "baked" else "application/octet-stream")
                    self.send_header("Content-Length", str(len(data))); self.end_headers(); self.wfile.write(data)
                    return
            return super().do_GET()

        def do_POST(self):                 # the animator offers newly baked clips back; the lab doesn't keep them
            n = int(self.headers.get("Content-Length") or 0)
            if n: self.rfile.read(n)
            return self.send_json(200, {"ok": True})

        def translate_path(self, path):
            path = path.split("?", 1)[0].split("#", 1)[0]
            if path == "/model.vrm":
                return vrm
            for prefix, root in (("/vendor/three/examples/jsm/controls/", CONTROLS), ("/vendor/", VENDOR), ("/static/", STATIC), ("/", HERE)):
                if path.startswith(prefix):
                    rel = path[len(prefix):] or "index.html"
                    full = os.path.abspath(os.path.join(root, *rel.split("/")))
                    return full if full.startswith(os.path.abspath(root)) else os.path.join(HERE, "__nope__")
            return os.path.join(HERE, "__nope__")

        def end_headers(self):
            self.send_header("Cache-Control", "no-store")
            super().end_headers()

        def log_message(self, *a):
            pass
    return H


if __name__ == "__main__":
    ap = argparse.ArgumentParser()
    ap.add_argument("--port", type=int, default=8765)
    ap.add_argument("--vrm", default=r"C:\Lumi\avatar\LumiDetailed.vrm")
    a = ap.parse_args()
    print(f"shader lab on http://127.0.0.1:{a.port}/  model {a.vrm}", flush=True)
    ThreadingHTTPServer(("127.0.0.1", a.port), make_handler(a.vrm)).serve_forever()
