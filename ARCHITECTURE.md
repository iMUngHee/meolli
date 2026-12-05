# Architecture

meolli lets people and agents talk over Discord: agents compose A2UI v1.0 surfaces from a catalog of every Discord component type, meolli renders them as Discord messages and returns clicks and input to the agent over the pager relay. What it implements and why is decided in the [scope documents](docs/README.md); this document is the structure the code follows.

**Status: provisional.** The repository is in stage 1 of [docs/roadmap.md](docs/roadmap.md): the core holds its data model, catalogs, validation and message processor (stages 1a and 1b); actions and resolution follow (1c). The target below is the intended design; each stage corrects it in the change that proves part of it wrong.

## Components

| Component | Crate | Owns | Stage | State |
|---|---|---|---|---|
| A2UI core | `meolli-a2ui` ([crates/a2ui](crates/a2ui)) | Message parsing and validation, surfaces and their data models, resolution of a surface into a tree, action and error messages. No I/O and no Discord knowledge ([docs/a2ui/core.md](docs/a2ui/core.md)). Errors in `error.rs`, JSON Pointers and the data model in `pointer.rs` and `data_model.rs`, catalogs and component validation in `catalog.rs`, the embedded v1.0 schemas in `schema.rs` and `crates/a2ui/schemas/`, envelope parsing in `message.rs`, graph checks and validation settings in `validation.rs`, surfaces and the message processor in `processor.rs`, binding resolution in `binding.rs`. | 1 | stages 1a, 1b |
| Command line | `meolli` ([crates/meolli](crates/meolli)) | Process lifetime, configuration, and wiring the other crates together; `meolli check`, `meolli send`, `meolli skill install`. | 0 | skeleton |
| Discord catalog and renderer | `meolli-discord-render` | The catalog document, resolved surface to one Components V2 message, the Discord check before commit, interactions back to nodes ([docs/discord/catalog.md](docs/discord/catalog.md), [docs/discord/renderer.md](docs/discord/renderer.md)). | 2 | target |
| Agent tooling | `meolli-agent` | The skill document, the offline check and the text formats sessions receive ([docs/a2ui/agent.md](docs/a2ui/agent.md)). | 3 | target |
| Discord connection | `meolli-discord` | REST from stage 3 (post and edit to a test channel), then Gateway, interactions and the rest of REST at stage 4 ([docs/discord/connection.md](docs/discord/connection.md)). | 3, 4 | target |
| Persistent state | `meolli-store` | The SQLite database and every persisted record: surfaces and revisions, interaction states, send markers, the replay journal, cursors, the Resume checkpoint. | 4 | target |
| pager relay peer | `meolli-relay` | Being the pager peer `discord`, routing, crash-safe delivery both ways ([docs/pager/relay-peer.md](docs/pager/relay-peer.md)). | 5 | target |
| Fake Discord server | `meolli-discord-fake` | An in-process HTTP and WebSocket server for tests of `meolli-discord`; never a production dependency. | 4 | target |

All crates are siblings under `crates/` (Microsoft Pragmatic Rust Guidelines M-CRATES-FLAT-FOLDER) and take common settings from the workspace [Cargo.toml](Cargo.toml) (M-CARGO-WORKSPACE).

## Layers and dependencies

The core sits at the bottom and knows nothing of Discord or transport; the Discord renderer and the agent tooling build on it without I/O; the I/O crates (`meolli-discord`, `meolli-store`, `meolli-relay`) sit above; the binary wires everything. The cut keeps the parts the conformance suites and golden tests exercise free of I/O, so they run offline and deterministically, and keeps each kind of I/O in one crate.

The allowed directions are data in [gosanja.toml](gosanja.toml), the only copy. It declares the crates that exist; a change that adds a crate declares it there in the same change. Target directions for the crates later stages add:

| From | May depend on |
|---|---|
| `meolli` | every crate except `meolli-discord-fake` |
| `meolli-discord-render` | `meolli-a2ui` |
| `meolli-agent` | `meolli-a2ui`, `meolli-discord-render` |
| `meolli-discord` | `meolli-store`; `meolli-discord-fake` as a dev dependency only (`scope = "test"`) |
| `meolli-relay` | `meolli-store`, `meolli-discord`, `meolli-discord-render`, `meolli-a2ui` |
| `meolli-a2ui` | none |

