// Evidence for the web categories (3, 7, 10a, 10b): measures the built checkout (build/) and writes evidence keys.
//
//   npm run build && node tests/scorers/web.mjs --profile desktop|mobile [--runs 3] [--out file.json]
//
// desktop: 1440×900, no throttle. mobile: 412×915, touch, 4× CPU slowdown from navigation; first visit at 1.6 Mbps/150 ms.
// Frame work = main-thread task time between two consecutive main-thread frames (from a trace), so it does not depend on
// the runner's 60 Hz display: a frame passes when its work fits the budget. It excludes raster, GPU and scan-out, which
// need a real device. The pen is sent at 120 Hz without waiting for acknowledgements.
import fs from 'node:fs';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { chromium } from '@playwright/test';
import { startServer } from '../v6/server.mjs';
import { createMock } from '../v6/mock/google.mjs';
import { addScene, addAccounts, fixtures, ANA } from '../v6/mock/fixtures.mjs';
import { chromiumExecutable } from '../v6/parity/matrix.mjs';

const opt = (name, fallback) => { const i = process.argv.indexOf(`--${name}`); return i < 0 ? fallback : process.argv[i + 1]; };
const profile = opt('profile', 'desktop'), runs = Number(opt('runs', 3)), mobile = profile === 'mobile';
const root = path.resolve(new URL('../..', import.meta.url).pathname);
const sleep = ms => new Promise(r => setTimeout(r, ms));
const pct = (xs, p) => { const s = [...xs].sort((a, b) => a - b); return s.length ? s[Math.min(s.length - 1, Math.floor(s.length * p))] : null; };
const r1 = x => x == null ? null : Math.round(x * 10) / 10;
const server = await startServer({ root, overlay: path.join(root, 'build'), gzip: true });
const browser = await chromium.launch({ executablePath: chromiumExecutable() });

async function session({ scene, slow = false, throttle = mobile } = {}) {
  const context = await browser.newContext(mobile ? { viewport: { width: 412, height: 915 }, deviceScaleFactor: 2.625, hasTouch: true, isMobile: true, serviceWorkers: 'block' } : { viewport: { width: 1440, height: 900 }, serviceWorkers: 'block' });
  const mock = createMock({ drive: { now: () => Date.now() } }); addAccounts(mock);
  fixtures.library(mock);
  const file = scene ? addScene(mock, scene, { title: `${scene}.pdf` }) : null;
  await mock.install(context);
  await context.addInitScript(e => { if (!localStorage.getItem('seeded')) { localStorage.setItem('seeded', '1'); for (const [k, v] of Object.entries(e)) localStorage.setItem(k, v); } }, mock.session(ANA));
  const page = await context.newPage(), errors = [];
  page.on('pageerror', e => errors.push(e.message));
  const cdp = await context.newCDPSession(page);
  if (throttle) await cdp.send('Emulation.setCPUThrottlingRate', { rate: 4 });
  if (slow) { await cdp.send('Network.enable'); await cdp.send('Network.emulateNetworkConditions', { offline: false, latency: 150, downloadThroughput: 1.6e6 / 8, uploadThroughput: 0.75e6 / 8 }); }
  return { context, page, cdp, file, errors };
}
async function when(page, fn, timeout = 90_000) {
  const end = Date.now() + timeout;
  for (;;) { const v = await page.evaluate(fn).catch(() => 0); if (v) return v; if (Date.now() > end) throw new Error(`timeout: ${fn}`); await sleep(10); }
}
const homeReady = () => { const c = document.querySelector('#drive-recents .drive-card'); return c && c.offsetParent ? performance.now() : 0; };
const canvasReady = () => { const c = document.querySelector('canvas.page-canvas'); return c && c.offsetParent && c.width > 0 ? performance.now() : 0; };

/** Self time per event name on the main thread, in ms per frame (what to optimise next). */
function breakdown(events, key, frames) {
  const self = {}, stack = [];
  for (const e of events.filter(e => e.ph === 'X' && `${e.pid}:${e.tid}` === key).sort((a, b) => a.ts - b.ts || b.dur - a.dur)) {
    while (stack.length && stack.at(-1).end <= e.ts) stack.pop();
    const name = e.name === 'FunctionCall' || e.name === 'EventDispatch' ? `${e.name} ${e.args?.data?.functionName || e.args?.data?.type || ''}`.trim() : e.name;
    self[name] = (self[name] || 0) + e.dur;
    if (stack.length) self[stack.at(-1).name] -= e.dur;
    stack.push({ name, end: e.ts + e.dur });
  }
  return Object.fromEntries(Object.entries(self).sort((a, b) => b[1] - a[1]).slice(0, 18).map(([k, v]) => [k, Math.round(v / frames) / 1000]));
}

