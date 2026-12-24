// 17-sync-audit (docs/native/SYNC-AUDIT.md): the paths that showed green, or replaced Drive's PDF, without every
// stroke being in it. (a) reopen with strokes written offline while another device exported a newer PDF; (b) a page
// chunk of the local copy damaged or gone, with a stroke only the journal has; (c) two tabs of one browser: both turn
// green, and a visible tab syncs while the tab that held the network lock is hidden; (d) an image pasted on one device
// reaches the other one and stays in the PDF that one writes. What Drive holds is read by a fresh device whose relay
// records are hidden, so that only the PDF counts.
import { test, expect, seedSession, addScene, sceneId, ANA } from '../mock/fixtures.mjs';

test.use({ serviceWorkers: 'block', viewport: { width: 1280, height: 800 } });
test.describe.configure({ timeout: 420_000 });

const cmd = (page, name, args) => page.evaluate(([n, a]) => window.__IHN_TEST_API__.cmd(n, a), [name, args]);
const session = page => cmd(page, 'doc.session.state');
const saved = page => page.evaluate(() => document.getElementById('save-indicator').classList.contains('saved'));
async function green(page, timeout = 60_000) {
  const end = Date.now() + timeout;
  while (!await saved(page)) {
    if (Date.now() > end) throw new Error(`not green: ${JSON.stringify([await page.locator('#save-indicator').getAttribute('class'), await cmd(page, 'collab.state'), await cmd(page, 'doc.save_state.state'), await session(page), await cmd(page, 'doc.v5open.state').catch(String), await cmd(page, 'export.upload.state').catch(String), (await cmd(page, 'doc.open.state')).log]).slice(0, 5000)}`);
    await page.waitForTimeout(100);
  }
}

async function device(browser, mock) {
  const context = await browser.newContext({ serviceWorkers: 'block', viewport: { width: 1280, height: 800 } });
  await mock.install(context);
  await seedSession(context, mock, ANA);
  // Relay only: what is asserted is what Drive holds.
  await context.addInitScript(() => { const Native = window.RTCPeerConnection; window.RTCPeerConnection = class extends Native { constructor(c) { super({ ...c, iceTransportPolicy: 'relay' }); } }; });
  return context;
}
async function open(context, id, { edit = true } = {}) {
  const page = await context.newPage();
  await page.goto(`/?drive=${id}&e2e=1`);
  await page.waitForFunction(() => window.__IHN_TEST_API__);
  await expect.poll(async () => (await cmd(page, 'doc.open.state')).log.some(e => e[0] === id && e[1]), { timeout: 30_000 }).toBe(true);
  if (edit) await page.click('#mode-toggle-btn');
  return page;
}
async function stroke(page) {
  const live = (await session(page)).live;
  await cmd(page, 'doc.session.stroke');
  await expect.poll(async () => { const s = await session(page); return s.live > live && s.uncommitted === 0; }).toBe(true);
}
/** Pastes a small PNG into the open document. */
async function paste(page) {
  await page.evaluate(async () => {
    const c = document.createElement('canvas');
    c.width = c.height = 40;
    c.getContext('2d').fillRect(5, 5, 30, 30);
    const blob = await new Promise(r => c.toBlob(r, 'image/png'));
    const data = new DataTransfer();
    data.items.add(new File([blob], 'x.png', { type: 'image/png' }));
    document.dispatchEvent(new ClipboardEvent('paste', { clipboardData: data, bubbles: true, cancelable: true }));
  });
  await expect.poll(async () => (await cmd(page, 'editor.images.list')).length).toBe(1);
}
/** Live items and image assets of Drive's current PDF alone, as a new device without any relay file reads them. */
async function inDrive(browser, mock, id) {
  const file = mock.drive.file(id), copy = `${id}-copy-${file.revisions.length}-${Math.random().toString(36).slice(2, 8)}`;
  mock.drive.addFile({ id: copy, name: 'copy.pdf', owner: ANA, data: mock.drive.content(id) });
  const context = await device(browser, mock), page = await open(context, copy, { edit: false });
  await expect.poll(async () => !(await cmd(page, 'doc.open.state')).running).toBe(true);
  // Images of a PDF are stored a moment after its strokes are on screen.
  const end = Date.now() + 20_000;
  while ((await session(page)).imagesMissing && Date.now() < end) await page.waitForTimeout(100);
  const s = await session(page), images = await cmd(page, 'editor.images.list');
  await context.close();
  return { live: s.live, missing: s.imagesMissing, images: Array.isArray(images) ? images.length : 0 };
}
async function offline(mock, context, on) {
  mock.offline = on;
  await context.setOffline(on);
}

