# pager relay peer scope

How meolli connects Discord to agent sessions through pager. meolli registers as a pager peer named `discord` and speaks pager's documented relay contract, so Discord looks to pager like another store. Facts are cited against the owner's pager source at commit `eaf9262` (2026-12-22) in its repository (cited as PR for `docs/reference.md`, and by file path for code).

## Summary

- **meolli is a virtual store.** pager sends mail addressed to `<name>@discord` out through `relay out`; meolli delivers it to Discord and answers with result lines through `relay ack`. Messages from Discord go to sessions as relay records that meolli writes and feeds to `relay in`.
- **Only the relay contract is used.** meolli does not depend on pager hooks, presence, automation or the database schema. It calls the same `pager` binary the hooks use (PR "The transport contract").
- **Addresses name places, not people.** A Discord-side name is a channel, thread or DM; a reply to it lands in the same place.
- **Exactly-once on both sides.** pager guarantees exactly-once import for a transport that may lose, repeat or cut lines (PR "The transport contract"); meolli adds crash-safe Discord sends so a resend never posts twice in the cases described below.

pager may be reworked before stage 5. This document then serves as meolli's requirement list for the rework, and its decisions are re-reviewed through [Updating the baseline](../README.md#updating-the-baseline).

## Peer setup

| Item | Value | Source |
|---|---|---|
| Peer name | `discord` | names are 1-32 characters of `a-z`, `0-9`, `-` (PR "Pairing two stores") |
| meolli store ID | 32 lowercase hex digits, generated once and persisted | `internal/deliver/peer.go:63-70` |
| Pairing | `pager peer add discord --store <meolli store ID>`; meolli reads pager's own ID with `pager relay id` | PR "Pairing two stores" |
| Link toward pager | a link ID meolli generates and persists, with sequence numbers from 1 and no gaps | `internal/relay/relay.go:399-470` |
| Protocol version | writes v1 records (hop 0, no extended metadata); reads v1 and v2 records; answers with `max_v` 2 | `internal/relay/relay.go:38`, 226-228 |

## Discord-side names

The name before `@discord` must be non-empty, contain no `@`, and be at most 128 bytes; pager checks nothing else on the sending side (`internal/deliver/address.go:63`, `internal/deliver/hop.go:125`).

| Name | Meaning |
|---|---|
| `c<snowflake>` | A served channel, thread or DM channel, by Discord ID. Replies to a person's message use this form. |
| `dm` | The DM channel with the owner (the first allowed user), opened on demand. |
| `home` | The configured default channel. |
| `user` | The conversation where the owner last wrote, whichever session they wrote to, so that a question finds them where they are. It is `home` when there is none, when meolli cannot reach it, or when its channel lets anyone see it who cannot see the home channel. Until a press names the place, a card sent this way cannot be updated once the owner has moved on. |
| `away` | The sender's own room, opened when it has none ([Rooms](#rooms)). |
| `away-c<snowflake>` | In a text or announcement channel, open the sender's room. For an open room's thread ID, join that room. A room that is open in another channel stays the sender's room, and the mail is refused with its address. A room whose channel is no longer served closes. |
| `back-c<snowflake>` | Leave this room after the message. The last departure closes it. |

Any other name is answered with a `rejected` result, which pager turns into a bounce to the sending session (PR "What crosses, and what is capped").

## Conversations and agent routing

- **A person's message in the home channel**, or in any other text or announcement channel of a [server served as a whole](../discord/connection.md#supported-places), starts a public thread from that message, named after its first line; the thread is the conversation from then on. A message already in a served thread, forum post or DM, or in the chat of a voice channel, stays where it is. Who can read along is decided in [connection.md](../discord/connection.md#access-control).
- **The relay `from` is the place**, `c<thread or channel ID>`, so the receiving session sees `relayed from peer discord — reply to c123@discord` and its reply lands in the same thread (`internal/deliver/display.go:72-76`). The person's display name goes in `label`, which is display only.
- **Which session receives a person's message** (the relay `to`, a local pager alias) is chosen from the sessions `pager who` lists, in this order:
  1. the session that posted the message being answered, looked up by place and message ID. Without such a reply, the listed sessions addressed with `@name` anywhere in the text;
  2. the session bound to the thread, unless it has ended;
  3. in a server served as a whole, the running session that the channel is named after: by its alias, or else by the name of its project's directory. Case, spaces and punctuation do not matter, because Discord changes them in channel names. Among several sessions in that project it is the one a person wrote to last, or else the one active last;
  4. the session a person wrote to last, if it still runs;
  5. the running session that was active last.

  In cases 3 to 5 meolli binds the thread to the session and names it and its project in the thread. When it takes over from an ended session, the notice adds that it has not seen the earlier messages. `pager who` shows only the newest alias of a session, so a renamed session leaves its threads too; the notice then says that pager no longer lists the old name. Afterwards the thread is bound to the alias that last sent text into it, among those a person has written to there. A session that only came by, as with a question to `user` and its result, leaves the thread to the one the person talks with while that one runs. A reply to its post still reaches it, in a room for as long as its card there is live. In a DM the last session to write receives the next message. This binding routes people's messages only; it never decides where a surface's actions go. There is no list of sessions to maintain: a session takes part as long as pager lists it under an alias.
