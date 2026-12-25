// 08-save-reopen (TESTING §2 row 08, BUILD-PLAN W5.4): write, Home → the device alone exports; a fresh device
// (no local data) opens the export → identical snapshot; the uploaded PDF is a v6 container (fence + IHN6 Keywords,
// image attachments `IHN6-<hex>`, no source-PDF attachment, `/IHN6Ink` streams); a PDF-background page's source is
// rebuilt from the export; a 412 with an unchanged head re-sends the same bytes, a 412 with a new head merges (a
// foreign plain PDF is saved as the recovered sibling copy first); export to the user: web `<a download>` with
// `sanitizeFilename`, Android bridge v2 (chunks ≤ 240,000 chars, `handleInhousePdfExportResult`), `navigator.share`.
import fs from 'node:fs';
import { inflateSync } from 'node:zlib';
import vm from 'node:vm';
import { test, expect, seedSession, addScene, sceneId, blankPdf, ANA } from '../mock/fixtures.mjs';

test.use({ serviceWorkers: 'block', viewport: { width: 1280, height: 800 } });
test.describe.configure({ timeout: 120_000 });

const realm = vm.createContext({});
vm.runInContext(fs.readFileSync(new URL('../../../vendor/pdf-lib/pdf-lib.min.js', import.meta.url), 'utf8'), realm);
const pdfLib = realm.PDFLib;

const cmd = (page, name, args) => page.evaluate(([n, a]) => window.__IHN_TEST_API__.cmd(n, a), [name, args]);
async function boot(page, url) {
  await page.goto(url);
  await page.waitForFunction(() => window.__IHN_TEST_API__);
  expect(await page.evaluate(() => window.__IHN_TEST_API__.ready())).toBe(true);
}
const session = page => cmd(page, 'doc.session.state');
const collab = page => cmd(page, 'collab.state');

async function device(browser, mock, { app = false, init, serviceWorkers = 'block' } = {}) {
  const context = await browser.newContext({ serviceWorkers, viewport: { width: 1280, height: 800 }, acceptDownloads: true });
  await mock.install(context);
  await seedSession(context, mock, ANA);
  if (init) await context.addInitScript(init);
  const page = await context.newPage();
  const problems = [];
  page.on('pageerror', e => problems.push(`pageerror: ${e.message}`));
  return { context, page, problems, app };
}

async function openDoc(page, id, { edit = true, app = false } = {}) {
  await boot(page, `/?drive=${id}&e2e=1${app ? '&inhouse_app=1' : ''}`);
  await expect.poll(async () => (await cmd(page, 'doc.open.state')).log.some(e => e[0] === id && e[1]), { timeout: 30_000 }).toBe(true);
  await expect.poll(async () => (await collab(page)).active, { timeout: 10_000 }).toBe(true);
  if (edit) {
    await page.click('#mode-toggle-btn');
    await expect(page.locator('#editor-view')).not.toHaveClass(/read-only/);
  }
}

