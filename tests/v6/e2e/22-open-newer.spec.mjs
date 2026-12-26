// 22-open-newer: a device that has an old copy of a document opens it while Drive already holds a newer one. How long
// the old copy stays on screen, whatever goes wrong with the first questions to Drive.
import { test, expect, seedSession, addScene, sceneId, ANA } from '../mock/fixtures.mjs';

test.use({ serviceWorkers: 'block', viewport: { width: 1280, height: 800 } });
test.describe.configure({ timeout: 240_000 });

const cmd = (page, name, args) => page.evaluate(([n, a]) => window.__IHN_TEST_API__.cmd(n, a), [name, args]);
const session = page => cmd(page, 'doc.session.state');
const saved = page => page.evaluate(() => document.getElementById('save-indicator').classList.contains('saved'));
const DRIVE = /googleapis\.com\/(upload\/)?drive\//, META = id => new RegExp(`drive/v3/files/${id}\\?fields=`), RELAY = /drive\/v3\/files\/(?!scene)[^?]+\?alt=media/;

async function device(browser, mock) {
  const context = await browser.newContext({ serviceWorkers: 'block', viewport: { width: 1280, height: 800 } });
  await mock.install(context);
  await seedSession(context, mock, ANA);
  await context.addInitScript(() => { const Native = window.RTCPeerConnection; window.RTCPeerConnection = class extends Native { constructor(c) { super({ ...c, iceTransportPolicy: 'relay' }); } }; });
  return context;
}
async function open(context, id) {
  const page = await context.newPage();
  await page.goto(`/?drive=${id}&e2e=1`);
  await page.waitForFunction(() => window.__IHN_TEST_API__);
  await expect.poll(async () => (await cmd(page, 'doc.open.state')).log.some(e => e[0] === id && e[1]), { timeout: 30_000, intervals: [50] }).toBe(true);
  return page;
}
async function write(page, n) {
  for (let i = 0; i < n; i++) {
    const live = (await session(page)).live;
    await cmd(page, 'doc.session.stroke');
    await expect.poll(async () => { const s = await session(page); return s.live > live && s.uncommitted === 0; }).toBe(true);
  }
  await expect.poll(() => saved(page), { timeout: 60_000 }).toBe(true);
}
/** B has seen the document; then A writes three strokes, they are in Drive (green) and A is gone. */
async function behind(browser, mock) {
  addScene(mock, 'template');
  const id = sceneId('template'), b = await device(browser, mock);
  let page = await open(b, id);
  await expect.poll(async () => (await cmd(page, 'doc.open.state')).running).toBe(false);
  await page.waitForTimeout(500);
  await page.close();
  const a = await device(browser, mock), pa = await open(a, id);
  await pa.click('#mode-toggle-btn');
  await write(pa, 3);
  const live = (await session(pa)).live;
  await a.close();
  return { b, id, live };
}
async function fresh(page, live, from) {
  await expect.poll(async () => (await session(page)).live, { timeout: 120_000, intervals: [50] }).toBe(live);
  return Date.now() - from;
}
const LIMIT = 6000;
async function case_(browser, mock, name, prepare, limit = LIMIT, before) {
  const { b, id, live } = await behind(browser, mock);
  await before?.(b);
  // As from a card of Home.
  const page = await b.newPage();
  await page.goto('/?e2e=1', { waitUntil: 'commit' });
  await page.waitForFunction(() => window.__IHN_TEST_API__);
  await page.waitForTimeout(300);
  await prepare?.(b, id);
  const from = Date.now();
  await cmd(page, 'doc.open.open', { id, name: 'template.pdf' });
  await expect.poll(async () => (await cmd(page, 'doc.open.state')).log.some(e => e[0] === id && e[1]), { timeout: 30_000, intervals: [20] }).toBe(true);
  const shown = Date.now() - from;
  const ms = await fresh(page, live, from);
  console.log(`${name}: old copy at ${shown} ms, new one at ${ms} ms`);
  await b.close();
  expect(ms - shown, name).toBeLessThan(limit);
}
/** The first `n` requests that match fail. */
const failing = (context, url, n, status = 0) => { let left = n; return context.route(url, r => left-- > 0 ? (status ? r.fulfill({ status, body: '{}' }) : r.abort()) : r.fallback()); };

