import { test, expect, seedSession, addScene, sceneId } from '../mock/fixtures.mjs';
test.use({ serviceWorkers: 'block', viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true });
test('the whole Read/Edit button reacts on a phone', async ({ page, context, mock }) => {
  await seedSession(context, mock); addScene(mock, 'template');
  await page.goto(`/?drive=${sceneId('template')}&e2e=1`);
  await page.waitForFunction(() => window.__IHN_TEST_API__);
  await expect.poll(async () => (await page.evaluate(() => window.__IHN_TEST_API__.cmd('doc.open.state'))).running, { timeout: 20000 }).toBe(false);
  const dead = await page.evaluate(() => { const b = document.getElementById('mode-toggle-btn').getBoundingClientRect(), out = []; for (let x = b.left + 1; x < b.right - 1; x += 1) if (!document.elementFromPoint(x, b.top + b.height / 2)?.closest('#mode-toggle-btn')) out.push(Math.round(x - b.left)); return out; });
  expect(dead).toEqual([]);
});
