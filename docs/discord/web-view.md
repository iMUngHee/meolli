# Web view

A web view shows an app that a session wrote, one HTML document, in the owner's browser. It is opened with a button in a thread. A Cloudflare Worker serves the page and relays; meolli connects out to it and nothing connects in.

It is not a Discord [Activity](https://docs.discord.com/developers/activities/overview), because an Activity cannot be opened in a thread, where sessions talk.

## How it works

A session adds a [`WebView`](catalog.md#components) to a surface. [web/PROTOCOL.md](../../web/PROTOCOL.md) has the frames.

| Step | What happens |
|---|---|
| Set up | `meolli discord web <host>` saves the Worker's host name and an identity in `web.json` beside the Discord settings, and prints the public half for the Worker. |
| Open | A press on the trigger is answered with a link that only the presser sees. It works once, within 2 minutes. Its path is the view's title, such as `/omok`, with a number when several open views have that name; it only labels. Any number of views can be open at the same time, of one surface or of several, all over one connection to the Worker. |
| Show | meolli connects to the Worker, proves its identity and sends the app and its data, then every change of the surface and every line of the stream. |
| Direct input | An input that the session declared without `confirm` goes to the session at once, as data that approves nothing. The next one is taken once the session has written its number to the `answered` path, also when it comes from another view of the same app; opening the app again lifts that wait. A view takes 500. A line in the place counts them and names the last. |
| Draft | A text, or an input declared with `confirm`, is posted whole in the place with the buttons to send and to discard it. Only the person who opened the view can press them, within an hour. One draft of a view waits at a time. |
| End | After 60 minutes, 10 minutes after its browser left without coming back, with the surface, with the service, or when the link was not used. The connection to the Worker closes with the last view. |

Who sees what: the Worker's account can read what a view shows and types while it is open. A compromised Worker could also press any direct input and post one draft at a time. It cannot send a draft to a session, and cannot reach the computer.

## Set up the Worker

Once per person, with a Cloudflare account; the free plan is enough. Each person runs their own Worker, because whoever runs it can see what a view shows. It needs Node.js 24 or later and a clone of this repository.

1. Create an API token for the account with the one permission *Workers Scripts: Edit*, and put it into the environment variable `CLOUDFLARE_API_TOKEN` of the shell that deploys. meolli never needs it.
2. The Worker's host name is `meolli-web.<your workers.dev subdomain>.workers.dev`. Save it, which prints the public key:

   ```sh
   meolli discord web meolli-web.example.workers.dev
   ```

3. Build and deploy. Install scripts of the packages are not needed:

   ```sh
   cd web
   npm ci --ignore-scripts
   node build.mjs
   npx wrangler deploy --config worker/wrangler.jsonc --var LINK_PUBLIC:<public key>
   ```

   On Linux with bubblewrap, `./deploy.sh deploy --var LINK_PUBLIC:<public key>` does the last step without letting the tool see anything of the home directory but this one.
4. Restart the service: `systemctl --user restart meolli`, or on Windows [stop and start its task](live.md#durable-connection-smoke).

A domain of your own hides the subdomain of the account. It has to be active in the same Cloudflare account. Save its host name in step 2, such as `meolli.example.com`, and add `--domain meolli.example.com` to the command of step 3. Cloudflare then makes the DNS record and the certificate, and the Worker is no longer at `workers.dev`.

Deploying again takes the same steps from 3. The key stays the same; without `--var` the Worker refuses meolli.

## The test sky

`web/sky` is an app that shows a run of `cargo nextest` as a scene that can be rewound. Its document is `web/sky/dist/sky.html` after the build. It needs a stream with the list of the tests and then the run:

```sh
(cargo nextest list --message-format oneline && cargo nextest run --no-fail-fast) 2>&1 |
  meolli stream tests
```

## In a browser

Measured on 2026-12-24 with a throwaway page on `workers.dev`, in a headless Chromium at the size of a phone and of a computer.

| Question | Observed |
|---|---|
| Can an app be kept from the network? | Yes, with `sandbox="allow-scripts"` on the frame and the `Content-Security-Policy` header of the app's address (`sandbox allow-scripts; default-src 'none'` and inline scripts). `fetch`, images, WebSocket, cookies, storage, the outer page and navigating the whole tab all failed. WebRTC did not: a peer connection sent packets, and the policy `webrtc 'block'` changed nothing. The header `Connection-Allowlist: ()` on the app's address stops it in Chromium 159. Other browsers were not measured; one that does not know the header leaves WebRTC open. |
| Do static files get the header? | Only when the Worker runs before the assets (`run_worker_first`). |
| Can live data reach an app without network? | Yes, over a `MessagePort` that the page hands to the frame. |
| Can a session be reached with a press in the thread? | Yes. The owner opened the page from a thread, returned and pressed a button there, and the press arrived at the session. |

## As an Activity

Measured on 2026-12-24 with a throwaway page on `workers.dev`, in the Discord desktop client and the phone app, opened with the default Entry Point command in a channel and in a direct message. The Discord documentation says otherwise where noted.

| Question | Observed |
|---|---|
| Can it be opened in a thread? | No. Answering a button in a thread with `LAUNCH_ACTIVITY` (type 12) fails with HTTP 400 and code 50024, and Discord's own client offers only a direct message there. |
| What does opening it leave behind? | A message in the channel that the app was used, at every start from the launcher. |
| Does Discord's proxy sign requests? | Yes, once Proxy Authentication (beta) is on in the application's Activity settings. The signature verified against the application's `verify_key`. A token lasts 12 hours. |
| Is a WebSocket upgrade signed? | Yes, with the same headers. |
| What does the signature say about the place? | `channel_id` equals the SDK's `channelId`. `guild_id` is there in a server and missing in a direct message. The payload also has `surface`, which the documentation does not list. It has no instance ID. |
| Does a policy header of the Worker hold? | No. The proxy replaces `Content-Security-Policy` with its own, and it removes a policy `<meta>` element from the HTML. Its own policy lets a page reach `discord.com` and Discord's file servers. |
| Can an app still be kept from the network? | Yes, when a script that runs before the app adds the policy `<meta>` element. In a frame with `sandbox="allow-scripts"` every attempt then failed: the outer page, storage, `fetch` to Discord and to the page's own server, images, WebSocket, popups. The proxy itself removes `RTCPeerConnection`, and its `frame-src` stops the frame from navigating to another host. |
| Can an app be put into the page as `srcdoc`? | No. The document inherits the proxy's policy, whose nonce its scripts lack. An app has to be served from its own address; the proxy adds the nonce to its inline scripts. |
| Does `shareLink` need a login? | Yes: `Not authenticated or invalid scope` without one, although the documentation lists no required scope. After `authenticate` with the scope `identify` it works. |
| Can the page log in without a client secret? | Yes, with PKCE. The application has to be a Public Client and have a redirect address. The page exchanges the code with Discord itself, and the token stays in the page. |
| What arrives in Discord? | A message whose author is the person, not a bot and without a webhook. It ends with a line that links to the Activity, with the person's ID and the page's `custom_id` in the address. |
| Where can it be sent? | To a channel and to an existing thread. The dialog lists every server and conversation of the person, not only the place it was opened in, and shows the whole text. Line breaks and about 1,000 characters arrived unchanged. |
| How smooth is it? | WebGL 2 works on both. 60 frames per second on the computer, 30 on the phone. |
