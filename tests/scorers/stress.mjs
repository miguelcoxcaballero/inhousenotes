// Stress evidence: a 300-page, 100,000-stroke document (or --pages/--strokes) in the built checkout.
//
//   cargo run --release --manifest-path rust/Cargo.toml -p ihn-app --example stress -- /tmp/stress.pdf
//   npm run build && node tests/scorers/stress.mjs /tmp/stress.pdf [--out file.json]
//
// Opens it, scrolls through it, jumps to the end, writes there, waits for the green dot, kills the tab in the middle of
// more writing and opens it again: every stroke that was drawn before the kill must be there.
import fs from 'node:fs';
import path from 'node:path';
import { chromium } from '@playwright/test';
import { startServer } from '../v6/server.mjs';
import { createMock } from '../v6/mock/google.mjs';
import { addAccounts, ANA } from '../v6/mock/fixtures.mjs';
import { chromiumExecutable } from '../v6/parity/matrix.mjs';

const opt = (name, fallback) => { const i = process.argv.indexOf(`--${name}`); return i < 0 ? fallback : process.argv[i + 1]; };
const root = path.resolve(opt('root', new URL('../..', import.meta.url).pathname)), data = fs.readFileSync(process.argv[2]);
const sleep = ms => new Promise(r => setTimeout(r, ms)), out = { pdfMb: +(data.length / 1048576).toFixed(1) }, t0 = Date.now();
const log = (k, v) => { out[k] = v; if (opt('out')) fs.writeFileSync(opt('out'), JSON.stringify(out, null, 1)); console.log(`${((Date.now() - t0) / 1000).toFixed(1)} s  ${k}: ${JSON.stringify(v)}`); };
const server = await startServer({ root, overlay: path.join(root, 'build') });
const browser = await chromium.launch({ executablePath: chromiumExecutable() });
try {
  const context = await browser.newContext({ viewport: { width: 1200, height: 900 }, serviceWorkers: 'block' });
  const mock = createMock({ drive: { now: () => Date.now() } }); addAccounts(mock);
  const file = mock.drive.addFile({ id: 'stress-doc', name: 'Stress.pdf', owner: ANA, data, modifiedTime: '2026-10-29T09:00:00.000Z' });
  await mock.install(context);
  await context.addInitScript(e => {
    if (!localStorage.getItem('seeded')) { localStorage.setItem('seeded', '1'); for (const [k, v] of Object.entries(e)) localStorage.setItem(k, v); }
    window.__long = []; new PerformanceObserver(l => { for (const e of l.getEntries()) window.__long.push([Math.round(e.startTime), Math.round(e.duration)]); }).observe({ type: 'longtask', buffered: true });
  }, mock.session(ANA));
  const errors = [], open = async () => {
    const page = await context.newPage(); page.on('pageerror', e => errors.push(e.message)); page.on('crash', () => errors.push('CRASH'));
    const start = Date.now(); await page.goto(`${server.url}/?drive=${file.id}&e2e=1`);
    await page.waitForFunction(() => { const c = document.querySelector('canvas.page-canvas'); return c && c.offsetParent && c.width > 0; }, null, { timeout: 180_000 });
    return [page, Date.now() - start];
  };
  const longest = async page => page.evaluate(() => { const l = window.__long.splice(0).map(x => x[1]); return { count: l.length, worst: Math.max(0, ...l) }; });
  const memory = async page => { const cdp = await context.newCDPSession(page); await cdp.send('HeapProfiler.collectGarbage'); const h = await cdp.send('Runtime.getHeapUsage'); await cdp.detach(); return { heapMb: Math.round((h.usedSize + (h.backingStorageSize || 0)) / 1048576), wasmMb: Math.round((await page.evaluate(() => self.__IHN_TEST_API__?.wasmMemoryBytes?.() || 0)) / 1048576) }; };
  const items = page => page.evaluate(() => self.__IHN_TEST_API__?.cmd('doc.session.state'));
  // Trace of the save: which calls block the page and for how long.
  const traced = async (page, drive) => {
    const cdp = await context.newCDPSession(page), events = [], on = e => events.push(...e.value); cdp.on('Tracing.dataCollected', on);
    await cdp.send('Tracing.start', { transferMode: 'ReportEvents', traceConfig: { includedCategories: ['toplevel', 'devtools.timeline', 'disabled-by-default-v8.cpu_profiler'] } });
    await drive();
    const done = new Promise(r => cdp.once('Tracing.tracingComplete', r)); await cdp.send('Tracing.end'); await done; await cdp.detach();
    const main = new Set(events.filter(e => e.ph === 'M' && e.name === 'thread_name' && e.args.name === 'CrRendererMain').map(e => `${e.pid}:${e.tid}`));
    const slow = events.filter(e => e.ph === 'X' && main.has(`${e.pid}:${e.tid}`) && e.dur > 20_000).map(e => [e.name, Math.round(e.dur / 1000), e.args?.data?.functionName || e.args?.data?.type || '']);
    // CPU samples inside the slow tasks, by function.
    const chunks = events.filter(e => e.name === 'ProfileChunk'), by = {};
    for (const pid of new Set(chunks.map(c => c.pid + ':' + c.id))) {
      const mine = chunks.filter(c => c.pid + ':' + c.id === pid), nodes = new Map(); let ts = events.find(e => e.name === 'Profile' && e.pid + ':' + e.id === pid)?.args.data.startTime || 0;
      const long = events.filter(e => e.ph === 'X' && main.has(`${e.pid}:${e.tid}`) && /RunTask/.test(e.name) && e.dur > 40_000);
      for (const c of mine) { for (const n of c.args.data.cpuProfile?.nodes || []) nodes.set(n.id, n); const s = c.args.data.cpuProfile?.samples || [], d = c.args.data.timeDeltas || []; s.forEach((id, i) => { ts += d[i] || 0; if (!long.some(l => ts >= l.ts && ts <= l.ts + l.dur)) return; let n = nodes.get(id), path = []; for (let k = 0; n && k < 3; k++) { path.push(n.callFrame.functionName || '?'); n = nodes.get(n.parent); } const key = path.join(' < '); by[key] = (by[key] || 0) + (d[i] || 0) / 1000; }); }
    }
    return { slow: slow.slice(0, 20), top: Object.entries(by).sort((a, b) => b[1] - a[1]).slice(0, 25).map(([k, v]) => [Math.round(v), k.slice(0, 260)]) };
  };

  let [page, ms] = await open();
  log('openMs', ms);
  await page.waitForFunction(() => document.querySelectorAll('.page-wrapper').length >= 1);
  await sleep(4000);
  log('pages', await page.evaluate(() => document.querySelectorAll('.page-wrapper').length)); log('openLongTasks', await longest(page)); log('memory', await memory(page));
  log('state', await items(page));

  await page.mouse.move(600, 500);
  // What the reader sees in the middle of the view while it moves: ink (canvas or preview) or an empty sheet.
  const seen = { samples: 0, empty: 0 };
  for (let k = 0; k < 160; k++) {
    await page.mouse.wheel(0, 240); await sleep(8);
    const sheet = await page.evaluate(() => {
      const w = document.elementFromPoint(innerWidth / 2, innerHeight / 2)?.closest('.page-wrapper'); if (!w) return null;
      return !!w.querySelector('canvas.page-canvas') || /url\("?data:image\/jpeg/.test(w.style.backgroundImage);
    });
    if (sheet !== null) { seen.samples++; if (!sheet) seen.empty++; }
  }
  log('scrollEmptySheets', seen);
  log('scrollLongTasks', await longest(page));
  await page.evaluate(() => { const c = [...document.querySelectorAll('.page-wrapper')].at(-1); c.scrollIntoView({ block: 'center' }); });
  await sleep(1500); log('jumpLongTasks', await longest(page));

  await page.locator('#mode-toggle-btn').first().evaluate(b => b.click());
  await page.waitForFunction(() => { const p = document.querySelector('[data-tool="pen"]'); return p && !p.disabled; }, null, { timeout: 60_000 });
  await sleep(1500); await longest(page);
  const cdp = await context.newCDPSession(page);
  const stroke = async (p, session, y) => { const s = (type, x, dy, buttons) => session.send('Input.dispatchMouseEvent', { type, x, y: y + dy, button: 'left', buttons, clickCount: type === 'mouseMoved' ? 0 : 1, pointerType: 'pen', force: 0.5 }); await s('mousePressed', 450, 0, 1); for (let k = 1; k < 40; k++) await s('mouseMoved', 450 + k * 6, Math.sin(k / 3) * 10, 1); await s('mouseReleased', 690, 0, 0); };
  for (let n = 0; n < 12; n++) await stroke(page, cdp, 200 + n * 30);
  log('writeLongTasks', await longest(page));
  await sleep(6000); log('saveLongTasksPlain', await longest(page)); for (let n = 0; n < 4; n++) await stroke(page, cdp, 600 + n * 20);
  log('saveTrace', await traced(page, () => sleep(9000)));
  const before = file.version ?? file.headRevisionId, start = Date.now();
  await page.waitForFunction(() => /saved|green/i.test(document.querySelector('#save-indicator, [data-save-state]')?.outerHTML || ''), null, { timeout: 5000 }).catch(() => {});
  while (Date.now() - start < 120_000 && (mock.drive.file(file.id).version ?? mock.drive.file(file.id).headRevisionId) === before) await sleep(100);
  log('driveMs', Date.now() - start); await sleep(1500); log('saveLongTasks', await longest(page)); log('memoryAfterSave', await memory(page));
  log('state2', await items(page));
  for (let n = 0; n < 6; n++) await stroke(page, cdp, 230 + n * 30);
  await sleep(300);
  await Promise.race([cdp.send('Page.crash').catch(() => {}), sleep(2000)]); // never answers
  await Promise.race([page.close().catch(() => {}), sleep(5000)]);
  errors.splice(0, errors.length, ...errors.filter(e => e !== 'CRASH'));
  [page, ms] = await open(); log('reopenMs', ms); await sleep(4000);
  log('state3', await items(page)); log('reopenLongTasks', await longest(page)); log('errors', errors);
} finally { await browser.close(); await server.close?.(); }
setTimeout(() => process.exit(0), 5000).unref();
if (opt('out')) fs.writeFileSync(opt('out'), JSON.stringify(out, null, 1));
