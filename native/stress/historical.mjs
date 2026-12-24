// Read-only compatibility. Opening an old PDF must not silently update it.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { addScene, sceneId, seedSession, v5Fixtures, v5Fixture } from '../../tests/v6/mock/fixtures.mjs';

const hash = data => createHash('sha256').update(data).digest('hex');

function match(model, id, expected) {
  assert.equal(model.docId, id);
  assert.equal(model.pages, expected.pageCount, id + ' pages');
  // Covers from a baked 5.x overlay are deliberately kept as editable paths.
  const covers = expected.pages.reduce((n, p) => n + p.legacyCoverStrokes.length, 0);
  assert.equal(model.live, expected.strokeCount + expected.imageCount + covers, id + ' visible items');
  assert.equal(model.failed, false, id + ' local persistence');
  assert.equal(model.missing, 0, id + ' missing assets');
  assert.equal(model.persistent, true, id + ' persistence');
}

async function verifyStructure(native, name, expected) {
  const [doc, status] = await native([['doc.v5open.doc', []], ['doc.v5open.state', []]]);
  assert.equal(doc.name, expected.exportName);
  assert.equal(doc.pages.length, expected.pageCount);
  let covers = 0;
  for (const [i, p] of expected.pages.entries()) {
    const actual = doc.pages[i];
    assert.deepEqual([actual.w, actual.h], [p.pageWidth, p.pageHeight], 'page dimensions');
    assert.equal(actual.template.toLowerCase(), p.templateKind || 'default', 'template');
    assert.equal(actual.bg, p.backgroundSource === 'template' ? 'template' : 'pdf:' + p.pdfPageIndex);
    assert.equal(actual.asset, true);
    assert.equal(actual.images, p.images.length);
    assert.equal(actual.covers, p.legacyCoverStrokes.length);
    covers += actual.covers;
    assert.equal(actual.strokes.length, p.strokes.length);
    // Without IH_NORM, page IDs and stroke IDs are generated on import.
    if (!['legacy-no-norm', 'plain'].includes(name)) {
      const [ids] = await native([['doc.v5open.legacy', [p.pageId, ...p.strokes.map(s => s[0])]]]);
      assert.equal(actual.id, ids[0]);
      assert.deepEqual(actual.strokes, ids.slice(1), 'stroke order');
    }
  }
  assert.equal(doc.strokes, expected.strokeCount + covers);
  const source = { 'imported-overlays': 'Stripped', 'photo-page': 'Stripped',
    'structure-changed': 'Saved', 'raster-cover': 'Saved' }[name];
  if (source) {
    const log = status.log.filter(e => e[0] === sceneId(name));
    assert.equal(log.at(-1)?.[1], 'source:' + source);
  }
  return covers;
}

async function fromWeb(browser, mock, url, id) {
  const ctx = await browser.newContext({ serviceWorkers: 'block' });
  try {
    await mock.install(ctx);
    await seedSession(ctx, mock);
    const page = await ctx.newPage();
    const errors = [];
    page.on('pageerror', e => errors.push(e.message));
    await page.goto(url + '/?drive=' + id + '&e2e=1');
    await page.waitForFunction(id => {
      const api = window.__IHN_TEST_API__;
      if (!api?.ready()) return false;
      const model = api.cmd('doc.session.state');
      return model.docId === id && !model.missing && !model.uncommitted && api.cmd('editor.pages.state').rows[0]?.drawn;
    }, id, { timeout: 45_000 });
    const model = await page.evaluate(() => window.__IHN_TEST_API__.cmd('doc.session.state'));
    assert.deepEqual(errors, []);
    return model;
  } finally { await ctx.close(); }
}