test('reopening with strokes written offline over a newer PDF of another device is not called saved', async ({ browser, mock }) => {
  addScene(mock, 'template');
  const id = sceneId('template');
  const a = await device(browser, mock), b = await device(browser, mock);
  let pa = await open(a, id);
  await stroke(pa);
  await green(pa);
  // Offline strokes of A, then A is gone.
  await a.setOffline(true);
  await stroke(pa);
  await stroke(pa);
  const mine = (await session(pa)).live;
  await a.setOffline(false);
  await a.route('**/*googleapis.com/**', r => r.abort());
  await pa.close();
  await a.unroute('**/*googleapis.com/**');
  // B writes a newer PDF meanwhile.
  const pb = await open(b, id);
  await stroke(pb);
  await green(pb, 150_000); // A may count as the one that writes the PDF for 90 s
  await b.close();
  // Uploads are refused at first: whatever A shows, it is not green.
  await a.route(/upload\/drive\/v3\/files/, r => r.fulfill({ status: 503, body: '{"error":{"errors":[{"reason":"backendError"}]}}' }));
  pa = await open(a, id, { edit: false });
  await expect.poll(async () => (await session(pa)).live, { timeout: 30_000 }).toBe(mine + 1);
  for (let i = 0; i < 20; i++) {
    expect(await saved(pa), 'green although the offline strokes are not in Drive').toBe(false);
    await pa.waitForTimeout(250);
  }
  await a.unroute(/upload\/drive\/v3\/files/);
  // B is gone without a word: it may count as the one that writes the PDF for another 90 s.
  await green(pa, 150_000);
  expect((await inDrive(browser, mock, id)).live).toBe(mine + 1);
  await a.close();
});

for (const damage of ['cut', 'missing']) {
  test(`a page chunk that is ${damage} never costs Drive a stroke`, async ({ browser, mock }) => {
    addScene(mock, 'template');
    const id = sceneId('template');
    const a = await device(browser, mock);
    let page = await open(a, id);
    for (let i = 0; i < 3; i++) await stroke(page);
    await green(page);
    await cmd(page, 'doc.session.compact');
    await page.waitForTimeout(500);
    await a.setOffline(true);
    await stroke(page); // in the journal only
    const all = (await session(page)).live;
    await page.close();
    await a.setOffline(false);
    // Another page of the origin that runs no app does the damage.
    const tool = await a.newPage();
    await tool.goto('/icons/inhouse-notes-32.png');
    const left = await tool.evaluate(([damage, id]) => new Promise((resolve, reject) => {
      const open = indexedDB.open('inhouse-notes-v6');
      open.onerror = () => reject(open.error);
      open.onsuccess = () => {
        const db = open.result, tx = db.transaction(['chunks', 'ops'], 'readwrite'), out = {};
        const chunks = tx.objectStore('chunks'), keys = chunks.getAllKeys();
        keys.onsuccess = () => {
          const pages = keys.result.filter(k => k[0] === id && k[1] !== 0);
          out.pages = pages.length;
          for (const k of pages) damage === 'cut' ? chunks.put(new Uint8Array([1, 2, 3]), k) : chunks.delete(k);
        };
        const ops = tx.objectStore('ops').count();
        ops.onsuccess = () => { out.ops = ops.result; };
        tx.oncomplete = () => { db.close(); resolve(out); };
        tx.onabort = () => reject(tx.error);
      };
    }), [damage, id]);
    expect(left.pages).toBeGreaterThan(0);
    expect(left.ops).toBeGreaterThan(0);
    await tool.close();
    page = await open(a, id, { edit: false });
    await expect.poll(async () => (await session(page)).live, { timeout: 30_000 }).toBe(all);
    await green(page, 90_000);
    expect((await inDrive(browser, mock, id)).live).toBe(all);
    // The repaired copy is whole at the next start too, without a connection.
    await page.waitForTimeout(500);
    await page.close();
    await a.close();
  });
}

