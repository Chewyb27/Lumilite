"""The companion's brain: one OpenAI-compatible chat client for every provider.

NVIDIA NIM (default), any OpenAI-compatible endpoint, Ollama, LM Studio and llama.cpp's server all speak
POST {base_url}/chat/completions with the same streaming and tool-call shapes, so there is one client.

Key isolation: a key only ever goes to the provider it belongs to. The NIM key is sent only to *.nvidia.com hosts
(whatever base_url says); the custom-endpoint key only to that endpoint; the local servers (Ollama, LM Studio, llama.cpp) get no key at all.
"""

from __future__ import annotations

import json
from urllib.parse import urlsplit

import httpx

from . import keystore, local_models

TIMEOUT = httpx.Timeout(connect=10, read=180, write=30, pool=10)


class LLMError(RuntimeError):
    """status is the provider's HTTP status, or None when it couldn't be reached at all."""

    def __init__(self, message: str, status: int | None = None):
        super().__init__(message)
        self.status = status


def _has_images(messages) -> bool:
    return any(isinstance(m.get("content"), list) and any(p.get("type") == "image_url" for p in m["content"])
               for m in messages or [])


class Client:
    def __init__(self, kind: str, base_url: str, model: str, key: str = ""):
        self.kind, self.base_url, self.model, self.key = kind, base_url.rstrip("/"), model, key

    def _headers(self) -> dict:
        h = {"Content-Type": "application/json"}
        if self.key:
            h["Authorization"] = f"Bearer {self.key}"
        return h

    def _body(self, messages, tools=None, stream=False, max_tokens=4096, temperature=0.6, thinking=False) -> dict:
        body = {"model": self.model, "messages": messages, "stream": stream, "max_tokens": max_tokens,
                "temperature": temperature}
        if tools:
            body["tools"] = tools
            body["tool_choice"] = "auto"
        # The model's own hidden reasoning is switched off: the companion's one-line thought is asked for in the
        # prompt instead, and on a home PC reasoning makes every reply many times slower (measured: 82 s -> 3 s).
        if self.kind in ("nim", "llamacpp") and not thinking:
            # both chat-template spellings (each model ignores the other's)
            body["chat_template_kwargs"] = {"thinking": False, "enable_thinking": False}
        elif self.kind == "ollama" and not thinking:
            body["reasoning_effort"] = "none"
        return body

    def stream(self, messages, tools=None, on_text=None, max_tokens=4096, cancel=None) -> dict:
        """Stream one completion. on_text(chunk) gets text as it lands. Returns
        {"content": str, "tool_calls": [{"id", "name", "arguments"}], "finish": str}."""
        if not self.model:
            raise LLMError("No model is set -- pick one in Settings -> Brain.")
        content, calls, finish = [], {}, ""
        try:
            with httpx.Client(timeout=TIMEOUT) as http:
                with http.stream("POST", f"{self.base_url}/chat/completions", headers=self._headers(),
                                 json=self._body(messages, tools, stream=True, max_tokens=max_tokens)) as r:
                    if r.status_code >= 400:
                        r.read()
                        raise LLMError(_explain(r.status_code, r.text, self.kind, _has_images(messages), self.model), r.status_code)
                    for line in r.iter_lines():
                        if cancel is not None and cancel.is_set():
                            finish = "cancelled"
                            break
                        if not line.startswith("data:"):
                            continue
                        data = line[5:].strip()
                        if data == "[DONE]":
                            break
                        try:
                            chunk = json.loads(data)
                        except ValueError:
                            continue
                        choice = (chunk.get("choices") or [{}])[0]
                        delta = choice.get("delta") or {}
                        if delta.get("content"):
                            content.append(delta["content"])
                            if on_text:
                                on_text(delta["content"])
                        for tc in delta.get("tool_calls") or []:
                            slot = calls.setdefault(tc.get("index", 0), {"id": "", "name": "", "arguments": ""})
                            slot["id"] = tc.get("id") or slot["id"]
                            fn = tc.get("function") or {}
                            slot["name"] += fn.get("name") or ""
                            slot["arguments"] += fn.get("arguments") or ""
                        finish = choice.get("finish_reason") or finish
        except httpx.HTTPError as e:
            raise LLMError(self._unreachable(e)) from e
        tool_calls = [{**c, "id": c["id"] or f"call_{i}"} for i, c in sorted(calls.items()) if c["name"]]
        return {"content": "".join(content), "tool_calls": tool_calls, "finish": finish}

    def complete(self, prompt: str, max_tokens: int = 3000, temperature: float = 0.6) -> str:
        """One non-streamed answer to a single prompt (reflection passes, setup previews)."""
        return self.complete_parts(prompt, max_tokens, temperature)

    def complete_parts(self, content, max_tokens: int = 3000, temperature: float = 0.6) -> str:
        """One non-streamed answer to one user message; content is a string or a list of text / image_url parts."""
        messages = [{"role": "user", "content": content}]
        try:
            with httpx.Client(timeout=TIMEOUT) as http:
                r = http.post(f"{self.base_url}/chat/completions", headers=self._headers(),
                              json=self._body(messages, max_tokens=max_tokens, temperature=temperature))
        except httpx.HTTPError as e:
            raise LLMError(self._unreachable(e)) from e
        if r.status_code >= 400:
            raise LLMError(_explain(r.status_code, r.text, self.kind, _has_images(messages), self.model), r.status_code)
        return (((r.json().get("choices") or [{}])[0].get("message") or {}).get("content") or "")

    def _unreachable(self, e: Exception) -> str:
        if local_models.is_local(self.kind) and isinstance(e, (httpx.ConnectError, httpx.ConnectTimeout)):
            return local_models.unreachable(self.kind, self.base_url)
        if local_models.is_local(self.kind) and isinstance(e, httpx.ReadTimeout):
            return (f"{local_models.server_name(self.kind)} took too long to answer. The first reply after a model "
                    "loads can be slow; if it stays slow, the model is too big for this PC -- try a smaller one.")
        return f"Couldn't reach {self.base_url} ({type(e).__name__})."

    def models(self) -> list[str]:
        try:
            with httpx.Client(timeout=httpx.Timeout(10)) as http:
                r = http.get(f"{self.base_url}/models", headers=self._headers())
        except httpx.HTTPError as e:
            raise LLMError(self._unreachable(e)) from e
        if r.status_code >= 400:
            raise LLMError(_explain(r.status_code, r.text, self.kind), r.status_code)
        return sorted(m.get("id", "") for m in r.json().get("data", []) if m.get("id"))


