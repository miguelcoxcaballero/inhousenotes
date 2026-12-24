// 09-offline (TESTING §2 row 09, BUILD-PLAN W5.4): offline, write on two pages → Home shows `Saved offline`; a new
// document created offline (reserved id, `Created on this device`) is written; back online → the relay of the first
// is sealed, the new one is created in Drive with its reserved id, the badges are gone and the indicator is `saved`.
import { test, expect, seedSession, addScene, sceneId, fixtures } from '../mock/fixtures.mjs';

test.use({ serviceWorkers: 'block', viewport: { width: 1280, height: 800 } });
test.describe.configure({ timeout: 150_000 });

const cmd = (page, name, args) => page.evaluate(([n, a]) => window.__IHN_TEST_API__.cmd(n, a), [name, args]);
const session = page => cmd(page, 'doc.session.state');
const collab = page => cmd(page, 'collab.state');

// Detaching CDP between strokes resets Chromium's offline emulation and
// fires a spurious online event. Let each page own its pen until it closes.
const pens = new WeakMap();
async function stroke(page, index, points, during) {
  const canvas = page.locator(`canvas.page-canvas[data-page="${index}"]`);
  await canvas.scrollIntoViewIfNeeded();
  if (!pens.has(page)) pens.set(page, await page.context().newCDPSession(page));
  const cdp = pens.get(page);
  const box = await canvas.boundingBox();
  const at = p => [box.x + p[0] * box.width / 794, box.y + Math.min(p[1] * box.height / 1123, 600 - box.y)];
  const send = (type, p, buttons) => cdp.send('Input.dispatchMouseEvent', { type, x: at(p)[0], y: at(p)[1], button: 'left', buttons, clickCount: 1, pointerType: 'pen', force: 0.5 });
  await send('mousePressed', points[0], 1);
  for (const p of points.slice(1)) await send('mouseMoved', p, 1);
  try {
    if (during) await during();
  } finally {
    await send('mouseReleased', points.at(-1), 0);
  }
}
const line = (x, y) => Array.from({ length: 8 }, (_, i) => [x + i * 14, y + (i % 2) * 7]);

for (const insideEditor of [false, true]) {
  const title = insideEditor
    ? 'reconnection during a second edit keeps the first file queued for Home'
    : 'offline edits and an offline document reach Drive when the connection is back';
  test(title, async ({ page, context, mock, problems }) => {
    await reconnectPair(page, context, mock, problems, insideEditor);
  });
}

