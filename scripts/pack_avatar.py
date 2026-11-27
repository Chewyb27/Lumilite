"""Prepare a VRM 1.0 avatar to ship as a Lumi-Nite preset.

    python scripts/pack_avatar.py <in.vrm> <out.vrm> --name Ember

- Normal maps over 2048 px go to 2048 (the 4K ones were half of every file; colour textures keep full size), the
  thumbnail to 512, and every PNG is re-compressed. Geometry and everything else are copied byte for byte.
- Meta: the given name; redistribution and modification allowed (they ship with an MIT app), credit to the author;
  VRM's sexual / violent / political / antisocial usage flags stay off.
- Material and image names lose the "Lumi" prefix the character builder gave them (Lumi-Nite's characters are their
  own; that name belongs to the author's other project).
"""

import argparse, io, json, struct

from PIL import Image

ap = argparse.ArgumentParser()
ap.add_argument("src")
ap.add_argument("dst")
ap.add_argument("--name", required=True)
ap.add_argument("--normal-max", type=int, default=2048)
a = ap.parse_args()

b = open(a.src, "rb").read()
magic, ver, _ = struct.unpack_from("<4sII", b, 0)
assert magic == b"glTF" and ver == 2, "not a glTF 2 binary"
jlen, jtype = struct.unpack_from("<I4s", b, 12)
g = json.loads(b[20:20 + jlen])
blen, btype = struct.unpack_from("<I4s", b, 20 + jlen)
assert btype == b"BIN\x00"
bin_ = b[28 + jlen:28 + jlen + blen]
views = g["bufferViews"]
thumb = g["extensions"]["VRMC_vrm"]["meta"].get("thumbnailImage")

new_data = {}
for i, im in enumerate(g.get("images", [])):
    v = views[im["bufferView"]]
    raw = bin_[v.get("byteOffset", 0):v.get("byteOffset", 0) + v["byteLength"]]
    if im.get("mimeType") != "image/png":
        continue
    img = Image.open(io.BytesIO(raw))
    img.load()
    name = (im.get("name") or "").lower()
    limit = 512 if i == thumb else a.normal_max if ("nrm" in name or "_nml" in name or "normal" in name) else None
    if limit and max(img.size) > limit:
        scale = limit / max(img.size)
        img = img.resize((max(1, round(img.width * scale)), max(1, round(img.height * scale))), Image.LANCZOS)
    out = io.BytesIO()
    img.save(out, "PNG", optimize=True, compress_level=9)
    if out.tell() < len(raw) or limit:
        new_data[im["bufferView"]] = out.getvalue()

# rebuild the binary chunk in bufferView order, 4-byte aligned
parts, off = [], 0
for vi, v in enumerate(views):
    data = new_data.get(vi)
    if data is None:
        data = bin_[v.get("byteOffset", 0):v.get("byteOffset", 0) + v["byteLength"]]
    pad = (-off) % 4
    if pad:
        parts.append(b"\x00" * pad)
        off += pad
    v["byteOffset"] = off
    v["byteLength"] = len(data)
    parts.append(data)
    off += len(data)
new_bin = b"".join(parts)
new_bin += b"\x00" * ((-len(new_bin)) % 4)
g["buffers"][0]["byteLength"] = len(new_bin)

meta = g["extensions"]["VRMC_vrm"]["meta"]
meta.update({
    "name": a.name,
    "version": "1",
    "avatarPermission": "everyone",
    "commercialUsage": "corporation",
    "creditNotation": "required",
    "allowRedistribution": True,
    "modification": "allowModificationRedistribution",
    "allowExcessivelySexualUsage": False,
    "allowExcessivelyViolentUsage": False,
    "allowPoliticalOrReligiousUsage": False,
    "allowAntisocialOrHateUsage": False,
})
meta.pop("otherLicenseUrl", None)
for m in g.get("materials", []):
    if m.get("name", "").startswith("Lumi_"):
        m["name"] = "Base_" + m["name"][5:]
for im in g.get("images", []):
    n = im.get("name") or ""
    if n.startswith("L_"):
        im["name"] = n[2:]

js = json.dumps(g, separators=(",", ":"), ensure_ascii=False).encode("utf-8")
js += b" " * ((-len(js)) % 4)
total = 12 + 8 + len(js) + 8 + len(new_bin)
with open(a.dst, "wb") as f:
    f.write(struct.pack("<4sII", b"glTF", 2, total))
    f.write(struct.pack("<I4s", len(js), b"JSON"))
    f.write(js)
    f.write(struct.pack("<I4s", len(new_bin), b"BIN\x00"))
    f.write(new_bin)
print(f"{a.dst}: {len(b) / 1048576:.1f} MB -> {total / 1048576:.1f} MB")
