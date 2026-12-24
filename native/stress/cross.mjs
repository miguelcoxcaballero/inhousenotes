// Real application on both ends. Only transport, system services and Google are test doubles.
import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import fs from 'node:fs/promises';
import { once } from 'node:events';
import path from 'node:path';
import { createInterface } from 'node:readline';
import { setTimeout as delay } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import vm from 'node:vm';
import zlib from 'node:zlib';
import { pairModes, verifyPair } from './pair.mjs';
import { returnModes, exportOnReturn } from './return.mjs';
import { deliveryModes, delivery } from './delivery.mjs';
import { identityModes, identityScenario } from './identity.mjs';
import { offlineRace, offlineModes } from './late-list.mjs';
import { workerConfig, workerModes } from './worker.mjs';
import { measureDrive, transport } from './relay.mjs';
import { historical } from './historical.mjs';
import { freshAttachments, driveRace, races, foreignModes, foreign, interceptCopy } from './race.mjs';
import { intercept, inFlight, faults } from './in-flight.mjs';
import { upgraded, readPdf, scenes as upgradeScenes } from './upgrade-home.mjs';
import { chromium } from 'playwright';
import { createMock } from '../../tests/v6/mock/google.mjs';
import { startMock } from '../../tests/v6/mock/http.mjs';
import { addAccounts, seedSession, ANA } from '../../tests/v6/mock/fixtures.mjs';
import { startServer } from '../../tests/v6/server.mjs';

const variant = process.argv[2] || '--export';
const relay = ['--relay-latency', '--relay-burst', '--relay-active', '--first-ink', '--first-native'].includes(variant);
const race = races.includes(variant);
const pair = pairModes.includes(variant);
const returning = returnModes.includes(variant);
const checkingDelivery = deliveryModes.includes(variant);
const delayedList = offlineModes.includes(variant);
const coldAsset = variant === '--open-picture' || variant === '--open-damage';
const replacement = foreignModes.includes(variant);
const handoff = ['--handoff-same', '--handoff-neighbor', '--handoff-close'].includes(variant);
const damage = ['--corrupt-image', '--missing-image', '--orphan-image'].includes(variant) ? variant : undefined;
const identity = identityModes.includes(variant);
const activityAccount = identity && variant.startsWith('--home-');
const worker = (identity && !activityAccount) || workerModes.includes(variant);
const workerOptions = worker ? await workerConfig(variant) : null;
const signals = [];
const fromUpgrade = identity || worker || handoff || !!damage || ['--upgrade-home', '--lost-folder', '--denied-pdf', '--home-restart-ack'].includes(variant);
assert.ok(checkingDelivery || returning || pair || delayedList || relay || race || replacement || fromUpgrade || ['--offline-export', '--export', '--auto', '--home', '--restart', '--conflict', '--native', '--native-home', '--historical', ...faults].includes(variant));
const home = pair || ['--home', '--restart', '--native-home'].includes(variant);
let conflict;
const root = fileURLToPath(new URL('../../', import.meta.url));
const overlay = process.env.IHN_TEST_BUILD || path.join(root, 'build');
const git = (...args) => execFileSync('git', args, { cwd: root, encoding: 'utf8' }).trim();
const commit = git('rev-parse', 'HEAD');
const dirty = path.resolve(overlay) !== path.join(root, 'build') || !!git('status', '--porcelain', '--', 'native', 'rust', 'host', 'tests/v6', 'index.html');
const id = 'stress-native-web', name = 'Synthetic notes.pdf';
const date = new Date().toISOString();
await fs.access(path.join(overlay, 'wasm/ihn-test.wasm'));
const web = await startServer({ root, overlay });
const drive = await startMock({ port: 0, host: '127.0.0.1', scenes: fromUpgrade ? upgradeScenes : [] });
const mock = drive.mock;
const scenario = identity ? identityScenario(mock, variant, session) : null;
const link = relay ? transport(mock, http) : null;
const child = spawn('cargo', ['run', '--quiet', '--release', '--locked', '--manifest-path', 'native/stress/Cargo.toml', '--', '__peer'],
  { cwd: root, stdio: ['pipe', 'pipe', 'inherit'] });
