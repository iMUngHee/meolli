"""Check that the Rust conformance harness runs exactly the selected A2UI cases.

Usage: python3 scripts/check-conformance.py

1. Regenerates the selection with docs/checks/conformance.py --write-selection into a
   temporary file and compares it with crates/a2ui/tests/conformance/selection.json, so the
   committed selection always equals what the conformance rules select.
2. Runs the harness, which must exit successfully, and compares its per-test results with
   exactly this inventory: every selected case once, passed; conformance::coverage, passed;
   one replay::<name> per scenario of conformance/core/node_resolution.yaml, passed or
   ignored (the harness ignores the scenarios it excludes, with their reasons, and
   replay::coverage checks that list); replay::coverage, passed. No other test may run.
Needs the pinned A2UI checkout (scripts/sources.py) and PyYAML.
"""
import collections
import json
import os
import subprocess
import sys
import tempfile

import yaml

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SELECTION = os.path.join(ROOT, 'crates', 'a2ui', 'tests', 'conformance', 'selection.json')
COVERAGE = 'conformance::coverage'
REPLAY_COVERAGE = 'replay::coverage'
REPLAY_SUITE = os.path.join('conformance', 'core', 'node_resolution.yaml')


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

    # Run the harness and read one event per test (nextest's libtest-json output, an
    # experimental format enabled by NEXTEST_EXPERIMENTAL_LIBTEST_JSON).
    env = {**os.environ, 'MEOLLI_A2UI': a2ui, 'NEXTEST_EXPERIMENTAL_LIBTEST_JSON': '1'}
    harness = subprocess.run(['cargo', 'nextest', 'run', '--locked', '--offline', '-p', 'meolli-a2ui',
                              '--test', 'conformance', '--no-fail-fast', '--message-format', 'libtest-json'],
                             cwd=ROOT, capture_output=True, text=True, env=env)
    out = harness.stdout
    if harness.returncode:
        errors.append(f'the harness exited with {harness.returncode}')
    started = collections.Counter()
    status = {}
    for line in out.splitlines():
        try:
            event = json.loads(line)
        except ValueError:
            continue
        if event.get('type') != 'test':
            continue
        name = event['name'].split('$', 1)[-1]
        if event['event'] == 'started':
            started[name] += 1
        elif event['event'] in ('ok', 'failed', 'ignored', 'timeout'):
            status[name] = event['event']
    if not started:
        errors.append('the harness ran no tests; run it by hand to see why:\n' + out[-1500:])
    errors += [f'{n} started {c} times' for n, c in started.items() if c > 1]
    scenarios = [c['name'] for c in yaml.safe_load(open(os.path.join(a2ui, REPLAY_SUITE)))]
    replays = {f'replay::{name}' for name in scenarios}
    for name in (COVERAGE, REPLAY_COVERAGE):
        if status.get(name) != 'ok':
            errors.append(f'{name} did not pass ({status.get(name, "not run")})')
    ran = set(started)
    expected = set(action_of) | replays | {COVERAGE, REPLAY_COVERAGE}
    errors += [f'selected case {n} is not a harness test' for n in sorted(set(action_of) - ran)]
    errors += [f'node_resolution scenario {n} has no replay test' for n in sorted(replays - ran)]
    errors += [f'harness test {n} is neither selected nor a replay' for n in sorted(ran - expected)]
    errors += [f'{n}: {status.get(n, "no result")}' for n in sorted(ran & set(action_of)) if status.get(n) != 'ok']
    errors += [f'{n}: {status.get(n, "no result")}' for n in sorted(ran & replays) if status.get(n) not in ('ok', 'ignored')]

    for e in errors:
        print(f'check-conformance: {e}', file=sys.stderr)
    if errors:
        sys.exit(1)
    passed = sum(1 for n in ran & set(action_of) if status.get(n) == 'ok')
    replayed = sorted(n for n in ran & replays if status.get(n) == 'ok')
    skipped = sorted(n.split('::', 1)[1] for n in ran & replays if status.get(n) == 'ignored')
    print(f'check-conformance: {len(selection)} selected cases ran as harness tests and {passed} passed; '
          f'{len(replayed)} of {len(replays)} node_resolution scenarios replayed and passed, '
          f'{len(skipped)} excluded ({", ".join(skipped) or "none"})')


if __name__ == '__main__':
    main()
