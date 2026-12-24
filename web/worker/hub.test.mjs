import assert from "node:assert/strict";
import { generateKeyPairSync, sign } from "node:crypto";
import { createRequire } from "node:module";
import { readFileSync } from "node:fs";
import { test } from "node:test";

// Resolve Miniflare from Wrangler even when npm nests its dependencies.
const require = createRequire(import.meta.resolve("wrangler"));
const { Miniflare, convertV4MiniflareOptions } = require("miniflare");
const site = "https://view.test:8765";
const keys = generateKeyPairSync("ed25519");
const config = JSON.parse(readFileSync(new URL("wrangler.jsonc", import.meta.url), "utf8"));
const script = readFileSync(new URL(config.main, import.meta.url), "utf8");
const [hub] = config.durable_objects.bindings;

function setup(t, publicKey = keys.publicKey.export({ format: "jwk" }).x) {
  const mf = new Miniflare(convertV4MiniflareOptions({
    cf: false, telemetry: { enabled: false }, logRequests: false,
    modules: true, script, compatibilityDate: config.compatibility_date,
    bindings: { LINK_PUBLIC: publicKey },
    durableObjects: { [hub.name]: { className: hub.class_name, useSQLite: true } },
    serviceBindings: { [config.assets.binding]: (request) => {
      const { pathname } = new URL(request.url);
      return pathname === "/" ? new Response("page") : new Response(null, { status: 404 });
    } },
  }));
  t.after(() => mf.dispose());
  return (path, options) => mf.dispatchFetch(site + path, options);
}

async function connect(get, path = "/view") {
  const reply = await get(path, { headers: { Upgrade: "websocket", Origin: site } });
  assert.equal(reply.status, 101);
  const ws = reply.webSocket;
  const queue = [];
  const readers = [];
  function push(value) {
    if (readers.length) readers.shift()(value);
    else queue.push(value);
  }
  ws.addEventListener("message", ({ data }) => push(JSON.parse(data)));
  ws.addEventListener("close", () => push(null));
  ws.accept();
  return {
    send: (msg) => ws.send(JSON.stringify(msg)),
    ws,
    async read(ms = 3000) {
      if (queue.length) return queue.shift();
      let timer;
      try {
        return await new Promise((resolve, reject) => {
          readers.push(resolve);
          timer = setTimeout(() => reject(Error("missing frame on " + path)), ms);
        });
      } finally {
        clearTimeout(timer);
      }
    },
  };
}

function proof(nonce, host = "view.test:8765") {
  const message = Buffer.from("meolli web link 1\n" + host + "\n" + nonce);
  return { proof: sign(null, message, keys.privateKey).toString("base64url") };
}

async function link(get) {
  const socket = await connect(get, "/link");
  const { challenge } = await socket.read();
  assert.match(challenge, /^[\w-]{43}$/);
  socket.send(proof(challenge));
  assert.deepEqual(await socket.read(), { linked: {} });
  return socket;
}

async function enter(get, relay, needsApp = true) {
  const browser = await connect(get);
  browser.send({ enter: { ticket: "token", needsApp } });
  const { enter } = await relay.read();
  assert.equal(enter.ticket, "token");
  assert.equal(enter.needsApp, needsApp);
  assert.ok(Number.isSafeInteger(enter.client));
  return { browser, client: enter.client };
}

test("only the proven link admits a browser and the app is served once", async (t) => {
  const get = setup(t);
  const relay = await link(get);
  const { browser, client } = await enter(get, relay);
  const frame = { ready: { pass: "p" } };
  relay.send({ admit: { client, app: "<p>한글</p>", frame } });
  const { open } = await browser.read();
  assert.deepEqual(open.frame, frame);
  assert.match(open.app, /^\/app\/[\w-]{32,}$/);
  const replies = await Promise.all([get(open.app), get(open.app)]);
  assert.deepEqual(replies.map(r => r.status).sort(), [200, 404]);
  const response = replies.find(r => r.ok);
  assert.equal(await response.text(), "<p>한글</p>");
  assert.equal(response.headers.get("connection-allowlist"), "()");
  const policy = response.headers.get("content-security-policy").split("; ");
  assert.deepEqual(policy.sort(), [
    "sandbox allow-scripts", "default-src 'none'", "script-src 'unsafe-inline'",
    "style-src 'unsafe-inline'", "img-src data: blob:", "form-action 'none'",
    "base-uri 'none'", "frame-ancestors 'self'",
  ].sort());
  assert.equal(response.headers.get("cache-control"), "no-store");
  assert.equal(response.headers.get("content-type"), "text/html; charset=utf-8");
  const draft = { draft: { text: "hello" } };
  browser.send(draft);
  assert.deepEqual(await relay.read(), { from: { client, frame: draft } });
  relay.send({ to: { client, frame: { state: 2 } } });
  assert.deepEqual(await browser.read(), { state: 2 });
  browser.ws.close();
  assert.deepEqual(await relay.read(), { left: { client } });
  relay.ws.close();
});

