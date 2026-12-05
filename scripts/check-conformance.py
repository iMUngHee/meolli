"""Check that the Rust conformance harness runs exactly the selected A2UI cases.

Usage: python3 scripts/check-conformance.py

1. Regenerates the selection with docs/checks/conformance.py --write-selection into a
   temporary file and compares it with crates/a2ui/tests/conformance/selection.json, so the
   committed selection always equals what the conformance rules select.
2. Lists the harness tests with `cargo nextest list` and compares them with the selection:
   every selected case must be a test exactly once, no other test may exist besides
   conformance::coverage, and each action must be either wholly run or wholly ignored
   (the harness ignores the actions it lists as unsupported, with their reasons).

The gate's `rust tests` check then runs every test that is not ignored. Needs the pinned A2UI
checkout (scripts/sources.py) and PyYAML.
"""
import collections
import json
import os
import subprocess
import sys
import tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SELECTION = os.path.join(ROOT, 'crates', 'a2ui', 'tests', 'conformance', 'selection.json')
COVERAGE = 'conformance::coverage'


def run(*args, env=None):
    r = subprocess.run(args, cwd=ROOT, capture_output=True, text=True, env=env)
    if r.returncode:
        sys.exit(f'check-conformance: {" ".join(args[:3])} failed:\n{r.stdout[-2000:]}{r.stderr[-2000:]}')
    return r.stdout


def main():
    a2ui = run(sys.executable, os.path.join(ROOT, 'scripts', 'sources.py'), 'path', 'a2ui').strip()
    errors = []
    with tempfile.TemporaryDirectory() as tmp:
        fresh = os.path.join(tmp, 'selection.json')
        run(sys.executable, os.path.join(ROOT, 'docs', 'checks', 'conformance.py'), a2ui, 'docs',
            '--write-selection', fresh)
        if open(fresh, 'rb').read() != open(SELECTION, 'rb').read():
            errors.append('crates/a2ui/tests/conformance/selection.json is stale; regenerate it with '
                          f'python3 docs/checks/conformance.py {a2ui} docs --write-selection '
                          'crates/a2ui/tests/conformance/selection.json')
    selection = json.load(open(SELECTION))
    action_of = {f"{e['suite']}::{e['case']}": e['action'] for e in selection}

    listing = json.loads(run('cargo', 'nextest', 'list', '--locked', '--offline', '-p', 'meolli-a2ui',
                             '--test', 'conformance', '--message-format', 'json',
                             env={**os.environ, 'MEOLLI_A2UI': a2ui}))
    tests = {}
    for suite in listing['rust-suites'].values():
        tests.update(suite['testcases'])
    if listing['test-count'] != len(tests):
        errors.append(f"nextest counts {listing['test-count']} tests but {len(tests)} distinct names; a name is repeated")
    if COVERAGE not in tests:
        errors.append(f'{COVERAGE} is missing; the harness did not build its tests')
    elif tests[COVERAGE]['ignored']:
        errors.append(f'{COVERAGE} is ignored')
    listed = set(tests) - {COVERAGE}
    errors += [f'selected case {n} is not a harness test' for n in sorted(set(action_of) - listed)]
    errors += [f'harness test {n} is not selected' for n in sorted(listed - set(action_of))]
    by_action = collections.defaultdict(set)
    for name in listed & set(action_of):
        by_action[action_of[name]].add(tests[name]['ignored'])
    errors += [f'action {a} is run for some cases and ignored for others' for a, s in sorted(by_action.items()) if len(s) > 1]

    for e in errors:
        print(f'check-conformance: {e}', file=sys.stderr)
    if errors:
        sys.exit(1)
    run_actions = sorted(a for a, s in by_action.items() if s == {False})
    ignored = sum(1 for n in listed if tests[n]['ignored'])
    print(f'check-conformance: {len(selection)} selected cases are harness tests; '
          f'{len(listed) - ignored} run ({", ".join(run_actions)}), {ignored} ignored as unsupported')


if __name__ == '__main__':
    main()
