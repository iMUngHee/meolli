"""Check relative Markdown links and their anchors under a directory.

Usage: python3 docs/checks/links.py docs

Anchors follow GitHub's heading slugs. Links inside fenced code blocks and
absolute http(s) links are not checked.
"""
import os, re, sys, collections
root = sys.argv[1]
def slug(h):
    h = re.sub(r'`', '', h.strip().lower())
    h = re.sub(r'[^\w\- ]', '', h, flags=re.U)
    return h.replace(' ', '-')
anchors = {}
for dp, _, fs in os.walk(root):
    for f in fs:
        if f.endswith('.md'):
            p = os.path.join(dp, f); seen = collections.Counter(); a = set()
            in_code = False
            for l in open(p):
                if l.startswith('```'): in_code = not in_code
                m = None if in_code else re.match(r'^#{1,6} (.+)$', l)
                if m:
                    s = slug(m.group(1)); a.add(s if not seen[s] else f'{s}-{seen[s]}'); seen[s] += 1
            anchors[os.path.normpath(p)] = a
bad = []; n = 0
for p in anchors:
    in_code = False
    for i, l in enumerate(open(p), 1):
        if l.startswith('```'): in_code = not in_code
        if in_code: continue
        for t, href in re.findall(r'\[([^\]]+)\]\(([^)\s]+)\)', l):
            if href.startswith(('http://', 'https://')): continue
            n += 1
            path, _, frag = href.partition('#')
            tgt = os.path.normpath(os.path.join(os.path.dirname(p), path)) if path else p
            if tgt not in anchors:
                if not tgt.endswith('.md') and os.path.exists(tgt) and not frag: continue
                bad.append(f'{p}:{i} missing file {href}'); continue
            if frag and frag not in anchors[tgt]: bad.append(f'{p}:{i} missing anchor {href}')
print(f'links={n} broken={len(bad)}'); [print('  ', b) for b in bad]
