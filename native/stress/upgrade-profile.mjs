// Make an isolated installed-profile fixture. This program only creates a new
// profile. It cannot attach to or export the contents of an existing browser.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import fs from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright';
import { startServer } from '../../tests/v6/server.mjs';
import { addScene, sceneId, seedSession, dumpStorage, restoreStorage } from '../../tests/v6/mock/fixtures.mjs';
import { createMock } from '../../tests/v6/mock/google.mjs';

const root = fileURLToPath(new URL('../../', import.meta.url));
const dir = path.resolve(process.argv[2]);
const padding = Number(process.argv[3] || 12_000);
const sqlite = process.argv[4] === '--sqlite';
assert.ok(process.argv.length <= 5 && (!process.argv[4] || sqlite), 'expected [padding] [--sqlite]');
assert.ok(Number.isInteger(padding) && padding >= 0 && padding <= 100_000);
await fs.mkdir(dir, { mode: 0o700 });
const profile = path.join(dir, 'chromium');
const origin = 'https://localhost';
const installedOrigin = 'https://inhousenotes.com';
const overlay = process.env.IHN_TEST_BUILD || path.join(root, 'build');
await fs.access(path.join(overlay, 'wasm', 'ihn-test.wasm'));
const web = await startServer({ root, overlay });
const mock = createMock();
const scenes = ['inline-images', 'template'];
for (const name of scenes) addScene(mock, name);

