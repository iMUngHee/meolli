"""Check the Discord catalog scope document against the pinned sources.

Usage: python3 docs/checks/catalog.py <a2ui checkout> <discord-api-docs checkout> docs/discord/catalog.md

Checks that every component type and every structure field in the pinned
Discord components reference has a row in the document, then runs the marked
examples: the catalog excerpt against catalog_definition.json, each payload
against agent_to_renderer.json with the excerpt as catalog.json, the
composition rules from the excerpt, and the action row slot rule.
Exits 1 on a missing, unknown or duplicated component type, a missing, duplicated, unknown
or incomplete field row, a missing or repeated example or expect marker (the catalog
excerpt has one example marker; each payload example has one example and one expect
marker), a schema error, and an example whose result differs from its expect marker.
Needs jsonschema 4.x (with its referencing package).
"""
import sys, re, json, collections
from jsonschema import Draft202012Validator
from referencing import Registry
from referencing.jsonschema import DRAFT202012
a2ui, dapi, doc = sys.argv[1:4]
text = open(doc).read()
ref = open(f'{dapi}/developers/components/reference.mdx').read().split('\n')
start = ref.index('###### Component Types')
types = set()
for l in ref[start:]:
    if l.startswith('##') and l != '###### Component Types':
        break
    m = re.match(r'^\| (\d+)\s+\| \[', l)
    if m: types.add(int(m.group(1)))
doc_type_rows = [int(m) for m in re.findall(r'^\| `\w+` \| (\d+) \|', text, re.M)]
doc_types = set(doc_type_rows)
dup_types = sorted(t for t in doc_types if doc_type_rows.count(t) > 1)
fields, cur, i = set(), None, 0
while i < len(ref):
    h = re.match(r'^#{2,6} (.+)$', ref[i])
    if h: cur = h.group(1).strip()
    if cur and re.search(r'(Structure|Object)$', cur) and ref[i].startswith('| Field'):
        i += 2
        while i < len(ref) and ref[i].startswith('|'):
            name = re.sub(r'[?\\* ]', '', ref[i].strip('|').split('|')[0])
            fields.add(f"{cur.replace(' Structure', '').replace(' Object', '')}.{name}"); i += 1
        continue
    i += 1
rows = [l.split('|')[1:-1] for l in text.split('\n') if re.match(r'^\| [A-Z][\w ]*\.\w+ \|', l)]
seen = collections.Counter(r[0].strip() for r in rows)
bad = [r[0].strip() for r in rows if r[1].strip() not in ('Represent', 'Renderer', 'Inbound', 'Exclude') or not r[2].strip()]
print(f'types={len(types)} doc_types={len(doc_types)} missing_types={sorted(types - doc_types)} unknown_types={sorted(doc_types - types)} duplicate_types={dup_types}')
missing_f = fields - set(seen)
dup_f = [k for k, v in seen.items() if v > 1]
scope_failed = bool(not types or types - doc_types or doc_types - types or dup_types or missing_f or dup_f or set(seen) - fields or bad)
print(f'fields={len(fields)} rows={len(rows)} missing={sorted(fields - set(seen))} duplicate={sorted(k for k, v in seen.items() if v > 1)} unknown={sorted(set(seen) - fields)} incomplete={bad}')
REQUIRED = {'catalog': ('example',), 'valid': ('example', 'expect'),
            'invalid-parent': ('example', 'expect'), 'over-limit': ('example', 'expect')}
markers = collections.Counter(re.findall(r'<!-- (example|expect): ([\w-]+)', text))
marker_problems = [f'{kind} {name}: {markers[(kind, name)]}' for name, kinds in REQUIRED.items()
                   for kind in kinds if markers[(kind, name)] != 1]
marker_problems += [f'{kind} {name}: not a known example' for kind, name in markers if name not in REQUIRED]
marker_problems += ['expect catalog: the catalog excerpt takes no expect marker'] if markers[('expect', 'catalog')] else []
print(f'marker_problems={marker_problems}')
ex = dict(re.findall(r'<!-- example: ([\w-]+) -->\n(?:<!--[^\n]*-->\n)*```json\n(.*?)\n```', text, re.S))
ex = {k: json.loads(v) for k, v in ex.items()}
J = f'{a2ui}/specification/v1_0/json'
load = lambda n: json.load(open(f'{J}/{n}'))
ct, cdef, a2r = load('common_types.json'), load('catalog_definition.json'), load('agent_to_renderer.json')
cat = ex['catalog']
base = 'https://a2ui.org/specification/v1_0/'
served = dict(cat, **{'$id': base + 'catalog.json'})
reg = Registry().with_resources([(base + n, DRAFT202012.create_resource(d)) for n, d in
      [('common_types.json', ct), ('catalog_definition.json', cdef), ('agent_to_renderer.json', a2r), ('catalog.json', served)]])
