"""Apply the conformance rules in docs/a2ui/conformance-rules.yaml to every case in the pinned corpora.

Usage: python3 docs/checks/conformance.py <a2ui checkout> docs [--write-selection PATH]
       [--write-agent-selection PATH]

With --write-selection, also writes the selected run cases of the core corpus (suites
under core/) to PATH as a sorted JSON list of {suite, case, action}; the core's Rust
conformance harness builds its tests from that file. --write-agent-selection does the same
for the agent corpus (suites under agent/), read by the agent tooling's harness.

Also checks that every row of the rule table in docs/a2ui/conformance.md equals
the rule it summarizes, and that every run case containing a function call or a
formatString template is matched by a rule marked `calls: validation-only`,
and that no run case loads a pre-1.0 catalog or sends a pre-1.0 message.
Reports unmatched cases, duplicate case keys, unused rules, listed case IDs that
do not exist, run cases that tag a feature decided Later or Exclude in the
feature documents, skipped cases that tag an included feature without a
follow-up, the fixture status of run cases, and the harness actions they need.
Exits 1 on any of those problems, on a case row without an identifier, and on a rule
whose decision is neither `run` nor `skip`. Needs PyYAML.
"""
import sys, os, re, glob, json, fnmatch, collections, yaml
root, docs = sys.argv[1], sys.argv[2]
def option(name):
    return sys.argv[sys.argv.index(name) + 1] if name in sys.argv else None
selection_path = option('--write-selection')
agent_selection_path = option('--write-agent-selection')
selection = []
agent_selection = []
conf = os.path.join(root, 'conformance')
text = open(os.path.join(docs, "a2ui/conformance.md")).read()
rules = yaml.safe_load(open(os.path.join(docs, "a2ui/conformance-rules.yaml")))
table = [[c.strip() for c in l.split('|')[1:-1]] for l in text.split('\n') if re.match(r'^\| R\d+ \|', l)]
def expected_row(i, r):
    parts = [f"`{r['suite']}`"]
    for k, label in (('versions', 'versions'), ('actions', 'actions'), ('features_any', 'features'), ('cases', 'cases'), ('has', 'text contains')):
        if k in r:
            parts.append(f"{label} " + ', '.join(f"`{v}`" for v in r[k]))
    if r.get('calls'):
        parts.append(f"calls {r['calls']}")
    if r.get('allow_tags'):
        parts.append('allowed tags ' + ', '.join(f"`{v}`" for v in r['allow_tags']))
    if r.get('pre10_ok'):
        parts.append('pre-1.0 references allowed')
    if r.get('intended_absence'):
        parts.append('intended absence ' + ', '.join(f"`{v}`" for v in r['intended_absence']))
    return [f'R{i}', '; '.join(parts).replace('|', '\\|'), r['decision'], r['reason'].replace('|', '\\|'), (r.get('followup') or '-').replace('|', '\\|')]
table_mismatch = [f'R{i}' for i, r in enumerate(rules, 1) if i > len(table) or table[i - 1] != expected_row(i, r)]
table_mismatch += [row[0] for row in table[len(rules):]]
dec = {}
for d in ('a2ui/core.md', 'a2ui/agent.md', 'discord/renderer.md'):
    for l in open(os.path.join(docs, d)):
        m = re.match(r'^\| (F-[A-Z]+-\d+) \| (Include|Later|Exclude) \|', l)
        if m: dec[m.group(1)] = m.group(2)
man = json.load(open(os.path.join(conf, 'manifest_corpora.json')))
suites = sorted({os.path.relpath(p, conf).replace(os.sep, '/') for spec in man.values() for pat in spec['include'] for p in glob.glob(os.path.join(conf, pat), recursive=True)})
def norm(v): return v.lstrip('v') if isinstance(v, str) else None
def version(it, doc):
    for src in (it, it.get('args') if isinstance(it.get('args'), dict) else {}, it.get('catalog') if isinstance(it.get('catalog'), dict) else {}, doc if isinstance(doc, dict) else {}):
        for k in ('protocolVersion', 'protocol_version', 'version'):
            if norm(src.get(k)): return norm(src.get(k))
    return '?'
def match(r, s, cid, it, v):
    if not fnmatch.fnmatch(s, r['suite']) and not (r['suite'].endswith('/**') and s.startswith(r['suite'][:-2])) and r['suite'] != '**': return False
    if 'versions' in r and v not in r['versions']: return False
    if 'actions' in r and str(it.get('action')) not in r['actions']: return False
    if 'features_any' in r and not set(it.get('features') or []) & set(r['features_any']): return False
    if 'cases' in r and (cid not in r['cases'] or '*' in r['suite']): return False
    if 'has' in r and not any(h in json.dumps(it) for h in r['has']): return False
    return True
fx = collections.Counter(); absent = []
KEY = re.compile(r'(Path|File|fixture|path|file|Dir|dir)$')
PRE10 = re.compile(r'catalogs/basic/v0_[89]|"version":\s*"v?0\.[89]')
CALL = re.compile(r'["\']?@call["\']?\s*:|\$\{')
def fixture_text(it):
    out = json.dumps(it)
    for v in re.findall(r'"([\w./-]+\.(?:ya?ml|json))"', out):
        for c in (os.path.join(conf, v), os.path.join(root, v)):
            if os.path.isfile(c) and 'catalogs/basic' not in c:
                out += open(c).read()
    return out
