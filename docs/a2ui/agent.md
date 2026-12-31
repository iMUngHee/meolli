# Agent tooling scope

What meolli provides on the agent side, feature by feature, against the pinned A2UI sources (see [the source baseline](../README.md#source-baseline)).

In meolli the agent is an existing Claude Code or Codex session, not an LLM loop that meolli runs. meolli therefore does not build prompts per request, negotiate capabilities or parse streamed model output. It gives the agent three things:

1. **A skill document** generated from the Discord catalog, teaching the session how to compose surfaces and how to read what comes back.
2. **A command-line check** the session runs on its message before sending it, using the same core as the renderer.
3. **Fixed text formats** for what meolli sends to the session: actions, errors and people's messages.

The session talks to meolli through pager ([relay-peer.md](../pager/relay-peer.md)). A message body may mix plain text and A2UI blocks; meolli posts the text and applies the blocks in the order written.

## Summary

- **Inference format:** direct JSON only (`<a2ui-json>` blocks holding a JSON array of v1.0 messages). Express is deferred and is the third lever, after catalog descriptions and examples, if composition quality is low ([roadmap.md](../roadmap.md)).
- **Catalog plumbing:** load the Discord catalog document from a file with ID and version assertions, generate the component list of the skill document and the schemas a session looks up from it, and validate the examples. Pruning is implemented for the conformance cases; every component of the Discord catalog renders, so nothing is pruned from it.
- **Validation:** the check is stateless (it cannot see surfaces created in earlier messages, so it assumes they exist); the renderer's processor is the authority and reports anything the check could not see as an `error` back to the session.
- **Not used:** capability negotiation, the request-processor and generator facades, streaming, renderer-state tracking on the agent side, agent functions and RPC, the typesafe builder, A2A, ADK, legacy v0.8.

## Citation keys

- AB: `blueprints/modules/a2ui_agent.blueprint.md`
- AF: `blueprints/features/agent_functions.blueprint.md`
- ARA: `blueprints/features/agent_renderer_app.blueprint.md`
- SG: `blueprints/features/skill_generator.blueprint.md`
- TB: `blueprints/features/typesafe_builder_api.blueprint.md`
- HG: `conformance/conformance_harness_implementation_guide.md`
- SP: `specification/v1_0/docs/a2ui_protocol.md`

The pinned `features.yaml` has 63 F-AGT IDs; F-AGT-43 does not exist.

## Decisions

Decision values are the same as in [core.md](core.md#decisions): **Include**, **Later**, **Exclude**.

| ID | Decision | Rationale | Related |
|---|---|---|---|
| F-AGT-01 | Include | The catalog transformer pipeline (AB:106-123, AB:885-892). Implemented for the conformance cases; the Discord catalog reaches the check and the schema lookup whole. | F-AGT-02, F-AGT-14 |
| F-AGT-02 | Include | Component pruning by allowlist (AB:125-141). Unused for the Discord catalog, whose components all render. The "dangling child reference rewriting" in the title is not specified in the pinned blueprint and is not implemented. | F-AGT-01 |
| F-AGT-03 | Include | Function pruning by allowlist (AB:143-159). Unused for the Discord catalog, whose one function is `setValue`. | F-AGT-01, F-CORE-22 |
| F-AGT-04 | Include | The prompt generator with base rules, catalog instructions and examples (AB:171-232; SG:96-109). The skill document takes its examples from it; the schemas are looked up ([The skill document](#the-skill-document)). | F-AGT-06, F-AGT-19, F-AGT-50 |
| F-AGT-05 | Exclude | Multi-catalog prompt generation (SG:32-34; AB:229-230). meolli has one catalog; the single-catalog path of F-AGT-04 covers it. | F-CORE-10 |
| F-AGT-06 | Include | Skill and skill set models, YAML frontmatter, safe directory export (SG:111-252). This is how a Claude Code or Codex session learns the catalog. Where the skill is installed is decided at project setup. | F-AGT-04, F-AGT-49 |
| F-AGT-07 | Include | The parser interface: detect, unwrap, compile and `parse_response`, which keeps text and payload parts in their written order (AB:282-390). A pager body from the session mixes prose and `<a2ui-json>` blocks, so meolli needs exactly this. The repairs in `unwrap` and `compile` (fences, stray line breaks) are kept. | F-AGT-19, F-AGT-44 |
| F-AGT-08 | Exclude | Incremental stream parsing (AB:403-489). The session sends a whole message; nothing streams. | F-AGT-20 |
| F-AGT-09 | Include | Validation through the core processor and payload validator, with no wrapper of its own (AB:495-520). The check and the renderer share one implementation. | F-CORE-43, F-AGT-63 |
| F-AGT-10 | Later | Validation against surfaces created in earlier messages (AB:709-713). The check runs as a fresh process per message, so it validates statelessly and assumes unknown surfaces exist; the renderer's processor catches the rest and reports an `error`. A later option is a check that asks the running meolli for the current surface state. | F-AGT-63, F-CORE-12 |
| F-AGT-11 | Include | Reject-all form: a `callRendererFunction` from the session must name an agent-callable function (AB:736-738), and the Discord catalog declares none, so the check rejects every such call. | F-CORE-05 |
| F-AGT-12 | Include | The inference format interface with one implementation, direct JSON (AB:744-780). Keeps the door open for Express without changing callers. | F-AGT-19, F-AGT-21 |
| F-AGT-13 | Include | Catalog providers that load from a file or memory and assert the expected catalog ID and protocol version (AB:786-869). The Discord catalog is loaded this way; a mismatch is a catalog error. | F-CORE-08 |
| F-AGT-14 | Include | `CatalogConfig`: the catalog, its transformers and the examples (AB:871-919). | F-AGT-01, F-AGT-13 |
| F-AGT-15 | Exclude | The generator facade built around per-request capability negotiation (AB:921-982). meolli negotiates nothing (F-CORE-31). | F-AGT-17 |
| F-AGT-16 | Exclude | The per-request processor facade (AB:984-1084). The pieces it bundles (prompt text, `parse_response`) are used directly. | F-AGT-04, F-AGT-07 |
| F-AGT-17 | Exclude | Catalog resolution from renderer capabilities (AB:1090-1121). No capabilities are exchanged. | F-CORE-31 |
| F-AGT-18 | Exclude | Reading renderer capabilities from transport metadata (AB:1123-1147). pager carries no such metadata. | F-CORE-31 |
| F-AGT-19 | Include | Direct JSON: `<a2ui-json>` blocks holding a JSON array of v1.0 messages, the prompt with protocol and catalog schemas, and the compile repairs (AB:1165-1347). Chosen because it is the format the protocol schemas validate directly and it needs no grammar. | F-AGT-04, F-AGT-07 |
| F-AGT-20 | Exclude | Direct JSON streaming (AB:1178-1189, AB:1337-1346). Nothing streams. | F-AGT-08 |
| F-AGT-21 | Later | Express, the compact notation (AB:1351-1385; `specification/proposals/express/`). Fewer tokens and errors written for the model; its spec is still a proposal. Taken up if the composition evaluation in [roadmap.md](../roadmap.md) misses its targets. | F-AGT-12, F-AGT-24 |
| F-AGT-22 | Exclude | Express streaming (AB:1387-1395). Nothing streams. | F-AGT-21 |
| F-AGT-23 | Later | Express data-model compilation (AB:1399-1405). Follows F-AGT-21. | F-AGT-21 |
| F-AGT-24 | Later | The Express grammar and parser parity (AB:1407-1411). Follows F-AGT-21. | F-AGT-21 |
| F-AGT-25 | Exclude | Legacy v0.8 schema manager and toolset. New SDKs must not implement legacy runners (HG:25). | F-CORE-07 |
| F-AGT-26 | Exclude | The typesafe builder for statically typed code (TB:73). Surfaces are written by language-model sessions, not by Rust code. | F-AGT-54 |
| F-AGT-27 | Exclude | A2A extension URIs. meolli's transport is pager, not A2A. | none |
| F-AGT-28 | Exclude | A2A data parts. A2A only. | none |
| F-AGT-29 | Exclude | A2A part serialization. A2A only. | none |
| F-AGT-30 | Exclude | A2A capability extraction. A2A only. | none |
| F-AGT-31 | Exclude | A2A extension activation header. A2A only. | none |
| F-AGT-32 | Exclude | A2A agent extension builder. A2A only. | none |
| F-AGT-33 | Exclude | ADK toolset. Google ADK only. | none |
| F-AGT-34 | Exclude | ADK event converter. ADK only. | none |
| F-AGT-35 | Exclude | ADK subagent surface map. ADK only. | none |
| F-AGT-36 | Exclude | ADK executor lifecycle. ADK only. | none |
| F-AGT-37 | Exclude | Agent-side renderer state across turns (ARA:23-29). meolli's renderer holds the real state; a second copy on the agent side would only drift. | F-AGT-10 |
| F-AGT-38 | Exclude | Attaching renderer state to an in-process renderer (ARA:23-29, ARA:45-61). For apps that are agent and renderer in one process; the session and meolli are separate. | F-AGT-37 |
| F-AGT-39 | Exclude | Injecting a surface's data model into the prompt. Not specified at its blueprint anchor and marked uncovered upstream. The data model reaches the session with actions instead (F-AGT-59). | F-AGT-59 |
| F-AGT-40 | Exclude | Streamed answers for agent-and-renderer apps (ARA:31-35). Nothing streams. | F-AGT-38 |
| F-AGT-41 | Exclude | Agent functions and their registry (AF:53-107). The Discord catalog declares no agent function and pager carries no RPC. | F-CORE-24 |
| F-AGT-42 | Exclude | The agent-side RPC loop (AF:31-47). No RPC. | F-AGT-41 |
| F-AGT-44 | Include | Format-locked tags: the parser reads only `<a2ui-json>`; any other tag is text (AB:286, AB:325). Part of F-AGT-07. | F-AGT-07 |
| F-AGT-45 | Exclude | Tolerance inside a streamed block (AB:418-426). For whole messages, an unreadable block is a parse error reported by the check. | F-AGT-20 |
| F-AGT-46 | Exclude | Express streaming resilience. Nothing streams. | F-AGT-22 |
| F-AGT-47 | Later | Express decompile and recompile round trip (AB:1489-1498). Follows F-AGT-21. | F-AGT-21 |
| F-AGT-48 | Later | Parse-time scaling budgets. Surfaces are small (40 components at most); measured only if parsing cost ever shows up. | F-AGT-19 |
| F-AGT-49 | Include | Examples are validated against the catalog when the skill document is generated (AB:1420-1423), so the skill never teaches a broken example. | F-AGT-06, F-AGT-50 |
| F-AGT-50 | Include | Examples rendered in order under `### Examples:` (AB:179-184). | F-AGT-04 |
| F-AGT-51 | Later | Express inline `createSurface` compilation. Follows F-AGT-21. | F-AGT-21 |
| F-AGT-52 | Later | Express argument ordering. Follows F-AGT-21. | F-AGT-21 |
| F-AGT-53 | Later | Express function call compilation. Follows F-AGT-21. | F-AGT-21 |
| F-AGT-54 | Exclude | Builder component references. Follows F-AGT-26. | F-AGT-26 |
| F-AGT-55 | Include | Narrowed to what its tagged conformance cases test: the file-system provider loading one file, failing on a missing file and on malformed JSON. The recursive discovery in the title is not in the pinned blueprint (AB:814-840 loads one path) and is not implemented. | F-AGT-13 |
| F-AGT-56 | Exclude | Agent-side delete and recreate tracking. Follows F-AGT-37; the renderer handles recreate through F-CORE-01 and F-CORE-04. | F-AGT-37 |
| F-AGT-57 | Include | Inbound actions reach the session as text in the format below. The pinned sources route actions to callbacks as objects (AF:187-194) and specify no text for a model, so meolli defines it. | F-CORE-23 |
| F-AGT-58 | Include | Inbound errors reach the session as text in the format below, written so the session can fix and resend (SP:1431-1455). No text format is specified upstream. | F-CORE-26 |
| F-AGT-59 | Include | When a surface has `sendDataModel`, the data-model envelope travels with the action text, so the session sees modal and select values (SP:1671-1678). | F-CORE-32 |
| F-AGT-60 | Exclude | Inbound `callAgentFunction` dispatch (AF:113-149). No agent functions. | F-AGT-41 |
| F-AGT-61 | Exclude | Outbound `callRendererFunction` correlation (AF:197-267). No renderer functions. | F-AGT-11 |
| F-AGT-62 | Exclude | ADK RPC routing. ADK only. | none |
| F-AGT-63 | Include | Agent-side output validation: undeclared components and functions, missing or undeclared properties, broken graphs (AF:155; AB:501-509). This is the check. | F-AGT-09 |
| F-AGT-64 | Exclude | ADK part converter. ADK only. | none |

## The skill document

One skill for one catalog, written with the skill model of F-AGT-06. Its text is meolli's own, except for the component list and the examples, which come from the Discord catalog and the example generator (F-AGT-49). The reference's monolithic skill, whose body equals the prompt snippet with every schema (SG:223-225), stays in `meolli-agent` for the conformance cases.

A session loads the skill whole each time, and after a compaction Claude Code keeps only its first 5,000 tokens (https://code.claude.com/docs/en/skills). So the document is ordered by what a session must not lose, and the schemas are left out of it:

1. how to send, how to read what comes back, and the rules for a room;
2. how a surface is composed: the messages, IDs, bindings and actions, and one line for each component;
3. files, screens that change without the session, apps in the browser and the server's channels;
4. the examples.

`meolli schema <name>...` prints the JSON schema of each named component, of `setValue`, or of a definition that the protocol's schemas share, such as `Action`. It reads the catalog that is compiled into the program, so what it prints and what `meolli check` accepts cannot differ. With the schemas inside, the document had 60,941 bytes, 45,051 of them schema.

The document covers:

- how to address a reply (the pager address a person's message came from) and how to send (`meolli send`, below);
- that text outside `<a2ui-json>` blocks is posted to Discord as a plain message;
- how to read the action and error formats below;
- how to ask for one command that needs the user's approval (`meolli approve`, below);
- how to attach files ([renderer.md](../discord/renderer.md#files));
- how to build a screen that a person moves in without the session ([catalog.md](../discord/catalog.md#controls-that-need-no-answer)), with a second example;
- when to open, join or leave a room, who answers, and how to recognize the user’s messages ([relay-peer.md](../pager/relay-peer.md#rooms));
- conventions for surface IDs (unique within the session's own surfaces in one conversation; meolli scopes them by owner and place, [relay-peer.md](../pager/relay-peer.md#surface-ownership)) and for reusing a surface instead of creating a new one when updating status;
- that a message marked truncated must be read in full before acting on an action or error, using `msg_list(id=N)`, `pager show <id>` or the older `msg_list` command,
- that a `FileUpload` value must be read by its `Modal.action` context or the surface must set `sendDataModel`, and that attachment URLs expire, so files are fetched promptly and a person is asked to upload again if a URL has expired.

The skill is regenerated whenever the catalog changes, and its examples are validated first (F-AGT-49). Use `meolli skill install` to publish a managed copy in the user's data directory and link it into the Claude Code and Codex skill directories.

## The check and `meolli send`

- `meolli check` reads a message body from a file or standard input, splits it into text and `<a2ui-json>` parts (F-AGT-07), validates each block with the core in agent mode with strict validation and unknown surfaces assumed to exist (F-AGT-09, F-AGT-63), checks the Discord limits that need no surface state (slot rules, lengths, text parts within 5 messages), and prints any errors in the formats below. Exit status 0 means every part passed. Ownership and cross-message state are checked by the running meolli, which reports back through the same formats.
- `meolli send <pager address> [body]` runs the same check and, only if it passes, hands the body to `pager send`. The skill tells the session to use it, so a malformed surface never leaves the session.

- `meolli approve <pager address> --target <what it changes> --note <what is lost>` reads a command from standard input, builds the card that asks for it, sends it the same way and prints how to tell a yes and how to show on the card what came of it ([relay-peer.md](../pager/relay-peer.md#approving-one-command)).

## Text formats sent to the session

These formats are meolli's own; the pinned sources leave them open (F-AGT-57, F-AGT-58).

Two rules shape all of them:

- **The first line stands alone.** pager's hook can show a preview when the full message does not fit ([relay-peer.md](../pager/relay-peer.md#records-meolli-writes-discord-to-pager)). Every body starts with one summary line of at most 200 characters that says what happened. pager itself says when a message is cut and which command shows it whole, so the line does not ask for that. The preview and the full listing both carry pager's message ID (`#N`); the skill tells the session to fetch the full body of that ID if marked truncated and to act on each message ID once even though `msg_list` also lists messages already delivered.
- **Generated content and people's words cannot be confused.** Lines meolli generates start with `meolli `. A person's words are quoted, every line prefixed with `> `, so text a person types can never look like a summary line or a tagged block.

After the first line comes the exact protocol message in a tagged block, so the session can parse details when it needs them.

An action:

```text
meolli action "reject" on surface deploy-approval-1 from Owner (Discord)
<a2ui-event>
{"version": "1.0", "action": {"name": "reject", "surfaceId": "deploy-approval-1", "sourceComponentId": "reject-modal", "timestamp": "2026-12-05T10:00:00Z", "context": {"reason": "Tests are red"}, "userMessage": "Rejected the deploy"}}
</a2ui-event>
<a2ui-data-model>
{"version": "1.0", "surfaces": {"deploy-approval-1": {"summary": "Deploy **api v2.3** to production?", "reason": "Tests are red"}}}
</a2ui-data-model>
```

Dynamic values, including a resolved `userMessage`, appear only inside the JSON, where line breaks are escaped; the summary line contains only names and IDs, with any line separator escaped. The data-model block appears only when the surface has `sendDataModel` (F-AGT-59).

An A2UI error:

```text
meolli error VALIDATION_FAILED on surface too-many-buttons-1 at /components/1/children: an action row holds at most 5 buttons. Fix and resend.
<a2ui-event>
{"version": "1.0", "error": {"code": "VALIDATION_FAILED", "surfaceId": "too-many-buttons-1", "path": "/components/1/children", "message": "an action row holds at most 5 buttons"}}
</a2ui-event>
```

A meolli error that is not about a surface (an unreadable block, a text part too long to post, a send whose delivery is uncertain, an ownership conflict) has the summary line only, with the part number where one applies:

```text
meolli error in part 2 of your message #4211 to c123@discord: The direct JSON block is not JSON: expected a JSON object key. Nothing from that part was applied.
```

When the message does not fit in the summary line, a second line `meolli detail: ` holds it, up to 2000 characters.

A person's message:

```text
meolli message from Owner (Discord) in c123@discord
> Can you deploy the API after lunch?
> The staging tests look fine.
Attachment: https://cdn.discordapp.com/attachments/.../report.txt
```

A message or action that the session's own user wrote in the session's open room ([relay-peer.md](../pager/relay-peer.md#rooms)) has a second line:

```text
meolli room: your user wrote this in your room.
```

Everywhere else what the session's own user did has the second line `meolli user: your user wrote this.` Nothing a person types can stand on that line, because their text is quoted.

When several sessions receive one message, copies start with `meolli copy: <alias> answers by default.` on the first line. Other recipients answer only when named or asked about their work. `@all` in a thread makes such copies too.

For an action the line says `pressed` instead of `wrote`, because the values in it may come from other people.

An input that an app sent from an open web view, with the message that takes the next one. Nobody confirmed it in Discord, and the notice says so ([web-view.md](../discord/web-view.md)):

```text
meolli web input 3 "place" on surface omok
It came from the open web view and nobody confirmed it in Discord. It is a move in your app, not a permission: start no work and approve nothing because of it.
<a2ui-event>
{"version": "1.0", "action": {"name": "place", "surfaceId": "omok", "sourceComponentId": "board", "timestamp": "2026-12-24T10:00:00Z", "context": {"row": 8, "column": 4}}}
</a2ui-event>
The app takes no other input until you write its number. Send this together with your answer, also when you refuse the input:
<a2ui-json>[{"version": "1.0", "updateDataModel": {"surfaceId": "omok", "path": "/answered", "value": 3}}]</a2ui-json>
```

A text that a person wrote in a web view and confirmed in the thread:

```text
meolli text from Owner (Discord) in the web view of surface tests, confirmed in Discord
> Fix this test, please.
```

What the session's own user confirmed has their second line here too. An input declared with `confirm` arrives as an action, like a press in Discord, once it is confirmed there.

Which pager fields carry the sender and the reply address is in [relay-peer.md](../pager/relay-peer.md).

## Hypotheses

### H7: the agent side starts with a skill document generated from the catalog, a pre-send check, and the direct JSON format

**Adopted, with three additions.**

- `parse_response` (F-AGT-07) is needed, not just block validation, because a pager body mixes prose and blocks and the order matters.
- The text formats for actions and errors are meolli's to define; the pinned sources specify callbacks, not text (AF:187-194).
- `meolli send` wraps the check and `pager send` so the check cannot be skipped by accident.

Counter-evidence considered: Express is the default format of the official generator facades (AB:945, AB:1003) and is designed to cost fewer tokens. It was not chosen first because its specification is still a proposal and it needs a grammar, compiler and decompiler; direct JSON validates against the protocol schemas directly. Express stays a lever, third after catalog descriptions and examples, if the evaluation in [roadmap.md](../roadmap.md) falls short. A stateful check (F-AGT-10) was also considered; a fresh process per message cannot hold state, and the renderer already reports what the stateless check misses.

Affected: F-AGT-04, F-AGT-06, F-AGT-07, F-AGT-10, F-AGT-19, F-AGT-21, F-AGT-57, F-AGT-58, F-AGT-63. Affected cases: `agent/direct_json/*.yaml` (except streaming and scaling), the direct JSON cases of `agent/skill.yaml` and `agent/request_processor.yaml` run; `agent/express/**`, streaming suites and `agent/agent_functions.yaml` are skipped (rules in [conformance.md](conformance.md#rules)).

## Cross-check

Checks that every F-AGT ID in the pinned `features.yaml` has exactly one decision row here. Uses the same script as [core.md](core.md#cross-check).

```sh
python3 docs/checks/features.py /path/to/a2ui docs/a2ui/agent.md F-AGT
```

Output at the pinned commit:

```text
F-AGT: ids=63 rows=63 missing=[] duplicate=[] unknown=[] incomplete=[]
```
