import assert from 'node:assert/strict';
globalThis.location = { hash: '', pathname: '/' };
globalThis.sessionStorage = { getItem: () => null, setItem() {} };
const { createContextMeter, speedText } = await import('../../static/context_meter.js');

assert.equal(speedText({ write: 41.27, read: { tps: 1487, tokens: 10759 }, final: true, exact: true, local: true }).text, 'Read 1,487 · Write 41.3 tok/s');
assert.equal(speedText({ write: 30, read: null, final: true, exact: false, local: false }).text, '30.0 tok/s', 'a cloud model: writing only');
assert.equal(speedText({ write: 41, read: null, final: true, exact: true, local: true }).text, 'Read – · Write 41.0 tok/s');

const mk = () => ({ hidden: true, textContent: '', title: '', style: {}, addEventListener() {}, classList: { on: false, toggle(_, v) { this.on = v; } } });
const parts = { '.ctx-speed': mk(), '.ctx-bar i': mk(), '.ctx-label': mk(), '.ctx-compact': mk() };
const el = parts['.ctx-speed'];
const meter = createContextMeter({ querySelector: (q) => parts[q], dataset: {} }, { isBusy: () => false });
meter.speed({ tps: null });
assert.equal(el.hidden, true, 'nothing measured, nothing shown');
meter.speed({ tps: 40, final: true, exact: true, read_tps: 1300, read_tokens: 4000 });
assert.equal(el.textContent, 'Read 1,300 · Write 40.0 tok/s');
assert.match(el.title, /4,000 new tokens/);
meter.speed({ tps: 38.2 });
assert.equal(el.textContent, 'Read 1,300 · Write 38.2 tok/s', 'the reading speed stays while it writes');
assert.equal(el.classList.on, true);
meter.speed({ tps: 39, final: true, exact: true, read_tps: null, read_tokens: 12 });
assert.equal(el.textContent, 'Read 1,300 · Write 39.0 tok/s', 'a few new tokens say nothing about reading');
meter.speed({ tps: 25, final: true, exact: false, read_tps: null });
assert.equal(el.textContent, '25.0 tok/s', "a cloud model answered: the local model's reading speed goes");
console.log('context meter ok');
