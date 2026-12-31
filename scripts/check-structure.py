"""Check the source references between crates against gosanja.toml with gosanja.

Usage: python3 scripts/check-structure.py

Index the host and the other platform with the gosanja release in AGENTS.md. Both
snapshots must validate. Only the combined check can tell whether the other build
covers a file or range skipped by a platform condition. Each snapshot still needs
both layers and the extra package and coverage checks below.
"""
import json
import os
import re
import subprocess
import sys
import tempfile
import tomllib

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
UNINDEXED = os.path.join(ROOT, 'scripts', 'check-data', 'unindexed.tsv')
LAYERS = ('base', 'syntax')
SERIES = '0.13'
OTHER_TARGET = 'x86_64-unknown-linux-gnu' if os.name == 'nt' else 'x86_64-pc-windows-gnu'


def run(*args, **kw):
    try:
        return subprocess.run(args, cwd=ROOT, capture_output=True, text=True, **kw)
    except FileNotFoundError:
        sys.exit(f'check-structure: {args[0]} is not on PATH. See AGENTS.md, "Setup".')


def in_scope(path, patterns):
    return any(p == '.' or path == p or (p.endswith('/') and path.startswith(p)) for p in patterns)


def sources():
    listed = run('git', 'ls-files', '--cached', '--others', '--exclude-standard', '-z', check=True).stdout
    deleted = set(run('git', 'ls-files', '--deleted', '-z', check=True).stdout.split('\0'))
    return sorted(p for p in set(listed.split('\0')) - deleted if p.endswith('.rs'))


def check_tools():
    engine = run('gosanja', '--version')
    adapter = run('gosanja', 'adapter', 'describe', 'rust')
    version = engine.stdout.strip().removeprefix('gosanja ')
    if (engine.returncode or adapter.returncode or
            not re.fullmatch(rf'{re.escape(SERIES)}\.(0|[1-9][0-9]*)', version) or
            json.loads(adapter.stdout).get('version') != version):
        sys.exit(f'check-structure: install gosanja {SERIES}.x and its matching Rust adapter '
                 f'(AGENTS.md, "Setup")\n{engine.stdout}{engine.stderr}{adapter.stdout}{adapter.stderr}')


def snapshot(path, target=None):
    options = ['--target', target] if target else []
    r = run('gosanja', 'index', '--root', ROOT, '--out', path, '--layers', ','.join(LAYERS),
            '--without-sources', '--without-structure-report', *options)
    if r.returncode:
        sys.exit(f'check-structure: index failed for {target or "host"} (exit {r.returncode}). '
                 f'Check target setup in AGENTS.md.\n{r.stdout[-2000:]}{r.stderr[-2000:]}')
    r = run('gosanja', 'validate', path, '--root', ROOT)
    if r.returncode:
        sys.exit(f'check-structure: the snapshot does not validate:\n{r.stdout}{r.stderr}')


