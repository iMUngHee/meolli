"""Check that every file the conformance corpora reference exists in the pinned A2UI checkout.

Usage: python3 docs/checks/fixtures.py <a2ui checkout>

Collects values whose key ends in Path, File, fixture, path, file or Dir and whose
value ends in .json, .yaml, .md, .txt or .png, and list values under keys ending
in Paths or Files (such as catalogPaths), across the suites that
conformance/manifest_corpora.json includes, and lists those it cannot find.

A reference counts as present only when it names a regular file inside the checkout. The
known exceptions are listed below: an intended absence must have nothing at all at its path
(no file, directory or link), and a value that is not a file is ignored. Exits 1 on an
unexpected missing file, on anything at an intended-absence path, and on a listed exception
that no longer occurs. Needs PyYAML.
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
# (suite, value): the case expects CatalogError because this catalog does not exist
# (docs/a2ui/conformance.md, "Fixtures").
INTENDED_ABSENT = {('conformance/agent/catalog_provider.yaml', 'test_data/catalogs/catalog_not_here.json')}
# (suite, value): action context values that look like paths.
NOT_FILES = {('conformance/core/url_security_policy.yaml', 'a.png'),
             ('conformance/core/actions.yaml', '/custom/file.txt'),
             ('conformance/core/actions.yaml', '/documents/report.md')}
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
    walk(yaml.safe_load(open(suite)), os.path.relpath(suite, root).replace(os.sep, '/'))
real_root = os.path.realpath(root)


def candidates(s, v):
    return [os.path.join(root, v), os.path.join(conf, v), os.path.join(root, os.path.dirname(s), v)]


def present(s, v):
    return any(os.path.isfile(c) and os.path.realpath(c).startswith(real_root + os.sep) for c in candidates(s, v))


missing = [(s, v) for s, v in refs if (s, v) not in NOT_FILES and not present(s, v)]
unexpected = [m for m in missing if m not in INTENDED_ABSENT]
occupied = [(s, v) for s, v in INTENDED_ABSENT if any(os.path.lexists(c) for c in candidates(s, v))]
stale = sorted((INTENDED_ABSENT | NOT_FILES) - set(refs))
print(f'suites={len(suites)} refs={len(refs)} present={len(refs) - len(missing) - sum(r in NOT_FILES for r in refs)} '
      f'intended_absence={len(missing) - len(unexpected)} not_files={sum(r in NOT_FILES for r in refs)} '
      f'unexpected_missing={len(unexpected)}')
for m in unexpected:
    print('MISSING', *m)
for m in occupied:
    print('PRESENT AT INTENDED ABSENCE', *m)
for m in stale:
    print('STALE EXCEPTION (no longer referenced)', *m)
sys.exit(1 if unexpected or occupied or stale else 0)
