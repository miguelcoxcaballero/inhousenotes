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
  const items = page => page.evaluate(() => { const s = self.__IHN_TEST_API__?.cmd('doc.state'); return s?.items ?? s; });

  let [page, ms] = await open();
  log('openMs', ms);
  await page.waitForFunction(() => document.querySelectorAll('.page-wrapper').length >= 1);
  await sleep(4000);
  log('pages', await page.evaluate(() => document.querySelectorAll('.page-wrapper').length)); log('openLongTasks', await longest(page)); log('memory', await memory(page));
  log('state', await items(page));

  await page.mouse.move(600, 500);
  for (let k = 0; k < 160; k++) { await page.mouse.wheel(0, 240); await sleep(8); }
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