def inspect_snapshot(snap, errors):
    # --also only emits text. The per-build JSON exposes stricter checks, but
    # its holds (exit 4) are provisional until gosanja compares both builds.
    r = run('gosanja', 'structure', 'check', snap, '--format', 'json')
    if r.returncode not in (0, 1, 4):
        sys.exit(f'check-structure: gosanja structure check failed (exit {r.returncode}):\n{r.stderr}')
    if r.returncode == 1:
        errors.append(f'gosanja reports a violation in {snap}')
    report = json.loads(r.stdout)
    with open(os.path.join(snap, 'gaps.jsonl'), encoding='utf-8') as stream:
        gaps = (json.loads(line) for line in stream if line.strip())
        errors += [f'failed layer: {json.dumps(g)}' for g in gaps if g.get('gap') == 'failed-layer']
    for scope in report['inputs']['current']['scopes']:
        for layer in LAYERS:
            if scope['layers'].get(layer) != 'present':
                errors.append(f'layer {layer} is {scope["layers"].get(layer)!r} in the snapshot, not present')
    for rule in report['rules']:
        for v in rule.get('violations', []):
            site = (v.get('sites') or [{}])[0]
            errors.append(f'violation {site.get("file")}:{site.get("line")} {v["from"]} -> {v["to"]} ({v["scope"]})')
        ws = rule.get('workspace') or {}
        for d in ws.get('internal', []):
            if d.get('forbidden'):
                errors.append(f'violation {d["site"]["file"]}:{d["site"]["line"]} {d["from"]} -> {d["to"]} ({d["scope"]})')
        for d in ws.get('unresolved-external', []):
            if d.get('forbidden'):
                errors.append(f'forbidden unresolved reference {d["site"]["file"]}:{d["site"]["line"]} {d["from"]} -> {d["to"]}')
        for u in ws.get('undeclared-packages', []):
            errors.append(f'undeclared package {u["site"]["file"]}:{u["site"]["line"]} {u["manager"]}:{u["name"]}')
        for note in rule['coverage'].get('notes', []):
            if note.get('reason') in ('unassigned-file', 'overlapping-groups', 'empty-group'):
                errors.append(f'{note["reason"]}: {json.dumps(note)}')

    with open(os.path.join(snap, 'files.jsonl'), encoding='utf-8') as stream:
        return {json.loads(line)['path'] for line in stream if line.strip()}


def check_builds(host, other, errors):
    r = run('gosanja', 'structure', 'check', host, '--also', other)
    if r.returncode:
        errors.append(f'combined structure check failed (exit {r.returncode}):\n{r.stdout}{r.stderr}')
    return inspect_snapshot(host, errors) | inspect_snapshot(other, errors)


def main():
    check_tools()
    errors = []
    meta = json.loads(run('cargo', 'metadata', '--no-deps', '--locked', '--offline',
                          '--format-version', '1', check=True).stdout)
    packages = [os.path.relpath(os.path.dirname(p['manifest_path']), ROOT).replace(os.sep, '/') + '/'
                for p in meta['packages']]
    policy = tomllib.load(open(os.path.join(ROOT, 'gosanja.toml'), 'rb'))
    include, exclude = policy['scope'].get('include', []), policy['scope'].get('exclude', [])

    exceptions = set()
    if os.path.exists(UNINDEXED):
        for n, line in enumerate(open(UNINDEXED), 1):
            if not line.strip() or line.startswith('#'):
                continue
            path, _, reason = line.rstrip('\n').partition('\t')
            in_tests = any(path.startswith(pkg + 'tests/') for pkg in packages)
            if not reason.strip():
                errors.append(f'{UNINDEXED}:{n}: give a reason after a tab')
            elif not in_tests:
                errors.append(f'{UNINDEXED}:{n}: {path} is outside a package tests/ directory')
            else:
                exceptions.add(path)

    with tempfile.TemporaryDirectory() as tmp:
        host = os.path.join(tmp, 'host')
        other = os.path.join(tmp, OTHER_TARGET)
        snapshot(host)
        snapshot(other, OTHER_TARGET)
        indexed = check_builds(host, other, errors)

    for path in sources():
        if not any(path.startswith(pkg) for pkg in packages):
            errors.append(f'{path} is outside every workspace package; Rust sources belong to a crate under crates/')
        elif not in_scope(path, include) or in_scope(path, exclude):
            errors.append(f'{path} is outside the gosanja.toml scope; keep [scope] covering every crate')
        elif path not in indexed and path not in exceptions:
            errors.append(f'{path} is absent from both snapshots; reach it through the module tree, or list a tests/ '
                          'support file in scripts/check-data/unindexed.tsv with its reason')
    for e in errors:
        print(f'check-structure: {e}', file=sys.stderr)
    if errors:
        sys.exit(1)
    print(f'check-structure: {len(indexed)} files indexed across two targets, no violation, nothing held')


if __name__ == '__main__':
    main()