test("proof, first enter, and admission each expire in ten seconds", async (t) => {
  const get = setup(t);
  const relay = await link(get);
  const slow = await connect(get, "/link");
  await slow.read();
  const silent = await connect(get);
  const { browser, client } = await enter(get, relay);
  const start = Date.now();
  const results = await Promise.all([slow, silent, browser].map(ws => ws.read(13000)));
  assert.ok(Date.now() - start >= 9500);
  assert.deepEqual(results, [null, { bye: { reason: "offline" } }, { bye: { reason: "offline" } }]);
  assert.deepEqual(await relay.read(), { left: { client } });
  relay.ws.close();
});

test("routes, origin, upgrade and policy headers", async (t) => {
  const get = setup(t);
  for (const [path, options, status] of [
    ["/", {}, 200],
    ["/omok-2", {}, 200],
    ["/%EC%98%A4%EB%AA%A9", {}, 200],
    ["/unknown.js", {}, 404],
    ["/omok/more", {}, 404],
    ["/app/unknown", {}, 404],
    ["/link", {}, 426],
    ["/view", {}, 426],
    ["/view", { method: "POST" }, 405],
    ["/view", { headers: { Upgrade: "websocket" } }, 403],
    ["/view", { headers: { Origin: "https://view.test", Upgrade: "websocket" } }, 403],
    ["/view", { headers: { Origin: "null", Upgrade: "websocket" } }, 403],
  ]) {
    const r = await get(path, options);
    assert.equal(r.status, status);
    assert.equal(r.headers.get("cache-control"), "no-store");
    assert.equal(r.headers.get("referrer-policy"), "no-referrer");
    assert.equal(r.headers.get("x-content-type-options"), "nosniff");
    if (status === 200) {
      assert.equal(await r.text(), "page");
      assert.equal(r.headers.has("connection-allowlist"), false);
      const csp = r.headers.get("content-security-policy");
      for (const dir of ["script-src", "frame-src", "connect-src"]) {
        assert.ok(csp.includes(dir + " 'self'"));
      }
    }
  }
  const lonely = await connect(get);
  assert.deepEqual(await lonely.read(), { bye: { reason: "offline" } });
  assert.equal(await lonely.read(), null);
});

test("a fifth link replaces only the oldest unproven candidate", async (t) => {
  const get = setup(t);
  const relay = await link(get);
  const oldest = await connect(get, "/link");
  await oldest.read();
  const second = await connect(get, "/link");
  const { challenge } = await second.read();
  for (let i = 0; i < 3; i++) await connect(get, "/link");
  assert.equal(await oldest.read(), null);
  await enter(get, relay);
  second.send(proof(challenge));
  assert.deepEqual(await second.read(), { linked: {} });
  second.ws.close();
});

test("a new browser replaces the oldest without enter and preserves pending admissions", async (t) => {
  const get = setup(t);
  const relay = await link(get);
  const { browser, client } = await enter(get, relay, false);
  const oldest = await connect(get);
  const second = await connect(get);
  for (let i = 0; i < 5; i++) await connect(get);
  await enter(get, relay);
  assert.equal(await oldest.read(), null);
  relay.send({ admit: { client, frame: {} } });
  assert.deepEqual(await browser.read(), { open: { frame: {} } });
  second.send({ enter: { ticket: "second", needsApp: true } });
  assert.equal((await relay.read()).enter.ticket, "second");
  relay.ws.close();
});

test("four candidates maximum and a failed proof never replaces the link", async (t) => {
  const get = setup(t);
  const relay = await link(get);
  const candidates = await Promise.all(Array.from({ length: 4 }, () => connect(get, "/link")));
  const challenges = await Promise.all(candidates.map(s => s.read()));
  assert.equal(new Set(challenges.map(c => c.challenge)).size, 4);
  candidates[0].send(proof(challenges[0].challenge, "view.test"));
  candidates[1].send(proof(challenges[0].challenge));
  candidates[2].send({ proof: "bad" });
  candidates[3].send({ admit: { client: 1, frame: {} } });
  candidates[3].send({ proof: "A".repeat(86) });
  for (const socket of candidates) assert.equal(await socket.read(), null);
  const { browser } = await enter(get, relay);
  relay.ws.close();
  assert.deepEqual(await browser.read(), { bye: { reason: "offline" } });
});

