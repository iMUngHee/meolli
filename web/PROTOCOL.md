# Web view protocol

What meolli (`crates/web`), the Worker (`web/worker`) and the page (`web/page`) say to each other. Every frame is one WebSocket text message holding a JSON object with exactly one key, its kind. An unknown kind or key is dropped, never guessed at.

The Worker relays. It cannot decide who gets in, stores nothing that outlives its memory, and logs no frame, ticket or address of an app. One Durable Object, `Hub`, holds the link and the browsers.

## Addresses

| Address | Serves |
|---|---|
| `GET /`, `GET /<name>` and the page's own files | The page, at `/` and at any path of one segment without a dot. meolli puts the name of the view there for the person to read; nobody checks it. Its policy allows its own scripts, its own WebSocket and frames of its own host. |
| `GET /link` (WebSocket) | meolli. Refused without an upgrade. |
| `GET /view` (WebSocket) | A browser. Refused without an upgrade or with an `Origin` other than the page's own. |
| `GET /app/<random>` | One app document, once, while its browser is connected. Its policy is `sandbox allow-scripts; default-src 'none'` with inline scripts and styles and `data:` and `blob:` images. |

Everything is sent with `Cache-Control: no-store`, `Referrer-Policy: no-referrer` and `X-Content-Type-Options: nosniff`.

## Link: Worker and meolli

1. Worker: `{"challenge": "<32 random bytes, base64url without padding>"}`
2. meolli: `{"proof": "<Ed25519 signature, base64url without padding>"}` over the UTF-8 text `meolli web link 1\n<host>\n<challenge>`, where `<host>` is the host (with a port if there is one) that meolli connected to.
3. Worker: `{"linked": {}}`. Only now it replaces an earlier link, closes that one, and closes every browser with `offline`.

The Worker knows the public key only, as the variable `LINK_PUBLIC` (base64url). A connection that has not proved itself within 10 seconds is closed; at most 4 such connections wait at a time. A fifth candidate replaces the oldest unproven connection. No frame but `proof` is read before the proof.

| Direction | Frame | Meaning |
|---|---|---|
| to meolli | `{"enter": {"client": 7, "ticket": "…", "needsApp": true}}` | A browser shows a ticket: the link's, or its pass when it returns. Client numbers are not used again within a link; on a new one meolli drops what it still had to say to the browsers of the old one. |
| to meolli | `{"from": {"client": 7, "frame": {…}}}` | An admitted browser says something (below). |
| to meolli | `{"left": {"client": 7}}` | Its connection closed. |
| to the Worker | `{"admit": {"client": 7, "app": "<html>", "frame": {…}}}` | It gets in. The Worker puts the app at a random address and sends the browser `open`. `app` is missing when a page returns that said `needsApp: false`. |
| to the Worker | `{"refuse": {"client": 7, "reason": "unknownLink"}}` | It does not get in. `ended` for a page that returns to a view that is over. |
| to the Worker | `{"to": {"client": 7, "frame": {…}}}` | Pass the frame on as it is. |
| to the Worker | `{"close": {"client": 7, "reason": "ended"}}` | Also `replaced`, when the view's page came back over another connection. |

Limits: a frame to meolli 16 KiB of UTF-8, its `enter` or `from` included; an app 1 MiB; 8 browsers awaiting `enter` or admission; 10 seconds for an answer; 20 frames a second from one browser, after which its connection is closed. At capacity, a new browser replaces the oldest one that has yet to send `enter`. If all eight await admission, the Worker returns HTTP 429.

meolli reads what the Worker says as it comes. When 64 frames wait unread, it closes the link and makes a new one.

## View: browser and Worker

1. Browser: `{"enter": {"ticket": "…", "needsApp": true}}` within 10 seconds, with the ticket from the address's fragment (`https://<host>/<name>#<ticket>`), which the page removes first. `needsApp` is false only when the page returns with its pass and its app has loaded; a connection can be lost between `open` and the app. A page that lost its connection before `open` has no pass and asks the person to open it again from the thread.
2. Worker: `{"open": {"app": "/app/…", "frame": {…}}}`, or `{"bye": {"reason": "…"}}` and the connection closes. `app` is missing when the page said `needsApp: false`. `offline` means that meolli is not linked; the page tries again for 10 seconds, because meolli links only when the button is pressed.
3. Frames of the page are passed to meolli in `from`; frames in `to` are passed to the page as they are.

