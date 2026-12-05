"""Check that every file the conformance corpora reference exists in the pinned A2UI checkout.

Usage: python3 docs/checks/fixtures.py <a2ui checkout>

Collects values whose key ends in Path, File, fixture, path, file or Dir and whose
value ends in .json, .yaml, .md, .txt or .png, and list values under keys ending
in Paths or Files (such as catalogPaths), across the suites that
conformance/manifest_corpora.json includes, and lists those it cannot find.
Needs PyYAML.
"""
import glob
import json
import os
import re
import sys

import yaml

root = sys.argv[1]
conf = os.path.join(root, 'conformance')
manifest = json.load(open(os.path.join(conf, 'manifest_corpora.json')))
suites = {p for spec in manifest.values() for pattern in spec['include']
          for p in glob.glob(os.path.join(conf, pattern), recursive=True)}
key = re.compile(r'(Path|File|fixture|path|file|Dir|dir)$')
refs = []


def walk(node, suite):
    if isinstance(node, dict):
        for k, v in node.items():
            if isinstance(v, str) and key.search(k) and re.search(r'\.(json|ya?ml|md|txt|png)$', v):
                refs.append((suite, v))
            elif isinstance(v, list) and re.search(r'(Paths|paths|Files|files)$', k):
                refs.extend((suite, x) for x in v if isinstance(x, str) and re.search(r'\.(json|ya?ml)$', x))
            walk(v, suite)
    elif isinstance(node, list):
        for item in node:
            walk(item, suite)


for suite in sorted(suites):
    walk(yaml.safe_load(open(suite)), os.path.relpath(suite, root))
missing = [(s, v) for s, v in refs if not any(os.path.exists(c) for c in (
    os.path.join(root, v), os.path.join(conf, v), os.path.join(root, os.path.dirname(s), v)))]
print(f'suites={len(suites)} refs={len(refs)} present={len(refs) - len(missing)} missing={len(missing)}')
for m in missing:
    print('MISSING', *m)
