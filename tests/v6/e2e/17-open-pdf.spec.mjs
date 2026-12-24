// 17-open-pdf: what opens a PDF. The app's own reader (rust/crates/ihn-pdf, in a worker) answers page count, Keywords,
// embedded files and page sizes; pdf.js is requested only when a page of a PDF is drawn, or for a file the reader
// leaves to it (encrypted, damaged). What such files open to, and the messages, are pdf.js's as before.
import { test, expect, seedSession, addScene, sceneId, v5Fixture, blankPdf, oversizedPdf, ANA } from '../mock/fixtures.mjs';

test.use({ serviceWorkers: 'block', viewport: { width: 1280, height: 800 } });
test.describe.configure({ timeout: 90_000 });

// One blank page of 200 × 300 points, AES-128 (qpdf): no user password, and the user password `secret`.
const OPEN_CIPHER = 'JVBERi0xLjYKJb/3ov4KMSAwIG9iago8PCAvUGFnZXMgMiAwIFIgL1R5cGUgL0NhdGFsb2cgPj4KZW5kb2JqCjIgMCBvYmoKPDwgL0NvdW50IDEgL0tpZHMgWyAzIDAgUiBdIC9UeXBlIC9QYWdlcyA+PgplbmRvYmoKMyAwIG9iago8PCAvQ29udGVudHMgNCAwIFIgL01lZGlhQm94IFsgMCAwIDIwMCAzMDAgXSAvUGFyZW50IDIgMCBSIC9SZXNvdXJjZXMgPDwgPj4gL1R5cGUgL1BhZ2UgPj4KZW5kb2JqCjQgMCBvYmoKPDwgL0xlbmd0aCAzMiAvRmlsdGVyIC9GbGF0ZURlY29kZSA+PgpzdHJlYW0KHtdDinGjl55tLpnoecGqnRwJ/EbMxJGFR/NX6pp371oKZW5kc3RyZWFtCmVuZG9iago1IDAgb2JqCjw8IC9DRiA8PCAvU3RkQ0YgPDwgL0F1dGhFdmVudCAvRG9jT3BlbiAvQ0ZNIC9BRVNWMiAvTGVuZ3RoIDE2ID4+ID4+IC9GaWx0ZXIgL1N0YW5kYXJkIC9MZW5ndGggMTI4IC9PIDw1NjZmYTg3M2VlMzNjNzk3Y2QzYjkwNGZkYWRmODE0YWZhMzRkZjlhMzhmNmVkNDFiOTg0ZTJjNmRhMmFhNmY1PiAvT0UgPD4gL1AgLTEwMjggL1IgNCAvU3RtRiAvU3RkQ0YgL1N0ckYgL1N0ZENGIC9VIDw2NTg4ZDQzMzljZWM2ODc2ZWY4ZGVmMGEwMWUxN2M2MzAwMjE0NDY5OTBiOWU0MTE0MDcxYTRkOTEwNDk4NGMxPiAvVUUgPD4gL1YgNCA+PgplbmRvYmoKeHJlZgowIDYKMDAwMDAwMDAwMCA2NTUzNSBmIAowMDAwMDAwMDE1IDAwMDAwIG4gCjAwMDAwMDAwNjQgMDAwMDAgbiAKMDAwMDAwMDEyMyAwMDAwMCBuIAowMDAwMDAwMjI5IDAwMDAwIG4gCjAwMDAwMDAzMzIgMDAwMDAgbiAKdHJhaWxlciA8PCAvUm9vdCAxIDAgUiAvU2l6ZSA2IC9JRCBbPGUzYzk2MzFhNDY3ODBmN2NmMzAyZjdkZWViMTI1MWFkPjxlM2M5NjMxYTQ2NzgwZjdjZjMwMmY3ZGVlYjEyNTFhZD5dIC9FbmNyeXB0IDUgMCBSID4+CnN0YXJ0eHJlZgo2NDgKJSVFT0YK';
const PASSWORD = 'JVBERi0xLjYKJb/3ov4KMSAwIG9iago8PCAvUGFnZXMgMiAwIFIgL1R5cGUgL0NhdGFsb2cgPj4KZW5kb2JqCjIgMCBvYmoKPDwgL0NvdW50IDEgL0tpZHMgWyAzIDAgUiBdIC9UeXBlIC9QYWdlcyA+PgplbmRvYmoKMyAwIG9iago8PCAvQ29udGVudHMgNCAwIFIgL01lZGlhQm94IFsgMCAwIDIwMCAzMDAgXSAvUGFyZW50IDIgMCBSIC9SZXNvdXJjZXMgPDwgPj4gL1R5cGUgL1BhZ2UgPj4KZW5kb2JqCjQgMCBvYmoKPDwgL0xlbmd0aCAzMiAvRmlsdGVyIC9GbGF0ZURlY29kZSA+PgpzdHJlYW0KAsr/HqOavAybkPC/GE36VWNGwb9FAPymLOXyiI2TH/YKZW5kc3RyZWFtCmVuZG9iago1IDAgb2JqCjw8IC9DRiA8PCAvU3RkQ0YgPDwgL0F1dGhFdmVudCAvRG9jT3BlbiAvQ0ZNIC9BRVNWMiAvTGVuZ3RoIDE2ID4+ID4+IC9GaWx0ZXIgL1N0YW5kYXJkIC9MZW5ndGggMTI4IC9PIDwwZGI1ODU1ZmM1MzI2NTY5ZTc2NTkwNmNhZjY0ZTQ0MjlhNGMyMGQ2ZTk5NmZkZWY5NjNlOWI1MDgwZjllMDgzPiAvT0UgPD4gL1AgLTEwMjggL1IgNCAvU3RtRiAvU3RkQ0YgL1N0ckYgL1N0ZENGIC9VIDxjNWRiNDRkMWU0NmU2NjJlN2VjMmY5NjczYWEwYTg4NDAwMjE0NDY5OTBiOWU0MTE0MDcxYTRkOTEwNDk4NGMxPiAvVUUgPD4gL1YgNCA+PgplbmRvYmoKeHJlZgowIDYKMDAwMDAwMDAwMCA2NTUzNSBmIAowMDAwMDAwMDE1IDAwMDAwIG4gCjAwMDAwMDAwNjQgMDAwMDAgbiAKMDAwMDAwMDEyMyAwMDAwMCBuIAowMDAwMDAwMjI5IDAwMDAwIG4gCjAwMDAwMDAzMzIgMDAwMDAgbiAKdHJhaWxlciA8PCAvUm9vdCAxIDAgUiAvU2l6ZSA2IC9JRCBbPGUzYzk2MzFhNDY3ODBmN2NmMzAyZjdkZWViMTI1MWFkPjxlM2M5NjMxYTQ2NzgwZjdjZjMwMmY3ZGVlYjEyNTFhZD5dIC9FbmNyeXB0IDUgMCBSID4+CnN0YXJ0eHJlZgo2NDgKJSVFT0YK';
const modified = { owner: ANA, modifiedTime: '2026-10-29T09:00:00.000Z' };
const cmd = (page, name, args) => page.evaluate(([n, a]) => window.__IHN_TEST_API__.cmd(n, a), [name, args]);
async function open(page, url) {
  await page.goto(url);
  await page.waitForFunction(() => window.__IHN_TEST_API__);
  expect(await page.evaluate(() => window.__IHN_TEST_API__.ready())).toBe(true);
}
async function openDoc(page, id) {
  await open(page, `/?drive=${id}&e2e=1`);
  await expect.poll(async () => (await cmd(page, 'doc.open.state')).log.some(e => e[0] === id && e[1]), { timeout: 30_000 }).toBe(true);
  await expect.poll(async () => (await cmd(page, 'editor.pages.state')).rows[0]?.drawn === true, { timeout: 15_000 }).toBe(true);
}
const pdfjs = page => {
  const seen = [];
  page.on('request', r => { if (/vendor\/(pdfjs|pdf-lib)/.test(r.url())) seen.push(new URL(r.url()).pathname); });
  return seen;
};
const background = page => page.locator('canvas.page-canvas[data-page="0"]').evaluate(c => getComputedStyle(c).backgroundImage);