- **Whether a session runs** follows pager's own rule (`internal/presence/presence.go:32-47`): a Claude Code session by its host process, a Codex session by its loaded thread. pager cannot prove that a Codex session has ended, so a thread keeps such a session until pager stops listing it, 12 hours after its last activity.
- **A person's own inbox** (`pager attach --tool human`, listed with the tool `human`) is no session: no agent reads it, so meolli never picks it.
- **Addressing.** A reply to a post by meolli uses its recorded session, including for a surface or any part of a long message. A forward is not a reply. For `@name`, repeat the sign for each name. It begins the text or follows whitespace, an opening bracket, a comma, a middle dot (`·`) or `*`. A Korean ending can follow the longest matching alias in the roster or room. Email addresses, links, code between backticks, package scopes such as `@types/node`, Discord mentions like `<@123>`, bare names and `name:` are ordinary text. Outside a room, unknown names do not select a session.
- **Everyone in a thread.** `@all` or `@전체` from the owner reaches every session that takes part in a conversation outside a room, such as a thread or a DM: it posted there, or a person's message there went to it, and pager does not call it ended. Sessions named in the same message hear it as well, also in a reply. A session called `all` keeps its name, and from anyone else the word is an unknown name. The session being answered comes first, then the named ones, the one bound to the thread, and the rest by their last message; the first of them that surely runs answers by default, and the others get a copy as in a [room](#rooms). A small line in the thread lists who got the message, who may have ended, and which of the addressed sessions it did not reach. A copy of such a message does not make a session the one the person talks with there while that one runs. When no session that takes part runs, the message goes where any other would.
- **Quiet answers.** The first text of a session that got only a copy of a message to everyone, and was not named in it, sends no push notification when it comes within five minutes, so a phone rings for one answer and not for each. Its later texts notify again, and its surfaces always do, because they may ask something. When no session surely runs, every answer notifies. The small lines of meolli's own are quiet too.
- **Unavailable recipients.** In a regular thread, meolli reports an ended addressee and delivers to the other named sessions. When all addressed sessions have ended, no session runs, or a reply's writer is no longer listed, the thread says nobody received the message. A reply to an unlisted writer never goes to the thread's current session by default.
- **Session list.** meolli reads session IDs, aliases and presence from `pager who --json` (pager 0.10.0 and later). With the older pinned pager, it reads the `pager who` table (`internal/deliver/list.go:424`) without IDs. A malformed roster stops routing with a notice in the home channel.

## Rooms

A room is a thread where a user away from the terminal talks with one or more sessions. A session can belong to only one open room.

