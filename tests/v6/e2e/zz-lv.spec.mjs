// 21-last-view (docs/v6/BEHAVIOUR-CHANGES.md): a notebook opens where it was left, on this device.
import { test, expect, seedSession, addScene, sceneId, v5Fixture, ANA } from '../mock/fixtures.mjs';

test.use({ serviceWorkers: 'block', viewport: { width: 1280, height: 900 } });

const cmd = (page, name, args) => page.evaluate(([n, a]) => window.__IHN_TEST_API__.cmd(n, a), [name, args]);
const ready = async page => {
  await page.waitForFunction(() => window.__IHN_TEST_API__);
  await expect.poll(async () => (await cmd(page, 'doc.open.state')).running, { timeout: 20_000 }).toBe(false);
  await expect.poll(async () => (await cmd(page, 'editor.pages.state')).rows.some(r => r.active && r.drawn)).toBe(true);
};
/** What is in the middle of the screen: the page and how far down in it. */
const middle = page => page.evaluate(() => {
  const v = document.querySelector('#canvas-viewport').getBoundingClientRect(), y = v.y + v.height / 2;
  const it = [...document.querySelectorAll('.page-wrapper')].map(p => p.getBoundingClientRect()), i = it.findIndex(r => r.bottom > y);
  return { page: i, down: (y - it[i].y) / it[i].height, width: it[i].width, right: (v.x + v.width / 2 - it[i].x) / it[i].width };
});
const same = (a, b) => { expect(b.page).toBe(a.page); for (const k of ['down', 'right']) expect(Math.abs(b[k] - a[k]), k).toBeLessThan(0.01); expect(Math.abs(b.width - a.width)).toBeLessThan(1); };

for (const [device, viewport] of [['desktop', { width: 1280, height: 900 }], ['phone', { width: 390, height: 780 }]]) {
  test(`${device}: home and back, and a reload, return to the last view`, async ({ page, context, mock }) => {
    test.setTimeout(170000);
    await page.setViewportSize(viewport);
    await page.addInitScript(() => {
      const log = window.__log = [], at = () => Math.round(performance.now()), s = Storage.prototype.setItem;
      Storage.prototype.setItem = function (k, v) { if (/^notebook-(places|view)/.test(k)) log.push([at(), k.slice(9, 14), v]); return s.call(this, k, v); };
      window.__at = localStorage.getItem('notebook-places-v1');
      for (const e of ['wheel', 'pointerdown', 'pointerup', 'resize', 'scroll']) addEventListener(e, () => log.push([at(), e]), true);
      document.addEventListener('DOMContentLoaded', () => {
        let last = '';
        const look = () => { const v = document.querySelector('#canvas-viewport'), c = v?.firstElementChild, r = v?.getBoundingClientRect(); const n = [document.querySelector('#editor-view')?.className, r?.width, r?.height, c?.style.transform || c?.getAttribute('style'), document.querySelectorAll('.page-wrapper').length].join('|'); if (n !== last) { last = n; log.push([at(), n]); } requestAnimationFrame(look); };
        look();
      });
    });
    await seedSession(context, mock);
    mock.drive.addFile({ id: 'long', name: 'Largo.pdf', owner: ANA, data: v5Fixture('dense-20').pdf });
    await page.goto('/?drive=long&e2e=1');
    await ready(page);
    await page.waitForTimeout(500);
    const top = await middle(page);
    expect(top.page).toBe(0);
    await page.mouse.move(viewport.width / 2, 450);
    for (let i = 0; i < 12; i++) await page.mouse.wheel(0, 500);
    await page.waitForTimeout(700);
    const left = await middle(page);
    expect(left.page).toBeGreaterThan(0);
    // Home at once after a last move.
    await page.mouse.wheel(0, 200);
    await page.waitForTimeout(60);
    const last = await middle(page);
    await page.click('#btn-drive-home', { position: { x: 10, y: 14 } });
    await expect(page.locator('#drive-home')).toBeVisible();
    await page.locator('[data-drive-item-id="long"]').first().click();
    await expect(page.locator('#editor-view')).toBeVisible();
    await ready(page);
    await page.waitForTimeout(600);
    const back = await middle(page);
    expect(back.page).toBe(last.page);
    same(last, back);
    console.log('before reload', await page.evaluate(() => JSON.stringify([localStorage.getItem('notebook-places-v1'), window.__log])));
    await page.reload();
    await ready(page);
    await page.waitForTimeout(600);
    console.log('after reload', JSON.stringify(await middle(page)), await page.evaluate(() => JSON.stringify([window.__at, window.__log])));
    same(back, await middle(page));
    // The page has another id now (a new copy of the document): its number is enough.
    await page.evaluate(() => { const k = 'notebook-places-v1', all = JSON.parse(localStorage.getItem(k)); all[0].p = 'gone'; localStorage.setItem(k, JSON.stringify(all)); });
    await page.reload();
    await ready(page);
    await page.waitForTimeout(600);
    same(back, await middle(page));
    // Left at its top, it opens there.
    await page.mouse.move(viewport.width / 2, 450);
    for (let i = 0; i < 20; i++) await page.mouse.wheel(0, -900);
    await page.waitForTimeout(700);
    await page.reload();
    await ready(page);
    await page.waitForTimeout(600);
    expect((await middle(page)).page).toBe(0);
  });
}