async function reconnectPair(page, context, mock, problems, insideEditor) {
  await seedSession(context, mock);
  addScene(mock, 'template');
  const id = sceneId('template');
  await page.goto(`/?drive=${id}&e2e=1`);
  await page.waitForFunction(() => window.__IHN_TEST_API__);
  await expect.poll(async () => (await cmd(page, 'doc.open.state')).log.some(e => e[0] === id && e[1]), { timeout: 30_000 }).toBe(true);
  await page.click('#mode-toggle-btn');
  // Online first: the relay writer fills the id pool (SYNC §8.2) that offline creation takes from.
  await stroke(page, 0, line(100, 150));
  await expect.poll(async () => (await collab(page)).unsealed, { timeout: 20_000 }).toBe(0);

  mock.offline = true;
  await context.setOffline(true);
  await stroke(page, 0, line(100, 300));
  await stroke(page, 1, line(100, 200));
  await expect.poll(async () => (await session(page)).uncommitted).toBe(0);
  await page.click('#btn-drive-home svg');
  await expect(page.locator('#drive-home')).toBeVisible();
  await expect(page.locator('#drive-home .document-sync-status', { hasText: 'Saved offline' }).first()).toBeVisible({ timeout: 10_000 });

  // A new document offline: its id is reserved from the pool; it is not in Drive yet.
  expect(await cmd(page, 'doc.create.new', { folder: '', name: 'Offline notes' })).toBe(true);
  await expect.poll(async () => (await session(page)).name, { timeout: 10_000 }).toBe('Offline notes');
  const fresh = (await session(page)).docId;
  expect(fresh).not.toBe(id);
  expect(mock.drive.file(fresh)).toBeUndefined();
  await stroke(page, 0, line(200, 260));
  await expect.poll(async () => (await session(page)).uncommitted).toBe(0);
  const leave = async () => {
    await page.click('#btn-drive-home svg');
    await expect(page.locator('#drive-home')).toBeVisible();
  };
  if (!insideEditor) await leave();
  expect(await page.evaluate(() => navigator.onLine)).toBe(false);
  const firstProbe = insideEditor && mock.inject({ method: 'GET', path: '/drive/v3/about', query: /fields=kind/, abort: true });

  const reconnect = async () => {
    mock.offline = false;
    await context.setOffline(false);
  };
  if (insideEditor) {
    await stroke(page, 0, line(200, 320), async () => {
      await reconnect();
      await expect.poll(async () => (await cmd(page, 'shell.state')).offline).toBe(false);
      expect((await cmd(page, 'editor.pen.state')).active).toBe(true);
      expect((await cmd(page, 'export.upload.state')).creating).toBe(false);
      expect(mock.drive.file(fresh)).toBeUndefined();
    });
    await expect.poll(async () => (await session(page)).live).toBe(2);
  } else await reconnect();
  // Compare to the document at lift. A later automatic Timeline entry
  // can advance its version vector while the upload is still in flight.
  const atLift = insideEditor && (await session(page)).snapshot;
  await expect.poll(() => mock.drive.file(fresh)?.name, { timeout: insideEditor ? 15_000 : 60_000 }).toBe('Offline notes.pdf');
  expect(mock.drive.file(fresh).appProperties.ihn6).toBe('1');
  if (insideEditor) {
    expect(firstProbe.hits).toBe(1);
    // Open only the very first PDF, isolated from the original journal.
    const clone = mock.drive.addFile({ name: mock.drive.file(fresh).name, data: mock.drive.file(fresh).revisions[0].data });
    const check = await context.newPage();
    try {
      await check.goto(`/?drive=${clone.id}&e2e=1`);
      await check.waitForFunction(() => window.__IHN_TEST_API__);
      await expect.poll(async () => (await session(check))?.snapshot, { timeout: 15_000 }).toBe(atLift);
    } finally {
      await check.close();
    }
    // The editor must keep
    // ownership of the session through confirmation of this document.
    await expect.poll(async () => (await cmd(page, 'doc.save_state.state')).phase, { timeout: 15_000 }).toBe('saved');
    await expect(page.locator('#editor-view')).toBeVisible();
    expect((await session(page)).docId).toBe(fresh);
    expect((await cmd(page, 'export.headless.state')).running).toBe(false);
    await leave();
  }
  // The foreground runner finishes the first document (its relay) once Home is back online.
  await expect.poll(async () => { const s = await cmd(page, 'export.headless.state'); return s.runs > 0 && !s.running ? s.done : []; }, { timeout: insideEditor ? 15_000 : 90_000 }).toContain(id);
  await expect(page.locator('#drive-home .document-sync-status')).toHaveCount(0, { timeout: 15_000 });

  // Reopened: everything sealed, the indicator is `saved`.
  await page.goto(`/?drive=${id}&e2e=1`);
  await page.waitForFunction(() => window.__IHN_TEST_API__);
  await expect.poll(async () => (await cmd(page, 'doc.open.state')).log.some(e => e[0] === id && e[1]), { timeout: 30_000 }).toBe(true);
  await expect.poll(async () => (await session(page)).live, { timeout: 10_000 }).toBeGreaterThanOrEqual(3);
  await expect.poll(async () => (await cmd(page, 'doc.save_state.state')).phase, { timeout: 20_000 }).toBe('saved');
  expect(problems).toEqual([]);
}

async function restartWithOfflineStroke(context, page, mock, holdUpload = false, before = () => {}) {
  await seedSession(context, mock);
  addScene(mock, 'template');
  const id = sceneId('template');
  await page.goto(`/?drive=${id}&e2e=1`);
  await page.waitForFunction(() => window.__IHN_TEST_API__);
  await expect.poll(async () => (await cmd(page, 'doc.open.state')).log.some(e => e[0] === id && e[1])).toBe(true);
  await page.click('#mode-toggle-btn');
  await context.setOffline(true);
  mock.offline = true;
  await expect(page.locator('canvas.page-canvas[data-has-page-draw="1"]').first()).toBeVisible();
  const live = (await session(page)).live + 1;
  await stroke(page, 0, line(120, 280));
  await expect.poll(async () => (await session(page)).live).toBe(live);
  await expect.poll(async () => (await session(page)).uncommitted).toBe(0);
  await page.close();
  mock.offline = false;
  await context.setOffline(false);
  const revisions = mock.drive.file(id).revisions.length;
  if (holdUpload) mock.inject({ method: 'PATCH', hold: true, times: Infinity });
  before(id);
  const home = await context.newPage();
  await home.goto('/?e2e=1');
  await expect(home.locator('#drive-home')).toBeVisible();
  return { home, id, revisions, live };
}

test('online Home cold start resumes edits left offline without opening the editor', async ({ context, page, mock }) => {
  const { home, id, revisions } = await restartWithOfflineStroke(context, page, mock);
  await expect.poll(() => mock.drive.file(id).revisions.length, { timeout: 60000 }).toBeGreaterThan(revisions);
  await expect.poll(async () => (await cmd(home, 'export.headless.state')).done, { timeout: 30000 }).toContain(id);
  await expect(home.locator('#editor-view')).toBeHidden();
});

