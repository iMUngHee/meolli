"""Check the Discord catalog scope document against the pinned sources and the catalog.

Usage: python3 docs/checks/catalog.py <a2ui checkout> <discord-api-docs checkout> docs/discord/catalog.md crates/discord-render/catalog/discord.json

Checks that every component type and every structure field in the pinned
Discord components reference has a row in the document, then runs the marked
examples: the catalog excerpt against catalog_definition.json, each payload
against agent_to_renderer.json and its components against the catalog, the
composition rules, the action row slot rule and the File address rule.
The full catalog (the fourth argument) must meet the same catalog rules, list each
component once in anyComponent, require `component`, match the Components table, have
a property for every Represent field row, bind every input's `value` as a DataBinding,
and equal the excerpt's components and functions apart from `description` and `title`; the payload
examples run against it.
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
if len(sys.argv) != 5:
    sys.exit(__doc__.split('\n\n')[1])
a2ui, dapi, doc, catalog_path = sys.argv[1:5]
full = json.load(open(catalog_path))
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
            'invalid-parent': ('example', 'expect'), 'over-limit': ('example', 'expect'),
            'every-component': ('example', 'expect'), 'file-from-web': ('example', 'expect')}
markers = collections.Counter(re.findall(r'<!-- (example|expect): ([\w-]+)', text))
marker_problems = [f'{kind} {name}: {markers[(kind, name)]}' for name, kinds in REQUIRED.items()
                   for kind in kinds if markers[(kind, name)] != 1]
marker_problems += [f'{kind} {name}: not a known example' for kind, name in markers if name not in REQUIRED]
marker_problems += ['expect catalog: the catalog excerpt takes no expect marker'] if markers[('expect', 'catalog')] else []
print(f'marker_problems={marker_problems}')
ex = dict(re.findall(r'<!-- example: ([\w-]+) -->\n(?:<!--[^\n]*-->\n)*```json\n(.*?)\n```', text, re.S))
ex = {k: json.loads(v) for k, v in ex.items()}
J = f'{a2ui}/specification/v1_0/json'
# Python's `re` has no \p{XID_Start} and \p{XID_Continue}; word characters are the same for ASCII,
# which is all the examples use.
load = lambda n: json.loads(open(f'{J}/{n}').read().replace(r'[\\p{XID_Start}_]', r'[^\\W\\d]').replace(r'[\\p{XID_Continue}]', r'\\w'))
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

# The full catalog: the same catalog rules, plus what the scope document decides.
ferrs = sorted(Draft202012Validator(cdef, registry=reg).iter_errors(full), key=str)
fcomps = full.get('components', {})
fdisc = [k for k, v in fcomps.items() if v.get('properties', {}).get('component', {}).get('const') != k]
not_required = sorted(k for k, v in fcomps.items() if 'component' not in v.get('required', []))
refs = [d.get('$ref') for d in full.get('$defs', {}).get('anyComponent', {}).get('oneOf', [])]
any_component_ok = sorted(refs) == sorted(f'#/components/{n}' for n in fcomps) and len(refs) == len(set(refs))
table = {m[0]: ([x for x in re.findall(r'`(\w+)`', m[1])], [x for x in re.findall(r'`(\w+)`', m[2])])
         for m in re.findall(r'^\| `(\w+)` \| [^|]+\| [^|]+\| ([^|]+)\| ([^|]+)\|', text, re.M)}
table_components = set(table)
parent_mismatch = sorted(n for n, (ps, _) in table.items() if n in fcomps and fcomps[n].get('allowedParents') != ps)
child_mismatch = sorted(n for n, (_, cs) in table.items() if n in fcomps and fcomps[n].get('allowedChildren', []) != cs)
STRUCT = {'Action Row': [('ActionRow', None)], 'Button': [('Button', None)], 'String Select': [('StringSelect', None)],
          'Select Option': [('StringSelect', 'options')], 'Text Input': [('TextInput', None)],
          'User Select': [('UserSelect', None)], 'Role Select': [('RoleSelect', None)],
          'Mentionable Select': [('MentionableSelect', None)], 'Channel Select': [('ChannelSelect', None)],
          'Section': [('Section', None)], 'Text Display': [('TextDisplay', None)], 'Thumbnail': [('Thumbnail', None)],
          'Media Gallery': [('MediaGallery', None)], 'Media Gallery Item': [('MediaGallery', 'items')],
          'File': [('File', None)], 'Separator': [('Separator', None)], 'Container': [('Container', None)],
          'Label': [('Label', None)], 'File Upload': [('FileUpload', None)], 'Radio Group': [('RadioGroup', None)],
          'Radio Group Option': [('RadioGroup', 'options')], 'Checkbox Group': [('CheckboxGroup', None)],
          'Checkbox Group Option': [('CheckboxGroup', 'options')], 'Checkbox': [('Checkbox', None)],
          'Collapsible': [('Collapsible', None)], 'Collapsible Item': [('CollapsibleItem', None)],
          'Overflow Menu': [('OverflowMenu', None)], 'Overflow Menu Group': [('MenuActionItem', None)],
          'Menu Action Item': [('MenuActionItem', None)], 'Color Picker': [('ColorPicker', None)],
          'Unfurled Media Item': [('Thumbnail', None), ('MediaGallery', 'items'), ('File', None)]}
def item_properties(schema):
    for branch in [schema] + schema.get('oneOf', []):
        if branch.get('type') == 'array' and isinstance(branch.get('items'), dict):
            return branch['items'].get('properties', {})
    return {}
missing_props, unmapped = [], []
represent = [r for r in rows if r[1].strip() == 'Represent']
for r in represent:
    struct, field = r[0].strip().rsplit('.', 1)
    name = re.search(r'`(\w+)`', r[2])
    if struct not in STRUCT or not name:
        unmapped.append(r[0].strip()); continue
    for comp_name, container in STRUCT[struct]:
        props = fcomps.get(comp_name, {}).get('properties', {})
        if container:
            props = item_properties(props.get(container, {}))
        if name.group(1) not in props:
            missing_props.append(f'{r[0].strip()} -> {comp_name}{"." + container if container else ""}.{name.group(1)}')
inputs_section = text[text.index('## Input values and actions'):text.index('## Slot rules')]
inputs = [n for line in inputs_section.split('\n') if line.startswith('| `') for n in re.findall(r'`(\w+)`', line.split('|')[1])]
bad_value = sorted(n for n in inputs if fcomps.get(n, {}).get('properties', {}).get('value') is None
                   or fcomps[n]['properties']['value'].get('$ref') != 'common_types.json#/$defs/DataBinding'
                   or 'value' not in fcomps[n].get('required', []))
def strip(v):
    if isinstance(v, dict):
        return {k: strip(x) for k, x in v.items() if not (k in ('description', 'title') and isinstance(x, str))}
    if isinstance(v, list):
        return [strip(x) for x in v]
    return v
excerpt_drift = sorted(n for part in ('components', 'functions') for n, d in cat.get(part, {}).items() if strip(full.get(part, {}).get(n)) != d)
print(f'full catalog: components={len(fcomps)} schema_errors={len(ferrs)} id_matches={full.get("$id") == full.get("catalogId") == "urn:meolli:catalog:discord:v1"} '
      f'protocol={full.get("protocolVersion")} extra_root_keys={sorted(set(full) - allowed_root)} bad_discriminators={fdisc} '
      f'component_not_required={not_required} any_component_exact={any_component_ok}')
print(f'full catalog vs scope: table={len(table_components)} missing={sorted(table_components - set(fcomps))} unknown={sorted(set(fcomps) - table_components)} '
      f'parent_mismatch={parent_mismatch} child_mismatch={child_mismatch} represent={len(represent)} missing_properties={missing_props} '
      f'unmapped={unmapped} inputs={len(inputs)} bad_value={bad_value} excerpt_drift={excerpt_drift}')
for e in ferrs[:5]: print('  ', e.message[:160])
failed = failed or bool(ferrs or fdisc or not_required or not any_component_ok or table_components != set(fcomps)
                        or parent_mismatch or child_mismatch or missing_props or unmapped or bad_value or excerpt_drift
                        or full.get('$id') != full.get('catalogId') or full.get('protocolVersion') != '1.0'
                        or set(full) - allowed_root)
served = dict(full, **{'$id': base + 'catalog.json'})
reg = Registry().with_resources([(base + n, DRAFT202012.create_resource(d)) for n, d in
      [('common_types.json', ct), ('catalog_definition.json', cdef), ('agent_to_renderer.json', a2r), ('catalog.json', served)]])
cat = full
expect = {m[0]: (m[1], m[2] or None) for m in re.findall(r'<!-- expect: ([\w-]+) (\S+)(?: (\S+))? -->', text)}
for e in errs[:5]: print('  ', e.message[:160])
slot_ref = lambda s: s.get('$ref', '').split('#/$defs/')[-1] if s.get('$ref', '').startswith('common_types.json') else None
# The message schema leaves components to their catalog.
component_schema = {'allOf': [{'$ref': base + 'common_types.json#/$defs/ComponentCommon'},
                              {'$ref': base + 'catalog.json#/$defs/anyComponent'}], 'unevaluatedProperties': False}
def check(name):
    msg = ex[name]['createSurface']; comps = msg['components']
    serrs = [e for schema, instances in ((a2r, [ex[name]]), (component_schema, comps))
             for instance in instances for e in Draft202012Validator(schema, registry=reg).iter_errors(instance)]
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
    if not result:  # Discord check: the File address rule and the action row slot rule
        for i, c in enumerate(comps):
            if c['component'] == 'File' and not c['url'].startswith('meolli-file:'):
                result = result or ('VALIDATION_FAILED', f'/components/{i}/url')
    if not result:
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
