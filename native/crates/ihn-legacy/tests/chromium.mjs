// Real browser fixture, never takes an existing profile as input. All HTTPS
// requests are intercepted. The application sees only tests/v6's mock Drive.
import assert from 'node:assert/strict';
import fs from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright';
import { startServer } from '../../../../tests/v6/server.mjs';
import { addScene, sceneId, seedSession } from '../../../../tests/v6/mock/fixtures.mjs';
import { createMock } from '../../../../tests/v6/mock/google.mjs';

const root = fileURLToPath(new URL('../../../../', import.meta.url));
const dir = path.resolve(process.argv[2]);
const overlay = process.env.IHN_TEST_BUILD || path.join(root, 'build');
const profile = path.join(dir, 'profile');
const sqlite = process.argv[3] === '--sqlite';
const shell = 'https://localhost', app = 'https://inhousenotes.com';
const source = await fs.readFile(path.join(root, 'host/idb.js'), 'utf8');
const encoder = source.slice(source.indexOf('const VIEWS ='), source.indexOf('const isObject ='));
assert.ok(encoder.includes('class Enc'));
await fs.access(path.join(overlay, 'wasm', 'ihn-test.wasm'));
await fs.mkdir(profile, { mode: 0o700 }); // no recursive or pre-existing directory
const server = await startServer({ root, overlay });

async function browser() {
  const context = await chromium.launchPersistentContext(profile, {
    executablePath: process.env.IHN_CHROMIUM || undefined,
    args: [sqlite ? '--enable-features=IdbSqliteBackingStore' : '--disable-features=IdbSqliteBackingStore,IdbSqliteOnDiskRollout'],
    serviceWorkers: 'block', viewport: { width: 1280, height: 800 }
  });
  const mock = createMock();
  addScene(mock, 'template');
  await mock.install(context);
  await context.route(url => url.origin === shell || url.origin === app, async route => {
    const { pathname, search } = new URL(route.request().url());
    if (pathname === '/empty') return route.fulfill({ contentType: 'text/html', body: '<!doctype html>' });
    const res = await fetch(server.url + pathname + search);
    await route.fulfill({ status: res.status, contentType: res.headers.get('content-type'), body: Buffer.from(await res.arrayBuffer()) });
  });
  return { context, mock };
}

