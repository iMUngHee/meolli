"""Preview synthetic Discord messages locally. This is a layout aid, not a Discord client.

    cargo run -q -p meolli --example compose_interactions -- body.txt > /tmp/steps.json
    python3 scripts/preview-discord.py /tmp/steps.json > /tmp/preview.html
    /path/to/impeccable/scripts/impeccable shot /tmp/preview.html --viewport 390x844,1000x900 --out /tmp/shots

Also accepts a Discord body, a component array or a list of bodies in each JSON
file. Use fixtures only. Unsupported components are named. Links are inert and
no scripts or external assets are loaded.
"""
import argparse
import html
import json
from pathlib import Path
import re

STYLE = """<!doctype html><meta charset="utf-8"><meta name="viewport" content="width=device-width">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'">
<title>Discord layout preview</title>
<style>
*{box-sizing:border-box}
body{margin:0 auto;padding:18px;max-width:740px;background:#1d1e22;color:#ededef;
font:16px/1.45 system-ui,sans-serif;overflow-wrap:anywhere}
article+article{border-top:1px solid #46474d;padding-top:16px;margin-top:16px}
section{padding:12px;background:#28292e;border:1px solid #494a51;border-radius:10px}
p,pre,h2,h3{margin:0}
p,code,pre{white-space:pre-wrap}
code,pre{background:#16171b;border-radius:4px;padding:2px 4px;font:14px/1.5 monospace}
pre{padding:10px}
small{color:#bec0cb}
hr{width:100%;margin:4px 0;border:0;border-top:1px solid #494a51}
u{color:#8ea1ff;text-decoration:none}
.row{padding-left:1.1em;text-indent:-.75em}
article,section,label{display:grid;gap:9px;grid-template-columns:minmax(0,1fr)}
nav,aside{display:flex;gap:8px;align-items:center}
nav{flex-wrap:wrap}aside{justify-content:space-between}
button,input{color:inherit;border-radius:7px;border:0;font:500 14px/1.4 system-ui;
padding:8px 13px;min-height:36px;background:#42434a;max-width:100%}
button{flex:none}button:disabled{opacity:.55}
.s1{background:#505bc8}.s3{background:#206c45}.s4{background:#af2b33}
input{background:#151619;border:1px solid #62636a;width:100%}
</style>"""


INLINE = re.compile(r'`(?P<code>[^`]+)`|\\(?P<literal>[!-/:-@\[-`{-~])|\*\*(?P<bold>.+?)\*\*'
                    r'|\[(?P<link>[^\]]+)\]\(https?://[^)\s]+\)|<t:(?P<time>\d+)(?::\w)?>')


def inline(text):
    result, end = [], 0
    for found in INLINE.finditer(text):
        result.append(html.escape(text[end:found.start()]))
        end = found.end()
        value = found[found.lastgroup]
        if found.lastgroup == 'time':
            # Discord writes it for the reader's clock. The width is what matters here.
            result.append('5분 전')
        elif found.lastgroup == 'literal':
            result.append(html.escape(value))
        elif found.lastgroup == 'code':
            # An inline literal stays as it is even when it contains Markdown.
            result.append(f'<code>{html.escape(value)}</code>')
        else:
            tag = {'bold': 'b', 'link': 'u'}[found.lastgroup]
            result.append(f'<{tag}>{inline(value)}</{tag}>')
    return ''.join(result) + html.escape(text[end:])


def prose(content):
    if content.startswith('```') and content.endswith('```'):
        return '<pre>' + html.escape(content.partition('\n')[2].removesuffix('\n```')) + '</pre>'
    result = []
    for line in content.splitlines():
        tag = 'p'
        for prefix, kind in [('## ', 'h2'), ('-# ', 'small')]:
            if line.startswith(prefix):
                line, tag = line[len(prefix):], kind
                break
        if line.startswith('- '):
            result.append(f'<p class="row">• {inline(line[2:])}</p>')
            continue
        result.append(f'<{tag}>{inline(line)}</{tag}>')
    return ''.join(result)


def component(node):
    kind = node['type']
    label = html.escape(node.get('label', ''))
    if kind == 10:
        return prose(node['content'])
    if kind == 2:
        style = int(node.get('style', 2))
        disabled = ' disabled' if node.get('disabled') else ''
        return f'<button class="s{style}"{disabled}>{label}</button>'
    if kind in (1, 9, 17):
        tag = {1: 'nav', 9: 'aside', 17: 'section'}[kind]
        inner = ''.join(map(component, node['components']))
        if kind == 9:
            inner = f'<div>{inner}</div>' + component(node['accessory'])
        colour = node.get('accent_color')
        side = '' if colour is None else f' style="border-left:4px solid #{int(colour):06x}"'
        return f'<{tag}{side}>{inner}</{tag}>'
    if kind == 18:
        return f'<label>{label}{component(node["component"])}</label>'
    if kind == 4:
        value = html.escape(node.get('value', ''))
        return f'<input readonly value="{value}">'
    if kind == 14:
        return '<hr>'
    return f'<small>[Component {int(kind)}]</small>'


def message(body):
    if isinstance(body, list):
        body = {'components': body}
    title = f'<h3>{html.escape(body["title"])}</h3>' if 'title' in body else ''
    text = prose(body.get('content', ''))
    items = ''.join(map(component, body.get('components', [])))
    return f'<article>{title}{text}{items}</article>'


def bodies(data):
    if isinstance(data, dict) and 'steps' in data:
        for step in data['steps']:
            if step.get('body'):
                yield step['body']
            for event in step.get('interactions', []):
                if event.get('callback_type') in (4, 7, 9) and event.get('callback'):
                    yield event['callback']['data']
    elif isinstance(data, list) and data and 'type' not in data[0]:
        yield from data
    else:
        yield data


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('files', nargs='+', type=Path)
    files = parser.parse_args().files
    print(STYLE)
    for path in files:
        for body in bodies(json.loads(path.read_text(encoding='utf-8'))):
            print(message(body))