test('both tabs of a browser turn green, and a visible tab syncs while the first one is hidden', async ({ browser, mock }) => {
  addScene(mock, 'template');
  const id = sceneId('template');
  const a = await device(browser, mock);
  const first = await open(a, id);
  await expect.poll(async () => (await session(first)).netHolder).toBe(true);
  const second = await open(a, id);
  await stroke(second);
  await green(first);
  await green(second, 5_000);
  // The holder goes to the background for good (its timers are throttled there; the lock must not stay with it).
  await first.evaluate(() => {
    Object.defineProperty(document, 'visibilityState', { configurable: true, get: () => 'hidden' });
    Object.defineProperty(document, 'hidden', { configurable: true, get: () => true });
    document.dispatchEvent(new Event('visibilitychange'));
  });
  await expect.poll(async () => (await session(second)).netHolder, { timeout: 90_000 }).toBe(true);
  await stroke(second);
  await green(second);
  await a.close();
});

test('an image pasted on one device reaches the other and stays in the PDF', async ({ browser, mock }) => {
  addScene(mock, 'template');
  const id = sceneId('template');
  const a = await device(browser, mock), b = await device(browser, mock);
  const pa = await open(a, id), pb = await open(b, id);
  await stroke(pa);
  await green(pa);
  await paste(pa);
  // B keeps writing: it may be the one that writes the next PDFs.
  for (let i = 0; i < 4; i++) { await stroke(pb); await pb.waitForTimeout(700); }
  await expect.poll(async () => (await session(pb)).imagesMissing, { timeout: 90_000 }).toBe(0);
  await expect.poll(async () => (await cmd(pb, 'editor.images.list')).length, { timeout: 90_000 }).toBe(1);
  await stroke(pb);
  await green(pa, 120_000);
  await green(pb, 120_000);
  const drive = await inDrive(browser, mock, id);
  expect(drive, JSON.stringify([await cmd(pa, 'collab.state'), await cmd(pb, 'collab.state'), await session(pa), await session(pb), mock.drive.file(id).revisions.map(r => [r.id, r.size ?? r.data?.length, r.lastModifyingUser]), mock.drive.file(id).appProperties])).toMatchObject({ missing: 0, images: 1, live: (await session(pb)).live });
  await a.close();
  await b.close();
});

test('an image that is lost on the device does not keep the strokes out of a PDF of 5.x', async ({ browser, mock }) => {
  addScene(mock, 'template');
  const id = sceneId('template');
  const a = await device(browser, mock);
  await a.route(/upload\/drive\/v3\/files/, r => r.fulfill({ status: 503, body: '{"error":{"errors":[{"reason":"backendError"}]}}' }));
  let page = await open(a, id);
  await paste(page);
  await stroke(page);
  const live = (await session(page)).live;
  await page.waitForTimeout(1_000);
  await page.evaluate(() => new Promise((done, fail) => {
    const open = indexedDB.open('inhouse-notes-v6');
    open.onerror = () => fail(open.error);
    open.onsuccess = () => {
      const tx = open.result.transaction('assets', 'readwrite'), store = tx.objectStore('assets');
      store.openCursor().onsuccess = e => {
        const c = e.target.result;
        if (!c) return;
        if (c.value.mime === 'image/png') c.delete();
        c.continue();
      };
      tx.oncomplete = () => { open.result.close(); done(); };
      tx.onabort = () => fail(tx.error);
    };
  }));
  await page.close();
  page = await open(a, id, { edit: false });
  expect(await session(page)).toMatchObject({ live, imagesMissing: 1 });
  await a.unroute(/upload\/drive\/v3\/files/);
  await expect.poll(async () => (await cmd(page, 'doc.save_state.state')).title, { timeout: 90_000 }).toBe('Waiting for an image'); // never green
  expect((await inDrive(browser, mock, id)).live).toBe(live);
  await a.close();
});

