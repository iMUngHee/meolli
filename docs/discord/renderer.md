# Discord renderer scope

What meolli's Discord renderer implements: the A2UI renderer and adapter features it adopts, how a resolved surface becomes a Discord message, and the decisions [catalog.md](catalog.md) and [core.md](../a2ui/core.md) left to the renderer.

The renderer sits between the core and the Discord connection. It takes the resolved tree of a surface (F-CORE-45 in [core.md](../a2ui/core.md)), builds one Components V2 message from it, and hands the message to the [connection](connection.md). In the other direction it maps a Discord interaction to a node, writes input to the data model and asks the core for the action message.

The official adapter blueprint (`blueprints/modules/a2ui_framework_adapter.blueprint.md`, cited as AD) assumes a UI framework that keeps widgets alive and patches them. A Discord message is replaced as a whole on every edit and has no accessibility API, theme or custom elements, so many adapter features do not apply. The decisions below say which.

## Summary

- **One message per surface.** The renderer posts the message when the surface first has a root, edits that same message after every accepted change, and retires its controls when the surface is deleted.
- **Whole-message rendering.** Every edit rebuilds the full component list from the resolved tree. There is no per-node reconciliation.
- **Revision-bound interaction keys.** Each interactive node gets an opaque `custom_id` mapped to (surface, component, template instance, render revision) in persisted state. A click on a render older than the current one never runs an action; the person gets the current render instead (see [Stale interactions](#stale-interactions)).
- **Validation before commit.** The Discord check from [catalog.md](catalog.md#slot-rules-and-discord-limits) runs on the candidate tree through a hook in the core; a message that breaks a Discord rule is rejected whole.
- **Only the Discord catalog renders.** The basic catalog is loaded by the conformance harness only; the renderer has no implementations for it.

## Citation keys

- AD: `blueprints/modules/a2ui_framework_adapter.blueprint.md`
- NR: `blueprints/features/node_resolution.blueprint.md`
- UCE: `blueprints/features/universal_custom_elements.blueprint.md`
- RR: `developers/interactions/receiving-and-responding.mdx` in the Discord documentation source

## Decisions

Decision values are the same as in [core.md](../a2ui/core.md#decisions): **Include**, **Later**, **Exclude**.

| ID | Decision | Rationale | Related |
|---|---|---|---|
| F-RND-01 | Include | Surface lifecycle maps to message lifecycle: post when the root first exists, edit on every accepted `updateComponents` or `updateDataModel`, retire controls on `deleteSurface` (see [Message lifecycle](#message-lifecycle)). | F-CORE-01, F-CORE-02, F-CORE-04 |
| F-RND-02 | Include | Components are emitted in declared child order from the resolved tree (AD:435-459). Discord shows them in array order. | F-CORE-11, F-CORE-45 |
| F-RND-03 | Include | Template expansion comes from the core's resolver (F-CORE-13); the renderer emits one Discord component per expanded child. `@index` follows F-CORE-21 (Later). | F-CORE-13, F-CORE-21 |
| F-RND-04 | Include | A data change re-renders the whole message (AD:103-115). The renderer reads resolved values only; it never evaluates pointers itself. | F-CORE-03, F-CORE-40 |
| F-RND-05 | Include | Two-way binding for the Discord inputs (selects, text input, radio and checkbox groups, checkbox, file upload) instead of the basic catalog's inputs named in the title. Values are written through the node's write target ([catalog.md](catalog.md#input-values-and-actions)). | F-CORE-17 |
| F-RND-06 | Include | A click or submit invokes the node's action; the core resolves context at that moment and builds the outbound `action` (AD:117-125). | F-CORE-23 |
| F-RND-07 | Include | `setValue` only: a press writes the data model and is answered with the new message, without the agent ([catalog.md](catalog.md#controls-that-need-no-answer)). The renderer handles the call itself; an action with any other `functionCall` fails catalog validation, and calls in values stay unevaluated (F-CORE-28, Later). | F-CORE-22, F-CORE-28 |
| F-RND-08 | Exclude | User-activation gating exists for functions such as `openUrl`. The Discord catalog has link buttons instead and declares no activation-gated functions. | F-CORE-39 |
| F-RND-09 | Later | Check-driven states (disable a button until input is valid) follow F-CORE-27. | F-CORE-27 |
| F-RND-10 | Exclude | Pending states for asynchronous function bindings follow F-CORE-29 (Exclude). | F-CORE-29 |
| F-RND-11 | Later | Function failure recovery follows F-CORE-30. | F-CORE-30 |
| F-RND-12 | Exclude | Basic catalog layout components. meolli renders the Discord catalog only. | F-RND-19 |
| F-RND-13 | Exclude | Basic catalog display components. meolli renders the Discord catalog only. | F-RND-19 |
| F-RND-14 | Exclude | Basic catalog interactive components. The Discord equivalents are covered by F-RND-05 and F-RND-06. | F-RND-05, F-RND-19 |
| F-RND-15 | Include | Partially, in the one place Discord has an equivalent: a `Thumbnail` without `description` takes its own resolved `@accessibility.label` as alt text, and a gallery item without `description` takes its `MediaGallery`'s resolved `@accessibility.label` (an item is not a component and carries no `@accessibility`); an item's own `description` always wins. `live` and `hidden` have no Discord counterpart and are ignored (AD:127-138). | F-CORE-33, F-BP-07 |
| F-RND-16 | Include | Adapted: Text Display content is Discord markdown passed through unchanged. The safety concern behind the feature (untrusted markup) becomes mention and link control: every message create, edit and message-bearing callback (types 4 and 7) carries `allowed_mentions` with an empty `parse` list, because an edit without it re-parses mentions with the defaults (resources/message.mdx:1219 in the Discord source); modal and acknowledgment callbacks carry no message data. Link and media URLs follow the [content policy](#content-policy). | F-CORE-26 |
| F-RND-17 | Include | Unresolved, unknown-type and cyclic nodes render nothing (AD:329-408; NR:79-80). With the renderer's validation settings (see [Validation settings](#validation-settings)) only missing-root and pending states can reach rendering, and a surface without a root posts no message. | F-CORE-45 |
| F-RND-18 | Exclude | Multi-version basic catalogs. v1.0 only. | F-CORE-07 |
| F-RND-19 | Include | The Discord catalog is a custom catalog registered with the renderer; its 30 components each have one builder, except `Show` and `Pages`, which are resolved first ([Conversion rules](#conversion-rules)) (AD:183-202). | F-BP-03, F-BP-05 |
| F-RND-20 | Exclude | Universal custom elements are a web interop layer (UCE). | F-BP-10 |
| F-RND-21 | Exclude | View teardown hooks release live widgets and subscriptions (AD:460-493). meolli holds no live views; message retirement on delete is part of F-RND-01. | F-BP-08 |
| F-BP-01 | Include | The renderer consumes the resolved tree and action builder from the core and does not reimplement parsing, catalog resolution, pointer evaluation, templates or composition checks (AD:71-84). | F-CORE-45 |
| F-BP-02 | Include | Adapted: one render entry point per surface, reading catalogs from the surface (AD:144-181). There is no mounted view. | F-RND-01 |
| F-BP-03 | Include | Dispatch by component type to a builder; a type with no builder is a validation error before commit rather than a rendered placeholder, because the catalog and the builders ship together (AD:435-459). | F-RND-19 |
| F-BP-04 | Include | Node keys (component ID plus template instance ID, NR:31-33) plus the render revision identify interactive nodes in `custom_id` mappings. Because a template instance is identified by its array index, a reordered list would make an old key point at another item; the revision check in [Stale interactions](#stale-interactions) prevents that. There is no view reconciliation because the whole message is replaced. | F-RND-01 |
| F-BP-05 | Include | Form 1, direct property access on resolved nodes, fits Rust (AD:203-244). The other forms target dynamic languages, imperative views or generics sugar. | F-RND-19 |
| F-BP-06 | Exclude | User-activation propagation; nothing in the Discord catalog requires activation (F-RND-08). | F-RND-08 |
| F-BP-07 | Include | The alt-text mapping of F-RND-15 lives in one place, the media builders' shared helper (AD:136-138). | F-RND-15 |
| F-BP-08 | Exclude | Node teardown hooks; no live views (F-RND-21). | F-RND-21 |
| F-BP-09 | Exclude | Shared v0.9 and v1.0 basic catalog implementations. | F-RND-18 |
| F-BP-10 | Exclude | Universal custom element contract; web only (UCE). | F-RND-20 |
| F-BP-11 | Exclude | `customElements.define` registration; web only (UCE). | F-RND-20 |
| F-BP-12 | Exclude | Light-DOM slot projection; web only (UCE). | F-RND-20 |
| F-BP-13 | Exclude | Shared web basic catalog elements; web only (UCE). | F-RND-20 |
| F-BP-14 | Exclude | Theme CSS custom properties; Discord has no theming and v1.0 has no theme. | F-RND-20 |
| F-BP-15 | Exclude | The web gallery app (AD:522-553). Its purpose, showing every component working, is served by the golden render tests in [roadmap.md](../roadmap.md) and the composition evaluation set. | F-RND-19 |
| F-BP-16 | Exclude | The adapter suite as written asserts native view hierarchies, accessibility APIs and layout for the basic catalog (AD:501-520), none of which a Discord renderer produces. Equivalent behaviour (tree order, single-message surface, progressive arrival, two-way binding, actions, fallbacks) is covered by meolli's golden render tests; per-case status is in [conformance.md](../a2ui/conformance.md). | F-RND-01, F-RND-17 |

## Message lifecycle

| Surface event | Discord effect |
|---|---|
| `createSurface` without a root | Nothing is posted yet. |
| First accepted state with a root | Post one message with `flags` including `IS_COMPONENTS_V2` (`1 << 15`) and `allowed_mentions.parse` empty. Store the message ID with the surface. |
| Accepted `updateComponents` or `updateDataModel` | Re-render and edit the stored message, uploading the [files](#files) it lacks. Consecutive changes within a short window are coalesced into one edit to stay inside rate limits ([connection.md](connection.md)). |
| Select change or modal submit by a person | Write the values, re-render, and answer the interaction with an in-place update of the same message ([connection.md](connection.md) gives the callback type). |
| Button with an `event` action | Acknowledge without changing the message, send the action to the agent, and let the agent's later update drive the next edit. |
| `deleteSurface` | Edit the message once more with every interactive component disabled and keep the content, so the conversation keeps its record. The surface state and its `custom_id` mappings are dropped. |
| Click on a retired or unknown control | Answer with a short ephemeral notice that the screen has ended; send nothing to the agent. |

If an edit fails because the message no longer exists (a person deleted it) or the webhook that posted it does not, the surface is treated as deleted and the agent receives an `error` with code `VALIDATION_FAILED` and a message saying the Discord message is gone. How the connection detects this is in [connection.md](connection.md).

If Discord refuses an edit for another reason (400 or 403), that version is not sent again: the agent receives one `VALIDATION_FAILED` error, the message keeps its last accepted content, and the next change is tried normally. A click that would have been answered with the refused version gets an ephemeral notice instead. If Discord refuses the first post, or it stays unknown whether the post succeeded ([connection.md](connection.md#idempotent-sends)), the surface ends and the agent receives the same kind of error. A failure of one surface never delays another place or another session's surface.

A stored surface is checked again when the service starts, because a newer version may refuse what an older one accepted. Such a surface ends as with `deleteSurface`: its content stays without working controls, its session receives one `VALIDATION_FAILED` error with the reason, and other surfaces go on. One that is accepted but drawn differently, or stored under an older number of the reading rules (`RULES` in `crates/meolli/src/runtime/surface.rs`), becomes a new version, because the same `custom_id` could name another control. A click on the old message then counts as [stale](#stale-interactions), and a form that is still open is compared with what it showed before it is applied.

### What readers see when a card fails

When Discord refuses a new card or an edit permanently, meolli queues a brief notice in the same conversation alongside the session's diagnostic. If a card may already have arrived, the notice asks the reader to look for it first. If a revision was refused, it warns that the visible content may be old. Temporary failures retry without these notices. A missing or retired card can be requested again from the session.

For interaction errors the private response uses the person's Discord locale. A refused form keeps the submitted answers in that response. The public notices use the same language preference as the room's session list and contain no submitted values, file names or server diagnostics.

## Conversion rules

The field-level mapping is in [catalog.md](catalog.md#field-decisions). The renderer adds:

- **`type`** from the component name (table in [catalog.md](catalog.md#components)); `Message` contributes no component of its own, its children become the message's top-level array.
- **`id`** the first component's `id` is the send marker ([connection.md](connection.md#idempotent-sends)), kept for the life of the message; the remaining components are numbered sequentially from 1 in render order, skipping the marker's value, so every render of the same tree produces the same numbers and no `id` repeats.
- **`custom_id`** an opaque token of at most 100 characters, looked up in a persisted table that maps it to (surface key, component ID, template instance ID, render revision). The surface's render revision increments on every accepted change to the surface, components or data, whether or not the rendered message looks different, because a data change can change what an unchanged-looking control acts on (a reordered list keeps its labels but moves items between indexes). Tokens are issued per revision.
- **Defaults** (`default`, `default_values`, prefilled `value`) from the bound data-model values.
- **`Modal`**: in the message, only its trigger, a button or menu item, is emitted. On a click of it, the renderer resolves the modal's `title` and `content` and returns them as a modal whose `custom_id` records the surface key, the `Modal` node key, the render revision and the form at opening, the opener's user ID and the source message ID. It expires with the interaction token (15 minutes, interactions/receiving-and-responding.mdx:352 in the Discord source).
- **`Show` and `Pages`** are resolved first: the tree is rewritten with the children they show in their place, and the check, the renderer and the interactions read that tree alone. Nodes keep the paths of the whole tree. The page buttons are buttons with a `setValue` action, made by the renderer at paths below the `Pages`.
- **Disabled state on retirement**: buttons, menu items and selects get `disabled: true`; links stay usable.

## Stale interactions

All changes to one surface, whether from the agent (pager records) or from people (interactions), pass through one queue per surface, so they apply in a single order. Interactions take priority in the queue because they must be answered within 3 seconds ([connection.md](connection.md#interaction-responses)). While a REST edit of the surface's message is in flight, an interaction on that surface that would answer with type 7 waits for the edit to finish if that leaves enough of its deadline, and otherwise answers with type 6 and queues an edit; the input counts either way. So a callback and a REST edit never race to set the message.

| Situation | Handling |
|---|---|
| Click whose `custom_id` revision equals the current revision | Applied normally. |
| Click whose revision is older (the person clicked before an edit reached Discord) | No write and no action. Answered with callback type 7 carrying the current render, so the person sees what changed and clicks again. |
| Press on a button with `pressed`, of the current revision | The name of the event is written, the action is dispatched on the result and callback type 7 carries the new message. A refusal writes and sends nothing. |
| Press that only changes the screen (`setValue` or a page button), of the current revision | The value is written, the revision grows and callback type 7 carries the new message. The agent gets no record. When the new message would break a rule, nothing is written, the person gets a notice and the agent one error per revision. |
| Modal submit from the opener, on the source message, with the surface still at the revision it had when the modal opened | Applied. |
| The same after later changes that left the form alone | Applied to the current surface. The form was left alone when the modal's title and content, each input's type, write target and value, and the action it would send are what they were at opening. The modal may have moved within the message. Once one person submitted a form, the same form that another person still has open counts as changed. A modal or input inside a list item is excluded, because a reordered list can lead the same path to another item. |
| Modal submit after any other change to the surface, from another person, or after expiry | No write and no action. Answered with an ephemeral notice that the screen changed while the form was open, plus the submitted values as text so nothing typed is lost: `label: value` lines under the labels the form had when it opened, shown literally (Markdown characters escaped), split over the callback and ephemeral follow-up messages of at most 4000 characters each. What an answer refers to, such as a version shown above the button, is part of the form only if the action's context names it, so agents put it there. |
| Click on a deleted surface or unknown token | The ephemeral "screen has ended" notice from [Message lifecycle](#message-lifecycle). |

## Content policy

- **Mentions:** `allowed_mentions.parse` is empty on every message create, edit and message-bearing callback (types 4 and 7); modal and acknowledgment callbacks carry no message data. Agent text cannot ping anyone.
- **URLs:** media URLs (`Thumbnail`, gallery items), link button URLs and Markdown link targets and bare URLs in Text Display must use `https:`; anything else is a validation error, except in a Text Display that is one code block, where Discord makes no links, and except the address of an [attached file](#files) as a media URL. meolli never fetches these URLs itself; Discord does.
- **Diagnostics:** logs and error texts never contain the bot token, interaction tokens, or the query parameters of signed Discord attachment URLs.

## Size budgets

The 40-component and 4000-character limits apply to what is emitted. To keep work bounded before that check runs, the renderer also enforces meolli's own budgets on the candidate state, reported as `VALIDATION_FAILED`:

| Budget | Value | Why |
|---|---|---|
| Component definitions per surface, including orphans | 200 | Orphans are allowed but invisible; without a cap they accumulate across updates. |
| Encoded data model per surface | 32 KiB | The data model travels with actions when `sendDataModel` is set and must fit in a pager body (64 KiB) with the action. |
| Resolved nodes per surface | 1000, enforced inside the core's resolver | Expansion stops as soon as the budget is spent, before allocating more nodes; the Discord check then counts emitted components (40), which modal content, hidden children and nodes that emit nothing do not consume. A list behind `Pages` or `Show` is resolved whole, so the budget leaves room for a few hundred items. A page turn over 498 items in 249 pages took 71 ms in a release build (2026-12-24). |
| Serialized action body (action plus data-model block) | 60 KiB | Checked before an interaction is answered, so an oversized action never reaches pager's 64 KiB limit after the person was told it worked ([connection.md](connection.md#recording-before-answering)). |

A plain text part longer than 4000 characters is split at paragraph boundaries, then at line boundaries, then (for a single line longer than 4000 characters) at the last whitespace before the limit or, failing that, at a character boundary, into consecutive messages of at most 4000 characters each; a part that would need more than 5 messages is rejected with an error to the sender ([relay-peer.md](../pager/relay-peer.md#records-meolli-reads-pager-to-discord)).

## Validation settings

The renderer runs the core with these `ValidationConfig` flags (BP:905-947 in [core.md](../a2ui/core.md)):

| Flag | Value | Why |
|---|---|---|
| `allowMissingRoot` | true | An agent may create a surface and send components in a later message; nothing is posted until the root exists. |
| `allowDanglingReferences` | false | A message must never show a hole where an agent forgot a component. |
| `allowOrphanComponents` | true | An unreferenced component is invisible and harmless; rejecting it would punish agents for leftovers after a rewrite. |
| `allowUnknownElements` | false | Unknown component types and functions are mistakes the agent should fix. |

## Hook required in the core

The Discord check needs the resolved candidate tree, after template expansion, before the core commits a message. The core therefore exposes one pre-commit hook that receives the candidate surface state and returns either acceptance or a list of errors in the core's error type. The core's resolver also takes a node budget (400 per surface, [Size budgets](#size-budgets)) and stops resolving when it is spent, so the hook never receives an unbounded tree. A rejection leaves the surface unchanged and is reported like any core validation error. This is the only Discord-specific requirement the renderer places on the core.

## Files

A session shows a file of its machine in a `File`, a `Thumbnail` or a gallery item. Discord takes the bytes only with the message (components/reference.mdx:1842 in the Discord source), and mail carries text, so the bytes take their own way:

1. `meolli attach <file>` copies the file into the `files` directory beside the service's state file and prints `meolli-file:<id>/<name>`. The ID is random, 24 hexadecimal digits. The name keeps the ASCII letters and digits, `.`, `_` and `-` of the original and has `_` for every other character, without any `_` or `.` at its start: `보고서 1.pdf` becomes `1.pdf`, and `보고서.pdf`, of which nothing is left, `file.pdf`. The original name without its ending goes to Discord as the attachment's title, and Discord shows the title with the ending of the name behind it.
2. The surface carries that address in a `url`. An address is the only way to name a file: a path is refused, so mail cannot make the service read anything but a copy. `File` takes nothing else; the media components also take `https:` URLs, which Discord fetches.
3. The renderer leaves the address in the body. The sender replaces it with `attachment://<name>` and uploads what the message does not hold yet. Files of the same name in one message get a number in front.

Consequences:

- **An address is enough.** Whoever can send mail to `discord` and knows an address can show the copy. The ID cannot be guessed, but it stands in the surface's state and in the mail that sent it.
- **The same machine and state directory.** `meolli attach`, `meolli check` and `meolli send` use the state directory of the user that runs them (`XDG_STATE_HOME`). `check` and `send` refuse an address without a copy there, and so does the service.
- **Limits.** 20 MiB for a file, which Discord allows in every server; no empty files; 10 different attached files in what a message shows. The check before commit counts them. The size of all files together is not checked. Discord's documentation gives 25 MiB for a whole request (resources/message.mdx:1111), but its server took 200 MiB in ten files, and refused one file of 21 MiB (413, code 40005; observed on 2026-12-24).
- **Any text that is an address is checked.** `check` and `send` look at every text of a message, because a binding can lead any of them to a `url`. An address without a copy is refused also where it would only be shown as text.
- **Clean-up.** At its start and every hour the service deletes the copies made more than 7 days ago that no surface refers to. A surface keeps its copies until it ends, because a hidden tab may need them again; an old copy goes soon after that. What Discord holds stays with the message.

An edit uploads only what is missing. meolli stores with each surface which files its message holds. Discord's rules for that, observed on 2026-12-24 for messages of the bot and of the webhook:

| Edit | Effect |
|---|---|
| Without `attachments` and without uploads | Every file stays, also those no component shows, and a component can show a hidden one again. |
| `attachments` with `{id, filename}` of a held file | The file stays and `attachment://<filename>` works. With `{id}` alone the file stays, but the reference is refused (400, code 50035). |
| A held file left out of `attachments` | The file is deleted. |
| Uploads without `attachments` | A component cannot show a file held from before (400). |

Discord also changes names (observed on 2026-12-24). It takes `_` and `.` off the start, so the answer names `_a.txt` as `a.txt` and meolli could not tell that the message holds it. A name of nothing but `_` before the ending gets a random one, and then `attachment://<filename>` is refused (400, code 50035).

The `attachments` of Discord's answer are empty for these messages, even when hidden files are held, so what a message holds is known only from what meolli sent. Before an edit that changes the files the stored list is cleared, and it is written again only from a successful answer. After a lost answer the next version uploads its files once more instead of naming one that may be gone.

A file that another state of the screen needs, such as a hidden tab's, stays in the message while there is room among the 10, so turning back needs no upload. When the surface ends, the message keeps what it shows and the hidden files go. An interaction callback of type 7 can show only files the message holds. When a press needs another one, it is answered with type 6 and an edit uploads the file; the person sees the change a moment later. When Discord refuses that edit or the copy is gone, the press is taken back and the agent gets a `VALIDATION_FAILED` error. The screen from before the press is stored with the surface and sent as a new version, so its controls go on working after a restart and after a lost answer, too. A press whose action went to the agent is not taken back.

## Cross-check

Checks that every F-RND and F-BP ID in the pinned `features.yaml` has exactly one decision row here. Uses the same script as [core.md](../a2ui/core.md#cross-check), with both prefixes.

```sh
python3 docs/checks/features.py /path/to/a2ui docs/discord/renderer.md F-RND F-BP
```

Output at the pinned commit:

```text
F-RND: ids=21 rows=21 missing=[] duplicate=[] unknown=[] incomplete=[]
F-BP: ids=16 rows=16 missing=[] duplicate=[] unknown=[] incomplete=[]
```