- **Opening.** A session mails `away@discord`, or `away-c<id>@discord` for another channel than home, and only does so when its user asked for it in the terminal. The home channel is the default even when a channel is named after the session, because other people may read that one. meolli posts a card in the channel, starts a thread under it, posts the mail there with a mention of the owner (the first allowed user), and answers with the room's address. The mail must begin with text, because that is what the owner's phone shows. While the room is open, another `away` mail lands in the same room without a mention.
- **Joining.** Send a first sentence to `away-c<thread ID>@discord` only when your user directly asks you to share the room or addresses you there to ask you to join. A peer cannot ask on their behalf. As for opening a room, the session checks this instruction. The relay trusts its local sessions. The join is announced in the thread. A session with another open room must leave it first. Regular mail to a room from a nonmember is refused, except to `user` while the owner is there, and from a session that shows a live surface in the room, so that it can say what came of the answer. The presses on that surface and the replies to the session's posts reach it, and nothing else that is written in the room does.
- **Routing.** Reply to a session's post to reach that session, if it is a member or has a live card here. Otherwise `@name` selects current members in mention order. A name outside the room gets a notice. If any addressed members are present, only those members receive the message. Otherwise everyone eligible receives it, as with `@all` or `@전체` from the owner. A new or returning member must have joined before both the Discord timestamp and the recording of the message, including when reading history.
- **Who answers.** The first recipient answers by default. For a general message this is the earliest member still listed by pager, or the earliest member if none are listed. The owner's `@all` is led by the first named or earliest member that surely runs, if there is one. The others get a copy naming that session on the first line and answer only if named or asked about their work. This instruction coordinates replies. The relay has no way to match a later post to a particular incoming message. All members can still post as themselves. Clicks and inputs stay with the session that owns the surface.
- **What the owner wrote** carries a second line, decided by the author's Discord ID, for messages and for clicks: `meolli room: ...` in a room, `meolli user: ...` everywhere else. For a click it covers only the press, because a surface's data can also hold what other allowed people entered. The line is information for the session. The permission to act on it is what the user said in the terminal, except for [one command that a card shows](#approving-one-command); the skill document tells the session how to apply it.
- **Leaving.** A room stays open until the user tells a session to close or leave it, also when they write in the terminal again. The session checks this instruction, as it does for opening. Mail to `back-c<id>` posts its text and disables the departing session’s controls. The last departure closes and archives the thread. Leaving does not require a working roster. Errors in a farewell still go to the sender without a user marker. The address names the room, so a late goodbye to an earlier room cannot close the current one.
- **A closed room stays closed.** meolli keeps it on record and says so on its card, except when a person deleted the thread, which leaves the card as it was. Later mail from the session is refused without waking the thread, a message that could not be delivered is reported in the home channel, and a person who writes there is told that nobody received it.
- **A session that has ended** leaves on the next message. When none remain, the room closes and the person is told. An unknown or missing presence does not end membership.
- **Renames.** When the same session joins under a new alias, a matching pager session ID replaces its old alias in place. No second membership is created. Older rooms and table-only rosters can lack IDs. Relay records themselves still identify senders by alias, so alias reassignment cannot be authenticated from a record alone ([requests.md](requests.md)).

## Approving one command

A command that cannot be undone needs the owner's approval, and the owner may be away from the terminal. `meolli approve <address> --target <what it changes> --note <what is lost>` reads the command from standard input and mails a card that shows it in a code block, with the target, the folder and a button for yes and one for no. The language follows the note. The address `user@discord` brings the card to the conversation where the owner is, and the press names that place, so the result lands under the card.

- A hook that guards such commands can print the line to send when it refuses one, so that the card shows exactly what the hook will compare. A press from before the refusal does not count there. A session never runs a command only to see whether a hook refuses it: without a hook it would simply run.
- Both buttons carry the command, the target and the folder in their context, letter for letter as shown. The session, or a hook that guards the command, compares them with what is about to run.
- A press puts the answer in the place of the buttons at once, so nobody can answer a card twice.
- The card then says what came of a yes. `meolli approve` prints an update that turns its first line into "it ran" or "it did not run", and the session sends that line together with its report. The owner may see nothing but that conversation, so the session also writes there when something stops the command.
- A yes counts for the session that asked, for that command, once. Only a press with the owner's second line counts; typed text and presses that another session tells of do not. Another allowed person's press uses up the card without that line, and the session has to ask again.
- A command, target or folder is refused when it holds characters that a person cannot see, blanks other than spaces, tabs and line breaks, or a gap that could push a part out of sight. So is a command that would end its code block. Otherwise the owner would approve something else than they see. Letters that look alike or run from right to left are shown as Discord shows them.

meolli does not run the command and cannot see whether it ran twice. Whoever takes over the owner's Discord account can approve, and a program that runs as the owner on this computer can write such mail itself. The owner accepted both risks instead of a signature on every answer. For the same reason nothing stops a session from sending a card of its own whose buttons carry another command than it shows.

## Session controls

Only the first allowed Discord user can operate session controls. The first text a session sends in a room adds a **View sessions** button once, including the next text in an existing room after upgrading. Tap that button or write `!status`. **Refresh** updates the same message, including its timestamp and controls. Opening another list in the conversation replaces the previous one with a short note. After an upgrade, refreshing any old page updates the last page in place and retires the others. The list is visible in the conversation, so use a DM or a private room for private work.

A room only includes members already present when the request was sent and whose recorded identity still matches. Rooms that only saved an alias can show its status. To stop one of those sessions, check the current alias with `!status` in a DM to the bot and send the request there. Elsewhere the scope is the local pager list.

- One message shows the total, working count and up to five sessions per page, working first. The summary lists up to 20 idle names and counts any remaining ones. **Show idle** jumps to the first page with idle sessions. **Hide idle** returns to the start. The controls use Korean until the owner clicks a button. Discord then supplies the language preference for this and future lists, with English for other locales. The project folder name and existing task title appear beside the tool and its state. The optional Gaebu board supplies the title of an accepted assignment, followed by the Codex session index or the Claude agent name as a fallback. Keep sensitive details out of titles. The service filters likely commands and secret values, and never fetches conversation items for this view.
- Codex activity comes from `pager who --json`. Active turns show elapsed minutes when the local App Server reports it. For Claude, `claude agents --json` supplies the current state. Available means the session is live but activity is unknown.
- If the buttons appear before Discord confirms a list update, meolli waits for that conversation’s update within the interaction deadline. If it is still pending, a private message asks you to try again. No action is queued on timeout.
- Tap **Stop** or **Ask to stop** and choose **Confirm stop** or **Cancel** in the private response. Each confirmation is single-use, tied to the owner, conversation and session, and expires 60 seconds after the list was prepared. Refreshing, changing the page, opening another list or restarting invalidates pending confirmations. Refresh to start over.
- `!stop @name` targets one live alias. This direct text command needs no button confirmation. A request at least 60 seconds old, a future timestamp or an ambiguous name cannot trigger a stop.
- For Codex on Unix, meolli asks the local App Server for the latest turn without its items. Only an active turn that started in an earlier second than the command can be interrupted. The service records the request as handled before calling `turn/interrupt` with both IDs, so a restart cannot replay it against a later turn. It reports success only after seeing that same turn interrupted. An unavailable socket or a timeout leaves the result unconfirmed. A command the turn already launched can continue running after the turn stops.
- For Claude, meolli forwards the request to the named session through pager. A running tool may finish before the session reads it. Wait for the session's reply.

These commands grant no additional permission. Use `@name` followed by the task to address an existing session.

## The work board

`!board` from the first allowed user posts one message with what waits for an answer on this computer and the open work of every Gaebu team: stuck, active and upcoming items with the session that has each, and what was finished in the last 24 hours. Titles appear as the team wrote them. The message is visible to everyone in the conversation.

- The first line says how many things wait for an answer and how much work is stuck, and that nothing waits when nothing does. The box is red while something waits, yellow while work is stuck or its records cannot be read, and grey otherwise.
- What waits stands right below: each question from Gaebu in full with its asker, each approval card nobody has answered, as a link to it, and each session with an open prompt in its terminal, team or not. A prompt in a terminal can only be answered there, because mail reaches the session after it. A session is named by its alias alone.
- Only what the tools report counts as waiting. `claude agents --json` names a Claude session that waits for permission or an answer, or a blocked background session. The local Codex App Server gives an active thread's `waitingOnApproval` or `waitingOnUserInput`. meolli looks every 10 seconds while there is a card. A change counts once two looks in a row find it, so a prompt that is answered at once does not touch the card. An approval counts while its session runs. When pager or Claude does not answer, or the App Server not for an active thread, the card lists the session states as unreadable and is never grey.
- The card corrects itself. While there is one, a child `gaebu board --since <token> --wait 60` answers as soon as the board changes, and meolli edits the message only when its text differs. The time of the last change stays when finished work only grows too old to be listed. This needs gaebu 0.13.0 or later; without it `!board` says so.
- There is one card at a time. Writing `!board` elsewhere moves it, and the earlier message says where the current one is. Deleting the message ends it. Closing its room ends it too, and the message then says so.
- The card survives a restart of meolli, because the messages that follow the work are in the store. If `gaebu` fails for a few seconds, or hangs for more than a minute, the title says that it is not updating, the box loses its grey, and the card follows again by itself. An edit that Discord does not take is tried again after one second, then ever more rarely up to once a minute.
- The last line has all counts again, zeros included, because a phone shows the end of a message first. Every section states its full count, and a team whose records Gaebu cannot read is named. Finished work of all teams comes last and takes only the room that open work leaves. When the rows pass the 4,000 characters of a message, or there are more than 5 finished ones, the section says how many it leaves out.

## Surface ownership

A surface belongs to the session that created it, not to the thread.

- **Surface key.** meolli keys a surface by (owner, place, surface ID). Two sessions, or one session in two threads, may use the same surface ID without colliding; agents never see the key.
- **Owner.** The `from` of the record whose `createSurface` was accepted, recorded once and never changed. Every session with an alias may own surfaces. pager exports the sender's current alias or, failing that, its session ID (`internal/relay/relay.go:248-263`), while an action can only be delivered to an alias (`internal/relay/relay.go:527-549`); a `from` that is a session ID therefore cannot own a surface, and its A2UI parts are rejected with a notice in the place (there is no address that would reach it).
- **Who may change it.** `updateComponents`, `updateDataModel` and `deleteSurface` are accepted only from records whose `from` equals the owner. From anyone else they produce an error to that sender saying which session owns the surface; nothing changes.
- **Where its events go.** Actions and errors for a surface are written with `to` set to the owner, whatever the thread is currently bound to.
- **No reply address.** A record without `from` (a send with no session has no reply address, `internal/relay/relay.go:248-251`) cannot own or change a surface: its A2UI parts are rejected and, since there is no one to tell, meolli posts a short notice in the place. Its text parts are still posted.
- **Owner gone.** If pager lists the owner as ended, or answers an action record with `rejected` because the alias no longer exists, meolli disables the surface's controls and tells the person in the thread that the session has ended, by its name.
- **Alias reassignment (first-version constraint).** pager lets an alias move to another session (`pager claim`). meolli cannot see this through the relay contract, so a surface's events then reach the new holder of the alias, which also passes the ownership check. An alias with open surfaces is therefore operated as non-reassignable: the owner does not claim it for another session. A stable session identifier in relay records, which would make this enforceable, is listed in [requests.md](requests.md).

## Records meolli writes (Discord to pager)

Each person's message, action and error becomes one record:

| Field | Value |
|---|---|
| `v`, `kind` | `1`, `msg` |
| `link` | meolli's store ID, its link ID, the next sequence number |
| `origin` | meolli's store ID and a meolli-assigned positive ID, unique and never reused |
| `dst_store` | pager's store ID |
| `to` | the chosen alias (person's message) or the surface owner (action, error) |
| `from` | the place name `c<id>` |
| `label` | the person's display name and `(Discord)` |
| `hop` | `0` |
| `body` | the formats in [agent.md](../a2ui/agent.md#text-formats-sent-to-the-session); at most 64 KiB (`internal/deliver/hop.go:56`) |

**Read truncated messages in full.** Pager can deliver the full message or a preview. When marked truncated, fetch the body with `msg_list(id=N)` or `pager show <id>` before acting. Older versions use `msg_list`. Act once per ID. Every body starts with a self-contained summary line of at most 200 characters ([agent.md](../a2ui/agent.md#text-formats-sent-to-the-session)).

The record is stored before it is sent. meolli runs `relay in --peer discord`, feeds pending records in sequence order, and reads one result line per record. Each result line is checked before use: `kind` is `result`, `store` is pager's store ID, and `link` and `origin_id` match a pending record; any other line stops the round as a protocol problem.

| Result | meolli does |
|---|---|
| `imported`, `duplicate` | Marks the record done. |
| `rejected` | Marks it done and tells the person in Discord why (unknown alias with live names, oversized body); for an action to a missing owner, see [Surface ownership](#surface-ownership). |
| `deferred` | Keeps it and the records after it; retries after `retry_after_ms`, otherwise after a backoff of 1 s doubling to 60 s. |
| `refused` | Stops the relay and reports a configuration problem (wrong store, unknown link, unsupported version) in the log and once in the home channel; a person must fix pairing. |

Exit codes follow PR "The transport contract": 1 and 3 retry later with the same backoff, 2 stops and reports.

## Records meolli reads (pager to Discord)

### Relay loop

1. Run `relay out --peer discord`. Only complete lines are used; a line cut off by the end of the stream is ignored and the round is retried, as the contract treats a cut line as having no effect (PR "The transport contract").
2. Validate each record: `kind` is `msg`, `dst_store` is meolli's store ID, `link.store` is pager's store ID, `origin.store` equals `link.store`, `origin.id` is positive, and `v` is 1 or 2. A record with a higher `v` is answered `refused` with the reason "unsupported version", and the loop stops and reports, as the contract requires for a version the receiver cannot read. v2 metadata fields (`task`, `event_kind`, `activity`, `progress`, `event_id`) are accepted; `activity` and `progress` may be shown on the conversation, the others are ignored. Any other invalid record is answered `refused` and stops the loop.
3. Check continuity per link: meolli stores, per link ID, the highest sequence it has answered with a final result. A record whose sequence is not the next one after that (a gap) stops the round and is retried later; an already answered sequence is answered again with its stored result. Results for a link pager has since replaced by `peer rebind` are kept but no longer sent (PR "Peer lifecycle").
4. Process records strictly in sequence order. A record that cannot finish yet (a temporary Discord failure) stops the round; later records wait behind it so order is kept.
5. Answer finished records through `relay ack`.
6. Run `relay wait --peer discord`, with its standard input kept open, only after the final results of the round were applied and a fresh `relay out` returned no records; otherwise wait with the backoff above and run `relay out` again (PR "Waiting for mail").

### Processing one record

1. Split `body` into text and `<a2ui-json>` parts ([agent.md](../a2ui/agent.md#the-check-and-meolli-send)).
2. Handle the parts in order. Each part's work is journaled under (`origin.store`, `origin.id`, part index), not under link and sequence, because `pager peer rebind` renumbers pending mail on a new link while keeping its origin (PR "Peer lifecycle"). For a part, the core's state change, the Discord sends and error records it produces, and the mark that the part is done are committed in one local transaction, so a replay finds the part done and does nothing again.
   - **Text part:** posted as one or more Components V2 messages with one Text Display each (split above 4000 characters, at most 5 messages, [renderer.md](../discord/renderer.md#size-budgets)), carrying the send marker ([connection.md](../discord/connection.md#idempotent-sends)).
   - **A2UI block:** applied under [Surface ownership](#surface-ownership); the renderer posts or edits the surface message. A new surface is posted before the parts after it, also when the mail is tried again. An edit has no place among the messages, so it runs apart from the mail.
   - **Malformed part** (unclosed tag, unreadable JSON, a text part that needs more than 5 messages): not applied; produces a meolli error record to the sender naming the sender's pager message (`origin.id`) and the part, in the plain error format of [agent.md](../a2ui/agent.md#text-formats-sent-to-the-session) (it has no surface to report against).
   - **Rejected block** (core or Discord check): produces an A2UI `error` record to the sender. When the session sends malformed or rejected cards, the conversation gets one short [notice](../discord/renderer.md#what-readers-see-when-a-card-fails) for the mail, even if several blocks fail.
3. When every part is done (applied, posted, or failed with its error record stored) and every message this mail posts, texts and new surfaces alike, is confirmed, refused or marked uncertain, answer `imported`. An edit never decides the answer: its new state is stored with the part, and meolli retries it until Discord shows or refuses it. Mail is handled in one order for all sessions, so waiting for an edit would hold back everyone's mail.

A record is answered `rejected` only when its address cannot be used: an unknown Discord-side name, a place meolli does not serve, or a Discord refusal that retrying cannot fix (missing permission, locked thread). A temporary Discord failure (rate limit, outage, an archived thread being unarchived) leaves the record unanswered, so `relay out` offers it again (PR "The transport contract").

## Crash safety

| Interrupted at | On restart `relay out` offers the record again, and meolli |
|---|---|
| Before any part is done | Processes it normally. |
| Some parts done | Skips the parts journaled as done and continues with the next. |
| A Discord send stored without a result, within the nonce window ("the past few minutes") | Sent by the bot: resends with the same `nonce` and `enforce_nonce`; Discord returns the existing message (resources/message.mdx:1131 in the Discord source). |
| A Discord send stored without a result, after the nonce window or through the webhook | Searches the channel history from the send's time for its marker ([connection.md](../discord/connection.md#idempotent-sends)); adopts the message if found; otherwise marks the send uncertain (no resend, error to the sender), because a missing marker does not prove the send failed. |
| All parts done, `relay ack` not yet run | Answers `imported` without doing anything again. |
| After a Discord callback, before releasing the action | The pending interaction entry is released or discarded by the rules in [connection.md](../discord/connection.md#recording-before-answering). |

For records meolli writes, the stored record and its sequence number make a resend after a crash a `duplicate` at pager, never a second message (`internal/relay/relay.go:480-525`).

## Waiting for a reply

Only the first recipient drives reactions. All packets for one message are staged in one transaction, each with its own sequence, so a retry cannot send copies twice. The person sees the state of their message as reactions on it (`ADD_REACTIONS`, [connection.md](../discord/connection.md#permissions)):

| State | Reaction | When |
|---|---|---|
| Sent to the session | 📨 | `imported` |
| Seen by the session | 👀 | needs the delivery-status query in [requests.md](requests.md); omitted until then |
| Session active since | ✅ | the receiving alias sent anything to the place after the import; pager carries no reply correlation, so this means "the session posted in this conversation since", not "this message was answered" |
| Waiting long | ⏳ | no post from the receiving alias 10 minutes after the import |
| Not delivered | ❌ | `rejected`, with the reason posted in the thread |

Reactions are skipped in an archived thread until it is unarchived by meolli's next post there.

## Round trips (pager side)

These complete the Discord-side steps in [connection.md](../discord/connection.md#round-trips-discord-side).

### 1. A person writes a message

1. After the Discord checks, meolli chooses the alias, writes a record (`from: c<thread>`, `label: <name> (Discord)`, body: the person's-message format) and stores it, then advances the place's cursor.
2. `relay in` answers `imported`; meolli reacts 📨. The session is woken by pager and reads the full body with `msg_list` if it was truncated.
3. Resend: a crash before reading the result resends the same record, answered `duplicate`.
4. The session answers with `meolli send c<thread>@discord ...`.

### 2. An agent shows a surface

1. The session's body holds an `<a2ui-json>` block; `relay out` offers the record.
2. meolli applies the block under the session's ownership; the renderer posts or edits the message.
3. After Discord confirms, `relay ack` closes the record with `imported`.
4. Resend: per [Crash safety](#crash-safety); an edit is idempotent because the newest state is sent again.
5. A rejected block: an `error` record goes to the sender; the record itself is still `imported`.
6. Another session sending changes to the same surface ID in the same thread gets an ownership error; with a surface of its own, the IDs do not collide.

### 3. A person clicks a button

1. After the action is stored as pending and the callback (type 6) succeeds, meolli releases an action record addressed to the surface's owner, whatever alias the thread is bound to.
2. `relay in` answers `imported`. The session reads the action text and replies or updates the surface.

### 4. A person submits a modal

1. Opening the modal involves no pager traffic (callback type 9 from local state).
2. After the submit's callback (type 7), the action record to the owner carries the resolved context and, with `sendDataModel`, the data-model block.

### 5. A person uploads a file in a modal

1. As in round trip 4; the catalog guarantees the attachment URLs travel in the action context or the data-model block, never the bytes.

### Surface updates, deletes and old buttons

- Later updates from the owner edit the same message (round trip 2).
- A click on an older render gets the current render and produces no record; after `deleteSurface`, a click gets the "screen has ended" notice and produces no record.

## Hypotheses

### H8: meolli stores surface state, relay sequence and origin, the thread-to-alias map and reply-wait state

**Adopted, with additions.** Besides those four, meolli also persists:

- per inbound part, keyed by origin and part index, the work done and each send's nonce, marker, message ID or uncertain state ([Crash safety](#crash-safety));
- each surface's owner and render revision, and pending interactions ([connection.md](../discord/connection.md#recording-before-answering));
- the store ID, link ID and pending inbound records;
- each room's thread and opener, also after it closed, and its current members in joining order ([Rooms](#rooms));
- the `custom_id` table ([renderer.md](../discord/renderer.md#conversion-rules));
- the Gateway session for Resume and the last seen message per place for gap filling ([connection.md](../discord/connection.md#filling-gaps)).

Which storage engine holds them is a project setup decision.

Affected features: F-CORE-01 to F-CORE-04 (surface state that outlives a restart), F-CORE-23 and F-CORE-32 (actions and data models sent after a restart), F-AGT-57 and F-AGT-58 (action and error records).

Counter-evidence considered: pager already stores mail durably, so meolli could try to keep nothing. But pager knows nothing about Discord message IDs, surfaces or interaction tokens, and the relay contract leaves sequence numbering and resends to the sender (PR "The transport contract"), so a stateless meolli would either lose mail or post duplicates after a crash.

Affected: this document, [renderer.md](../discord/renderer.md), [connection.md](../discord/connection.md). Affected cases: no upstream A2UI case (pager is outside A2UI); covered by the stage 5 crash tests ([roadmap.md](../roadmap.md)).
