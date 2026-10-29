"""The companion's inner state: a small persistent "how am I right now" (mood vector + need meters), ported from Lumi's
server/process/inner_state.py with the same numbers.

  mood:   valence -1..1 (gloomy..bright), activation 0..1 (calm..wired), energy 0..1 (drained..fresh)
  needs:  social / curiosity / creative, 0..1 -- low means unmet; time drains them, events top them up

Decay is lazy: every read applies exponential recovery toward the baselines for the elapsed time, so restarts lose
nothing and nothing runs in the background. Energy's baseline follows the wall clock (low at night). Events are
deterministic nudges; the personality-sheet pass (persona.evolve) also returns an LLM read of how an exchange left
them, blended in at low weight. The mind map's core takes its colour from the mood. Nothing here raises on a read.
"""

from __future__ import annotations

import json
import threading
import time

from . import paths

_MOOD_HALF_LIFE_S = {"valence": 6 * 3600, "activation": 3 * 3600, "energy": 4 * 3600}
_NEED_HALF_LIFE_S = {"social": 12 * 3600, "curiosity": 18 * 3600, "creative": 24 * 3600}
_MOOD_BASELINE = {"valence": 0.15, "activation": 0.35}
_NEED_BASELINE = 0.35
_CLAMPS = {"valence": (-1.0, 1.0), "activation": (0.0, 1.0), "energy": (0.0, 1.0),
           "social": (0.0, 1.0), "curiosity": (0.0, 1.0), "creative": (0.0, 1.0)}
_DEFAULTS = {"valence": 0.15, "activation": 0.35, "energy": 0.7, "social": 0.5, "curiosity": 0.5, "creative": 0.5}

EVENT_DELTAS = {
    "user_message": {"valence": 0.05, "activation": 0.06, "social": 0.18, "curiosity": 0.04},
    "reply_sent": {"energy": -0.015, "creative": 0.02, "activation": -0.02},
    # Lumi-Nite's own: work in a repo is what Lumi's "computer" room activity was
    "tool_work": {"curiosity": 0.03, "creative": 0.02},
    "tool_failed": {"valence": -0.03, "activation": 0.03},
}
READ_BLEND = 0.25

_lock = threading.Lock()


def _path():
    return paths.mind_dir() / "inner_state.json"


def _clamp(axis, value):
    lo, hi = _CLAMPS[axis]
    return max(lo, min(hi, value))


def _energy_baseline(now=None):
    lt = time.localtime(now or time.time())
    hour = lt.tm_hour + lt.tm_min / 60.0
    if 8 <= hour < 22:
        return 0.75
    if 23 <= hour or hour < 6:
        return 0.25
    if 22 <= hour < 23:
        return 0.75 - (hour - 22) * 0.5
    return 0.25 + (hour - 6) * (0.5 / 2.0)


def _recover(value, baseline, half_life_s, elapsed):
    return value if elapsed <= 0 else baseline + (value - baseline) * (0.5 ** (elapsed / half_life_s))


def _decay(state, now):
    elapsed = max(0.0, now - float(state.get("updated_at") or now))
    for axis in state["mood"]:
        base = _energy_baseline(now) if axis == "energy" else _MOOD_BASELINE[axis]
        state["mood"][axis] = _recover(state["mood"][axis], base, _MOOD_HALF_LIFE_S[axis], elapsed)
    for axis in state["needs"]:
        state["needs"][axis] = _recover(state["needs"][axis], _NEED_BASELINE, _NEED_HALF_LIFE_S[axis], elapsed)
    state["updated_at"] = now
    return state


