"""Check that the Rust conformance harnesses run exactly the selected A2UI cases.

Usage: python3 scripts/check-conformance.py

For each harness (the core's in crates/a2ui, the agent tooling's in crates/agent):
1. Regenerates its selection with docs/checks/conformance.py (--write-selection or
   --write-agent-selection) into a temporary file and compares it with the committed
   selection.json, so the committed selection always equals what the conformance rules
   select.
2. Runs the harness, which must exit successfully, and compares its per-test results with
   exactly this inventory:
   - core: every selected case once, passed; conformance::coverage, passed; one
     replay::<name> per scenario of conformance/core/node_resolution.yaml, passed or
     ignored (the harness ignores the scenarios it excludes, with their reasons, and
     replay::coverage checks that list); replay::coverage, passed.
   - agent: every selected case once, passed, except the cases of PENDING_AGENT_ACTIONS,
     which must be exactly the ignored ones; agent::coverage, passed.
   No other test may run.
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
CORE_SELECTION = os.path.join(ROOT, 'crates', 'a2ui', 'tests', 'conformance', 'selection.json')
AGENT_SELECTION = os.path.join(ROOT, 'crates', 'agent', 'tests', 'conformance', 'selection.json')
COVERAGE = 'conformance::coverage'
REPLAY_COVERAGE = 'replay::coverage'
AGENT_COVERAGE = 'agent::coverage'
REPLAY_SUITE = os.path.join('conformance', 'core', 'node_resolution.yaml')

# Agent actions the harness has no handler for yet: their selected cases belong to the
# backlog item meolli-agent-parse (stage 3a-2), which empties this set; the stage 3 close
# removes it. Their cases must be ignored, and every other selected case must pass.
PENDING_AGENT_ACTIONS = frozenset({
    'unwrap', 'wrap', 'has_format_content', 'parse_response', 'compile', 'decompile',
    'create_format',
})


def run(*args, env=None):
    r = subprocess.run(args, cwd=ROOT, capture_output=True, text=True, env=env)
    if r.returncode:
        sys.exit(f'check-conformance: {" ".join(args[:3])} failed:\n{r.stdout[-2000:]}{r.stderr[-2000:]}')
    return r.stdout


def stale_selections(a2ui):
    """Regenerates both selections and names the committed ones that differ."""
    errors = []
    with tempfile.TemporaryDirectory() as tmp:
        fresh_core = os.path.join(tmp, 'core.json')
        fresh_agent = os.path.join(tmp, 'agent.json')
        run(sys.executable, os.path.join(ROOT, 'docs', 'checks', 'conformance.py'), a2ui, 'docs',
            '--write-selection', fresh_core, '--write-agent-selection', fresh_agent)
        for fresh, committed, flag in ((fresh_core, CORE_SELECTION, '--write-selection'),
                                       (fresh_agent, AGENT_SELECTION, '--write-agent-selection')):
            if open(fresh, 'rb').read() != open(committed, 'rb').read():
                rel = os.path.relpath(committed, ROOT)
                errors.append(f'{rel} is stale; regenerate it with python3 docs/checks/conformance.py '
                              f'{a2ui} docs {flag} {rel}')
    return errors


def run_harness(a2ui, package):
    """Runs a harness and returns (start counts, final status by test, the ignored count
    the suite reports, errors)."""
    # nextest's libtest-json output, an experimental format enabled by
    # NEXTEST_EXPERIMENTAL_LIBTEST_JSON, gives one event per test.
    env = {**os.environ, 'MEOLLI_A2UI': a2ui, 'NEXTEST_EXPERIMENTAL_LIBTEST_JSON': '1'}
    harness = subprocess.run(['cargo', 'nextest', 'run', '--locked', '--offline', '-p', package,
                              '--test', 'conformance', '--no-fail-fast', '--message-format', 'libtest-json'],
                             cwd=ROOT, capture_output=True, text=True, env=env)
    out = harness.stdout
    errors = []
    if harness.returncode:
        errors.append(f'the {package} harness exited with {harness.returncode}')
    started = collections.Counter()
    status = {}
    ignored = 0
    for line in out.splitlines():
        try:
            event = json.loads(line)
        except ValueError:
            continue
        if event.get('type') == 'suite' and event.get('event') == 'ok':
            ignored = max(ignored, event.get('ignored', 0))
        if event.get('type') != 'test':
            continue
        name = event['name'].split('$', 1)[-1]
        if event['event'] == 'started':
            started[name] += 1
        elif event['event'] in ('ok', 'failed', 'ignored', 'timeout'):
            status[name] = event['event']
    if not started:
        errors.append(f'the {package} harness ran no tests; run it by hand to see why:\n' + out[-1500:])
    errors += [f'{n} started {c} times' for n, c in started.items() if c > 1]
    return started, status, ignored, errors


def check_core(a2ui):
    selection = json.load(open(CORE_SELECTION))
    action_of = {f"{e['suite']}::{e['case']}": e['action'] for e in selection}
    started, status, _, errors = run_harness(a2ui, 'meolli-a2ui')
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
    passed = sum(1 for n in ran & set(action_of) if status.get(n) == 'ok')
    replayed = sorted(n for n in ran & replays if status.get(n) == 'ok')
    skipped = sorted(n.split('::', 1)[1] for n in ran & replays if status.get(n) == 'ignored')
    summary = (f'{len(selection)} selected core cases ran as harness tests and {passed} passed; '
               f'{len(replayed)} of {len(replays)} node_resolution scenarios replayed and passed, '
               f'{len(skipped)} excluded ({", ".join(skipped) or "none"})')
    return errors, summary


def check_agent(a2ui):
    selection = json.load(open(AGENT_SELECTION))
    action_of = {f"{e['suite']}::{e['case']}": e['action'] for e in selection}
    started, status, ignored, errors = run_harness(a2ui, 'meolli-agent')
    if status.get(AGENT_COVERAGE) != 'ok':
        errors.append(f'{AGENT_COVERAGE} did not pass ({status.get(AGENT_COVERAGE, "not run")})')
    ran = set(started)
    errors += [f'selected case {n} is not a harness test' for n in sorted(set(action_of) - ran)]
    errors += [f'harness test {n} is not selected' for n in sorted(ran - set(action_of) - {AGENT_COVERAGE})]
    # nextest's libtest-json output does not report every ignored test, so a pending case
    # may end with no result; the suite's ignored count must then equal the pending cases.
    pending = sorted(n for n in ran & set(action_of) if action_of[n] in PENDING_AGENT_ACTIONS)
    for name in sorted(ran & set(action_of)):
        if name in pending:
            if status.get(name, 'ignored') != 'ignored':
                errors.append(f'{name} ({action_of[name]}): pending, so expected ignored, got {status[name]}')
        elif status.get(name) != 'ok':
            errors.append(f'{name} ({action_of[name]}): expected ok, got {status.get(name, "no result")}')
    if ignored != len(pending):
        errors.append(f'the agent harness reports {ignored} ignored tests, but {len(pending)} cases are pending')
    passed = sum(1 for n in ran & set(action_of) if status.get(n) == 'ok')
    summary = (f'{len(selection)} selected agent cases ran as harness tests: {passed} passed, '
               f'{len(pending)} pending ({", ".join(sorted(PENDING_AGENT_ACTIONS)) or "none"})')
    return errors, summary


def main():
    a2ui = run(sys.executable, os.path.join(ROOT, 'scripts', 'sources.py'), 'path', 'a2ui').strip()
    errors = stale_selections(a2ui)
    core_errors, core_summary = check_core(a2ui)
    agent_errors, agent_summary = check_agent(a2ui)
    errors += core_errors + agent_errors
    for e in errors:
        print(f'check-conformance: {e}', file=sys.stderr)
    if errors:
        sys.exit(1)
    print(f'check-conformance: {core_summary}')
    print(f'check-conformance: {agent_summary}')


if __name__ == '__main__':
    main()
