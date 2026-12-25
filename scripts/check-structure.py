"""Check the source references between crates against gosanja.toml with gosanja.

Usage: python3 scripts/check-structure.py

Needs gosanja v0.8.0 and its Rust adapter on PATH (AGENTS.md, "Setup"). Indexes the working
tree into a fresh snapshot with the base and syntax layers, validates it, runs
`gosanja structure check`, and fails on:
- a violation (exit 1) or an indeterminate result (exit 4), whatever its cause;
- a base or syntax layer that is not present, or a failed-layer gap;
- a forbidden unresolved reference or an undeclared package;
- a Rust source in the working tree (tracked or not) that lies outside every workspace
  package, outside the policy scope, or that the snapshot does not contain, unless
  scripts/check-data/unindexed.tsv lists it; that file may list only files under a
  package's tests/ directory and the modules of ONE_PLATFORM, each with a reason. Such a
  module may be missing only where it is not compiled.
"""
import json
import os
import subprocess
import sys
import tempfile
import tomllib

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
UNINDEXED = os.path.join(ROOT, 'scripts', 'check-data', 'unindexed.tsv')
LAYERS = ('base', 'syntax')
# File names of modules that one platform compiles, and whether this one leaves them out.
ONE_PLATFORM = {'windows.rs': os.name != 'nt', 'systemd.rs': os.name == 'nt'}


def run(*args, **kw):
    try:
        return subprocess.run(args, cwd=ROOT, capture_output=True, text=True, **kw)
    except FileNotFoundError:
        sys.exit(f'check-structure: {args[0]} is not on PATH; install gosanja v0.8.0 and its Rust adapter '
                 '(AGENTS.md, "Setup")')


def in_scope(path, patterns):
    return any(p == '.' or path == p or (p.endswith('/') and path.startswith(p)) for p in patterns)


def sources():
    listed = run('git', 'ls-files', '--cached', '--others', '--exclude-standard', '-z', check=True).stdout
    deleted = set(run('git', 'ls-files', '--deleted', '-z', check=True).stdout.split('\0'))
    return sorted(p for p in set(listed.split('\0')) - deleted if p.endswith('.rs'))


def main():
    errors = []
    meta = json.loads(run('cargo', 'metadata', '--no-deps', '--locked', '--offline',
                          '--format-version', '1', check=True).stdout)
    packages = [os.path.relpath(os.path.dirname(p['manifest_path']), ROOT).replace(os.sep, '/') + '/'
                for p in meta['packages']]
    policy = tomllib.load(open(os.path.join(ROOT, 'gosanja.toml'), 'rb'))
    include, exclude = policy['scope'].get('include', []), policy['scope'].get('exclude', [])

    exceptions = {}
    if os.path.exists(UNINDEXED):
        for n, line in enumerate(open(UNINDEXED), 1):
            if not line.strip() or line.startswith('#'):
                continue
            path, _, reason = line.rstrip('\n').partition('\t')
            in_tests = any(path.startswith(pkg + 'tests/') for pkg in packages)
            name = path.rsplit('/', 1)[-1]
            if not reason.strip():
                errors.append(f'{UNINDEXED}:{n}: give a reason after a tab')
            elif not in_tests and name not in ONE_PLATFORM:
                errors.append(f'{UNINDEXED}:{n}: {path} is neither under a package tests/ directory nor one of '
                              f'{", ".join(ONE_PLATFORM)}; only test support files and modules of one platform '
                              'may stay out of the snapshot')
            elif in_tests or ONE_PLATFORM[name]:
                exceptions[path] = reason

    with tempfile.TemporaryDirectory() as tmp:
        snap = os.path.join(tmp, 'snapshot')
        r = run('gosanja', 'index', '--root', ROOT, '--out', snap, '--layers', ','.join(LAYERS),
                '--without-sources', '--without-structure-report')
        if r.returncode:
            sys.exit(f'check-structure: gosanja index failed (exit {r.returncode}); is gosanja v0.8.0 with its '
                     f'Rust adapter installed (AGENTS.md, "Setup")?\n{r.stdout[-2000:]}{r.stderr[-2000:]}')
        r = run('gosanja', 'validate', snap, '--root', ROOT)
        if r.returncode:
            sys.exit(f'check-structure: the snapshot does not validate:\n{r.stdout}{r.stderr}')
        r = run('gosanja', 'structure', 'check', snap, '--format', 'json')
        if r.returncode not in (0, 1, 4):
            sys.exit(f'check-structure: gosanja structure check failed (exit {r.returncode}):\n{r.stderr}')
        report = json.loads(r.stdout)
        indexed = {json.loads(l)['path'] for l in open(os.path.join(snap, 'files.jsonl')) if l.strip()}
        gaps = [json.loads(l) for l in open(os.path.join(snap, 'gaps.jsonl')) if l.strip()]

    if r.returncode == 1:
        errors.append('gosanja reports a violation (exit 1)')
    if r.returncode == 4:
        errors.append('gosanja holds a judgment for lack of evidence (exit 4); an indeterminate result fails here')
    for scope in report['inputs']['current']['scopes']:
        for layer in LAYERS:
            if scope['layers'].get(layer) != 'present':
                errors.append(f'layer {layer} is {scope["layers"].get(layer)!r} in the snapshot, not present')
    errors += [f'failed layer: {json.dumps(g)}' for g in gaps if g.get('gap') == 'failed-layer']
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
        for h in ws.get('holds', []):
            errors.append(f'held: {json.dumps(h)}')
        for u in ws.get('undeclared-packages', []):
            errors.append(f'undeclared package {u["site"]["file"]}:{u["site"]["line"]} {u["manager"]}:{u["name"]}')
        for note in rule['coverage'].get('notes', []):
            if note.get('reason') in ('unassigned-file', 'overlapping-groups', 'empty-group'):
                errors.append(f'{note["reason"]}: {json.dumps(note)}')

    for path in sources():
        if not any(path.startswith(pkg) for pkg in packages):
            errors.append(f'{path} is outside every workspace package; Rust sources belong to a crate under crates/')
        elif not in_scope(path, include) or in_scope(path, exclude):
            errors.append(f'{path} is outside the gosanja.toml scope; keep [scope] covering every crate')
        elif path not in indexed and path not in exceptions:
            errors.append(f'{path} is not in the snapshot; reach it through the module tree, or list a tests/ '
                          'support file or a module another platform compiles in '
                          'scripts/check-data/unindexed.tsv with its reason')
    for e in errors:
        print(f'check-structure: {e}', file=sys.stderr)
    if errors:
        sys.exit(1)
    print(f'check-structure: {len(indexed)} files indexed, no violation, nothing held')


if __name__ == '__main__':
    main()