test("replacing the authenticated link revokes old sockets and unclaimed apps", async (t) => {
  const get = setup(t);
  const old = await link(get);
  const { browser, client } = await enter(get, old);
  old.send({ admit: { client, app: "old", frame: {} } });
  const { open } = await browser.read();
  const candidate = await connect(get, "/link");
  const { challenge } = await candidate.read();
  const pending = await enter(get, old);
  candidate.send(proof(challenge));
  assert.deepEqual(await candidate.read(), { linked: {} });
  assert.equal(await old.read(), null);
  for (const page of [browser, pending.browser]) {
    assert.deepEqual(await page.read(), { bye: { reason: "offline" } });
    assert.equal(await page.read(), null);
  }
  assert.equal((await get(open.app)).status, 404);
  const next = await enter(get, candidate, false);
  candidate.send({ admit: { client: next.client, frame: { restored: true } } });
  assert.deepEqual(await next.browser.read(), { open: { frame: { restored: true } } });
  candidate.ws.close();
});

test("eight browsers may wait, a refusal frees a slot and client numbers never repeat", async (t) => {
  const get = setup(t);
  const relay = await link(get);
  const pages = [];
  for (let i = 0; i < 8; i++) pages.push(await enter(get, relay));
  const busy = await get("/view", { headers: { Upgrade: "websocket", Origin: site } });
  assert.equal(busy.status, 429);
  for (const reason of ["ended", "unknownLink"]) {
    const { client, browser } = pages.shift();
    relay.send({ refuse: { client, reason } });
    assert.deepEqual(await browser.read(), { bye: { reason } });
    assert.equal(await browser.read(), null);
    assert.deepEqual(await relay.read(), { left: { client } });
  }
  const another = await enter(get, relay);
  assert.ok(another.client > pages.at(-1).client);
  relay.ws.close();
});

test("each browser only sends declared shapes after admission", async (t) => {
  const get = setup(t);
  const relay = await link(get);
  const browser = await connect(get);
  const ticket = "test";
  const draft = { draft: { text: "hi" } };
  browser.send({ enter: { ticket } });
  browser.send({ enter: { ticket, needsApp: 1 } });
  browser.send({ enter: { ticket, needsApp: true, extra: true } });
  browser.send(draft);
  browser.send({ enter: { ticket, needsApp: false } });
  const { enter: entry } = await relay.read();
  assert.deepEqual(entry, { ticket, needsApp: false, client: 1 });
  const { client } = entry;
  browser.send(draft);
  relay.send({ to: { client, frame: { early: true } } });
  relay.send({ admit: { client, extra: 1, frame: {} } });
  relay.send({ admit: { client, frame: {}, app: "retry" } });
  const { open } = await browser.read();
  assert.equal(await (await get(open.app)).text(), "retry");
  const input = { name: "place", values: { row: 8, color: "red" }, state: 3 };
  browser.ws.send("{");
  for (const invalid of [
    null, [], {}, { other: {} }, { ...draft, input }, { draft: { text: "x", extra: 1 } },
    { draft: { text: 3 } }, { input: { ...input, state: -1 } },
    { input: { ...input, values: [] } }, { input: { ...input, values: { x: 1.5 } } },
    { input: { ...input, values: { x: {} } } }, { enter: { ticket, needsApp: true } },
  ]) browser.send(invalid);
  browser.send({ input });
  assert.deepEqual(await relay.read(), { from: { client, frame: { input } } });
  relay.send({ to: { client: 2, frame: { other: true } } });
  relay.send({ close: { client, reason: "other" } });
  relay.send({ close: { client, reason: "replaced" } });
  assert.deepEqual(await browser.read(), { bye: { reason: "replaced" } });
  assert.equal(await browser.read(), null);
  relay.ws.close();
});

test("draft length counts Unicode characters, not UTF-16 units", async (t) => {
  const get = setup(t);
  const relay = await link(get);
  const { client, browser } = await enter(get, relay);
  relay.send({ admit: { client, frame: {} } });
  await browser.read();
  const text = "🌐".repeat(1500);
  browser.send({ draft: { text: text + "x" } });
  browser.send({ draft: { text } });
  assert.deepEqual(await relay.read(), { from: { client, frame: { draft: { text } } } });
  relay.ws.close();
});

