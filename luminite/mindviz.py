"""Data for the mind map: the same shapes Lumi's server/process/mind_viz.py serves, so the vendored renderer draws
her mind exactly as it draws Lumi's.

  GET /api/mind/nodes   every memory as a star: {rev, nodes, links, groups, processes, process_links, services, traits}
  GET /api/mind/graph   her mood and what she's doing now (cheap; polled every 5 s)

Where a star sits is the meaning map (ported from Lumi's _meaning_map): every memory's text becomes a TF-IDF
vector, each links to the few it is most like, a small 3D force layout turns the links into positions, and the
distance from the core is how important it is to her. Tightly linked groups become named constellations. Uses
numpy when it is installed; otherwise a pure-Python version of the same layout with a smaller step budget.
"""

from __future__ import annotations

import hashlib
import math
import random
import re
import time

from . import events, inner_state, mind_store, persona, settings

IMPORTANT_R, EDGE_R = 0.12, 2.9
LINKS_PER_MEMORY = 4
LINK_MIN_SIM = 0.2
GROUP_MIN_SIM = 0.32
SELF_BOND = 0.4
CORE_SPHERE_MAX = 26
RECALL_WEIGHT = 0.3
_KIND_IMPORTANCE = {"memory": (0.9, 0.0), "self": (0.8, 0.05), "thought": (0.3, 0.25), "journal": (0.25, 0.25),
                    "kb": (0.3, 0.2)}
_KIND_NAMES = {"kb": "Things she knows", "memory": "Standing memories", "journal": "Journal days",
               "thought": "Thoughts"}
_STOP = mind_store._STOP | {"user", "she", "her", "they", "them", "its", "also", "just", "like", "one", "file", "code"}
_SELF_TITLE = re.compile(r"^(i\b|i'm\b|i've\b|my\b|me\b|how i\b|how my\b|what i\b|where i\b|who i\b|why i\b)", re.I)

# Her processes -- Lumi-Nite's modules -- and who calls whom (the crystals inside the core sphere).
PROCESSES = [
    ("server", "luminite/server.py", "the local API: the window, chat, settings"),
    ("agent", "luminite/agent.py", "a turn: recall, think, use tools, reply"),
    ("llm", "luminite/llm.py", "her model client (NIM, OpenAI-compatible, Ollama, llama.cpp)"),
    ("persona", "luminite/persona.py", "who she is: prompt, private thoughts, personality sheet"),
    ("inner_state", "luminite/inner_state.py", "her mood and needs"),
    ("mind_store", "luminite/mind_store.py", "memories, knowledge, journal, thoughts"),
    ("tools", "luminite/tools.py", "her coding tools, locked to the workspace"),
    ("approvals", "luminite/approvals.py", "the user's say over every tool call"),
    ("gitdrv", "luminite/gitdrv.py", "git, within the freedom level"),
    ("hermes", "luminite/hermes.py", "the bridge to Hermes, when it is her engine"),
    ("tts", "luminite/tts.py", "her voice"),
    ("discord_bot", "luminite/discord_bot.py", "Discord, and the other Lumis"),
    ("guard", "luminite/guard.py", "keeps secrets out of anything she sends out"),
    ("events", "luminite/events.py", "this map's live event feed"),
]
PROCESS_LINKS = [("server", "agent"), ("agent", "llm"), ("agent", "persona"), ("agent", "mind_store"),
                 ("agent", "tools"), ("agent", "inner_state"), ("agent", "hermes"), ("tools", "approvals"),
                 ("tools", "gitdrv"), ("tools", "mind_store"), ("persona", "inner_state"), ("persona", "mind_store"),
                 ("hermes", "approvals"), ("hermes", "persona"), ("server", "tts"), ("server", "discord_bot"),
                 ("discord_bot", "guard"), ("discord_bot", "persona"), ("discord_bot", "llm"),
                 ("mind_store", "events"), ("server", "events")]

_map_cache: dict = {}


def _words(text: str) -> list:
    return [w for w in re.findall(r"[a-z][a-z'&-]{2,}", str(text or "").lower()) if w not in _STOP]


def _recency(ts, now):
    if not ts:
        return 0.4
    return round(0.5 ** (max(0.0, now - float(ts)) / 86400 / 30.0), 3)


