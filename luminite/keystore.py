"""API keys and tokens, through the OS credential store (Windows Credential Manager via keyring).

Never in settings.json, never logged, never sent to the UI: the UI only ever learns whether a key is set. Fail loud:
if no usable keyring backend exists we refuse to store rather than fall back to a plaintext file.

Known names (anything else is refused, so a typo can't create a stray credential):
    nim             NVIDIA NIM API key
    openai_compat   key for a custom OpenAI-compatible endpoint
    fish            Fish Audio API key
    discord         Discord bot token
    hermes          Hermes dashboard password (login-gated dashboards only)
"""

from __future__ import annotations

import os

SERVICE = "LumiNite"
NAMES = ("nim", "openai_compat", "fish", "discord", "hermes")


class SecretStoreError(RuntimeError):
    pass


_memory_store: dict | None = None   # tests only: LUMINITE_FAKE_KEYRING=1


def _keyring():
    import keyring
    from keyring.backends import fail
    kr = keyring.get_keyring()
    if isinstance(kr, fail.Keyring):
        raise SecretStoreError("No secure credential store is available on this system, so keys can't be saved.")
    return keyring


def _fake() -> bool:
    return os.environ.get("LUMINITE_FAKE_KEYRING") == "1"


MEMORY_PREFIX = "memory."   # memories the user marked secret keep their text here, not on disk


def _check(name: str) -> None:
    if name not in NAMES and not (name.startswith(MEMORY_PREFIX) and len(name) < 64):
        raise SecretStoreError(f"unknown secret name: {name}")


def set_secret(name: str, value: str) -> None:
    global _memory_store
    _check(name)
    value = (value or "").strip()
    if _fake():
        _memory_store = _memory_store or {}
        if value:
            _memory_store[name] = value
        else:
            _memory_store.pop(name, None)
        return
    kr = _keyring()
    if value:
        kr.set_password(SERVICE, name, value)
    else:
        try:
            kr.delete_password(SERVICE, name)
        except Exception:   # noqa: BLE001 -- deleting a key that isn't there is fine
            pass


def get_secret(name: str) -> str:
    _check(name)
    if _fake():
        return (_memory_store or {}).get(name, "")
    try:
        return _keyring().get_password(SERVICE, name) or ""
    except SecretStoreError:
        return ""


def status() -> dict:
    """{name: bool} -- what the UI is allowed to know."""
    return {n: bool(get_secret(n)) for n in NAMES}


def all_values(extra_names=()) -> list[str]:
    """Every stored secret value, for the outbound scrubber (guard.py). Never returned over the API."""
    return [v for v in (get_secret(n) for n in (*NAMES, *extra_names)) if v]
