// What the app's pdf.js says about files (host/pdf.js `open` + `pages`), one JSON line per file, for corpus.py:
//   node tests/v6/pdf/pdfjs-read.mjs FILE…
import { createRequire } from 'node:module';
import { readFileSync } from 'node:fs';
const require = createRequire(import.meta.url);
const pdfjs = require('../../../vendor/pdfjs/pdf.min.js');
pdfjs.GlobalWorkerOptions.workerSrc = new URL('../../../vendor/pdfjs/pdf.worker.min.js', import.meta.url).pathname;
process.on('unhandledRejection', () => {});
const write = console.log;
console.log = console.warn = () => {};
const late = (promise, ms) => Promise.race([promise, new Promise((_, no) => setTimeout(() => no(new Error('timeout')), ms))]);
const adler = d => { let a = 1, b = 0; for (const v of d) { a = (a + v) % 65521; b = (b + a) % 65521; } return (b * 65536 + a); };

for (const file of process.argv.slice(2)) {
  let task;
  try {
    const started = performance.now();
    task = pdfjs.getDocument({ data: new Uint8Array(readFileSync(file)), isEvalSupported: false, maxImageSize: 40e6 });
    const doc = await late(task.promise, 20000);
    const [meta, files] = await late(Promise.all([doc.getMetadata().catch(() => null), doc.getAttachments().catch(() => null)]), 20000);
    const sizes = [];
    for (let i = 1; i <= Math.min(40, doc.numPages); i++) {
      const v = await late(doc.getPage(i).then(p => p.getViewport({ scale: 1 }), () => null), 20000);
      sizes.push(v && [v.width, v.height]);
    }
    const out = { file, pages: doc.numPages, sizes, keywords: typeof meta?.info?.Keywords === 'string' ? meta.info.Keywords : '', title: String(meta?.info?.Title || ''), files: [], openMs: performance.now() - started };
    for (const [key, value] of Object.entries(files || {})) out.files.push([value?.filename || key, value?.content?.length || 0, adler(value?.content || [])]);
    write(JSON.stringify(out));
  } catch (error) {
    write(JSON.stringify({ file, error: String(error?.name || error) }));
  }
  await task?.destroy?.().catch(() => {});
}
process.exit(0);
