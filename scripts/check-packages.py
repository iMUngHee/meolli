"""Check the crates' declared dependencies against the policy in gosanja.toml.

Usage: python3 scripts/check-packages.py

Reads `cargo metadata --locked --offline --all-features` and fails when:
- a workspace package is not declared as a module in gosanja.toml;
- a declared dependency from one workspace package on another (normal, build or dev,
  optional or not, for any target) is not allowed by the `crate-layering` rule.

An allowed entry without `scope` permits every kind; `scope = "test"` permits dev
dependencies only. These are the only forms gosanja v0.6.0 accepts, and any other scope
fails here too. gosanja itself sees source references, not manifests, so this check is
what stops a dependency that is declared but not yet used.
"""
import json
import os
import subprocess
import sys
import tomllib

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
RULE = 'crate-layering'


def main():
    policy = tomllib.load(open(os.path.join(ROOT, 'gosanja.toml'), 'rb'))
    modules = {m['package']['name']: m['name'] for m in policy.get('module', [])
               if m.get('package', {}).get('manager') == 'cargo'}
    rules = [r for r in policy.get('rule', []) if r.get('name') == RULE]
    if len(rules) != 1:
        sys.exit(f'check-packages: gosanja.toml must have exactly one rule named {RULE}')
    allowed, errors = {}, []
    for entry in rules[0].get('allowed', []):
        scope = entry.get('scope', 'all')
        if scope not in ('all', 'test'):
            errors.append(f'gosanja.toml: {entry["from"]} -> {entry["to"]} has scope {scope!r}; '
                          'omit scope to allow every kind, or use "test" for dev dependencies only')
        allowed[(entry['from'], entry['to'])] = scope

    meta = json.loads(subprocess.run(
        ['cargo', 'metadata', '--locked', '--offline', '--all-features', '--format-version', '1'],
        cwd=ROOT, check=True, capture_output=True, text=True).stdout)
    members = set(meta['workspace_members'])
    packages = [p for p in meta['packages'] if p['id'] in members]
    names = {p['name'] for p in packages}
    for p in packages:
        if p['name'] not in modules:
            errors.append(f'{p["manifest_path"]}: package {p["name"]} is not a module in gosanja.toml; '
                          'declare it there with its allowed directions in the same change')
    for p in packages:
        for dep in p['dependencies']:
            if dep['name'] not in names or p['name'] not in modules or dep['name'] not in modules:
                continue
            kind = dep['kind'] or 'normal'
            src, dst = modules[p['name']], modules[dep['name']]
            scope = allowed.get((src, dst))
            if scope == 'all' or (scope == 'test' and kind == 'dev'):
                continue
            how = 'only as a dev dependency' if scope == 'test' else 'not at all'
            errors.append(f'{p["manifest_path"]}: {src} -> {dst} ({kind}'
                          f'{", optional" if dep.get("optional") else ""}'
                          f'{", target " + dep["target"] if dep.get("target") else ""}) is allowed {how} '
                          'by gosanja.toml; remove the dependency or change the policy and ARCHITECTURE.md together')
    for e in errors:
        print(f'check-packages: {e}', file=sys.stderr)
    if errors:
        sys.exit(1)
    print(f'check-packages: {len(packages)} packages, all declared; their dependencies follow gosanja.toml')


if __name__ == '__main__':
    main()