async function prepare(context) {
  await mock.install(context);
  await seedSession(context, mock);
  await context.route(url => url.origin === origin, async route => {
    const { pathname, search } = new URL(route.request().url());
    if (pathname === '/empty') return route.fulfill({ contentType: 'text/html', body: '<!doctype html>' });
    const res = await fetch(web.url + pathname + search, { redirect: 'manual' });
    await route.fulfill({ status: res.status, contentType: res.headers.get('content-type'), body: Buffer.from(await res.arrayBuffer()) });
  });
  const page = await context.newPage();
  page.on('pageerror', e => console.error(e.message.slice(0, 100)));
  const cmd = (name, args = []) => page.evaluate(([n, a]) => window.__IHN_TEST_API__.cmd(n, a), [name, args]);
  const cdp = await context.newCDPSession(page);
  async function opened(id) {
    await page.waitForFunction(id => {
      const api = window.__IHN_TEST_API__;
      return api?.ready() && api.cmd('doc.session.state').docId === id &&
        api.cmd('editor.pages.state').rows[0]?.drawn;
    }, id, { timeout: 30_000 }).catch(async error => {
      if (process.env.IHN_STRESS_DEBUG) {
        console.error('open failed', id, page.url(), await page.title());
        for (const n of ['doc.open.state', 'doc.session.state', 'editor.pages.state', 'auth.state', 'shell.state']) {
          try { console.error(n, JSON.stringify(await cmd(n)).slice(0, 240)); } catch {}
        }
      }
      throw error;
    });
  }
  async function open(scene) {
    const id = sceneId(scene);
    assert.ok(await cmd('doc.open.open', { id, name: scene + '.pdf' }));
    await opened(id);
  }
  async function leave() {
    await page.click('#btn-drive-home svg');
    await page.locator('#drive-home').waitFor();
  }
  async function stroke(i) {
    const before = (await cmd('doc.session.state')).live;
    const canvas = page.locator('canvas.page-canvas[data-page="0"]');
    const box = await canvas.boundingBox();
    assert.ok(box?.width > 0);
    const x = box.x + box.width * 0.26;
    const y = Math.max(190, box.y + box.height * 0.2) + i * 44;
    for (let j = 0; j <= 12; j++) {
      const pos = { x: x + j * 9, y: y + 9 * Math.sin(j * 0.9) };
      if (!j) assert.ok(await canvas.evaluate((el, p) => document.elementFromPoint(p.x, p.y) === el, pos));
      await cdp.send('Input.dispatchMouseEvent', {
        ...pos, type: !j ? 'mousePressed' : j === 12 ? 'mouseReleased' : 'mouseMoved',
        button: 'left', buttons: j === 12 ? 0 : 1, pointerType: 'pen', clickCount: 1, force: 0.64
      });
    }
    await page.waitForFunction(n => window.__IHN_TEST_API__.cmd('doc.session.state').live === n,
      before + 1, { timeout: 5000 });
  }
  // Download both real Notes documents before disconnecting. Do not reconnect
  // while either editor has an opportunity to export its new pen strokes.
  await page.goto(origin + '/?drive=' + sceneId(scenes[0]) + '&e2e=1');
  await opened(sceneId(scenes[0]));
  await leave();
  await open(scenes[1]);
  mock.offline = true;
  await context.setOffline(true);
  const documents = [];
  for (const scene of scenes.slice().reverse()) {
    if (documents.length) await open(scene);
    if ((await cmd('editor.view.state')).readOnly) await page.click('#mode-toggle-btn');
    await page.waitForFunction(() => !window.__IHN_TEST_API__.cmd('editor.view.state').readOnly);
    const before = await cmd('doc.session.state');
    assert.equal(before.docId, sceneId(scene));
    for (let i = 0; i < 4; i++) await stroke(i);
    await page.waitForFunction(() => !window.__IHN_TEST_API__.cmd('doc.session.state').uncommitted);
    await leave();
    await page.locator('#drive-home .document-sync-status', { hasText: 'Saved offline' }).first().waitFor();
    await page.waitForFunction(() => !window.__IHN_TEST_API__.cmd('doc.session.state').uncommitted);
    assert.equal(await page.evaluate(() => navigator.onLine), false);
    const { docId, account, name, live, vv, snapshot, missing, pages, failed } = await cmd('doc.session.state');
    assert.equal(docId, before.docId);
    assert.equal(live, before.live + 4);
    assert.equal(failed, false);
    documents.push({ docId, account, name, live, vv, snapshot, missing, pages, added: 4 });
  }
  await page.close();
  await context.setOffline(false);
  const empty = await context.newPage();
  await empty.goto(origin + '/empty');
  const account = documents[0].account;
  const settings = { ihn_a4_cal: '1.125', 'drive-hint-email': account,
    'upgrade-probe': 'Español · 日本語 · ☃' };
  // The test API is deliberately local-only. Transfer the synthetic stores
  // through the project's codec to a second, empty persistent profile at the
  // origin loaded by the installed shell. Do not copy browser credentials.
  const data = await dumpStorage(empty);
  data.sessionStorage = {};
  for (const k of Object.keys(data.localStorage)) {
    if (/token|oauth|session|grant/i.test(k)) delete data.localStorage[k];
  }
  const target = await chromium.launchPersistentContext(profile, {
    args: [sqlite ? '--enable-features=IdbSqliteBackingStore' : '--disable-features=IdbSqliteBackingStore,IdbSqliteOnDiskRollout'],
    executablePath: process.env.IHN_CHROMIUM || undefined, serviceWorkers: 'block'
  });
  let assets;
  try {
    await target.route('**/*', route => route.request().url() === installedOrigin + '/empty'
      ? route.fulfill({ contentType: 'text/html', body: '<!doctype html>' }) : route.abort());
    const destination = target.pages()[0];
    await destination.goto(installedOrigin + '/empty');
    await restoreStorage(destination, data);
    assets = await destination.evaluate(async ({ account, settings, padding }) => {
      // No browser grant, session or refresh token belongs in a signed-APK test.
      for (const k of Object.keys(localStorage)) {
        if (/token|oauth|session|grant/i.test(k)) localStorage.removeItem(k);
      }
      for (const [k,v] of Object.entries(settings)) localStorage.setItem(k,v);
      const result = request => new Promise((ok, no) => {
        request.onsuccess = () => ok(request.result);
        request.onerror = () => no(request.error);
      });
      const db = await result(indexedDB.open('inhouse-notes-v6'));
      const tx = db.transaction(['kv', 'assets'], 'readwrite', { durability: 'strict' });
      const done = new Promise((ok, no) => {
        tx.oncomplete = ok;
        tx.onabort = tx.onerror = () => no(tx.error);
      });
      const kv = tx.objectStore('kv');
      kv.put({ retentionDays: 37 }, [account, 'preferences']);
      // These keys force multiple committed import batches for the kill case.
      for (let i = 0; i < padding; i++) kv.put('fixture-' + i, [account, 'ihn-upgrade-' + i]);
      const store = tx.objectStore('assets');
      const [keys, rows] = await Promise.all([result(store.getAllKeys()), result(store.getAll())]);
      await done;
      db.close();
      const images = [];
      for (const [i, row] of rows.entries()) {
        if (!row.blob || !row.mime?.startsWith('image/')) continue;
        const bytes = new Uint8Array(await row.blob.arrayBuffer());
        const sum = new Uint8Array(await crypto.subtle.digest('SHA-256', bytes));
        images.push({ key: keys[i], size: bytes.length, mime: row.mime,
          sha256: Array.from(sum, b => b.toString(16).padStart(2, '0')).join('') });
      }
      return images;
    }, { account, settings, padding });
  } finally { await target.close(); }
  assert.ok(assets.length >= 2, 'two distinct images required');
  assert.equal(new Set(assets.map(a => a.sha256)).size, assets.length);
  for (const a of assets) assert.equal(a.sha256, a.key);
  return { chromium: context.browser().version(), origin: installedOrigin, settings, documents, assets, padding };
}

try {
  const browser = await chromium.launch({ executablePath: process.env.IHN_CHROMIUM || undefined });
  const context = await browser.newContext({ serviceWorkers: 'block', viewport: { width: 1280, height: 800 } });
  let expected;
  try { expected = await prepare(context); }
  finally { await browser.close(); }
  for (const sub of ['IndexedDB', 'Local Storage']) {
    await fs.cp(path.join(profile, 'Default', sub), path.join(dir, 'app_webview/Default', sub), { recursive: true });
  }
  const bucket = 'https_inhousenotes.com_0' + (sqlite ? '' : '.indexeddb.leveldb');
  const data = await fs.readdir(path.join(dir, 'app_webview/Default/IndexedDB', bucket));
  assert.ok(data.length, 'requested IndexedDB backend did not produce any files');
  const bytes = JSON.stringify(expected, null, 2) + '\n';
  await fs.writeFile(path.join(dir, 'expected.json'), bytes, { flag: 'wx', mode: 0o600 });
  console.log(JSON.stringify({ documents: expected.documents.length, strokes: expected.documents.reduce((n,d) => n + d.added, 0),
    images: expected.assets.length, padding, reference: createHash('sha256').update(bytes).digest('hex') }));
} finally { await web.close(); }