| Frame of the page | Meaning |
|---|---|
| `{"draft": {"text": "…"}}` | Post this as a draft in the thread. At most 1,500 characters. |
| `{"input": {"name": "place", "values": {"row": 8}, "state": 3}}` | A declared input. Values are whole numbers or strings of a declared list. `state` is the number of the state the person saw. |

meolli checks everything again. The Worker's checks only save its own resources.

| Frame to the page | Meaning |
|---|---|
| `{"view": {"title": "…", "pass": "…", "endsInMs": 3600000, "state": 3, "data": …, "waiting": false, "draft": null}}` | Everything there is to know, sent in `open` and again whenever a part of it changes. The page replaces what it had. |
| `{"lines": {"stream": "<id>", "from": 0, "lines": [[1200, "text"]], "ended": false}}` | Lines of the stream, each with the milliseconds since the stream began. `from` is the index of the first one. After an `enter` they come again from 0; the page leaves out those it has. A `from` beyond the next line means that some were lost: the page connects again. Another `stream` means that it was started anew. A stream holds at most 8 MiB, which is also as much as the page keeps until the app is ready. `ended` is true in the frame after which no more will come. |
| `{"refused": {"what": "input", "reason": "busy"}}` | An input or a `draft` was not taken; the text stays with the page. |

- `pass` is what the page enters with when it returns.
- `endsInMs` counts from the arrival of the frame, because the clocks of the two computers differ.
- `state` grows with every change of the data. An input goes with the `state` that the app showed then.
- `waiting` is true from the moment an input was taken until the session has answered it.
- `draft` is the view's last draft, or null: `{"url": "https://discord.com/channels/…", "state": "waiting"}`. `state` becomes `sent` or `dropped` with the press in Discord. An input that needs a confirmation becomes such a draft as well.

| Reason | What happened |
|---|---|
| `busy` | The session has not answered the last input yet, or a draft already waits or is on its way to the thread. |
| `outdated` | The input was made for an older `state`. |
| `undeclared` | The session did not declare such an input. |
| `limit` | The view has used up its inputs. |
| `text` | The text is empty, too long, or has characters that hide text. |
| `failed` | Discord did not take the draft. Trying again may help. |

## App: the page and its frame

The app is one HTML document. When its frame has loaded, the page posts it one message, `"port"`, with a `MessagePort`. The app takes it only from `parent`. Everything else goes through the port, as objects with exactly one key.

| Direction | Message | Meaning |
|---|---|---|
| to the page | `{"ready": true}` | The app listens. Without it for 10 seconds after loading, the page says that the app does not respond. |
| to the page | `{"input": {"name": "place", "values": {"row": 8}, "state": 3}}` | Send a declared input. `state` is the one of the view that the app showed when the person chose; the page passes it on as it is, because a newer view may have come meanwhile. |
| to the page | `{"draft": "text"}` | Open the draft sheet with this text. |
| to the app | `{"view": {"state": 3, "data": …, "waiting": false}}` | On `ready` and whenever it changes. |
| to the app | `{"lines": {"from": 0, "lines": [[1200, "text"]], "ended": false}}` | As above, without repeats: the page leaves out what it passed on before. `from` 0 starts anew. |
| to the app | `{"refused": {"reason": "busy"}}` | The last input was not taken. |
| to the app | `{"ended": true}` | Nothing more will come. |

The page takes an input or a draft from the app only while the person's last touch or key press is recent (`navigator.userActivation.isActive`) and was not one of the page's own, and no draft while the sheet is open. A press on the page keeps the app out for the 5 seconds that a browser counts it, until the person touches the app. An input of another shape than above is refused as `undeclared`. This keeps an app from acting by itself; it does not prove what the person meant.
