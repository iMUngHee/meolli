# meolli scope documents

meolli is a Rust program that lets people and agents talk over Discord. It defines every Discord component type in the components reference as an A2UI v1.0 catalog, renders the surfaces agents compose from that catalog as Discord messages, and returns clicks and input to the agent. Agents are reached through the pager relay.

The documents in this directory record what meolli implements and why. They were written before any code, against pinned sources, and each decision cites its source.

## Components

| Component | Responsibility | Scope document |
|---|---|---|
| A2UI core | Parses and validates A2UI v1.0 messages, holds surfaces and data models, resolves a surface into a tree, builds action and error messages. No Discord or transport knowledge. | [a2ui/core.md](a2ui/core.md) |
| Discord catalog | The catalog document defining the 24 Discord component types plus `Message`, `CollapsibleItem`, `Modal`, `WebView`, `Show` and `Pages`. | [discord/catalog.md](discord/catalog.md) |
| Discord renderer | Turns a resolved surface into one Components V2 message, runs the Discord check before commit, maps interactions back to nodes. | [discord/renderer.md](discord/renderer.md) |
| Discord connection | Gateway, interactions and REST for one bot in one guild. | [discord/connection.md](discord/connection.md) |
| Web view | Opens an app that a session wrote from its button in Discord, in the browser through a Cloudflare Worker, and brings back what the person does in it. | [discord/web-view.md](discord/web-view.md) |
| Agent tooling | The skill document, `meolli schema`, `meolli check` and `meolli send`, and the text formats sessions receive. | [a2ui/agent.md](a2ui/agent.md) |
| pager relay peer | Makes Discord a pager peer named `discord`; routes conversations to sessions; crash-safe delivery both ways. | [pager/relay-peer.md](pager/relay-peer.md) |

Supporting documents: [a2ui/conformance.md](a2ui/conformance.md) (which official cases run, with the rules in [a2ui/conformance-rules.yaml](a2ui/conformance-rules.yaml)), [pager/requests.md](pager/requests.md) (changes wanted from pager, not meolli work), [roadmap.md](roadmap.md) (build order, completion conditions, composition evaluation, deferred work).

## Out of scope

