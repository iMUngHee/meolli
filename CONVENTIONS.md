# Conventions

The rules code in this repository follows. Each rule is a list item ending with a tag: `[check: <name>]` names the gate check in [scripts/check-config.sh](scripts/check-config.sh) that enforces it (`scripts/check.sh --list` prints the names), and `[unchecked: <reason>]` says what a reviewer judges instead. The gate rejects a rule without a tag. The structure the rules protect is in [ARCHITECTURE.md](ARCHITECTURE.md).

## Sources and order of authority

When rules conflict, the higher source wins, in this order: decisions with a stated reason (the owner's directions, [ARCHITECTURE.md](ARCHITECTURE.md) Decisions and the [scope documents](docs/README.md)); the owner's stated preferences; the published guides below, read for this setup on 2026-12-06; the defaults of the Rust toolchain (rustfmt's style, rustc and clippy defaults).

| Guide | Used for | Not adopted |
|---|---|---|
| Microsoft Pragmatic Rust Guidelines, https://microsoft.github.io/rust-guidelines/guidelines/checklist/ (rule IDs `M-...`) | Lints, crate layout, errors, panics, I/O design, tests | M-MIMALLOC-APPS and M-TARGET-CPU: no measured need yet. The FFI and macro rules: no FFI or macros planned. |
| Rust API Guidelines, https://rust-lang.github.io/api-guidelines/checklist.html (IDs `C-...`) | Naming, conversions, type safety in crate APIs | C-METADATA, C-RELNOTES, C-STABLE: the crates are not published. |
| Conventional Commits 1.0.0, https://www.conventionalcommits.org/en/v1.0.0/ | Commit messages | — |

Existing code is evidence, not precedent: where code and a rule disagree, the code is what changes.

## Structure

- Crates depend on each other only in the directions [gosanja.toml](gosanja.toml) allows, both in their manifests and in their source; a new crate is declared there in the change that adds it. Source: ARCHITECTURE.md, "Layers and dependencies". [check: crate dependencies, crate structure]
- A crate compiles only its own files: no `#[path]` attribute and no `include!()`; `include_str!` and `include_bytes!` for data are fine. A spliced file would cross a crate boundary that neither dependency check sees. [check: banned:path-attribute, banned:include-macro]
- `meolli-a2ui` and `meolli-discord-render` do no I/O: no files, sockets, processes or environment reads. They take bytes or values from their caller and return values (M-IMPL-IO). [check: rust lints]
- Each piece of persisted state and each external system has one owning crate (ARCHITECTURE.md, "Components" and "Boundaries"), and other crates go through its API instead of reaching the database, Discord or pager directly. [unchecked: until those crates exist the crate graph cannot show a bypass; review checks new code against the Boundaries table]

## Semantics

- External input (A2UI JSON from agents, Discord payloads, pager records, configuration) is parsed once at its boundary into a precise type, and code inward takes that type, never raw strings or `serde_json::Value` (M-STRONG-TYPES, C-NEWTYPE). [unchecked: review judges which values cross a boundary and whether their types carry the invariant]
- Library crates return errors as structs or enums that implement `std::error::Error` and keep the distinctions a caller can act on (M-ERRORS-CANONICAL-STRUCTS, C-GOOD-ERR); the `meolli` binary may use a catch-all error type at its top level (M-APP-ERROR). [unchecked: review judges whether an error loses a distinction its caller needs]
- A detected programming error panics with a message saying what was violated; an expected failure, including anything an agent or Discord can cause, is an error value (M-PANIC-ON-BUG, M-PANIC-IS-STOP, M-PANIC-MESSAGE). [unchecked: review judges whether a failure is a bug or an expected condition]
- Public types implement `Debug` (M-PUBLIC-DEBUG, C-DEBUG). [check: rust lints]
- `unsafe` code is not used (M-UNSAFE). [check: rust lints]

## Implementation

- I/O and system calls with side effects in the I/O crates sit behind a seam tests can replace, such as the fake Discord server or a store opened on a temporary path (M-MOCKABLE-SYSCALLS). [unchecked: review judges whether a new effect can be exercised without the real system]
- Test-only helpers in a library crate are behind a `test-util` feature or in the crate's tests (M-TEST-UTIL). [unchecked: no lint tells test helpers from production code; review checks new public items]
- A claim that a change is faster comes with a measurement on a representative input under the same build (M-HOTPATH). [unchecked: review asks for the measurement]

## Idiom and style

- Code is formatted by rustfmt with its default style. [check: rust format]
- The workspace lint set in [Cargo.toml](Cargo.toml) is M-STATIC-VERIFICATION's: the clippy groups `cargo`, `complexity`, `correctness`, `pedantic`, `perf`, `style`, `suspicious`, its listed restriction lints, and its rustc lints, all as errors in the gate. `cargo_common_metadata` is off because the crates are never published. [check: rust lints]
- A lint is overridden only on the item that needs it, with `#[expect(lint, reason = "...")]`, never `#[allow]` (M-LINT-OVERRIDE-EXPECT); generated code and macro output are the exception. [check: rust lints]
- Comments say what the code cannot: why, constraints, trade-offs; they describe the code as it is and never cite plans, sessions or the change in progress. [unchecked: review judges comment content]
- Commit messages follow Conventional Commits 1.0.0 with a short imperative subject. [unchecked: the gate reads the tree, not commit messages; review checks the message]

## Tests

- A test observes behaviour at a public boundary and does not restate the implementation (M-TAUTOLOGICAL-TESTS); integration tests live in the crate's `tests/` directory (M-INTEGRATION-TESTS). [unchecked: review judges what a test asserts]
- Tests pass in every tier; a test that passes only on retry is a failure. [check: rust tests, rust doctests]
- What the web view runs outside of Rust, the Worker in its real runtime, the page and the test sky, has its tests beside it in `web/`, and both documents build. [check: web tests]
- The conformance harnesses run exactly the cases the conformance rules select: the core's tests come only from `crates/a2ui/tests/conformance/selection.json` and the agent tooling's from `crates/agent/tests/conformance/selection.json`, which must equal what `docs/checks/conformance.py --write-selection` and `--write-agent-selection` produce, and every selected case runs once and passes. The same binary replays every `node_resolution` scenario (`replay::` tests), and a scenario is left out only through the replay harness's exclusion table with a reason. [check: conformance selection, rust tests]
- A harness handler checks every key a case or step may carry and fails on any other, as the upstream harness guide's strict dispatch rule says, so a case is never passed on keys the harness ignores. [unchecked: review compares each handler's key tables with the suite and conformance_schema.json]

## Dependencies and pinned sources

- Dependencies come from crates.io under a licence listed in [deny.toml](deny.toml), with no known advisory; a new licence or source is added there with its reason. [check: dependency policy]
- A crate declares no dependency it does not use; cargo's `unused_dependencies` lint is denied for the workspace. [check: rust lints]
- The A2UI schemas embedded in `crates/a2ui/schemas/` are unchanged copies of the pinned originals, and `NOTICE` names the pinned commit. [check: embedded schemas]
- Code and checks read the pinned upstream sources only through `python3 scripts/sources.py path <name>`, which refuses a checkout that is not exactly the pinned commit. [unchecked: no check sees how a script locates its input; review checks new readers]
- The scope documents stay consistent with the pinned sources and with each other: one decision row per feature ID, one row per Discord component field, conformance rules that match their table and every case, fixtures that exist, catalog examples that give their expected results, links that resolve, and a baseline table that matches docs/sources.yaml. [check: scope features, scope fixtures, scope conformance, scope catalog, doc links, source baseline]

## Corrections and upkeep

- When a change is corrected for a mistake, remove the mistake at the first level that holds: structure, an API or a type, then a lint or a banned pattern whose message names the alternative, then a test, and prose last; before relying on a new check, show it failing on the real mistake and passing the closest legitimate change. [unchecked: review judges which level holds; the proof is part of the change]
- New code follows these rules even where old code does not; old violations a check counts stay in its ratchet baseline until the code around them changes. [check: banned patterns]
- A correction the gate cannot catch yet is recorded in `LESSONS.md` at the repository root, created with its first entry: what went wrong, the reason given, the evidence, and what would enforce it. On its second occurrence it becomes a check or a rule here, and the entry is removed in the same change. [unchecked: whether a mistake recurs is a reviewer's judgment]
- A rule, check, lesson or document is removed once the mistake it guards against has become impossible or the code it describes is gone; a rule's tag and its check are retired together. [unchecked: whether a guarded mistake is still possible is a reviewer's judgment; the rule tags check only keeps every remaining rule tagged]
- An index flag that hides changes from `git status` (assume-unchanged, skip-worktree) is not used in this repository, because the pre-push hook and the pass record would check a tree other than the one committed. [check: index flags]
- Shell scripts in the gate pass shellcheck. [check: shell scripts]