def _load(now):
    try:
        raw = json.loads(_path().read_text(encoding="utf-8"))
        state = {
            "mood": {k: _clamp(k, float(raw.get("mood", {}).get(k, _DEFAULTS[k]))) for k in ("valence", "activation", "energy")},
            "needs": {k: _clamp(k, float(raw.get("needs", {}).get(k, _DEFAULTS[k]))) for k in ("social", "curiosity", "creative")},
            "updated_at": float(raw.get("updated_at") or 0),
        }
    except (OSError, ValueError, TypeError, AttributeError):
        state = {"mood": {k: _DEFAULTS[k] for k in ("valence", "activation", "energy")},
                 "needs": {k: _DEFAULTS[k] for k in ("social", "curiosity", "creative")}, "updated_at": 0}
    if not state["updated_at"]:
        state["updated_at"] = now
    return _decay(state, now)


def _save(state):
    try:
        paths.write_atomic(_path(), json.dumps(state))
    except OSError:
        pass


def snapshot() -> dict:
    with _lock:
        return _load(time.time())


def _nudge(deltas: dict) -> None:
    with _lock:
        state = _load(time.time())
        for axis, delta in deltas.items():
            group = "mood" if axis in state["mood"] else "needs"
            state[group][axis] = _clamp(axis, state[group][axis] + delta)
        _save(state)


def apply_event(kind: str) -> None:
    if kind in EVENT_DELTAS:
        _nudge(EVENT_DELTAS[kind])


def apply_read(read) -> None:
    """Blend an LLM read ({valence, activation, energy, social, curiosity, creative}) in; malformed values are ignored."""
    if not isinstance(read, dict):
        return
    with _lock:
        state = _load(time.time())
        moved = False
        for axis, value in read.items():
            group = "mood" if axis in state["mood"] else ("needs" if axis in state["needs"] else None)
            if group is None:
                continue
            try:
                v = float(value)
            except (TypeError, ValueError):
                continue
            lo, hi = _CLAMPS[axis]
            if lo <= v <= hi:
                state[group][axis] = _clamp(axis, state[group][axis] * (1 - READ_BLEND) + v * READ_BLEND)
                moved = True
        if moved:
            _save(state)


_MOOD_WORDS = ((-0.35, "quite low"), (-0.08, "a bit flat"), (0.3, "even"), (0.6, "in a good mood"), (1.1, "genuinely happy"))
_ACTIVATION_WORDS = ((0.2, "calm"), (0.5, "settled"), (0.75, "restless"), (1.1, "wired"))
_ENERGY_WORDS = ((0.3, "low energy"), (0.75, "moderate energy"), (1.1, "plenty of energy"))
_NEED_WORDS = {"social": ((0.3, "not much company lately"), (0.55, ""), (1.1, "well caught up with people")),
               "curiosity": ((0.3, "nothing nagging at you"), (0.55, ""), (1.1, "curious about a few things")),
               "creative": ((0.3, "no creative itch"), (0.55, ""), (1.1, "an itch to make something"))}


def _band(words, value):
    for top, text in words:
        if value < top:
            return text
    return ""


def mood_line() -> str:
    """One factual second-person line for the prompt; empty when near baseline on everything."""
    try:
        s = snapshot()
        parts = []
        if w := _band(_MOOD_WORDS, s["mood"]["valence"]):
            parts.append(f"you're {w}")
        if (w := _band(_ACTIVATION_WORDS, s["mood"]["activation"])) and w != "settled":
            parts.append(w)
        if (w := _band(_ENERGY_WORDS, s["mood"]["energy"])) and w != "moderate energy":
            parts.append(w)
        for axis, words in _NEED_WORDS.items():
            if w := _band(words, s["needs"][axis]):
                parts.append(w)
        return "" if len(parts) < 2 else "Inner state right now: " + ", ".join(parts) + "."
    except Exception:   # noqa: BLE001 -- never break a reply over this
        return ""


def for_map() -> dict:
    """The mind map's mood: {valence, activation, energy, line}."""
    s = snapshot()
    m = s["mood"]
    words = [_band(_MOOD_WORDS, m["valence"]), _band(_ACTIVATION_WORDS, m["activation"]), _band(_ENERGY_WORDS, m["energy"])]
    return {**{k: round(v, 3) for k, v in m.items()}, "line": " · ".join(w for w in words if w)}