async function offlineEdit(context, mock) {
  await seedSession(context, mock);
  const page = context.pages()[0];
  const id = sceneId('template');
  await page.goto(shell + '/?drive=' + id + '&e2e=1');
  await page.waitForFunction(id => window.__IHN_TEST_API__?.cmd('doc.open.state').log.some(e => e[0] === id && e[1]), id);
  await page.click('#mode-toggle-btn');
  await page.waitForFunction(() => !window.__IHN_TEST_API__.cmd('editor.view.state').readOnly);
  const cdp = await context.newCDPSession(page);
  async function stroke(index, y) {
    const selector = 'canvas.page-canvas[data-page="' + index + '"]';
    // The Rust viewport applies a transform. DOM scrollIntoView can move
    // an ancestor while the editor still considers this page offscreen.
    const canvas = page.locator(selector);
    await page.mouse.move(640, 410);
    for (let i = 0; i < 32; ++i) {
      const box = await canvas.boundingBox();
      assert.ok(box?.height > 0);
      const to = box.y + y * box.height / 1123;
      if (to >= 228 && to <= 474) break;
      await page.mouse.wheel(0, Math.max(-130, Math.min(130, to - 350)));
      await page.evaluate(() => new Promise(ok => requestAnimationFrame(() => requestAnimationFrame(ok))));
    }
    // Wait for the requested page to accept input after the viewport moves.
    const target = await page.waitForFunction(([selector, y]) => {
      const canvas = document.querySelector(selector);
      if (!canvas) return false;
      const box = canvas.getBoundingClientRect();
      const top = Math.max(175, Math.min(540, box.y + y * box.height / 1123));
      const x = box.x + 100 * box.width / 794;
      const step = 14 * box.width / 794;
      if (document.elementFromPoint(x, top) !== canvas ||
          document.elementFromPoint(x + 7 * step, top + 7) !== canvas) return false;
      return { x, top, step };
    }, [selector, y], { timeout: 5000 }).catch(async error => {
      const problem = await page.evaluate(([selector, y]) => {
        const c = document.querySelector(selector);
        if (!c) return { selector, missing: true };
        const box = c.getBoundingClientRect();
        const top = Math.max(175, Math.min(540, box.y + y * box.height / 1123));
        const hits = document.elementsFromPoint(box.x + 100 * box.width / 794, top).slice(0, 5);
        return { selector, box: box.toJSON(), hits: hits.map(e => [e.tagName, e.id, e.className, e.dataset.page]) };
      }, [selector, y]);
      console.error('Targeting diagnostic', JSON.stringify(problem));
      throw error;
    });
    const { x, top, step } = await target.jsonValue();
    const send = (type, i, buttons) => cdp.send('Input.dispatchMouseEvent', {
      type, x: x + i * step,
      y: top + (i % 2) * 7,
      button: 'left', buttons, clickCount: 1, pointerType: 'pen', force: 0.5
    });
    await send('mousePressed', 0, 1);
    for (let i = 1; i < 8; ++i) await send('mouseMoved', i, 1);
    await send('mouseReleased', 7, 0);
    await page.waitForFunction(count =>
      window.__IHN_TEST_API__.cmd('doc.session.state').live === count, before + index + 1, { timeout: 5000 });
  }
  const before = await page.evaluate(() => window.__IHN_TEST_API__.cmd('doc.session.state').live);
  mock.offline = true;
  await context.setOffline(true);
  await stroke(0, 300);
  await stroke(1, 200);
  await page.waitForFunction(() => window.__IHN_TEST_API__.cmd('doc.session.state').uncommitted === 0);
  await page.click('#btn-drive-home svg');
  await page.locator('#drive-home .document-sync-status', { hasText: 'Saved offline' }).first().waitFor();
  assert.equal(await page.evaluate(() => navigator.onLine), false);
  // Leaving the editor adds a timeline entry. Compare the final revision,
  // including that entry, against the cold native session.
  await page.waitForFunction(() => window.__IHN_TEST_API__.cmd('doc.session.state').uncommitted === 0);
  const state = await page.evaluate(() => window.__IHN_TEST_API__.cmd('doc.session.state'));
  assert.equal(state.live, before + 2, 'both fixture strokes must be committed');
  await fs.writeFile(path.join(dir, 'offline.json'), JSON.stringify(state), { flag: 'wx' });
  // Close the editor while still offline. Read the resulting DB from a blank
  // same-origin page, so background work cannot race the comparison.
  await page.close();
  await context.setOffline(false);
}

