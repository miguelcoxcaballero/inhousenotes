// IHN_PDF_RECEIPT=1 npm run test:e2e -- 08-save-reopen -g "immutable Blob" --repeat-each=3 --workers=1
// A synthetic attachment makes the transfer cost visible without a large binary fixture.
// Measure only the editor's message handler, excluding serialization in the worker and network time.
export async function profilePdfReceipt(page) {
  await page.context().route('**/host/export-worker.js*', async route => {
    const response = await route.fetch();
    const code = await response.text();
    // The file ends with its `startxref`, repeated after 12 MB of padding.
    const save = 'const type = r.str(), obj = new Blob(';
    if (!code.includes(save)) throw Error('Cannot locate PDF serialization');
    const body = code.replace(save, `
      if (pending.length) {
        const padding = new Uint8Array(12 * 1024 * 1024);
        for (let n = 0; n < padding.length; n += 65536) {
          crypto.getRandomValues(padding.subarray(n, n + 65536));
        }
        pending.push(padding, pending.at(-1).slice(-40));
      }
      ${save}`);
    await route.fulfill({ response, body });
  });
  await page.addInitScript(() => {
    window.Worker = class extends Worker {
      set onmessage(handler) {
        super.onmessage = function(event) {
          const { bytes, obj } = event.data;
          if (bytes?.[0] !== 1 || bytes[1] !== 4 || bytes[6] !== 1) return handler.call(this, event);
          const start = performance.now();
          const result = handler.call(this, event);
          window.pdfReceipt = { ms: performance.now() - start, message: bytes.length, blob: obj?.size };
          return result;
        };
      }
    };
  });
  const session = await page.context().newCDPSession(page);
  await session.send('Emulation.setCPUThrottlingRate', { rate: 4 });
}

// IHN_REVISION_RECEIPT=1 npm run test:e2e -- 08-save-reopen -g 'waits for lift .PDF' --repeat-each=3 --workers=1
// Keep the cost of the network and PDF.js out of the editor's synchronous IO measurement.
export async function profileRevisionReceipt(page, pdf) {
  const size = 12 * 1024 * 1024;
  const offset = pdf.indexOf('xref\n');
  if (offset < 0) throw Error('Missing fixture xref');
  const trailer = pdf.subarray(offset).toString('latin1').replace('startxref\n' + offset, 'startxref\n' + (offset + size));
  await page.route('**/host/main.js*', async route => {
    const response = await route.fetch();
    const code = await response.text();
    const method = /\bio\(([^)]*)\)\{this\.enter\(/;
    if (!method.test(code)) throw Error('Cannot locate host.io');
    const body = code.replace(method, `io(...args) {
      const file = this.obj(args[2]), length = args[3]?.length || 0;
      if (args[1] !== 200 || Math.max(length, file?.size || 0) < ${size}) return this.measuredIo(...args);
      const start = performance.now();
      this.measuredIo(...args);
      window.revisionReleased = () => this.obj(args[2]) == null;
      window.revisionReceipt = { ms: performance.now() - start, message: length, blob: file?.size || 0 };
    },measuredIo($1){this.enter(`);
    await route.fulfill({ response, body });
  });
  const session = await page.context().newCDPSession(page);
  await session.send('Emulation.setCPUThrottlingRate', { rate: 4 });
  return Buffer.concat([pdf.subarray(0, offset), Buffer.alloc(size, 32), Buffer.from(trailer, 'latin1')]);
}
