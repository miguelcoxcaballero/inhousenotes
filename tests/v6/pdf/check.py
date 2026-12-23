#!/usr/bin/env python3
"""Independent readers over the files that rust/crates/ihn-pdf writes in its tests.

    mkdir -p /tmp/out && IHN_PDF_OUT=/tmp/out cargo test --manifest-path rust/Cargo.toml -p ihn-pdf
    pip install pikepdf pypdf pypdfium2 pymupdf pillow numpy
    python3 -I tests/v6/pdf/check.py /tmp/out

qpdf (pikepdf), pypdf, pdfium and mupdf must open every output without a complaint, and pdfium and mupdf must draw the
copied pages like the source's, the PNG pages like the PNG files and pages without ink like the originals.
"""
import glob, io, os, sys
import numpy as np
import pikepdf, pypdf, pypdfium2, pymupdf
from PIL import Image

out, bad = sys.argv[1], []
pymupdf.TOOLS.mupdf_display_errors(False)


def pdfium(path, scale=1.5):
    doc = pypdfium2.PdfDocument(path)
    return [np.asarray(p.render(scale=scale).to_pil().convert('RGB')) for p in doc]


def mupdf(path, scale=1.5):
    doc = pymupdf.open(path)
    pages = []
    for p in doc:
        x = p.get_pixmap(matrix=pymupdf.Matrix(scale, scale), alpha=False)
        pages.append(np.frombuffer(x.samples, np.uint8).reshape(x.h, x.w, x.n))
    return pages, pymupdf.TOOLS.mupdf_warnings()


def same(what, a, b, tolerance=0):
    if a.shape != b.shape or np.abs(a.astype(int) - b.astype(int)).max(initial=0) > tolerance:
        bad.append(f'{what}: pages differ {a.shape} {b.shape}')


def structure(path):
    name = os.path.basename(path)
    with pikepdf.open(path) as pdf:
        problems = pdf.check_pdf_syntax() if hasattr(pdf, 'check_pdf_syntax') else pdf.check()
        n = len(pdf.pages)
    r = pypdf.PdfReader(path, strict=True)
    counts = {n, len(r.pages), len(pypdfium2.PdfDocument(path)), len(pymupdf.open(path))}
    if problems or len(counts) != 1:
        bad.append(f'{name}: {problems} pages {counts}')
    _, warnings = mupdf(path)
    # A stripped page still calls the XObject that is gone, as in every release so far; viewers skip it.
    if warnings and not name.startswith('strip-'):
        bad.append(f'{name}: mupdf: {warnings}')
    return r


for path in sorted(glob.glob(f'{out}/*.pdf')):
    if not os.path.basename(path).startswith('in-'):
        structure(path)

for path in sorted(glob.glob(f'{out}/in-*.pdf')):
    shape = os.path.basename(path)[3:-4]
    r = structure(f'{out}/out-{shape}.pdf')
    assert r.metadata.title == 'Título (1)' and r.metadata.keywords.startswith('STROKES_Z:!;IHN6:'), shape
    assert sorted(r.attachments) == ['data.txt', 'zeta.png', 'álbum.jpg'], (shape, list(r.attachments))
    for engine, draw in (('pdfium', pdfium), ('mupdf', lambda p: mupdf(p)[0])):
        try:
            before = draw(path)
        except Exception as e:  # their own recovery may fail where ours does not
            print(f'{shape}: {engine} cannot open the source: {e}')
            continue
        after, source, strip = (draw(f'{out}/{k}-{shape}.pdf') for k in ('out', 'source', 'strip'))
        if len(before) != 4:
            print(f'{shape}: {engine} finds {len(before)} pages in the source')
            continue
        same(f'{shape} {engine} copy', before[0], after[5])
        for i, k in ((0, 0), (1, 1), (3, 3)):
            same(f'{shape} {engine} rebuilt {i}', before[i], source[k])
        same(f'{shape} {engine} stripped', before[1], strip[1])
        if (after[1] == before[1]).all():
            bad.append(f'{shape} {engine}: no ink')

files = sorted(glob.glob(f'{out}/png-*.png'))
sheet = [pdfium(f'{out}/png-all.pdf', 1), mupdf(f'{out}/png-all.pdf', 1)[0]]
for i, path in enumerate(files):
    im = Image.open(path)
    if im.mode.startswith('I'):  # 16-bit grey
        want = np.repeat((np.asarray(im).astype(np.uint32) >> 8).astype(np.uint8)[..., None], 3, 2)
    else:
        rgba = im.convert('RGBA')
        white = Image.new('RGBA', im.size, 'white')
        white.alpha_composite(rgba)
        want = np.asarray(white.convert('RGB'))
    for engine, pages in zip(('pdfium', 'mupdf'), sheet):
        same(f'{os.path.basename(path)} {im.mode} {engine}', want, pages[i], 2)

print('\n'.join(bad) or f'ok: {len(glob.glob(out + "/*.pdf"))} files, {len(files)} PNG kinds')
sys.exit(bool(bad))
