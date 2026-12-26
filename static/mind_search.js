// Searching the mind map (Lumi's mind_search.js, with her wording made neutral and removing added): a panel over the map (mind_view.js makes it) with a search box, filters by kind, age and
// constellation, and the memories found. What's found stays lit on the map and the rest steps back; picking a row
// flies to its star, and a row the host says is removable has a button that removes it.
//
// Words are matched here at once against what the stars carry (their name and the start of their text); the server then
// adds what it finds in the whole text and by meaning (GET /api/mind/search, mind_viz.search).

const DAY = 86400;
export const AGES = [['', 'Any time'], ['1', 'Last day'], ['7', 'Last week'], ['31', 'Last month'], ['365', 'Last year']];
const KIND_NAMES = { memory: 'Standing memories', kb: 'Knowledge', journal: 'Journal', thought: 'Thoughts', idea: 'Ideas', conversation: 'Conversations',
  moment: 'Moments', person: 'People', song: 'Songs', video: 'Watched', sitting: 'Watch sessions', game: 'Game nights', topic: 'Topics', trait: 'Personality' };
export const kindName = (store) => KIND_NAMES[store] || store;
const SHOW = 80;      // rows drawn at first; "Show more" adds as many again

const lower = (s) => String(s || '').toLowerCase();

// The memories a search keeps, best first. f: { q, kinds: Set (empty = all), days, group, sort: 'best'|'new'|'important' };
// server: /api/mind/search's answer for this q, or null while it's on its way.
export function searchNodes(nodes, f, server = null, now = Date.now() / 1000) {
  const q = lower(f.q).trim(), terms = q.split(/\s+/).filter(Boolean);
  const words = new Map((server?.words || []).map((id, i) => [id, i])), meaning = new Map((server?.meaning || []).map((id, i) => [id, i]));
  const rows = [];
  for (const n of nodes) {
    if (f.kinds?.size && !f.kinds.has(n.store)) continue;
    if (f.days && !(n.t && now - n.t <= f.days * DAY)) continue;
    if (f.group && !(n.group?.name === f.group || (n.alsoGroups || []).some((g) => g.name === f.group))) continue;
    let score = 0, how = '';
    if (terms.length) {
      const label = lower(n.label), text = `${label} ${lower(n.sub)} ${lower(n.detail)}`;
      if (terms.every((t) => text.includes(t)) || words.has(n.id)) {
        how = 'words';
        score = 1000 + (label.includes(q) ? 400 : 0) + 50 * terms.filter((t) => label.includes(t)).length + (text.includes(q) ? 100 : 0);
      }
      if (meaning.has(n.id)) { score += 300 - 5 * meaning.get(n.id); how ||= 'meaning'; }
      if (!how) continue;
    }
    rows.push({ n, score, how });
  }
  const newest = (a, b) => (b.n.t || 0) - (a.n.t || 0), important = (a, b) => (b.n.importance || 0) - (a.n.importance || 0);
  const best = (a, b) => b.score - a.score || important(a, b);
  return rows.sort(f.sort === 'new' ? newest : f.sort === 'important' ? important : terms.length ? best : newest);
}

