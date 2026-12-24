// Start on Home with a pending synthetic migration. Never open the files until
// both PDFs have reached the Drive mock, then check a clean web client as well.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import fs from 'node:fs/promises';
import path from 'node:path';
import zlib from 'node:zlib';
import { seedSession, ANA } from '../../tests/v6/mock/fixtures.mjs';

export const scenes = ['inline-images', 'template'];

async function fixture() {
  const dir = process.env.IHN_DEVICE_FIXTURE;
  assert.ok(dir, 'set IHN_DEVICE_FIXTURE to a new upgrade-profile.mjs fixture');
  const bytes = await fs.readFile(path.join(dir, 'expected.json'));
  const spec = JSON.parse(bytes);
  assert.equal(spec.origin, 'https://inhousenotes.com');
  assert.deepEqual(spec.documents.map(d => d.docId).sort(), scenes.map(s => 'scene-' + s));
  assert.ok(spec.documents.every(d => d.account === ANA && d.added === 4 && !d.missing));
  assert.equal(spec.assets.length, 2);
  const copy = process.env.IHN_DEVICE_COPY;
  if (copy) {
    // Match the exact reference to the install-over report. Reject arbitrary
    // stores and interrupted migrations that did not reach both checks.
    const mode = path.basename(copy);
    assert.ok(['offline', 'online'].includes(mode));
    const proof = JSON.parse(await fs.readFile(path.join(path.dirname(copy), 'upgrade.json'), 'utf8'));
    assert.equal(proof.sourceUnchanged, true);
    assert.equal(proof.uidPreserved, true);
    assert.equal(proof.referenceSha256, createHash('sha256').update(bytes).digest('hex'));
    assert.deepEqual(proof.checkedAfter, ['offline', 'online']);
    spec.android = { mode, sourceRun: proof.sourceRun, candidateSha256: proof.candidateSha256,
      interrupted: proof.interrupted };
  }
  return spec;
}

export function readPdf(reader, data) {
  return reader.evaluate(async b64 => {
    const bytes = Uint8Array.from(atob(b64), c => c.charCodeAt(0));
    const pdf = await window.pdfjsLib.getDocument({ data: bytes, isEvalSupported: false }).promise;
    try {
      const files = Object.values(await pdf.getAttachments() || {});
      const assets = [];
      for (const f of files) {
        const hash = new Uint8Array(await crypto.subtle.digest('SHA-256', f.content));
        assets.push({ name: f.filename, size: f.content.byteLength,
          isPng: Array.from(f.content.subarray(0,8)).join(',') === '137,80,78,71,13,10,26,10',
          hash: Array.from(hash, b => b.toString(16).padStart(2, '0')).join('') });
      }
      const page = await pdf.getPage(1);
      const viewport = page.getViewport({ scale: 0.75 });
      const canvas = document.createElement('canvas');
      canvas.width = Math.ceil(viewport.width);
      canvas.height = Math.ceil(viewport.height);
      const context = canvas.getContext('2d');
      await page.render({ canvasContext: context, viewport }).promise;
      const pixels = context.getImageData(0, 0, canvas.width, canvas.height).data;
      let dark = 0;
      for (let i=0; i<pixels.length; i+=4) if (Math.max(pixels[i],pixels[i+1],pixels[i+2]) < 160) dark++;
      return { pages: pdf.numPages, dark, keywords: (await pdf.getMetadata()).info.Keywords, assets };
    } finally { await pdf.destroy(); }
  }, data.toString('base64'));
}

async function inspect(reader, data, doc, native) {
  const result = await readPdf(reader, data);
  assert.ok(result.dark > 5, 'blank rendered PDF');
  assert.equal(result.pages, doc.pages);
  const encoded = result.keywords?.split(';IHN6:')[1]?.split(';')[0];
  assert.ok(encoded, 'missing editable revision for ' + doc.docId);
  const raw = zlib.inflateSync(Buffer.from(encoded, 'base64'), { maxOutputLength: 16 << 20 });
  const [decoded] = await native([['read.snapshot', raw.toString('base64')]]);
  assert.equal(decoded.pages, doc.pages);
  assert.equal(decoded.fingerprint, doc.snapshot, 'uploaded PDF differs from the original offline revision of ' + doc.docId);
  return { bytes: data.length, darkPixels: result.dark, pages: result.pages, assets: result.assets };
}

