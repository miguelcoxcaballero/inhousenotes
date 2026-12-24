// Start on Home with a pending synthetic migration. Except in the handoff
// tests, keep the editor closed until both PDFs have reached the Drive mock.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import fs from 'node:fs/promises';
import path from 'node:path';
import zlib from 'node:zlib';
import { resume } from './resume.mjs';
import { workerProbe } from './worker.mjs';
import { identityCheck } from './identity.mjs';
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
      let dark = 0, red = 0;
      for (let i=0; i<pixels.length; i+=4) {
        if (Math.max(pixels[i],pixels[i+1],pixels[i+2]) < 160) dark++;
        if (pixels[i] > 220 && pixels[i+1] < 32 && pixels[i+2] < 32) red++;
      }
      return { pages: pdf.numPages, dark, red, keywords: (await pdf.getMetadata()).info.Keywords, assets };
    } finally { await pdf.destroy(); }
  }, data.toString('base64'));
}

async function inspect(reader, data, doc, native, durable) {
  const result = await readPdf(reader, data);
  assert.ok(result.dark > 5, 'blank rendered PDF');
  assert.equal(result.pages, doc.pages);
  const encoded = result.keywords?.split(';IHN6:')[1]?.split(';')[0];
  assert.ok(encoded, 'missing editable revision for ' + doc.docId);
  const raw = zlib.inflateSync(Buffer.from(encoded, 'base64'), { maxOutputLength: 16 << 20 });
  const [decoded] = await native([['read.snapshot', raw.toString('base64'), durable]]);
  assert.equal(decoded.pages, doc.pages);
  assert.equal(decoded.fingerprint, doc.snapshot, 'uploaded PDF differs from the original offline revision of ' + doc.docId);
  return { bytes: data.length, darkPixels: result.dark, pages: result.pages, assets: result.assets,
    strokes: decoded.strokes, live: decoded.live };
}

