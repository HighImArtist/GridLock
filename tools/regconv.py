#!/usr/bin/env python3
"""Extract the legacy RegTweak tables from the React panels into Rust data.
Usage: regconv.py <src dir> <out.rs>"""
import re, sys, json

src, out = sys.argv[1], sys.argv[2]

def tokenize(s):
    i, toks = 0, []
    while i < len(s):
        c = s[i]
        if c.isspace():
            i += 1
        elif s.startswith('//', i):
            i = s.index('\n', i)
        elif c in '{}[]:,()':
            toks.append(c); i += 1
        elif s.startswith('...', i):
            toks.append('...'); i += 3
        elif c in "'\"`":
            q = c; i += 1; buf = ''
            while s[i] != q:
                if s[i] == '\\':
                    n = s[i + 1]
                    buf += {'n': '\n', 't': '\t'}.get(n, n); i += 2
                else:
                    buf += s[i]; i += 1
            i += 1
            toks.append(('str', buf))
        else:
            m = re.match(r'[A-Za-z_0-9.$-]+', s[i:])
            if not m:
                raise SystemExit(f'bad char {c!r} at {s[i:i+40]!r}')
            toks.append(('id', m.group(0))); i += len(m.group(0))
    return toks

def parse(toks, pos, consts):
    t = toks[pos]
    if t == '{':
        obj, pos = {}, pos + 1
        while toks[pos] != '}':
            k = toks[pos][1]; assert toks[pos + 1] == ':', toks[pos:pos+3]
            v, pos = parse(toks, pos + 2, consts)
            obj[k] = v
            if toks[pos] == ',': pos += 1
        return obj, pos + 1
    if t == '[':
        arr, pos = [], pos + 1
        while toks[pos] != ']':
            v, pos = parse(toks, pos, consts)
            arr.append(v)
            if toks[pos] == ',': pos += 1
        return arr, pos + 1
    if t[0] == 'str':
        return t[1], pos + 1
    if t == ('id', 'policyTweak') and toks[pos + 1] == '(':
        meta, pos = parse(toks, pos + 2, consts)
        assert toks[pos] == ','
        writes, pos = parse(toks, pos + 1, consts)
        assert toks[pos] == ')'
        w = [(x + ['dword'])[:4] for x in writes]
        meta['key'], meta['value_name'] = w[0][0], w[0][1]
        meta['on'] = {'value': w[0][2], 'kind': w[0][3]}
        meta['also_on'] = [{'key': k, 'value_name': n, 'value': v, 'kind': kd} for k, n, v, kd in w[1:]]
        return meta, pos + 1
    if t[0] == 'id':
        w = t[1]
        if w in ('true', 'false'): return w == 'true', pos + 1
        if w in consts: return consts[w], pos + 1
        try: return int(w), pos + 1
        except ValueError: raise SystemExit(f'unknown identifier {w}')
    raise SystemExit(f'unexpected {t}')

def tables(path, names):
    s = open(path).read()
    consts = {m.group(1): m.group(2).replace('\\\\', '\\') for m in re.finditer(r"const ([A-Z_]+) = '([^']*)';", s)}
    for m in re.finditer(r"const ([A-Z_]+) = `\$\{([A-Z_]+)\}([^`]*)`;", s):
        consts[m.group(1)] = consts[m.group(2)] + m.group(3).replace('\\\\', '\\')
    res = {}
    for n in names:
        m = re.search(r'const ' + n + r': RegTweak\[\] = (\[)', s)
        start = m.start(1)
        # find the matching bracket by tokenizing from start
        depth, i = 0, start
        while True:
            if s[i] == '[': depth += 1
            elif s[i] == ']':
                depth -= 1
                if depth == 0: break
            elif s[i] in "'\"":
                q = s[i]; i += 1
                while s[i] != q:
                    i += 2 if s[i] == '\\' else 1
            i += 1
        toks = tokenize(s[start:i + 1])
        v, _ = parse(toks, 0, consts)
        res[n] = v
    return res

SOURCES = [
    ('SystemTweaks.tsx', 'tweaks', [('SAFE', 'safe'), ('ADVANCED', 'advanced'), ('CAUTION', 'caution')]),
    ('RegistryEditor.tsx', 'registry', [('SAFE', 'safe'), ('ADVANCED', 'advanced'), ('CAUTION', 'caution')]),
    ('FpsBoost.tsx', 'fps', [('PIPELINE', 'pipeline'), ('SCHEDULER', 'scheduler'), ('INPUT', 'input')]),
    ('NvidiaOptimizer.tsx', 'nvidia', [('PERF_GPU', 'perf_gpu'), ('PERF_WIN', 'perf_win'), ('QUALITY', 'quality')]),
]

entries = {}  # id -> dict
order = []
for fname, panel, groups in SOURCES:
    t = tables(f'{src}/panels/{fname}', [g for g, _ in groups])
    for g, label in groups:
        for tw in t[g]:
            pid = tw['id']
            if pid not in entries:
                writes = [(tw['key'], tw['value_name'], tw['on']['kind'], tw['on']['value'])]
                for w in tw.get('also_on', []):
                    writes.append((w['key'], w['value_name'], w['kind'], w['value']))
                entries[pid] = dict(id=pid, name=tw['name'], desc=tw['desc'], places=[], writes=writes,
                                    reboot=bool(tw.get('reboot')), relog=bool(tw.get('relog')))
                order.append(pid)
            entries[pid]['places'].append((panel, label))

def rs(s):
    return json.dumps(s, ensure_ascii=False)

def key(k):
    assert k.startswith('HKCU:\\') or k.startswith('HKLM:\\'), k
    return k[:4] + k[5:]

lines = ['//! GENERATED from the legacy React panels (SystemTweaks, RegistryEditor,',
         '//! FpsBoost, NvidiaOptimizer) by tools/regconv.py — the original ids, names,',
         '//! descriptions and "on" values, verbatim. Do not edit by hand.',
         '',
         'use super::{RegSpec, RegW};',
         '',
         'pub const REG_TWEAKS: &[RegSpec] = &[']
for pid in order:
    e = entries[pid]
    ws = ', '.join(f'RegW {{ key: {rs(key(k))}, name: {rs(n)}, dword: {str(kind == "dword").lower()}, value: {rs(str(v))} }}'
                   for k, n, kind, v in e['writes'])
    places = ', '.join(f'({rs(p)}, {rs(g)})' for p, g in e['places'])
    lines.append(f'    RegSpec {{ id: {rs(pid)}, name: {rs(e["name"])}, desc: {rs(e["desc"])}, places: &[{places}], writes: &[{ws}], reboot: {str(e["reboot"]).lower()}, relog: {str(e["relog"]).lower()} }},')
lines.append('];')
open(out, 'w').write('\n'.join(lines) + '\n')
print(len(order), 'tweaks;', sum(len(entries[p]['places']) for p in order), 'placements')