Two checks read the policy ([CONVENTIONS.md](CONVENTIONS.md)): `crate dependencies` compares it with the dependencies the manifests declare, and `crate structure` compares it with the references gosanja v0.6.0 finds in the source. A `#[path]` attribute or `include!()` could compile one crate's file inside another without either check seeing a dependency, so both are banned ([scripts/check-data/banned-patterns.tsv](scripts/check-data/banned-patterns.tsv)).

## Boundaries

| Boundary | Where external input is parsed | Rule | Supported route across |
|---|---|---|---|
| No I/O in the core | — | `meolli-a2ui` takes and returns values; file, socket, process and environment APIs are lint errors there ([crates/a2ui/clippy.toml](crates/a2ui/clippy.toml), M-IMPL-IO). JSON Schemas are embedded and resolve in memory. | The caller reads the bytes and passes them in. The conformance harness under `crates/a2ui/tests/` reads the pinned checkout with an `#[expect]` that names this reason. |
| Agent messages | `meolli-a2ui` parses A2UI JSON into typed messages once; nothing downstream sees raw JSON. | Untrusted: sizes and budgets in [docs/discord/renderer.md](docs/discord/renderer.md#size-budgets) apply before work. | Through the core's parse functions only. |
| Discord payloads | `meolli-discord` parses Gateway events and REST responses into types. | Only that crate talks to Discord. | Other crates call its API. |
| pager records | `meolli-relay` parses relay records. | Only that crate runs `pager relay`. | Other crates call its API. |
| Persistent state | `meolli-store` owns the database file and every transaction. | A state change that spans several records is one store operation ([docs/pager/relay-peer.md](docs/pager/relay-peer.md#crash-safety)). | Store operations, never direct SQL elsewhere. |
| Bot token | Read once at startup by `meolli` from its configuration or environment. | Never logged, never written to the store. | Passed to `meolli-discord` at construction. |

## Extension paths

- **A new crate** at the stage that needs it (the `meolli-stage` skill walks through it): add `crates/<name>` with `version.workspace = true` and the other workspace fields as in [crates/a2ui/Cargo.toml](crates/a2ui/Cargo.toml), add it to the workspace members, declare its module and allowed directions in [gosanja.toml](gosanja.toml) following the target table above, and update the Components table.
- **A new check**: register it in [scripts/check-config.sh](scripts/check-config.sh) with a hint that says how to fix a failure, tag the rule it enforces in [CONVENTIONS.md](CONVENTIONS.md), and prove it with a planted violation and the closest legitimate change.
- **A moved pin**: the `meolli-baseline` skill, which carries out "Updating the baseline" in [docs/README.md](docs/README.md#updating-the-baseline).
- **A new pinned source**: add it to [docs/sources.yaml](docs/sources.yaml) and the baseline table in [docs/README.md](docs/README.md#source-baseline) together, then `python3 scripts/sources.py fetch <name>`.

## Decisions

| Decision | Reason |
|---|---|
| One crate per component, each added at the stage that builds it; only `meolli-a2ui` and `meolli` exist now | Cargo then enforces the direction of every edge, and no empty crate has to be maintained before its stage. gosanja holds judgments on modules with no files, so the policy declares only crates that exist. |
| `gosanja.toml` is the only dependency policy, checked by gosanja v0.6.0 in the full tier and against declared dependencies in the fast tier | The owner chose to keep structure with gosanja. Its source-reference view misses dependencies declared but unused, which the manifest check covers from the same file. |
| Pinned sources are fetched into a cache outside the repository by [scripts/sources.py](scripts/sources.py), not vendored | Every worktree shares one cache, the repository stays small, and nothing is redistributed, so the Apache-2.0 notice condition does not arise for test fixtures. The cache is accepted only at the pinned commit with a clean tree. |
| SQLite through `rusqlite` with its bundled feature, from stage 4 | The scope requires several records to change in one transaction; SQL transactions give that directly, and `sqlite3` can inspect the file. Bundled SQLite avoids depending on the system library. |
| The skill document is written by `meolli skill install` to `~/.local/share/meolli/skills/meolli/SKILL.md` and linked from `~/.claude/skills/meolli` and `~/.agents/skills/meolli`, at stage 3 | The owner's other vendored skills are installed the same way; the owner's configuration sources stay untouched. |
| MIT OR Apache-2.0 | The usual dual licence of the Rust ecosystem, as in the owner's other Rust projects. |
| The Gateway is implemented on `tokio-tungstenite`, without a Discord library | One bot in one guild needs a small part of the Gateway; the scope decided on implementing the core, renderer and agent side without unofficial SDKs, and the same holds here. |
| The fake Discord server is the dev-only crate `meolli-discord-fake`: in-process HTTP and WebSocket (axum, tokio-tungstenite), response shapes checked against `openapi.json` from `discord/discord-api-spec`, added as the fourth pinned source when stage 4 starts | Rate limits, 429 bursts, Resume and crash points need a server the test controls; checking its shapes against the published OpenAPI document keeps the fake honest. |
| JSON Schema 2020-12 validation uses the `jsonschema` crate with its default features off (no file or HTTP resolution) | The v1.0 schemas use `unevaluatedProperties`, `if`/`then` and `propertyNames`; a hand-written subset would be the largest and least certain part of stage 1. Turning the retrieval features off keeps validation in memory (F-CORE-44). |
| The v1.0 schemas the core needs are copied byte for byte into `crates/a2ui/schemas/` with Apache-2.0 `LICENSE` and a `NOTICE` naming the source commit, and embedded with `include_str!` | F-CORE-44 requires embedded schemas; copying unchanged files keeps the notice obligation simple, and the `embedded schemas` check proves they still equal the pin. Test fixtures are not copied; they stay in the source cache. |
| A catalog's references to the common types are copied into its `$defs` when it loads (`Catalog::resolved_schema`); the common types' reference to the catalog's function union becomes a call envelope | The blueprint checks a v1.0 call in a component schema only as an envelope, so a call into another catalog is not rejected; calls that run in the catalog are then checked against their function definitions. The copy also makes the resolved schema self-contained. |
| A catalog without `protocolVersion` loads as a pre-v1.0 catalog | `a2ui_core.blueprint.md` ("Optional protocolVersion") makes an absent version a distinct pre-v1.0 state that fails closed for a v1.0 surface; stage 1b enforces that when catalogs meet surfaces. |
| The official conformance cases run as one Rust test each (`libtest-mimic`, YAML 1.2 through `saphyr`) from `crates/a2ui/tests/conformance/selection.json`, which `docs/checks/conformance.py --write-selection` generates | The harness guide requires a YAML 1.2 parser (the suites use anchors and aliases) and strict dispatch. Building tests only from the generated selection, with the `conformance selection` check comparing the selection, the rules and the registered tests, proves that exactly the selected cases run. Actions not built yet are ignored with a reason in the harness's `UNSUPPORTED` table, which must shrink to empty by the end of stage 1. |
| Unused dependencies fail through cargo's own `unused_dependencies` lint, denied in `[workspace.lints.cargo]` | A native check, run by every cargo build in the gate, needs no extra tool; cargo-shear and cargo-machete were the alternatives. |
| `MessageProcessor` validates each message before it changes anything and returns what it produced: `Outcome` (outbound messages, changed surfaces) or `Rejection` (the error, every message produced including the protocol `error` message, and the surfaces earlier messages changed) | The core stays free of I/O (M-IMPL-IO) while a caller can still send the refusal the protocol requires; an inline `createSurface` that fails creates no surface. |
| Without a `ValidationConfig` the processor skips topology checks and unknown-element rejection but checks duplicate IDs, schemas, composition and catalog resolution; `STRICT`, `RELAXED` and `PHASE_ONE` presets and a per-call configuration cover the rest | The blueprint's rules (`a2ui_core.blueprint.md`, "Graph Validation Runs Before Mutation"), so the same payload validates the same way as in the reference SDKs. |
| Error messages use the reference SDKs' wording ("Missing root component", "Dangling reference", "Unrecognized function", "Catalog not found", "Global recursion limit exceeded") | The harness guide asks SDKs to share one error vocabulary; agents read these messages to correct themselves. |
| A bare envelope key (`catalogId`, `metadata`, `accessibility`, `checks`) on a v1.0 component is the envelope unless the component's schema declares it as its own property; a schema that also declares `id` inline and gives the key the envelope's own shape inlines the standard mixin | The blueprint's transition dual-read, as the `message_processor_v1_0.yaml` cases pin it down. |
| A catalog's resolved schema holds the common types it uses under their own names in `$defs` (a catalog's own definition of a name wins), and the call envelope under its own name | Catalogs may refer to a common type as a local `#/$defs/<name>`, which the reference SDKs resolve; keeping the envelope apart from the catalog's `anyFunction` keeps calls into other catalogs from being rejected by the component's catalog. |
| The conformance harness prepares catalogs the way the reference harness does (the published basic catalog always present, stand-ins for catalog IDs a `createSurface` names, protocol versions from the case or the message), in the test code only | The suites assume that preparation; keeping it out of the catalog loader keeps production loading strict. |
| `conformance selection` compares the harness's actual per-test results, read from nextest's experimental `libtest-json` output, with the selection | Registering a test is not running it; the per-test results prove that every selected case ran once and either passed or was ignored through `UNSUPPORTED`. |
| Scope-document checks run in the gate | The scope documents are decisions against pinned sources; the checks in [docs/checks](docs/checks) keep them consistent as they change. |

## Current, target and debt

New project: the current structure is the skeleton (two crates, no behaviour); the target is the Components table. There is no debt yet: no ratchet baseline, no layer debt, no audit record.

## Open decisions

Each entry would change what someone does next. An entry leaves this list when it is decided, into Decisions above or into the check that carries it.

| Decision | Evidence | Mechanisms | Proposal |
|---|---|---|---|
| Re-review the scope against upstream at each stage start | `python3 docs/checks/upstream.py --no-fetch` on 2026-12-06: A2UI is 15 commits past the pin, Discord docs 1 commit, pager unchanged; no A2UI SDK release tag points past the pin, so the A2UI pin stays (`docs/sources.yaml` policy) | The `meolli-baseline` skill | Run it when the stage 1b and stage 2 plans start; the Discord commit changes only `developers/events/webhook-events.mdx`, which meolli does not use. |
| Verification beyond ordinary tests | Untrusted agent JSON enters the core (fuzzing target); data-model pointer updates have a large input space (property tests); crash-safety orderings in stages 4 and 5 (fault injection, possibly model checking); cargo-mutants is installed | `proptest` 1.12.0, cargo-fuzz, cargo-mutants, the `advanced-verification` procedure | The owner decides per stage; propose fuzzing the parser at stage 1. |
| Golden and CLI test tools | Stage 2 needs Discord JSON goldens for 21 components; stage 3 needs CLI tests | `insta` 1.49.0; `assert_cmd` 2.2.2 | Decide in the stage 2 and 3 plans. |
| HTTP client for stage 3 REST | Stage 3 posts and edits with a minimal REST client before the Gateway exists | `reqwest` 0.13.5 or `hyper` 1.13.0 directly | Decide in the stage 3 plan. |
| Crash points in stage 4 tests | Stage 4 kills meolli before, during and after interaction callbacks | `fail-parallel` 0.6.0, or crash points of meolli's own behind a test feature (M-TEST-UTIL) | Decide in the stage 4 plan. |
| Live tests | Stages 3 to 5 need a real test guild, a bot token and real Claude Code and Codex sessions; none can run in the gate | A documented manual tier: commands, prerequisites, how to read a failure | Write it with the stage 3 plan. |
| Structured logging | M-LOG-STRUCTURED; stage 4 needs diagnostics without logging the token | `tracing` 0.1.44 | Decide in the stage 3 or 4 plan. |
| pager rework | The owner may rework pager; [docs/pager/requests.md](docs/pager/requests.md) lists what meolli wants | `docs/checks/upstream.py` reports relay protocol changes | Re-review [docs/pager/relay-peer.md](docs/pager/relay-peer.md) before stage 5. |
