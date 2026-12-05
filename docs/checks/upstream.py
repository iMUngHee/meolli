"""Report how the pinned sources in docs/sources.yaml have moved upstream.

Usage:
  python3 docs/checks/upstream.py [--no-fetch] [--target NAME=REV] [--pin NAME=REV] NAME=CHECKOUT ...
Example:
  python3 docs/checks/upstream.py a2ui=$(python3 scripts/sources.py path a2ui) ...

For each named source it compares the pinned commit with the target (by default
the remote's default branch after a fetch, re-read with `git remote set-head origin --auto`;
a checkout without origin/HEAD is an error rather than a comparison against its own HEAD) and reports the commits between
them, changed files under the watched paths with the scope documents they
affect, and source-specific changes:

- a2ui: feature IDs and conformance case keys added, removed or changed, and
  release tags made after the pinned commit;
- discord: component types and structure fields added or removed, and
  change-log entries dated after the pinned date;
- pager: the relay protocol version, the relay record and result fields, the
  "Relaying between stores" section of docs/reference.md, and new CHANGELOG
  releases.

A source without a specific extractor gets the commit count and the watched-path diff only.

Exits 1 when any source's target differs from its pinned commit, even when no
watched path changed, and 0 when every target equals its pin. With --no-fetch a
missing pinned commit is an error instead of a fetch. The working tree of a
checkout is never modified; without --no-fetch, `git fetch` updates its
remote-tracking refs and tags. Needs PyYAML.
"""
import datetime
import fnmatch
import hashlib
import json
import os
import re
import subprocess
import sys

import yaml

HERE = os.path.dirname(os.path.abspath(__file__))
SOURCES = yaml.safe_load(open(os.path.join(HERE, '..', 'sources.yaml')))


ENV = {**os.environ, 'GIT_TERMINAL_PROMPT': '0'}


def git(repo, *args, check=True):
    r = subprocess.run(['git', '-C', repo, *args], capture_output=True, text=True, env=ENV)
    if check and r.returncode:
        raise SystemExit(f'git {" ".join(args)} failed in {repo}: {r.stderr.strip()}')
    return r.stdout


def show(repo, rev, path):
    r = subprocess.run(['git', '-C', repo, 'show', f'{rev}:{path}'], capture_output=True, text=True, env=ENV)
    return r.stdout if r.returncode == 0 else None


def files(repo, rev, prefix):
    return git(repo, 'ls-tree', '-r', '--name-only', rev, '--', prefix).split()


def glob_regex(pattern):
    out, i = '', 0
    while i < len(pattern):
        if pattern.startswith('**/', i):
            out += '(?:.*/)?'; i += 3
        elif pattern[i] == '*':
            out += '[^/]*'; i += 1
        else:
            out += re.escape(pattern[i]); i += 1
    return re.compile(out + '$')



def a2ui(repo, pin, tgt, meta):
    notes = []
    ids = lambda rev: {f['id'] for f in yaml.safe_load(show(repo, rev, 'conformance/features.yaml') or '[]')}
    old, new = ids(pin), ids(tgt)
    notes += [f'feature IDs added: {sorted(new - old)}'] if new - old else []
    notes += [f'feature IDs removed: {sorted(old - new)}'] if old - new else []

    def cases(rev):
        manifest = json.loads(show(repo, rev, 'conformance/manifest_corpora.json'))
        pats = [glob_regex(p) for spec in manifest.values() for p in spec['include']]
        out = {}
        for f in files(repo, rev, 'conformance'):
            rel = f[len('conformance/'):]
            if not any(p.match(rel) for p in pats):
                continue
            doc = yaml.safe_load(show(repo, rev, f))
            tests_form = isinstance(doc, dict)
            for it in (doc.get('tests') if tests_form else doc) or []:
                if isinstance(it, dict):
                    cid = (it.get('id') or it.get('name')) if tests_form else it.get('name')
                    if cid:
                        out[f'{rel}::{cid}'] = hashlib.sha1(json.dumps(it, sort_keys=True, default=str).encode()).hexdigest()
        return out
    oc, nc = cases(pin), cases(tgt)
    for label, keys in (('conformance cases added', sorted(nc.keys() - oc.keys())),
                        ('conformance cases removed', sorted(oc.keys() - nc.keys())),
                        ('conformance cases changed', sorted(k for k in oc.keys() & nc.keys() if oc[k] != nc[k]))):
        if keys:
            notes.append(f'{label} ({len(keys)}): {keys[:20]}{" ..." if len(keys) > 20 else ""}')
    tags = [t for t in git(repo, 'tag', '--contains', pin).split() if git(repo, 'rev-list', '-n1', t).strip() != pin]
    if tags:
        notes.append(f'release tags after the pin: {tags}')
    return notes


