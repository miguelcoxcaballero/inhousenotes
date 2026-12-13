// 10-exit-upload (TESTING §2 row 10, BUILD-PLAN W5.4): write, then close the page at once → the keepalive relay
// flush reached Drive (the edits are sealed); the Android headless page (`?inhouse_app=1&offline-worker=1` with the
// `InhouseBackgroundChannel` stub) completes the export and reports `complete({busy:false,pending:0,errors:[]})`; a
// fresh context opens the result. The service worker has no `sync` / `periodicsync` run (N-5).
import fs from 'node:fs';
import { test, expect, seedSession, addScene, sceneId, ANA } from '../mock/fixtures.mjs';

test.use({ serviceWorkers: 'block', viewport: { width: 1280, height: 800 } });
test.describe.configure({ timeout: 120_000 });

const cmd = (page, name, args) => page.evaluate(([n, a]) => window.__IHN_TEST_API__.cmd(n, a), [name, args]);
const session = page => cmd(page, 'doc.session.state');

async function open(page, id) {
  await page.goto(`/?drive=${id}&e2e=1`);
  await page.waitForFunction(() => window.__IHN_TEST_API__);
  await expect.poll(async () => (await cmd(page, 'doc.open.state')).log.some(e => e[0] === id && e[1]), { timeout: 30_000 }).toBe(true);
  await expect.poll(async () => (await cmd(page, 'collab.state')).active, { timeout: 10_000 }).toBe(true);
}

async function stroke(page, points) {
  // The page must be on screen and drawn before the pen lands (a contact on a page still loading is not ink).
  await expect.poll(async () => (await cmd(page, 'editor.pages.state')).rows[0]?.drawn === true, { timeout: 15_000 }).toBe(true);
  const live = (await session(page)).live;
  const cdp = await page.context().newCDPSession(page);
  const box = await page.locator('canvas.page-canvas[data-page="0"]').boundingBox();
  const at = p => [box.x + p[0] * box.width / 794, box.y + p[1] * box.height / 1123];
  const send = (type, p, buttons) => cdp.send('Input.dispatchMouseEvent', { type, x: at(p)[0], y: at(p)[1], button: 'left', buttons, clickCount: 1, pointerType: 'pen', force: 0.5 });
  await send('mousePressed', points[0], 1);
  for (const p of points.slice(1)) await send('mouseMoved', p, 1);
  await send('mouseReleased', points.at(-1), 0);
  await cdp.detach();
  await expect.poll(async () => (await session(page)).live).toBe(live + 1);
}
const line = (x, y) => Array.from({ length: 8 }, (_, i) => [x + i * 14, y + (i % 2) * 7]);

async function installAndroid(page) {
  await page.addInitScript(() => {
    window.__bg = [];
    window.InhouseBackgroundChannel = { postMessage: text => window.__bg.push(JSON.parse(text)) };
    window.InhouseNative = { getAppVersion: () => '1.0.29', getAppVersionCode: () => 30, getUpdateState: () => '{}', saveUpdateState() {} };
    localStorage.setItem('inhouseNotesAppMode', '1');
  });
}

