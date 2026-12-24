#!/usr/bin/env python3
"""The Rust engine against pdf-lib as sources of an export, over any set of files. After corpus.py's steps:

    node tests/v6/pdf/pdflib-copy.mjs copy OUT FILES… > old.jsonl     (before running the corpus example)
    node tests/v6/pdf/pdflib-copy.mjs rebuild OUT FILES… > newold.jsonl     (after it)
    python3 -I tests/v6/pdf/old-new.py ours.jsonl pdfjs.jsonl old.jsonl newold.jsonl OUT

1. Every file that pdf.js opens (so that the app can have it as a source) and pdf-lib could export is exported now.
2. Both copies look the same (pdfium), the ink included.
3. The source is the same rebuilt from pdf-lib's export by the new engine, and from the new export by pdf-lib.
4. qpdf finds nothing in the new export that it does not find in the source.
"""
import collections, json, os, pickle, signal, sys
import numpy as np
import pikepdf, pypdfium2

ours, theirs, old, newold = ({r['file']: r for r in map(json.loads, open(p, encoding='utf-8', errors='surrogatepass'))} for p in sys.argv[1:5])
out, tally = sys.argv[5], collections.Counter()


def note(kind, name, *detail):
    tally[kind] += 1
    print(kind, name, *detail, flush=True)


def apart(work, *args, seconds=20):
    """`work` in a process of its own: some of these files crash pdfium or keep it busy for minutes."""
    r, w = os.pipe()
    pid = os.fork()
    if not pid:
        signal.alarm(seconds)
        os.dup2(os.open(os.devnull, os.O_WRONLY), 2)
        try:
            with os.fdopen(w, 'wb') as f:
                pickle.dump(work(*args), f)
        finally:
            os._exit(0)
    os.close(w)
    with os.fdopen(r, 'rb') as f:
        data = f.read()
    os.waitpid(pid, 0)
    return pickle.loads(data) if data else None


def draw(path):
    doc, pages = pypdfium2.PdfDocument(path), []
    for i in range(min(len(doc), 3)):
        scale = min(1, 500 / max(doc[i].get_size()))
        pages.append(np.asarray(doc[i].render(scale=scale, may_draw_forms=False).to_pil().convert('RGB')).astype(int))
    return pages


def check(path):
    with pikepdf.open(path) as pdf:
        return pdf.check_pdf_syntax()


def far(p, q):
    """Pixels that differ outside the corner of the mark."""
    if p.shape != q.shape:
        return p.shape[0] * p.shape[1]
    h, w = p.shape[:2]
    d = (p != q).any(axis=2)
    d[h - int(h * .03) - 2:, :int(w * .03) + 2] = False
    return int(d.sum())


def same(kind, name, a, b, file, new_is):
    """`new_is`: which of the two is the new engine's work. Where they differ, the source says which one is right."""
    if a is None:
        tally[kind + '-pdfium-refuses-old'] += 1
    elif b is None or len(a) != len(b):
        note(kind, name, 'unreadable' if b is None else 'pages')
    else:
        for i, (p, q) in enumerate(zip(a, b)):
            tally[kind + '-drawn'] += 1
            if p.shape != q.shape or (p != q).any():
                source = apart(draw, file)
                off = [far(source[i], x) for x in (p, q)] if source and i < len(source) else None
                good = off and off[new_is] == 0 < off[1 - new_is]
                note(kind + ('-now-right' if good else '-DIFFERS'), name, i, p.shape, q.shape, int((p != q).any(axis=2).sum()) if p.shape == q.shape else '', 'pixels off the source, old and new:', off)


for file, a in ours.items():
    name, app, lib = file.rsplit('/', 1)[-1], theirs.get(file, {}), old.get(file, {'error': 'missing'})
    kind = ('opens' if 'error' not in app else 'refused') + (' ' if 'error' in a else ' new') + ('' if 'error' in lib else ' old')
    tally[kind] += 1
    if 'error' in a:
        if 'error' not in lib:
            note('ONLY-OLD', name, a['error'], 'pdf.js opens it' if 'error' not in app else 'pdf.js: ' + app['error'])
        continue
    if 'error' in lib:
        print('only-new', name, lib['error'][:80])
        continue
    if a['encrypted']:
        # pdf-lib copied the encrypted bytes as they were: nothing to compare with.
        tally['encrypted'] += 1
        continue
    at = f"{out}/{a['n']}"
    same('export', name, apart(draw, at + '.old.pdf'), apart(draw, at + '.new.pdf'), file, 1)
    same('source-of-old', name, apart(draw, at + '.src.pdf'), apart(draw, at + '.oldnew.pdf'), file, 0)
    if 'error' in newold.get(file, {'error': 'missing'}):
        note('rebuild-by-old', name, newold.get(file))
    else:
        same('source-by-old', name, apart(draw, at + '.src.pdf'), apart(draw, at + '.newold.pdf'), file, 0)
    problems = apart(check, at + '.new.pdf')
    if problems is None or problems:
        note('qpdf', name, problems and problems[0], '| source:', (apart(check, file) or ['unreadable or clean'])[0])
    else:
        tally['qpdf-clean'] += 1
print(json.dumps(tally))