errs = sorted(Draft202012Validator(cdef, registry=reg).iter_errors(cat), key=str)
allowed_root = {'$schema', '$id', 'protocolVersion', 'title', 'description', 'catalogId', 'instructions', 'metadata', 'components', 'functions', '$defs'}
disc = [k for k, v in cat['components'].items() if v['properties']['component'].get('const') != k]
listed = {d.get('$ref', '').split('/')[-1] for d in cat.get('$defs', {}).get('anyComponent', {}).get('oneOf', [])}
unlisted = sorted(set(cat['components']) - listed)
print(f'catalog: schema_errors={len(errs)} id_matches={cat.get("$id") == cat.get("catalogId")} extra_root_keys={sorted(set(cat) - allowed_root)} bad_discriminators={disc} not_in_anyComponent={unlisted}')
failed = bool(errs or disc or unlisted or cat.get('$id') != cat.get('catalogId'))
expect = {m[0]: (m[1], m[2] or None) for m in re.findall(r'<!-- expect: ([\w-]+) (\S+)(?: (\S+))? -->', text)}
for e in errs[:5]: print('  ', e.message[:160])
slot_ref = lambda s: s.get('$ref', '').split('#/$defs/')[-1] if s.get('$ref', '').startswith('common_types.json') else None
def check(name):
    msg = ex[name]['createSurface']; comps = msg['components']
    serrs = list(Draft202012Validator(a2r, registry=reg).iter_errors(ex[name]))
    byid = {c['id']: (i, c) for i, c in enumerate(comps)}
    result = None
    for pi, p in enumerate(comps):  # composition: child allowedParents first, then parent allowedChildren
        pdef = cat['components'][p['component']]
        for prop, sch in pdef['properties'].items():
            kind = slot_ref(sch)
            if kind not in ('Child', 'ChildList') or prop not in p: continue
            kids = [p[prop]] if kind == 'Child' else p[prop]
            for ki, kid in enumerate(kids):
                ci, c = byid[kid]; cdef_ = cat['components'][c['component']]
                if 'allowedParents' in cdef_ and p['component'] not in cdef_['allowedParents']:
                    result = result or ('UNALLOWED_PARENT', f'/components/{ci}')
                if 'allowedChildren' in pdef and c['component'] not in pdef['allowedChildren']:
                    result = result or ('UNALLOWED_CHILD', f'/components/{pi}/{prop}' + ('' if kind == 'Child' else f'/{ki}'))
    root = byid['root'][1]
    if 'allowedParents' in cat['components'][root['component']] and 'Surface' not in cat['components'][root['component']]['allowedParents']:
        result = result or ('UNALLOWED_PARENT', f'/components/{byid["root"][0]}')
    if not result:  # Discord check: action row slot rule
        for i, c in enumerate(comps):
            if c['component'] == 'ActionRow':
                kinds = [byid[k][1]['component'] for k in c['children']]
                selects = [k for k in kinds if k.endswith('Select')]
                if (selects and len(kinds) != 1) or len(kinds) > 5 or not kinds:
                    result = ('VALIDATION_FAILED', f'/components/{i}/children')
    got = result or ('accepted', None)
    ok = not serrs and expect.get(name) == got
    print(f'{name}: schema_errors={len(serrs)} result={got[0]}{" " + got[1] if got[1] else ""} expected={" ".join(x for x in expect.get(name, ("?",)) if x)} {"ok" if ok else "MISMATCH"}')
    for e in serrs[:3]: print('  ', e.message[:160])
    return ok
payloads = sorted(k for k in ex if k != 'catalog')
missing_expect = [k for k in payloads if k not in expect]
print(f'payload_examples={len(payloads)} missing_expect={missing_expect} unknown_expect={sorted(set(expect) - set(payloads))}')
results = [check(n) for n in payloads if n in expect]
failed = failed or bool(missing_expect) or bool(set(expect) - set(payloads)) or scope_failed or bool(marker_problems)
sys.exit(0 if results and all(results) and not failed else 1)
