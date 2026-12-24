// 19-touch-areas: controls have a touch area larger than what is drawn (`@media (pointer: coarse)`). It must never lie
// over another control: a tap inside the box of a button always reaches that button.
import { test, expect, seedSession, addScene, fixtures } from '../mock/fixtures.mjs';

const SIZES = [[1280, 800], [800, 1280], [412, 915], [360, 800]];
const click = (page, selector) => page.locator(selector).first().evaluate(n => n.click());

/** Points of a control's own box where a tap reaches another control whose box does not contain that point. */
const stolen = () => {
  const query = 'button, a[href], input:not([type=hidden]), select, textarea, [role=button], [role=menuitem], [role=tab], [role=switch]';
  const name = n => n.id || String(n.className).slice(0, 60) || n.tagName, out = [];
  for (const n of document.querySelectorAll(query)) {
    const r = n.getBoundingClientRect(), s = getComputedStyle(n);
    if (n.disabled || r.width < 8 || r.height < 8 || s.visibility === 'hidden' || s.pointerEvents === 'none') continue;
    for (const fx of [0.06, 0.25, 0.5, 0.75, 0.94]) for (const fy of [0.1, 0.5, 0.9]) {
      const x = r.left + r.width * fx, y = r.top + r.height * fy;
      const other = document.elementFromPoint(x, y)?.closest(query);
      if (!other || other === n || n.contains(other) || other.contains(n)) continue;
      // A menu or dialog that is open lies over everything behind it.
      const layer = other.closest('#drive-profile-menu, [role=menu], [role=dialog]');
      if (layer && !layer.contains(n)) continue;
      const o = other.getBoundingClientRect();
      if (x < o.left || x > o.right || y < o.top || y > o.bottom) out.push(`${name(n)} (${fx}, ${fy}) -> ${name(other)}`);
    }
  }
  return out;
};

for (const [width, height] of SIZES) {
  test.describe(`${width}x${height}`, () => {
    test.use({ viewport: { width, height }, hasTouch: true, isMobile: true, serviceWorkers: 'block' });

    test('no touch area covers another control', async ({ page, context, mock }) => {
      await seedSession(context, mock);
      fixtures.library(mock);
      const file = addScene(mock, 'dense-page', { title: 'Physics notes.pdf' });
      const seen = {};
      const look = async screen => { await page.waitForTimeout(500); const found = await page.evaluate(stolen); if (found.length) seen[screen] = found; };
      await page.goto('/?e2e=1');
      await expect(page.locator('#drive-recents .drive-card').first()).toBeVisible();
      expect(await page.evaluate(() => matchMedia('(pointer: coarse)').matches)).toBe(true);
      await look('home');
      await click(page, '#btn-drive-new');
      await look('create');
      await page.keyboard.press('Escape');
      await click(page, '#btn-drive-profile');
      await look('profile');
      await page.goto(`/?drive=${file.id}&e2e=1`);
      await expect(page.locator('canvas.page-canvas').first()).toBeVisible();
      await look('read');
      // A real tap on the left part of the Read/Edit button.
      const box = await page.locator('#mode-toggle-btn').boundingBox();
      await page.touchscreen.tap(box.x + Math.min(12, box.width / 4), box.y + box.height / 2);
      await expect(page.locator('#mode-toggle-btn')).toHaveClass(/is-editing/);
      await look('edit');
      await click(page, '#btn-edit-pages');
      await look('pages');
      expect(seen).toEqual({});
    });
  });
}
