# Discord connection scope

What meolli implements of the Discord Gateway and REST API to receive people's messages and interactions and to post, edit and retire surface messages. Facts are cited against the pinned Discord documentation source (see [the source baseline](../README.md#source-baseline)).

**How to read citations:** `events/gateway.mdx:101-118` means lines 101-118 of `developers/events/gateway.mdx` in https://github.com/discord/discord-api-docs at commit `5d4d536`. The same page is published at https://docs.discord.com/developers/events/gateway (same path, without `.mdx`). Line numbers refer to the pinned commit, not to the live site.

## Summary

- **One bot, one guild, a few allowed people.** meolli serves one private channel of the guild or, when the owner opens it, all of the guild. No sharding, no HTTP interactions endpoint, no slash commands in the first version.
- **Gateway written in-house**, JSON encoding, with heartbeats, zombie detection, Resume, and the session persisted to disk so a quick restart resumes instead of identifying again.
- **REST written in-house** for the endpoints listed below, with rate limiting driven by response headers.
- **Interactions arrive over the Gateway and are answered over HTTP** within 3 seconds, chosen per case from the table in [Interaction responses](#interaction-responses).
- **Nothing is lost silently.** Gaps longer than the Resume window are filled from channel history; sends are idempotent; a missed interaction is reported to the person, who clicks again.

## Gateway

| Concern | Decision | Source |
|---|---|---|
| URL | `GET /gateway/bot` at start (it also returns `session_start_limit`), then `wss://...?v=10&encoding=json`. No transport compression in the first version. | events/gateway.mdx:101-118, 740-783 |
| Hello and heartbeat | First heartbeat after `heartbeat_interval * jitter`, then every interval with the last non-null `s`; answer an op 1 immediately. | events/gateway.mdx:122-175 |
| Zombie connection | No ACK between two heartbeats: close with a code other than 1000/1001 and Resume. | events/gateway.mdx:171 |
| Identify | `token`, `properties`, `intents`. No `shard`, no `presence`. | events/gateway-events.mdx:82-94 |
| Intents | `GUILDS` (1), `GUILD_MESSAGES` (512), `DIRECT_MESSAGES` (4096), `MESSAGE_CONTENT` (32768): 37377. `MESSAGE_CONTENT` is privileged and is switched on in the Developer Portal; an app under 10,000 users needs no review. `INTERACTION_CREATE` needs no intent. | events/gateway.mdx:296-501 |
| Ready | Store `session_id`, `resume_gateway_url` and the bot's user ID. | events/gateway.mdx:219-221; events/gateway-events.mdx:464-481 |
| Resume | On op 7, on a reconnectable close code, on a dropped connection, on op 9 with `d: true`: connect to `resume_gateway_url`, send op 6 with `token`, `session_id`, `seq`, and process the replayed events up to `RESUMED`. | events/gateway.mdx:250-273 |
| Invalid session | op 9 with `d: false`: reconnect to the `/gateway` URL and Identify, within the Identify backoff below. | events/gateway.mdx:273; events/gateway-events.mdx:501-509 |
| Close codes | Reconnect on 4000, 4001, 4002, 4003, 4005, 4007, 4008, 4009 (4007 and 4009 with a fresh Identify). Stop and report on 4004, 4010, 4011, 4012, 4013, 4014; these need a person (bad token, bad intents). | topics/opcodes-and-status-codes.mdx:33-51 |
| Identify budget | 1000 Identify calls per 24 hours; exceeding it terminates all sessions and resets the bot token. A `GET /gateway/bot` that fails for the moment is retried with backoff. meolli prefers Resume, honours `max_concurrency`, backs off exponentially between Identify attempts, and refuses to Identify when `session_start_limit.remaining` is low, reporting instead. | events/gateway.mdx:185-190, 778-783 |
| Outgoing limits | Gateway payloads at most 4096 bytes and 120 per 60 seconds. meolli sends only heartbeats, Identify and Resume, far below this. | events/gateway.mdx:52, 509 |
| Shutdown | Close without 1000/1001 and persist `session_id`, `resume_gateway_url` and `seq`, so a restart within the session timeout ("a few minutes") resumes and receives the missed events. | events/gateway.mdx:242-244 |
| Resume checkpoint | The persisted `seq` is advanced only after the dispatch with that sequence, and every earlier one, has been durably handled (its record stored, or recorded as ignored). Resume replays from the supplied sequence, so a crash between receiving an event and storing it replays that event instead of skipping it. | events/gateway.mdx:248-267 |
| Sharding | Not used; required only from 2500 guilds. | events/gateway.mdx:611-614 |

### Filling gaps

When a session cannot be resumed (op 9 `d: false`, or a restart after the session timed out), events in between are lost from the Gateway and are recovered from REST:

1. **Durable before seen.** A person's message counts as processed only after its pager record is stored ([relay-peer.md](../pager/relay-peer.md#records-meolli-writes-discord-to-pager)). A live message is stored together with the Resume checkpoint before its place is checked. The check runs outside the lane that answers interactions: a served place releases the message to pager and moves the place's cursor, a refusal deletes the message with its content, and a temporary failure keeps it, and the messages behind it in the same place, for a retry. Each served place keeps this cursor: the highest message ID up to which every message has a checked record. A crash before storing leaves the cursor behind the message, so it is read again.
2. **Backfill, oldest first.** On every fresh Identify, for each served channel, thread and DM, meolli pages through `GET /channels/{id}/messages?after={cursor}` (100 per page) until it reaches the newest message, processing messages in ascending ID order and deduplicating by ID (resources/message.mdx:935-953). A gap longer than 100 messages is simply several pages. A place without a cursor starts at the moment meolli first served the home channel, which is stored once, when the service starts; messages from before are not delivered, neither from history nor from a resumed session. The start is not a thread's own ID, because the first message of a forum post has that ID (topics/threads.mdx:226). What only a server served as a whole adds, which is everything except the home channel, its public threads and DMs, starts at the first service start after the opening. When the service starts for the home channel alone, that moment is forgotten, so what was written in the rest of the server while it was closed stays unread after it is opened again, also where a cursor is older.
3. **Live events wait.** While a place is being backfilled, live `MESSAGE_CREATE` events for it are buffered and merged in ID order afterwards, so a live event cannot move the cursor past unread history. Each place is settled by itself: a place that is gone (404) loses its cursor, one that is refused is reported and skipped, and a temporary failure is retried after 1 s doubling to 60 s while the other places go on. When the threads cannot be listed, the channel, the threads meolli already knows and every place with a waiting live message are still read. No listing contains DMs, so meolli opens the DM channel of each allowed person to find its ID. A person whose channel is refused is skipped, and a temporary failure is retried without holding back the others. Recovery ends only when no live message waits for its place to be read.
4. **Archived threads.** Threads archived during the gap are not in `GUILD_CREATE`; meolli lists them with `GET /channels/{id}/threads/archived/public` (resources/channel.mdx:804) for each served channel with threads, and with `/private` for text channels of a server served as a whole (or, where the bot may not manage threads, `GET /channels/{id}/users/@me/threads/archived/private` for those it is a member of, resources/channel.mdx:851), paging with `before` while the response says `has_more`, back to the oldest cursor it holds, and backfills those it serves. A channel whose list Discord refuses does not hold back the others.
5. **Unreadable history.** Without `READ_MESSAGE_HISTORY` Discord returns an empty list instead of an error (resources/message.mdx:937-939). meolli checks its permissions in each served place at startup and again before each backfill, and suspends a place where it lacks the permission, reporting it instead of silently skipping messages.

Interactions in the gap cannot be recovered: their tokens expired after 3 seconds (interactions/receiving-and-responding.mdx:352), and the person sees Discord's "interaction failed" and clicks again.

## Events consumed

| Event | Use |
|---|---|
| `MESSAGE_CREATE` | A person's message in a served channel, thread or DM. Ignored: the bot's own messages (`author.id` equals the bot ID; the echoed `nonce` confirms a send), other bots, webhook messages (`webhook_id` set), and people not on the allow list. Without `MESSAGE_CONTENT`, `content` and `attachments` would be empty except in DMs and mentions (resources/message.mdx:21-23; events/gateway.mdx:497-501). |
| `INTERACTION_CREATE` | Component clicks and modal submits on surface messages. |
| `MESSAGE_DELETE` | Deletion of a surface message by a person: the surface is treated as deleted ([renderer.md](renderer.md#message-lifecycle)). |
| `GUILD_CREATE` | Initial list of active threads (`threads`). |
| `THREAD_CREATE`, `THREAD_UPDATE`, `THREAD_DELETE`, `THREAD_LIST_SYNC` | Track threads meolli serves, including archive state. A deleted thread takes the surfaces shown in it along, and a web view that is open on one of them ends. The same happens when reading history finds that the thread is gone. |
| `MESSAGE_UPDATE` | Ignored in the first version: edits to a person's message are not re-sent to the agent. |

## Supported places

| Place | First version | Notes |
|---|---|---|
| Home channel | Yes | The one configured text channel. |
| Public thread in the home channel | Yes | Sending needs `SEND_MESSAGES_IN_THREADS`; `SEND_MESSAGES` has no effect in threads (topics/threads.mdx:75-77). |
| DM with the bot | Yes, inbound and outbound | DM content arrives even without `MESSAGE_CONTENT` (events/gateway.mdx:497-501). Outbound DMs open the channel with `POST /users/@me/channels`. |
| Other text and announcement channels | With the whole server | A message starts a thread, as in the home channel. |
| Private thread | With the whole server | Those Discord shows to the bot: by membership or `MANAGE_THREADS` (topics/threads.mdx:79, 166). |
| Forum and media channels | With the whole server | Each post is a thread. meolli opens none itself, because messages cannot be posted directly (topics/threads.mdx:209-228). |
| Chat of a voice or stage channel | With the whole server | Answered in place, because it has no threads. |
| Voice and stage calls | No | Stage 6 of the [roadmap](../roadmap.md). |

**The whole server** is served after `meolli discord setup --whole-server`, never by itself. A place then belongs to meolli when its `guild_id` is the configured guild. The channel a place belongs to is looked up once, because a thread does not change its parent and a channel does not change its guild. The home channel remains the place for meolli's own notices and for rooms opened without a channel.

Which conversation maps to which channel or thread, and how a new conversation gets a thread, is decided with the pager mapping in [relay-peer.md](../pager/relay-peer.md).

## Access control

- An allow list of Discord user IDs, from configuration. Messages from anyone else are ignored.
- An interaction from someone not on the list is answered with an ephemeral notice and changes nothing.
- The allow list is checked on the interaction's `member.user` or `user` (interactions/receiving-and-responding.mdx:24-47), never on the message author.
- **Who can read is separate from who can act.** The allow list controls whose messages and clicks count; it does not hide anything. A public thread is visible to everyone who can view its parent channel (topics/threads.mdx:44-46), so a home channel served alone must be private. At startup, and again on every `CHANNEL_UPDATE` for a served channel, meolli reads the channel (`GET /channels/{id}`) and requires that its `permission_overwrites` (resources/channel.mdx:22) deny `VIEW_CHANNEL` to `@everyone` and allow it to no role, and to no member other than the allowed users and the bot. Members with `ADMINISTRATOR` and the guild owner bypass overwrites (topics/permissions.mdx:46, 147-153); they are treated as trusted only when listed in the configuration; a role holding `ADMINISTRATOR`, except the bot's own, which nobody else can hold, or an unlisted guild owner, suspends every served channel until the configuration is updated. The check is repeated on `GUILD_ROLE_UPDATE` (the `GUILDS` intent delivers role and channel events). Changes to which roles a member holds are not visible without the privileged `GUILD_MEMBERS` intent, so the owner keeps role assignments in the guild stable; this is a stated first-version limit. A channel that fails the check, or cannot be read, is suspended: meolli stops posting there and reports it. Interactions use the last verdict, because the check does not fit into their deadline; a `CHANNEL_UPDATE`, a `GUILD_ROLE_UPDATE` or the `READY` of a new session, which does not repeat missed changes, discards the verdict at once, and until the next check succeeds they are answered with an ephemeral notice. Every send runs the check itself. DMs need no check.
- **In a server served as a whole**, Discord's own channel permissions decide who can read, and meolli suspends nothing because of them: the owner opened the server knowingly, and setup says that whoever can read a channel can read what sessions write there. The allow list decides whose messages, clicks and submits count, there as everywhere. A channel a session creates gets the home channel's permission overwrites unless `--everyone` is given.
- **What Discord writes in a person's name**, such as the notice that they pinned a message or started a thread, is no message: only the types `DEFAULT` and `REPLY` count (resources/message.mdx).
- **Who can post.** Every local pager session is a trusted sender: any session may post to `home`, `dm` or a served `c<id>`. A [room](../pager/relay-peer.md#rooms) accepts posts only from its members. As with opening a room, the session checks the user's request before joining.

## Interaction responses

Every interaction is answered over HTTP with `POST /interactions/{id}/{token}/callback` within 3 seconds (interactions/receiving-and-responding.mdx:333, 352, 442-453). Interactions are deduplicated by `id`, because answering twice fails with 40060 (topics/opcodes-and-status-codes.mdx:253).

### Recording before answering

A callback tells the person their click worked, so whatever the click causes must already be recorded. Each interaction moves through stored states:

1. **pending:** the interaction ID, the data-model writes it will make, and the action record it will send (if any) are stored. The serialized action body is sized first; if it would exceed the 60 KiB action budget ([renderer.md](renderer.md#size-budgets)), which keeps it under pager's 64 KiB limit, the interaction is answered with an ephemeral "input too large" notice and nothing is written.
2. **sending:** recorded immediately before the callback request goes out. A 429 whose `retry_after` would pass the 3-second deadline is not retried, and the entry returns to pending as never sent.
3. **released:** on success, on 40060 "already acknowledged" (an earlier attempt succeeded), or on an unknown outcome (the connection failed after the request was sent), the writes are committed and the action record goes to pager.
4. **discarded:** on 10062 "unknown interaction" (the token expired), the writes and action are dropped; the person saw "interaction failed" and clicks again.

After a restart the same rules apply to what is stored: an entry in **sending** is released, because the request may have reached Discord and an acknowledged click must not be lost; an entry still **pending** was never sent and is discarded once its 3 seconds have passed. The one residual case is an unknown outcome that Discord did not in fact accept: the person may see "interaction failed" while the agent still receives the action.

The stage 3 [manual tier](live.md) exercises the private test channel's post, edit and retirement operations.

## REST endpoints

| Endpoint | Use |
|---|---|
| `GET /gateway/bot` | Gateway URL and Identify budget. |
| `POST /channels/{id}/messages` | Post a surface or text message (`flags` with `IS_COMPONENTS_V2`, `allowed_mentions` with empty `parse`, `nonce` and `enforce_nonce`, and the send marker below). |
| `GET` and `POST /channels/{id}/webhooks` | Find or create the one webhook in each channel that posts under the sessions' names ([Who speaks](#who-speaks); resources/webhook.mdx:120-147). |
| `POST /webhooks/{webhook_id}/{token}` and `PATCH .../messages/{id}` | Post and edit a session's messages, with `wait=true` and the `thread_id` (resources/webhook.mdx:206-260, 300-347). |
| `GET /applications/@me`, `GET /applications/{id}/emojis` | Find the sessions' avatars (resources/emoji.mdx:176-201). |
| `PUT /channels/{id}/thread-members/{user}` | Make the owner follow a new room, so that Discord shows and announces it (resources/channel.mdx:751-754). |
| `DELETE /channels/{id}/messages/{id}` | Remove the card of a room whose thread Discord refused. |
| Interaction callbacks of types 4 and 7 | Carry `allowed_mentions` with empty `parse` in their message data; types 6 and 9 carry no message data and no mention settings (interactions/receiving-and-responding.mdx:287-323). |
| `PATCH /channels/{id}/messages/{id}` | Edit a surface message. Only the bot can edit its messages; `IS_COMPONENTS_V2` can be set but never removed, which matches meolli never turning a surface back into plain text (resources/message.mdx:163, 1217, 1241). Every edit carries `allowed_mentions` with empty `parse`, because an edit without it re-parses mentions with the defaults (resources/message.mdx:1219). |
| The posts and edits above with files | The same JSON as the `payload_json` part of a `multipart/form-data` request, with a `files[n]` part for each upload and `attachments` naming what the message holds afterwards ([renderer.md](renderer.md#files); reference.mdx, Uploading Files). The time allowed is 15 seconds and 8 more for each MiB. |
| `GET /channels/{id}` | Startup check of the home channel's `permission_overwrites`; the guild and parent of a place; the name of a channel for [routing](../pager/relay-peer.md#conversations-and-agent-routing). |
| `GET` and `POST /guilds/{id}/channels` | Find a server's channels, and create one when a session's user asked for it (resources/guild.mdx:893-935). |
| `GET /channels/{id}/threads/archived/public` | Find served threads archived during a gap. |
| `PUT` and `DELETE /channels/{id}/messages/{id}/reactions/{emoji}/@me` | Reply-state reactions on a person's message ([relay-peer.md](../pager/relay-peer.md#waiting-for-a-reply); resources/message.mdx:1162). |
| `GET /channels/{id}/messages` | Fill gaps and find a message after an interrupted send. |
| `POST /channels/{id}/messages/{id}/threads` | Start a public thread from a person's message (resources/channel.mdx:649-667). |
| `POST /channels/{id}/threads` | Start a thread without a message; `type` must be 11 explicitly because the default is a private thread (resources/channel.mdx:669-689). |
| `GET /users/@me/guilds` | Setup only: find the server when the bot is in one (resources/user.mdx:275). |
| `PATCH /applications/@me` | Setup only: turn on the limited Message Content Intent. Only the limited intent flags can be changed this way (resources/application.mdx:281). |
| `PATCH /users/@me`, `/applications/@me`, `/channels/{id}` and, for a server of its own, `/guilds/{id}`; `POST /applications/{id}/emojis`; `PATCH /webhooks/{webhook_id}/{token}` | Setup only: fill in names, pictures, texts and avatars that are missing (resources/user.mdx:256-272; resources/application.mdx:253-279; resources/channel.mdx; resources/guild.mdx; resources/emoji.mdx:208-227). |
| `GET /channels/{id}/messages/pins`, `PUT .../pins/{message_id}` | Setup only: keep one guide pinned, found among the pins or the latest 100 messages by its author and its first component's ID 2147483647 (resources/message.mdx:1277-1312). |
| `POST /users/@me/channels` | Open the DM channel with an allowed person, to post there or to read what was written during a gap. |
| `POST /interactions/{id}/{token}/callback` | Interaction responses. |
| `POST /webhooks/{application_id}/{token}` | Ephemeral follow-up messages carrying the rest of a stale-form notice when the submitted values pass 4000 characters ([renderer.md](renderer.md#stale-interactions); interactions/receiving-and-responding.mdx:420-478). |

Not used in the first version: other follow-up uses, edits of the original interaction response, slash commands, files in an interaction response.

### Requests of sessions

In a server served as a whole, `meolli discord api` sends a session's own request with the bot's token, without showing it. The server is the limit, not a list of operations. These checks keep an ordinary request, and a mistake in one, inside the server; they rest on how Discord names its fields, not on a contract for each route:

- The path is below `/guilds/{the served guild}`, `/channels/{id}`, `/webhooks/{id}` or `/stage-instances`. A path that could mean another one, for example with `..` or an escaped ASCII character, is refused. The first slash may be left out, because Git Bash on Windows rewrites arguments that start with one.
- Every channel and webhook in the path, and every field of the body that ends in `guild_id`, `channel_id` or is `parent_id`, is looked up first and has to be in the guild.
- Following an announcement channel and publishing a message from one are refused, because both reach other servers (resources/channel.mdx:609; resources/message.mdx). So is deleting the home channel.
- Tokens, and webhook addresses that contain them, are removed from the answer.
- When the answer to a change is lost, the error says that the change may have been made. Nothing is repeated.

`meolli discord channel` creates a channel once: one session at a time, after looking for the name, with the attempt stored before the request. After a lost answer it looks again, also after a restart, and creates a second time only with `--retry`. Several channels of the same name and kind are listed instead of one being chosen.

## Rate limits

- Limits come from response headers (`X-RateLimit-Limit`, `-Remaining`, `-Reset-After`, `-Bucket`, and on 429 `-Global` and `-Scope`), tracked per bucket and per top-level resource (channel, guild or webhook); nothing is hard-coded (topics/rate-limits.mdx:11-45).
- A 429 waits `retry_after` before retrying; the global limit is 50 requests per second (topics/rate-limits.mdx:49-59, 122).
- Requests that fail with 401, 403 or 429 count toward 10,000 per 10 minutes per IP before Cloudflare blocks it (topics/rate-limits.mdx:130-142). meolli stops retrying a request that keeps failing with 401 or 403 and reports it. Only an edit of [the work board](../pager/relay-peer.md#the-work-board) goes on, at most once a minute.
- Edits to one surface are coalesced: while an edit for a surface is in flight or waiting on a limit, later states replace the pending one, so only the newest state is sent.
- Messages older than an hour have a separate edit budget (error 30046, topics/opcodes-and-status-codes.mdx:228). On 30046 meolli keeps the newest state pending and retries with backoff.
- Editing in an archived thread fails (topics/threads.mdx:59; error 50083). Posting a message unarchives an unlocked thread; meolli unarchives a served thread before editing a surface in it, which takes `SEND_MESSAGES_IN_THREADS` (topics/threads.mdx:121).

## Who speaks

What a session writes appears under its pager alias with an avatar; what meolli itself says appears under the bot. Discord allows this per message through a webhook (`username`, `avatar_url`), and a webhook that belongs to the bot's application may carry every component (resources/webhook.mdx:232-252).

- **One webhook** in each channel serves all sessions and the channel's threads. meolli finds it by its creator, creates it when it is missing, and looks again after a request through it failed, because a person can delete it or move it to another channel. Its token grants posting in the channel to anyone who has it, so meolli reads it from Discord at each start and neither stores nor logs it.
- **The avatar** is one of the application's emojis, chosen by the alias, because Discord takes an avatar only as an address and an emoji's address does not expire. Without the emojis the webhook's own avatar shows.
- **The bot speaks instead** in DMs, without the `MANAGE_WEBHOOKS` permission, and whenever Discord refuses the webhook or the name. The stored send records who posted, because only the author can edit a message.
- **meolli's own remarks** that need no action, such as who receives a conversation, are small text (`-#`). What a person has to know, such as a message that nobody received, has the normal size.

## Idempotent sends

A send can be interrupted after Discord created the message but before meolli recorded it. Every outbound message therefore carries a **send marker**: a nonzero 31-bit integer taken from a persisted counter that is never reused, stored with the send before the request, and placed as the `id` of the message's first component. A component `id` is any 32-bit integer unique within the message, and `0` is treated as empty and replaced (components/reference.mdx:69-79), hence nonzero. The marker stays the first component's `id` through every later edit and the retirement edit, so it always identifies the message. Text-only messages are sent as one Text Display for the same reason ([relay-peer.md](../pager/relay-peer.md#records-meolli-reads-pager-to-discord)).

The time of the first create request is stored before the request and cleared again when Discord turned it down, so meolli knows which sends may exist.

When a stored send has no recorded result:

- **No request can have reached Discord:** post it, however long ago it was stored. An outage delays a send and never drops it.
- **Within a minute of the start of the first request:** resend with the same `nonce` and `enforce_nonce: true`; Discord returns the existing message instead of creating a second one (resources/message.mdx:1120, 1131). The window is documented only as "the past few minutes".
- **Sent through the webhook:** never resend, because a webhook has no nonce. Search as below, for 3 seconds after the answer was lost, in case the message appears late.
- **Later:** search the channel's history from the moment of the send: page forward with `after` set to a snowflake generated from the send's timestamp (`(timestamp_ms - 1420070400000) << 22`, `developers/reference.mdx:167-176`) up to the newest message, for a message of the bot, or of the webhook if the send went through it, whose first component `id` equals the marker. If found, adopt it. The same search follows when Discord refuses a request made after one without an answer.
- **Not found, or history unreadable:** meolli does not resend. A missing marker does not prove the send failed (a person may have deleted the message), and resending could duplicate it. The send is marked **uncertain** and the sender receives an error saying the message may or may not have been posted. A duplicate is never created silently. A surface given up this way ends together with that error and the end of its send, in one transaction, so a restart cannot post it.

## Permissions

The bot is invited with: `VIEW_CHANNEL`, `SEND_MESSAGES`, `SEND_MESSAGES_IN_THREADS`, `READ_MESSAGE_HISTORY`, `CREATE_PUBLIC_THREADS`, `ADD_REACTIONS` for the reply-state reactions in [relay-peer.md](../pager/relay-peer.md#waiting-for-a-reply), `MANAGE_WEBHOOKS` for [the sessions' names](#who-speaks), `PIN_MESSAGES` for the guide, `ATTACH_FILES` for [the files sessions show](renderer.md#files), `MANAGE_THREADS` and `MANAGE_MESSAGES`, and `MANAGE_CHANNELS` and `MANAGE_ROLES` to create the private channel (topics/permissions.mdx:49-93). `MANAGE_GUILD` is requested only for a server that the owner calls meolli's own. For a server served as a whole, setup offers `ADMINISTRATOR`, because a channel closed to others is otherwise closed to the bot too (topics/permissions.mdx:46); it works without. A leaked token would do more harm with each of them, so the token stays in a file that only its owner can read. A locked thread is reported instead of unlocked. A home channel served alone must also be private ([Access control](#access-control)).

## Round trips (Discord side)

The pager side of each round trip (relay records, ack timing, resends) is in [relay-peer.md](../pager/relay-peer.md). Correlation keys used here:

- a person's message: its Discord message ID;
- a surface: its surface ID, mapped to the Discord channel and message ID;
- an interaction: its `custom_id` token, mapped to surface, component and template instance ([renderer.md](renderer.md#conversion-rules)), plus the interaction `id` for deduplication.

### 1. A person writes a message

1. `MESSAGE_CREATE` arrives in a served channel, thread or DM (intents `GUILD_MESSAGES` or `DIRECT_MESSAGES`, content through `MESSAGE_CONTENT`). During a backfill of that place it is buffered first ([Filling gaps](#filling-gaps)).
2. meolli checks the author against the allow list and drops bots, webhooks and its own echoes.
3. It stores the pager record for the message (text and attachment URLs), then advances the place's cursor ([relay-peer.md](../pager/relay-peer.md#records-meolli-writes-discord-to-pager)).
4. No Discord response is required. A reply later arrives as a plain message or as a surface in the same channel or thread.

### 2. An agent shows a surface

1. The core accepts `createSurface` (and possibly later messages) from the surface's owner, and the surface first has a root.
2. The renderer builds the message; meolli stores the send (nonce, marker) and posts it under the session's name with `IS_COMPONENTS_V2` and empty `allowed_mentions.parse`.
3. Discord answers with the message ID, which is stored with the surface; the `MESSAGE_CREATE` echo is ignored.
4. Later `updateComponents` and `updateDataModel` edit the same message (coalesced, newest state wins, render revision incremented). `deleteSurface` edits it once more with controls disabled ([renderer.md](renderer.md#message-lifecycle)).
5. A click on a control of a deleted surface gets the ephemeral "screen has ended" notice and nothing else; a click on an older render gets the current render ([renderer.md](renderer.md#stale-interactions)).

### 3. A person clicks a button

1. `INTERACTION_CREATE` (type 3, `component_type` 2) arrives with `custom_id`.
2. meolli deduplicates by interaction `id`, checks the clicker against the allow list, resolves the `custom_id` token and compares its render revision with the current one.
3. The core builds the `action` with context resolved now; meolli stores it as pending ([Recording before answering](#recording-before-answering)).
4. Answers within 3 seconds with callback type 6, then releases the action to the pager side.

### 4. A person submits a modal

1. The click on the `Modal.trigger` button arrives as type 3; meolli answers with callback type 9 and the resolved modal (title, content, a `custom_id` bound to the surface revision, the opener and the source message), within 3 seconds and without asking the agent.
2. The submit arrives as `INTERACTION_CREATE` type 5 with `data.components` (each `Label` wrapping its input's value).
3. If the form changed since the modal opened, the submitter is not the opener, or the modal expired, nothing is written and the person gets the ephemeral notice with their values ([renderer.md](renderer.md#stale-interactions)).
4. Otherwise meolli stores the writes and the `Modal.action` (context resolved after the writes) as pending, answers with callback type 7 and the new message, then commits the writes and releases the action to the pager side.

### 5. A person uploads a file in a modal

1. As in round trip 4; the `FileUpload` response carries attachment IDs in `values` and their details in `data.resolved.attachments`. IDs missing from `resolved.attachments` reject the submit.
2. meolli writes `{id, filename, url, contentType, size}` for each attachment to the bound path (`contentType` null when absent), re-renders and answers with callback type 7.
3. The catalog guarantees the files reach the agent: the bound path is read by `Modal.action` context or the surface sets `sendDataModel` ([catalog.md](catalog.md#slot-rules-and-discord-limits)). The action carries URLs, not bytes. Discord attachment CDN URLs are signed and expire (`developers/reference.mdx:414-434`); the agent fetches promptly, and if a URL has expired it asks the person to upload again.

## Hypotheses

The connection layer carries no planning hypothesis of its own. Its decisions support H2 (modals opened locally inside the 3-second window, recorded in [catalog.md](catalog.md#hypotheses)) and H8 (persisted state, decided in [relay-peer.md](../pager/relay-peer.md)).