async function stroke(page, points) {
  // Use the same fully drawn canvas for every save scenario.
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
const line = (x, y, n = 8) => Array.from({ length: n }, (_, i) => [x + i * 14, y + (i % 2) * 7]);
const revisions = (mock, id) => mock.drive.file(id).revisions.length;
const uploads = (mock, id) => mock.calls.filter(c => c.method === 'PATCH' && c.path.includes(`/upload/drive/v3/files/${id}`) && /uploadType=multipart/.test(c.url));

/** The container facts of a PDF (ARCHITECTURE §8.2). */
async function container(bytes) {
  const { PDFDocument, PDFName, PDFArray } = pdfLib;
  const doc = await PDFDocument.load(vm.runInContext('Uint8Array', realm).from(bytes), { updateMetadata: false });
  const names = doc.catalog.lookup(PDFName.of('Names'))?.lookup(PDFName.of('EmbeddedFiles'))?.lookup(PDFName.of('Names'));
  const attachments = [];
  if (names instanceof PDFArray) for (let i = 0; i < names.size(); i += 2) attachments.push(names.lookup(i).decodeText());
  const inked = doc.getPages().map(page => {
    const contents = page.node.Contents();
    const last = contents instanceof PDFArray ? doc.context.lookup(contents.get(contents.size() - 1)) : contents;
    const text = last?.getContents ? Buffer.from(last.getContents()).toString('latin1').trim() : '';
    return text === 'q /IHN6Ink Do Q' && !!page.node.Resources().lookup(PDFName.of('XObject'))?.get(PDFName.of('IHN6Ink'));
  });
  return { keywords: doc.getKeywords() || '', title: doc.getTitle(), attachments, inked, pages: doc.getPageCount() };
}

/** Writes, goes Home and waits for the device's exit export (it is alone, SYNC §14.1). */
async function writeAndLeave(page, mock, id, points = [line(120, 240), line(140, 420)]) {
  const before = revisions(mock, id);
  for (const p of points) await stroke(page, p);
  await expect.poll(async () => (await collab(page)).unsealed, { timeout: 20_000 }).toBe(0);
  await page.click('#btn-drive-home svg');
  await expect(page.locator('#drive-home')).toBeVisible();
  await expect.poll(() => revisions(mock, id), { timeout: 30_000 }).toBeGreaterThan(before);
}

test('write, Home, reopen on a fresh device: the export is a v6 container with the same snapshot', async ({ browser, mock, problems }) => {
  addScene(mock, 'inline-images');
  const id = sceneId('inline-images');
  const A = await device(browser, mock);
  await openDoc(A.page, id);
  await writeAndLeave(A.page, mock, id);
  const snapshot = (await session(A.page)).snapshot;
  expect((await cmd(A.page, 'export.lifecycle.state')).log[0][1]).toMatch(/waiting to sync|All changes saved/);
  const pdf = await container(mock.drive.content(id));
  expect(pdf.keywords.startsWith('STROKES_Z:!;IHN6:')).toBe(true);
  expect(pdf.title).toBe('Cuaderno Digital');
  expect(pdf.attachments.length).toBeGreaterThan(0);
  expect(pdf.attachments.every(n => /^IHN6-[0-9a-f]{64}$/.test(n))).toBe(true);
  expect(pdf.inked[0]).toBe(true);
  expect(mock.drive.file(id).appProperties.ihn6).toBe('1');

  // A fresh device (clear local DB) opens the export: the same document.
  const B = await device(browser, mock);
  await openDoc(B.page, id, { edit: false });
  await expect.poll(async () => (await session(B.page)).snapshot, { timeout: 20_000 }).toBe(snapshot);
  expect((await session(B.page)).missing).toBe(0);
  // The export holds the whole document: re-importing it alone (no relay) gives the same snapshot.
  const C = await device(browser, mock);
  await C.context.route(/\/files\/[^/?]+\?.*alt=media/, route => route.request().url().includes(id) ? route.fallback() : route.abort());
  await openDoc(C.page, id, { edit: false });
  await expect.poll(async () => (await session(C.page)).snapshot, { timeout: 20_000 }).toBe(snapshot);
  expect([...A.problems, ...B.problems, ...C.problems, ...problems]).toEqual([]);
  for (const d of [A, B, C]) await d.context.close();
});

test('a PDF-background page: no source attachment, the source is rebuilt from the export and renders', async ({ browser, mock, problems }) => {
  addScene(mock, 'plain');
  const id = sceneId('plain');
  const A = await device(browser, mock);
  await openDoc(A.page, id);
  await writeAndLeave(A.page, mock, id, [line(100, 300)]);
  const pdf = await container(mock.drive.content(id));
  expect(pdf.attachments.filter(n => !/^IHN6-/.test(n))).toEqual([]);
  expect(pdf.inked[0]).toBe(true);
  const B = await device(browser, mock);
  await openDoc(B.page, id, { edit: false });
  await expect.poll(async () => (await session(B.page)).snapshot, { timeout: 20_000 }).toBe((await session(A.page)).snapshot);
  // The source is not in the export as a file: B rebuilds it from the export's pages and the page renders.
  await expect.poll(async () => (await session(B.page)).missing, { timeout: 30_000 }).toBe(0);
  await expect.poll(async () => B.page.locator('canvas.page-canvas[data-page="0"]').evaluate(w => getComputedStyle(w).backgroundImage), { timeout: 20_000 }).toMatch(/^url\("?blob:/);
  expect([...A.problems, ...B.problems, ...problems]).toEqual([]);
  await A.context.close();
  await B.context.close();
});

test('412 with an unchanged head re-sends the same bytes; 412 with a new head merges and keeps the foreign copy', async ({ browser, mock, problems }) => {
  addScene(mock, 'inline-images');
  const id = sceneId('inline-images');
  const A = await device(browser, mock);
  await openDoc(A.page, id);
  // Metadata churn: the first export PUT fails its If-Match; the head is unchanged.
  mock.inject({ method: 'PATCH', path: `/upload/drive/v3/files/${id}`, query: /uploadType=multipart/, status: 412, reason: 'conditionNotMet', times: 1 });
  await writeAndLeave(A.page, mock, id);
  const puts = uploads(mock, id);
  expect(puts.length).toBe(2);
  expect(puts[0].status).toBe(412);
  expect((await cmd(A.page, 'export.pdf.state')).log.filter(l => l[0].startsWith('Desk')).length).toBe(1);

  // The embedded title is “Inline images”. A save must not rename the file on Drive.
  expect(mock.drive.file(id).name).toBe('inline-images.pdf');
  // A new head (a foreign app wrote a plain PDF) arrives with the 412: merged = saved as the sibling copy first.
  await openDoc(A.page, id);
  mock.inject({
    method: 'PATCH', path: `/upload/drive/v3/files/${id}`, query: /uploadType=multipart/, times: 1,
    respond: () => {
      mock.drive.handle({ method: 'PATCH', url: `https://www.googleapis.com/upload/drive/v3/files/${id}?uploadType=media`, headers: { authorization: `Bearer ${mock.drive.accounts.get(ANA).token}`, 'content-type': 'application/pdf' }, body: blankPdf() });
      return { status: 412, headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ error: { code: 412, errors: [{ reason: 'conditionNotMet' }] } }) };
    }
  });
  await writeAndLeave(A.page, mock, id, [line(300, 600)]);
  await expect.poll(() => [...mock.drive.files.values()].filter(f => f.name === 'inline-images (recovered Drive version).pdf').length, { timeout: 20_000 }).toBe(1);
  const copy = [...mock.drive.files.values()].find(f => f.name.endsWith('(recovered Drive version).pdf'));
  expect(Buffer.compare(copy.revisions.at(-1).data, blankPdf())).toBe(0);
  await expect.poll(async () => (await container(mock.drive.content(id))).keywords.startsWith('STROKES_Z:!;IHN6:'), { timeout: 30_000 }).toBe(true);
  expect((await cmd(A.page, 'export.upload.state')).log).toEqual(expect.arrayContaining(['merge:Plain', 'copy:200']));

  // A foreign plain PDF found when the document opens (`doc::v5open` keeps the v6 state and records it): the copy
  // is written before the next export.
  // Make the second PDF distinguishable without changing xref offsets.
  const secondPdf = Buffer.from(blankPdf().toString('latin1').replace('595.28', '612.00'), 'latin1');
  mock.drive.handle({ method: 'PATCH', url: `https://www.googleapis.com/upload/drive/v3/files/${id}?uploadType=media`, headers: { authorization: `Bearer ${mock.drive.accounts.get(ANA).token}`, 'content-type': 'application/pdf' }, body: secondPdf });
  await openDoc(A.page, id);
  // The upload desk can consume the pending recovery before our first
  // poll. Check its recorded detection and the copies actually on Drive.
  await expect.poll(async () => (await cmd(A.page, 'doc.v5open.state')).log, { timeout: 30_000 }).toContainEqual([id, 'recovery']);
  await writeAndLeave(A.page, mock, id, [line(320, 640)]);
  const copies = () => [...mock.drive.files.values()].filter(f => f.name === 'inline-images (recovered Drive version).pdf');
  await expect.poll(() => copies().length, { timeout: 20_000 }).toBe(2);
  expect(copies().map(f => f.revisions.at(-1).data)).toEqual(expect.arrayContaining([blankPdf(), secondPdf]));
  await expect.poll(async () => (await container(mock.drive.content(id))).keywords.startsWith('STROKES_Z:!;IHN6:'), { timeout: 30_000 }).toBe(true);
  expect([...A.problems, ...problems]).toEqual([]);
  await A.context.close();
});

test('an old or cut answer of Drive is never handed over as the exported PDF', async ({ browser, mock, problems }) => {
  addScene(mock, 'inline-images');
  const id = sceneId('inline-images'), old = Buffer.from(mock.drive.content(id));
  const A = await device(browser, mock);
  await openDoc(A.page, id);
  await stroke(A.page, line(120, 600));
  const media = req => req.method === 'GET' && req.url.pathname.startsWith(`/drive/v3/files/${id}`) && req.url.searchParams.get('alt') === 'media';
  const answer = (body, times, when = media) => mock.inject({ times, when, respond: () => ({ status: 200, headers: { 'Content-Type': 'application/pdf' }, body: body() }) });
  const log = async () => (await cmd(A.page, 'export.user.state')).log;
  const files = [];
  A.page.on('download', file => files.push(file.path().then(p => fs.readFileSync(p))));

  // A cache that still has the previous file: the revision that was just saved is asked for by its id.
  answer(() => old, Infinity, req => media(req) && !req.url.pathname.includes('/revisions/'));
  await cmd(A.page, 'export.user.export', { name: 'one' });
  await expect.poll(log, { timeout: 60_000 }).toEqual(['download:one.pdf']);
  await expect.poll(() => files.length).toBe(1);
  expect(Buffer.compare(await files[0], mock.drive.content(id))).toBe(0);
  expect(Buffer.compare(await files[0], old)).not.toBe(0);

  // One cut answer: asked again. Only cut answers: an error and no file.
  mock.clearInjections();
  const cut = answer(() => mock.drive.content(id).subarray(0, 64), 1);
  await cmd(A.page, 'export.user.export', { name: 'two' });
  await expect.poll(async () => (await log()).at(-1), { timeout: 60_000 }).toBe('download:two.pdf');
  await expect.poll(() => files.length).toBe(2);
  expect(cut.hits).toBe(1);
  expect(Buffer.compare(await files[1], mock.drive.content(id))).toBe(0);
  answer(() => mock.drive.content(id).subarray(0, 64), Infinity);
  await cmd(A.page, 'export.user.export', { name: 'three' });
  await expect.poll(async () => (await log()).at(-1), { timeout: 60_000 }).toBe('error:Drive returned an incomplete PDF. Try again.');
  expect(files.length).toBe(2);
  expect([...A.problems, ...problems]).toEqual([]);
  await A.context.close();
});

test('without a connection the device itself writes the exported PDF, with the last stroke', async ({ browser, mock, problems }) => {
  addScene(mock, 'inline-images');
  const id = sceneId('inline-images');
  // The service worker has the app, as on every device that opened it once.
  const A = await device(browser, mock, { serviceWorkers: 'allow' });
  await A.page.goto('/?e2e=1');
  await A.page.evaluate(() => navigator.serviceWorker.ready.then(() => true));
  await A.page.waitForFunction(() => !!navigator.serviceWorker.controller);
  await openDoc(A.page, id);
  mock.offline = true;
  await A.context.setOffline(true);
  await stroke(A.page, line(120, 600));
  const before = Buffer.from(mock.drive.content(id)), mine = await session(A.page);
  const download = A.page.waitForEvent('download', { timeout: 30_000 });
  await cmd(A.page, 'export.user.export', { name: mine.name });
  await expect.poll(async () => (await cmd(A.page, 'export.user.state')).log, { timeout: 25_000 }).toEqual([`download:${mine.name}.pdf`]);
  const bytes = fs.readFileSync(await (await download).path());
  expect(Buffer.compare(mock.drive.content(id), before)).toBe(0);
  await A.context.close();
  // Opened as a file of its own, it is the same document.
  mock.offline = false;
  const copy = mock.drive.addFile({ name: 'copy.pdf', owner: ANA, data: bytes });
  const B = await device(browser, mock);
  await openDoc(B.page, copy.id, { edit: false });
  await expect.poll(async () => (await session(B.page)).live, { timeout: 20_000 }).toBe(mine.live);
  expect([...A.problems, ...B.problems, ...problems].filter(p => !/ERR_INTERNET_DISCONNECTED|Failed to fetch/.test(p))).toEqual([]);
  await B.context.close();
});

test('a deleted sync folder is found again: the file still gets its strokes, relay and record', async ({ browser, mock, problems }) => {
  addScene(mock, 'inline-images');
  const id = sceneId('inline-images');
  const A = await device(browser, mock);
  await openDoc(A.page, id);
  await stroke(A.page, line(120, 600));
  const relays = () => [...mock.drive.files.values()].filter(f => f.appProperties.ihn6Kind === 'relay');
  const folders = () => [...mock.drive.files.values()].filter(f => f.appProperties.ihn6Kind === 'sync-folder');
  await expect.poll(() => relays().length, { timeout: 30_000 }).toBeGreaterThan(0);
  const first = folders()[0].id;
  // Its owner empties it out of Drive for ever, with everything in it.
  for (const f of [...relays(), ...folders()]) mock.drive.files.delete(f.id);
  await stroke(A.page, line(120, 450));
  await expect.poll(() => relays().length, { timeout: 60_000 }).toBeGreaterThan(0);
  expect(folders().map(f => f.id)).not.toContain(first);
  expect(folders()).toHaveLength(1);
  await expect(A.page.locator('#save-indicator')).toHaveClass(/saved/, { timeout: 60_000 });
  const mine = await session(A.page);
  await A.context.close();
  const B = await device(browser, mock);
  await openDoc(B.page, id, { edit: false });
  await expect.poll(async () => (await session(B.page)).snapshot, { timeout: 20_000 }).toBe(mine.snapshot);
  expect([...A.problems, ...B.problems, ...problems]).toEqual([]);
  await B.context.close();
});

test('export to the user: web download, Android bridge v2 and navigator.share', async ({ browser, mock, problems }) => {
  addScene(mock, 'inline-images');
  const id = sceneId('inline-images');
  // Web: the modal prefills the name; the confirmed name is sanitized; the head revision is downloaded as is.
  const A = await device(browser, mock);
  await openDoc(A.page, id);
  await stroke(A.page, line(120, 600));
  // The button lives in the pages panel (its own unit); its click is what matters here.
  await A.page.locator('#btn-export-pdf').dispatchEvent('click');
  await expect(A.page.locator('#modal-export-pdf')).toHaveClass(/visible/);
  await expect(A.page.locator('#export-filename')).toHaveValue((await session(A.page)).name);
  await A.page.fill('#export-filename', 'My/Notes: final.pdf');
  const download = A.page.waitForEvent('download', { timeout: 60_000 });
  await A.page.click('#modal-export-confirm');
  const file = await download;
  expect(file.suggestedFilename()).toBe('My_Notes_ final.pdf');
  const bytes = fs.readFileSync(await file.path());
  expect(Buffer.compare(bytes, mock.drive.content(id))).toBe(0);
  expect((await container(bytes)).inked.some(Boolean)).toBe(true);
  expect((await session(A.page)).name).toBe('My_Notes_ final');
  await expect(A.page.locator('#loading-overlay')).not.toHaveClass(/visible/);
  await A.context.close();

  // Android: beginPdfExport → chunks ≤ 240,000 characters → finishPdfExport → handleInhousePdfExportResult.
  const native = () => {
    window.__chunks = [];
    window.InhouseNative = {
      getAppVersion: () => '1.0.28', getAppVersionCode: () => 29, getUpdateState: () => '{}', saveUpdateState() {},
      beginPdfExport: name => { window.__begun = name; },
      appendPdfExportChunk: chunk => { window.__chunks.push(chunk); },
      finishPdfExport: () => setTimeout(() => window.handleInhousePdfExportResult(JSON.stringify({ ok: true })), 10)
    };
  };
  const B = await device(browser, mock, { init: native });
  await openDoc(B.page, id, { app: true });
  await cmd(B.page, 'export.user.export', { name: 'Android copy' });
  await expect.poll(async () => (await cmd(B.page, 'export.user.state')).log, { timeout: 60_000 }).toContain('native:Android copy.pdf');
  const got = await B.page.evaluate(() => ({ name: window.__begun, sizes: window.__chunks.map(c => c.length), data: window.__chunks.join('') }));
  expect(got.name).toBe('Android copy.pdf');
  expect(Math.max(...got.sizes)).toBeLessThanOrEqual(240000);
  expect(Buffer.compare(Buffer.from(got.data, 'base64'), mock.drive.content(id))).toBe(0);
  // A native write failure must discard the unpublished download and never call finish.
  await B.page.evaluate(() => {
    window.InhouseNative.appendPdfExportChunk = () => { throw new Error('Storage full'); };
    window.InhouseNative.cancelPdfExport = () => { window.__cancelled = true; };
    window.InhouseNative.finishPdfExport = () => { window.__unexpectedFinish = true; };
  });
  await cmd(B.page, 'export.user.export', { name: 'Interrupted' });
  await expect.poll(() => B.page.evaluate(() => window.__cancelled), { timeout: 60_000 }).toBe(true);
  expect(await B.page.evaluate(() => !!window.__unexpectedFinish)).toBe(false);
  expect((await cmd(B.page, 'export.user.state')).log).toContain('error:Android could not save the PDF');
  await B.context.close();

  // Android without the bridge: navigator.share with the PDF file.
  const share = () => {
    window.InhouseNative = { getAppVersion: () => '1.0.28', getAppVersionCode: () => 29, getUpdateState: () => '{}', saveUpdateState() {} };
    navigator.canShare = () => true;
    navigator.share = async data => { window.__shared = { name: data.files[0].name, type: data.files[0].type, title: data.title }; };
  };
  const C = await device(browser, mock, { init: share });
  await openDoc(C.page, id, { app: true });
  await cmd(C.page, 'export.user.export', { name: 'Shared' });
  await expect.poll(() => C.page.evaluate(() => window.__shared), { timeout: 60_000 }).toEqual({ name: 'Shared.pdf', type: 'application/pdf', title: 'Shared.pdf' });
  expect([...B.problems, ...C.problems, ...problems]).toEqual([]);
  await C.context.close();
});

async function expectPdfRestoresSession(browser, mock, page, id) {
  const fresh = await device(browser, mock);
  try {
    await fresh.context.route(/\/files\/[^/?]+\?.*alt=media/, route => route.request().url().includes(id) ? route.fallback() : route.abort());
    await openDoc(fresh.page, id, { edit: false });
    expect((await session(fresh.page)).snapshot).toBe((await session(page)).snapshot);
  } finally {
    await fresh.context.close();
  }
}

test('green waits for both the sealed strokes and the PDF containing the last edit', async ({ browser, page, context, mock }) => {
  await seedSession(context, mock);
  addScene(mock, 'template');
  const id = sceneId('template');
  await openDoc(page, id);
  const hold = mock.inject({ method: 'PATCH', path: '/upload/drive/v3/files/' + id, hold: true });
  await stroke(page, line(100, 190));
  await page.locator('.mode-toggle-status').click();
  const save = page.locator('.save-debug-action');
  await expect(save).toHaveText('Save now');
  await save.click();
  // Save now can beat the history quiet timer. The manual PDF must
  // include that entry before another stroke lands during its upload.
  expect((await cmd(page, 'doc.versions.state')).captures).toBe(1);
  await page.locator('.save-debug-close').click();
  await expect.poll(() => hold.hits, { timeout: 30000 }).toBe(1);
  await expect.poll(async () => (await collab(page)).unsealed, { timeout: 30000 }).toBe(0);
  await expect(page.locator('#save-indicator')).not.toHaveClass(/\bsaved\b/);
  await stroke(page, line(160, 380));
  const before = revisions(mock, id);
  mock.release();
  await expect.poll(() => revisions(mock, id), { timeout: 30000 }).toBeGreaterThanOrEqual(before + 2);
  await expect(page.locator('#save-indicator')).toHaveClass(/\bsaved\b/);
  expect((await container(mock.drive.content(id))).inked[0]).toBe(true);
  await expectPdfRestoresSession(browser, mock, page, id);
});

test('two solo edits autosave the PDF and strokes while the editor stays open', async ({ browser, context, page, mock }) => {
  await seedSession(context, mock);
  addScene(mock, 'template');
  const id = sceneId('template');
  await openDoc(page, id);
  for (const y of [190, 380]) {
    const before = revisions(mock, id);
    await stroke(page, line(120, y));
    await expect(page.locator('#save-indicator')).not.toHaveClass(/\bsaved\b/);
    await expect(page.locator('#save-indicator')).toHaveClass(/\bsaved\b/, { timeout: 15_000 });
    expect(revisions(mock, id)).toBeGreaterThan(before);
    expect((await collab(page)).unsealed).toBe(0);
    expect((await container(mock.drive.content(id))).inked[0]).toBe(true);
  }
  await expect(page.locator('#editor-view')).toBeVisible();
  // Only the uploaded PDF is available on this device. The relay cannot
  // fill in a second stroke omitted by a stale local checkpoint.
  await expectPdfRestoresSession(browser, mock, page, id);
});

for (const [stage, op, scene] of [['assembly', 4, 'inline-images'], ['paper', 10, 'template']]) {
  test(`pen contact retires an obsolete automatic PDF even if its ${stage} reply is already in transit`, async ({ browser, mock, problems }) => {
    addScene(mock, scene);
    const id = sceneId(scene);
    const A = await device(browser, mock);
    await A.page.addInitScript(op => {
      // Let the real worker finish, then delay just the first result until the next stroke.
      window.Worker = class extends Worker {
        constructor(...args) {
          super(...args);
          this.addEventListener('message', event => {
            const b = event.data?.bytes;
            if (b?.[0] !== 1 || b[1] !== op || window.latePdf) return;
            event.stopImmediatePropagation();
            window.latePdf = () => this.dispatchEvent(new MessageEvent('message', { data: event.data }));
          });
        }
      };
    }, op);
    const page = A.page;
    await openDoc(page, id);
    const initial = (await session(page)).live;
    await stroke(page, line(120, 240));
    await page.waitForFunction(() => !!window.latePdf, null, { timeout: 20_000 });
    await stroke(page, line(130, 380));
    expect((await cmd(page, 'export.pdf.state')).busy).toBe(false);
    await page.evaluate(() => window.latePdf());
    expect((await cmd(page, 'export.pdf.state')).log).toEqual([]);
    await expect.poll(() => uploads(mock, id).length, { timeout: 25_000 }).toBe(1);
    await expect.poll(async () => (await container(mock.drive.content(id))).inked[0]).toBe(true);
    const B = await device(browser, mock);
    await openDoc(B.page, id, { edit: false });
    expect((await session(B.page)).live).toBe(initial + 2);
    expect((await session(B.page)).snapshot).toBe((await session(page)).snapshot);
    expect([...A.problems, ...B.problems, ...problems]).toEqual([]);
    await Promise.all([A.context.close(), B.context.close()]);
  });
}

test('PDF paper is encoded off the pen thread, with the same JPEG on worker failure', async ({ browser, mock }) => {
  addScene(mock, 'template');
  const id = sceneId('template');
  const images = [];
  for (const fallback of [false, true]) {
    const { page, context } = await device(browser, mock, { init: () => {
      const encode = HTMLCanvasElement.prototype.toBlob;
      window.paperEncodes = 0;
      HTMLCanvasElement.prototype.toBlob = function(cb, type, quality) {
        if (type === 'image/jpeg' && quality === 0.85 && this.width === 1985 && this.height === 2808) window.paperEncodes++;
        return encode.apply(this, arguments);
      };
    } });
    try {
      if (fallback) await context.route('**/host/export-worker.js*', async route => {
        const response = await route.fetch();
        await route.fulfill({ response, body: (await response.text()) + '\nOffscreenCanvas.prototype.convertToBlob = async () => { throw Error("unavailable"); };' });
      });
      await openDoc(page, id);
      await writeAndLeave(page, mock, id, [line(102, fallback ? 360 : 220)]);
      const { PDFDocument, PDFName } = pdfLib;
      const pdf = await PDFDocument.load(vm.runInContext('Uint8Array', realm).from(mock.drive.content(id)));
      const objects = pdf.getPage(0).node.Resources().lookup(PDFName.of('XObject'));
      const image = objects.keys().map(k => objects.lookup(k)).find(o => o.dict.get(PDFName.of('Filter'))?.toString() === '/DCTDecode');
      expect(image.dict.get(PDFName.of('Width')).asNumber()).toBe(1985);
      expect(image.dict.get(PDFName.of('Height')).asNumber()).toBe(2808);
      images.push(Buffer.from(image.getContents()));
      expect(await page.evaluate(() => window.paperEncodes)).toBe(fallback ? 1 : 0);
    } finally { await context.close(); }
  }
  expect(images[0].equals(images[1])).toBe(true);
});

test('a PDF crosses the UI as one immutable Blob and survives an ETag retry', async ({ context, page, mock }) => {
  await seedSession(context, mock);
  addScene(mock, 'template');
  const id = sceneId('template');
  await page.addInitScript(() => {
    window.completedPdfs = [];
    window.Worker = class extends Worker {
      constructor(...args) {
        super(...args);
        this.addEventListener('message', event => {
          const { bytes, obj } = event.data;
          if (bytes?.[0] !== 1 || bytes[1] !== 4 || bytes[6] !== 1) return;
          window.completedPdfs.push({ message: bytes.length, size: obj?.size, type: obj?.type });
        });
      }
    };
  });
  if (process.env.IHN_PDF_RECEIPT) await (await import('../perf/pdf-receipt.mjs')).profilePdfReceipt(page);
  await openDoc(page, id);
  mock.inject({ method: 'PATCH', path: `/upload/drive/v3/files/${id}`, query: /uploadType=multipart/, status: 412, reason: 'conditionNotMet', times: 1 });
  await writeAndLeave(page, mock, id, [line(102, 220)]);
  if (process.env.IHN_PDF_RECEIPT) {
    const receipt = await page.evaluate(() => window.pdfReceipt);
    console.log('PDF receipt', receipt);
    expect(receipt.blob).toBeGreaterThan(12 * 1024 * 1024);
  }
  const pdf = mock.drive.content(id);
  expect(uploads(mock, id)).toHaveLength(2);
  expect(await page.evaluate(() => window.completedPdfs)).toEqual([{ message: 11, type: 'application/pdf', size: pdf.length }]);
  expect((await container(pdf)).inked[0]).toBe(true);
});

test('a new pen contact withdraws an automatic PDF and lets its worker finish for the next one', async ({ browser, mock }) => {
  addScene(mock, 'inline-images');
  const id = sceneId('inline-images');
  const A = await device(browser, mock, { init: () => {
    window.Worker = class extends Worker {
      constructor(...args) {
        super(...args);
        this.addEventListener('message', e => {
          if (!e.data?.probe) return;
          e.stopImmediatePropagation();
          if (e.data.probe === 'started') window.busyPdf = this;
          if (e.data.probe === 'finished') window.obsoleteFinished = true;
        });
      }
      postMessage(data, ...rest) {
        const build = data?.bytes?.[0] === 1 && data.bytes[1] === 2;
        super.postMessage(build && !window.held ? { ...data, hold: window.held = true } : data, ...rest);
      }
      terminate() {
        if (window.busyPdf === this) window.interruptedPdf = true;
        super.terminate();
      }
    };
  } });
  // Hold only the first assembly (before the worker's own handler): the next one waits for it.
  await A.context.route('**/host/export-worker.js*', async route => {
    const response = await route.fetch();
    await route.fulfill({ response, body: `
      self.addEventListener('message', event => {
        if (!event.data?.hold) return;
        postMessage({ probe: 'started' });
        Atomics.wait(new Int32Array(new WebAssembly.Memory({ initial: 1, maximum: 1, shared: true }).buffer), 0, 0, 3000);
        postMessage({ probe: 'finished' });
      });
` + await response.text() });
  });
  const page = A.page;
  await openDoc(page, id);
  const initial = (await session(page)).live;
  await stroke(page, line(120, 240));
  await page.waitForFunction(() => !!window.busyPdf, null, { timeout: 20_000 });
  await stroke(page, line(130, 380));
  expect(await page.evaluate(() => !!window.obsoleteFinished)).toBe(false);
  // The withdrawn file is never uploaded; the next one has both strokes and comes from the same worker.
  await expect.poll(() => uploads(mock, id).length, { timeout: 25_000 }).toBe(1);
  expect(await page.evaluate(() => [!!window.interruptedPdf, !!window.obsoleteFinished])).toEqual([false, true]);
  const B = await device(browser, mock);
  await openDoc(B.page, id, { edit: false });
  expect((await session(B.page)).live).toBe(initial + 2);
  expect((await session(B.page)).snapshot).toBe((await session(page)).snapshot);
  expect([...A.problems, ...B.problems]).toEqual([]);
  await Promise.all([A.context.close(), B.context.close()]);
});

test('rapid strokes keep the pending indicator stable while the journal still updates', async ({ context, page, mock }) => {
  await seedSession(context, mock);
  addScene(mock, 'template');
  const id = sceneId('template');
  await openDoc(page, id);
  await stroke(page, line(120, 170));
  const indicator = page.locator('#save-indicator');
  await expect(indicator).toHaveAttribute('title', 'Waiting to save to Drive');
  const before = await session(page);
  // Hold journal acknowledgements beyond the existing pen idle deadline.
  // The actual transactions still run, only their notifications are delayed.
  await page.evaluate(() => {
    const proto = IDBTransaction.prototype;
    const desc = Object.getOwnPropertyDescriptor(proto, 'oncomplete');
    const deferred = [];
    let hold = true;
    const stores = IDBObjectStore.prototype;
    const original = { add: stores.add, get: stores.get, put: stores.put };
    const seen = new Map();
    for (const [name, method] of Object.entries(original)) {
      stores[name] = function (...args) {
        const tx = this.transaction;
        const request = method.apply(this, args);
        if (this.name === 'ops' && name === 'add') seen.set(tx, { request, reads: [], pending: [] });
        const row = seen.get(tx);
        if (row && this.name === 'docs') {
          if (name === 'get') row.reads.push(row.request.readyState);
          if (name === 'put') row.pending.push(args[0].flags.export_pending);
        }
        return request;
      };
    }
    window.journalWrites = () => {
      Object.assign(stores, original);
      return Array.from(seen.values(), ({ reads, pending }) => ({ reads, pending }));
    };
    Object.defineProperty(proto, 'oncomplete', {
      ...desc,
      set(fn) {
        if (typeof fn !== 'function' || this.mode !== 'readwrite' || !this.objectStoreNames.contains('ops')) {
          return desc.set.call(this, fn);
        }
        desc.set.call(this, event => {
          if (hold) deferred.push(() => fn.call(this, event));
          else fn.call(this, event);
        });
      }
    });
    window.releaseJournal = () => {
      Object.defineProperty(proto, 'oncomplete', desc);
      hold = false;
      deferred.forEach(fn => fn());
    };
  });
  const burst = await page.locator('canvas.page-canvas[data-page="0"]').evaluate(canvas => {
    const r = canvas.getBoundingClientRect();
    const dot = document.querySelector('#save-indicator');
    const observer = new MutationObserver(() => {});
    observer.observe(dot.closest('.mode-toggle-status'), { attributes: true, childList: true, subtree: true });
    for (let i = 0; i < 6; i++) {
      for (const [step, type] of ['pointerdown', 'pointermove', 'pointerup'].entries()) {
        canvas.dispatchEvent(new PointerEvent(type, {
          pointerType: 'pen', pointerId: 7, bubbles: true, cancelable: true, pressure: 0.6,
          clientX: r.x + 120 + step * 25, clientY: r.y + 210 + i * 18, buttons: step === 2 ? 0 : 1
        }));
      }
    }
    const writes = observer.takeRecords().length;
    observer.disconnect();
    return { writes, title: dot.title, local: window.__IHN_TEST_API__.cmd('doc.save_state.state').local };
  });
  expect(burst).toEqual({ writes: 0, title: 'Waiting to save to Drive', local: 'Saving' });
  await expect(indicator).toHaveAttribute('title', 'Saving on this device');
  await expect(indicator).not.toHaveClass(/\bsaved\b/);
  await page.evaluate(() => window.releaseJournal());
  await expect.poll(async () => (await session(page)).uncommitted).toBe(0);
  expect((await session(page)).live).toBe(before.live + 6);
  expect(await page.evaluate(() => window.journalWrites())).toEqual(
    Array.from({ length: 6 }, () => ({ reads: ['pending'], pending: [true] })));
  await expect(indicator).toHaveClass(/\bsaved\b/, { timeout: 15_000 });
  expect((await collab(page)).unsealed).toBe(0);
  expect(uploads(mock, id).length).toBeGreaterThan(0);
});

// Deliver the first conflict before PDF.js opens the foreign revision. In the
// second conflict, let PDF.js finish but hold back its editable document.
for (const stage of ['PDF', 'snapshot', 'truncated snapshot']) {
  test(`a Drive revision arriving under the pen waits for lift (${stage})`, async ({ browser, page, context, mock }) => {
    await seedSession(context, mock);
    addScene(mock, 'inline-images');
    const id = sceneId('inline-images');
    const editable = stage !== 'PDF', corrupt = stage === 'truncated snapshot';
    const profile = !editable && process.env.IHN_REVISION_RECEIPT;
    const plain = profile ? await (await import('../perf/pdf-receipt.mjs')).profileRevisionReceipt(page, blankPdf()) : blankPdf();
    await openDoc(page, id);
    if (editable) {
      await stroke(page, line(120, 450));
      await expect(page.locator('#save-indicator')).toHaveClass(/\bsaved\b/, { timeout: 20_000 });
    }
    const original = (await session(page)).live;
    const foreign = editable ? mock.drive.content(id) : plain;
    mock.inject({
      method: 'PATCH', path: `/upload/drive/v3/files/${id}`, query: /uploadType=multipart/, times: 1,
      respond: () => {
        mock.drive.handle({ method: 'PATCH', url: `https://www.googleapis.com/upload/drive/v3/files/${id}?uploadType=media`,
          headers: { authorization: `Bearer ${mock.drive.accounts.get(ANA).token}`, 'content-type': 'application/pdf' }, body: foreign });
        return { status: 412, headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ error: { code: 412 } }) };
      }
    });
    const resume = Promise.withResolvers();
    let arrived = false;
    if (editable) {
      const encoded = (await container(foreign)).keywords.split(';IHN6:')[1].split(';')[0];
      const snapshot = inflateSync(Buffer.from(encoded, 'base64'));
      await page.evaluate(({ expected, corrupt }) => {
        const read = Blob.prototype.arrayBuffer;
        Blob.prototype.arrayBuffer = async function () {
          const data = await read.call(this);
          if (data.byteLength === expected.length && new Uint8Array(data).every((v, i) => v === expected[i])) {
            Blob.prototype.arrayBuffer = read;
            await new Promise(resolve => { window.resumeSnapshot = resolve; });
            if (corrupt) return data.slice(0, -1);
          }
          return data;
        };
      }, { expected: [...snapshot], corrupt });
    } else {
      await page.evaluate(size => {
        window.revisionReads = 0;
        const read = Blob.prototype.arrayBuffer;
        Blob.prototype.arrayBuffer = function () {
          if (this.size === size) window.revisionReads++;
          return read.call(this);
        };
      }, foreign.length);
      mock.inject({
        method: 'GET', path: `/drive/v3/files/${id}`, query: /alt=media/, times: 1,
        respond: async request => {
          arrived = true;
          await resume.promise;
          return mock.drive.handle(request);
        }
      });
    }
    await stroke(page, line(120, 240));
    const box = await page.locator('canvas.page-canvas[data-page="0"]').boundingBox();
    const cdp = await context.newCDPSession(page);
    const pen = (type, x) => cdp.send('Input.dispatchMouseEvent', { type, x: box.x + x, y: box.y + 320,
      button: 'left', buttons: type === 'mouseReleased' ? 0 : 1, pointerType: 'pen', force: 0.6 });
    try {
      if (editable) await page.waitForFunction(() => !!window.resumeSnapshot);
      else await expect.poll(() => arrived, { timeout: 20_000 }).toBe(true);
      await pen('mousePressed', 110);
      if (editable) await page.evaluate(() => window.resumeSnapshot());
      else resume.resolve();
      await expect.poll(async () => (await cmd(page, 'export.upload.state')).deferred).toBe(true);
      await pen('mouseMoved', 175);
      expect((await cmd(page, 'editor.pen.state')).active).toBe(true);
      if (!editable) {
        expect((await cmd(page, 'export.upload.state')).log).not.toContain('merge:Plain');
        if (profile) {
          const receipt = await page.evaluate(() => window.revisionReceipt);
          console.log('Revision receipt', receipt);
          expect(receipt.blob).toBe(foreign.length);
          expect(receipt.message).toBeLessThan(4096);
        }
        expect(await page.evaluate(() => window.revisionReads)).toBe(0);
      }
      await expect(page.locator('#save-indicator')).not.toHaveClass(/\bsaved\b/);
    } finally {
      resume.resolve();
      await pen('mouseReleased', 195);
      await cdp.detach();
    }
    await expect.poll(async () => (await session(page)).live).toBe(original + 2);
    if (corrupt) {
      // Only the first response was truncated. Do not acknowledge that
      // revision or overwrite it before the intact retry can be read.
      await expect.poll(async () => (await cmd(page, 'doc.save_state.state')).phase,
        { intervals: [50, 100, 150] }).toBe('error');
      expect(Buffer.compare(mock.drive.content(id), foreign)).toBe(0);
    }
    await expect(page.locator('#save-indicator')).toHaveClass(/\bsaved\b/, { timeout: 30_000 });
    expect((await cmd(page, 'export.upload.state')).log).toContain(editable ? 'merge:V6' : 'merge:Plain');
    const copies = [...mock.drive.files.values()].filter(f => f.name.endsWith('(recovered Drive version).pdf'));
    expect(copies).toHaveLength(editable ? 0 : 1);
    if (!editable) expect(Buffer.compare(copies[0].revisions.at(-1).data, foreign)).toBe(0);
    if (profile) expect(await page.evaluate(() => window.revisionReleased())).toBe(true);
    await expectPdfRestoresSession(browser, mock, page, id);
  });
}

