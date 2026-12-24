// One Hub owns the live sockets. Nothing is recovered after it goes away.
const headers = {
  "Cache-Control": "no-store",
  "Referrer-Policy": "no-referrer",
  "X-Content-Type-Options": "nosniff",
};
const pagePolicy = "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; " +
  "connect-src 'self'; frame-src 'self'; img-src 'self' data:; font-src 'self'; " +
  "form-action 'none'; base-uri 'none'; frame-ancestors 'none'";
const appPolicy = "sandbox allow-scripts; default-src 'none'; script-src 'unsafe-inline'; " +
  "style-src 'unsafe-inline'; img-src data: blob:; form-action 'none'; " +
  "base-uri 'none'; frame-ancestors 'self'";

function refuse(status) {
  return new Response(null, { status, headers });
}

export default {
  async fetch(request, env) {
    const { pathname, origin } = new URL(request.url);
    if (request.method !== "GET") return refuse(405);
    if (pathname === "/link" || pathname === "/view") {
      if (request.headers.get("Upgrade")?.toLowerCase() !== "websocket") return refuse(426);
      if (pathname === "/view" && request.headers.get("Origin") !== origin) return refuse(403);
    } else if (!pathname.startsWith("/app/")) {
      // The page is at every name of a view. Its files have a dot.
      const named = /^\/[^/.]+$/.test(pathname);
      const asset = await env.ASSETS.fetch(named ? new Request(new URL("/", origin), request) : request);
      const response = new Response(asset.body, asset);
      for (const [key, value] of Object.entries(headers)) response.headers.set(key, value);
      response.headers.set("Content-Security-Policy", pagePolicy);
      return response;
    }
    return env.HUB.getByName("hub").fetch(request);
  },
};

const utf8 = new TextEncoder();
const frameLimit = 16 * 1024;
const appLimit = 1024 * 1024;
const deadline = 10_000;

function randomId() {
  return btoa(String.fromCharCode(...crypto.getRandomValues(new Uint8Array(32))))
    .replaceAll("+", "-").replaceAll("/", "_").replaceAll("=", "");
}

function decode(text, size) {
  if (typeof text !== "string" || text.length !== Math.ceil(size * 4 / 3) ||
      !/^[\w-]+$/.test(text)) throw Error("Invalid base64url");
  const padded = text.replaceAll("-", "+").replaceAll("_", "/");
  const bytes = atob(padded);
  if (btoa(bytes).replaceAll("=", "") !== padded) throw Error("Invalid padding");
  return Uint8Array.from(bytes, c => c.charCodeAt(0));
}