test('a full Drive is not sent the same PDF again and again; it goes up once there is room', async ({ context, page, mock }) => {
  let full;
  const { home, id, revisions } = await restartWithOfflineStroke(context, page, mock, false, doc => {
    full = mock.inject({ method: 'PATCH', path: new RegExp(`/upload/drive/v3/files/${doc}$`), status: 403, reason: 'storageQuotaExceeded', times: Infinity });
  });
  await expect.poll(() => full.hits, { timeout: 60_000 }).toBe(1);
  await home.waitForTimeout(25_000);
  expect(full.hits).toBe(1);
  expect(mock.drive.file(id).revisions.length).toBe(revisions);
  mock.clearInjections();
  await context.setOffline(true);
  await expect.poll(async () => (await cmd(home, 'shell.state')).offline).toBe(true);
  await context.setOffline(false);
  await expect.poll(() => mock.drive.file(id).revisions.length, { timeout: 60_000 }).toBeGreaterThan(revisions);
});

test('opening the same file takes the session away from a running Home upload', async ({ context, page, mock }) => {
  const { home, id, live } = await restartWithOfflineStroke(context, page, mock, true);
  const runner = () => cmd(home, 'export.headless.state');
  // Give the editor a chance to open while the outbox still owns this ID.
  try {
    await expect.poll(async () => (await runner()).running && (await session(home)).docId, { timeout: 15000 }).toBe(id);
    await home.locator(`#drive-recents [data-drive-item-id="${id}"]`).click();
    await expect(home.locator('#editor-view')).toBeVisible();
    await expect.poll(async () => (await cmd(home, 'doc.open.state')).log.some(e => e[0] === id && e[1])).toBe(true);
    await expect.poll(async () => (await runner()).running, { timeout: 1500 }).toBe(false);
  } finally {
    mock.clearInjections();
    mock.release();
  }
  await expect.poll(async () => (await cmd(home, 'doc.save_state.state')).phase, { timeout: 30000 }).toBe('saved');
  expect((await session(home)).live).toBe(live);
  await expect(home.locator('canvas.page-canvas[data-has-page-draw="1"]').first()).toBeVisible();
  if (await home.locator('#editor-view.read-only').count()) await home.click('#mode-toggle-btn');
  await stroke(home, 0, line(140, 400));
  await expect.poll(async () => (await session(home)).live).toBe(live + 1);
  await expect.poll(async () => (await cmd(home, 'doc.save_state.state')).phase, { timeout: 30000 }).toBe('saved');
});

test('Android Back closes one layer, returns from nested folders and persists ink before leaving', async ({ context, page, mock, problems }) => {
  await page.addInitScript(() => {
    window.navigationEvents = [];
    window.InhouseNavigation = { postMessage: value => window.navigationEvents.push(value) };
  });
  const back = () => page.evaluate(() => window.InhouseNavigation.onmessage({data:'back'}));
  const events = () => page.evaluate(() => window.navigationEvents);
  await seedSession(context, mock);
  fixtures.library(mock);
  addScene(mock, 'template');
  const id = sceneId('template');
  await page.goto('/?inhouse_app=1&e2e=1');
  await page.click('#home-nav [data-home-tab="files"]');
  await page.click('#drive-folders [data-drive-item-id="lib-folder-school"]');
  await expect.poll(events).toEqual(['enter']);
  await page.click('#drive-view-folders [data-drive-item-id="lib-folder-maths"]');
  await expect(page.locator('.drive-folder-transition')).toHaveCount(0);
  await expect(page.locator('#drive-folder-view-title')).toHaveText('Maths');
  await back();
  await expect(page.locator('.drive-folder-transition')).toHaveCount(0);
  await expect(page.locator('#drive-folder-view-title')).toHaveText('School');
  expect(await events()).toEqual(['enter']);
  await back();
  await expect.poll(events).toEqual(['enter','leave']);
  await expect(page.locator('.drive-folder-transition')).toHaveCount(0);
  const target = '/?inhouse_app=1&e2e=1&drive=' + id;
  await page.goto(target);
  await page.waitForFunction(() => window.__IHN_TEST_API__);
  await expect.poll(async () => (await cmd(page,'doc.open.state')).log.some(e => e[0] === id && e[1])).toBe(true);
  await expect.poll(events).toEqual(['enter']);
  await page.click('#mode-toggle-btn');
  await page.click('.mode-toggle-status');
  await expect(page.locator('.save-debug-backdrop.visible')).toHaveCount(1);
  await back();
  await expect(page.locator('.save-debug-backdrop.visible')).toHaveCount(0);
  await expect(page.locator('#editor-view')).toBeVisible();
  mock.offline = true;
  await context.setOffline(true);
  const count = (await session(page)).live;
  await stroke(page, 0, line(120,260));
  await back();
  await expect(page.locator('#drive-home')).toBeVisible();
  expect(await events()).toEqual(['enter','leave']);
  await page.close();
  mock.offline = false;
  await context.setOffline(false);
  const fresh = await context.newPage();
  await fresh.goto(target);
  await fresh.waitForFunction(() => window.__IHN_TEST_API__);
  await expect.poll(async () => (await session(fresh)).live).toBe(count + 1);
  expect(problems).toEqual([]);
});