test('nothing goes wrong', ({ browser, mock }) => case_(browser, mock, 'plain'));
test('the first question about the file fails', ({ browser, mock }) => case_(browser, mock, 'meta fails once', (b, id) => failing(b, META(id), 1)));
test('the first two questions fail', ({ browser, mock }) => case_(browser, mock, 'meta fails twice', (b, id) => failing(b, META(id), 2)));
test('the first three questions get a 503', ({ browser, mock }) => case_(browser, mock, 'meta 503 x3', (b, id) => failing(b, META(id), 3, 503)));
test('the first answer takes nine seconds', ({ browser, mock }) => case_(browser, mock, 'slow meta', (b, id) => { let first = 2; return b.route(META(id), async r => { if (first-- > 0) await new Promise(f => setTimeout(f, 9000)); await r.fallback().catch(() => {}); }); }, 12_000));
test('the download of the PDF fails once', ({ browser, mock }) => case_(browser, mock, 'pdf fails once', (b, id) => failing(b, new RegExp(`files/${id}\\?alt=media`), 1)));
const expired = b => b.addInitScript(() => {
  const t = JSON.parse(localStorage.getItem('drive-token-v1') || 'null');
  if (!t || sessionStorage.expired) return;
  sessionStorage.expired = 1;
  localStorage.setItem('drive-token-v1', JSON.stringify({ ...t, expiry: Date.now() - 1000 }));
});
test('the sign-in expired', ({ browser, mock }) => case_(browser, mock, 'expired token', null, LIMIT, expired));
test('the sign-in expired and Google\'s script is slow', ({ browser, mock }) => case_(browser, mock, 'expired token, slow gsi', null, 9000, async b => {
  await expired(b);
  await b.route(/accounts\.google\.com\/gsi\/client/, async r => { await new Promise(f => setTimeout(f, 3000)); await r.fallback(); });
}));
test('the files of the other device cannot be read', ({ browser, mock }) => case_(browser, mock, 'relay unreadable', b => b.route(RELAY, r => r.fulfill({ status: 404, body: '{}' }))));
test('a sleeping network: every first answer of Drive takes five seconds', ({ browser, mock }) => case_(browser, mock, 'all slow 5 s', b => { const t0 = Date.now(); return b.route(DRIVE, async r => { if (Date.now() - t0 < 25_000) await new Promise(f => setTimeout(f, 5000)); await r.fallback().catch(() => {}); }); }, 20_000));
test('back to a tab that was hidden', async ({ browser, mock }) => {
  addScene(mock, 'template');
  const id = sceneId('template'), b = await device(browser, mock), page = await open(b, id);
  await expect.poll(async () => (await cmd(page, 'doc.open.state')).running).toBe(false);
  const hide = on => page.evaluate(h => { Object.defineProperty(document, 'visibilityState', { configurable: true, get: () => h ? 'hidden' : 'visible' }); Object.defineProperty(document, 'hidden', { configurable: true, get: () => h }); document.dispatchEvent(new Event('visibilitychange')); }, on);
  await hide(true);
  const a = await device(browser, mock), pa = await open(a, id);
  await pa.click('#mode-toggle-btn');
  await write(pa, 3);
  const live = (await session(pa)).live;
  await a.close();
  await page.waitForTimeout(1000);
  // The connection is not back at once either.
  await failing(b, META(id), 1);
  const from = Date.now();
  await hide(false);
  const took = await fresh(page, live, from);
  console.log(`hidden: new one at ${took} ms`);
  await b.close();
  expect(took).toBeLessThan(LIMIT);
});
test('a connection that died while the computer slept', async ({ browser, mock }) => {
  addScene(mock, 'template');
  const id = sceneId('template'), b = await device(browser, mock), page = await open(b, id);
  await expect.poll(async () => (await cmd(page, 'doc.open.state')).running).toBe(false);
  // The window stays in sight, nothing tells the page that anything happened: its next poll never gets an answer.
  let dead = true;
  await b.route(META(id), r => { if (!dead) return r.fallback(); });
  const a = await device(browser, mock), pa = await open(a, id);
  await pa.click('#mode-toggle-btn');
  await write(pa, 3);
  const live = (await session(pa)).live;
  await a.close();
  await page.waitForTimeout(3000);
  dead = false;
  const from = Date.now();
  await page.evaluate(() => window.dispatchEvent(new Event('focus')));
  const took = await fresh(page, live, from);
  console.log(`focus after a dead connection: new one at ${took} ms`);
  await b.close();
  expect(took).toBeLessThan(LIMIT);
});
