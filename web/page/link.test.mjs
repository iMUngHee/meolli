import assert from "node:assert/strict";
import { beforeEach, mock, test } from "node:test";
import { createLink, isInput } from "./link.js";

let sockets;
let states;
class Socket {
  constructor() {
    this.readyState = 0;
    this.sent = [];
    sockets.push(this);
  }
  send(text) {
    this.sent.push(JSON.parse(text));
  }
  close() {
    this.readyState = 3;
    this.onclose();
  }
  opens() {
    this.readyState = 1;
    this.onopen();
  }
  mutters(data) {
    this.onmessage({ data });
  }
  says(frame) {
    this.onmessage({ data: JSON.stringify(frame) });
  }
}

beforeEach(() => {
  sockets = [];
  states = [];
  mock.timers.reset();
  mock.timers.enable({ apis: ["setTimeout", "Date"] });
});

function setup(options = {}) {
  let app = true;
  const link = createLink({
    address: "ws://x/view",
    ticket: "ticket",
    needsApp: () => app,
    Socket,
    on: {
      state: (state) => states.push(state),
      open: ({ frame }) => {
        app = false;
        link.keep(frame.view.pass);
      },
      frame: () => {},
    },
    ...options,
  });
  link.connect();
  return link;
}
const open = (socket) => {
  socket.opens();
  socket.says({ open: { app: "/app/1", frame: { view: { pass: "pass" } } } });
};

test("the ticket opens the view once, and the pass brings the page back", () => {
  const link = setup();
  open(sockets[0]);
  assert.deepEqual(sockets[0].sent, [{ enter: { ticket: "ticket", needsApp: true } }]);
  assert.ok(link.send({ draft: { text: "x" } }));
  sockets[0].close();
  assert.equal(link.send({ draft: { text: "x" } }), false);
  mock.timers.tick(300);
  sockets[1].opens();
  assert.deepEqual(sockets[1].sent, [{ enter: { ticket: "pass", needsApp: false } }]);
  sockets[1].says({ open: { frame: { view: { pass: "pass" } } } });
  assert.deepEqual(states, ["connecting", "open", "lost", "open"]);
});

test("what is not one frame is dropped", () => {
  const heard = [];
  setup({
    on: { state: () => {}, open: () => {}, frame: (frame) => heard.push(frame) },
  });
  open(sockets[0]);
  for (const text of ["{", "null", "[1]", '{"view":{},"lines":{}}', '{"refused":{}}']) {
    sockets[0].mutters(text);
  }
  assert.deepEqual(heard, [{ refused: {} }]);
});

test("a connection lost before the pass came cannot be made again", () => {
  setup();
  sockets[0].opens();
  sockets[0].close();
  mock.timers.tick(60_000);
  assert.equal(sockets.length, 1);
  assert.deepEqual(states, ["connecting", "unknownLink"]);
});

test("while meolli is not linked the page tries for 10 seconds, then on demand", () => {
  const link = setup();
  for (let at = 0; at < 20_000; at += 100) {
    const last = sockets.at(-1);
    if (last.readyState === 0) {
      last.opens();
      last.says({ bye: { reason: "offline" } });
      last.close();
    }
    mock.timers.tick(100);
  }
  assert.deepEqual(states, ["connecting", "offline"]);
  const before = sockets.length;
  link.again();
  assert.equal(sockets.length, before + 1);
  open(sockets.at(-1));
  assert.deepEqual(states.slice(2), ["connecting", "open"]);
});

test("a view that ended stays ended", () => {
  const link = setup();
  open(sockets[0]);
  sockets[0].says({ bye: { reason: "replaced" } });
  sockets[0].close();
  link.again();
  link.hurry();
  mock.timers.tick(60_000);
  assert.equal(sockets.length, 1);
  assert.equal(states.at(-1), "replaced");
});

test("asking for the app again leaves the old connection without a word", () => {
  const link = setup();
  open(sockets[0]);
  link.again();
  assert.equal(sockets[0].readyState, 3);
  open(sockets[1]);
  assert.equal(states.at(-1), "open");
  assert.equal(sockets.length, 2);
});

test("looking at the page again skips the wait", () => {
  const link = setup();
  open(sockets[0]);
  sockets[0].close();
  link.hurry();
  assert.equal(sockets.length, 2);
  link.hurry();
  assert.equal(sockets.length, 2);
});

test("an input of the app has a name, whole numbers or strings, and a state", () => {
  const good = { name: "place", values: { row: 8, side: "left" }, state: 3 };
  assert.ok(isInput(good));
  assert.ok(isInput({ name: "pass", values: {}, state: 0 }));
  const bad = [
    null,
    "place",
    { ...good, name: 1 },
    { ...good, values: undefined },
    { ...good, values: [1] },
    { ...good, values: { row: 1.5 } },
    { ...good, values: { row: null } },
    { ...good, state: undefined },
    { ...good, state: -1 },
    { ...good, state: 2 ** 60 },
  ];
  for (const input of bad) assert.ok(!isInput(input), JSON.stringify(input));
});