test("a browser frame includes its UTF-8 envelope in the 16 KiB budget", async (t) => {
  const get = setup(t);
  const relay = await link(get);
  const { client, browser } = await enter(get, relay);
  relay.send({ admit: { client, frame: {} } });
  await browser.read();
  const frame = { input: { name: "x", state: 1, values: { value: "" } } };
  const msg = { from: { client, frame } };
  const room = 16384 - Buffer.byteLength(JSON.stringify(msg));
  frame.input.values.value = "한".repeat(Math.floor(room / 3)) + "a".repeat(room % 3);
  browser.send(frame);
  assert.deepEqual(await relay.read(), msg);
  frame.input.values.value += "a";
  browser.send(frame);
  assert.equal(await browser.read(), null);
  assert.deepEqual(await relay.read(), { left: { client } });
  relay.ws.close();
});

test("app size is measured in bytes, and a close revokes even an unread app", async (t) => {
  const get = setup(t);
  const relay = await link(get);
  const app = "🌐".repeat(1024 * 256);
  const { browser, client } = await enter(get, relay);
  relay.send({ admit: { client, app, frame: {} } });
  const { open } = await browser.read();
  assert.equal(await (await get(open.app)).text(), app);
  browser.ws.close();
  await relay.read();
  const second = await enter(get, relay);
  relay.send({ admit: { client: second.client, app: app + "a", frame: {} } });
  assert.deepEqual(await second.browser.read(), { bye: { reason: "ended" } });
  await relay.read();
  const third = await enter(get, relay);
  relay.send({ admit: { client: third.client, app: "private", frame: {} } });
  const path = (await third.browser.read()).open.app;
  relay.send({ close: { client: third.client, reason: "ended" } });
  assert.deepEqual(await third.browser.read(), { bye: { reason: "ended" } });
  assert.equal((await get(path)).status, 404);
  relay.ws.close();
});

test("the twenty-first frame within a second closes only that browser", async (t) => {
  const get = setup(t);
  const relay = await link(get);
  const { browser, client } = await enter(get, relay);
  relay.send({ admit: { client, frame: {} } });
  await browser.read();
  // The enter was frame one. Invalid frames count too.
  for (let i = 0; i < 18; i++) browser.send({});
  browser.send({ draft: { text: "twenty" } });
  browser.send({ draft: { text: "twenty-one" } });
  assert.equal((await relay.read()).from.frame.draft.text, "twenty");
  assert.deepEqual(await relay.read(), { left: { client } });
  assert.equal(await browser.read(), null);
  const next = await enter(get, relay);
  next.browser.ws.send(new Uint8Array([1]));
  assert.equal(await next.browser.read(), null);
  relay.ws.close();
});

test("invalid public key fails closed", async (t) => {
  const get = setup(t, "invalid");
  const candidate = await connect(get, "/link");
  candidate.send(proof((await candidate.read()).challenge));
  assert.equal(await candidate.read(), null);
  const browser = await connect(get);
  assert.deepEqual(await browser.read(), { bye: { reason: "offline" } });
});

test("a late admission cannot reach another browser or leave its app behind", async (t) => {
  const get = setup(t);
  const relay = await link(get);
  const old = await enter(get, relay);
  old.browser.ws.close();
  assert.deepEqual(await relay.read(), { left: { client: old.client } });
  const next = await enter(get, relay);
  relay.send({ admit: { client: old.client, frame: { old: true }, app: "old" } });
  relay.send({ admit: { client: next.client, frame: {}, app: "new" } });
  const { open } = await next.browser.read();
  assert.deepEqual(open.frame, {});
  next.browser.ws.close();
  assert.deepEqual(await relay.read(), { left: { client: next.client } });
  assert.equal((await get(open.app)).status, 404);
  relay.ws.close();
});

test("a ticket over the wrapped byte limit never reaches meolli", async (t) => {
  const get = setup(t);
  const relay = await link(get);
  const tooBig = await connect(get);
  tooBig.send({ enter: { ticket: "한".repeat(5460), needsApp: true } });
  assert.equal(await tooBig.read(), null);
  const next = await enter(get, relay);
  assert.equal(next.client, 2);
  relay.ws.close();
});

test("input values allow integers and choice strings but not booleans", async (t) => {
  const get = setup(t);
  const relay = await link(get);
  const { browser, client } = await enter(get, relay);
  relay.send({ admit: { client, frame: {} } });
  await browser.read();
  for (const value of [true, false, 0]) {
    browser.send({ input: { name: "place", values: { value }, state: 1 } });
  }
  assert.equal((await relay.read()).from.frame.input.values.value, 0);
  relay.ws.close();
});