const ended = once(child, 'exit');
let pipeError;
child.stdin.on('error', err => { pipeError = err; });
const lines = createInterface({ input: child.stdout })[Symbol.asyncIterator]();
let browser, page;
let responses = [], nativePdf, ready = false;
const unsupported = new Set(), problems = [];
let last;
const copy = replacement ? interceptCopy(variant) : null;
const profileGate = activityAccount && variant.startsWith('--home-late-') ? intercept('--late-profile', id, http) : null;
const pairGate = ['--pair-late', '--pair-quick'].includes(variant) ? intercept('--late-list', id, http) : null;
const gate = delayedList ? intercept('--late-list', id, http)
  : race || replacement ? intercept('--block-pdf', id, http)
  : handoff || (worker && variant.includes('-resume')) ? intercept('--edit-in-flight', 'scene-inline-images', http)
  : faults.includes(variant) ? intercept(variant, id, http) : null;
const debug = msg => { if (process.env.IHN_STRESS_DEBUG) console.error(msg); };

async function send(data) {
  if (pipeError) throw pipeError;
  child.stdin.write(JSON.stringify(data) + '\n');
  const reply = await lines.next();
  if (reply.done) {
    pipeError = new Error('native test process closed its pipe');
    throw pipeError;
  }
  return JSON.parse(reply.value);
}

// Only the origin is replaced. Do not follow redirects to the internet.
async function http(request) {
  const url = new URL(request.url);
  const headers = { 'x-mock-host': url.host };
  for (const line of request.headers.split('\n')) {
    const colon = line.indexOf(':');
    if (colon < 1) continue;
    const key = line.slice(0, colon).trim().toLowerCase();
    if (!['host', 'content-length', 'x-mock-host'].includes(key)) headers[key] = line.slice(colon + 1).trim();
  }
  if (request.noCache) headers['cache-control'] = 'no-cache';
  const options = { method: request.method, headers, redirect: 'manual', signal: AbortSignal.timeout(10_000) };
  if (!['GET', 'HEAD'].includes(request.method)) options.body = Buffer.from(request.body, 'base64');
  let res;
  try {
    res = await fetch('http://127.0.0.1:' + drive.port + url.pathname + url.search, options);
  } catch (e) {
    if (!mock.offline) throw e;
    // Http.kt onFailure reports FAILED. TIMEOUT is a separate fault used
    // when an accepted request receives no acknowledgement.
    return { id: request.id, status: -1 };
  }
  const reply = { id: request.id, status: res.status, headers: Array.from(res.headers, ([k,v]) => k + ': ' + v).join('\n'),
    body: Buffer.from(await res.arrayBuffer()).toString('base64') };
  scenario?.record(headers, request, res.status);
  if (worker) debug('worker HTTP ' + request.method + ' ' + url.pathname + ' ' + res.status);
  return copy ? copy.observe(request, reply) : reply;
}

async function native(commands = [], online, restart = false, owner) {
  const inspect = worker && process.env.IHN_WORKER_INSPECT && commands.length === 0;
  if (inspect) commands = ['auth.state', 'shell.state', 'doc.session.state', 'collab.state', 'export.headless.state', 'doc.save_state.state']
    .map(name => [name, []]);
  const reply = await send({ responses: link ? link.drain() : responses, commands, online, restart, owner });
  if (inspect) {
    const [a, sh, s, c, jobs, save] = reply.results;
    const line = JSON.stringify({ ready: reply.ready, signed: a?.signedIn, offline: sh?.offline, session: s?.docId, access: s?.writable,
      leader: c?.leader, active: c?.active, phase: c?.phase, save: save?.phase, jobs });
    if (native.trace !== line) debug('inspection ' + line);
    native.trace = line;
  }
  ready = reply.ready;
  if (worker) {
    if (ready && !native.reported) {
      debug('worker host ready');
      native.reported = true;
    }
    for (const event of reply.background) debug('background action ' + event.action);
    for (const op of reply.unsupported) if (!unsupported.has(op)) debug('unhandled service ' + op);
    signals.push(...reply.background);
  }
  if (link) link.dispatch(reply.http);
  else if (pairGate) responses = await pairGate.deliver(reply.http);
  else if (profileGate) responses = await profileGate.deliver(reply.http);
  else responses = gate ? await gate.deliver(reply.http) : await Promise.all(reply.http.map(http));
  for (const op of reply.unsupported) unsupported.add(op);
  for (const pdf of reply.pdfs) nativePdf = Buffer.from(pdf, 'base64');
  return reply.results;
}
const cmd = (name, args = []) => page.evaluate(([n, a]) => window.__IHN_TEST_API__.cmd(n, a), [name, args]);
// A second Activity engine on exactly the worker's store. Its HTTP replies
// are deliberately kept separate: request IDs are local to an engine.
let activityResponses = [];
async function foreground(commands = [], online, restart = false) {
  const reply = await send({ foreground: true, commands, online, restart, responses: restart ? [] : activityResponses });
  activityResponses = await Promise.all(reply.http.map(http));
  assert.equal(reply.pdfs.length, 0, 'unexpected manual export from Activity');
  assert.deepEqual(reply.unsupported.filter(op => ![11, 17].includes(op)), []);
  return reply.results;
}

