// Real browser sign-out and sign-in using the local-only GIS/Drive fixture.
// No storage seeding after the first page. No native test hook writes.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium, devices } from 'playwright';
import { addScene, ANA, BEN, seedSession } from '../../tests/v6/mock/fixtures.mjs';
import { startServer } from '../../tests/v6/server.mjs';
import { createMock } from '../../tests/v6/mock/google.mjs';

const role = process.argv[2];
const mobile = process.argv[3] === '--mobile';
assert.equal(process.argv.length, mobile ? 4 : 3);
const layout = mobile ? devices['Pixel 7'] : {viewport:{width:1280,height:800}};
assert.ok(['reader','writer','control'].includes(role));
const harness = fileURLToPath(new URL('../../', import.meta.url));
const reference = process.env.IHN_WEB_REFERENCE;
const root = reference ? path.resolve(reference) : harness;
const git = (cwd,...args) => execFileSync('git', args, { cwd, encoding: 'utf8' }).trim();
// Always serve the reference's own build and assets together. Keep the
// synthetic Drive/GIS fixture identical across the runs.
const overlay = !reference && process.env.IHN_TEST_BUILD || path.join(root,'build');
const mock = createMock();
const { id } = addScene(mock,'inline-images',{ permissions: [{
  type: 'user', role: role === 'writer' ? 'writer' : 'reader', emailAddress: BEN
}] });
assert.equal(mock.drive.rank(mock.drive.file(id),BEN), role === 'writer' ? 3 : 1);
const remote = () => Buffer.from(mock.drive.content(id));
const prepare = reference ? 'npm --prefix "$IHN_WEB_REFERENCE" run build' : 'npm run build';
const info = { command: prepare + ' && node native/stress/web-account.mjs ' + role + (mobile ? ' --mobile' : ''),
  layout: mobile ? 'Pixel 7 emulation' : 'desktop',
  commit: git(root,'rev-parse','HEAD'), dirty: !!git(root,'status','--porcelain'),
  ...(reference ? { harness: git(harness,'rev-parse','HEAD'), harnessDirty: !!git(harness,'status','--porcelain') } : {}),
  date: new Date().toISOString(), role, scope: 'Local Drive and GIS fixtures. Same browser and IndexedDB across UI sign-outs.' };
const trace = (label, data) => {
  info[label] = data;
  if (process.env.IHN_STRESS_DEBUG) console.error(label,JSON.stringify(data));
};

