// What the exports up to 6.2.132 did, with their pdf-lib calls (vendor/pdf-lib), for old-new.py:
//   node pdflib-copy.mjs copy OUT FILE…     → OUT/<n>.old.pdf: the pages (at most 40, or PAGES) with the mark of examples/corpus.rs
//   node pdflib-copy.mjs rebuild OUT FILE…  → OUT/<n>.newold.pdf: the source rebuilt from the new engine's <n>.new.pdf
// One JSON line per file.
import { createRequire } from 'node:module';
import { existsSync, readFileSync, writeFileSync } from 'node:fs';
const { PDFDocument, PDFName } = createRequire(import.meta.url)('../../../vendor/pdf-lib/pdf-lib.min.js');
const [mode, dir, ...files] = process.argv.slice(2), ink = 'q /IHN6Ink Do Q', options = { ignoreEncryption: true, updateMetadata: false };
const write = console.log;
console.log = console.warn = () => {};
const save = out => out.save({ useObjectStreams: true, addDefaultPage: false });

async function copy(file) {
  const out = await PDFDocument.create(), src = await PDFDocument.load(readFileSync(file), options);
  const gs = { GSn: { Type: 'ExtGState', CA: 1, ca: 1, BM: 'Normal' } };
  const slots = Array.from({ length: Math.min(Number(process.env.PAGES) || 40, src.getPageCount()) }, (_, i) => i);
  for (const copied of await out.copyPages(src, slots)) {
    const page = out.addPage(copied), { width, height } = page.getSize(), box = page.getMediaBox(), node = page.node;
    const form = out.context.flateStream('/GSn gs 1 0 0 rg 0 0 3 3 re f', {
      Type: 'XObject', Subtype: 'Form', BBox: [0, 0, 100, 100], Matrix: [width / 100, 0, 0, height / 100, box.x, box.y], Resources: { ExtGState: gs, XObject: {} }
    });
    node.normalize();
    node.setXObject(PDFName.of('IHN6Ink'), out.context.register(form));
    node.wrapContentStreams(out.context.register(out.context.stream('q')), out.context.register(out.context.stream('Q')));
    node.addContentStream(out.context.register(out.context.stream(ink)));
  }
  return [out, slots.length];
}
async function rebuild(file) {
  const exported = await PDFDocument.load(readFileSync(file), options), out = await PDFDocument.create();
  for (const copied of await out.copyPages(exported, exported.getPageIndices())) {
    const node = out.addPage(copied).node;
    node.normalize();
    const contents = node.Contents(), last = contents?.size?.() ? out.context.lookup(contents.get(contents.size() - 1)) : null;
    const raw = last?.getContents?.() || last?.contents;
    if (raw && new TextDecoder().decode(raw).trim() === ink) contents.remove(contents.size() - 1);
    node.Resources()?.lookup(PDFName.of('XObject'))?.delete?.(PDFName.of('IHN6Ink'));
  }
  return [out, exported.getPageCount()];
}

for (const [n, file] of files.entries()) {
  const started = performance.now(), input = mode === 'copy' ? file : `${dir}/${n}.new.pdf`;
  if (!existsSync(input)) continue;
  try {
    const [out, pages] = await (mode === 'copy' ? copy : rebuild)(input);
    writeFileSync(`${dir}/${n}.${mode === 'copy' ? 'old' : 'newold'}.pdf`, await save(out));
    write(JSON.stringify({ file, n, pages, ms: Math.round(performance.now() - started) }));
  } catch (error) {
    write(JSON.stringify({ file, n, error: String(error?.message || error).slice(0, 160) }));
  }
}
