---
name: meolli-stage
description: Start or extend one of meolli's build stages from docs/roadmap.md, including adding the crate a stage introduces with its gosanja.toml policy. Use when beginning stage 1 to 5, when a stage needs a new crate, or when closing a stage. Skip changes inside an existing crate that add no crate and settle no open decision.
---

# Work on a meolli stage

meolli is built in the stages of `docs/roadmap.md`; each stage gets its own plan that must meet the stage's completion condition. This procedure is the repository's way to begin a stage, add the crate it needs, and close it without leaving the structure documents behind.

## Begin

1. Read the stage's rows in `docs/roadmap.md` (what it builds and its completion condition) and the scope documents those rows link.
2. Read `ARCHITECTURE.md`: the Components table row for the crate, the target directions in "Layers and dependencies", and every Open decisions entry that names this stage. Each such decision must be settled in the stage plan.
3. Check upstream drift with the `meolli-baseline` procedure (step 1). If anything the stage depends on moved, move that pin before planning against it.
4. Write the stage plan. Its success criteria include the roadmap completion condition verbatim, the decisions from step 2, and `scripts/check.sh` passing.

## Add a crate

Follow "Extension paths" in `ARCHITECTURE.md`; in one change:

1. Create `crates/<dir>` with a `Cargo.toml` like `crates/a2ui/Cargo.toml`: `name = "meolli-<name>"`, a one-line `description`, `version`, `edition`, `rust-version`, `license` and `publish` from the workspace, and `[lints] workspace = true`.
2. Add it to `members` in the root `Cargo.toml`.
3. Declare it in `gosanja.toml`: a `[[module]]` with `name`, `paths`, `package = { manager = "cargo", name = "..." }` and a description, and its allowed directions in the `crate-layering` rule, copied from the target table in ARCHITECTURE.md. Omit `scope` to allow every dependency kind; `scope = "test"` allows dev dependencies only.
4. If the crate must not do some kind of I/O or call some API, add the ban to its own `clippy.toml`, as `crates/a2ui/clippy.toml` does.
5. Change the crate's Components row from `target` to its current state.
6. Run `scripts/check.sh --fast` (`crate dependencies` checks the manifests against the policy) and `scripts/check.sh` (`crate structure` checks the source references with gosanja). Both must pass.

When a stage needs a dependency between crates the target table does not list, change ARCHITECTURE.md and `gosanja.toml` together, with the reason in Decisions.

## Close

1. Every open decision the stage settled moves out of Open decisions: into Decisions with its reason, or into the check that now carries it (and the CONVENTIONS.md rule tagged with that check).
2. Remove allowances the stage was meant to end, such as `--no-tests=warn` in `scripts/check-config.sh` at stage 1.
3. `scripts/check.sh` passes; the stage plan's criteria, including the roadmap condition, are each shown with evidence.