async function run(browser, url) {
  const ctx = await browser.newContext({ ...layout, serviceWorkers:'block' });
  await mock.install(ctx);
  await seedSession(ctx,mock);
  const page = await ctx.newPage();
  const problems = [];
  page.on('pageerror', e => problems.push(e.name));
  page.setDefaultTimeout(14_000);
  const state = name => page.evaluate(n => window.__IHN_TEST_API__.cmd(n),name);
  const record = () => page.evaluate(async ({ id, owner, peer }) => {
    const read = request => new Promise((ok,no) => {
      request.onsuccess = () => ok(request.result);
      request.onerror = () => no(request.error);
    });
    const db = await read(indexedDB.open('inhouse-notes-v6'));
    try {
      // The first account's row, also while it waits under `<id>\n<account>` because the second one uses the file.
      const store = db.transaction('docs','readonly').objectStore('docs');
      const rows = await Promise.all([id, id + '\n' + owner].map(key => read(store.get(key))));
      const row = rows.find(r => r?.account === owner) || rows[0];
      return row && { firstAccount: row.account === owner, secondAccount: row.account === peer,
        pendingPdf: row.flags.export_pending, pendingInk: row.flags.relay_pending, created: row.flags.created };
    } finally { db.close(); }
  },{id,owner:ANA,peer:BEN});
  const opened = async email => {
    await page.waitForFunction(({id,email}) => {
      const api = window.__IHN_TEST_API__;
      if (!api?.ready()) return false;
      const s = api.cmd('doc.session.state');
      return s.docId === id && s.account === email && !s.missing && !s.failed &&
        !api.cmd('doc.open.state').busy && api.cmd('editor.pages.state').rows[0]?.drawn;
    },{id,email});
    return state('doc.session.state');
  };
  const logout = async () => {
    await page.click('#btn-drive-profile');
    await page.click('#btn-drive-menu-logout');
    await page.locator('#welcome-view').waitFor();
    assert.equal((await state('auth.state')).signedIn,false);
  };
  const login = async email => {
    mock.gis.account = email;
    await page.click('#btn-welcome-start');
    await page.click('#btn-welcome-login');
    await page.locator('#drive-home').waitFor();
    await page.waitForFunction(email => {
      const api = window.__IHN_TEST_API__;
      return api.cmd('auth.state').email === email && api.cmd('home.state').account === email;
    },email);
  };
  const home = async () => {
    await page.click('#btn-drive-home svg');
    await page.locator('#drive-home').waitFor();
  };
  await page.goto(url + '/?drive=' + id + '&e2e=1');
  const base = await opened(ANA);
  if ((await state('editor.view.state')).readOnly) {
    // At phone widths the child button has pointer-events:none. Tap
    // the same enclosing group as a finger would.
    if (mobile) await page.locator('#editor-view .mode-toggle-group').tap();
    else await page.click('#mode-toggle-btn');
  }
  await page.waitForFunction(() => !window.__IHN_TEST_API__.cmd('editor.view.state').readOnly);
  const cdp = await ctx.newCDPSession(page);
  mock.offline = true;
  await ctx.setOffline(true);
  await page.waitForFunction(() => !navigator.onLine && window.__IHN_TEST_API__.cmd('shell.state').offline);
  const original = remote();
  assert.ok(original.subarray(0,5).toString() === '%PDF-');
  const target = page.locator('canvas.page-canvas[data-page="0"]');
  await target.scrollIntoViewIfNeeded();
  await target.hover({trial:true});
  const box = await target.boundingBox();
  assert.ok(box.width > 0);
  const x = Math.max(box.x + box.width * 0.25, 96);
  const y = Math.max(box.y + box.height * 0.39, 160);
  assert.ok(await target.evaluate((el,p) => [p.x,p.right].every(x => document.elementFromPoint(x,p.y) === el),
    {x,y,right:x+box.width*0.24}), 'Pen path outside the visible canvas');
  for (let i=0;i<13;i++) {
    await cdp.send('Input.dispatchMouseEvent', {
      type: !i ? 'mousePressed' : i === 12 ? 'mouseReleased' : 'mouseMoved',
      x: x + box.width * 0.02 * i, y: y + box.height * 0.015 * Math.sin(i),
      button:'left', buttons:i === 12 ? 0 : 1, clickCount:1, pointerType:'pen', force:0.6
    });
  }
  await page.waitForFunction(n => {
    const s = window.__IHN_TEST_API__.cmd('doc.session.state');
    return s.live === n+1 && !s.failed && !s.uncommitted;
  },base.live);
  await home();
  await page.locator('#drive-home .document-sync-status', {hasText:'Saved offline'}).first().waitFor();
  const local = await state('doc.session.state');
  assert.equal(local.live,base.live+1);
  assert.notEqual(local.snapshot,base.snapshot);
  assert.ok((await record()).pendingPdf);
  assert.ok(remote().equals(original));
  trace('local', {base:base.live,edited:local.live,queue:await record()});
  await logout();
  trace('signedOut',await record());
  mock.offline = false;
  await ctx.setOffline(false);
  await login(BEN);
  const card = page.locator('#drive-shared [data-drive-item-id="' + id + '"]');
  await card.waitFor();
  const before = await record();
  assert.ok(before.firstAccount && before.pendingPdf);
  assert.ok(remote().equals(original));
  trace('switched',before);
  if (role !== 'control') {
    await card.click();
    const seen = await opened(BEN);
    await home();
    trace('editor', { live:seen.live, matchesUnsent:seen.snapshot===local.snapshot,
      canEdit:seen.canEdit, writable:seen.writable });
  }
  trace('after',{queue:await record(),cloudUnchanged:remote().equals(original)});
  await logout();
  const prior = (await state('export.headless.state')).runs;
  await login(ANA);
  await page.waitForFunction(email => {
    const home = window.__IHN_TEST_API__.cmd('home.state');
    return home.account === email && home.library;
  },ANA);
  // If the pending row no longer belongs to the owner, there may not be
  // a job to wait for. Also observe the normal scheduling window in that case.
  const scheduled = Date.now();
  await page.waitForFunction(({ prior, orphaned, scheduled }) => {
    const jobs = window.__IHN_TEST_API__.cmd('export.headless.state');
    return !jobs.running && (jobs.runs > prior || orphaned && Date.now() - scheduled >= 2500);
  }, {prior, orphaned: !info.after.queue.firstAccount || !info.after.queue.pendingPdf, scheduled});
  const result = await state('export.headless.state');
  trace('restored', { queue:await record(),cloudUnchanged:remote().equals(original),
    newRuns:result.runs - prior,ownerCompleted:result.runs > prior && result.done.includes(id),errors:result.errors.length });
  if (!info.restored.cloudUnchanged) {
    // Read the published copy in an empty browser store, never from cache.
    const clean = await browser.newContext({...layout,serviceWorkers:'block'});
    await mock.install(clean);
    await seedSession(clean,mock);
    const fresh = await clean.newPage();
    await fresh.goto(url + '/?drive=' + id + '&e2e=1');
    await fresh.waitForFunction(id => {
      const api = window.__IHN_TEST_API__;
      if (!api?.ready()) return false;
      const s = api.cmd('doc.session.state');
      return s.docId === id && !s.failed && !s.missing && !api.cmd('doc.open.state').busy;
    },id,{timeout:14_000});
    const s = await fresh.evaluate(() => window.__IHN_TEST_API__.cmd('doc.session.state'));
    trace('fresh',{live:s.live,exact:s.snapshot===local.snapshot});
    await clean.close();
  }
  assert.deepEqual(problems,[]);
  assert.equal(info.after.queue.firstAccount,true,'Opening changed the owner of the queued document');
  assert.equal(info.after.queue.pendingPdf,true,'Opening discarded the pending upload');
  assert.equal(info.after.cloudUnchanged,true,'Second account wrote an offline revision');
  assert.notEqual(info.editor?.matchesUnsent,true,'Second account received the first account’s unsent pen sample');
  assert.ok(info.restored.ownerCompleted && info.fresh?.exact,'Owner did not recover and publish the exact pending PDF');
}

const web = await startServer({root,overlay});
let browser;
try {
  browser = await chromium.launch({executablePath:process.env.IHN_CHROMIUM || undefined});
  info.browser = browser.version();
  await run(browser,web.url);
  info.pass = true;
} catch (e) {
  info.pass = false;
  console.error(e.name + ' ' + e.message.split('\n')[0]);
  if (process.env.IHN_STRESS_DEBUG) console.error(e.stack?.split('\n').filter(l => l.includes('web-account.mjs:')).slice(0,2));
  process.exitCode = 1;
} finally {
  await Promise.allSettled([browser?.close(),web.close()]);
  console.log(JSON.stringify(info,null,2));
}