def _explain(status: int, body: str, kind: str, had_images: bool = False, model: str = "") -> str:
    if had_images and status == 400:
        return "That model can't take images (HTTP 400)."
    if had_images and status == 413:
        return "The provider says the image is too big (HTTP 413). Try a smaller one."
    if local_models.is_local(kind) and (said := local_models.explain(kind, status, body, model)):
        return said
    if status in (401, 403):
        return f"The {kind} provider refused the API key (HTTP {status}). Check it in Settings -> Keys."
    if status == 404:
        return f"The model or endpoint wasn't found (HTTP 404). Check the model name in Settings -> Brain."
    if status == 429:
        return "The provider is rate-limiting us (HTTP 429). Give it a moment."
    snippet = " ".join(str(body or "").split())[:200]
    return f"The provider answered HTTP {status}: {snippet}"


def key_for(kind: str, base_url: str) -> str:
    host = (urlsplit(base_url).hostname or "").lower()
    if kind == "nim":
        return keystore.get_secret("nim") if host == "nvidia.com" or host.endswith(".nvidia.com") else ""
    if kind == "openai":
        # pinned to the host it was saved for: changing the address later never sends this key somewhere new
        from . import settings
        saved_for = settings.load().get("openai_key_host") or ""
        return keystore.get_secret("openai_compat") if saved_for and saved_for == host else ""
    return ""


def from_settings(s: dict) -> Client:
    p = s["provider"]
    return Client(p["kind"], p["base_url"], p.get("model", ""), key_for(p["kind"], p["base_url"]))
