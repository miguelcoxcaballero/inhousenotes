// Sample the real Home timeline without reading layout during the animation.
// IHN_CHROMIUM=/usr/bin/chromium node tests/v6/perf/folder-motion.mjs [overlay-directory] [cpu-slowdown] [extra-documents]
import { chromium } from '@playwright/test';
import { startServer } from '../server.mjs';
import { createMock } from '../mock/google.mjs';
import { fixtures, addAccounts, seedSession, ANA } from '../mock/fixtures.mjs';
import { chromiumExecutable } from '../parity/matrix.mjs';

const server = await startServer({ root: process.cwd(), overlay: process.argv[2] || null });
const browser = await chromium.launch({ executablePath: chromiumExecutable() });
try {
  const mock = createMock({ drive: { now: () => Date.now() } });
  addAccounts(mock);
  fixtures.library(mock);
  const documents = Number(process.argv[4] || 0);
  for (let i = 0; i < documents; i++) {
    mock.drive.addFile({ id: 'bulk-' + i, owner: ANA, parents: ['lib-folder-school'],
      name: 'Notas de clase ' + (i*37 % (documents + 1)) + '.pdf', data: Buffer.from('%PDF-1.7'),
      modifiedTime: '2026-10-19T08:00:00.000Z' });
  }
  const context = await browser.newContext({ viewport: { width: 390, height: 824 }, hasTouch: true, serviceWorkers: 'block' });
  await mock.install(context);
  await seedSession(context, mock);
  const page = await context.newPage();
  await page.goto(server.url);
  await page.tap('#home-nav [data-home-tab="files"]');
  await page.waitForSelector('#drive-folders [data-drive-item-id="lib-folder-school"]');
  const cdp = await context.newCDPSession(page);
  await cdp.send('Emulation.setCPUThrottlingRate', { rate: Number(process.argv[3] || 1) });
  // Warm the directory so every sample opens the same number of locally available items.
  if (documents) {
    await page.tap('#drive-folders [data-drive-item-id="lib-folder-school"]');
    await page.waitForFunction(count => document.querySelectorAll('#drive-view-files [data-drive-item-id]').length === count + 1, documents);
    await page.tap('#btn-folder-view-back');
    await page.waitForSelector('.drive-folder-transition', { state: 'detached' });
  }
  const samples = [];
  for (let round = 0; round < 3; round++) {
    for (const [action, target] of [
      ['open', '#drive-folders [data-drive-item-id="lib-folder-school"]'],
      ['nested', '#drive-view-folders [data-drive-item-id="lib-folder-maths"]'],
      ['up', '#btn-folder-view-back'],
      ['close', '#btn-folder-view-back']
    ]) {
      await page.evaluate(() => {
        window.motionDone = new Promise((resolve, reject) => {
          document.addEventListener('click', () => {
            const start = performance.now(), times = [];
            function frame() {
              const t = performance.now() - start;
              if (t > 3000) return reject(new Error('Folder motion did not settle'));
              if (document.querySelector('.drive-folder-transition')) {
                times.push(t);
                requestAnimationFrame(frame);
              } else if (times.length) {
                const gaps = times.slice(1).map((time, i) => time - times[i]);
                // Also measure the landing. Deferring a long task until the lid
                // disappears must not turn a visible stall into an invisible score.
                const end = performance.now(), after = [end];
                const landed = () => {
                  const now = performance.now();
                  after.push(now);
                  if (now - end < 200) return requestAnimationFrame(landed);
                  const settleGap = Math.max(...after.slice(1).map((v, i) => v - after[i]));
                  resolve({ first: times[0], frames: times.length, duration: t, maxGap: Math.max(0, ...gaps, t-times.at(-1)),
                    late: gaps.filter(n => n > 25).length, settleGap });
                };
                requestAnimationFrame(landed);
              } else reject(new Error('Missing folder motion'));
            }
            requestAnimationFrame(frame);
          }, { once: true, capture: true });
        });
      });
      await page.tap(target);
      samples.push({ round, action, ...await page.evaluate(() => window.motionDone) });
      if (documents && (action === 'open' || action === 'up')) {
        await page.waitForFunction(count => document.querySelectorAll('#drive-view-files [data-drive-item-id]').length === count + 1, documents);
      }
      await page.waitForTimeout(150);
    }
  }
  console.log(JSON.stringify({ documents, version: await page.locator('[data-app-version]').first().textContent(), samples }));
} finally {
  await browser.close();
  await server.close();
}
