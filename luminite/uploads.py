"""Files the user attaches to a chat message: images and text files.

They are uploaded one at a time (POST /api/uploads, size-capped while streaming), checked by what the bytes are
rather than what the browser says they are, and saved under <data>/uploads/ with a random prefix. A chat message
then names them by id. History keeps the ids and names only -- never image bytes.

The id format is the whole sandbox: path_for() accepts nothing but "<12 hex>_<safe name>", so no id can point
outside the uploads folder.
"""

from __future__ import annotations

import base64
import re
import uuid
from pathlib import Path

from . import paths

MAX_FILES = 6                       # per message
MAX_IMAGE_BYTES = 6 * 1024 * 1024
MAX_DOC_BYTES = 2 * 1024 * 1024
TEXT_CHARS_PER_FILE = 15_000
TEXT_CHARS_TOTAL = 30_000
IMAGE_EXT = {"image/jpeg": ".jpg", "image/png": ".png", "image/webp": ".webp", "image/gif": ".gif"}
EXT_MIME = {".jpg": "image/jpeg", ".jpeg": "image/jpeg", ".png": "image/png", ".webp": "image/webp", ".gif": "image/gif"}
TEXT_SUFFIXES = {".txt", ".md", ".markdown", ".json", ".jsonl", ".csv", ".tsv", ".log", ".py", ".js", ".mjs", ".ts", ".tsx",
                 ".jsx", ".html", ".htm", ".css", ".yaml", ".yml", ".toml", ".ini", ".cfg", ".xml", ".sh", ".bat", ".ps1",
                 ".c", ".h", ".cpp", ".hpp", ".cs", ".java", ".go", ".rs", ".rb", ".php", ".sql", ".lua", ".kt", ".swift",
                 ".gd", ".glsl", ".env", ".diff", ".patch", ".tex", ".rst"}
ID_RE = re.compile(r"[0-9a-f]{12}_[A-Za-z0-9_.\-]{1,120}")


class UploadError(ValueError):
    """The message is for the user: plain words."""


def folder() -> Path:
    return paths.sub("uploads")


def safe_name(name: str) -> str:
    stem = re.sub(r"[^A-Za-z0-9_.-]", "_", Path(name or "file").name).lstrip(".")[:60]
    return stem or "file"


def _image_mime(data: bytes) -> str | None:
    if data[:3] == b"\xff\xd8\xff":
        return "image/jpeg"
    if data[:8] == b"\x89PNG\r\n\x1a\n":
        return "image/png"
    if data[:6] in (b"GIF87a", b"GIF89a"):
        return "image/gif"
    if data[:4] == b"RIFF" and data[8:12] == b"WEBP":
        return "image/webp"
    return None


def sniff(data: bytes, name: str, claimed: str = "") -> tuple[str, str]:
    """("image" | "text", mime), decided by the bytes. Raises UploadError for anything else."""
    mime = _image_mime(data)
    if mime:
        return "image", mime
    suffix = Path(name).suffix.lower()
    if (claimed or "").startswith("image/") or suffix in EXT_MIME:
        raise UploadError("That doesn't look like a real image.")
    if b"\0" not in data[:4096] and (suffix in TEXT_SUFFIXES or (claimed or "").startswith("text/")):
        try:
            data.decode("utf-8")
            return "text", "text/plain"
        except UnicodeDecodeError:
            if data[:2] in (b"\xff\xfe", b"\xfe\xff"):
                return "text", "text/plain"
    raise UploadError("I can't read that kind of file. Images and text files only.")


def save(data: bytes, name: str, claimed: str = "") -> dict:
    if not data:
        raise UploadError("That file is empty.")
    kind, mime = sniff(data, name, claimed)
    if kind == "image" and len(data) > MAX_IMAGE_BYTES:
        raise UploadError("That image is over 6 MB. Shrink it first.")
    if kind == "text" and len(data) > MAX_DOC_BYTES:
        raise UploadError("That file is over 2 MB.")
    clean = safe_name(name)
    if kind == "image" and Path(clean).suffix.lower() not in EXT_MIME:
        clean += IMAGE_EXT[mime]
    file_id = f"{uuid.uuid4().hex[:12]}_{clean}"
    target = folder() / file_id
    tmp = target.with_name(target.name + ".tmp")
    tmp.write_bytes(data)
    tmp.replace(target)
    return {"id": file_id, "name": clean, "type": mime, "kind": kind, "size": len(data)}


def path_for(file_id: str) -> Path | None:
    if not isinstance(file_id, str) or not ID_RE.fullmatch(file_id):
        return None
    p = folder() / file_id
    return p if p.is_file() else None


def describe(file_id: str) -> dict | None:
    """{"id", "name", "type", "kind", "size"} for a saved upload, read back from the file itself."""
    p = path_for(file_id)
    if not p:
        return None
    mime = _image_mime(p.read_bytes()[:16])
    return {"id": file_id, "name": file_id[13:], "type": mime or "text/plain", "kind": "image" if mime else "text",
            "size": p.stat().st_size}


def data_url(file_id: str) -> str:
    p = path_for(file_id)
    data = p.read_bytes()
    return f"data:{_image_mime(data) or 'application/octet-stream'};base64,{base64.b64encode(data).decode()}"


def text_of(file_id: str) -> str:
    data = path_for(file_id).read_bytes()
    if data[:2] in (b"\xff\xfe", b"\xfe\xff"):
        return data.decode("utf-16", errors="replace")
    return data.decode("utf-8", errors="replace")


def build_message_text(items: list[dict]) -> str:
    """What is added to the user's message for its attachments: text files inline (capped), images by name."""
    if not items:
        return ""
    out = ["\n\n[Attached: " + ", ".join(i["name"] for i in items) + "]"]
    left = TEXT_CHARS_TOTAL
    for i in items:
        if i["kind"] == "image":
            out.append(f"[Image: {i['name']}]")
            continue
        text = text_of(i["id"])
        take = max(0, min(TEXT_CHARS_PER_FILE, left))
        left -= min(len(text), take)
        block = f"[File: {i['name']}]\n```\n{text[:take]}\n```"
        if len(text) > take:
            block += f"\n[...the rest was cut off. read_upload with id {i['id']} reads more]"
        out.append(block)
    return "\n".join(out)
