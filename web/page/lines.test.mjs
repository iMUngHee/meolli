import assert from "node:assert/strict";
import { test } from "node:test";
import { createLines } from "./lines.js";

const [a, b, c] = [[1, "a"], [2, "b"], [3, "c"]];

function setup() {
  const got = [];
  const lines = createLines((message) => got.push(message));
  return { got, lines };
}

test("lines wait for the app and come in order", () => {
  const { got, lines } = setup();
  assert.ok(lines.take({ stream: "s", from: 0, lines: [a], ended: false }));
  assert.ok(lines.take({ stream: "s", from: 1, lines: [b], ended: false }));
  assert.deepEqual(got, []);
  lines.ready();
  assert.deepEqual(got.map(({ from, lines: l }) => [from, l]), [[0, [a]], [1, [b]]]);
});

test("lines that come again after a reconnection are left out", () => {
  const { got, lines } = setup();
  lines.ready();
  lines.take({ stream: "s", from: 0, lines: [a, b], ended: false });
  lines.take({ stream: "s", from: 0, lines: [a, b], ended: false });
  lines.take({ stream: "s", from: 0, lines: [a, b, c], ended: false });
  assert.deepEqual(got.map(({ from, lines: l }) => [from, l]), [[0, [a, b]], [2, [c]]]);
});

test("the end is passed on once, also without a line", () => {
  const { got, lines } = setup();
  lines.ready();
  lines.take({ stream: "s", from: 0, lines: [a], ended: false });
  lines.take({ stream: "s", from: 1, lines: [], ended: true });
  lines.take({ stream: "s", from: 0, lines: [], ended: false });
  lines.take({ stream: "s", from: 0, lines: [a], ended: true });
  assert.deepEqual(got.slice(1), [{ from: 1, lines: [], ended: true }]);
});

test("a gap is reported and passes nothing on", () => {
  const { got, lines } = setup();
  lines.ready();
  lines.take({ stream: "s", from: 0, lines: [a], ended: false });
  assert.equal(lines.take({ stream: "s", from: 2, lines: [c], ended: false }), false);
  assert.equal(lines.take({ stream: "t", from: 2, lines: [c], ended: false }), false);
  assert.equal(got.length, 1);
});

test("another stream starts anew, and replaces lines that still wait", () => {
  const { got, lines } = setup();
  lines.take({ stream: "s", from: 0, lines: [a, b], ended: true });
  lines.take({ stream: "t", from: 0, lines: [], ended: false });
  lines.ready();
  lines.take({ stream: "t", from: 0, lines: [c], ended: false });
  assert.deepEqual(got, [
    { from: 0, lines: [], ended: false },
    { from: 0, lines: [c], ended: false },
  ]);
});

test("an app that starts anew gets every line again", () => {
  const { got, lines } = setup();
  lines.ready();
  lines.take({ stream: "s", from: 0, lines: [a], ended: true });
  lines.forget();
  lines.take({ stream: "s", from: 0, lines: [a], ended: true });
  lines.ready();
  assert.deepEqual(got[1], got[0]);
});