// A clean web client must be able to reopen the PDFs without using the
// collaboration channel to fill in missing content from another file.
export async function freshWeb(browser, mock, url, doc) {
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

async function verifyUploads({ spec, done, refused, mock, openReader, native, url, isolation }) {
  const published = new Map();
  const completed = spec.documents.filter(doc => done.has(doc.docId));
  for (const id of done) {
    assert.ok(mock.calls.some(c => c.method === 'PATCH' && c.path === '/upload/drive/v3/files/' + id && c.status === 200));
    assert.equal(mock.drive.file(id).appProperties.ihn6, '1');
    published.set(id, Buffer.from(mock.drive.content(id)));
  }
  const { browser, reader } = await openReader();
  if (isolation) {
    isolation.initial.revisions = [];
    for (const { id, bytes, writer } of isolation.writes) {
      // Inspect a copy of the exact PDF received before restoring the
      // owner. A later successful owner's upload cannot hide a prior one.
      const doc = spec.documents.find(d => d.docId === id);
      const pdf = await inspect(reader, bytes, doc, native, doc.vv);
      const png = pdf.assets.filter(f => f.isPng).map(f => f.hash).sort();
      if (id === 'scene-inline-images') assert.deepEqual(png, spec.assets.map(a => a.sha256).sort());
      isolation.initial.revisions.push({ document: id, writer, bytes: pdf.bytes, images: png.length,
        live: pdf.live, sameRevisionAsOwner: true });
    }
  }
  const output = {};
  const images = [];
  for (const doc of completed) {
    const pdf = await inspect(reader, published.get(doc.docId), doc, native);
    for (const image of pdf.assets) {
      assert.equal(image.name, 'IHN6-' + image.hash,
        'Drive upload marked complete with mismatched attachment in ' + doc.docId +
        ' (' + image.name + ' contains SHA-256 ' + image.hash + ')');
      // Version history entries are also content-addressed attachments.
      if (image.isPng) images.push({ size: image.size, hash: image.hash });
    }
    output[doc.docId] = { pages: pdf.pages, bytes: pdf.bytes, darkPixels: pdf.darkPixels,
      assets: pdf.assets.length, added: doc.added, live: doc.live };
  }
  const ordered = (a, b) => a.hash.localeCompare(b.hash);
  const onlyNeighbor = isolation?.initial.editor && !done.has('scene-inline-images');
  const expected = refused || onlyNeighbor ? [] : spec.assets.map(a => ({ hash: a.sha256, size: a.size }));
  assert.deepEqual(images.sort(ordered), expected.sort(ordered));
  for (const doc of completed) await freshWeb(browser, mock, url, doc);
  return output;
}

export async function upgraded({ background, otherAccount, mock, url, native, init, wait, restartOffline, openReader, commit, dirty, variant, gate, enqueue }) {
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
  if (background && gate) {
    return resume({ background, mock, url, native, wait, openReader, commit, dirty, variant, gate, enqueue,
      blockedId, healthyId, spec, original, started, inspect, freshWeb });
  }
  if (background) {
    const isolation = background.scenario ? await identityCheck({ ...background, restore: background.restart,
      native, wait, original, mock, started }) : undefined;
    const { attempts, drained } = await workerProbe({ ...background, mock, variant, wait, native, original, ids, blockedId, started });
    const output = drained ? await verifyUploads({ spec, done: new Set(ids), refused: false, mock, openReader, native, url, isolation }) : null;
    console.log(JSON.stringify({ variant, commit, dirty, android: spec.android || null, drained, attempts, uploaded: output, isolation: isolation?.initial,
      config: background.config, inspection: !!process.env.IHN_WORKER_INSPECT,
      scope: 'Rust worker without a window. Private store, mock Drive, Android background service protocol, cold web reopen on success. WorkManager scheduling and Android graphics excluded.' }, null, 2));
    if (isolation) {
      assert.ok(isolation.initial.intact, 'the other account uploaded a PDF from the first account’s queue');
      assert.equal(isolation.initial.firstUnexpected, null, 'the other account acted on a private outbox');
      assert.ok(background.scenario.calls.every(c => c.identity === 'owner' || !c.write));
    }
    assert.ok(drained, 'headless engine did not finish its uploads. See the completion report.');
    return;
  }
  const isolation = otherAccount ? await identityCheck({ ...otherAccount, activity: true, enqueue, spec,
    native, wait, original, mock, started }) : undefined;
  await wait('signed in on native Home', async () => {
    const [account, shell] = await native([['auth.state', []], ['shell.state', []]]);
    return account?.signedIn && shell?.view === 'home';
  });
  if (gate) {
    return handoff({ mock, url, native, wait, openReader, commit, dirty, variant, gate, enqueue,
      blockedId, healthyId, spec, original, started });
  }
  const done = new Set();
  const mediaFault = variant.endsWith('-image');
  let refused = false;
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
    if (mediaFault && jobs.errors.length && jobs.errors.every(e => e.startsWith(blockedId + ':'))) {
      // A refused export protects the cloud copy. The pending item must
      // not be marked complete or prevent the other document from saving.
      assert.ok(!jobs.done.includes(blockedId), 'damaged document marked successful');
      assert.ok(!mock.calls.some(c => c.method === 'PATCH' &&
        c.path === '/upload/drive/v3/files/' + blockedId && c.status === 200), 'damaged PDF overwritten before error');
      assert.ok(original.get(blockedId).equals(Buffer.from(mock.drive.content(blockedId))));
      observations.errors = jobs.errors;
      refused = true;
    } else if (jobs.errors.length) {
      const dropped = mock.calls.filter(c => c.method === 'POST' && c.path === '/upload/drive/v3/files' && c.status === 404).length;
      throw Error(jobs.errors.join(', ') + ' (failed file creations with 404: ' + dropped + ')');
    }
    for (const id of jobs.done) {
      if (!ids.includes(id)) continue;
      assert.ok(!Buffer.from(mock.drive.content(id)).equals(original.get(id)), 'false saved state on ' + id);
      done.add(id);
    }
    if (isolation?.initial.editor && !jobs.running && done.has(healthyId)) {
      // If opening the shared file changed the local record's account,
      // the original owner's queue can now appear empty. Preserve that
      // evidence before enforcing all the ownership assertions below.
      const [restored] = await native([['store.upgraded', []]]);
      isolation.initial.editor.restored = restored;
      isolation.initial.editor.ownerCompleted = done.has(blockedId);
      isolation.initial.editor.cloudUnchanged = original.get(blockedId).equals(Buffer.from(mock.drive.content(blockedId)));
      if (done.has(blockedId) || !restored.firstAccount || !restored.pending) return true;
    }
    return !jobs.running && (refused ? done.has(healthyId) : done.size === ids.length);
  }, 105_000);
  if (variant === '--home-restart-ack' || denial) assert.equal(restarted, true);
  const elapsed = Date.now() - started;
  const output = await verifyUploads({ spec, done, refused, mock, openReader, native, url, isolation });
  console.log(JSON.stringify({ variant, commit, dirty, elapsed, android: spec.android || null,
    scope: 'Rust engine on a private copy, mock Drive, fresh Chromium clients after upload. No real account or Android renderer.',
    ...(mediaFault ? { disposition: refused ? 'refused' : 'recovered' } : {}),
    ...(restarted || refused ? { observations } : {}), isolation: isolation?.initial, uploaded: output }, null, 2));
  if (isolation) {
    if (isolation.initial.editor) {
      assert.ok(isolation.initial.editor.otherAccount, 'editor did not switch accounts');
      assert.ok(isolation.initial.editor.after.firstAccount, 'opening a shared file changed the local queue owner');
      assert.ok(isolation.initial.editor.ownerCompleted, 'owner’s queue did not upload the offline revision');
      assert.equal(isolation.initial.editor.firstLocal, undefined, 'new account opened another account’s local-only changes');
    }
    assert.ok(isolation.initial.intact, 'Home sent local edits using another account');
    assert.equal(isolation.initial.firstUnexpected, null, 'Home used the previous account’s outbox before validating the current account');
    assert.ok(otherAccount.scenario.calls.every(c => c.identity === 'owner' || !c.write));
  }
}

