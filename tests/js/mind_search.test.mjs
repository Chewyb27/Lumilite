import assert from 'node:assert/strict';
import { searchNodes } from '../../static/mind_search.js';
const now = 1_800_000_000, g = { name: 'Cooking' };
const N = [
  { id: 'a', store: 'kb', label: 'Bread oven', detail: 'heat', t: now - 100, importance: 0.2, group: g },
  { id: 'b', store: 'memory', label: 'Chewy bakes', detail: 'bread on Sundays', t: now - 40 * 86400, importance: 0.9 },
  { id: 'c', store: 'kb', label: 'Robots', detail: 'servo', t: null, importance: 0.5 },
];
const ids = (f, s) => searchNodes(N, { kinds: new Set(), ...f }, s, now).map((r) => r.n.id).join('');
assert.equal(ids({ q: '' }), 'abc');
assert.equal(ids({ q: 'BREAD' }), 'ab', 'a name beats the text');
assert.equal(ids({ q: 'bread', sort: 'important' }), 'ba');
assert.equal(ids({ q: 'bread', kinds: new Set(['memory']) }), 'b');
assert.equal(ids({ q: '', days: 7 }), 'a', 'undated ones are not recent');
assert.equal(ids({ q: '', group: 'Cooking' }), 'a');
assert.equal(ids({ q: 'loaf' }), '');
assert.equal(ids({ q: 'loaf' }, { words: ['c'], meaning: ['b', 'a'] }), 'cba', 'full-text words, then meaning');
console.log('mind search ok');
