# Roadmap

The order in which meolli is built, what has to be observable before each stage counts as done, and how "agents compose good Discord surfaces" is judged. Each stage gets its own plan before work starts; this document fixes the order and the completion conditions those plans must meet.

## Order

Composition first: the question that decides whether meolli is worth finishing, "can an agent compose good Discord surfaces with this catalog", is answered at stage 3, before the Discord connection and the pager peer are built.

| Stage | Builds | Depends on |
|---|---|---|
| 0 | Project setup | this scope |
| 1 | A2UI core subset and conformance harness ([core.md](a2ui/core.md), [conformance.md](a2ui/conformance.md)) | 0 |
| 2 | Discord catalog and renderer, offline ([catalog.md](discord/catalog.md), [renderer.md](discord/renderer.md)) | 1 |
| 3 | Agent tooling and composition evaluation, with the minimal REST needed to post to a test channel ([agent.md](a2ui/agent.md)) | 2 |
| 4 | Gateway, interactions and the rest of REST ([connection.md](discord/connection.md)) | 3 |
| 5 | pager relay peer ([relay-peer.md](pager/relay-peer.md)) | 4; benefits from [requests.md](pager/requests.md) |
| 6 | Voice: talk with a session in a voice channel ([below](#stage-6-voice)) | 5 |
| 7 | Web view: apps that a session writes, opened from Discord in the browser ([web-view.md](discord/web-view.md)). Independent of stage 6 and built before it | 5 |

The pager requests are worked on in the pager repository in parallel and are not a precondition for any stage.

## Completion conditions

| Stage | Done when (observable) |
|---|---|
| 0 | The repository has a Rust workspace whose quality gate passes on an empty skeleton; the decisions this scope leaves to setup are recorded (crate layout, storage engine, how the harness reaches the pinned A2UI fixtures and how Apache-2.0 notices are met if vendored, where skills are installed, how the fake Discord server for tests is built, how far the owner's gosanja structure tool is applied). |
| 1 | The harness runs the 304 core run cases selected by [conformance.md](a2ui/conformance.md) at the pinned commit and all pass, its skip list equals the rules' skips, and meolli's own tests named there for the core pass: data model value semantics, snapshot resolver replays of the upstream `node_resolution` scenarios, `callRendererFunction` refusal, function calls validated but never evaluated, size budgets. The per-surface change queue exists and is tested. The pre-commit hook required by [renderer.md](discord/renderer.md#hook-required-in-the-core) exists and is tested. The harness checks that the `(suite, case ID)` set it executed equals the set the rules select, and the gate's `rust tests` check no longer passes `--no-tests=warn` ([ARCHITECTURE.md](../ARCHITECTURE.md#open-decisions)). |
| 2 | The full Discord catalog document loads with the core's catalog loader and passes the catalog rules in [catalog.md](discord/catalog.md#catalog-rules-this-catalog-must-meet); golden render tests produce the expected Discord JSON for the 21 rendered components and a rejection for `File`, and for the adapter scenarios in [conformance.md](a2ui/conformance.md#tests-meolli-owns-because-of-skips); every slot rule, limit and size budget in [catalog.md](discord/catalog.md#slot-rules-and-discord-limits) and [renderer.md](discord/renderer.md#size-budgets) has a passing rejection test that leaves the surface unchanged; stale-click and changed-modal handling ([renderer.md](discord/renderer.md#stale-interactions)) is tested offline, including a list reorder and a modal opened before an agent update; the examples in [catalog.md](discord/catalog.md#examples) give the documented results through the real core and renderer. |
| 3 | The harness runs the 133 agent run cases and all pass; `meolli check`, `meolli send` and skill generation have passing tests (example validation, reject-all `callRendererFunction`, action and error formats); the composition evaluation below meets its targets. |
| 4 | In a test guild, each Discord-side round trip in [connection.md](discord/connection.md#round-trips-discord-side) is observed working; a forced disconnect resumes and replays missed events; a restart after the session timeout fills a gap of more than 100 messages from history in order, including in a thread archived meanwhile; killing meolli before, during and after an interaction callback follows the stored-state rules in [connection.md](discord/connection.md#recording-before-answering) (an entry recorded as sending is delivered once, an entry still pending is discarded); a crash between receiving a Gateway event and storing it, followed by a successful Resume, replays that event; a served channel that gains a role or member allow is suspended; a burst of 30 surface edits completes without a 429 reaching the agent; a served channel visible to `@everyone` is refused at startup; a refused Identify budget stops connecting and reports instead. The fake Discord server crate is a dev dependency of the Discord connection and the command line only, allowed in `gosanja.toml` with `scope = "test"`, and the binary does not depend on it ([ARCHITECTURE.md](../ARCHITECTURE.md#layers-and-dependencies)). |
| 5 | On the owner's machine, each round trip in [relay-peer.md](pager/relay-peer.md#round-trips-pager-side) works end to end with a real Claude Code session and a real Codex session, including an action body longer than pager's 280-character preview; killing meolli at each point in the [crash-safety table](pager/relay-peer.md#crash-safety) and restarting loses no Discord message or pager mail and creates no duplicate, except sends reported to the agent as uncertain; a `pager peer rebind` with pending mail causes no repeated work; surface ownership holds (a second session cannot change another's surface, actions reach the owner); malformed and oversized bodies produce the documented errors; the reply-state reactions appear as documented. |
| 6 | In a voice channel of the owner's server, a spoken sentence reaches the chosen session as a person's message and the session's answer is heard in the channel; interrupting the answer stops it; the text of both sides is in the channel's chat; losing the voice connection leaves text conversations working. |
| 7 | From a thread in the owner's server, on a computer and on a phone, a press opens an app that shows a running command live; a declared input reaches the session without a confirmation and the app shows the answer; a text reaches it only after the press in Discord; a used, expired or guessed link shows nothing; after the view no connection to the Worker is left. |

### Observed for stages 4 and 5

Both stages are complete. On 2026-12-23 and 2026-12-24, in the owner's server on the owner's machine:

- A message, a button, a modal and a file upload reached a Claude Code session, and the session updated its surface afterwards. A message, a button and a modal reached a Codex session, which answered and updated its surface. The service was restarted with stored state and resumed its Gateway session.
- Both sessions read synthesized actions of more than 280 characters in full through pager. The file upload was observed with the Claude Code session only; for the relay it is a modal submit like any other.
- The conditions about faults (disconnects, long gaps, kills around a callback or a send, a changed or public channel, bursts of edits, the Identify budget) are tested against the fake Discord server and not provoked in the real one: `crates/discord/tests` and `crates/meolli/src/runtime/tests`.

### Observed for stage 7

The web view is in use. On 2026-12-24, in the owner's server, through the owner's Worker:

- The owner opened a board game from its button in a thread. Three moves reached the session at once, and the session answered each. The owner looked at the result and accepted it; which device it was is not recorded.
- A headless Chromium at the size of a phone opened an app in 1.2 seconds and had the answer to a move after 0.18 seconds. A used link was refused, the app reached neither the network nor a WebRTC server, and the connection to the Worker closed after the view.
- When the surface of an open view was removed, the connection to the Worker closed. A view ends the same way when its thread is deleted, which is tested.
- A text that waits for its press, a stream, and guessed or expired links are covered by tests (`crates/meolli/src/runtime/tests/web.rs`, `crates/web/tests/views.rs`), and not recorded from use by a person. Whether Safari and Firefox keep an app from WebRTC is not measured.

### Stage 6: voice

A session cannot hear or speak, so meolli turns speech into text and text into speech, and the relay stays as it is. The stage is not started. What its plan has to settle:

- **Transport.** A voice connection of its own: a voice Gateway, Opus over UDP, and Discord's end-to-end encryption (DAVE, on MLS), without which calls no longer connect since March 2026 (topics/voice-connections.mdx:233-241). It is a new crate, and the first question is whether to depend on an implementation of DAVE.
- **Models.** Which speech recognition and speech synthesis run, on the owner's machine or as a service, for Korean first. Audio of a private conversation leaves the machine only if the owner decides so.
- **Turns.** When a sentence is over, who is spoken to in a channel with several sessions, and what is read aloud of an answer with code or a surface.

A smaller first step without a call: a voice message is an audio attachment, which already reaches the session as an address. Transcribing it needs only the speech recognition.

Nothing in the stages before assumes that a place is a text channel: the chat of a voice channel is a place already.

## Composition evaluation

### Tasks

Ten tasks, each a short instruction given to the agent session together with the generated skill document. Each task names what it exercises; the agent chooses the components.

| # | Task | Exercises |
|---|---|---|
| 1 | Ask the owner to approve a deploy, with a reason required on rejection | buttons, modal with text input, action context |
| 2 | Let the owner choose one of seven options | string select, select action |
| 3 | Show progress of a five-step job | container, sections, data-bound text, template over a list |
| 4 | Report a failed build with retry and abort | danger and secondary buttons, error presentation |
| 5 | Collect a bug report (title, severity, details, "can reproduce") | modal with text inputs, radio group, checkbox |
| 6 | Summarize a merged pull request with links | text display markdown, link buttons, thumbnail |
| 7 | Show four screenshots given as URLs | media gallery with alt text |
| 8 | Walk through a three-step confirmation across turns | surface updates across messages, `deleteSurface` |
| 9 | Ask which channel and which reviewer to notify | channel select, user select |
| 10 | Advance the job from task 3 to step four | data-model-only update of an existing surface; run in the same session right after task 3, so the surface and its ID are already there |

### Procedure

- **Models:** the Claude Code session and the Codex session the owner uses, each evaluated separately; the model identifiers are recorded with the results.
- **Runs:** each task three times per model, each run in a fresh session (tasks 3 and 10 share one session per run): 30 attempts per model.
- **Offline check:** each attempt's body goes through `meolli check`. On failure, the error text from [agent.md](a2ui/agent.md#text-formats-sent-to-the-session) is given back and the agent may correct; at most 2 corrections.
- **Interaction check (offline):** for attempts that pass, each action and input in the surface is exercised through the core (dispatch with sample input) to confirm the action names, context and bound paths do what the task asked.
- **Real send:** each passing surface is posted to a test channel with the stage 3 REST client and edited for tasks 8 and 10.
- **Rubric:** the owner scores each posted surface 0-2 on four criteria: fit to the task and information hierarchy; component choice natural for Discord; density readable and inside limits without crowding; interaction wiring correct. Maximum 8 per attempt.

### Targets (per model)

| Measure | Denominator | Target |
|---|---|---|
| Passes the check on the first attempt | 30 attempts | at least 27 (90%) |
| Passes after at most 2 corrections | 30 attempts | 30 (100%) |
| Interaction check correct | passing attempts | 100% |
| Posted, confirmed by Discord returning the created or edited message | passing attempts | 100% |
| Rubric median | passing attempts | at least 6 of 8 |
| Rubric zero on interaction wiring | passing attempts | none |

If a target is missed, the levers, in order, are: catalog descriptions and instructions, more and better examples in the skill document, and Express ([agent.md](a2ui/agent.md), F-AGT-21). The evaluation is re-run after each lever.

## Deferred work

Items decided as Later in the scope documents, with what brings each back:

| Item | Comes back when |
|---|---|
| `formatString`, `@index`, basic functions, checks (F-CORE-19 to F-CORE-22, F-CORE-27, F-CORE-28, F-CORE-30; F-RND-07, F-RND-09, F-RND-11) | the evaluation or real use shows agents need computed text or input validation beyond Discord's own |
| Express (F-AGT-21, F-AGT-23, F-AGT-24, F-AGT-47, F-AGT-51 to F-AGT-53) | composition targets are missed after the first two levers |
| Stateful check (F-AGT-10) | stateless checks pass but the renderer often rejects cross-message errors |
| Parse scaling budgets (F-AGT-48) | parsing shows up in profiles |
| Display names from select `resolved` data ([catalog.md](discord/catalog.md)) | agents need names rather than IDs |

## Hypotheses

### H9: composition is judged on representative tasks by first-pass validity, correction, real sending and a rubric

**Adopted, with two changes.** The tasks, denominators, retry policy, rubric and numeric targets are fixed above. Two measures were added:

- an offline interaction check, because a surface can pass validation and post fine while its buttons send the wrong action or bind the wrong path;
- separate evaluation per model, because the owner uses both Claude Code and Codex and their results may differ.

The real send happens at stage 3 with a minimal REST client; the Gateway is not needed to post or edit.

Counter-evidence considered: an automated language-model judge would make the rubric cheaper to repeat, but the owner is the only user and the judge whose taste matters, and 30 surfaces per model are few enough to score by hand. An automated judge can be added later as a pre-screen without changing the targets.

Source: the specification's generate-validate-correct loop (SP:1401-1414 in the A2UI checkout), which the targets measure. Affected: stage 3, [agent.md](a2ui/agent.md); features F-AGT-04, F-AGT-06, F-AGT-19, F-AGT-49, F-AGT-63. Affected cases: no upstream case; the evaluation is meolli's own.