const CSS = `
.mind-search-btn { position: absolute; top: 12px; z-index: 8; height: 36px; padding: 0 14px; border-radius: 18px;
  border: 1px solid #243040; background: rgba(22,29,39,.92); color: #cfd9e6; font: 13px system-ui, sans-serif; cursor: pointer; }
.mind-search-btn:hover, .mind-search-btn[aria-expanded="true"] { background: #212b37; color: #fff; }
.mind-search { position: absolute; top: 60px; left: 18px; bottom: 96px; width: 350px; max-width: calc(100% - 36px); z-index: 7; display: flex; flex-direction: column; gap: 9px;
  padding: 12px; box-sizing: border-box; border: 1px solid #1f2b3a; border-radius: 14px; background: rgba(11,16,23,.94); color: #dbe5f0;
  color-scheme: dark; font: 14px/1.4 system-ui, sans-serif; }
.mind-search[hidden] { display: none; }
.mind-overlay.ms-open .lumi-brain .lb-legend, .mind-overlay.ms-open .lumi-brain .lb-hud { display: none; }
.ms-box { width: 100%; box-sizing: border-box; padding: 9px 12px; border-radius: 10px; border: 1px solid #2c3e52; background: #0e151e;
  color: #fff; font: 16px system-ui, sans-serif; }
.ms-kinds { scrollbar-width: thin; display: flex; flex-wrap: wrap; gap: 5px; max-height: 92px; overflow-y: auto; flex: none; }
.ms-kinds button { padding: 4px 10px; border-radius: 999px; border: 1px solid #263547; background: transparent; color: #aebccd;
  font: 12px system-ui, sans-serif; cursor: pointer; }
.ms-kinds button[aria-pressed="true"] { background: #23415c; border-color: #3f7fb0; color: #fff; }
.ms-pick { display: flex; gap: 6px; }
.ms-pick select { flex: 1 1 0; min-width: 0; padding: 5px 6px; border-radius: 8px; border: 1px solid #2c3e52; background: #0e151e; color: #dbe5f0;
  font: 12px system-ui, sans-serif; }
.ms-count { font-size: 12px; color: #93a4b8; min-height: 17px; }
.ms-list { flex: 1 1 auto; min-height: 0; overflow-y: auto; margin: 0 -6px; scrollbar-width: thin; }
.ms-item { display: flex; align-items: center; gap: 2px; }
.ms-item .ms-row { flex: 1 1 auto; min-width: 0; }
.ms-del { flex: none; width: 30px; height: 30px; border: 0; border-radius: 8px; background: transparent; color: #6f8096; font: 14px system-ui, sans-serif; cursor: pointer; }
.ms-del:hover { background: #3a1d24; color: #ff8d9b; }
.ms-row { display: block; width: 100%; padding: 7px 8px; border: 0; border-radius: 9px; background: transparent; color: inherit; text-align: left;
  font: inherit; cursor: pointer; }
.ms-row:hover, .ms-row[aria-current="true"] { background: #1a2636; }
.ms-row b { display: -webkit-box; -webkit-line-clamp: 2; -webkit-box-orient: vertical; overflow: hidden; font-weight: 500; color: #eef4fb; }
.ms-row span { font-size: 12px; color: #93a4b8; }
.mind-search :focus-visible, .mind-search-btn:focus-visible { outline: 2px solid #6ec8ff; outline-offset: 1px; }
.mind-search.ms-narrow { left: 8px; right: 8px; width: auto; max-width: none; top: auto; bottom: 8px; height: 56%; gap: 6px; padding: 9px; }
.mind-search.ms-narrow .ms-kinds { flex-wrap: nowrap; overflow: auto hidden; }
.mind-search.ms-narrow .ms-kinds button { flex: none; }
.ms-narrow-host .mind-search-btn { top: 52px; right: 14px !important; }      /* the first row is full */
}`;