test('documents of ink and images open without pdf.js, 5.x and v6 containers', async ({ page, browser, context, mock, problems }) => {
  await seedSession(context, mock);
  addScene(mock, 'inline-images');
  const id = sceneId('inline-images'), seen = pdfjs(page);
  await openDoc(page, id);
  const first = await cmd(page, 'doc.session.state');
  expect(first.missing).toBe(0);
  // Leave: the document becomes a v6 container in Drive.
  await page.click('#mode-toggle-btn');
  const box = await page.locator('canvas.page-canvas[data-page="0"]').boundingBox();
  const before = mock.drive.file(id).revisions.length;
  await page.mouse.move(box.x + 100, box.y + 300);
  const cdp = await context.newCDPSession(page);
  for (const [type, x] of [['mousePressed', 100], ['mouseMoved', 130], ['mouseMoved', 170], ['mouseReleased', 170]]) {
    await cdp.send('Input.dispatchMouseEvent', { type, x: box.x + x, y: box.y + 300, button: 'left', buttons: type === 'mouseReleased' ? 0 : 1, clickCount: 1, pointerType: 'pen', force: 0.5 });
  }
  await expect.poll(async () => (await cmd(page, 'doc.session.state')).live).toBe(first.live + 1);
  await expect.poll(async () => (await cmd(page, 'collab.state')).unsealed, { timeout: 20_000 }).toBe(0);
  await page.click('#btn-drive-home svg');
  await expect.poll(() => mock.drive.file(id).revisions.length, { timeout: 40_000 }).toBeGreaterThan(before);
  const snapshot = (await cmd(page, 'doc.session.state')).snapshot;

  const fresh = await browser.newContext({ serviceWorkers: 'block', viewport: { width: 1280, height: 800 } });
  await mock.install(fresh);
  await seedSession(fresh, mock, ANA);
  const other = await fresh.newPage(), later = pdfjs(other);
  await openDoc(other, id);
  await expect.poll(async () => (await cmd(other, 'doc.session.state')).snapshot).toBe(snapshot);
  expect((await cmd(other, 'doc.session.state')).missing).toBe(0);
  expect([seen, later]).toEqual([[], []]);
  await fresh.close();
  expect(problems).toEqual([]);
});

