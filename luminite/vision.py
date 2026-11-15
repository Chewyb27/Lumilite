"""Looking at images the user attaches.

Two routes, chosen per turn:
  * the chat model can see images itself -> the image goes into the user's message as an image part;
  * it can't -> a vision model describes the image first, and the description goes into the message as text.
If no model can look, the message says so plainly, and the companion is told not to guess.

Only free NVIDIA NIM vision models are listed by default (the same ones Lumi uses), or a vision model on the user's
own endpoint (vision.local_model). The key for each call is still chosen by llm.key_for, so a key never goes to a
provider it doesn't belong to.
"""

from __future__ import annotations

from . import llm, uploads

SENT_NOTE = "\n\n(They attached an image. You are seeing it yourself -- look at it and answer from what is in it.)"
DESCRIBE_PROMPT = ("Describe this image for a developer. Transcribe any visible text exactly. Mention layout, error "
                   "messages, numbers and colours. Under 300 words.")
COULD_NOT = ("\n\n[They attached an image ({names}), but you couldn't look at it this turn: {reason} Tell them that. "
             "Do not describe it or guess what is in it.]")
# an error on an image request that is worth trying another vision model for
RETRY_STATUS = {400, 404, 410, 413, 415, 429, 500, 502, 503, 504}


def chat_model_sees(s: dict) -> bool:
    v, p = s["vision"], s["provider"]
    if v.get("native") == "yes":
        return True
    if v.get("native") == "no":
        return False
    if p.get("kind") == "nim":
        return p.get("model") in (v.get("models") or [])
    return bool(v.get("local_model")) and v.get("local_model") == p.get("model")


def clients(s: dict) -> list[llm.Client]:
    """Vision-capable clients to try, in order."""
    v, p = s["vision"], s["provider"]
    if p.get("kind") == "nim":
        key = llm.key_for("nim", p["base_url"])
        return [llm.Client("nim", p["base_url"], m, key) for m in (v.get("models") or []) if m]
    if v.get("local_model"):
        return [llm.Client(p["kind"], p["base_url"], v["local_model"], llm.key_for(p["kind"], p["base_url"]))]
    return []


def image_parts(images: list[dict]) -> list[dict]:
    parts = []
    for i in images:
        parts.append({"type": "text", "text": f"They sent: {i['name']}"})
        parts.append({"type": "image_url", "image_url": {"url": i.get("url") or uploads.data_url(i["id"])}})
    return parts


def with_images(text: str, images: list[dict]) -> dict:
    return {"role": "user", "content": [{"type": "text", "text": text + SENT_NOTE}, *image_parts(images)]}


def could_not(images: list[dict], reason: str) -> str:
    return COULD_NOT.format(names=", ".join(i["name"] for i in images), reason=reason)


def worth_retrying(e: llm.LLMError) -> bool:
    return e.status is None or e.status in RETRY_STATUS


def describe(s: dict, images: list[dict], question: str) -> tuple[str, str]:
    """(description, model used). Raises llm.LLMError when no vision model could look."""
    tried = clients(s)
    if not tried:
        raise llm.LLMError("No vision model is set. Pick one in Settings -> Brain, or use NVIDIA NIM.")
    prompt = DESCRIBE_PROMPT + (f"\n\nThey asked: {question[:1000]}" if question.strip() else "")
    last: llm.LLMError | None = None
    for c in tried:
        try:
            text = c.complete_parts([{"type": "text", "text": prompt}, *image_parts(images)],
                                    max_tokens=int(s["vision"].get("describe_max_tokens") or 700), temperature=0.2)
            if text.strip():
                return text.strip(), c.model
            last = llm.LLMError("The vision model answered with nothing.")
        except llm.LLMError as e:
            last = e
            if not worth_retrying(e):
                break
    raise last
