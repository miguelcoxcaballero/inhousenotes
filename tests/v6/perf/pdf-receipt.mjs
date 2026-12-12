// IHN_PDF_RECEIPT=1 npm run test:e2e -- 08-save-reopen -g "immutable Blob" --repeat-each=3 --workers=1
// A synthetic attachment makes the transfer cost visible without a large binary fixture.
// Measure only the editor's message handler, excluding serialization in the worker and network time.
export async function profilePdfReceipt(page) {
  await page.context().route('**/host/export-worker.js*', async route => {
    const response = await route.fetch();
    const code = await response.text();
    const save = 'const pdf = await out.save({';
    if (!code.includes(save)) throw Error('Cannot locate PDF serialization');
    const body = code.replace(save, `
      const attachment = new Uint8Array(12 * 1024 * 1024);
      for (let n = 0; n < attachment.length; n += 65536) {
        crypto.getRandomValues(attachment.subarray(n, n + 65536));
      }
      await out.attach(attachment, 'test.bin');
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