| Item | Decision | Reason |
|---|---|---|
| Agent-to-agent conversation | Out | Deferred by the owner; pager already connects sessions to each other. |
| Discord Activities (iframe apps) | Out | The Discord catalog covers the goal; an Activity could be opened from a button later. |
| A2UI v0.8 and v0.9 | Out | v1.0 only ([core.md](a2ui/core.md), F-CORE-07). |
| RPC and agent functions | Out, except refusing `callRendererFunction` | No consumer on the pager transport ([core.md](a2ui/core.md), F-CORE-05, F-CORE-24). |
| Capability negotiation | Out | One owner controls both sides ([core.md](a2ui/core.md), F-CORE-31). |
| `formatString`, `@index`, basic functions, checks | Later | Brought back by need; see [roadmap.md](roadmap.md#deferred-work). |
| Express inference format | Later | The third lever if composition targets are missed, after catalog descriptions and examples ([roadmap.md](roadmap.md#targets-per-model), F-AGT-21). |
| Streaming of model output | Out | Sessions send whole messages ([agent.md](a2ui/agent.md)). |
| Basic catalog rendering, web and native adapters | Out | meolli renders the Discord catalog only ([renderer.md](discord/renderer.md)). |
| Files from a session on another machine than the service | Out | `meolli attach` hands a file over through the service's own state directory ([renderer.md](discord/renderer.md#files)). |
| Several guilds, sharding, HTTP interactions endpoint, slash commands | Out | One bot in one guild for one owner ([connection.md](discord/connection.md)). |
| Private threads, forum and media channels | Out | Not needed for the first version ([connection.md](discord/connection.md#supported-places)). |
| meolli spawning agent processes itself | Out | Agents are reached through pager only ([relay-peer.md](pager/relay-peer.md)). |
| A2A and Google ADK integration | Out | pager is the transport ([agent.md](a2ui/agent.md)). |

## Hypotheses

Hypotheses formed in conversation before the sources were read, and what the research made of them. Each is argued, with counter-evidence and affected decisions, in the linked document.

| ID | Hypothesis | Result | Where |
|---|---|---|---|
| H1 | One surface is one Discord message, rooted at `Message` | Adopted | [catalog.md](discord/catalog.md#hypotheses) |
| H2 | A modal is a component holding its trigger and content | Modified: v1 names `trigger` and `content`; adds `title` and a required `action` | [catalog.md](discord/catalog.md#hypotheses) |
| H3 | Nesting via `allowedChildren`/`allowedParents`; counts and lengths via a Discord check | Modified: slot rules also go to the Discord check, which runs before commit through a core hook | [catalog.md](discord/catalog.md#hypotheses) |
| H4 | The core reads JSON catalog documents | Adopted | [core.md](a2ui/core.md#hypotheses) |
| H5 | Resolution is a pure function per update, no live tree | Adopted, with the kept rules listed | [core.md](a2ui/core.md#hypotheses) |
| H6 | RPC, version branching, catalog mixing, negotiation, functions and checks are dropped | Modified: refusal kept, catalog resolver kept, functions and checks Later | [core.md](a2ui/core.md#hypotheses) |
| H7 | Agent side: skill document, pre-send check, direct JSON | Adopted, with `parse_response`, meolli's text formats and `meolli send` added | [agent.md](a2ui/agent.md#hypotheses) |
| H8 | meolli stores surface state, relay sequence, thread map, reply-wait state | Adopted, with more persisted state listed | [relay-peer.md](pager/relay-peer.md#hypotheses) |
| H9 | Composition judged by validity, correction, real send and rubric | Adopted, with an interaction check and per-model evaluation added | [roadmap.md](roadmap.md#hypotheses) |

## Left to project setup

Decisions this scope deliberately leaves to the setup plan ([roadmap.md](roadmap.md#completion-conditions), stage 0): crate layout, storage engine, how the harness reaches the pinned A2UI fixtures (in place or vendored, with Apache-2.0 notices if vendored), where skill documents are installed for Claude Code and Codex, how the fake Discord server for tests is built, whether the Gateway uses an existing library, and how far the owner's gosanja structure tool is applied. The setup decided them; they are recorded with their reasons in [ARCHITECTURE.md](../ARCHITECTURE.md#decisions), and what later stages still decide is under [Open decisions](../ARCHITECTURE.md#open-decisions).

## Source baseline

Every decision is made against the pinned sources below. The machine-readable copy, with the watched paths and the documents each one affects, is [sources.yaml](sources.yaml); the two must agree.

| Source | Location | Pinned at | License |
|---|---|---|---|
| A2UI official repository | https://github.com/a2ui-project/a2ui | commit `e5b34f59902b75d491eb3a9221aefa97351d8ab4` (2026-12-21) | Apache-2.0 |
| Discord API documentation source | https://github.com/discord/discord-api-docs | commit `5d4d5365b96f83c5b823072cf134e69d06429170` (2026-12-22) | CC BY-SA 4.0 |
| Discord OpenAPI | https://github.com/discord/discord-api-spec | commit `654230017d4f5ee3e6a59a769ffc40cf61001e3f` (2026-11-24) | MIT |
| pager (the owner's inter-session messaging tool) | https://github.com/iMUngHee/pager | commit `eaf92625bc3f279463194338318d0d16d02b5a5a` (2026-12-22) | MIT |

Read on 2026-12-05; the Discord documentation pin moved on 2026-12-06 and 2026-12-24, the pager pin on 2026-12-24 (review record).

Parts of A2UI in use:

- `specification/v1_0/`: the protocol document (`docs/a2ui_protocol.md`) and JSON schemas (`json/`)
- `blueprints/`: SDK design documents (`modules/a2ui_core.blueprint.md`, `modules/a2ui_agent.blueprint.md`, `features/node_resolution.blueprint.md` and others)
- `conformance/`: the feature list (`features.yaml`), corpus definitions (`manifest_corpora.json`), suites, `allowed_skips.yaml`, the harness guide, and fixtures (`test_data/`, each suite's `golden/`)
- `catalogs/`: catalogs the conformance suites reference (`catalogs/basic/v1/catalog.json` and others)

Parts of the Discord documentation source in use (the public page lives under https://docs.discord.com/developers/ at the same path):

| Source file | Public page |
|---|---|
| `developers/components/reference.mdx` | https://docs.discord.com/developers/components/reference |
| `developers/components/using-message-components.mdx` | https://docs.discord.com/developers/components/using-message-components |
| `developers/components/using-modal-components.mdx` | https://docs.discord.com/developers/components/using-modal-components |
| `developers/interactions/receiving-and-responding.mdx` | https://docs.discord.com/developers/interactions/receiving-and-responding |
| `developers/events/gateway.mdx` | https://docs.discord.com/developers/events/gateway |
| `developers/events/gateway-events.mdx` | https://docs.discord.com/developers/events/gateway-events |
| `developers/resources/message.mdx` | https://docs.discord.com/developers/resources/message |
| `developers/resources/channel.mdx` | https://docs.discord.com/developers/resources/channel |
| `developers/topics/threads.mdx` | https://docs.discord.com/developers/topics/threads |
| `developers/topics/permissions.mdx` | https://docs.discord.com/developers/topics/permissions |
| `developers/topics/rate-limits.mdx` | https://docs.discord.com/developers/topics/rate-limits |

The Discord documentation is CC BY-SA 4.0, so this repository does not copy long passages. Decisions quote only what they need and cite the source file and line.

## Updating the baseline

The pinned sources move: A2UI's specification, blueprints and conformance change weekly, Discord adds components and fields, and pager is the owner's own tool and may be reworked. The scope stays pinned so every decision is reproducible, and drift is detected instead of ignored.

1. **Detect.** `python3 docs/checks/upstream.py a2ui=<checkout> discord=<checkout> pager=<checkout>` fetches each source and compares the pinned commit with the remote default branch. It lists commits, changed files under the watched paths with the documents they affect, and source-specific changes: new or removed feature IDs and conformance cases and cases whose content changed (A2UI), new or removed component types and fields and change-log entries since the pin (Discord), and changes to the relay protocol version, record and result fields, the relay section of `docs/reference.md`, and new releases (pager). It exits 1 when anything moved. It runs when a stage plan starts and when the owner reports an upstream change ([AGENTS.md](../AGENTS.md#commands)); `python3 scripts/sources.py path <name>` gives each checkout from the shared cache.
2. **Choose the target.** A2UI: a commit an official SDK release tag points to. Discord: the newest commit, after reading the change-log entries the report lists. pager: the newest release, after checking whether it changes the relay protocol.
3. **Re-review.** For each affected document, re-read the changed sources, update the decisions, and add rows for new IDs, cases, types or fields. New conformance cases are reviewed even when an existing rule already covers them, because broad rules such as `core/*.yaml` absorb new cases silently.
4. **Bump and re-check.** Update the commit in [sources.yaml](sources.yaml) and the table above, then re-run every cross-check script in `docs/checks/` and record the results below.

pager is expected to move first: the owner may rework it soon. meolli depends only on its relay contract, the pager peer is the last stage in [roadmap.md](roadmap.md), and [pager/relay-peer.md](pager/relay-peer.md) and [pager/requests.md](pager/requests.md) state what meolli needs, so a rework is re-reviewed through step 3 before stage 5 starts.

## Review record

### Conformance fixture check (step 1)

Across the 71 suites that `manifest_corpora.json` includes, every value that names a file (the key ends in `Path`, `File`, `fixture`, `path`, `file` or `Dir`, and the value ends in `.json`, `.yaml`, `.md`, `.txt` or `.png`; or the key ends in `Paths` or `Files` and holds a list, such as `catalogPaths`) was looked up in the pinned checkout.

- Real input fixtures: 439 references, all present.
- Intended absence: 1. Case `test_file_system_provider_missing_file` in `conformance/agent/catalog_provider.yaml` expects `CatalogError` when `test_data/catalogs/catalog_not_here.json` does not exist. That file must stay absent.
- Values that are not files: 4. `/custom/file.txt` and `/documents/report.md` in `conformance/core/actions.yaml` are action context values.

A second pass collected every string ending in `.json` or `.yaml`, whatever its key. What remained unresolved was only JSON Schema `$ref` names (`common_types.json#/...`, `catalog_definition.json`, `basic_catalog.json#/...`, `other_catalog.json#/...`) and file names inside prose. `$ref` names resolve against schemas the SDK embeds (F-CORE-44).

Check command (read-only Python taking the pinned checkout as its argument; needs PyYAML):

```sh
python3 docs/checks/fixtures.py /path/to/a2ui
```

Output:

```text
suites=71 refs=444 present=439 missing=5
MISSING conformance/agent/catalog_provider.yaml test_data/catalogs/catalog_not_here.json
MISSING conformance/core/actions.yaml /custom/file.txt
MISSING conformance/core/actions.yaml /custom/file.txt
MISSING conformance/core/actions.yaml /documents/report.md
MISSING conformance/core/actions.yaml /documents/report.md
```

### Final consistency review (step 9)

Every cross-check in the scope documents was re-run against the pinned sources with the scripts in `docs/checks/`, together with a link check over `docs/` (`python3 docs/checks/links.py docs`):

| Check | Result |
|---|---|
| F-CORE decisions ([a2ui/core.md](a2ui/core.md#cross-check)) | 45 of 45, no missing, duplicate, unknown or incomplete rows |
| F-AGT decisions ([a2ui/agent.md](a2ui/agent.md#cross-check)) | 63 of 63, same |
| F-RND and F-BP decisions ([discord/renderer.md](discord/renderer.md#cross-check)) | 21 of 21 and 16 of 16, same |
| Conformance rules ([a2ui/conformance.md](a2ui/conformance.md#cross-check)) | 60 rules, each matching its summary-table row; 2063 cases in 71 suites, 436 run and 1627 skipped, no run case loading a pre-1.0 catalog or message, 150 run cases with function calls all under validation-only rules, no unmatched case, no unused rule, no run case tagging a deferred or excluded feature, no skipped included feature without a follow-up |
| Discord catalog ([discord/catalog.md](discord/catalog.md#cross-check)) | 20 of 20 types and 208 of 208 fields decided; catalog excerpt and the three payload examples give their documented results |
| Fixture check (this document) | 439 present, 1 intended absence, 4 non-file values |
| Relative links and anchors in `docs/` | 204 links, none broken |
| Upstream drift (`docs/checks/upstream.py`, 2026-12-05) | a2ui, discord and pager: pinned commit equals the remote default branch, no drift |

Amended 2026-12-06, at stage 1a: rule R27 also skips `core/data_model.yaml` cases that watch a path (`"watch":`), because they assert values delivered to an observer (F-CORE-40 excluded). The result is 435 run and 1628 skipped, 302 of the run cases in the core corpus. The upstream row above compared shallow checkouts against their own HEAD; against the remote default branch, A2UI is 15 commits and the Discord docs 1 commit past the pins (ARCHITECTURE.md, Open decisions).

Amended 2026-12-06, at stage 1c: a new rule R35 skips three `core/actions.yaml` cases written in v0.9 forms (the `{path: ...}` binding and the action shorthand without `event`), which the reference harness runs against its v0.9 catalog; the later rules move up by one. The result is 432 run and 1631 skipped, 299 of the run cases in the core corpus and 10 of them `dispatch_action`. The `node_resolution` replays translate the suite's v0.9.1 fixtures to their v1.0 form and run 30 of its 32 scenarios. In core.md, the coercion of resolved values to booleans for `DynamicBoolean` moves from F-CORE-27 to F-CORE-45, and F-CORE-08, F-CORE-38, F-CORE-41 and F-CORE-44 record the catalog forms, the write depth limit and the slot rules the resolver needs.

Amended 2026-12-06, at the stage 2 start: the Discord documentation pin moved from `0a2391b` to `bb64849`. The one commit between them fixes a link in `developers/events/webhook-events.mdx`, which no decision cites; the catalog cross-check still reports 20 of 20 types and 208 of 208 fields, and the A2UI pin stays because no SDK release tag points past it.

Amended 2026-12-06, at stage 2a: the full Discord catalog document exists (`crates/discord-render/catalog/discord.json`) and the catalog cross-check now compares it with this scope. In `discord/catalog.md`, the valid example's component IDs became UAX #31 identifiers (`rejectModal`, `reasonLabel`, `reasonInput`; the core rejects hyphens in IDs), the excerpt narrows `action` to the `event` form (F-RND-07), two examples were added (`every-component`, `file-not-supported`), and the limits list names the 10 file type filters. In `discord/renderer.md`, F-RND-15 says where a gallery item's fallback alt text comes from.

Amended 2026-12-06, at stage 2b: the renderer exists (`crates/discord-render/src/render.rs`, `component.rs`). In `discord/catalog.md`'s slot rules, `Message.children` needs at least one emitted component (a Components V2 message has no other field to fall back on, and its first component carries the send marker), and the entity-select default count applies only to a non-empty selection, which is Discord's rule for `default_values`; the earlier wording would have refused the `every-component` example.

Amended 2026-12-06, at stage 2c: the Discord check exists (`crates/discord-render/src/check.rs`, `rules.rs`). In `discord/catalog.md`, the slot rules gain "Dynamic values" (every dynamic value the renderer reads must resolve to its type, so a committed surface never renders a message Discord refuses), and the error-reporting row says where a refusal points when the offending component is not in the refused message, sits below a data binding, or is a message-wide limit.

Amended 2026-12-06, at stage 2d: interactions are handled (`crates/discord-render/src/interact.rs`, `inbound.rs`). In `discord/catalog.md`, a select inside a modal has no action of its own and the Discord check refuses one; in `discord/renderer.md`, the stale-form notice lists the values literally under the labels the form had when it opened, split over the callback and ephemeral follow-ups; `discord/connection.md` uses the follow-up webhook for those follow-ups.

Amended 2026-12-24: the Discord documentation pin moved from `bb64849` to `5d4d536` (17 commits) and the pager pin from `3babf92` to `eaf9262` (release 0.9.0). Discord added the Collapsible, Overflow Menu, Menu Action Item and Color Picker components and the Thumbnail `size`; all are in the catalog, and the catalog cross-check reports 24 of 24 types and 239 of 239 fields. The new reference counts nested components toward the 40, which confirms the count meolli already used. Unarchiving a thread now takes `SEND_MESSAGES_IN_THREADS`, which the bot has. pager 0.9.0 leaves the relay protocol as it is; its new inboxes for people appear in `pager who` and are skipped.

Amended 2026-12-24: sessions can show files of their machine ([renderer.md](discord/renderer.md#files)), and people can change what a message shows without the session ([catalog.md](discord/catalog.md#controls-that-need-no-answer)). `File` is rendered and no longer pruned from the skill, and the catalog declares one function, `setValue`. How Discord treats the files of an edited message differs from its documentation in the empty `attachments` of the answer; the observed rules are in renderer.md.

Amended 2026-12-24: the A2UI pin moved from `53a9313` to `e5b34f5` (148 commits; the tags `python/a2ui-core/v0.10.0`, `python/a2ui-agent-sdk/v0.15.0` and `python/a2ui-agent-experimental/v0.2.1` point to it). The suites grew to 73 with 2155 cases: 437 run (304 core, 133 agent) and 1718 are skipped, by 64 rules. New in the rules are skips for the catalog inspector, the URL security policy (F-CORE-47) and validation rules for one call (F-CORE-46); 32 of the 34 `node_resolution` scenarios are replayed. What changed in the core:

- a `DynamicString` value other than `null` becomes text, where the Discord check used to refuse it;
- a component graph may expand to at most 10,000 nodes;
- a catalog added later serves the surfaces that already exist;
- an `action` names the component's catalog when it is not the surface's default;
- component IDs are checked by the published schemas too, and malformed `metadata` in a catalog is a catalog error instead of a validation error;
- the published schemas no longer refer to a catalog, so the core's stand-in for one is gone.

The prompt snippet has the reference's new rule on component IDs. The fixture check reports 459 present files, 1 intended absence and 5 values that are not files (`a.png` in `core/url_security_policy.yaml` is new).

Cross-document points checked by reading: run-case counts per stage in [roadmap.md](roadmap.md) (304 core and 133 agent) add up to the 437 run cases; the `File` decision is the same in the catalog, renderer and agent documents; catalog derivation is skipped in conformance and not implemented in the core; the reaction permission appears in both the connection and relay documents.

### Fresh-session verification (2026-12-05)

Independent read-only reviews in separate sessions (a different model), in three rounds, checked the success criteria and hunted for holes. Its findings were checked against the pinned sources and resolved in these documents: conformance cases that evaluate functions are skipped while call validation runs, with a checker guard; fixture accounting covers list-valued keys; the catalog excerpt carries the required root `$defs` and the catalog check fails on unexpected results; pager's 280-character hook preview shapes the text formats; and new decisions cover surface ownership, stale interactions, recording before answering, ordered gap filling, the Resume checkpoint, replay keyed by origin, uncertain sends, private channels with administrator handling, content policy, size budgets including a resolver node budget, and the relay loop. Later rounds also removed mixed-version cases and the whole `node_resolution` suite from the run list (every step there asserts callback counts) and made the checkers stricter.