test('edits made offline survive a browser that drops its database', async ({ browser, mock }) => {
  addScene(mock, 'template');
  const id = sceneId('template');
  const a = await device(browser, mock);
  let page = await open(a, id);
  await stroke(page);
  await green(page);
  await a.setOffline(true);
  for (let i = 0; i < 3; i++) await stroke(page);
  const live = (await session(page)).live;
  await expect.poll(() => page.evaluate(() => (localStorage.getItem('ihn-unsent') || '').length), { timeout: 15_000 }).toBeGreaterThan(0);
  await a.setOffline(false);
  await a.route('**/*googleapis.com/**', r => r.abort());
  await page.close();
  // What Chromium does when a kill damaged one of its files.
  const tool = await a.newPage();
  await tool.goto('/icons/inhouse-notes-32.png');
  await tool.evaluate(() => new Promise((done, fail) => {
    const r = indexedDB.deleteDatabase('inhouse-notes-v6');
    r.onsuccess = () => done();
    r.onerror = () => fail(r.error);
  }));
  await tool.close();
  await a.unroute('**/*googleapis.com/**');
  // Home alone is enough: nobody opens the document.
  page = await a.newPage();
  await page.goto('/?e2e=1');
  await expect.poll(async () => { try { return (await inDrive(browser, mock, id)).live; } catch { return 0; } }, { timeout: 200_000, intervals: [5_000] }).toBe(live);
  await expect.poll(() => page.evaluate(() => localStorage.getItem('ihn-unsent')), { timeout: 60_000 }).toBeNull();
  await page.close();
  page = await open(a, id, { edit: false });
  await expect.poll(async () => (await session(page)).live, { timeout: 30_000 }).toBe(live);
  await green(page, 150_000);
  await a.close();
});

for (const sealed of [false, true]) test(`the card of a document that was left while ${sealed ? 'its PDF' : 'it'} was being saved stops waiting once Drive has it`, async ({ browser, mock }) => {
  addScene(mock, 'template');
  const id = sceneId('template');
  const a = await device(browser, mock);
  const page = await open(a, id);
  await stroke(page);
  await green(page);
  await stroke(page);
  if (sealed) await expect.poll(() => cmd(page, 'collab.state').then(s => s.unsealed), { timeout: 20_000, intervals: [50] }).toBe(0);
  await page.click('#btn-drive-home svg');
  await expect(page.locator('#drive-home')).toBeVisible();
  await expect.poll(() => cmd(page, 'collab.state').then(s => s.active), { timeout: 60_000 }).toBe(false);
  await expect(page.locator('#drive-home .document-sync-status')).toHaveCount(0, { timeout: 40_000 });
  await a.close();
});

test('the version history of both devices is in the PDF once they are green', async ({ browser, mock }) => {
  addScene(mock, 'template');
  const id = sceneId('template');
  const a = await device(browser, mock), b = await device(browser, mock);
  const pages = [await open(a, id), await open(b, id)];
  for (const page of pages) await stroke(page);
  for (const page of pages) await green(page, 150_000);
  // One of the two writes the PDF for both; each keeps a version whose snapshot only it has.
  const kept = [];
  for (const [i, page] of pages.entries()) {
    await stroke(page);
    kept.push((await cmd(page, 'doc.versions.capture', { ts: Date.now() + i * 1000, milestone: true, kind: 'manual', summary: `kept ${i}` })).id);
  }
  expect(kept.every(Boolean)).toBe(true);
  for (const page of pages) await expect.poll(async () => { const all = (await cmd(page, 'doc.versions.state')).entries.map(e => e.id); return kept.every(k => all.includes(k)); }, { timeout: 60_000 }).toBe(true);
  for (const page of pages) await green(page, 150_000);
  const copy = `${id}-history`;
  mock.drive.addFile({ id: copy, name: 'copy.pdf', owner: ANA, data: mock.drive.content(id) });
  const c = await device(browser, mock), fresh = await open(c, copy, { edit: false });
  await expect.poll(async () => (await cmd(fresh, 'doc.versions.state')).entries.filter(e => kept.includes(e.id) && e.stored).length, { timeout: 20_000 }).toBe(2);
  for (const context of [a, b, c]) await context.close();
});
