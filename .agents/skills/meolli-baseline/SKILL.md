---
name: meolli-baseline
description: Bring meolli's scope documents up to date with upstream A2UI, Discord docs and pager by moving the pinned sources in docs/sources.yaml. Use when docs/checks/upstream.py reports drift, when a stage plan starts, or when the owner reports an upstream change such as a pager rework. Skip ordinary code changes that do not touch the pins.
---

# Move meolli's pinned sources

The scope documents under `docs/` are decisions made against pinned commits of three upstream sources. This procedure moves a pin and re-reviews what the move touches, so no decision silently rests on a source that has changed. It implements "Updating the baseline" in `docs/README.md`; read that section first.

## 1. Detect

```sh
python3 scripts/sources.py fetch
python3 docs/checks/upstream.py \
  a2ui=$(python3 scripts/sources.py path a2ui) \
  discord=$(python3 scripts/sources.py path discord) \
  pager=$(python3 scripts/sources.py path pager)
```

Exit 0 means every pin equals its remote default branch: stop here. Exit 1 lists, per source, the commits, the changed files under the watched paths with the scope documents they affect, and source-specific changes (A2UI feature IDs and conformance cases added, removed or changed, and release tags; Discord component types, fields and change-log entries; pager relay protocol version, record fields, the relay section of its reference, and releases).

## 2. Choose the target

Follow the `policy` line of each source in `docs/sources.yaml`:

- A2UI: a commit an official SDK release tag points to (tags such as `npm/web_core/vX` or `python/a2ui-core/vX`), never an untagged head.
- Discord docs: the newest commit, after reading every change-log entry the report lists.
- pager: the newest release in its CHANGELOG, after checking whether it changes the relay protocol. When meolli needs a pager change, make it in the pager repository as its own commit and push there first (`docs/pager/requests.md`).

Re-run with the target to see exactly what moves: `python3 docs/checks/upstream.py --target a2ui=<rev> ...`.

## 3. Re-review each affected document

For every document the report names, re-read the changed upstream lines and update the decisions:

- New feature IDs get a decision row (`docs/a2ui/core.md`, `docs/a2ui/agent.md`, `docs/discord/renderer.md`).
- New or changed conformance cases are reviewed one by one even when an existing rule already matches them: broad rules such as `core/*.yaml` absorb new cases silently. Add or narrow rules in `docs/a2ui/conformance-rules.yaml` and keep the table in `docs/a2ui/conformance.md` equal to it.
- New Discord component types or fields get rows in `docs/discord/catalog.md`.
- pager relay changes go to `docs/pager/relay-peer.md` and, if a request is now met or obsolete, `docs/pager/requests.md`.

## 4. Move the pin and prove it

1. Update the commit and date in `docs/sources.yaml` and in the Source baseline table of `docs/README.md` together.
2. `python3 scripts/sources.py fetch <name>`.
3. `scripts/check.sh` must pass: `source baseline` proves the two copies agree, and the scope checks prove every feature, field, case and fixture is decided against the new pin.
4. `python3 docs/checks/upstream.py --target <name>=<chosen rev> <name>=$(python3 scripts/sources.py path <name>)` prints `no drift` for the moved source.
5. Add the new numbers (feature rows, conformance run and skip counts, catalog fields) to the Review record in `docs/README.md`, and note which ARCHITECTURE.md open decision this settles, if any.

Commit the move as one change (`docs: move <source> pin to <short rev>`), separate from code.