export function createMindSearch(host, { map, load, removable = () => false, onRemove }) {
  if (!document.getElementById('mind-search-css')) {
    const style = document.createElement('style');
    style.id = 'mind-search-css';
    style.textContent = CSS;
    document.head.appendChild(style);
  }
  const btn = document.createElement('button');
  btn.type = 'button';
  btn.className = 'mind-search-btn';
  btn.textContent = 'Search';
  btn.title = 'Search and filter the memories (press /)';
  btn.setAttribute('aria-expanded', 'false');
  const panel = document.createElement('section');
  panel.className = 'mind-search';
  panel.hidden = true;
  panel.setAttribute('aria-label', 'Search the memories');
  panel.innerHTML = `<input class="ms-box" type="search" placeholder="Search memories and knowledge" aria-label="Search memories and knowledge" autocomplete="off">
    <div class="ms-kinds" role="group" aria-label="Kinds of memory"></div>
    <div class="ms-pick"><select class="ms-age" aria-label="How old">${AGES.map(([v, t]) => `<option value="${v}">${t}</option>`).join('')}</select>
      <select class="ms-group" aria-label="Constellation"></select>
      <select class="ms-sort" aria-label="Order"><option value="best">Best match</option><option value="new">Newest</option><option value="important">Most important</option></select></div>
    <div class="ms-count" role="status"></div><div class="ms-list"></div>`;
  host.append(btn, panel);
  const fit = new ResizeObserver(() => {
    const narrow = host.clientWidth < 700;
    panel.classList.toggle('ms-narrow', narrow);
    host.classList.toggle('ms-narrow-host', narrow);
  });
  fit.observe(host);
  const $ = (c) => panel.querySelector(c);
  const box = $('.ms-box'), kindsEl = $('.ms-kinds'), age = $('.ms-age'), groupEl = $('.ms-group'), sortEl = $('.ms-sort'), count = $('.ms-count'), list = $('.ms-list');
  const kinds = new Set();
  let nodes = [], server = null, asked = '', timer = 0, ask = 0, limit = SHOW, failed = false, current = null;

  const place = () => {      // left of the Thoughts button, whatever it says
    const other = host.querySelector('.mind-thoughts-btn');
    btn.style.right = `${other && !other.hidden ? 56 + other.offsetWidth + 8 : 56}px`;
  };

  function draw() {
    if (panel.hidden) return;
    const have = new Map();
    for (const n of nodes) have.set(n.store, (have.get(n.store) || 0) + 1);
    for (const k of kinds) if (!have.has(k)) kinds.delete(k);
    kindsEl.replaceChildren(...[...have].sort((a, b) => b[1] - a[1]).map(([k, c]) => {
      const b = document.createElement('button');
      b.type = 'button';
      b.dataset.kind = k;
      b.textContent = `${kindName(k)} ${c}`;
      b.setAttribute('aria-pressed', String(kinds.has(k)));
      return b;
    }));
    const names = [...new Set(nodes.flatMap((n) => [n.group, ...(n.alsoGroups || [])]).filter(Boolean).map((g) => g.name))].sort((a, b) => a.localeCompare(b));
    const was = groupEl.value;
    groupEl.replaceChildren(new Option('All constellations', ''), ...names.map((n) => new Option(n, n)));
    groupEl.value = names.includes(was) ? was : '';

    const f = { q: box.value, kinds, days: Number(age.value) || 0, group: groupEl.value, sort: sortEl.value };
    const rows = searchNodes(nodes, f, asked === box.value.trim() ? server : null);
    const filtering = !!(f.q.trim() || kinds.size || f.days || f.group);
    map.highlight(filtering ? new Set(rows.map((r) => r.n.id)) : null);
    const waiting = f.q.trim() && asked !== f.q.trim();
    count.textContent = (rows.length ? `${rows.length} of ${nodes.length}` : waiting ? 'Searching' : 'Nothing matches. Try other words or fewer filters.')
      + (rows.length && waiting ? ', still searching the full texts' : '')
      + (rows.length && !waiting && f.q.trim() && (failed || server?.meaning === null) ? '.' : '')
      + (!waiting && f.q.trim() && (failed || server?.meaning === null) ? (failed ? ' The server didn’t answer, so only names and openings were searched.' : ' Matched by words only: search by meaning isn’t available right now.') : '');
    const els = rows.slice(0, limit).map(({ n, how }) => {
      const b = document.createElement('button');
      b.type = 'button';
      b.className = 'ms-row';
      b.dataset.id = n.id;
      if (n.id === current) b.setAttribute('aria-current', 'true');
      const t = document.createElement('b'), s = document.createElement('span');
      t.textContent = n.label || n.id;
      s.textContent = [kindName(n.store), n.t ? new Date(n.t * 1000).toLocaleDateString(undefined, { day: 'numeric', month: 'short', year: 'numeric' }) : '',
        how === 'meaning' ? 'similar meaning' : ''].filter(Boolean).join(' · ');
      b.append(t, s);
      if (!onRemove || !removable(n)) return b;
      const item = document.createElement('div'), del = document.createElement('button');
      item.className = 'ms-item';
      del.type = 'button';
      del.className = 'ms-del';
      del.textContent = '✕';
      del.title = 'Delete';
      del.setAttribute('aria-label', `Delete ${t.textContent}`);
      del.addEventListener('click', () => onRemove(n));
      item.append(b, del);
      return item;
    });
    if (rows.length > limit) {
      const more = document.createElement('button');
      more.type = 'button';
      more.className = 'ms-row ms-more';
      more.textContent = `Show more (${rows.length - limit} left)`;
      els.push(more);
    }
    list.replaceChildren(...els);
  }

  function askServer() {
    clearTimeout(timer);
    const q = box.value.trim(), mine = ++ask;
    if (!q) { asked = ''; server = null; failed = false; return; }
    if (q === asked) return;
    timer = setTimeout(async () => {
      let got = null;
      try { got = await load(`search?q=${encodeURIComponent(q)}`); }      // the host's own fetch: it carries the token
      catch { /* said in the count line */ }
      if (mine !== ask) return;
      asked = q; server = got; failed = !got;
      draw();
    }, 250);
  }
  const changed = () => { limit = SHOW; list.scrollTop = 0; askServer(); draw(); };

  function setOpen(on) {
    if (on === !panel.hidden) return;
    panel.hidden = !on;
    host.classList.toggle('ms-open', on);
    btn.setAttribute('aria-expanded', String(on));
    place();
    if (on) { nodes = map.memories(); draw(); box.focus(); box.select(); } else { map.highlight(null); btn.focus({ preventScroll: true }); }
  }
  btn.addEventListener('click', () => setOpen(panel.hidden));
  box.addEventListener('input', changed);
  for (const el of [age, groupEl, sortEl]) el.addEventListener('change', changed);
  kindsEl.addEventListener('click', (e) => {
    const k = e.target.closest('button')?.dataset.kind;
    if (!k) return;
    if (!kinds.delete(k)) kinds.add(k);
    changed();
    kindsEl.querySelector(`[data-kind="${CSS_escape(k)}"]`)?.focus();
  });
  list.addEventListener('click', (e) => {
    const row = e.target.closest('.ms-row');
    if (!row) return;
    if (row.classList.contains('ms-more')) { limit += SHOW; draw(); return; }
    current = row.dataset.id;
    for (const r of list.querySelectorAll('.ms-row')) r.toggleAttribute('aria-current', false);
    row.setAttribute('aria-current', 'true');
    map.goTo(current);
  });
  // ahead of the map's own Escape, which closes the whole view
  const onKey = (e) => {
    if (!host.isConnected || !host.getClientRects().length) return;      // the map is off screen
    if (e.key === 'Escape' && !panel.hidden) { e.stopImmediatePropagation(); e.preventDefault(); setOpen(false); }
    else if (e.key === '/' && !/^(input|textarea|select)$/i.test(e.target?.tagName || '') && !e.target?.isContentEditable) { e.preventDefault(); setOpen(true); box.focus(); }
  };
  document.addEventListener('keydown', onKey, true);
  place();

  return {
    place,
    refresh() { if (!panel.hidden) { nodes = map.memories(); draw(); } },      // the memories changed
    reset() { asked = ''; server = null; current = null; askServer(); },        // someone else's mind
    destroy() { fit.disconnect(); document.removeEventListener('keydown', onKey, true); btn.remove(); panel.remove(); host.classList.remove('ms-open', 'ms-narrow-host'); },
  };
}
const CSS_escape = (s) => (globalThis.CSS?.escape ? globalThis.CSS.escape(s) : s);
