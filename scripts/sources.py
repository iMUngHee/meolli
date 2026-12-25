"""Fetch, locate and check the pinned sources listed in docs/sources.yaml.

Usage:
  python3 scripts/sources.py fetch [NAME...]   clone or update each source and check out its pin
  python3 scripts/sources.py path NAME         print the checkout, refusing one that is not at the pin
  python3 scripts/sources.py check             compare docs/sources.yaml with the baseline table
                                               in docs/README.md

The cache lives outside the repository so every worktree shares it:
${MEOLLI_SOURCES:-${XDG_CACHE_HOME:-$HOME/.cache}/meolli/sources}/<name>. Each entry is a full
clone with an `origin` remote, so docs/checks/upstream.py can compare the pin with upstream.

`path` prints a checkout only when HEAD is the pinned commit, `git status` shows nothing,
ignored files included, no index flag (assume-unchanged, skip-worktree) or sparse checkout
can hide a change, and Git leaves line endings as they are. Tests and the docs checks read
sources through it. Needs PyYAML.
"""
import os
import re
import subprocess
import sys

import yaml

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SOURCES_YAML = os.path.join(ROOT, 'docs', 'sources.yaml')
README = os.path.join(ROOT, 'docs', 'README.md')
ENV = {**os.environ, 'GIT_TERMINAL_PROMPT': '0'}


def cache_root():
    if os.environ.get('MEOLLI_SOURCES'):
        return os.environ['MEOLLI_SOURCES']
    base = os.environ.get('XDG_CACHE_HOME') or os.path.join(os.path.expanduser('~'), '.cache')
    return os.path.join(base, 'meolli', 'sources')


def git(repo, *args, check=True):
    r = subprocess.run(['git', '-C', repo, *args], capture_output=True, text=True, env=ENV)
    if check and r.returncode:
        sys.exit(f'sources: git {" ".join(args)} failed in {repo}: {r.stderr.strip()}')
    return r


def load():
    return yaml.safe_load(open(SOURCES_YAML))


def fetch(names):
    sources = load()
    for name in names or sources:
        if name not in sources:
            sys.exit(f'sources: unknown source {name!r}; known: {", ".join(sources)}')
        meta = sources[name]
        repo = os.path.join(cache_root(), name)
        if not os.path.isdir(os.path.join(repo, '.git')):
            os.makedirs(os.path.dirname(repo), exist_ok=True)
            r = subprocess.run(['git', 'clone', '--quiet', '--no-checkout', meta['repository'], repo],
                               capture_output=True, text=True, env=ENV)
            if r.returncode:
                sys.exit(f'sources: cloning {meta["repository"]} failed: {r.stderr.strip()}')
        else:
            git(repo, 'fetch', '--quiet', '--tags', 'origin')
        git(repo, 'remote', 'set-head', 'origin', '--auto')
        # Git for Windows writes CRLF otherwise, and the checks compare the sources byte for byte.
        git(repo, 'config', 'core.autocrlf', 'false')
        git(repo, 'config', 'core.eol', 'lf')
        if git(repo, 'config', '--get', 'core.sparseCheckout', check=False).stdout.strip() == 'true':
            git(repo, 'sparse-checkout', 'disable')
        git(repo, '-c', 'advice.detachedHead=false', 'checkout', '--quiet', '--force', meta['commit'])
        # A rebuilt index drops assume-unchanged and skip-worktree flags, which `checkout` keeps.
        index = os.path.join(repo, '.git', 'index')
        if os.path.exists(index):
            os.remove(index)
        git(repo, 'reset', '--quiet', '--hard', meta['commit'])
        git(repo, 'clean', '--quiet', '-fdx')
        print(f'{name}: {meta["commit"]} at {repo}')


def problems(name, meta, repo):
    fix = f'run `python3 scripts/sources.py fetch {name}`'
    if not os.path.isdir(os.path.join(repo, '.git')):
        return [f'{repo} is missing; {fix}']
    out = []
    head = git(repo, 'rev-parse', 'HEAD', check=False).stdout.strip()
    if head != meta['commit']:
        out.append(f'HEAD is {head or "unreadable"}, pinned {meta["commit"]}; {fix}')
    status = git(repo, 'status', '--porcelain', '--ignored', '--untracked-files=all').stdout
    if status:
        out.append(f'the checkout has changes:\n{status.rstrip()}\n{fix}')
    flagged = [l for l in git(repo, 'ls-files', '-v').stdout.splitlines() if not l.startswith('H ')]
    if flagged:
        out.append(f'index flags can hide changes ({len(flagged)} files, e.g. {flagged[0]!r}); {fix}')
    sparse = git(repo, 'config', '--get', 'core.sparseCheckout', check=False).stdout.strip()
    if sparse == 'true':
        out.append(f'sparse checkout is on; run `git -C {repo} sparse-checkout disable`, then {fix}')
    autocrlf = git(repo, 'config', '--type=bool', '--get', 'core.autocrlf', check=False).stdout.strip()
    eol = git(repo, 'config', '--get', 'core.eol', check=False).stdout.strip()
    if autocrlf == 'true' or (os.linesep != '\n' and eol != 'lf'):
        out.append(f'Git converts line endings here; {fix}')
    return out


def path(name):
    sources = load()
    if name not in sources:
        sys.exit(f'sources: unknown source {name!r}; known: {", ".join(sources)}')
    repo = os.path.join(cache_root(), name)
    found = problems(name, sources[name], repo)
    if found:
        sys.exit('\n'.join(f'sources: {name}: {p}' for p in found))
    print(repo)


def check():
    sources = load()
    rows = {}
    for line in open(README).read().split('## Source baseline', 1)[-1].split('\n'):
        m = re.match(r'^\| (.+?) \| (https://\S+) \| commit `([0-9a-f]{40})` \((\d{4}-\d{2}-\d{2})\) \| (.+?) \|$', line)
        if m:
            rows[m.group(2)] = {'commit': m.group(3), 'date': m.group(4), 'license': m.group(5)}
    bad = []
    for name, meta in sources.items():
        row = rows.pop(meta['repository'], None)
        if row is None:
            bad.append(f'{name}: {meta["repository"]} has no row in the docs/README.md baseline table')
            continue
        for key in ('commit', 'date', 'license'):
            if str(meta[key]) != row[key]:
                bad.append(f'{name}: {key} is {meta[key]} in docs/sources.yaml but {row[key]} in docs/README.md')
    bad += [f'docs/README.md lists {repo}, which docs/sources.yaml does not' for repo in rows]
    for b in bad:
        print(f'sources: {b}', file=sys.stderr)
    if bad:
        sys.exit('sources: update docs/sources.yaml and the docs/README.md "Source baseline" table together')
    print(f'sources: docs/sources.yaml and docs/README.md agree on {len(sources)} sources')


def main(argv):
    if argv[:1] == ['fetch']:
        fetch(argv[1:])
    elif len(argv) == 2 and argv[0] == 'path':
        path(argv[1])
    elif argv == ['check']:
        check()
    else:
        sys.exit(__doc__)


if __name__ == '__main__':
    main(sys.argv[1:])