def _collect() -> list:
    now = time.time()
    out = []
    for m in mind_store.memories(reveal=False):
        label = "(a secret)" if m.get("secret") else m["text"]
        out.append({"id": f"mem:{m['id']}", "store": "memory", "label": label[:80], "detail": label[:320],
                    "t": m.get("t"), "strength": 1.0, "pinned": m.get("pinned"), "_text": label,
                    "about_self": bool(_SELF_TITLE.search(label))})
    for k in mind_store.knowledge(reveal=False):
        body = "(secret)" if k.get("secret") else k["content"]
        out.append({"id": f"kb:{k['id']}", "store": "kb", "label": k["title"][:80], "detail": body[:320],
                    "t": k.get("t"), "strength": _recency(k.get("t"), now), "_text": f"{k['title']} {body[:800]}",
                    "about_self": bool(_SELF_TITLE.search(k["title"]))})
    for d in mind_store.journal()[-60:]:
        try:
            t = time.mktime(time.strptime(d["date"], "%Y-%m-%d"))
        except ValueError:
            t = None
        out.append({"id": f"journal:{d['date']}", "store": "journal", "label": d["date"], "detail": d["text"][:320],
                    "t": t, "strength": _recency(t, now), "_text": d["text"]})
    for th in mind_store.thoughts()[-80:]:
        out.append({"id": f"thought:{th['id']}", "store": "thought", "label": th["text"][:80], "detail": th["text"],
                    "t": th.get("t"), "strength": _recency(th.get("t"), now), "_text": th["text"]})
    return out


def _importance(n: dict, recalls: dict) -> float:
    kind = "self" if n.get("about_self") and n["store"] != "memory" else n["store"]
    base, fresh = _KIND_IMPORTANCE.get(kind, (0.2, 0.2))
    score = base + fresh * float(n.get("strength") or 0.4)
    if n["store"] == "memory" and n.get("pinned"):
        score = 1.0
    times = recalls.get(n["id"], (0, 0))[0]
    score += RECALL_WEIGHT * min(1.0, math.log1p(times) / math.log1p(20))
    return round(min(1.0, score), 3)


# ---------------------------------------------------------------- the meaning map
def _tfidf(texts: list):
    docs = [_words(t) for t in texts]
    n = len(docs)
    df: dict = {}
    for d in docs:
        for w in set(d):
            df[w] = df.get(w, 0) + 1
    vocab = sorted(w for w, c in df.items() if 2 <= c <= max(2, int(0.6 * n)))
    idx = {w: i for i, w in enumerate(vocab)}
    idf = [math.log((1 + n) / (1 + df[w])) for w in vocab]
    vecs = []
    for d in docs:
        counts: dict = {}
        for w in d:
            if w in idx:
                counts[idx[w]] = counts.get(idx[w], 0) + 1
        v = {i: math.log1p(c) * idf[i] for i, c in counts.items()}
        norm = math.sqrt(sum(x * x for x in v.values())) + 1e-9
        vecs.append({i: x / norm for i, x in v.items()})
    return vecs


def _similarity(texts: list, bonded: list) -> list:
    vecs = _tfidf(texts)
    n = len(vecs)
    S = [[0.0] * n for _ in range(n)]
    for i in range(n):
        vi = vecs[i]
        for j in range(i + 1, n):
            vj = vecs[j]
            small, big = (vi, vj) if len(vi) < len(vj) else (vj, vi)
            s = sum(x * big.get(k, 0.0) for k, x in small.items())
            S[i][j] = S[j][i] = s
    for a in bonded:
        for b in bonded:
            if a != b:
                S[a][b] = max(S[a][b], SELF_BOND)
    return S


def _links(S: list) -> list:
    n, links, seen = len(S), [], set()
    for i in range(n):
        for j in sorted(range(n), key=lambda j: -S[i][j])[:LINKS_PER_MEMORY]:
            if j == i or S[i][j] < LINK_MIN_SIM:
                continue
            key = (min(i, j), max(i, j))
            if key not in seen:
                seen.add(key)
                links.append([key[0], key[1], round(S[i][j], 3)])
    return links


