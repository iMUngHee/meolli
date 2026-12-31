# meolli

meolli lets people and agents talk over Discord. Agents compose A2UI v1.0 surfaces from a catalog of every Discord component type; meolli renders them as Discord messages and returns clicks and input to the agent over the pager relay. It is a Rust workspace built stage by stage ([docs/roadmap.md](docs/roadmap.md)); stage 1 (the A2UI core) is complete: the core holds its data model, catalogs, validation, message processor, snapshot resolver, action dispatch and change queue, runs the official conformance cases for them and replays the upstream node-resolution scenarios; stage 2 (the Discord catalog and renderer) is complete: `meolli-discord-render` holds the full Discord catalog document, checks every candidate surface against Discord's rules before commit, renders resolved surfaces as Discord messages and modals, and decides clicks and modal submits on them, all offline; stage 3 (agent tooling and composition evaluation) is complete: `meolli-agent` holds catalog providers, pruning, prompt and skill generation, and the Direct JSON parser. All 133 selected agent conformance cases pass, and both models met the [composition targets](docs/a2ui/composition-evaluation.md); stages 4 and 5 (the Discord connection and the pager relay) are complete and run in the owner's server ([what was observed](docs/roadmap.md#observed-for-stages-4-and-5)); stage 6 (voice) is not started; stage 7 (the web view) is built and in use in the owner's server through a real Worker ([what was observed](docs/roadmap.md#observed-for-stage-7)).

Read before changing anything:

- [ARCHITECTURE.md](ARCHITECTURE.md): components, the dependency policy, boundaries, extension paths, decisions and open decisions.
- [CONVENTIONS.md](CONVENTIONS.md): the rules, each tagged with the check that enforces it or what review judges.
- [docs/README.md](docs/README.md): the scope documents, what meolli implements and why, decided against pinned upstream sources.

## Where things live

| Path | Holds |
|---|---|
| `crates/a2ui` | `meolli-a2ui`, the A2UI core (stage 1); `schemas/` holds the embedded v1.0 schemas, `tests/conformance/` the official conformance harness and the node-resolution replays |
| `crates/discord-render` | `meolli-discord-render`, the Discord catalog and renderer (stage 2); `catalog/discord.json` is the catalog document, `tests/golden/` the golden render files |
| `crates/agent` | `meolli-agent`, the agent tooling (stage 3); `tests/conformance/` runs the selected agent conformance cases |
| `crates/conformance` | `meolli-conformance`, the conformance case loading both harnesses share (dev dependency only) |
| `crates/meolli` | the `meolli` binary, the Discord service in `src/runtime/` with its tests, CLI integration and live-test fixtures |
| `crates/discord` | the Discord REST client, Gateway and its loopback tests |
| `crates/store` | durable Discord checkpoints, records and surface state in SQLite |
| `crates/relay` | the typed interface to `pager relay` and `pager who` |
| `crates/web` | the outbound link to the web view's Worker and the lifetime of a view |
| `crates/discord-fake` | the Discord test servers (dev dependency only) |
| `web/` | the web view outside of Rust: `PROTOCOL.md`, `design-contract.md`, the Worker in `worker/`, the page in `page/` and the demonstration app in `sky/` |
| `docs/` | scope documents; `docs/checks/` holds the scripts that keep them consistent |
| `scripts/check.sh`, `scripts/check-config.sh` | the gate and its registered checks |
| `scripts/sources.py` | fetches and verifies the pinned upstream sources |
| `scripts/check-packages.py`, `scripts/check-structure.py` | the two checks of the dependency policy in `gosanja.toml` |
| `scripts/check-conformance.py`, `scripts/check-embedded-schemas.py` | the conformance selection and embedded-schema checks |
| `scripts/check-data/` | banned patterns and the files allowed outside the gosanja snapshot |
| `.githooks/pre-push` | runs the fast tier before a push |

## Setup

Run once per machine, then once per clone where noted.

| Need | Version | How |
|---|---|---|
| Rust toolchain | 1.100.0 with rustfmt, clippy, rust-src | `rust-toolchain.toml` selects it; `rustup toolchain install 1.100.0 --component rustfmt clippy rust-src` |
| cargo-nextest | 0.9.149 or later | `cargo install --locked cargo-nextest` |
| cargo-deny | 0.20.2 or later | `cargo install --locked cargo-deny` |
| shellcheck | 0.11.0, pinned in `mise.toml` | `mise trust && mise install` in the checkout |
| python3 with PyYAML | 3.11 or later (for `tomllib`) | system package, or `pip install pyyaml` |
| Node.js | 24 or later | runs the tests and the build in `web/`; `npm ci --ignore-scripts` there, once per clone and after `web/package-lock.json` changes |
| uv | any | runs `docs/checks/catalog.py` with pinned jsonschema |
| gosanja and its Rust adapter | 0.11.x | Use the latest stable 0.11.x tag for both tools. For v0.11.0, run `git clone --branch v0.11.0 https://github.com/iMUngHee/gosanja /tmp/gosanja && cargo install --locked --root ~/.local --path /tmp/gosanja/crates/cli && cargo install --locked --root ~/.local --path /tmp/gosanja/adapters/rust`, with `~/.local/bin` on PATH; `gosanja --version` and `gosanja adapter describe rust` must report the same 0.11.x version |
| Extra Rust target for the full tier | same toolchain as the workspace | From the checkout, run `rustup target add x86_64-pc-windows-gnu` on Linux or macOS, or `rustup target add x86_64-unknown-linux-gnu` on Windows. The check indexes source for both targets without linking the other platform's binaries. |
| pinned sources | the commits in `docs/sources.yaml` | `python3 scripts/sources.py fetch` (network, about 1 GB in `~/.cache/meolli/sources`) |
| pre-push hook, per clone | — | `git config core.hooksPath .githooks` |

On Windows, run the scripts in Git Bash:

- Rust needs a linker: the MSVC Build Tools, or MSYS2's `mingw64` GCC with `RUSTUP_TOOLCHAIN=1.100.0-x86_64-pc-windows-gnu`. Put `mingw64/bin` at the end of PATH, because it can hold a `python` without PyYAML.
- Where `python3` only opens the Microsoft Store, the gate uses `python`. Do the same in the commands of this file, with `PYTHONUTF8=1` set.
- Run the full tier here too. gosanja normalizes Windows drive paths and uses `/` in snapshot paths. The Linux target covers the Unix modules that the Windows build leaves out.

The fast tier runs the conformance harness against the pinned A2UI checkout, so the source cache must exist (`python3 scripts/sources.py fetch a2ui discord-openapi`). To run the harness alone: `MEOLLI_A2UI=$(python3 scripts/sources.py path a2ui) cargo nextest run -p meolli-a2ui --test conformance`.

Network: the fast tier needs none once `cargo fetch --locked` and the source fetch have run. The full tier needs it the first time (the source cache, uv's and `web/`'s packages, cargo-deny's advisory database) and afterwards only to refresh the advisory database.

## Commands

| Command | When |
|---|---|
| `scripts/check.sh --fast` | Before each commit; the pre-push hook runs it when the commit has not passed yet. |
| `scripts/check.sh` | Before merging into `main`. There is no CI, so this run is the gate. |
| `cargo clippy --locked --workspace --all-targets --target x86_64-pc-windows-gnu -- -D warnings` | After a change to code under `cfg(unix)` or `cfg(not(unix))`, on a computer with that target and `mingw64` GCC. The gate lints only for the system it runs on. |
| `scripts/check.sh --list` | To see every check and use its name in a CONVENTIONS.md tag. |
| `python3 scripts/sources.py fetch` | After `docs/sources.yaml` changes, or when a check says the cache is not at the pin. |
| `python3 docs/checks/upstream.py a2ui=$(python3 scripts/sources.py path a2ui) discord=$(python3 scripts/sources.py path discord) pager=$(python3 scripts/sources.py path pager)` | When a stage plan starts, and when the owner reports an upstream change. Exits 1 when anything moved; follow "Updating the baseline" in docs/README.md. |

## Project skills

Two repository procedures are skills, kept in `.agents/skills/` (read by Codex) and linked from `.claude/skills/` (read by Claude Code):

| Skill | Use it when |
|---|---|
| [meolli-baseline](.agents/skills/meolli-baseline/SKILL.md) | `docs/checks/upstream.py` reports drift, a stage plan starts, or the owner reports an upstream change |
| [meolli-stage](.agents/skills/meolli-stage/SKILL.md) | a stage begins or closes, or a stage needs a new crate |

## How to work
Before finishing a Discord UI change, run `/impeccable critique` on phone and desktop previews using synthetic data (see `python3 scripts/preview-discord.py --help`) and fix major findings.

Each stage starts with its own plan that meets the stage's completion condition in [docs/roadmap.md](docs/roadmap.md). Follow the extension paths in [ARCHITECTURE.md](ARCHITECTURE.md#extension-paths): a new crate is declared in `gosanja.toml` in the same change, and a new check is registered in `scripts/check-config.sh`, tagged in CONVENTIONS.md and proved with a planted violation and the closest legitimate change.

When a change is corrected for a mistake, the fix goes to the first level that holds (structure, type, lint or banned pattern, test, prose). A correction the gate cannot catch yet goes into `LESSONS.md` at the repository root, created with its first entry; on its second occurrence it becomes a check or a rule in CONVENTIONS.md and the entry is removed. CONVENTIONS.md, "Corrections and upkeep", holds the full loop. When an open decision in ARCHITECTURE.md is settled, its outcome moves to Decisions or into the check that carries it, in the same change.
