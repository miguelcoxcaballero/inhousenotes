import assert from 'node:assert/strict';
import zlib from 'node:zlib';
import { seedSession } from '../../tests/v6/mock/fixtures.mjs';
import { readPdf } from './upgrade-home.mjs';

// Preserve stream sizes, the PDF cross-reference table, editable snapshot,
// content-addressed filename and the red image drawn on the page. Only the
// attached source PNG differs. A viewer can still render the original PDF.
export async function differentAttachment(reader, bytes, hash) {
  const before = await readPdf(reader, bytes);
  const png = before.assets.find(a => a.isPng && a.hash === hash);
  assert.ok(png);
  const sig = Buffer.from([137,80,78,71,13,10,26,10]);
  const start = bytes.indexOf(sig);
  assert.ok(start > 0 && bytes.indexOf(sig, start + 1) === -1);
  const src = bytes.subarray(start, start + png.size);
  assert.equal(src.readUInt32BE(16), 200);
  assert.equal(src.readUInt32BE(20), 100);
  assert.equal(src[24], 8);
  assert.equal(src[25], 6);
  const chunk = (name, data) => {
    const b = Buffer.alloc(data.length + 12);
    b.writeUInt32BE(data.length, 0);
    b.write(name, 4);
    data.copy(b, 8);
    b.writeUInt32BE(zlib.crc32(b.subarray(4, -4)), b.length - 4);
    return b;
  };
  const rgba = Buffer.alloc(100 * 801);
  for (let y = 0; y < 100; ++y) {
    for (let x = 0; x < 200; ++x) rgba.writeUInt32BE(0x0000ffff, y * 801 + 1 + x * 4);
  }
  const idat = chunk('IDAT', zlib.deflateSync(rgba, { level: 9 }));
  const padding = png.size - 33 - idat.length - 12 - 12;
  assert.ok(padding > 8);
  const text = Buffer.alloc(padding, 32);
  text.write('Source\0test');
  const blue = Buffer.concat([src.subarray(0, 33), chunk('tEXt', text), idat, chunk('IEND', Buffer.alloc(0))]);
  assert.equal(blue.length, png.size);
  const changed = Buffer.from(bytes);
  blue.copy(changed, start);
  const after = await readPdf(reader, changed);
  assert.equal(after.keywords, before.keywords);
  assert.equal(after.red, before.red);
  const alternate = after.assets.find(a => a.name === png.name);
  assert.ok(alternate.isPng && alternate.size === png.size && alternate.hash !== hash);
  const pixel = await reader.evaluate(async encoded => {
    const bitmap = await createImageBitmap(new Blob([Uint8Array.from(atob(encoded), c => c.charCodeAt(0))], { type: 'image/png' }));
    const ctx = document.createElement('canvas').getContext('2d');
    ctx.drawImage(bitmap, 0, 0);
    bitmap.close();
    return [...ctx.getImageData(0, 0, 1, 1).data];
  }, blue.toString('base64'));
  assert.deepEqual(pixel, [0, 0, 255, 255]);
  if (process.env.IHN_STRESS_DEBUG) console.error('substituted', png.size, 'bytes', png.hash, 'with', alternate.hash);
  return changed;
}

// Verify databases independently of the visible preview and of both
// editors' in-memory missing-asset flags. These stores are newly created
// by this test and contain no other pictures.
export async function storedPictures({ browser, mock, url, id, startNative, native, wait, damaged, hash, doc }) {
  await startNative();
  const fresh = await browser.newContext({ serviceWorkers: 'block' });
  try {
    await mock.install(fresh);
    await seedSession(fresh, mock);
    const other = await fresh.newPage();
    await other.goto(url + '/?drive=' + id + '&e2e=1');
    const read = () => other.evaluate(() => {
      const api = window.__IHN_TEST_API__;
      return api?.ready() ? api.cmd('doc.session.state') : null;
    });
    await wait('both independent readers loaded the editable state', async () => {
      const [a] = await native([['doc.session.state', []]]);
      const b = await read();
      return [a, b].every(s => s?.docId === id && s.snapshot === doc.snapshot && !s.uncommitted);
    });
    // Allow asset transactions to settle before examining durable storage.
    const end = Date.now() + 1800;
    while (Date.now() < end) {
      await native();
      await new Promise(resolve => setTimeout(resolve, 20));
    }
    const [session, hashes] = await native([['doc.session.state', []], ['store.png', []]]);
    const web = await read();
    const rows = await other.evaluate(async () => {
      const get = req => new Promise((ok, fail) => {
        req.onsuccess = () => ok(req.result);
        req.onerror = () => fail(req.error);
      });
      const db = await get(indexedDB.open('inhouse-notes-v6'));
      try {
        const store = db.transaction('assets').objectStore('assets');
        const [keys, values] = await Promise.all([get(store.getAllKeys()), get(store.getAll())]);
        const out = [];
        for (const [i, row] of values.entries()) {
          if (!row?.blob) continue;
          const bytes = await row.blob.arrayBuffer();
          if ([...new Uint8Array(bytes).subarray(0,8)].join(',') !== '137,80,78,71,13,10,26,10') continue;
          const digest = new Uint8Array(await crypto.subtle.digest('SHA-256', bytes));
          out.push({ key: keys[i], hash: Array.from(digest, b => b.toString(16).padStart(2, '0')).join('') });
        }
        return out;
      } finally { db.close(); }
    });
    const details = { expected: hash, native: { missing: session.missing, png: hashes },
      web: { missing: web.missing, png: rows } };
    if (process.env.IHN_STRESS_DEBUG) console.error('fresh stores', JSON.stringify(details));
    assert.deepEqual(hashes, damaged ? [] : [hash], 'native persisted an incorrect embedded image');
    assert.deepEqual(rows, damaged ? [] : [{ key: hash, hash }], 'web persisted an incorrect embedded image');
    for (const s of [session, web]) {
      assert.equal(s.live, doc.live);
      assert.equal(s.snapshot, doc.snapshot);
      assert.equal(s.missing, Number(damaged));
    }
    return { details, scope: 'No editor in common. Independent SQLite and IndexedDB readers opened the same Drive PDF.' };
  } finally { await fresh.close(); }
}