async function stop(foreground = false) {
  if (foreground) activityResponses = [];
  else responses = [];
  const result = await send({ foreground, dispose: true, responses: [], commands: [] });
  assert.equal(result.disposed, true);
}

async function wait(name, probe, ms = 30_000) {
  const end = Date.now() + ms;
  while (Date.now() < end) {
    if (await probe()) { debug('done: ' + name); return; }
    await delay(12);
  }
  throw new Error('timeout during ' + name);
}

async function state() {
  const [a] = await native([['doc.session.state', []]]);
  const b = await cmd('doc.session.state');
  last = [a, b];
  return last;
}
function session(email = ANA) {
  const entries = mock.session(email);
  const token = JSON.parse(entries['drive-token-v1']);
  entries['inhouse-notes-oauth-v1'] = JSON.stringify({
    access_token: token.token, scope: token.grantedScopes, expiresAt: token.expiry, email
  });
  return entries;
}

async function seed() {
  const { seed } = await send({ entries: session(), editRegion: race });
  const realm = vm.createContext({});
  vm.runInContext(await fs.readFile(path.join(root, 'vendor/pdf-lib/pdf-lib.min.js'), 'utf8'), realm);
  const pdf = await realm.PDFLib.PDFDocument.create();
  pdf.addPage();
  pdf.setTitle(name);
  const keywords = vm.runInContext('[]',realm);
  keywords.push('STROKES_Z:!;IHN6:' + zlib.deflateSync(Buffer.from(seed, 'base64')).toString('base64'));
  pdf.setKeywords(keywords);
  const data = Buffer.from(await pdf.save({ useObjectStreams: false }));
  const parents = replacement ? [mock.drive.addFile({ owner: ANA, name: 'Course',
    mimeType: 'application/vnd.google-apps.folder' }).id] : undefined;
  mock.drive.addFile({ id, name, owner: ANA, data, parents, modifiedTime: '2026-10-29T09:00:00.000Z' });
  return data;
}

async function startNative() {
  await wait('native ready', async () => { await native(); return ready; });
  await wait('signed in', async () => (await native([['auth.state', []]]))[0]?.signedIn);
  assert.equal((await native([['doc.open.open', { id, name }]]))[0], true);
}

async function boot(webMock = mock) {
  browser = await chromium.launch({ executablePath: process.env.IHN_CHROMIUM, headless: true });
  const ctx = await browser.newContext({ serviceWorkers: 'block', viewport: { width: 1280, height: 800 } });
  await webMock.install(ctx);
  await seedSession(ctx, webMock);
  await ctx.addInitScript(() => {
    const RTC = window.RTCPeerConnection;
    window.RTCPeerConnection = class extends RTC { constructor(c) { super({ ...c, iceTransportPolicy: 'relay' }); } };
  });
  page = await ctx.newPage();
  page.on('pageerror', e => problems.push(e.message));
  await page.goto(web.url + '/?drive=' + id + '&e2e=1');
  await page.waitForFunction(() => window.__IHN_TEST_API__?.ready());
  if (coldAsset) {
    await page.waitForFunction(id => {
      const s = window.__IHN_TEST_API__.cmd('doc.session.state');
      return s?.docId === id && s.live === 2 && s.writable;
    }, id);
    if ((await cmd('editor.view.state')).readOnly) await page.click('#mode-toggle-btn');
    return ctx;
  }
  await startNative();
  await wait('both copies open', async () => (await state()).every(s => s?.docId === id && s.live === 2 && s.writable));
  assert.equal(last[0].snapshot, last[1].snapshot);
  await wait('collaboration active', async () => {
    const [active] = await native([['collab.state', []]]);
    return active?.active && (await cmd('collab.state')).active;
  });
  if ((await cmd('editor.view.state')).readOnly) await page.click('#mode-toggle-btn');
  await page.waitForFunction(() => !document.querySelector('#editor-view').classList.contains('read-only'));
  return ctx;
}