/** Drive's current PDF of `id` is `body`: its size, and its bytes by file and by revision. An export takes nothing else. */
async function servePdf(page, id, body) {
  const file = url => url.pathname.endsWith('/files/' + id), media = url => url.searchParams.get('alt') === 'media';
  await page.unrouteAll();
  await page.route(url => file(url) && url.searchParams.get('fields') === 'size,headRevisionId',
    route => route.fulfill({ json: { size: String(body.length), headRevisionId: 'served' } }));
  await page.route(url => (file(url) || url.pathname.includes('/files/' + id + '/revisions/')) && media(url),
    route => route.fulfill({ contentType: 'application/pdf', body }));
}

test('Android receives exact PDF slices without copying payloads into main wasm', async ({ browser, mock }) => {
  addScene(mock, 'template');
  const id = sceneId('template');
  const { page, context, problems } = await device(browser, mock, { init: () => {
    const read = Blob.prototype.arrayBuffer, slice = Blob.prototype.slice;
    const slices = new WeakSet();
    let active = false;
    Blob.prototype.slice = function (...args) {
      const part = slice.apply(this, args);
      if (active && args[1] - args[0] === 180000) slices.add(part);
      return part;
    };
    Blob.prototype.arrayBuffer = function () {
      if (slices.has(this)) window.bridge.read += this.size;
      return read.call(this);
    };
    window.InhouseNative = {
      getAppVersion: () => '1.0.29', getAppVersionCode: () => 30, getUpdateState: () => '{}', saveUpdateState() {},
      beginPdfExport() {
        window.bridge = { start: performance.now(), chunks: [], read: 0 };
        active = true;
      },
      appendPdfExportChunk(chunk) { window.bridge.chunks.push(chunk); },
      finishPdfExport() {
        window.bridge.elapsed = performance.now() - window.bridge.start;
        active = false;
        window.handleInhousePdfExportResult({ ok: true });
      }
    };
  } });
  await openDoc(page, id, { app: true });
  const benchmark = !!process.env.IHN_PDF_EXPORT_BENCH;
  const sizes = benchmark ? Array(5).fill(12 * 1024 * 1024 + 1) : [360000, 360001];
  for (const [i, size] of sizes.entries()) {
    const body = Buffer.alloc(size);
    for (let j = 0; j < size; j++) body[j] = (j * 179 + i) % 251;
    await servePdf(page, id, body);
    const name = 'Copy' + i;
    await cmd(page, 'export.user.export', { name });
    await expect.poll(async () => (await cmd(page, 'export.user.state')).log, { timeout: 30_000 }).toContain('native:' + name + '.pdf');
    const result = await page.evaluate(async () => {
      const { chunks, elapsed, read } = window.bridge;
      const bytes = Uint8Array.from(atob(chunks.join('')), c => c.charCodeAt(0));
      const digest = new Uint8Array(await crypto.subtle.digest('SHA-256', bytes));
      return { digest: Array.from(digest), lengths: chunks.map(c => c.length), elapsed, read };
    });
    const { createHash } = await import('node:crypto');
    expect(result.digest).toEqual([...createHash('sha256').update(body).digest()]);
    expect(result.lengths).toEqual(Array.from({ length: Math.ceil(size / 180000) }, (_, n) =>
      4 * Math.ceil(Math.min(size - n * 180000, 180000) / 3)));
    if (benchmark) console.log('Android PDF delivery', result.elapsed, result.read);
    expect.soft(result.read).toBe(0);
  }
  // Abort the second read after a successful first write. Neither a
  // completed download nor a late extra append may escape the failure.
  await page.evaluate(() => {
    const read = FileReader.prototype.readAsDataURL;
    FileReader.prototype.readAsDataURL = function (blob) {
      read.call(this, blob);
      if (blob.size === 180000 && window.bridge.chunks.length === 1) this.abort();
    };
    window.InhouseNative.cancelPdfExport = () => { window.bridge.cancelled = true; };
  });
  await servePdf(page, id, Buffer.alloc(360000));
  await cmd(page, 'export.user.export', { name: 'Interrupted read' });
  await expect.poll(() => page.evaluate(() => window.bridge.cancelled), { timeout: 15_000 }).toBe(true);
  expect(await page.evaluate(() => [window.bridge.chunks.length, 'elapsed' in window.bridge])).toEqual([1, false]);
  expect((await cmd(page, 'export.user.state')).log).toContain('error:Android could not save the PDF');
  expect(problems).toEqual([]);
  await context.close();
});

