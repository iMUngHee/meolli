"""Check that the A2UI schemas embedded in crates/a2ui/schemas equal the pinned originals.

Usage: python3 scripts/check-embedded-schemas.py

Every *.json file in crates/a2ui/schemas must be byte-identical to the file of the same
name in specification/v1_0/json/ of the pinned A2UI checkout (scripts/sources.py path
a2ui), and NOTICE must name the pinned commit. Exits 1 otherwise.
"""
import os
import subprocess
import sys

import yaml

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
EMBEDDED = os.path.join(ROOT, 'crates', 'a2ui', 'schemas')


def main():
    r = subprocess.run([sys.executable, os.path.join(ROOT, 'scripts', 'sources.py'), 'path', 'a2ui'],
                       capture_output=True, text=True)
    if r.returncode:
        sys.exit(r.stderr.strip())
    upstream = os.path.join(r.stdout.strip(), 'specification', 'v1_0', 'json')
    pin = yaml.safe_load(open(os.path.join(ROOT, 'docs', 'sources.yaml')))['a2ui']['commit']
    errors = []
    names = sorted(n for n in os.listdir(EMBEDDED) if n.endswith('.json'))
    for name in names:
        original = os.path.join(upstream, name)
        if not os.path.isfile(original):
            errors.append(f'{name}: no such file in specification/v1_0/json at the pin')
        elif open(os.path.join(EMBEDDED, name), 'rb').read() != open(original, 'rb').read():
            errors.append(f'{name}: differs from the pinned original; copy it again from {original}')
    if pin not in open(os.path.join(EMBEDDED, 'NOTICE')).read():
        errors.append(f'NOTICE does not name the pinned commit {pin}; update it with the copies')
    for e in errors:
        print(f'check-embedded-schemas: {e}', file=sys.stderr)
    if errors:
        sys.exit(1)
    print(f'check-embedded-schemas: {len(names)} schemas equal the pinned originals at {pin[:12]}')


if __name__ == '__main__':
    main()