test('close right after writing; the headless page exports; a fresh device opens it', async ({ browser, context, page, mock, problems }) => {
  await seedSession(context, mock);
  await installAndroid(page);
  addScene(mock, 'template');
  const id = sceneId('template');
  await open(page, id);
  await page.click('#mode-toggle-btn');
  await stroke(page, line(100, 150));
  await expect.poll(async () => (await cmd(page, 'collab.state')).unsealed, { timeout: 20_000 }).toBe(0);
  const head = mock.drive.file(id).revisions.length;
  // A second stroke, then the page closes at once: `pagehide` sends the relay flush with keepalive.
  await stroke(page, line(100, 400));
  const live = (await session(page)).live;
  const writes = mock.calls.length;
  expect(await page.evaluate(() => window.__bg.filter(m => m.type === 'schedule'))).toEqual([]);
  // The page's own `pagehide` is fired here first: requests of an already closed page never reach Playwright's
  // routes, so the flush is observed while the page still exists, then the page closes.
  await page.evaluate(() => window.dispatchEvent(new PageTransitionEvent('pagehide', { persisted: false })));
  // Android needs an actual schedule request for this worker to ever run.
  // Some WebViews deliver both hidden and pagehide for a single backgrounding.
  await page.evaluate(() => window.dispatchEvent(new PageTransitionEvent('pagehide', { persisted: false })));
  await expect.poll(() => page.evaluate(() => window.__bg.filter(m => m.type === 'schedule'))).toEqual([{type:'schedule'}]);
  await new Promise(r => setTimeout(r, 300));
  await page.close({ runBeforeUnload: true });
  await expect.poll(() => mock.calls.slice(writes).filter(c => c.method === 'PATCH' && c.status === 200).length, { timeout: 10_000 }).toBeGreaterThan(0);
  expect(mock.drive.file(id).revisions.length).toBe(head); // `pagehide` never exports

  // The Android WorkManager page: same origin and storage, no UI; it finishes the export and reports.
  const worker = await context.newPage();
  await installAndroid(worker);
  const hold = mock.inject({ method: 'PATCH', path: '/upload/drive/v3/files/' + id, hold: true });
  const requests = [];
  worker.on('request', request => requests.push(new URL(request.url()).pathname));
  await worker.goto('/sync.html?inhouse_app=1&offline-worker=1&e2e=1');
  // Once Drive has the PDF request, only the watchdog should still be
  // armed. No quarter-second polling and no early completion.
  try {
    await expect.poll(() => hold.hits, { timeout: 30000 }).toBe(1);
    const before = await cmd(worker, 'export.headless.state');
    await worker.waitForTimeout(1100);
    const waiting = await cmd(worker, 'export.headless.state');
    expect(before.checks).toBeGreaterThan(0);
    expect(waiting.checks).toBe(before.checks);
    expect(waiting.running).toBe(true);
    expect(waiting.report).toBeNull();
  } finally { mock.release(); }
  await expect.poll(() => worker.evaluate(() => window.__bg.filter(m => m.type === 'complete').map(m => m.result)), { timeout: 90_000 }).toEqual([{ busy: false, pending: 0, errors: [] }]);
  expect(await worker.evaluate(() => window.__bg.map(m => m.type))).toEqual(['complete']);
  expect(mock.drive.file(id).revisions.length).toBeGreaterThan(head);
  await expect(worker.locator('#editor-view, #drive-home, #welcome-view')).toHaveCount(0);
  expect(requests.filter(path => /\.(?:css|ttf)$|\/updater\.js$|welcome-pages/.test(path))).toEqual([]);
  expect(requests).toContain('/vendor/inhouse-services-updater/auth/google-oauth.js');

  // A fresh device opens the exported document with both strokes.
  const other = await browser.newContext({ serviceWorkers: 'block', viewport: { width: 1280, height: 800 } });
  await mock.install(other);
  await seedSession(other, mock, ANA);
  const fresh = await other.newPage();
  await open(fresh, id);
  await expect.poll(async () => (await session(fresh)).live, { timeout: 20_000 }).toBe(live);
  await other.close();

  // N-5: the service worker registers no background sync.
  const sw = fs.readFileSync(new URL('../../../service-worker.js', import.meta.url), 'utf8');
  expect(/addEventListener\(\s*['"](periodic)?sync['"]/.test(sw)).toBe(false);
  expect(problems).toEqual([]);
});

test('Android only schedules on background with pending work, including offline Home', async ({ context, page, mock }) => {
  await seedSession(context, mock);
  await installAndroid(page);
  const visibility = hidden => page.evaluate(hidden => {
    Object.defineProperty(document, 'visibilityState', { configurable: true, value: hidden ? 'hidden' : 'visible' });
    document.dispatchEvent(new Event('visibilitychange'));
  }, hidden);
  const scheduled = () => page.evaluate(() => window.__bg.filter(m => m.type === 'schedule').length);
  await page.goto('/?inhouse_app=1&e2e=1');
  await expect(page.locator('#drive-home')).toBeVisible();
  await page.waitForFunction(() => window.__IHN_TEST_API__);
  await visibility(true);
  await visibility(false);
  expect(await scheduled()).toBe(0);
  addScene(mock, 'template');
  const id = sceneId('template');
  await open(page, id);
  await page.click('#mode-toggle-btn');
  await context.setOffline(true);
  mock.offline = true;
  await stroke(page, line(120, 280));
  await expect.poll(async () => (await session(page)).uncommitted).toBe(0);
  await page.click('#btn-drive-home svg');
  await expect(page.locator('#drive-home')).toBeVisible();
  expect(await scheduled()).toBe(0);
  await visibility(true);
  await expect.poll(scheduled).toBe(1);
  await page.evaluate(() => window.dispatchEvent(new PageTransitionEvent('pagehide')));
  expect(await scheduled()).toBe(1);
  await visibility(false);
  await visibility(true);
  await expect.poll(scheduled).toBe(2);
});


for (const hide of ['visibilitychange', 'pagehide']) {
  test(`Android preserves a stroke on ${hide} before blur or pen-up`, async ({ page, context, mock }) => {
    await seedSession(context, mock);
    await installAndroid(page);
    addScene(mock, 'template');
    const id = sceneId('template');
    await open(page, id);
    await page.click('#mode-toggle-btn');
    const canvas = page.locator('canvas.page-canvas[data-page="0"]');
    await expect(canvas).toHaveAttribute('data-has-page-draw', '1');
    const live = (await session(page)).live;
    await context.setOffline(true);
    mock.offline = true;
    const state = await canvas.evaluate((el, hide) => {
      const rect = el.getBoundingClientRect();
      const send = (type, x) => el.dispatchEvent(new PointerEvent(type, {
        pointerId: 7, pointerType: 'pen', isPrimary: true, bubbles: true,
        buttons: 1, pressure: 0.6, clientX: rect.left + x, clientY: rect.top + 180
      }));
      const snapshot = () => ({
        contact: window.__IHN_TEST_API__.cmd('editor.input.state').contact,
        live: window.__IHN_TEST_API__.cmd('doc.session.state').live,
        requests: window.__bg.filter(m => m.type === 'schedule').length
      });
      send('pointerdown', 130);
      send('pointerrawupdate', 150);
      send('pointerrawupdate', 170);
      const before = snapshot();
      if (hide === 'visibilitychange') {
        Object.defineProperty(document, 'visibilityState', { configurable: true, value: 'hidden' });
        document.dispatchEvent(new Event('visibilitychange'));
      } else {
        window.dispatchEvent(new PageTransitionEvent('pagehide'));
      }
      return { before, after: snapshot() };
    }, hide);
    expect(state.before).toEqual({ contact: true, live, requests: 0 });
    expect(state.after).toEqual({ contact: false, live: live + 1, requests: 1 });
    await expect.poll(async () => (await session(page)).uncommitted).toBe(0);
    const saved = (await session(page)).snapshot;
    await page.evaluate(() => {
      window.dispatchEvent(new Event('blur'));
      window.dispatchEvent(new PageTransitionEvent('pagehide'));
    });
    expect((await session(page)).live).toBe(live + 1);
    expect(await page.evaluate(() => window.__bg.filter(m => m.type === 'schedule').length)).toBe(1);
    await context.setOffline(false);
    mock.offline = false;
    await open(page, id);
    expect((await session(page)).snapshot).toBe(saved);
  });
}

test.describe('installed Android sync entry', () => {
  test.use({ serviceWorkers: 'allow' });
  test('the original worker URL gets the lean shell and leaves Home intact offline', async ({ context, page, mock, problems }) => {
    await seedSession(context, mock);
    await installAndroid(page);
    await page.goto('/?inhouse_app=1&e2e=1');
    await page.evaluate(() => navigator.serviceWorker.ready.then(() => true));
    await page.waitForFunction(() => !!navigator.serviceWorker.controller);
    const worker = await context.newPage();
    await installAndroid(worker);
    const response = await worker.goto('/?inhouse_app=1&offline-worker=1&e2e=1');
    expect(response.fromServiceWorker()).toBe(true);
    await expect.poll(() => worker.evaluate(() => window.__bg.filter(m => m.type === 'complete').map(m => m.result)), {timeout:30000})
      .toEqual([{busy:false, pending:0, errors:[]}]);
    await expect(worker.locator('#drive-home, #editor-view, #welcome-view')).toHaveCount(0);
    await worker.close();
    await context.setOffline(true);
    await page.reload();
    await expect(page.locator('#drive-home')).toBeVisible();
    await expect(page.locator('#editor-view')).toHaveCount(1);
    expect(problems).toEqual([]);
  });
});
