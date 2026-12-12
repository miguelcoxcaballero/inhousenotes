// Sample the real Home timeline without reading layout during the animation.
// IHN_CHROMIUM=/usr/bin/chromium node tests/v6/perf/folder-motion.mjs [overlay-directory] [cpu-slowdown]
import { chromium } from '@playwright/test';
import { startServer } from '../server.mjs';
import { createMock } from '../mock/google.mjs';
import { fixtures, addAccounts, seedSession } from '../mock/fixtures.mjs';
import { chromiumExecutable } from '../parity/matrix.mjs';

const server = await startServer({ root: process.cwd(), overlay: process.argv[2] || null });
const browser = await chromium.launch({ executablePath: chromiumExecutable() });
try {
  const mock = createMock({ drive: { now: () => Date.now() } });
  addAccounts(mock);
  fixtures.library(mock);
  const context = await browser.newContext({ viewport: { width: 390, height: 824 }, hasTouch: true, serviceWorkers: 'block' });
  await mock.install(context);
  await seedSession(context, mock);
  const page = await context.newPage();
  await page.goto(server.url);
  await page.tap('#home-nav [data-home-tab="files"]');
  await page.waitForSelector('#drive-folders [data-drive-item-id="lib-folder-school"]');
  const cdp = await context.newCDPSession(page);
  await cdp.send('Emulation.setCPUThrottlingRate', { rate: Number(process.argv[3] || 1) });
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
                resolve({ first: times[0], frames: times.length, duration: t, maxGap: Math.max(0, ...gaps, t-times.at(-1)), late: gaps.filter(n => n > 25).length });
              } else reject(new Error('Missing folder motion'));
            }
            requestAnimationFrame(frame);
          }, { once: true, capture: true });
        });
      });
      await page.tap(target);
      samples.push({ round, action, ...await page.evaluate(() => window.motionDone) });
      await page.waitForTimeout(150);
    }
  }
  console.log(JSON.stringify({ version: await page.locator('[data-app-version]').first().textContent(), samples }));
} finally {
  await browser.close();
  await server.close();
}
