"""Check that a scope document has exactly one decision row per A2UI feature ID.

Usage: python3 docs/checks/features.py <a2ui checkout> <document> <prefix> [<prefix> ...]
Example: python3 docs/checks/features.py ../a2ui docs/a2ui/core.md F-CORE

Reads conformance/features.yaml from the pinned A2UI checkout and the rows of the
form `| F-XXX-NN | Include|Later|Exclude | rationale | ... |` from the document.
Exits 1 when an ID is missing, duplicated, unknown or has an incomplete row.
Needs PyYAML.
"""
import collections
import re
import sys

import yaml

root, doc, *prefixes = sys.argv[1:]
features = yaml.safe_load(open(f'{root}/conformance/features.yaml'))
lines = open(doc).read().split('\n')
failed = False
for prefix in prefixes:
    ids = {f['id'] for f in features if f['id'].startswith(prefix + '-')}
    rows = [l.split('|')[1:-1] for l in lines if re.match(rf'^\| {prefix}-\d+ \|', l)]
    seen = collections.Counter(r[0].strip() for r in rows)
    incomplete = [r[0].strip() for r in rows if r[1].strip() not in ('Include', 'Later', 'Exclude') or not r[2].strip()]
    print(f'{prefix}: ids={len(ids)} rows={len(rows)} missing={sorted(ids - set(seen))} '
          f'duplicate={sorted(k for k, v in seen.items() if v > 1)} unknown={sorted(set(seen) - ids)} incomplete={incomplete}')
    failed |= bool(ids - set(seen) or any(v > 1 for v in seen.values()) or set(seen) - ids or incomplete or not ids)
sys.exit(1 if failed else 0)