async function editSeparately(ctx) {
  if (returning || pair && variant !== '--pair-raw') {
    if (pairGate) assert.ok(pairGate.hit(), 'no listing to delay across disconnect');
    await settle();
  }
  mock.offline = true;
  await ctx.setOffline(true);
  await native([], false);
  if (pairGate) responses.push(...await pairGate.release());
  await native([['editor.view.edit', []]]);
  assert.equal((await cmd('editor.view.state')).readOnly,false);
  assert.equal((await native([['doc.session.stroke', []]]))[0], true);
  const el = page.locator('canvas.page-canvas[data-page="0"]');
  await el.scrollIntoViewIfNeeded();
  const box = await el.boundingBox();
  assert.ok(box?.width > 0);
  assert.ok(await page.evaluate(b => !!document.elementFromPoint(b.x + b.width / 4, b.y + b.height / 4)?.closest('.page-canvas'), box),
    'a dialog or overlay is covering the pen target');
  const cdp = await ctx.newCDPSession(page);
  for (let i = 0; i < 10; i++) {
    await cdp.send('Input.dispatchMouseEvent', {
      type: i === 0 ? 'mousePressed' : i === 9 ? 'mouseReleased' : 'mouseMoved',
      x: box.x + box.width * (0.25 + 0.02 * i), y: box.y + box.height * (0.25 + 0.01 * (i % 3)),
      button: 'left', buttons: i === 9 ? 0 : 1, clickCount: 1, pointerType: 'pen', force: 0.52
    });
  }
  // CDP detach can reset the browser's offline emulation. Keep it until the test ends.
  await wait('offline commits', async () => (await state()).every(s => s.live === 3 && !s.uncommitted && !s.failed), 6000);
  assert.notEqual(last[0].snapshot, last[1].snapshot);
  assert.equal(await page.evaluate(() => navigator.onLine), false);
  assert.notEqual((await cmd('doc.save_state.state')).phase, 'saved');
  assert.notEqual((await native([['doc.save_state.state', []]]))[0].phase, 'saved');
  if (returning) return exportOnReturn({
    variant, mock, id, page, ctx, cmd, native, pdfReader, readPdf,
    delivered: () => nativePdf, edits: last
  });
  if (variant === '--offline-export') return;
  if (home) {
    await page.click('#btn-drive-home svg');
    assert.equal((await native([['android.back', []]]))[0], true);
    await wait('both at Home offline', async () => {
      const [a] = await native([['shell.state', []]]);
      return a.view === 'home' && (await cmd('shell.state')).view === 'home';
    });
    await page.locator('#drive-home .document-sync-status', { hasText: 'Saved offline' }).first().waitFor();
  }
  if (pair) return verifyPair({ mock, id, ctx, variant, native, cmd, readPdf, pdfReader,
    held: pairGate?.hits() || 0, durable: last.map(s => s.vv) });
  if (variant === '--restart') {
    await native([], undefined, true);
    await wait('native Home after offline restart', async () => {
      await native();
      if (!ready) return false;
      const [shell] = await native([['shell.state', []]]);
      return shell.view === 'home' && shell.offline;
    });
  }
  if (variant === '--conflict') {
    conflict = mock.inject({ method: 'PATCH', path: '/upload/drive/v3/files/' + id,
      query: /uploadType=multipart/, status: 412, reason: 'conditionNotMet', times: 1 });
  }
  mock.offline = false;
  await ctx.setOffline(false);
  await native([], true);
  const reconnect = Date.now();
  if (home) {
    await wait('foreground uploads without reopening', async () => {
      const [a] = await native([['export.headless.state', []]]);
      const b = await cmd('export.headless.state');
      return [a, b].every(s => s.runs > 0 && !s.running && s.done.includes(id));
    }, 100_000);
    return Date.now() - reconnect;
  }
  await wait('union after reconnect', async () => {
    const [a,b] = await state();
    return a.live === 4 && b.live === 4 && a.snapshot === b.snapshot && a.vv === b.vv && !a.uncommitted && !b.uncommitted;
  }, 65_000);
  return Date.now() - reconnect;
}

async function exportBoth() {
  const download = page.waitForEvent('download', { timeout: 62_000 });
  let webPdf, err;
  download.then(async file => { webPdf = await fs.readFile(await file.path()); }).catch(e => { err = e; });
  // The export modal renames the live document if the supplied name differs.
  // Keep the merged revision immutable so we can compare the entire snapshot.
  const title = last[0].name;
  assert.equal(title, last[1].name);
  await cmd('export.user.export', { name: title });
  await native([['export.user.export', { name: title }]]);
  await wait('native and browser PDF export', async () => {
    await native();
    if (err) throw err;
    return webPdf && nativePdf;
  }, 60_000);
  return [nativePdf, webPdf];
}