/** Main-thread work (ms) of every frame while `drive` runs. */
async function frameWork(s, drive, phase) {
  const events = [], on = e => events.push(...e.value);
  s.cdp.on('Tracing.dataCollected', on);
  await s.cdp.send('Tracing.start', { transferMode: 'ReportEvents', traceConfig: { includedCategories: ['toplevel', 'devtools.timeline', 'disabled-by-default-devtools.timeline', 'disabled-by-default-devtools.timeline.frame'] } });
  await drive();
  const done = new Promise(r => s.cdp.once('Tracing.tracingComplete', r));
  await s.cdp.send('Tracing.end'); await done; s.cdp.off('Tracing.dataCollected', on);
  // The page's renderer is the main thread with most frames (workers and spare renderers have none).
  const mains = events.filter(e => e.ph === 'M' && e.name === 'thread_name' && e.args.name === 'CrRendererMain').map(e => `${e.pid}:${e.tid}`);
  const framesOf = key => events.filter(e => `${e.pid}:${e.tid}` === key && /BeginMainThreadFrame$/.test(e.name)).map(e => e.ts).sort((a, b) => a - b);
  const main = mains.map(k => [k, framesOf(k)]).sort((a, b) => b[1].length - a[1].length)[0];
  if (!main || main[1].length < 10) throw new Error('no frames in the trace');
  const [key, starts] = main;
  const tasks = events.filter(e => e.ph === 'X' && `${e.pid}:${e.tid}` === key && /RunTask$/.test(e.name)).sort((a, b) => a.ts - b.ts);
  (out.breakdown ||= {})[phase] ||= breakdown(events, key, starts.length);
  const work = new Array(starts.length).fill(0);
  let f = 0, end = 0;
  for (const t of tasks) {
    if (t.ts < end) continue; // nested
    end = t.ts + t.dur;
    while (f + 1 < starts.length && starts[f + 1] <= t.ts) f++;
    if (t.ts + t.dur >= starts[0]) work[f] += t.dur / 1000; // the task that starts a frame belongs to it
  }
  return work.slice(0, -1);
}
const share = (xs, limit) => xs.filter(x => x <= limit).length / xs.length;

