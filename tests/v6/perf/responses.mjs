// IHN_CHROMIUM=/usr/bin/chromium node tests/v6/perf/responses.mjs [host/fetch.js ...]
// Measure only the effect handler. No network, wasm, app startup or PDF processing.
import { readFile } from 'node:fs/promises';
import { chromium } from '@playwright/test';

const files = process.argv.slice(2);
if (!files.length) files.push('host/fetch.js');
const browser = await chromium.launch({ executablePath: process.env.IHN_CHROMIUM });
try {
  const page = await browser.newPage();
  const cdp = await page.context().newCDPSession(page);
  await cdp.send('Emulation.setCPUThrottlingRate', { rate: 4 });
  const urls = await Promise.all(files.map(async file => 'data:text/javascript;base64,' + (await readFile(file)).toString('base64')));
  console.log(await page.evaluate(async urls => {
    const runs = [];
    for (const url of urls) {
      const { default: install } = await import(url);
      const fx = install({ io(_, status, obj, header, chunks) {
        if (status !== 200 || obj !== 0 || !header || header.length < 4) return fail(Error('Missing response'));
        // Simulate the final event-buffer write equally for both versions.
        let n = header.length;
        if (chunks) for (const chunk of chunks) n += chunk.length;
        const data = new Uint8Array(n);
        data.set(header);
        let at = header.length;
        if (chunks) for (const chunk of chunks) { data.set(chunk, at); at += chunk.length; }
        if (data.length !== size + 4 + new DataView(data.buffer).getUint32(0, true)) return fail(Error('Corrupt response'));
        done();
      } });
      let size, done, fail;
      runs.push(async (bytes, count) => {
        size = bytes;
        const chunk = new Uint8Array(size);
        self.fetch = async () => new Response(chunk, { headers: { 'Content-Type': 'application/octet-stream' } });
        const t = performance.now();
        for (let i = 0; i < count; i++) {
          const fields = [i, 'GET', 'https://example.invalid/', '', 0, 30000, 0, 0];
          const next = () => fields.shift();
          await new Promise((resolve, reject) => {
            done = resolve;
            fail = reject;
            fx[0x330]({ u8: next, u32: next, str: next, f64: next });
          });
        }
        return Math.round((performance.now() - t) * 10) / 10;
      });
    }
    const results = [];
    for (const [bytes, count] of [[256, 100], [1048576, 8]]) {
      const times = runs.map(() => []);
      for (let r = -1; r < 8; r++) {
        const order = [...runs.keys()];
        for (const i of r % 2 ? order.reverse() : order) {
          const t = await runs[i](bytes, count);
          if (r >= 0) times[i].push(t);
        }
      }
      results.push({ bytes, count, times });
    }
    return JSON.stringify(results);
  }, urls));
} finally {
  await browser.close();
}
