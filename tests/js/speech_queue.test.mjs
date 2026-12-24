// node --test "tests/js/*.test.mjs"
import test from "node:test";
import assert from "node:assert/strict";
import { createSpeechQueue } from "../../static/speech_queue.js";

console.warn = () => {};
function rig(fetchClip) {
  const said = [], asked = [], problems = [];
  const q = createSpeechQueue({
    fetchClip: async (t) => { asked.push(t); return fetchClip(t, asked.filter((x) => x === t).length); },
    play: async (a) => { if (a === "bad") throw new Error("can't decode"); said.push(a); await new Promise((r) => setTimeout(r, 1)); },
    onProblem: (m) => problems.push(m),
  });
  return { q, said, asked, problems, idle: async () => { while (q.waiting) await new Promise((r) => setTimeout(r, 2)); } };
}

test("a clip that fails once is asked for again and nothing is lost", async () => {
  const r = rig((t, n) => { if (t === "two" && n === 1) throw new Error("busy"); return t; });
  r.q.add(["one", "two", "three", "four"], 1);
  await r.idle();
  assert.deepEqual(r.said, ["one", "two", "three", "four"]);
  assert.deepEqual(r.problems, []);
});

test("a clip that keeps failing is left out, the rest is spoken, in order", async () => {
  const r = rig((t) => { if (t === "two") throw new Error("no voice for that"); return t === "four" ? "bad" : t; });
  r.q.add(["one", "two", "three", "four", "five"], 1);
  r.q.add(["six"], 2);
  await r.idle();
  assert.deepEqual(r.said, ["one", "three", "five", "six"]);
  assert.equal(r.asked.filter((x) => x === "two").length, 2, "asked twice, no more");
  assert.deepEqual(r.problems, ["no voice for that"], "said once");
});

test("a voice that isn't there is given up on, and tried again next time", async () => {
  let up = false;
  const r = rig((t) => { if (!up) throw new Error("not running"); return t; });
  r.q.add(["1", "2", "3", "4", "5", "6", "7", "8", "9"], 1);
  await r.idle();
  assert.deepEqual(r.said, []);
  assert.ok(new Set(r.asked).size <= 5, `stopped asking: ${r.asked}`);
  assert.equal(r.problems.length, 1);
  up = true;
  r.q.add(["back"], 2);
  await r.idle();
  assert.deepEqual(r.said, ["back"]);
});

test("skip drops one message, also what is still written of it", async () => {
  const r = rig((t) => t);
  r.q.add(["a1", "a2", "a3", "a4"], 1);
  r.q.add(["b1"], 2);
  await new Promise((res) => setTimeout(res, 1));
  const got = r.q.skip();
  assert.equal(got.msg, 1);
  r.q.add(["a5"], 1);
  await r.idle();
  assert.equal(r.said.at(-1), "b1");
  assert.ok(!r.said.includes("a4") && !r.said.includes("a5"));
});
