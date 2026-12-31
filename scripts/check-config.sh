# shellcheck shell=bash
# The repository's checks for scripts/check.sh. Each check names the failure it prevents in
# CONVENTIONS.md, which tags the rule with the check's name.

# Python on Windows reads files in the system's code page unless this is set.
export PYTHONUTF8=1
# There, python3 may be missing or only offer to open the Microsoft Store.
python3 -c '' 2>/dev/null || python3() { python "$@"; }

tool_versions() {
	rustc --version
	cargo nextest --version | head -n 1
	cargo deny --version
	shellcheck --version | sed -n 2p
	python3 --version
	gosanja --version
	gosanja adapter describe rust | head -n 1
	node --version
}

rule_files() {
	echo CONVENTIONS.md
}

# Doc checks need the pinned sources in the cache (scripts/sources.py fetch).
source_path() {
	python3 scripts/sources.py path "$1"
}

scope_features() {
	local a2ui
	a2ui=$(source_path a2ui) || return 1
	python3 docs/checks/features.py "$a2ui" docs/a2ui/core.md F-CORE &&
		python3 docs/checks/features.py "$a2ui" docs/a2ui/agent.md F-AGT &&
		python3 docs/checks/features.py "$a2ui" docs/discord/renderer.md F-RND F-BP
}

scope_fixtures() {
	local a2ui
	a2ui=$(source_path a2ui) || return 1
	python3 docs/checks/fixtures.py "$a2ui"
}

scope_conformance() {
	local a2ui
	a2ui=$(source_path a2ui) || return 1
	python3 docs/checks/conformance.py "$a2ui" docs
}

scope_catalog() {
	local a2ui discord
	a2ui=$(source_path a2ui) || return 1
	discord=$(source_path discord) || return 1
	# Python ignores PYTHONUTF8 under -I.
	uv run --no-project --quiet --with 'jsonschema==4.26.0' --with 'referencing==0.37.0' \
		python -I -X utf8 "$PWD/docs/checks/catalog.py" "$a2ui" "$discord" "$PWD/docs/discord/catalog.md" "$PWD/crates/discord-render/catalog/discord.json"
}

# The conformance harness reads the pinned A2UI checkout named by MEOLLI_A2UI.
rust_tests() {
	local a2ui openapi
	a2ui=$(source_path a2ui) || return 1
	openapi=$(source_path discord-openapi) || return 1
	MEOLLI_A2UI=$a2ui MEOLLI_DISCORD_OPENAPI=$openapi cargo nextest run --locked --offline --workspace
}

web_tests() {
	(cd web && node build.mjs && node --test)
}

index_flags() {
	local flagged
	flagged=$(git ls-files -v | grep -v '^H ' || true)
	if [ -n "$flagged" ]; then
		echo "$flagged" | head -n 5
		return 1
	fi
}

register_checks() {
	check "index flags" fast "clear them with git update-index --no-assume-unchanged --no-skip-worktree <path>; the pre-push hook and the pass record cannot see changes they hide" -- index_flags
	check "rust format" fast "run cargo fmt --all" -- cargo fmt --all -- --check
	check "rust lints" fast "fix each warning, or narrow it with #[expect(lint, reason = \"...\")] as CONVENTIONS.md says" -- cargo clippy --locked --offline --workspace --all-targets -- -D warnings
	check "rust tests" fast "fix the failing test or the code it covers; do not change an expectation the change did not mean to change; a missing source cache needs python3 scripts/sources.py fetch a2ui" -- rust_tests
	check "conformance selection" fast "regenerate selection.json as the message says, or make the harness register every selected case once" -- python3 scripts/check-conformance.py
	check "crate dependencies" fast "follow the message: declare the crate in gosanja.toml or remove the dependency; ARCHITECTURE.md lists the allowed directions" -- python3 scripts/check-packages.py
	check "source baseline" fast "update docs/sources.yaml and the docs/README.md Source baseline table together" -- python3 scripts/sources.py check
	check "doc links" fast "fix the link or the heading it points to" -- python3 docs/checks/links.py AGENTS.md ARCHITECTURE.md CONVENTIONS.md README.md docs .agents/skills web/PROTOCOL.md web/design-contract.md
	check "shell scripts" fast "fix what shellcheck reports; activate the pinned shellcheck with mise trust && mise install" -- shellcheck scripts/check.sh scripts/check-config.sh .githooks/pre-push web/deploy.sh
	check "web tests" full "fix the failing test or the code it covers; missing packages need npm ci --ignore-scripts in web/" -- web_tests
	check "embedded schemas" full "copy the schema again from the pinned checkout, or update NOTICE with the pin" -- python3 scripts/check-embedded-schemas.py
	check "rust doctests" full "fix the failing doc example" -- cargo test --locked --offline --workspace --doc
	check "dependency policy" full "read the advisory, licence or source cargo-deny names and update the dependency or deny.toml with a reason" -- cargo deny --locked check
	check "scope features" full "add, merge or complete the decision rows the output names" -- scope_features
	check "scope fixtures" full "a pinned fixture moved or appeared; re-read docs/a2ui/conformance.md Fixtures and the exception lists in docs/checks/fixtures.py" -- scope_fixtures
	check "scope conformance" full "fix the rule, the table row or the decision the output names in docs/a2ui/conformance-rules.yaml and docs/a2ui/conformance.md" -- scope_conformance
	check "scope catalog" full "fix the field row, marker or example the output names in docs/discord/catalog.md" -- scope_catalog
	check "crate structure" full "follow the message; a reference across crates needs an allowed direction in gosanja.toml" -- python3 scripts/check-structure.py
}
