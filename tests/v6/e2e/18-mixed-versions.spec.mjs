// 18-mixed-versions: every phone and every tab updates at its own pace, so the last release and this one edit the same
// document at the same time. IHN_OLD_ROOT is a checkout of the last release with its build/; without it these tests
// are skipped. The strokes are counted by a fresh device that sees nothing but Drive's PDF.
//   IHN_OLD_ROOT=../release npx playwright test 18-mixed-versions
import fs from 'node:fs';
import path from 'node:path';
import { test, expect, seedSession, addScene, sceneId, ANA } from '../mock/fixtures.mjs';

const OLD = process.env.IHN_OLD_ROOT && path.resolve(process.env.IHN_OLD_ROOT);
test.skip(!OLD, 'IHN_OLD_ROOT is not set');
test.use({ serviceWorkers: 'block', viewport: { width: 1280, height: 800 } });
test.describe.configure({ timeout: 240_000 });

const TYPES = { '.html': 'text/html', '.js': 'text/javascript', '.mjs': 'text/javascript', '.css': 'text/css', '.json': 'application/json', '.svg': 'image/svg+xml', '.wasm': 'application/wasm', '.png': 'image/png', '.ttf': 'font/ttf' };
const cmd = (page, name, args) => page.evaluate(([n, a]) => window.__IHN_TEST_API__.cmd(n, a), [name, args]);
const session = page => cmd(page, 'doc.session.state');
const live = async page => (await session(page)).live;
const saved = page => page.evaluate(() => document.getElementById('save-indicator').classList.contains('saved'));
const versionOf = page => page.evaluate(() => document.getElementById('inhouse-app-version').textContent.match(/'([^']+)'/)[1]);

async function device(browser, mock) {
  const context = await browser.newContext({ serviceWorkers: 'block', viewport: { width: 1280, height: 800 } });
  await mock.install(context);
  await seedSession(context, mock, ANA);
  // Relay only: Drive is what the two versions have in common.
  await context.addInitScript(() => { const Native = window.RTCPeerConnection; window.RTCPeerConnection = class extends Native { constructor(c) { super({ ...c, iceTransportPolicy: 'relay' }); } }; });
  return context;
}
/** Opens `id` in a tab of the last release (`old`) or of this one. Both have the same origin, so the same storage. */
async function open(context, id, old, { edit = true } = {}) {
  const page = await context.newPage();
  if (old) {
    await page.route(url => url.hostname === '127.0.0.1', async route => {
      let name = decodeURIComponent(new URL(route.request().url()).pathname);
      if (name.endsWith('/')) name += 'index.html';
      const file = [path.join(OLD, 'build', name), path.join(OLD, name)].find(f => f.startsWith(OLD + path.sep) && fs.existsSync(f));
      if (!file) return route.fulfill({ status: 404, body: '' });
      return route.fulfill({ body: fs.readFileSync(file), contentType: TYPES[path.extname(file)] || 'application/octet-stream' });
    });
  }
  await page.goto(`/?drive=${id}&e2e=1`);
  await page.waitForFunction(() => window.__IHN_TEST_API__);
  await expect.poll(async () => (await cmd(page, 'doc.open.state')).log.some(e => e[0] === id && e[1]), { timeout: 30_000 }).toBe(true);
  if (edit) await page.click('#mode-toggle-btn');
  return page;
}
async function stroke(page) {
  const before = await live(page);
  await cmd(page, 'doc.session.stroke');
  await expect.poll(async () => { const s = await session(page); return s.live > before && s.uncommitted === 0; }).toBe(true);
}
const green = (page, timeout = 60_000) => expect.poll(() => saved(page), { timeout }).toBe(true);
/** What a new device reads from Drive's current PDF alone, with this release and with the last one. */
async function inDrive(browser, mock, id) {
  const counts = [];
  for (const old of [false, true]) {
    const copy = `${id}-copy-${Math.random().toString(36).slice(2, 8)}`;
    mock.drive.addFile({ id: copy, name: 'copy.pdf', owner: ANA, data: mock.drive.content(id) });
    const context = await device(browser, mock), page = await open(context, copy, old, { edit: false });
    await expect.poll(async () => !(await cmd(page, 'doc.open.state')).running).toBe(true);
    counts.push(await live(page));
    await context.close();
  }
  return counts;
}
async function start(mock) {
  addScene(mock, 'template');
  return sceneId('template');
}

test('two devices, one on the last release, write at the same time', async ({ browser, mock }) => {
  const id = await start(mock);
  const a = await device(browser, mock), b = await device(browser, mock);
  const older = await open(a, id, true), newer = await open(b, id, false);
  expect(await versionOf(older)).not.toBe(await versionOf(newer));
  const base = await live(older);
  for (let i = 0; i < 4; i++) await Promise.all([stroke(older), stroke(newer)]);
  for (const page of [older, newer]) await expect.poll(() => live(page), { timeout: 60_000 }).toBe(base + 8);
  await Promise.all([green(older, 120_000), green(newer, 120_000)]);
  expect(await inDrive(browser, mock, id)).toEqual([base + 8, base + 8]);
  await a.close(); await b.close();
});

for (const offlineOld of [true, false]) {
  test(`strokes that the ${offlineOld ? 'last' : 'new'} release wrote offline join a newer PDF of the other one`, async ({ browser, mock }) => {
    const id = await start(mock);
    const a = await device(browser, mock), b = await device(browser, mock);
    const away = await open(a, id, offlineOld);
    const base = await live(away);
    await stroke(away);
    await green(away);
    await a.setOffline(true);
    for (let i = 0; i < 3; i++) await stroke(away);
    const there = await open(b, id, !offlineOld);
    await stroke(there);
    await green(there, 150_000);
    await a.setOffline(false);
    for (const page of [away, there]) await expect.poll(() => live(page), { timeout: 90_000 }).toBe(base + 5);
    await Promise.all([green(away, 150_000), green(there, 150_000)]);
    expect(await inDrive(browser, mock, id)).toEqual([base + 5, base + 5]);
    await a.close(); await b.close();
  });
}

test('two tabs of one browser, one still on the last release', async ({ browser, mock }) => {
  const id = await start(mock);
  const context = await device(browser, mock);
  const older = await open(context, id, true), newer = await open(context, id, false);
  const base = await live(older);
  for (let i = 0; i < 3; i++) { await stroke(older); await stroke(newer); }
  for (const page of [older, newer]) await expect.poll(() => live(page), { timeout: 60_000 }).toBe(base + 6);
  // The tab of the last release goes away; the other one finishes for both.
  await older.close();
  await stroke(newer);
  await green(newer, 150_000);
  expect(await inDrive(browser, mock, id)).toEqual([base + 7, base + 7]);
  await context.close();
});

for (const from of ['the last release', 'this release']) {
  test(`unsent strokes of ${from} are kept and sent by the other version`, async ({ browser, mock }) => {
    const id = await start(mock), old = from === 'the last release';
    const context = await device(browser, mock);
    let page = await open(context, id, old);
    const base = await live(page);
    await stroke(page);
    await green(page);
    await context.setOffline(true);
    for (let i = 0; i < 3; i++) await stroke(page);
    await page.close();
    await context.setOffline(false);
    page = await open(context, id, !old);
    await expect.poll(() => live(page), { timeout: 30_000 }).toBe(base + 4);
    await stroke(page);
    await green(page, 150_000);
    expect(await inDrive(browser, mock, id)).toEqual([base + 5, base + 5]);
    await context.close();
  });
}