def files(n):
    if isinstance(n, dict):
        for k, v in n.items():
            if isinstance(v, str) and KEY.search(k) and re.search(r'\.(json|ya?ml|md|txt|png)$', v): yield v
            elif isinstance(v, list) and re.search(r'(Paths|paths|Files|files)$', k):
                yield from (x for x in v if isinstance(x, str) and re.search(r'\.(json|ya?ml)$', x))
            yield from files(v)
    elif isinstance(n, list):
        for x in n: yield from files(x)
calls_run = 0
malformed = []
bad_decisions = [f'R{i}: {r.get("decision")!r}' for i, r in enumerate(rules, 1) if r.get('decision') not in ('run', 'skip')]
used = collections.Counter(); out = collections.Counter(); unmatched = []; conflicts = []; nofollow = []; seen = collections.Counter(); actions = collections.Counter()
for s in suites:
    doc = yaml.safe_load(open(os.path.join(conf, s)))
    tests_form = isinstance(doc, dict)
    items = doc.get('tests') if tests_form else doc
    for it in items or []:
        if not isinstance(it, dict):
            malformed.append(f'{s}: case entry is not a mapping: {str(it)[:60]}'); continue
        cid = (it.get('id') or it.get('name')) if tests_form else it.get('name')
        if not cid:
            malformed.append(f'{s}: case without an identifier: {json.dumps(it)[:60]}'); continue
        key = f'{s}::{cid}'; seen[key] += 1
        v = version(it, doc)
        r = next((i for i, r in enumerate(rules) if match(r, s, cid, it, v)), None)
        if r is None: unmatched.append(key); continue
        used[r] += 1; d = rules[r]['decision']; out[d] += 1
        feats = it.get('features') or []
        if d == 'run':
            entry = {'suite': s, 'case': cid, 'action': str(it.get('action'))}
            if s.startswith('core/'):
                selection.append(entry)
            elif s.startswith('agent/'):
                agent_selection.append(entry)
            actions[f"{s.split('/')[0]}:{it.get('action')}"] += 1
            fs = [f for f in files(it) if not f.startswith('/')]
            if not fs: fx['none'] += 1
            elif all(any(os.path.isfile(c) for c in (os.path.join(root, f), os.path.join(conf, f), os.path.join(conf, os.path.dirname(s), f))) for f in fs): fx['file'] += 1
            else:
                fx['intended_absence'] += 1; absent.append(key)
                if cid not in rules[r].get('intended_absence', []):
                    conflicts.append(f'{key} references a missing fixture not declared as an intended absence')
            bad = [f for f in feats if dec.get(f) in ('Later', 'Exclude') and f not in rules[r].get('allow_tags', [])]
            if CALL.search(fixture_text(it)) and rules[r].get('calls') != 'validation-only':
                conflicts.append(f'{key} runs with function calls but rule {r + 1} is not marked calls: validation-only')
            if CALL.search(fixture_text(it)): calls_run += 1
            if PRE10.search(json.dumps(it)) and not rules[r].get('pre10_ok'):
                conflicts.append(f'{key} runs but uses a pre-1.0 catalog or message')
            if bad: conflicts.append(f'{key} runs but tags {bad}')
        elif any(dec.get(f) == 'Include' for f in feats) and not rules[r].get('followup'):
            nofollow.append(f'{key} (rule {r}) skips Include {[f for f in feats if dec.get(f) == "Include"]}')
listed = [(r['suite'], c) for r in rules for c in r.get('cases', [])]
print(f'suites={len(suites)} cases={sum(seen.values())} run={out["run"]} skip={out["skip"]} unmatched={len(unmatched)} duplicate_keys={sum(1 for v in seen.values() if v > 1)}')
print(f'rules={len(rules)} table_rows={len(table)} table_mismatch={table_mismatch}')
print(f'unused_rules={[f"R{i + 1}" for i in range(len(rules)) if not used[i]]} unknown_listed_cases={[f'{s}::{c}' for s, c in listed if f'{s}::{c}' not in seen]}')
print(f'run_cases_with_function_calls={calls_run} (validation only, per rule)')
print(f'run_case_conflicts={len(conflicts)} skipped_include_without_followup={len(nofollow)}')
for x in (unmatched + conflicts + nofollow)[:25]: print('  ', x)
print(f'run_case_fixtures={dict(fx)} intended_absence={absent}')
print('harness_actions_for_run_cases=' + json.dumps(dict(sorted(actions.items()))))
print(f'malformed_cases={len(malformed)} bad_decisions={bad_decisions}')
for x in malformed[:25]: print('  ', x)
unused = [i for i in range(len(rules)) if not used[i]]
unknown = [c for s, c in listed if f'{s}::{c}' not in seen]
counted = out['run'] + out['skip'] == sum(seen.values()) - len(unmatched)
failed = (unmatched or any(v > 1 for v in seen.values()) or table_mismatch or unused or unknown or conflicts
          or nofollow or malformed or bad_decisions or not counted)
for path, entries in ((selection_path, selection), (agent_selection_path, agent_selection)):
    if path:
        with open(path, 'w', newline='\n') as f:
            json.dump(sorted(entries, key=lambda e: (e['suite'], e['case'])), f, indent=1, ensure_ascii=False)
            f.write('\n')
sys.exit(1 if failed else 0)