def _layout(ids: list, importance: list, links: list) -> list:
    n = len(ids)
    seed = int(hashlib.sha1("|".join(ids).encode()).hexdigest()[:8], 16)
    imp = [min(1.0, max(0.0, x)) for x in importance]
    target = [IMPORTANT_R + (EDGE_R - IMPORTANT_R) * (1 - x) for x in imp]
    try:
        import numpy as np
    except ImportError:
        np = None
    if np is not None:
        rng = np.random.default_rng(seed)
        T = np.array(target)
        I = np.array(imp)
        P = rng.normal(size=(n, 3))
        P *= (T / (np.linalg.norm(P, axis=1) + 1e-9))[:, None]
        if links:
            L = np.array(links, dtype=np.float64)
            a, b, w = L[:, 0].astype(int), L[:, 1].astype(int), L[:, 2]
        for step in range(420):
            cool = 1 - step / 420
            diff = P[:, None, :] - P[None, :, :]
            d = np.sqrt((diff ** 2).sum(-1)) + 0.05
            F = (diff / d[..., None] ** 3).sum(1) * 0.012
            if links:
                vec = P[b] - P[a]
                dist = np.linalg.norm(vec, axis=1, keepdims=True) + 1e-6
                pull = vec * (1 - (0.22 + 0.3 * (1 - w[:, None])) / dist) * (0.35 * w[:, None] + 0.05)
                np.add.at(F, a, pull)
                np.add.at(F, b, -pull)
            r = np.linalg.norm(P, axis=1, keepdims=True) + 1e-6
            F += (P / r) * (T[:, None] - r) * (0.9 + 2.0 * I[:, None] ** 2)
            step_len = np.linalg.norm(F, axis=1, keepdims=True)
            P += F / np.maximum(1, step_len / (0.08 * cool + 0.01))
        return [[round(float(v), 3) for v in row] for row in P]
    # pure Python: the same forces, fewer steps (the map only recomputes when the set of memories changes)
    rnd = random.Random(seed)
    P = []
    for i in range(n):
        v = [rnd.gauss(0, 1) for _ in range(3)]
        l = math.sqrt(sum(x * x for x in v)) + 1e-9
        P.append([x / l * target[i] for x in v])
    steps = 120 if n < 150 else 60
    for step in range(steps):
        cool = 1 - step / steps
        F = [[0.0, 0.0, 0.0] for _ in range(n)]
        for i in range(n):
            pi, fi = P[i], F[i]
            for j in range(i + 1, n):
                pj = P[j]
                dx, dy, dz = pi[0] - pj[0], pi[1] - pj[1], pi[2] - pj[2]
                d = math.sqrt(dx * dx + dy * dy + dz * dz) + 0.05
                k = 0.012 / (d * d * d)
                fi[0] += dx * k; fi[1] += dy * k; fi[2] += dz * k   # noqa: E702
                F[j][0] -= dx * k; F[j][1] -= dy * k; F[j][2] -= dz * k   # noqa: E702
        for a, b, w in links:
            vec = [P[b][k] - P[a][k] for k in range(3)]
            dist = math.sqrt(sum(x * x for x in vec)) + 1e-6
            f = (1 - (0.22 + 0.3 * (1 - w)) / dist) * (0.35 * w + 0.05)
            for k in range(3):
                F[a][k] += vec[k] * f
                F[b][k] -= vec[k] * f
        for i in range(n):
            r = math.sqrt(sum(x * x for x in P[i])) + 1e-6
            g = (target[i] - r) * (0.9 + 2.0 * imp[i] ** 2)
            for k in range(3):
                F[i][k] += P[i][k] / r * g
            sl = math.sqrt(sum(x * x for x in F[i]))
            scale = 1 / max(1, sl / (0.08 * cool + 0.01))
            for k in range(3):
                P[i][k] += F[i][k] * scale
    return [[round(v, 3) for v in row] for row in P]


def _groups(S: list, links: list, bonded: set) -> tuple[list, list]:
    n = len(S)
    parent = list(range(n))

    def find(x):
        while parent[x] != x:
            parent[x] = parent[parent[x]]
            x = parent[x]
        return x

    for i, j, sim in links:
        if sim >= GROUP_MIN_SIM:
            parent[find(i)] = find(j)
    comps: dict = {}
    for i in range(n):
        comps.setdefault(find(i), []).append(i)
    groups, member = [], [-1] * n
    for members in sorted(comps.values(), key=len, reverse=True):
        if len(members) < 3:
            continue
        centre = max(members, key=lambda m: sum(S[m][k] for k in members))
        for m in members:
            member[m] = len(groups)
        g = {"centre": centre, "count": len(members)}
        if sum(1 for m in members if m in bonded) * 2 > len(members):
            g["name"] = "Herself"
        groups.append(g)
    return groups, member


def _name_group(raw: list, members: list, texts: list) -> str:
    """Lumi names constellations with a model call; Lumi-Nite names them for free: the words they share most."""
    counts: dict = {}
    for i in members:
        for w in set(_words(texts[i])):
            counts[w] = counts.get(w, 0) + 1
    common = [w for w, c in sorted(counts.items(), key=lambda x: (-x[1], x[0])) if c >= 2][:2]
    if common:
        return " & ".join(w.capitalize() for w in common)
    kinds: dict = {}
    for i in members:
        kinds[raw[i]["store"]] = kinds.get(raw[i]["store"], 0) + 1
    return _KIND_NAMES.get(max(kinds, key=kinds.get), "Related memories")