// A clean web client must be able to reopen the PDFs without using the
// collaboration channel to fill in missing content from another file.
async function freshWeb(browser, mock, url, doc) {
  const ctx = await browser.newContext({ serviceWorkers: 'block' });
  try {
    await mock.install(ctx);
    await seedSession(ctx, mock);
    await ctx.route(/\/files\/[^/?]+\?.*alt=media/, r =>
      r.request().url().includes('/files/' + doc.docId + '?') ? r.fallback() : r.abort());
    const page = await ctx.newPage();
    const errors = [];
    page.on('pageerror', e => errors.push(e.message));
    await page.goto(url + '/?drive=' + doc.docId + '&e2e=1');
    await page.waitForFunction(doc => {
      const api = window.__IHN_TEST_API__;
      if (!api?.ready()) return false;
      const s = api.cmd('doc.session.state');
      return s.docId === doc.docId && !s.missing && !s.failed && s.snapshot === doc.snapshot;
    }, doc, { timeout: 30_000 });
    const reopened = await page.evaluate(() => window.__IHN_TEST_API__.cmd('doc.session.state'));
    for (const key of ['account', 'pages', 'live', 'vv', 'snapshot', 'missing']) {
      assert.equal(reopened[key], doc[key], key + ' changed in ' + doc.docId);
    }
    assert.deepEqual(errors, []);
  } finally { await ctx.close(); }
}

