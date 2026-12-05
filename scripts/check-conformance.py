"""Check that the Rust conformance harness runs exactly the selected A2UI cases.

Usage: python3 scripts/check-conformance.py

1. Regenerates the selection with docs/checks/conformance.py --write-selection into a
   temporary file and compares it with crates/a2ui/tests/conformance/selection.json, so the
   committed selection always equals what the conformance rules select.
2. Runs the harness and compares its per-test results with the selection: every selected
   case must run exactly once and pass or be ignored, no other test may run besides
   conformance::coverage (which must pass), and each action must be either wholly passed
   or wholly ignored (the harness ignores the actions it lists as unsupported, with their
   reasons). Needs the pinned A2UI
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

    # Run the harness and read one event per test (nextest's libtest-json output, an
    # experimental format enabled by NEXTEST_EXPERIMENTAL_LIBTEST_JSON).
    env = {**os.environ, 'MEOLLI_A2UI': a2ui, 'NEXTEST_EXPERIMENTAL_LIBTEST_JSON': '1'}
    out = subprocess.run(['cargo', 'nextest', 'run', '--locked', '--offline', '-p', 'meolli-a2ui',
                          '--test', 'conformance', '--no-fail-fast', '--message-format', 'libtest-json'],
                         cwd=ROOT, capture_output=True, text=True, env=env).stdout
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
    if status.get(COVERAGE) != 'ok':
        errors.append(f'{COVERAGE} did not pass ({status.get(COVERAGE, "not run")})')
    ran = set(started) - {COVERAGE}
    errors += [f'selected case {n} is not a harness test' for n in sorted(set(action_of) - ran)]
    errors += [f'harness test {n} is not selected' for n in sorted(ran - set(action_of))]
    errors += [f'{n}: {status.get(n, "no result")}' for n in sorted(ran) if status.get(n) not in ('ok', 'ignored')]
    by_action = collections.defaultdict(set)
    for name in ran & set(action_of):
        by_action[action_of[name]].add(status.get(name))
    errors += [f'action {a} is run for some cases and ignored for others' for a, s in sorted(by_action.items()) if len(s) > 1]

    for e in errors:
        print(f'check-conformance: {e}', file=sys.stderr)
    if errors:
        sys.exit(1)
    ignored_actions = sorted(a for a, st in by_action.items() if st == {'ignored'})
    passed = sum(1 for n in ran if status.get(n) == 'ok')
    print(f'check-conformance: {len(selection)} selected cases ran as harness tests; {passed} passed, '
          f'{len(ran) - passed} ignored as unsupported ({", ".join(ignored_actions) or "none"})')


if __name__ == '__main__':
    main()