export async function historical({ browser, mock, url, native, wait, init, date, commit, dirty }) {
  const wanted = process.env.IHN_FIXTURE;
  const names = v5Fixtures().filter(s => !wanted || wanted === s);
  assert.ok(names.length, 'no matching v5 fixtures');
  const originals = new Map();
  for (const name of names) {
    const { expect } = v5Fixture(name);
    addScene(mock, name, expect.keywordSections.includes('IH_FIELDS') ? {} : { title: expect.exportName + '.pdf' });
    originals.set(sceneId(name), hash(mock.drive.content(sceneId(name))));
  }
  await init();
  const results = [];
  for (const name of names) {
    const id = sceneId(name);
    const { expect: expected } = v5Fixture(name);
    const row = { name, bytes: expected.pdfBytes };
    results.push(row);
    let opened = false;
    try {
      assert.equal(mock.drive.content(id).length, expected.pdfBytes, 'fixture bytes');
      const [ok] = await native([['doc.open.open', { id, name: mock.drive.file(id).name }]]);
      assert.equal(ok, true);
      let model;
      await wait('native ' + name, async () => {
        const [session, loading, legacy] = await native([['doc.session.state', []], ['doc.open.state', []], ['doc.v5open.state', []]]);
        model = session;
        opened = model?.docId === id;
        return opened && model.pages > 0 && !model.missing && !model.uncommitted && !loading.busy && !loading.running && !legacy.busy;
      }, 45_000);
      row.native = { live: model.live, pages: model.pages, assets: model.assets, snapshot: model.snapshot };
      match(model, id, expected);
      row.covers = await verifyStructure(native, name, expected);
      const web = await fromWeb(browser, mock, url, id);
      row.web = { live: web.live, pages: web.pages, assets: web.assets, snapshot: web.snapshot };
      match(web, id, expected);
      for (const key of ['name', 'items', 'vv', 'snapshot', 'assets', 'snapshotBytes']) {
        assert.equal(model[key], web[key], id + ' differs between native and web: ' + key);
      }
    } catch (e) {
      row.error = String(e).slice(0, 170);
      console.error(name, row.error);
    } finally {
      if (opened) {
        assert.equal((await native([['android.back', []]]))[0], true, 'Home navigation ' + name);
        await wait('Home after ' + name, async () => (await native([['shell.state', []]]))[0].view === 'home');
      }
    }
  }
  // A second engine has no memory or decoded page cache. Every document just
  // opened online must still open offline, including its original assets.
  mock.offline = true;
  await native([], false, true);
  await wait('offline Home after native restart', async () => {
    const [s] = await native([['shell.state', []]]);
    return s?.view === 'home' && s.offline;
  });
  for (const row of results) {
    if (row.error) continue;
    const id = sceneId(row.name);
    let opened = false;
    try {
      const [ok] = await native([['doc.open.open', { id, name: mock.drive.file(id).name }]]);
      assert.equal(ok, true);
      let cold;
      await wait('offline ' + row.name, async () => {
        const [model, loading, shell] = await native([
          ['doc.session.state', []], ['doc.open.state', []], ['shell.state', []]
        ]);
        assert.ok(shell.offline);
        cold = model;
        opened = model?.docId === id;
        return opened && cold.pages > 0 && !cold.missing && !cold.uncommitted && !loading.busy && !loading.running;
      }, 30_000);
      match(cold, id, v5Fixture(row.name).expect);
      for (const field of ['live', 'pages', 'assets', 'snapshot']) {
        assert.equal(cold[field], row.native[field], 'cold native reopen of ' + row.name + ' differs in ' + field);
      }
      row.offline = true;
    } catch (e) {
      row.error = String(e).slice(0, 170);
      console.error(row.name, row.error);
    } finally {
      if (opened) {
        assert.equal((await native([['android.back', []]]))[0], true, 'offline navigation ' + row.name);
        await wait('offline Home after ' + row.name, async () => (await native([['shell.state', []]]))[0].view === 'home');
      }
    }
  }
  for (const row of results) {
    const id = sceneId(row.name);
    row.sourceUnchanged = originals.get(id) === hash(mock.drive.content(id));
  }
  const passed = results.filter(r => !r.error && r.offline && r.sourceUnchanged).length;
  console.log(JSON.stringify({ date, commit, dirty,
    command: 'npm run build && ' + (wanted ? 'IHN_FIXTURE=' + wanted + ' ' : '') + 'node native/stress/cross.mjs --historical',
    scope: 'Rust native engine and Chromium on committed v5 PDFs with mock Drive. Editable state, cold native reopen offline and original bytes. Android display excluded.',
    passed, total: results.length, results }, null, 2));
  assert.equal(passed, names.length, 'historical fixture regressions');
}