test('Android binary export waits for every write, ignores stale replies and never retries a failed file as base64', async ({ browser, mock }) => {
  addScene(mock, 'template');
  const id = sceneId('template');
  const { page, context, problems } = await device(browser, mock, { init: () => {
    window.InhouseNative = {
      getAppVersion: () => '1.0.29', getAppVersionCode: () => 30, getUpdateState: () => '{}', saveUpdateState() {},
      beginPdfExport() { window.legacy = true; throw Error('Unexpected base64 export'); }
    };
    window.framesReceived = [];
    window.InhousePdfChannel = {
      postMessage(data) {
        if (typeof data === 'string') { window.cancel = data; return; }
        const view = new DataView(data);
        const job = view.getUint32(0, true), i = view.getUint32(4, true);
        const size = view.getFloat64(8, true), n = view.getUint32(16, true);
        const filename = new TextDecoder().decode(new Uint8Array(data, 20, n));
        const payload = new Uint8Array(data, 20 + n);
        window.framesReceived.push({ job, i, size, filename, length: payload.length, valid: payload.every((v, k) => v === ((180000 * i + k) % 251)) });
        const ack = job + ':' + i;
        window.ack = ok => this.onmessage({ data: ok ? ack : '!' + ack });
        this.onmessage({ data: job + ':' + (i - 1) });
      }
    };
  } });
  await openDoc(page, id, { app: true });
  const body = Buffer.alloc(360003);
  for (let i = 0; i < body.length; i++) body[i] = i % 251;
  await servePdf(page, id, body);
  const state = () => cmd(page, 'export.user.state');
  const frame = async n => {
    await page.waitForFunction(count => window.framesReceived.length >= count || window.legacy, n, { timeout: 15_000 });
    expect(await page.evaluate(() => !!window.legacy)).toBe(false);
    return page.evaluate(() => window.framesReceived.at(-1));
  };
  await cmd(page, 'export.user.export', { name: 'Física' });
  const first = await frame(1);
  expect(first).toMatchObject({ i: 0, size: body.length, length: 180000, filename: 'Física.pdf', valid: true });
  await page.evaluate(() => window.ack(false));
  await expect.poll(async () => (await state()).log).toContain('error:Android could not save the PDF');
  expect(await page.evaluate(() => window.cancel)).toBe('cancel:' + first.job);
  await cmd(page, 'export.user.export', { name: 'Física' });
  const second = await frame(2);
  expect(second.job).not.toBe(first.job);
  await page.evaluate(job => window.InhousePdfChannel.onmessage({ data: job + ':0' }), first.job);
  await page.waitForTimeout(100);
  expect(await page.evaluate(() => window.framesReceived.length)).toBe(2);
  for (const i of [1, 2]) {
    await page.evaluate(() => window.ack(true));
    expect(await frame(2 + i)).toEqual({ job: second.job, i, size: body.length, length: i === 1 ? 180000 : 3, filename: '', valid: true });
  }
  expect((await state()).log).not.toContain('native:Física.pdf');
  await page.evaluate(() => window.ack(true));
  await expect.poll(async () => (await state()).log).toContain('native:Física.pdf');
  expect(await page.evaluate(() => !!window.legacy)).toBe(false);
  expect(problems).toEqual([]);
  await context.close();
});
