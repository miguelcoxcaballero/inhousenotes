// Race a native automatic upload against an actual offline export from a
// separate web editor. Drive applies normal generation checks. No forced 412.
import assert from 'node:assert/strict';
import fs from 'node:fs/promises';
import vm from 'node:vm';
import zlib from 'node:zlib';
import { differentAttachment, storedPictures } from './embedded.mjs';
import { ANA } from '../../tests/v6/mock/fixtures.mjs';
import { freshWeb, readPdf } from './upgrade-home.mjs';

export const races = ['--race-image', '--race-erase', '--race-both', '--race-damage', '--open-picture', '--open-damage'];

async function erase(page, ctx, cmd, at) {
  await page.click('#btn-eraser');
  assert.equal((await cmd('editor.input.state')).tool, 'eraser-stroke');
  const cdp = await ctx.newCDPSession(page);
  for (const [type, y, buttons] of [['mousePressed', 298, 1], ['mouseMoved', 356, 1], ['mouseReleased', 356, 0]]) {
    const [x, py] = at(218, y);
    await cdp.send('Input.dispatchMouseEvent', { type, x, y: py, button: 'left', buttons,
      clickCount: 1, pointerType: 'pen', force: 0.62 });
  }
  // Keep the CDP session attached until this offline context closes.
  await page.waitForFunction(() => window.__IHN_TEST_API__.cmd('doc.session.state').live === 1,
    undefined, { timeout: 5000 });
}

async function paste(page, at) {
  await page.mouse.move(...at(450, 480));
  const result = await page.evaluate(async () => {
    const canvas = document.createElement('canvas');
    canvas.width = 200;
    canvas.height = 100;
    const c = canvas.getContext('2d');
    c.fillStyle = '#ff0000';
    c.fillRect(0, 0, canvas.width, canvas.height);
    const png = await new Promise(ok => canvas.toBlob(ok, 'image/png'));
    const bytes = await png.arrayBuffer();
    const hash = new Uint8Array(await crypto.subtle.digest('SHA-256', bytes));
    const data = new DataTransfer();
    data.items.add(new File([bytes], 'offline.png', { type: 'image/png' }));
    const e = new ClipboardEvent('paste', { clipboardData: data, bubbles: true, cancelable: true });
    document.body.dispatchEvent(e);
    return { took: e.defaultPrevented, hash: Array.from(hash, b => b.toString(16).padStart(2, '0')).join('') };
  });
  assert.equal(result.took, true, 'web editor did not consume the image');
  return result.hash;
}

async function independentWebCopy({ ctx, page, cmd, remove, image, webMock }) {
  const box = await page.locator('canvas.page-canvas[data-page="0"]').boundingBox();
  assert.ok(box?.width > 0);
  const at = (x, y) => [box.x + x * box.width / 794, box.y + y * box.height / 1123];
  if (remove) await erase(page, ctx, cmd, at);
  const hash = image ? await paste(page, at) : null;
  await page.waitForFunction(n => {
    const s = window.__IHN_TEST_API__.cmd('doc.session.state');
    return s.live === n && !s.uncommitted && !s.failed && !s.missing;
  }, 2 - Number(remove) + Number(image), { timeout: 10_000 });
  const offline = await cmd('doc.session.state');
  assert.equal(await page.evaluate(() => navigator.onLine), false);
  assert.notEqual((await cmd('doc.save_state.state')).phase, 'saved');
  webMock.offline = false;
  await ctx.setOffline(false);
  await page.waitForFunction(() => window.__IHN_TEST_API__.cmd('doc.save_state.state').phase === 'saved',
    undefined, { timeout: 60_000 });
  const doc = await cmd('doc.session.state');
  assert.equal(doc.live, offline.live);
  const pdf = Buffer.from(webMock.drive.content(doc.docId));
  await ctx.close();
  return { pdf, hash, doc };
}