export async function upgraded({ mock, url, native, init, wait, restartOffline, openReader, commit, dirty, variant }) {
  const spec = await fixture();
  const ids = spec.documents.map(d => d.docId);
  const original = new Map(ids.map(id => [id, Buffer.from(mock.drive.content(id))]));
  const blockedId = 'scene-inline-images';
  const healthyId = 'scene-template';
  const denial = variant === '--denied-pdf' ? mock.inject({
    method: 'PATCH', path: '/upload/drive/v3/files/' + blockedId, status: 403,
    reason: 'insufficientFilePermissions', message: 'File is temporarily read-only', times: Infinity
  }) : null;
  const started = Date.now();
  const folder = await init();
  if (folder) {
    assert.match(folder, /^1Mock[A-Za-z0-9]+$/);
    if (variant !== '--lost-folder') {
      mock.drive.addFile({ id: folder, name: 'Inhouse Notes sync', owner: ANA,
        mimeType: 'application/vnd.google-apps.folder', appProperties: { ihn6Kind: 'sync-folder' } });
    }
  } else assert.notEqual(variant, '--lost-folder', 'fixture has no cached sync folder');
  await wait('signed in on native Home', async () => {
    const [account, shell] = await native([['auth.state', []], ['shell.state', []]]);
    return account?.signedIn && shell?.view === 'home';
  });
  const done = new Set();
  const observations = {};
  let restarted = false;
  const restart = async () => {
    assert.equal(restarted, false);
    restarted = true;
    mock.offline = true;
    await restartOffline();
    await wait('restored Home offline', async () => {
      const [shell] = await native([['shell.state', []]]);
      return shell?.view === 'home' && shell?.offline;
    });
    mock.offline = false;
    await native([], true);
  };
  if (denial) {
    await wait('healthy Home PDF while neighbor is denied', async () => {
      const [jobs, shell] = await native([['export.headless.state', []], ['shell.state', []]]);
      assert.equal(shell.view, 'home');
      assert.ok(Buffer.from(mock.drive.content(blockedId)).equals(original.get(blockedId)), 'denied PDF was modified');
      assert.ok(!jobs.done.includes(blockedId), 'denied PDF falsely marked complete');
      if (!jobs.done.includes(healthyId)) return false;
      assert.ok(denial.hits, 'test did not reject any PDF');
      assert.ok(!Buffer.from(mock.drive.content(healthyId)).equals(original.get(healthyId)));
      done.add(healthyId);
      observations.healthyMs = Date.now() - started;
      observations.denials = denial.hits;
      observations.firstErrors = jobs.errors;
      return true;
    }, 105_000);
    mock.clearInjections();
    await restart();
  }
  let previous;
  await wait('automatic native Home uploads after migration', async () => {
    const [jobs, shell] = await native([['export.headless.state', []], ['shell.state', []]]);
    assert.equal(shell.view, 'home');
    if (variant === '--home-restart-ack' && !restarted) {
      const saved = mock.calls.find(c => c.method === 'PATCH' && c.path === '/upload/drive/v3/files/' + blockedId && c.status === 200);
      if (saved) {
        assert.ok(!jobs.done.includes(blockedId), 'premature completion before acknowledgement');
        observations.interruptedAfterMs = Date.now() - started;
        await restart();
        return false;
      }
    }
    if (process.env.IHN_STRESS_DEBUG) {
      const current = [jobs.running, jobs.checks, jobs.queue, jobs.done, shell.offline].join('/');
      if (current !== previous) {
        const [session, status, collab] = await native([
          ['doc.session.state', []], ['doc.save_state.state', []], ['collab.state', []]
        ]);
        console.error('queue', current, session?.docId, status?.phase, collab?.active, 'calls', mock.calls.length);
        if (jobs.checks === 2 || jobs.checks === 3) {
          const [state] = await native([['export.upload.state', []]]);
          console.error('stage', JSON.stringify({state,status,collab}).slice(0,1600));
          console.error('history', mock.calls.slice(-16).map(c => [c.method, c.path, c.status].join(' ')).join('|'));
        }
        previous = current;
      }
    }
    if (jobs.errors.length) {
      const dropped = mock.calls.filter(c => c.method === 'POST' && c.path === '/upload/drive/v3/files' && c.status === 404).length;
      throw Error(jobs.errors.join(', ') + ' (failed file creations with 404: ' + dropped + ')');
    }
    for (const id of jobs.done) {
      if (!ids.includes(id)) continue;
      assert.ok(!Buffer.from(mock.drive.content(id)).equals(original.get(id)), 'false saved state on ' + id);
      done.add(id);
    }
    return done.size === ids.length && !jobs.running;
  }, 105_000);
  if (variant === '--home-restart-ack' || denial) assert.equal(restarted, true);
  const elapsed = Date.now() - started;
  const published = new Map();
  for (const id of ids) {
    assert.ok(mock.calls.some(c => c.method === 'PATCH' && c.path === '/upload/drive/v3/files/' + id && c.status === 200));
    assert.equal(mock.drive.file(id).appProperties.ihn6, '1');
    published.set(id, Buffer.from(mock.drive.content(id)));
  }
  const { browser, reader } = await openReader();
  const output = {};
  const images = [];
  for (const doc of spec.documents) {
    const pdf = await inspect(reader, published.get(doc.docId), doc, native);
    for (const image of pdf.assets) {
      assert.equal(image.name, 'IHN6-' + image.hash);
      // Version history entries are also content-addressed attachments.
      if (image.isPng) images.push({ size: image.size, hash: image.hash });
    }
    output[doc.docId] = { pages: pdf.pages, bytes: pdf.bytes, darkPixels: pdf.darkPixels,
      assets: pdf.assets.length, added: doc.added, live: doc.live };
  }
  const ordered = (a, b) => a.hash.localeCompare(b.hash);
  assert.deepEqual(images.sort(ordered), spec.assets.map(a => ({ hash: a.sha256, size: a.size })).sort(ordered));
  for (const doc of spec.documents) await freshWeb(browser, mock, url, doc);
  console.log(JSON.stringify({ variant, commit, dirty, elapsed, android: spec.android || null,
    scope: 'Rust engine on a private copy, mock Drive, fresh Chromium clients after upload. No real account or Android renderer.',
    ...(restarted ? { observations } : {}), uploaded: output }, null, 2));
}