async function verify(reader, data, expected, withBrowser = true, nativeCount = 1, durable = null) {
  const result = await readPdf(reader, data);
  assert.equal(result.pages,1);
  assert.ok(result.dark > 5, 'blank rendered PDF');
  const encoded = result.keywords.split(';IHN6:')[1]?.split(';')[0];
  assert.ok(encoded, 'missing editable snapshot');
  const raw = zlib.inflateSync(Buffer.from(encoded,'base64'));
  const [reopened] = await native([['read.snapshot', raw.toString('base64'), durable]]);
  assert.equal(reopened.pages, 1);
  assert.deepEqual(reopened.strokes, [2, nativeCount, Number(withBrowser)], 'PDF must include both originals and each new pen path');
  assert.equal(reopened.items, 2 + nativeCount + Number(withBrowser), 'lost or duplicated an offline stroke');
  if (expected) assert.equal(reopened.fingerprint, expected, 'embedded PDF revision differs from editor');
  return { bytes: data.length, darkPixels: result.dark, pages: result.pages, liveItems: reopened.items };
}

async function pdfReader() {
  const reader = await browser.newPage();
  await reader.route(web.url + '/reader', r => r.fulfill({ contentType:'text/html', body:'<!doctype html>' }));
  await reader.goto(web.url + '/reader');
  await reader.addScriptTag({ url: web.url + '/vendor/pdfjs/pdf.min.js' });
  await reader.evaluate(() => { window.pdfjsLib.GlobalWorkerOptions.workerSrc = '/vendor/pdfjs/pdf.worker.min.js'; });
  return reader;
}

// Complete replies that were already read before asking the OS to go
// offline. The complementary --late-list case holds real successful
// callbacks across this boundary on purpose.
async function settle() {
  for (let i = 0; i < 50 && responses.length; ++i) await native();
  assert.equal(responses.length, 0, 'unexpected outstanding replies');
}

// An open browser can build the merged PDF on the native client's behalf.
// In this test PDF.js starts only after the native client reports success.
async function nativeOnly(original) {
  await startNative();
  await wait('native copy open', async () => {
    const [s] = await native([['doc.session.state', []]]);
    return s?.docId === id && s.live === 2 && s.writable;
  });
  await settle();
  mock.offline = true;
  await native([], false);
  await native([['editor.view.edit', []]]);
  assert.equal((await native([['doc.session.stroke', []]]))[0], true);
  await wait('local durability', async () => {
    const [s] = await native([['doc.session.state', []]]);
    return s.live === 3 && !s.uncommitted && !s.failed;
  }, 6000);
  assert.notEqual((await native([['doc.save_state.state', []]]))[0].phase, 'saved');
  if (home) {
    assert.equal((await native([['android.back', []]]))[0], true);
    await wait('native Home offline', async () => {
      const [s] = await native([['shell.state', []]]);
      return s.view === 'home' && s.offline;
    });
  }
  mock.offline = false;
  await native([], true);
  const started = Date.now();
  let expected;
  await wait('native automatic PDF upload', async () => {
    const [upload, s, save] = await native([
      ['export.headless.state', []], ['doc.session.state', []], ['doc.save_state.state', []]
    ]);
    if (home) {
      if (upload.errors.length) throw Error(upload.errors.join(', '));
      if (upload.running || !upload.done.includes(id)) return false;
    } else {
      if (save.phase !== 'saved') return false;
      assert.equal(s.live, 3);
      expected = s.snapshot;
    }
    assert.ok(!Buffer.from(mock.drive.content(id)).equals(original),
      'reported success while Drive still contains the original PDF');
    return true;
  }, 80_000);
  const elapsed = Date.now() - started;
  assert.equal(nativePdf, undefined, 'no manual download permitted');
  assert.ok(mock.calls.some(c => c.method === 'PATCH' && c.path === '/upload/drive/v3/files/' + id && c.status === 200));
  const remote = Buffer.from(mock.drive.content(id));
  browser = await chromium.launch({ executablePath: process.env.IHN_CHROMIUM, headless: true });
  const reader = await pdfReader();
  const uploaded = await verify(reader, remote, expected, false);
  if (checkingDelivery) {
    const report = await delivery({ variant, mock, url:web.url, browser, native, delivered:() => nativePdf,
      settle, wait, id, remote, original, expected, readPdf, reader });
    console.log(JSON.stringify({variant, commit, dirty, date, uploaded, ...report},null,2));
    assert.deepEqual(report.final.strokes,[2,1,0]);
    for (const [platform,c] of [['Android',report.android],['web',report.web]]) {
      assert.equal(c.triggered, 1, 'Expected one ' + platform + ' media request');
      assert.ok(c.correct || c.protected, platform + ' delivered an older or truncated PDF as a successful export');
    }
    return;
  }
  console.log(JSON.stringify({ variant, commit, dirty, elapsed, uploaded,
    revisions: mock.drive.file(id).revisions.length }, null, 2));
}