def _traits(limit: int) -> list:
    """Short traits from her personality sheet, a fair share from each heading (Lumi's _personality_traits)."""
    text = persona.load_sheet() or (settings.load().get("personality_seed") or "")
    sections, current = [], None
    for raw in text.splitlines():
        line = raw.strip()
        if not line:
            continue
        if line[:1] in "-*•":
            item = line.lstrip("-*• ").strip().rstrip(".")
            if current is None:
                current = ("Personality", [])
                sections.append(current)
            if len(item) > 3:
                current[1].append(item)
        elif line.endswith(":") and len(line) < 42:
            current = (line[:-1].strip(), [])
            sections.append(current)
        elif ":" in line and len(line.split(":", 1)[0]) < 40:
            head, body = line.split(":", 1)
            current = (head.strip(), [x.strip() for x in body.split(";") if len(x.strip()) > 3])
            sections.append(current)
        else:
            current = current or ("Personality", [])
            if current not in sections:
                sections.append(current)
            # a plain-prose seed: one trait per sentence
            current[1].extend(x.strip().rstrip(".")[:120] for x in re.split(r"(?<=[.!?])\s+", line) if len(x.strip()) > 3)
    out, k = [], 0
    while len(out) < limit and any(k < len(items) for _, items in sections):
        for head, items in sections:
            if k < len(items) and len(out) < limit:
                t = items[k]
                out.append({"id": f"trait:{hashlib.sha1((head + t).encode()).hexdigest()[:10]}", "section": head,
                            "label": t if len(t) <= 70 else t[:69] + "…", "detail": t})
        k += 1
    return out


def _services() -> list:
    s = settings.load()
    p = s["provider"]
    where = "cloud" if p["kind"] in ("nim", "openai") else "PC"
    names = {"nim": "NVIDIA NIM", "openai": "OpenAI-compatible", "ollama": "Ollama", "llamacpp": "llama.cpp"}
    out = [(names[p["kind"]], "Thinking models", where, "llm", f"her model: {p.get('model') or '(not set)'}")]
    v = s["voice"]["engine"]
    if v == "chatterbox":
        out.append(("Chatterbox", "Voice", "PC", "tts", "her local voice (Chatterbox, MIT)"))
    elif v == "fish":
        out.append(("Fish Audio", "Voice", "cloud", "tts", "her voice, from Fish Audio"))
    if s["engine"] == "hermes":
        out.append(("Hermes", "Agent", "PC", "hermes", "Hermes Agent, doing the work"))
    out.append(("Discord", "Media & social", "cloud", "discord_bot", "Discord, and the other Lumis"))
    return [{"id": f"svc:{hashlib.sha1(n.encode()).hexdigest()[:8]}", "name": n, "group": g, "where": w,
             "caller": f"proc:{c}", "role": r} for n, g, w, c, r in out]


def nodes() -> dict:
    raw = _collect()
    recalls = events.recall_counts()
    for n in raw:
        n["importance"] = _importance(n, recalls)
        n["recalls"] = recalls.get(n["id"], (0, 0))[0]
    rev = hashlib.sha1("|".join(n["id"] + n["label"] + str(round(n["importance"] * 10)) for n in raw)
                       .encode()).hexdigest()[:12]
    texts = [n["_text"] for n in raw]
    if _map_cache.get("rev") != rev:
        bonded = [i for i, n in enumerate(raw) if n.get("about_self")]
        if raw:
            S = _similarity(texts, bonded)
            links = _links(S)
            pos = _layout([n["id"] for n in raw], [n["importance"] for n in raw], links)
            groups, member = _groups(S, links, set(bonded))
            for g in groups:
                if "name" not in g:
                    g["name"] = _name_group(raw, [i for i, m in enumerate(member) if m == groups.index(g)], texts)
        else:
            links, pos, groups, member = [], [], [], []
        _map_cache.clear()
        _map_cache.update(rev=rev, pos=pos, links=links, groups=groups, member=member)
    for i, n in enumerate(raw):
        n.pop("_text", None)
        n.pop("about_self", None)
        n.pop("pinned", None)
        n["pos"] = _map_cache["pos"][i]
        n["grp"] = _map_cache["member"][i]
    n_mem = sum(1 for n in raw if n["store"] == "memory")
    traits = _traits(max(6, CORE_SPHERE_MAX - n_mem))
    services = _services()
    out = {"rev": "", "nodes": raw, "links": _map_cache["links"], "groups": _map_cache["groups"],
           "processes": [{"id": f"proc:{k}", "key": k, "file": f, "role": r} for k, f, r in PROCESSES],
           "process_links": [[f"proc:{a}", f"proc:{b}"] for a, b in PROCESS_LINKS],
           "services": services, "traits": traits}
    out["rev"] = hashlib.sha1((rev + "|" + "|".join(t["id"] for t in traits) + "|"
                               + "|".join(s["name"] for s in services)).encode()).hexdigest()[:12]
    if not raw:
        # the renderer only builds once there is a star: her core sphere of traits is enough of a mind to show
        out["nodes"] = [{"id": "self:name", "store": "kb", "label": settings.load()["name"],
                         "detail": "Nothing remembered yet -- this fills in as you work together.",
                         "importance": 0.6, "pos": [0.0, 1.6, 0.0], "grp": -1, "recalls": 0}]
    return out


def graph() -> dict:
    return {"mood": inner_state.for_map(), "activity": {}}