def discord(repo, pin, tgt, meta):
    def parse(rev):
        ref = (show(repo, rev, 'developers/components/reference.mdx') or '').split('\n')
        types = {int(m.group(1)) for l in ref for m in [re.match(r'^\| (\d+)\s+\| \[', l)] if m}
        fields, cur, i = set(), None, 0
        while i < len(ref):
            h = re.match(r'^#{2,6} (.+)$', ref[i])
            if h:
                cur = h.group(1).strip()
            if cur and re.search(r'(Structure|Object)$', cur) and ref[i].startswith('| Field'):
                i += 2
                while i < len(ref) and ref[i].startswith('|'):
                    fields.add(f"{cur.replace(' Structure', '').replace(' Object', '')}."
                               f"{re.sub(r'[?\\* ]', '', ref[i].strip('|').split('|')[0])}")
                    i += 1
                continue
            i += 1
        return types, fields
    (ot, of), (nt, nf) = parse(pin), parse(tgt)
    notes = []
    for label, a, b in (('component types', ot, nt), ('structure fields', of, nf)):
        if b - a:
            notes.append(f'{label} added: {sorted(b - a)}')
        if a - b:
            notes.append(f'{label} removed: {sorted(a - b)}')
    pinned = datetime.date.fromisoformat(str(meta['date']))
    log = show(repo, tgt, 'developers/change-log.mdx') or ''
    newer = [d for d in re.findall(r'<Update label="([A-Z][a-z]+ \d{1,2}, \d{4})"', log)
             if datetime.datetime.strptime(d, '%B %d, %Y').date() > pinned]
    if newer:
        notes.append(f'change-log entries after {pinned}: {newer}')
    return notes


def pager(repo, pin, tgt, meta):
    notes = []
    version = lambda rev: (re.search(r'const Version = (\d+)', show(repo, rev, 'internal/relay/relay.go') or '') or [None, None])[1]
    if version(pin) != version(tgt):
        notes.append(f'relay protocol version: {version(pin)} -> {version(tgt)}')

    def struct(rev, name):
        src = show(repo, rev, 'internal/relay/relay.go') or ''
        m = re.search(rf'type {name} struct {{(.*?)\n}}', src, re.S)
        return [l.strip() for l in (m.group(1).split('\n') if m else []) if l.strip() and not l.strip().startswith('//')]
    for name in ('Record', 'Result'):
        if struct(pin, name) != struct(tgt, name):
            notes.append(f'relay {name} fields changed: {struct(pin, name)} -> {struct(tgt, name)}')

    def section(rev):
        m = re.search(r'\n## Relaying between stores\n(.*?)(?=\n## )', show(repo, rev, 'docs/reference.md') or '', re.S)
        return m.group(1) if m else ''
    if section(pin) != section(tgt):
        notes.append('docs/reference.md "Relaying between stores" changed')
    rel = lambda rev: re.findall(r'^## (\S+)', show(repo, rev, 'CHANGELOG.md') or '', re.M)
    new_releases = [v for v in rel(tgt) if v not in rel(pin)]
    if new_releases:
        notes.append(f'CHANGELOG releases after the pin: {new_releases}')
    return notes


EXTRACT = {'a2ui': a2ui, 'discord': discord, 'pager': pager}


def main(argv):
    fetch, targets, pins, repos = True, {}, {}, {}
    while argv:
        a = argv.pop(0)
        if a == '--no-fetch':
            fetch = False
        elif a in ('--target', '--pin'):
            k, v = argv.pop(0).split('=', 1)
            (targets if a == '--target' else pins)[k] = v
        else:
            k, v = a.split('=', 1)
            repos[k] = v
    drift = False
    for name, repo in repos.items():
        meta = SOURCES[name]
        pin = pins.get(name, meta['commit'])
        if fetch:
            git(repo, 'fetch', '--quiet', '--tags', 'origin')
            git(repo, 'remote', 'set-head', 'origin', '--auto')
        if subprocess.run(['git', '-C', repo, 'cat-file', '-e', f'{pin}^{{commit}}'], capture_output=True).returncode:
            if not fetch:
                raise SystemExit(f'{name}: pinned commit {pin} is not in {repo}; run without --no-fetch or fetch it first')
            git(repo, 'fetch', '--quiet', '--depth', '1', 'origin', pin)
        tgt = targets.get(name)
        if not tgt:
            tgt = git(repo, 'symbolic-ref', '--quiet', 'refs/remotes/origin/HEAD', check=False).strip()
            if not tgt:
                raise SystemExit(f'{name}: {repo} has no origin/HEAD; fetch it (python3 scripts/sources.py fetch {name}) '
                                 f'or pass --target {name}=REV')
        tgt_sha = git(repo, 'rev-parse', tgt).strip()
        print(f'## {name}: pinned {pin[:12]} ({meta["date"]}) -> {tgt} {tgt_sha[:12]}')
        if tgt_sha == git(repo, 'rev-parse', pin).strip():
            print('   no drift'); continue
        count = git(repo, 'rev-list', '--count', f'{pin}..{tgt_sha}', check=False).strip() or '?'
        print(f'   commits: {count}')
        affected = set()
        for path, docs in meta['watch'].items():
            changed = git(repo, 'diff', '--name-only', pin, tgt_sha, '--', path).split()
            if changed:
                affected.update(docs)
                print(f'   {path}: {len(changed)} files changed: {changed[:8]}{" ..." if len(changed) > 8 else ""}')
        notes = EXTRACT[name](repo, pin, tgt_sha, meta) if name in EXTRACT else []
        for n in notes:
            print(f'   {n}')
        print(f'   affected scope documents: {sorted(affected) or "none (commits moved outside the watched paths)"}')
        drift = True
    return 1 if drift else 0


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