// The producer is closed before either fresh reader opens the file. The
// native reader starts with an empty SQLite database, the web reader with
// a separate context and no access to the producer's relay.
export async function freshAttachments({ variant, id, ctx, page, browser, native, cmd, wait, mock, webMock, url, pdfReader, startNative }) {
  const damaged = variant === '--open-damage';
  webMock.offline = true;
  await ctx.setOffline(true);
  const { pdf, hash, doc } = await independentWebCopy({ ctx, page, cmd, remove: false, image: true, webMock });
  const reader = await pdfReader();
  const valid = await readPdf(reader, pdf);
  assert.ok(valid.red > 2000 && valid.assets.some(a => a.name === 'IHN6-' + hash && a.hash === hash));
  const supplied = damaged ? await differentAttachment(reader, pdf, hash) : pdf;
  replaceOnDrive(mock, id, supplied);
  return storedPictures({ browser, mock, url, id, startNative, native, wait, damaged, hash, doc });
}

async function verify({ reader, native, bytes, expected, hash, remove, local, web }) {
  const rendered = await readPdf(reader, bytes);
  assert.equal(rendered.pages, 1);
  assert.ok(rendered.dark > 5, 'no pen ink');
  if (hash) {
    const png = rendered.assets.filter(a => a.isPng);
    assert.equal(png.length, 1, 'missing or duplicated attachment');
    assert.equal(png[0].name, 'IHN6-' + hash);
    assert.equal(png[0].hash, hash);
    assert.ok(rendered.red > 2000, 'embedded image missing from rendered page');
  }
  const payload = rendered.keywords?.split(';IHN6:')[1]?.split(';')[0];
  assert.ok(payload, 'no editable revision');
  const raw = zlib.inflateSync(Buffer.from(payload, 'base64'), { maxOutputLength: 16 << 20 }).toString('base64');
  const [decoded] = await native([['read.snapshot', raw, web.vv]]);
  if (local) await native([['read.snapshot', raw, local.vv]]);
  assert.equal(decoded.fingerprint, expected.snapshot);
  assert.equal(decoded.live, expected.live);
  assert.equal(decoded.images, Number(!!hash));
  assert.deepEqual(decoded.strokes, [2 - Number(remove), Number(!!local), 0],
    'original strokes or independent native stroke differ');
  return { bytes: bytes.length, live: decoded.live, attachments: rendered.assets.length, redPixels: rendered.red };
}