// A local export should not require an online copy to be written first.
// Both clients have all of their content and a different durable edit.
async function offlineExport(original) {
  const started = Date.now();
  const [android, webCopy] = last;
  let received, failed;
  page.waitForEvent('download', { timeout: 130_000 })
    .then(async file => { received = await fs.readFile(await file.path()); })
    .catch(e => { failed = e; });
  await cmd('export.user.export', { name: webCopy.name });
  await native([['export.user.export', { name: android.name }]]);
  await wait('export each offline local revision', async () => {
    const [a] = await native([['export.user.state', []]]);
    const b = await cmd('export.user.state');
    if (failed) throw failed;
    if (a.running || b.running) return false;
    const errors = [...a.log, ...b.log].filter(msg => msg.startsWith('error:'));
    if (errors.length) throw Error('Offline PDF export after ' + (Date.now() - started) + ' ms. ' + errors.join(' / '));
    return nativePdf && received;
  }, 135_000);
  const elapsed = Date.now() - started;
  assert.equal(await page.evaluate(() => navigator.onLine), false);
  assert.ok(Buffer.from(mock.drive.content(id)).equals(original));
  const reader = await pdfReader();
  const localA = await verify(reader, nativePdf, android.snapshot, false, 1, android.vv);
  const localB = await verify(reader, received, webCopy.snapshot, true, 0, webCopy.vv);
  console.log(JSON.stringify({ variant, commit, dirty, elapsed, localA, localB }, null, 2));
}