test('an imported PDF shows its pages; pdf.js draws them', async ({ page, context, mock, problems }) => {
  await seedSession(context, mock);
  addScene(mock, 'plain');
  const seen = pdfjs(page);
  await openDoc(page, sceneId('plain'));
  await expect.poll(() => background(page), { timeout: 20_000 }).toMatch(/^url\("?blob:/);
  expect(seen).toContain('/vendor/pdfjs/pdf.min.js');
  expect(problems).toEqual([]);
});

test('files the reader leaves to pdf.js: encrypted, damaged, not a PDF, too large', async ({ page, context, mock }) => {
  await seedSession(context, mock);
  await open(page, '/?e2e=1');
  const probe = async (id, data) => {
    mock.drive.addFile({ id, name: `${id}.pdf`, data, ...modified });
    expect(await cmd(page, 'doc.open.pdf_probe', { id })).toBe(true);
    await expect.poll(() => cmd(page, 'doc.open.pdf_probe_result'), { timeout: 30_000 }).not.toBeNull();
    return cmd(page, 'doc.open.pdf_probe_result');
  };
  const seen = pdfjs(page);
  // No embedded file: the last step of the probe fails, after pages and raster.
  const blank = { stage: 5, error: -1, message: 'No such attachment' };
  expect(await probe('password', Buffer.from(PASSWORD, 'base64'))).toEqual({ stage: 2, error: -1, message: 'No password given' });
  expect(seen.length).toBeGreaterThan(0);
  expect(await probe('cipher', Buffer.from(OPEN_CIPHER, 'base64'))).toEqual(blank);
  const plain = blankPdf();
  expect(await probe('blank', plain)).toEqual(blank);
  // A wrong `startxref` is recovered by scanning; without a trailer pdf.js gives up.
  expect(await probe('wrong-xref', Buffer.from(plain.toString('latin1').replace(/startxref\n\d+/, 'startxref\n7'), 'latin1'))).toEqual(blank);
  expect(await probe('cut', plain.subarray(0, plain.lastIndexOf('xref\n0')))).toEqual({ stage: 2, error: -1, message: 'Invalid PDF structure.' });
  expect(await probe('text', Buffer.from('hello'))).toEqual({ stage: 2, error: -1, message: 'Invalid PDF structure.' });
  expect(await probe('huge', oversizedPdf())).toEqual({ stage: 2, error: -2, message: 'This PDF is larger than the 64 MB safety limit.' });
});

test('a document opens and is drawn when the reader worker cannot run', async ({ page, context, mock }) => {
  await seedSession(context, mock);
  mock.drive.addFile({ id: 'v5', name: 'v5.pdf', data: v5Fixture('inline-images').pdf, ...modified });
  await page.route('**/host/export-worker.js*', route => route.abort());
  const seen = pdfjs(page);
  await openDoc(page, 'v5');
  expect((await cmd(page, 'doc.session.state')).missing).toBe(0);
  expect(seen).toContain('/vendor/pdfjs/pdf.min.js');
});

test('a document opens and is drawn when the reader worker never answers', async ({ page, context, mock, problems }) => {
  await seedSession(context, mock);
  mock.drive.addFile({ id: 'v5', name: 'v5.pdf', data: v5Fixture('inline-images').pdf, ...modified });
  let started = 0;
  await page.route('**/host/export-worker.js*', route => { started++; return route.fulfill({ contentType: 'text/javascript', body: 'for (;;);' }); });
  const seen = pdfjs(page);
  await openDoc(page, 'v5');
  expect((await cmd(page, 'doc.session.state')).missing).toBe(0);
  expect(seen).toContain('/vendor/pdfjs/pdf.min.js');
  expect(started).toBeGreaterThan(0);
  expect(problems).toEqual([]);
});