async function extraTypes(page) {
  await page.evaluate(async () => {
    const open = indexedDB.open('Astra-ñ🌵', 301);
    open.onupgradeneeded = () => {
      open.result.createObjectStore('generated', { autoIncrement: true, keyPath: 'row.id' });
      open.result.createObjectStore('compound', { keyPath: ['tag', 'id'] });
      open.result.createObjectStore('plain');
    };
    const db = await new Promise((ok, no) => {
      open.onsuccess = () => ok(open.result);
      open.onerror = () => no(open.error);
    });
    const tx = db.transaction([...db.objectStoreNames], 'readwrite');
    const generated = tx.objectStore('generated');
    generated.add({ hello: 'auto' });
    generated.add({ row: { id: 76 }, other: 'explicit' });
    generated.delete(76);
    const plain = tx.objectStore('plain');
    const buffer = Uint8Array.from({ length: 32 }, (_, i) => i * 7).buffer;
    const views = [Int8Array, Uint8Array, Uint8ClampedArray, Int16Array, Uint16Array, Int32Array,
      Uint32Array, Float32Array, Float64Array, BigInt64Array, BigUint64Array, DataView]
      .map(T => new T(buffer, 8, 2));
    const repeated = { text: 'å☃', lone: '\ud800 alone \udffe', views };
    const shared = new Blob(['one ☃'], { type: 'text/plain' });
    const arr = [repeated, , undefined, 0, -4, null, false, 1.25, 0n, -(1n << 94n)];
    arr[300] = true;
    plain.add({ buffer, views, arr, map: new Map([[repeated, shared], [0, undefined]]),
      set: new Set([true, null, repeated, new Date(5000)]), shared, empty: new Blob([]),
      file: new File([buffer], 'data.bin', { type: 'application/octet-stream' }) }, -12.75);
    for (const key of [new Date(5), 'A', 'aa', 'b', '𐀀', '\ue000', buffer, [1, 'hi'], [1, ['a']]]) {
      plain.add([location.origin, 2 ** 31, 251], key);
    }
    plain.put('deleted', 'temp');
    plain.delete('temp');
    plain.put('old', 'overwrite');
    plain.put('latest', 'overwrite');
    const compound = tx.objectStore('compound');
    compound.add({ tag: 'compressible', id: 1, bytes: new Uint8Array(200000) });
    const bytes = new Uint8Array(320000);
    let r = 1234567;
    for (let i = 0; i < bytes.length; i++) {
      r ^= r << 13; r ^= r >>> 17; r ^= r << 5;
      bytes[i] = r & 255;
    }
    compound.add({ tag: 'wrapped', id: 2, bytes, blob: new Blob([bytes.subarray(9, 86)]) });
    await new Promise((ok, no) => { tx.oncomplete = ok; tx.onabort = () => no(tx.error); });
    if (location.hostname === 'localhost') {
      // Push the original Notes rows out of the LevelDB memtable so one
      // origin exercises real SSTables + a WAL and the other only a WAL.
      const bytes = crypto.getRandomValues(new Uint8Array(24576));
      for (let i = 0; i < 13; ++i) {
        const batch = db.transaction('plain', 'readwrite');
        const values = batch.objectStore('plain');
        for (let j = 0; j < 20; ++j) values.put(bytes, 'scratch-' + (i * 20 + j));
        await new Promise((ok, no) => { batch.oncomplete = ok; batch.onabort = () => no(batch.error); });
      }
      const cleanup = db.transaction('plain', 'readwrite');
      const values = cleanup.objectStore('plain');
      for (let i = 0; i < 260; ++i) values.delete('scratch-' + i);
      values.put('from WAL', 'overwrite');
      values.delete('aa');
      await new Promise((ok, no) => { cleanup.oncomplete = ok; cleanup.onabort = () => no(cleanup.error); });
    }
    db.close();
    localStorage.setItem('lone', '\udc01');
    localStorage.setItem('z', location.origin);
    localStorage.setItem('¿?', 'áé');
    localStorage.setItem('🤍', 'x\0☃');
    localStorage.setItem('remove', 'old');
    localStorage.removeItem('remove');
  });
}

async function reference(page, output) {
  // Compare to the real host, including Blob bytes in encounter order. The
  // native importer resolves its own object numbers to the same sequence.
  await page.addScriptTag({ content: '(() => {' + encoder + '\nwindow.Enc = Enc;})();' });
  const data = await page.evaluate(async () => {
    const req = r => new Promise((ok, no) => {
      r.onsuccess = () => ok(r.result);
      r.onerror = () => no(r.error);
    });
    const names = (await indexedDB.databases()).map(x => x.name).sort();
    const dbs = [];
    for (const name of names) {
      const db = await req(indexedDB.open(name));
      const stores = [];
      for (const s of db.objectStoreNames) {
        const store = db.transaction(s).objectStore(s);
        const [keys, values] = await Promise.all([req(store.getAllKeys()), req(store.getAll())]);
        stores.push([s, store.keyPath, store.autoIncrement, keys.map((k, i) => [k, values[i]])]);
      }
      dbs.push([name, db.version, stores]);
      db.close();
    }
    const local = Object.keys(localStorage).sort().map(k => [k, localStorage.getItem(k)]);
    const blobs = [];
    const enc = new window.Enc({ hold: blob => blobs.push(blob) - 1 });
    enc.val([location.origin, local, dbs]);
    enc.val(await Promise.all(blobs.map(async blob => new Uint8Array(await blob.arrayBuffer()))));
    const bytes = enc.done();
    const pieces = [];
    for (let n = 0; n < bytes.length; n += 32768) pieces.push(String.fromCharCode(...bytes.subarray(n, n + 32768)));
    return { base64: btoa(pieces.join('')), dbs: dbs.length, blobs: blobs.length };
  });
  assert.ok(data.blobs && data.dbs);
  if (new URL(page.url()).origin === shell) assert.ok(data.dbs > 1, 'missing Notes databases');
  const bytes = Buffer.from(data.base64, 'base64');
  await fs.writeFile(output, bytes, { flag: 'wx' });
  console.log('Chromium reference', path.basename(output), data.dbs, 'databases,', data.blobs, 'blobs,', bytes.length, 'bytes');
}