const out = { profile, runs, detail: {} };
const list = (name, v) => { (out.detail[name] ||= []).push(v); };
try {
  for (let i = 0; i < runs; i++) {
    let s = await session();
    await s.page.goto(`${server.url}/?e2e=1`); list('home', await when(s.page, homeReady));
    if (i === 0) {
      await sleep(8000);
      const probe = async ms => { const a = Object.fromEntries((await s.cdp.send('Performance.getMetrics')).metrics.map(m => [m.name, m.value])); await sleep(ms); const b = Object.fromEntries((await s.cdp.send('Performance.getMetrics')).metrics.map(m => [m.name, m.value])); return { tasks: b.TaskDuration - a.TaskDuration, layouts: b.LayoutCount - a.LayoutCount, styles: b.RecalcStyleCount - a.RecalcStyleCount }; };
      await s.cdp.send('Performance.enable');
      out.detail.idleHome = await probe(20_000);
    }
    await s.context.close();
    if (mobile) { s = await session({ slow: true }); await s.page.goto(`${server.url}/?e2e=1`); list('slowFirst', await when(s.page, homeReady) / 1000); await s.context.close(); }
    s = await session({ scene: 'dense-20' });
    await s.page.goto(`${server.url}/?drive=${s.file.id}&e2e=1`); list('open', await when(s.page, canvasReady));
    await sleep(3000);
    const heap = await s.cdp.send('HeapProfiler.collectGarbage').then(() => s.cdp.send('Runtime.getHeapUsage'));
    list('memoryMb', (heap.usedSize + (heap.backingStorageSize || 0)) / 1048576);
    await s.context.close();

    s = await session({ scene: 'dense-page' });
    await s.page.goto(`${server.url}/?drive=${s.file.id}&e2e=1`); await when(s.page, canvasReady);
    await s.page.locator('#mode-toggle-btn').first().evaluate(b => b.click());
    await s.page.waitForFunction(() => { const pen = document.querySelector('[data-tool="pen"]'); return pen && !pen.disabled; }, null, { timeout: 60_000 });
    await sleep(3000);
    const box = await s.page.evaluate(() => { const r = document.querySelector('canvas.page-canvas').getBoundingClientRect(); return { x: Math.max(r.left, 0), y: Math.max(r.top, 80), w: Math.min(r.right, innerWidth) - Math.max(r.left, 0), h: Math.min(r.bottom, innerHeight - 60) - Math.max(r.top, 80) }; });
    const pen = (type, x, y, buttons, force) => s.cdp.send('Input.dispatchMouseEvent', { type, x, y, button: 'left', buttons, clickCount: type === 'mouseMoved' ? 0 : 1, pointerType: 'pen', force }).catch(() => {});
    list('pen', await frameWork(s, async () => {
      for (let n = 0; n < 14; n++) {
        const x = box.x + box.w * (0.12 + (n % 4) * 0.18), y = box.y + box.h * (0.2 + (n >> 2) * 0.17), sent = [pen('mousePressed', x, y, 1, 0.4)];
        for (let k = 1, t = performance.now(); k <= 48; k++) { sent.push(pen('mouseMoved', x + k * box.w * 0.003, y + Math.sin(k / 3) * 14, 1, 0.4 + 0.3 * Math.sin(k / 9))); t += 8.33; await sleep(Math.max(0, t - performance.now())); }
        sent.push(pen('mouseReleased', x + box.w * 0.15, y, 0, 0)); await Promise.all(sent); await sleep(80);
      }
    }, 'pen'));
    const cx = box.x + box.w / 2, cy = box.y + box.h / 2;
    const wheel = async (n, dy, modifiers = 0) => { for (let k = 0; k < n; k++) { await s.cdp.send('Input.dispatchMouseEvent', { type: 'mouseWheel', x: cx, y: cy, deltaX: 0, deltaY: k < n / 2 ? dy : -dy, modifiers }); await sleep(16); } };
    list('scroll', await frameWork(s, () => wheel(70, 90), 'scroll'));
    list('zoom', await frameWork(s, () => wheel(40, -60, 2), 'zoom'));
    if (s.errors.length) throw new Error(`page errors: ${s.errors.join('; ')}`);
    await s.context.close();
  }
} finally { await browser.close(); await server.close?.(); }

const med = k => pct(out.detail[k], 0.5), all = k => out.detail[k].flat(), budget = mobile ? 16.67 : 8.33;
const frames = [...all('pen'), ...all('scroll'), ...all('zoom')];
const values = mobile
  ? { 'web.mobileHome': r1(med('home')), 'web.slowFirst': r1(med('slowFirst')), 'web.mobileOpen': r1(med('open')), 'web.mobilePenP95': r1(pct(all('pen'), 0.95)), 'web.memoryMb': r1(med('memoryMb')), 'web.mobileFrames': Math.round(share(frames, budget) * 1e4) / 1e4 }
  : { 'web.desktopHome': r1(med('home')), 'web.desktopOpen': r1(med('open')), 'web.desktopPenP95': r1(pct(all('pen'), 0.95)), 'web.desktopZoomP95': r1(pct([...all('scroll'), ...all('zoom')], 0.95)), 'web.desktopFrames': Math.round(share(frames, budget) * 1e4) / 1e4 };
for (const k of ['pen', 'scroll', 'zoom']) { const xs = all(k); out.detail[k] = { frames: xs.length, p50: r1(pct(xs, 0.5)), p95: r1(pct(xs, 0.95)), p99: r1(pct(xs, 0.99)), max: r1(Math.max(...xs)), within833: r1(share(xs, 8.33) * 100), within1667: r1(share(xs, 16.67) * 100) }; }
const commit = execFileSync('git', ['rev-parse', 'HEAD'], { cwd: root, encoding: 'utf8' }).trim();
out.evidence = Object.fromEntries(Object.entries(values).map(([k, value]) => [k, { value, command: `node tests/scorers/web.mjs --profile ${profile} --runs ${runs}`, commit, date: new Date().toISOString().slice(0, 10), scope: `${process.env.GITHUB_ACTIONS ? 'GitHub ubuntu runner' : 'local container'}, headless Chromium, Drive mock${mobile ? ', 4x CPU slowdown' : ''}` }]));
if (opt('out')) { fs.mkdirSync(path.dirname(path.resolve(opt('out'))), { recursive: true }); fs.writeFileSync(opt('out'), JSON.stringify(out, null, 1)); }
console.log(JSON.stringify({ values, detail: out.detail, breakdown: out.breakdown }, null, 1));
