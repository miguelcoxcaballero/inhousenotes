// Opens every 5.x fixture and the PDFs of IHN_PDFS, writes two strokes, goes Home and keeps what reaches Drive, twice:
// `<name>.1.pdf`, and `<name>.2.pdf` from a second device that opened the first one (its source is rebuilt from it).
import fs from 'node:fs';
import path from 'node:path';
import { test, expect, seedSession, v5Fixture, v5Fixtures, addAccounts, ANA } from '../mock/fixtures.mjs';

// With IHN_WORKER_TREE the export worker is the one of that build: what a tab opened before a release gets after it.
const out = process.env.IHN_OUT, newer = process.env.IHN_WORKER_TREE;
fs.mkdirSync(out, { recursive: true });
const cmd = (page, name, args) => page.evaluate(([n, a]) => window.__IHN_TEST_API__.cmd(n, a), [name, args]);
const files = [
  ...v5Fixtures().map(name => [name, () => v5Fixture(name).pdf]),
  ...(process.env.IHN_PDFS || '').split(' ').filter(Boolean).map(file => [path.basename(file, '.pdf'), () => fs.readFileSync(file)])
];

async function writeOn(browser, mock, id, y) {
  const context = await browser.newContext({ serviceWorkers: 'block', viewport: { width: 1280, height: 800 } });
  await mock.install(context);
  await seedSession(context, mock, ANA);
  let served = 0;
  if (newer) {
    await context.route(/\/(host\/export-worker\.js|wasm\/ihn(-2)?\.wasm)(\?|$)/, route => {
      served++;
      const { pathname } = new URL(route.request().url());
      return route.fulfill({ path: path.join(newer, pathname.startsWith('/wasm') ? 'build' : '.', pathname) });
    });
  }
  const page = await context.newPage();
  await page.goto(`/?drive=${id}&e2e=1`);
  await page.waitForFunction(() => window.__IHN_TEST_API__);
  await expect.poll(async () => (await cmd(page, 'doc.open.state')).log.some(e => e[0] === id && e[1]), { timeout: 60_000 }).toBe(true);
  await expect.poll(async () => (await cmd(page, 'collab.state')).active, { timeout: 20_000 }).toBe(true);
  await page.click('#mode-toggle-btn');
  await expect.poll(async () => (await cmd(page, 'editor.pages.state')).rows[0]?.drawn === true, { timeout: 30_000 }).toBe(true);
  const box = await page.locator('canvas.page-canvas[data-page="0"]').boundingBox();
  const cdp = await context.newCDPSession(page);
  const before = mock.drive.file(id).revisions.length;
  const live = async () => (await cmd(page, 'doc.session.state')).live;
  for (const top of [y, y + 60]) {
    const count = await live();
    for (let i = 0; i < 12; i++) {
      const type = i === 0 ? 'mousePressed' : i === 11 ? 'mouseReleased' : 'mouseMoved';
      await cdp.send('Input.dispatchMouseEvent', { type, x: Math.round(box.x) + 120 + i * 14, y: top + (i % 2) * 7, button: 'left', buttons: i === 11 ? 0 : 1, clickCount: 1, pointerType: 'pen', force: 0.5 });
    }
    await expect.poll(live).toBe(count + 1);
  }
  await expect.poll(async () => (await cmd(page, 'collab.state')).unsealed, { timeout: 20_000 }).toBe(0);
  await page.click('#btn-drive-home svg');
  await expect.poll(() => mock.drive.file(id).revisions.length, { timeout: 90_000 }).toBeGreaterThan(before);
  if (newer) {
    console.log('files of the other build served:', served);
    expect(served).toBeGreaterThanOrEqual(1);
  }
  await context.close();
  return Buffer.from(mock.drive.content(id));
}

for (const [name, data] of files) {
  test(name, async ({ browser, mock }) => {
    addAccounts(mock);
    mock.drive.addFile({ id: 'file', name: `${name}.pdf`, owner: ANA, data: data(), modifiedTime: '2026-10-29T09:00:00.000Z' });
    for (const n of [1, 2]) fs.writeFileSync(path.join(out, `${name}.${n}.pdf`), await writeOn(browser, mock, 'file', 200 + 150 * n));
  });
}