// Keep a real readwrite transaction alive after Chromium has flushed
// intermediate batches. The copy represents a kill before the commit marker.
// It must have exactly the pre-transaction values, including deleted rows.
async function interrupt(page) {
  await page.evaluate(async sqlite => {
    const open = indexedDB.open('Astra-ñ🌵');
    const db = await new Promise((ok, no) => {
      open.onsuccess = () => ok(open.result);
      open.onerror = () => no(open.error);
    });
    if (sqlite) {
      // Force a committed frame immediately before an interrupted
      // transaction, even if a checkpoint just ran after reference().
      const before = db.transaction('plain', 'readwrite', { durability: 'strict' });
      before.objectStore('plain').put('latest', 'overwrite');
      await new Promise((ok, no) => { before.oncomplete = ok; before.onabort = () => no(before.error); });
    }
    const tx = db.transaction('plain', 'readwrite');
    const rows = tx.objectStore('plain');
    const aborted = new Promise(ok => { tx.onabort = ok; });
    window.abortPending = async () => { tx.abort(); await aborted; db.close(); };
    rows.put('must never be visible', 'overwrite');
    rows.delete('aa');
    const bytes = crypto.getRandomValues(new Uint8Array(24576));
    for (let i = 0; i < (sqlite ? 260 : 80); ++i) rows.put(bytes, 'in-flight-' + i);
    await new Promise((ok, no) => {
      const pump = () => {
        const r = rows.get('overwrite');
        r.onerror = () => no(r.error);
        r.onsuccess = () => {
          if (r.result !== 'must never be visible') return no(new Error('unexpected value in transaction'));
          pump();
          ok();
        };
      };
      pump();
    });
  }, sqlite);
  const name = 'https_inhousenotes.com_0.indexeddb.';
  const source = path.join(profile, 'Default', 'IndexedDB');
  const pending = path.join(dir, 'pending', 'IndexedDB');
  try {
    await fs.mkdir(pending, { recursive: true });
    if (sqlite) {
      const bucket = 'https_inhousenotes.com_0';
      const dst = path.join(pending, bucket);
      await fs.cp(path.join(source, bucket), dst, { recursive: true });
      const logs = (await fs.readdir(dst)).filter(f => f.endsWith('-wal'));
      const bytes = await Promise.all(logs.map(f => fs.readFile(path.join(dst, f))));
      assert.ok(bytes.some(x => x.length > 32), 'fixture lacks a SQLite WAL');
      assert.ok(bytes.some(x => x.includes(Buffer.from('must never be visible'))), 'missing uncommitted SQLite pages');
      return;
    }
    for (const suffix of ['leveldb', 'blob']) {
      await fs.cp(path.join(source, name + suffix), path.join(pending, name + suffix), { recursive: true });
    }
    const ldb = path.join(pending, name + 'leveldb');
    const logs = (await fs.readdir(ldb)).filter(f => f.endsWith('.log'));
    const bytes = await Promise.all(logs.map(f => fs.readFile(path.join(ldb, f))));
    assert.ok(bytes.some(x => x.includes(Buffer.from('must never be visible'))), 'missing uncommitted write in fixture');
  } finally { await page.evaluate(() => window.abortPending()); }
}

async function run() {
  const { context, mock } = await browser();
  try {
    console.log('Chromium', context.browser().version());
    await offlineEdit(context, mock);
    for (const origin of [app, shell]) {
      const page = await context.newPage();
      await page.goto(origin + '/empty');
      await extraTypes(page);
      await reference(page, path.join(dir, new URL(origin).hostname + '.bin'));
      if (origin === app) await interrupt(page);
      await page.close();
    }
  } finally { await context.close(); }
  const buckets = sqlite ? ['IndexedDB/https_localhost_0'] :
    ['IndexedDB/https_localhost_0.indexeddb.leveldb', 'IndexedDB/https_localhost_0.indexeddb.blob'];
  for (const sub of [...buckets, 'Local Storage']) {
    await fs.cp(path.join(profile, 'Default', sub), path.join(dir, 'pending', sub), { recursive: true });
  }
}

try { await run(); } finally { await server.close(); }