export async function driveRace({ variant, id, name, ctx, page, browser, native, cmd, wait, gate,
    mock, webMock, url, pdfReader, original, enqueue }) {
  const remove = variant !== '--race-image';
  const image = variant !== '--race-erase';
  const remote = () => Buffer.from(mock.drive.content(id));
  mock.offline = webMock.offline = true;
  await ctx.setOffline(true);
  await native([], false);
  await native([['editor.view.edit', []]]);
  assert.equal((await native([['doc.session.stroke', []]]))[0], true);
  let local;
  await wait('durable offline native pen stroke', async () => {
    const [s, save] = await native([['doc.session.state', []], ['doc.save_state.state', []]]);
    assert.notEqual(save.phase, 'saved');
    local = s;
    return s.live === 3 && !s.uncommitted && !s.failed;
  });
  const { pdf, hash, doc: web } = await independentWebCopy({ ctx, page, cmd, remove, image, webMock });
  const reader = await pdfReader();
  await verify({ reader, native, bytes: pdf, expected: web, hash, remove, web });
  gate.arm();
  mock.offline = false;
  await native([], true);
  await wait('native PDF request between check and upload', async () => {
    const [save] = await native([['doc.save_state.state', []]]);
    assert.notEqual(save.phase, 'saved');
    return gate.hit();
  }, 35_000);
  assert.ok(remote().equals(original), 'the server already changed before conflict injection');
  // Simulate replacing the file via the Drive desktop client, separately
  // from Notes sync. This uploads only the web editor's actual PDF bytes.
  const damaged = variant === '--race-damage';
  const competing = damaged ? await differentAttachment(reader, pdf, hash) : pdf;
  replaceOnDrive(mock, id, competing);
  const started = Date.now();
  const rejected = await gate.release();
  assert.deepEqual(rejected.map(r => r.status), [412], 'stale PDF must not replace the other device edit');
  assert.ok(remote().equals(competing));
  enqueue(rejected);
  if (damaged) {
    // A real source can become available later. Until then an upload
    // must not certify or propagate the impostor under the original key.
    while (Date.now() - started < 8_000) {
      const current = remote();
      const [s, save] = await native([['doc.session.state', []], ['doc.save_state.state', []]]);
      if (!current.equals(competing) || save.phase === 'saved') {
        const rendered = await readPdf(reader, current);
        const asset = rendered.assets.find(a => a.name === 'IHN6-' + hash);
        let phase = save.phase;
        const until = Date.now() + 2000;
        while (asset?.hash !== hash && phase !== 'saved' && Date.now() < until) {
          await new Promise(resolve => setTimeout(resolve, 25));
          phase = (await native([['doc.save_state.state', []]]))[0].phase;
        }
        if (process.env.IHN_STRESS_DEBUG) console.error('early publication', { phase, changed: !current.equals(competing),
          live: s.live, missing: s.missing, redPixels: rendered.red, expected: hash, actual: asset?.hash });
        // No revision has the picture: the edits may be published without it, but never as saved, and never with
        // other bytes under its name (REPRODUCTIONS.md).
        assert.ok(asset ? asset.hash === hash : phase !== 'saved', 'corrupt image accepted before a verified source was available');
        break;
      }
      await new Promise(resolve => setTimeout(resolve, 30));
    }
    replaceOnDrive(mock, id, pdf);
  }
  let confirmed, published;
  await wait('automatic native reconciliation after real 412', async () => {
    const before = remote();
    const [s, save, collab] = await native([
      ['doc.session.state', []], ['doc.save_state.state', []], ['collab.state', []]
    ]);
    assert.equal(s.docId, id);
    assert.equal(s.failed, false);
    if (save.phase !== 'saved') return false;
    assert.equal(s.live, web.live + 1, 'green before merging both edits');
    assert.equal(s.missing, 0, 'green while an image is unavailable');
    assert.equal(collab.unsealed, 0, 'green while a stroke is unsealed');
    assert.ok(!before.equals(pdf), 'green while Drive has only the web edit');
    confirmed = s;
    published = before;
    return true;
  }, 100_000);
  const elapsed = Date.now() - started;
  const uploaded = await verify({ reader, native, bytes: published, expected: confirmed, hash, remove, local, web });
  mock.offline = true;
  await native([], false, true);
  await wait('offline restart', async () => {
    const [s] = await native([['shell.state', []]]);
    return s?.view === 'home' && s.offline;
  });
  assert.equal((await native([['doc.open.open', { id, name }]]))[0], true);
  await wait('reopen the merged revision offline', async () => {
    const [s, opening] = await native([['doc.session.state', []], ['doc.open.state', []]]);
    if (s?.docId !== id || opening.busy || !s.writable || s.missing) return false;
    assert.equal(s.failed, false);
    assert.equal(s.snapshot, confirmed.snapshot);
    assert.equal(s.live, confirmed.live);
    return true;
  });
  mock.offline = false;
  await freshWeb(browser, mock, url, confirmed);
  return { elapsed, uploaded, rejected: rejected.length, scope:
    'Independent offline edits, real web PDF replaces the mock Drive file between native preflight and PATCH. Automatic native merge, cold native and web readers.' };
}

function replaceOnDrive(mock, id, pdf) {
  const path = '/upload/drive/v3/files/' + id;
  const reply = mock.drive.handle({ method: 'PATCH', url: 'https://www.googleapis.com' + path + '?uploadType=media',
    headers: { authorization: 'Bearer ' + mock.drive.issueToken(ANA), 'content-type': 'application/pdf' }, body: pdf });
  assert.equal(reply.status, 200);
  assert.ok(Buffer.from(mock.drive.content(id)).equals(pdf));
}

export const foreignModes = ['--foreign', '--foreign-denied', '--foreign-ack'];
const recovered = ' (recovered Drive version).pdf';
const isCopy = body => body.includes(Buffer.from(recovered));

