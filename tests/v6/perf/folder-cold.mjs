// IHN_CHROMIUM=/usr/bin/chromium node tests/v6/perf/folder-cold.mjs <overlay> [cpu-slowdown]
// Measure from the tap's click event to the first real document in an uncached directory.
import { chromium } from '@playwright/test';
import { startServer } from '../server.mjs';
import { createMock } from '../mock/google.mjs';
import { fixtures, addAccounts, seedSession, ANA } from '../mock/fixtures.mjs';
import { chromiumExecutable } from '../parity/matrix.mjs';

const server = await startServer({ root: process.cwd(), overlay: process.argv[2] || null });
const browser = await chromium.launch({ executablePath: chromiumExecutable() });
try {
  for (let round = 0; round < 3; round++) {
    const mock = createMock({ drive: { now: () => Date.now() } });
    addAccounts(mock);
    fixtures.library(mock);
    const context = await browser.newContext({ viewport: { width: 390, height: 824 }, hasTouch: true, serviceWorkers: 'block' });
    await mock.install(context);
    await seedSession(context, mock);
    const page = await context.newPage();
    await page.goto(server.url);
    await page.tap('#home-nav [data-home-tab="files"]');
    const card = page.locator('#drive-folders [data-drive-item-id="lib-folder-travel"]');
    await card.waitFor();
    await page.waitForLoadState('networkidle');
    const data = mock.drive.content('lib-doc-syllabus');
    for (let i = 0; i < 32; i++) {
      mock.drive.addFile({ id: 'travel-' + i, name: 'Ticket ' + i + '.pdf', owner: ANA, data, parents: ['lib-folder-travel'] });
    }
    const reads = mock.inject({ query: /lib-folder-travel/, times: 2, delay: 100 });
    const cdp = await context.newCDPSession(page);
    await cdp.send('Emulation.setCPUThrottlingRate', { rate: Number(process.argv[3] || 1) });
    await card.evaluate(el => el.addEventListener('click', () => {
      const start = performance.now();
      const grid = document.querySelector('#drive-view-files');
      const watch = new MutationObserver(() => {
        if (!grid.querySelector('[data-drive-item-id^="travel-"] .drive-card-title')) return;
        watch.disconnect();
        window.firstCard = { ms: Math.round(performance.now() - start), moving: !!grid.closest('.drive-folder-transition') };
      });
      watch.observe(grid, { childList: true, subtree: true });
    }, { once: true, capture: true }));
    await card.tap();
    await page.waitForFunction(() => window.firstCard && !document.querySelector('.drive-folder-transition'));
    if (reads.hits !== 2 || await page.locator('#drive-view-files [data-drive-item-id]').count() !== 32) throw Error('missing directory');
    console.log(await page.evaluate(() => window.firstCard));
    await context.close();
  }
} finally {
  await browser.close();
  await server.close();
}
