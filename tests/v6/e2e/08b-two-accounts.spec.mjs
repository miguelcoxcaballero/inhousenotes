// Two accounts take turns on one device. What the first one wrote without a connection stays its own when the second one
// opens the same shared PDF, and is uploaded when the first one is back. (Found by native/stress/web-account.mjs.)
import { test, expect, seedSession, addScene, ANA, BEN } from '../mock/fixtures.mjs';

test.use({ serviceWorkers: 'block', viewport: { width: 1280, height: 800 } });
test.describe.configure({ timeout: 90_000 });

const cmd = (page, name, args) => page.evaluate(([n, a]) => window.__IHN_TEST_API__.cmd(n, a), [name, args]);
const session = page => cmd(page, 'doc.session.state');

async function opened(page, id, account) {
  await page.waitForFunction(([id, account]) => {
    const api = window.__IHN_TEST_API__;
    if (!api?.ready()) return false;
    const s = api.cmd('doc.session.state');
    return s.docId === id && s.account === account && !s.missing && !api.cmd('doc.open.state').busy && api.cmd('editor.pages.state').rows[0]?.drawn;
  }, [id, account], { timeout: 20_000 });
  return session(page);
}
async function signOut(page) {
  await page.click('#btn-drive-profile');
  await page.click('#btn-drive-menu-logout');
  await page.locator('#welcome-view').waitFor();
}
async function signIn(page, mock, account) {
  mock.gis.account = account;
  await page.click('#btn-welcome-start');
  await page.click('#btn-welcome-login');
  await page.waitForFunction(account => window.__IHN_TEST_API__.cmd('auth.state').email === account && window.__IHN_TEST_API__.cmd('home.state').account === account, account);
}
const goHome = async page => {
  await page.click('#btn-drive-home svg');
  await page.locator('#drive-home').waitFor();
};

for (const role of ['reader', 'writer']) {
  test(`another account (${role}) opens a shared PDF: the owner's unsent stroke stays the owner's and is uploaded later`, async ({ context, page, mock, browser }) => {
    const { id } = addScene(mock, 'inline-images', { permissions: [{ type: 'user', role, emailAddress: BEN }] });
    await seedSession(context, mock, ANA);
    await page.goto(`/?drive=${id}&e2e=1`);
    const base = await opened(page, id, ANA);
    await page.click('#mode-toggle-btn');
    await page.waitForFunction(() => !window.__IHN_TEST_API__.cmd('editor.view.state').readOnly);
    mock.offline = true;
    await context.setOffline(true);
    const cdp = await context.newCDPSession(page), box = await page.locator('canvas.page-canvas[data-page="0"]').boundingBox();
    for (let i = 0; i <= 12; i++) {
      await cdp.send('Input.dispatchMouseEvent', {
        type: !i ? 'mousePressed' : i === 12 ? 'mouseReleased' : 'mouseMoved', x: box.x + box.width * (0.3 + 0.02 * i), y: box.y + 260 + 8 * Math.sin(i),
        button: 'left', buttons: i === 12 ? 0 : 1, clickCount: 1, pointerType: 'pen', force: 0.6
      });
    }
    await expect.poll(async () => { const s = await session(page); return s.live - base.live === 1 && !s.uncommitted; }).toBe(true);
    await goHome(page);
    const mine = await session(page), before = Buffer.from(mock.drive.content(id));
    await signOut(page);
    mock.offline = false;
    await context.setOffline(false);

    await signIn(page, mock, BEN);
    await page.locator(`#drive-shared [data-drive-item-id="${id}"]`).click();
    const theirs = await opened(page, id, BEN);
    expect(theirs.live).toBe(base.live);
    expect(theirs.snapshot).not.toBe(mine.snapshot);
    await goHome(page);
    expect(Buffer.from(mock.drive.content(id)).equals(before)).toBe(true);
    await signOut(page);

    await signIn(page, mock, ANA);
    await expect.poll(async () => (await cmd(page, 'export.headless.state')).done.includes(id), { timeout: 30_000 }).toBe(true);
    const clean = await browser.newContext({ serviceWorkers: 'block' });
    await mock.install(clean);
    await seedSession(clean, mock, ANA);
    const fresh = await clean.newPage();
    await fresh.goto(new URL(`/?drive=${id}&e2e=1`, page.url()).href);
    await opened(fresh, id, ANA);
    const last = await session(fresh);
    expect([last.live, last.vv, last.snapshot, last.name]).toEqual([mine.live, mine.vv, mine.snapshot, mine.name]);
    await clean.close();
  });
}
