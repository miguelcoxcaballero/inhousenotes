// git show 89178e4:host/idb.js > /tmp/old-idb.js
// IHN_CHROMIUM=/usr/bin/chromium node tests/v6/perf/library-read.mjs /tmp/old-idb.js
// Add BENCH_DOC_STATUS=1 to compare full document rows with the Home/outbox projection.
// Its byte reference is a separate store of hand-built status rows, read by the old host.
// Time just the IndexedDB executor through its reply, including result encoding.
// Use an empty disposable origin and synthetic out-of-line keys. No real library.
import { resolve } from 'node:path';
import { chromium } from '@playwright/test';
import { chromiumExecutable } from '../parity/matrix.mjs';

const reference = process.argv[2];
if (!reference) throw new Error('Provide the reference host/idb.js file');
const browser = await chromium.launch({ executablePath: chromiumExecutable() });
try {
  const page = await browser.newPage({ serviceWorkers: 'block' });
  await page.route('https://library.test/**', route => {
    const path = new URL(route.request().url()).pathname;
    if (path === '/') return route.fulfill({ contentType: 'text/html', body: '<!DOCTYPE html>' });
    if (path !== '/before.js' && path !== '/after.js') return route.abort();
    return route.fulfill({ contentType: 'text/javascript', path: resolve(path === '/before.js' ? reference : 'host/idb.js') });
  });
  await page.goto('https://library.test/');
  console.log(await page.evaluate(measure, process.env.BENCH_DOC_STATUS === '1'));
} finally {
  await browser.close();
}

async function measure(statusOnly) {
  const db = 'reads';
  const stores = ['docs', 'ops', 'chunks'];
  const conn = await new Promise((resolve, reject) => {
    const open = indexedDB.open(db, 1);
    open.onupgradeneeded = () => stores.forEach(s => open.result.createObjectStore(s));
    open.onsuccess = () => resolve(open.result);
    open.onerror = () => reject(open.error);
  });
  const reader = async path => {
    const { default: install } = await import(path);
    let complete;
    const commands = install({ io: (id, status, unused, bytes) => complete(status, bytes) });
    const call = (op, args) => new Promise((resolve, reject) => {
      complete = (status, data) => status === 0 ? resolve(data) : reject(new Error('IDB status ' + status));
      let i = 0;
      const next = () => args[i++];
      commands[0x300 | op]({ u8: next, u32: next, f64: next, str: next });
    });
    await call(0x20, [1, 1, db, 1, 1000, 2000, stores.length, ...stores]);
    // Three scalar reads, two key/value scans and one keys-only scan.
    const get = key => [1, 0, 5, key];
    const scan = (store, keysOnly) => [4, store, 0, 0, keysOnly];
    if (statusOnly) {
      const fields = [['account'], ['flags'], ['seq'], ['relay', 'sealed'], ['exports'], ['pinned'], ['lastOpenedAt']];
      const project = [2, fields.length, ...fields.flatMap(p => [p.length, ...p])];
      return (reference = false) => call(0x22, [2, 1, 0, 1, 4, +reference, 0, 0, ...(path === '/before.js' ? [0] : project)]);
    }
    return () => call(0x22, [2, 1, 0, 6, ...get('1'), ...get('2'), ...get('3'), ...scan(0, 0), ...scan(1, 0), ...scan(2, 1)]);
  };
  const before = await reader('/before.js'), after = await reader('/after.js');
  const native = IDBObjectStore.prototype.getAllRecords;
  const results = [];
  for (const n of [10, 500, 2000]) {
    await new Promise((resolve, reject) => {
      const tx = conn.transaction(stores, 'readwrite');
      tx.oncomplete = resolve;
      tx.onabort = () => reject(tx.error);
      for (let i = 0; i < n; i++) {
        if (statusOnly) {
          const key = String(i);
          const row = {
            account: 'example', flags: { created: true, relay_pending: i % 2 === 0 },
            seq: { '0000000000000001': i + 1 },
            relay: { sealed: { '0000000000000001': i } },
            exports: [['abc', new Uint8Array(12)]], pinned: false, lastOpenedAt: i,
          };
          // Include older rows with missing fields and malformed revision tails.
          if (i % 7 === 0) delete row.pinned;
          if (i % 5 === 0) row.exports.push(null);
          if (i % 11 === 0) delete row.relay;
          tx.objectStore('ops').put(row, key);
          if (row.relay) {
            row.relay.archives = Array.from({ length: 4 }, () =>
              ({ file_id: 'archive', digest: new Uint8Array(32), ranges: new Uint8Array(320) }));
          }
          tx.objectStore('docs').put({ ...row, name: 'Title ' + i, vv: new Uint8Array(120),
            driveMeta: { resourceKey: 'example', parents: ['root'], canEdit: true } }, key);
          continue;
        }
        tx.objectStore('docs').put({ name: 'Title ' + i, account: 'example', flags: { relay_pending: true }, exports: [['abc', new Uint8Array(12)]] }, String(i));
        tx.objectStore('ops').put(new Uint8Array(100), [i, 0]);
        tx.objectStore('chunks').put(new Uint8Array(16), [i, 1]);
      }
    });
    const projected = statusOnly && await before(true);
    let full;
    const runs = [[], [], []];
    for (let round = 0; round < 15; round++) {
      for (const i of [[0, 1, 2], [2, 0, 1], [1, 2, 0]][round % 3]) {
        Object.defineProperty(IDBObjectStore.prototype, 'getAllRecords', { value: i === 2 ? undefined : native, configurable: true });
        const start = performance.now();
        const value = await (i === 0 ? before : after)();
        const elapsed = performance.now() - start;
        full ??= value;
        const expected = statusOnly && i !== 0 ? projected : full;
        if (value.length !== expected.length || expected.some((x, k) => value[k] !== x)) throw new Error('Reply mismatch at ' + n);
        if (round >= 2) runs[i].push(elapsed);
      }
    }
    const [beforeMs, afterMs, fallbackMs] = runs.map(samples => +samples.sort((a, b) => a - b)[6].toFixed(2));
    results.push({ n, bytes: full.length, ...(statusOnly && { statusBytes: projected.length }), beforeMs, afterMs, fallbackMs, hasGetAllRecords: !!native });
  }
  return results;
}