export function interceptCopy(variant) {
  let copies = 0;
  return {
    observe(request, reply) {
      if (request.method === 'POST' && reply.status === 200 &&
          new URL(request.url).pathname === '/upload/drive/v3/files' && isCopy(Buffer.from(request.body, 'base64'))) {
        copies++;
        if (copies === 1 && variant === '--foreign-ack') return { id: request.id, status: -2 };
      }
      return reply;
    },
    count: () => copies,
  };
}

async function replacementPdf() {
  const realm = vm.createContext({});
  vm.runInContext(await fs.readFile(new URL('../../vendor/pdf-lib/pdf-lib.min.js', import.meta.url), 'utf8'), realm);
  const pdf = await realm.PDFLib.PDFDocument.create();
  pdf.setTitle('Independent Drive revision');
  pdf.addPage().drawRectangle({ x: 120, y: 180, width: 140, height: 85 });
  pdf.addPage().drawCircle({ x: 80, y: 80, size: 60 });
  return Buffer.from(await pdf.save({ useObjectStreams: false }));
}

// SYNC §15.1 requires a byte-exact sibling before replacing a plain PDF.
export async function foreign({ variant, id, name, mock, native, wait, gate, copy, original, enqueue, finish }) {
  const remote = () => Buffer.from(mock.drive.content(id));
  mock.offline = true;
  await native([], false);
  await native([['editor.view.edit', []]]);
  assert.equal((await native([['doc.session.stroke', []]]))[0], true);
  let durable;
  await wait('durable offline edit before replacement', async () => {
    const [s, save] = await native([['doc.session.state', []], ['doc.save_state.state', []]]);
    assert.notEqual(save.phase, 'saved');
    durable = s.vv;
    return s.live === 3 && !s.uncommitted && !s.failed;
  });
  const pdf = await replacementPdf();
  const parents = mock.drive.file(id).parents.slice();
  assert.equal(parents.length, 1);
  gate.arm();
  mock.offline = false;
  await native([], true);
  await wait('native upload pending', async () => { await native(); return gate.hit(); });
  assert.ok(remote().equals(original));
  replaceOnDrive(mock, id, pdf);
  const started = Date.now();
  const denied = variant === '--foreign-denied' ? mock.inject({
    method: 'POST', path: '/upload/drive/v3/files', when: req => isCopy(req.body), status: 403,
    reason: 'insufficientFilePermissions', times: 1
  }) : null;
  const rejected = await gate.release();
  assert.deepEqual(rejected.map(r => r.status), [412]);
  enqueue(rejected);
  const siblingName = name.slice(0, -4) + recovered;
  const siblings = () => [...mock.drive.files.values()].filter(f => f.name === siblingName && !f.trashed);
  let confirmed, published;
  await wait('plain PDF preserved and native revision saved', async () => {
    const before = remote();
    const [s, save] = await native([['doc.session.state', []], ['doc.save_state.state', []]]);
    assert.equal(s.docId, id);
    assert.equal(s.live, 3);
    assert.equal(s.failed, false);
    if (!before.equals(pdf)) {
      assert.ok(siblings().some(file => Buffer.from(mock.drive.content(file.id)).equals(pdf)),
        'foreign revision overwritten before preserving it');
    }
    if (save.phase !== 'saved') return false;
    assert.ok(!before.equals(pdf), 'reported green without uploading the native edit');
    confirmed = s;
    published = before;
    return true;
  }, 105_000);
  const elapsed = Date.now() - started;
  if (denied) assert.equal(denied.hits, 1);
  const uploaded = await finish(published, confirmed, durable);
  const files = siblings();
  assert.ok(files.length && copy.count(), 'missing recovery file');
  for (const file of files) {
    assert.ok(Buffer.from(mock.drive.content(file.id)).equals(pdf), 'recovered file differs');
    assert.deepEqual(file.parents, parents, 'recovered file is outside the original folder');
  }
  assert.equal(files.length, 1, 'repeated recovery produced duplicate copies');
  return { elapsed, uploaded, preserved: pdf.length, siblings: files.length, denied: denied?.hits || 0,
    scope: 'Plain replacement in mock Drive after preflight. Verify the recovered sibling before overwrite, then the native edit.' };
}