// Android users can take over a document with its background PDF reply still
// pending. A delayed response must neither green-light a later revision nor
// close the active editor, even when both uploads share one Drive file ID.
async function handoff({ mock, url, native, wait, openReader, commit, dirty, variant, gate, enqueue,
    blockedId, healthyId, spec, original, started }) {
  await wait('Drive accepted Home PDF but response is still held', async () => {
    const [jobs, shell] = await native([['export.headless.state', []], ['shell.state', []]]);
    assert.equal(shell.view, 'home');
    assert.ok(!jobs.done.includes(blockedId));
    if (jobs.errors.length) throw Error(jobs.errors.join(', '));
    return gate.hit();
  });
  assert.ok(!Buffer.from(mock.drive.content(blockedId)).equals(original.get(blockedId)));
  const id = variant === '--handoff-neighbor' ? healthyId : blockedId;
  const doc = spec.documents.find(d => d.docId === id);
  const remote = () => Buffer.from(mock.drive.content(id));
  const baseline = remote();
  const requested = Date.now();
  assert.equal((await native([['doc.open.open', { id, name: doc.name }]]))[0], true);
  let last;
  await wait('foreground editor took over ' + id, async () => {
    const [session, jobs, shell, opening] = await native([
      ['doc.session.state', []], ['export.headless.state', []], ['shell.state', []], ['doc.open.state', []]
    ]);
    const state = [session?.docId, session?.live, session?.writable, jobs.running, shell.view].join('/');
    if (process.env.IHN_STRESS_DEBUG && state !== last) console.error('handoff', state);
    last = state;
    if (jobs.running || opening?.busy || session?.docId !== id || !session.writable || session.missing) return false;
    assert.equal(session.failed, false);
    assert.equal(session.snapshot, doc.snapshot);
    assert.equal(session.live, doc.live);
    return true;
  }, 15_000);
  const openedMs = Date.now() - requested;
  await native([['editor.view.edit', []]]);
  assert.equal((await native([['doc.session.stroke', []]]))[0], true);
  let durable;
  await wait('durable foreground ink before Home response', async () => {
    const [s, save] = await native([['doc.session.state', []], ['doc.save_state.state', []]]);
    assert.equal(s.docId, id);
    assert.equal(s.failed, false);
    if (remote().equals(baseline)) assert.notEqual(save.phase, 'saved', 'saved before the foreground edit reached Drive');
    if (s.live !== doc.live + 1 || s.uncommitted) return false;
    assert.notEqual(s.vv, doc.vv);
    durable = s.vv;
    return true;
  }, 10_000);
  const close = variant === '--handoff-close';
  if (close) {
    assert.equal((await native([['android.back', []]]))[0], true);
    await wait('Home immediately after writing', async () => (await native([['shell.state', []]]))[0].view === 'home');
  }
  enqueue(await gate.release());
  let confirmed, published;
  if (close) {
    await wait('resumed Home queue after close', async () => {
      const before = remote();
      const [jobs, shell] = await native([['export.headless.state', []], ['shell.state', []]]);
      assert.equal(shell.view, 'home');
      if (jobs.errors.length) throw Error(jobs.errors.join(', '));
      if (jobs.done.includes(id)) assert.ok(!before.equals(baseline), 'stale Home reply acknowledged the new stroke');
      if (jobs.running || !jobs.done.includes(id) || !jobs.done.includes(healthyId)) return false;
      assert.ok(!Buffer.from(mock.drive.content(healthyId)).equals(original.get(healthyId)));
      published = before;
      return true;
    }, 100_000);
    // Compare the Drive PDF with the revision reopened on the device. Read
    // both before reconnecting so neither client can repair the other.
    mock.offline = true;
    await native([], false, true);
    await wait('cold start offline', async () => {
      const [s] = await native([['shell.state', []]]);
      return s?.view === 'home' && s.offline;
    });
    assert.equal((await native([['doc.open.open', { id, name: doc.name }]]))[0], true);
    await wait('offline recovery after close', async () => {
      const [s, opening] = await native([['doc.session.state', []], ['doc.open.state', []]]);
      if (s?.docId !== id || !s.writable || s.missing || opening?.busy) return false;
      assert.equal(s.failed, false);
      assert.equal(s.live, doc.live + 1);
      confirmed = { ...doc, ...s };
      return true;
    });
    mock.offline = false;
  } else await wait('foreground revision confirmed after stale Home response', async () => {
    const before = remote();
    const [s, save, collab] = await native([
      ['doc.session.state', []], ['doc.save_state.state', []], ['collab.state', []]
    ]);
    assert.equal(s.docId, id, 'stale response changed the active document');
    assert.equal(s.failed, false);
    assert.equal(s.live, doc.live + 1, 'foreground stroke lost or duplicated');
    assert.equal(s.missing, 0);
    if (save.phase !== 'saved') return false;
    assert.equal(collab.unsealed, 0, 'unconfirmed ink at green');
    assert.ok(!before.equals(baseline), 'stale Home reply acknowledged the new stroke');
    confirmed = { ...doc, ...s };
    published = before;
    return true;
  }, 95_000);
  const elapsed = Date.now() - started;
  const { browser, reader } = await openReader();
  const pdf = await inspect(reader, published, confirmed, native, durable);
  if (id === blockedId) {
    const hashes = pdf.assets.filter(f => f.isPng).map(f => f.hash);
    assert.deepEqual(hashes.sort(), spec.assets.map(a => a.sha256).sort());
  }
  await freshWeb(browser, mock, url, confirmed);
  console.log(JSON.stringify({ variant, commit, dirty, elapsed, openedMs, android: spec.android || null,
    scope: 'Rust foreground edit while the Home PDF response is held, mock Drive and a clean web reader.',
    held: gate.hits(), id, before: doc.live, after: confirmed.live,
    pages: pdf.pages, bytes: pdf.bytes, attachments: pdf.assets.length }, null, 2));
}