function object(value) {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function fields(value, ...names) {
  return object(value) && Object.keys(value).length === names.length &&
    names.every(name => Object.hasOwn(value, name));
}

function parse(text) {
  if (typeof text !== "string") return;
  try {
    const value = JSON.parse(text);
    if (object(value) && Object.keys(value).length === 1) return value;
  } catch {
    // Malformed frames are dropped without logging the payload.
  }
}

function pageInput(frame) {
  if (fields(frame.draft, "text")) {
    const text = frame.draft.text;
    return typeof text === "string" && [...text].length <= 1500;
  }
  const input = frame.input;
  return fields(input, "name", "values", "state") && typeof input.name === "string" &&
    Number.isSafeInteger(input.state) && input.state >= 0 && object(input.values) &&
    Object.values(input.values).every(v =>
      typeof v === "string" || Number.isSafeInteger(v));
}

function send(socket, frame) {
  if (socket.readyState === WebSocket.OPEN) socket.send(JSON.stringify(frame));
}

export class Hub {
  constructor(ctx, env) {
    this.publicKey = env.LINK_PUBLIC;
    this.pending = new Map();
    this.browsers = new Map();
    this.apps = new Map();
    this.nextClient = 1;
  }

  fetch(request) {
    const { pathname, host } = new URL(request.url);
    if (pathname.startsWith("/app/")) {
      const page = this.apps.get(pathname);
      if (!page || page.socket.readyState !== WebSocket.OPEN) return refuse(404);
      this.apps.delete(pathname);
      const body = page.html;
      delete page.html;
      return new Response(body, { headers: {
        ...headers, "Content-Type": "text/html; charset=utf-8",
        "Content-Security-Policy": appPolicy,
        "Connection-Allowlist": "()",
      } });
    }
    const linking = pathname === "/link";
    if (linking && this.pending.size >= 4) {
      const [oldest, timer] = this.pending.entries().next().value;
      this.pending.delete(oldest);
      clearTimeout(timer);
      oldest.close(1008, "capacity");
    }
    if (!linking) {
      const pending = [...this.browsers.values()].filter(page => page.phase !== "open");
      if (pending.length >= 8) {
        const oldest = pending.find(page => page.phase === "enter");
        if (!oldest) return refuse(429);
        this.end(oldest);
      }
    }
    const [client, server] = Object.values(new WebSocketPair());
    server.accept();
    if (linking) this.challenge(server, host);
    else this.view(server);
    return new Response(null, { status: 101, webSocket: client, headers });
  }

  challenge(socket, host) {
    const nonce = randomId();
    const timer = setTimeout(() => {
      this.pending.delete(socket);
      socket.close(1008, "timeout");
    }, deadline);
    this.pending.set(socket, timer);
    const gone = () => {
      clearTimeout(timer);
      this.pending.delete(socket);
      if (this.link === socket) this.disconnect();
    };
    socket.addEventListener("close", gone);
    socket.addEventListener("error", gone);
    let verifying = false;
    socket.addEventListener("message", async ({ data }) => {
      if (this.link === socket) return this.route(parse(data));
      if (!this.pending.has(socket) || verifying) return;
      const frame = typeof data === "string" && data.length <= frameLimit && parse(data);
      if (!fields(frame, "proof")) return;
      verifying = true;
      try {
        const key = await crypto.subtle.importKey("raw", decode(this.publicKey, 32),
          "Ed25519", false, ["verify"]);
        const message = utf8.encode(["meolli web link 1", host, nonce].join("\n"));
        if (!await crypto.subtle.verify("Ed25519", key, decode(frame.proof, 64), message)) {
          throw Error("Invalid proof");
        }
      } catch {
        gone();
        socket.close(1008, "invalid proof");
        return;
      }
      // The timeout or a close can win while Web Crypto is running.
      if (!this.pending.delete(socket) || socket.readyState !== WebSocket.OPEN) return;
      clearTimeout(timer);
      this.disconnect();
      this.link = socket;
      send(socket, { linked: {} });
    });
    send(socket, { challenge: nonce });
  }

  disconnect() {
    const old = this.link;
    this.link = undefined;
    old?.close();
    for (const page of this.browsers.values()) this.end(page, "offline");
  }

  end(page, reason) {
    if (!this.browsers.delete(page.client)) return;
    clearTimeout(page.timer);
    this.apps.delete(page.path);
    if (reason) send(page.socket, { bye: { reason } });
    if (this.link && page.phase !== "enter") send(this.link, { left: { client: page.client } });
    page.socket.close();
  }

  view(socket) {
    const client = this.nextClient++;
    const page = { socket, client, phase: "enter", times: [] };
    this.browsers.set(client, page);
    if (!this.link) return this.end(page, "offline");
    const expire = () => this.end(page, "offline");
    page.timer = setTimeout(expire, deadline);
    socket.addEventListener("close", () => this.end(page));
    socket.addEventListener("error", () => this.end(page));
    socket.addEventListener("message", ({ data }) => {
      if (!this.browsers.has(client)) return;
      const now = Date.now();
      page.times = page.times.filter(t => t > now - 1000);
      if (page.times.length >= 20 || typeof data !== "string" || data.length > frameLimit) {
        return this.end(page);
      }
      page.times.push(now);
      const frame = parse(data);
      if (!frame) return;
      let message;
      if (page.phase === "enter" && fields(frame.enter, "ticket", "needsApp") &&
          typeof frame.enter.needsApp === "boolean" &&
          typeof frame.enter.ticket === "string" && frame.enter.ticket) {
        message = { enter: { client, ...frame.enter } };
      } else if (page.phase === "open" && pageInput(frame)) {
        message = { from: { client, frame } };
      } else return;
      const text = JSON.stringify(message);
      if (utf8.encode(text).length > frameLimit) return this.end(page);
      if (page.phase === "enter") {
        page.phase = "waiting";
        clearTimeout(page.timer);
        page.timer = setTimeout(expire, deadline);
      }
      this.link.send(text);
    });
  }

  route(message) {
    if (!message) return;
    const [kind, body] = Object.entries(message)[0];
    const page = this.browsers.get(body?.client);
    if (!page) return;
    if (page.phase === "waiting") {
      if (kind === "refuse" && fields(body, "client", "reason") &&
          ["unknownLink", "ended"].includes(body.reason)) return this.end(page, body.reason);
      if (kind !== "admit" || !object(body.frame)) return;
      const open = { frame: body.frame };
      if (fields(body, "client", "frame", "app")) {
        if (typeof body.app !== "string" || utf8.encode(body.app).length > appLimit) {
          return this.end(page, "ended");
        }
        page.html = body.app;
        page.path = "/app/" + randomId();
        this.apps.set(page.path, page);
        open.app = page.path;
      } else if (!fields(body, "client", "frame")) return;
      clearTimeout(page.timer);
      page.phase = "open";
      send(page.socket, { open });
    } else if (page.phase === "open") {
      if (kind === "to" && fields(body, "client", "frame") && object(body.frame)) {
        send(page.socket, body.frame);
      } else if (kind === "close" && fields(body, "client", "reason") &&
          ["ended", "replaced"].includes(body.reason)) this.end(page, body.reason);
    }
  }
}