async function test() {
  if (variant === '--historical') {
    browser = await chromium.launch({ executablePath: process.env.IHN_CHROMIUM, headless: true });
    return historical({ browser, mock, url: web.url, native, wait, date, commit, dirty,
      init: async () => {
        await send({ entries: session() });
        await wait('native ready', async () => { await native(); return ready; });
        await wait('signed in', async () => (await native([['auth.state', []]]))[0]?.signedIn);
      }
    });
  }
  if (fromUpgrade) {
    gate?.arm();
    profileGate?.arm();
    return upgraded({ mock, url: web.url, native, wait, commit, dirty, variant, gate,
      otherAccount: activityAccount ? { scenario, profileGate, restore: async owner => {
        responses = [];
        await native([], true, true, owner);
      } } : null,
      background: worker ? { signals, config: workerOptions, foreground, stop, scenario, restart: async owner => {
        responses = [];
        await native([], undefined, true, owner);
      } } : null,
      enqueue: replies => responses.push(...replies),
      restartOffline: async () => {
        // Drop replies still in transit before the engine sees them. Its
        // private SQLite store survives. No editor or browser is opened.
        responses = [];
        await native([], false, true);
      },
      init: async () => {
        const { folder } = await send({ entries: scenario?.entries ?? session(), identity, upgrade: true, damage, worker, workerFlags: workerOptions?.flags });
        return folder;
      },
      openReader: async () => {
        assert.equal(nativePdf, undefined, 'no manual download permitted');
        browser = await chromium.launch({ executablePath: process.env.IHN_CHROMIUM, headless: true });
        return { browser, reader: await pdfReader() };
      }
    });
  }
  const original = await seed();
  if (replacement) {
    await startNative();
    await wait('native editor open', async () => {
      const [s, c] = await native([['doc.session.state', []], ['collab.state', []]]);
      return s?.docId === id && s.live === 2 && s.writable && c.active;
    });
    const report = await foreign({ variant, id, name, mock, native, wait, gate, copy, original,
      enqueue: replies => responses.push(...replies),
      finish: async (bytes, doc, vv) => {
        assert.equal(nativePdf, undefined);
        browser = await chromium.launch({ executablePath: process.env.IHN_CHROMIUM, headless: true });
        return verify(await pdfReader(), bytes, doc.snapshot, false, 1, vv);
      } });
    console.log(JSON.stringify({ variant, commit, dirty, date, ...report }, null, 2));
    return;
  }
  if (race) {
    // Keep the other device's account store isolated until its complete
    // PDF replaces the original. No relay messages can reconcile it first.
    const webMock = createMock();
    addAccounts(webMock);
    webMock.drive.addFile({ id, name, owner: ANA, data: original, modifiedTime: '2026-10-29T09:00:00.000Z' });
    const ctx = await boot(webMock);
    const load = coldAsset ? freshAttachments : driveRace;
    const report = await load({ variant, startNative, id, name, ctx, page, browser, native, cmd, wait, gate, mock, webMock,
      url: web.url, pdfReader, original, enqueue: replies => responses.push(...replies) });
    assert.equal(nativePdf, undefined, 'the native app should upload automatically');
    assert.deepEqual(problems, []);
    console.log(JSON.stringify({ variant, commit, dirty, date, ...report }, null, 2));
    return;
  }
  if (delayedList) {
    const report = await offlineRace({ native, mock, startNative, wait, id, gate, original, variant,
      enqueue: replies => responses.push(...replies),
      settle,
      verify: async (bytes, vv) => {
        browser = await chromium.launch({ executablePath: process.env.IHN_CHROMIUM, headless: true });
        return verify(await pdfReader(), bytes, null, false, 1, vv);
      } });
    console.log(JSON.stringify({ variant, commit, dirty, date, ...report }, null, 2));
    assert.ok(report.offlineThroughout, 'a successful listing delivered after disconnect restored online status');
    return;
  }
  if (gate) {
    await startNative();
    await wait('native editor open', async () => {
      const [s, c] = await native([['doc.session.state', []], ['collab.state', []]]);
      return s?.docId === id && s.live === 2 && s.writable && c.active;
    });
    const run = await inFlight({ variant, id, gate, native, wait, original,
      enqueue: replies => responses.push(...replies),
      readRemote: () => Buffer.from(mock.drive.content(id))
    });
    assert.equal(nativePdf, undefined, 'no manual download permitted');
    browser = await chromium.launch({ executablePath: process.env.IHN_CHROMIUM, headless: true });
    const uploaded = await verify(await pdfReader(), run.confirmed, run.expected, false, run.count, run.durable);
    console.log(JSON.stringify({ variant, commit, dirty, date, uploaded,
      elapsed: run.elapsed, hits: run.hits, checks: run.checks }, null, 2));
    return;
  }
  if (checkingDelivery || variant.startsWith('--native')) return nativeOnly(original);
  if (variant === '--first-native') {
    await startNative();
    await wait('native first editable revision', async () => {
      const [s] = await native([['doc.session.state', []]]);
      return s?.docId === id && s.live === 2 && s.writable;
    });
    const report = await measureDrive({ variant, native, wait, commit, dirty, date });
    console.log(JSON.stringify(report, null, 2));
    return;
  }
  pairGate?.arm();
  const ctx = await boot();
  if (relay) {
    const report = await measureDrive({ variant, page, pdfReader, cmd, native, wait, link, mock, id, commit, dirty, date });
    assert.equal(nativePdf, undefined);
    assert.deepEqual(problems, []);
    console.log(JSON.stringify(report, null, 2));
    return;
  }
  const latency = await editSeparately(ctx);
  if (returning) {
    console.log(JSON.stringify({ variant, commit, dirty, date, ...latency }, null, 2));
    assert.deepEqual(problems, []);
    if (variant.endsWith('-conflict')) assert.equal(latency.forcedConflicts, 1);
    assert.ok(latency.finished, 'Export or autosave stalled after reconnect');
    for (const [i,pdf] of latency.deliveries.entries()) {
      assert.ok(pdf?.coverage[i] && pdf.strokes[i+1] === 1, 'user export lacks its own committed edits');
      assert.ok(pdf.dark > 5 && pdf.pages === 1 && pdf.strokes[0] === 2);
    }
    assert.deepEqual(latency.final.coverage,[true,true]);
    assert.deepEqual(latency.final.strokes,[2,1,1]);
    assert.equal(latency.final.live,4);
    assert.deepEqual(latency.confirmed,[true,true]);
    return;
  }
  if (pair) {
    console.log(JSON.stringify({ variant, commit, dirty, date, ...latency }, null, 2));
    assert.deepEqual(problems, []);
    assert.deepEqual(latency.final.strokes, [2, 1, 1]);
    assert.deepEqual(latency.final.coverage, [true, true]);
    assert.ok(latency.final.live === 4 && latency.final.dark > 5);
    assert.deepEqual(latency.confirmed, [true, true], 'both Home badges must clear after their own PDF is current');
    assert.ok(latency.finished, 'pending work left after reconnect');
    return;
  }
  if (variant === '--offline-export') return offlineExport(original);
  // Only the export test may accept a forced upload. The other modes require automatic publication.
  let expected = last[0].snapshot;
  let fromNative, fromBrowser;
  if (variant === '--export') [fromNative, fromBrowser] = await exportBoth();
  if (variant === '--auto' || variant === '--conflict') {
    await wait('matching saved revisions without Save now', async () => {
      const [a, aSave] = await native([['doc.session.state', []], ['doc.save_state.state', []]]);
      const bSave = await cmd('doc.save_state.state');
      const b = await cmd('doc.session.state');
      if (a.snapshot !== b.snapshot || aSave.phase !== 'saved' || bSave.phase !== 'saved') return false;
      assert.equal(a.live, 4);
      assert.equal(b.live, 4);
      expected = a.snapshot;
      return true;
    }, 90_000);
  }
  const reader = await pdfReader();
  if (variant !== '--export') {
    if (conflict) assert.equal(conflict.hits, 1, 'precondition fault must hit a real upload');
    assert.equal(nativePdf, undefined, 'a manual export was requested');
    const data = Buffer.from(mock.drive.content(id));
    assert.ok(!data.equals(original), 'Drive still contains the original PDF');
    const uploaded = await verify(reader, data, home ? null : expected);
    assert.deepEqual(problems, []);
    console.log(JSON.stringify({ variant, commit, dirty, convergenceMs: latency, uploaded,
      revisions: mock.drive.file(id).revisions.length }, null, 2));
    return;
  }
  debug({ expected, title: last[0].name });
  const android = await verify(reader,fromNative,expected);
  debug({android});
  const webCopy = await verify(reader,fromBrowser,expected);
  debug({webCopy});
  await wait('Drive PDF updated', async () => {
    await native();
    return !Buffer.from(mock.drive.content(id)).equals(original);
  }, 60_000);
  const uploaded = await verify(reader,Buffer.from(mock.drive.content(id)),expected);
  assert.deepEqual(problems, []);
  // The host does not emulate Android settings or raster image encoding.
  assert.deepEqual([...unsupported].filter(op => op !== 11 && op !== 17), [], 'unhandled native service');
  assert.equal((await state()).every(s => s.snapshot === expected && !s.failed), true);
  const key = dirty ? 'stress.nativeWeb' : 'sync.nativeWeb';
  console.log(JSON.stringify({ [key]: {
    value:true, command:'npm run build && node native/stress/cross.mjs', date, commit, dirty,
    scope:'Production Rust native editor and Chromium wasm editor on separate stores. Local Google Drive mock. No Android bitmap encoder, real account or TURN. Each edits offline, reconnects and exports. PDF.js renders and Rust decodes both copies plus the uploaded PDF.',
    details:{ initialItems:2, mergedItems:4, convergenceMs:latency, android, web:webCopy, uploaded }
  } }, null, 2));
}
try {
  await test();
} catch (e) {
  console.error(String(e).slice(0,280));
  if (process.env.IHN_STRESS_DEBUG) {
    console.error(e.stack?.split('\n').slice(0,6).map(s=>s.slice(0,120)), 'unsupported', [...unsupported], 'browser errors', problems);
    if (child.exitCode === null && !pipeError && ready) {
      const names = ['auth.state','doc.open.state','doc.session.state','collab.state','export.user.state','export.upload.state','doc.save_state.state','export.headless.state'];
      console.error('native', JSON.stringify(await native(names.map(n=>[n,[]]))).slice(0,3200));
      if (page && !page.isClosed()) console.error('web', JSON.stringify(await Promise.all(names.map(n=>cmd(n)))).slice(0,3200));
    }
  }
  process.exitCode = 1;
} finally {
  if (child.exitCode === null && !child.stdin.destroyed && !pipeError) child.stdin.end('{"stop":true}\n');
  if (link) await link.finish();
  await Promise.allSettled([browser?.close(),drive.close(),web.close()]);
  const [code] = await ended;
  if (code !== 0) process.exitCode = 1;
}
