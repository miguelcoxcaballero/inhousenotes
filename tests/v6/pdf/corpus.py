#!/usr/bin/env python3
"""The engine against pdf.js and pdfium over any set of PDF files.

    cargo build --release --manifest-path rust/Cargo.toml -p ihn-pdf --example corpus
    …/release/examples/corpus OUT FILES… > ours.jsonl
    node tests/v6/pdf/pdfjs-read.mjs FILES… > pdfjs.jsonl
    python3 -I tests/v6/pdf/corpus.py ours.jsonl pdfjs.jsonl OUT [pages drawn per file]

Compares what opening a file needs (pages, sizes, Title, Keywords, embedded files) with pdf.js, then draws source, copy
and rebuilt source with pdfium: the rebuilt one must be identical, the copy may only differ in the mark's corner.
"""
import collections, json, os, pickle, signal, sys
import numpy as np
import pypdfium2

ours, theirs = ({r['file']: r for r in map(json.loads, open(p, encoding='utf-8', errors='surrogatepass'))} for p in sys.argv[1:3])
out, limit = sys.argv[3], int(sys.argv[4]) if len(sys.argv) > 4 else 3
tally = collections.Counter()


def note(kind, name, *detail):
    tally[kind] += 1
    print(kind, name, *detail, flush=True)


def draw(path):
    """In a process of its own: some of these files crash pdfium or keep it busy for minutes."""
    r, w = os.pipe()
    pid = os.fork()
    if not pid:
        signal.alarm(8)
        os.dup2(os.open(os.devnull, os.O_WRONLY), 2)
        try:
            with os.fdopen(w, 'wb') as f:
                pickle.dump(pages_of(path), f)
        finally:
            os._exit(0)
    os.close(w)
    with os.fdopen(r, 'rb') as f:
        data = f.read()
    os.waitpid(pid, 0)
    return pickle.loads(data)


def pages_of(path):
    doc = pypdfium2.PdfDocument(path)
    pages = []
    for i in range(min(len(doc), limit)):
        w, h = doc[i].get_size()
        scale = min(1, 500 / max(w, h))
        pages.append(np.asarray(doc[i].render(scale=scale, may_draw_forms=False).to_pil().convert('RGB')).astype(int))
    return pages


for file, a in ours.items():
    b, name = theirs.get(file, {'error': 'missing'}), file.rsplit('/', 1)[-1]
    if 'error' in a or 'error' in b:
        if ('error' in a) != ('error' in b):
            note('only-ours-fails' if 'error' in a else 'only-pdfjs-fails', name, a.get('error'), b.get('error'))
        tally['refused'] += 1
        if 'error' in a:
            continue
    else:
        tally['read'] += 1
        if a['pages'] != b['pages']:
            note('pages', name, a['pages'], b['pages'])
        for i, (x, y) in enumerate(zip(a['sizes'], b['sizes'])):
            if y and max(abs(x[0] - y[0]), abs(x[1] - y[1])) > 1e-6:
                note('size', name, i, x, y)
                break
        for k in ('title', 'keywords'):
            if a[k] != b[k]:
                note(k, name, repr(a[k][:60]), repr(b[k][:60]))
        x, y = sorted([f[0], f[2], f[3]] for f in a['files']), sorted(b['files'])
        if x != y or any(f[1] != f[2] for f in a['files']):
            note('files', name, a['files'][:3], b['files'][:3])
    try:
        before = draw(file)
    except Exception:
        tally['pdfium-refuses'] += 1
        continue
    try:
        copy, source = draw(f"{out}/{a['n']}.pdf"), draw(f"{out}/{a['n']}.src.pdf")
    except Exception as e:
        note('unreadable-output', name, e)
        continue
    if len(copy) != len(before):
        note('pages-pdfium', name, len(before), len(copy))
        continue
    for i, (p, q, r) in enumerate(zip(before, copy, source)):
        tally['drawn'] += 1
        if p.shape != r.shape or np.abs(p - r).max(initial=0) > 0:
            note('source-differs', name, i, p.shape, r.shape, int((np.abs(p - r).max(axis=2) > 0).sum()) if p.shape == r.shape else '')
        if p.shape != q.shape:
            note('copy-differs', name, i, p.shape, q.shape)
            continue
        h, w = p.shape[:2]
        d = np.abs(p - q).max(axis=2)
        d[h - int(h * .03) - 2:, :int(w * .03) + 2] = 0
        if d.max(initial=0) > 0:
            note('copy-differs', name, i, int((d > 0).sum()))
print(dict(tally))
