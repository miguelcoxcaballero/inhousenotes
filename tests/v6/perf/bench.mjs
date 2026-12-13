// Focused benchmarks, 5.18.0 vs v6 (W6.2): the same UI actions, Drive mock and fixtures for both apps.
//
//   node tests/v6/perf/bench.mjs --app v5|v6 [--root <tree>] [--overlay build] [--throttle 1|4] [--runs 3]
//        [--only boot,open,pen,erase,lasso,scroll,zoom,pinch,export] [--out file.json]
//
// Nothing app-specific is read: listener and rAF times come from wrapping `addEventListener` and
// `requestAnimationFrame` before either app loads, CPU from CDP `Performance.getMetrics`. Reported (ms unless noted):
//   boot      navigation → first Home card visible (signed in, small library); v6 also wasm compile+instantiate
//   open      navigation → first page canvas visible for `dense-20` (a 5.x PDF, 20 pages × 120 strokes × 40 points);
//             heap MB (JS heap after GC) and wasm MB after the open settles
//   pen       on `dense-page` (2400 strokes × 12 points on page 0): listener ms per pointermove, CPU ms per
//             move, rAF ms per frame p95, frame interval p95
//             BENCH_PDF_PLAN=1 times the v6 editor event up to the first message per PDF job.
//             BENCH_PEN_DETAIL=1 records per-contact JS, synchronous geometry and canvas time with BENCH_PEN_HZ.
//             BENCH_TRACE_COMPILE=1 counts synchronous wasm compilations during the first pen press and stroke.
//             BENCH_STALLS=1 records the worst long animation frames and their script attribution, when supported.
//             BENCH_PEN_GAP_MS=205 counts timers during contact and measures stalls between letters and during the final 1100 ms pause.
//             BENCH_CHECKPOINT_WORK=1 with BENCH_PEN_GAP_MS=1500 samples timers near the 1200 ms local checkpoint.
//             BENCH_PREVIEW_WORK=1 with BENCH_PEN_GAP_MS=420 times callbacks drawing A4 scroll previews.
//             BENCH_INK_MESSAGES=1 counts live points, presence and committed batches over BroadcastChannel.
//             BENCH_SAVE_PAINT=1 counts editor save-trigger mutations and colour transitions during timed strokes.
//             BENCH_PEN_DPR=2 also exercises high-density backing stores and reports preview size.
//             BENCH_LIVE_READER=1 opens a second window and checks live delivery and overlay drawing.
//             BENCH_SHARED_PEN=1 enables collaboration on the dense pen workload and records Drive writes.
//             BENCH_PEN_HZ=120 drives short contacts without waiting for renderer acknowledgements.
//             BENCH_PRESSURE=1 varies force and samples intervals during pen contact.
//             BENCH_PRODUCTION=1 runs boot and editor scenes on the shipping wasm. BENCH_PEN_OFFLINE=1 disconnects after open.
//             BENCH_JOURNAL=1 times the IndexedDB commit callbacks with 30 imported history entries.
//             BENCH_HISTORY_WORK=1 times history planning across timers and worker replies with BENCH_PEN_GAP_MS=1650.
//   erase / lasso  the same for the eraser and a lasso loop + release on the dense page
//   scroll / zoom / pinch  wheel, ctrl+wheel and two-finger pinch: frame interval p95/max, CPU ms per step
//   export    Export PDF of dense-20 → download event
//   longpen   --only longpen measures one pressure-varying input of 4,097 samples on the same dense page.
import { holdLongPen, liftLongPen, trackInkBroadcasts } from '../fixtures/pen.mjs';
import fs from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import { chromium } from '@playwright/test';
import { startServer } from '../server.mjs';
import { createMock } from '../mock/google.mjs';
import { addScene, addAccounts, fixtures, ANA, BEN } from '../mock/fixtures.mjs';
import { chromiumExecutable } from '../parity/matrix.mjs';
import { ensureV5Ref, REPO } from '../parity/run.mjs';

const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));
const median = xs => { const s = xs.slice().sort((a, b) => a - b); return s.length ? s[Math.floor((s.length - 1) / 2)] : null; };
const pct = (xs, p) => { const s = xs.slice().sort((a, b) => a - b); return s.length ? s[Math.min(s.length - 1, Math.floor(s.length * p))] : null; };
// Polls from Node (5.18.0's e2e mode replaces page timers, which stalls Playwright's in-page polling).
async function poll(page, fn, timeout = 60_000) {
  const end = Date.now() + timeout;
  for (;;) {
    const v = await page.evaluate(fn).catch(() => 0);
    if (v) return v;
    if (Date.now() > end) throw new Error(`timeout waiting for ${fn}`);
    await sleep(5);
  }
}
const r2 = x => x == null ? null : Math.round(x * 100) / 100;

// Runs in the page before any app script.
function instrument() {
  const B = self.__bench = { events: [], frames: new Map(), intervals: [], last: 0 };
  const TYPES = new Set(['pointerdown', 'pointermove', 'pointerup', 'pointerrawupdate', 'pointercancel', 'wheel', 'touchstart', 'touchmove', 'touchend', 'scroll', 'mousemove', 'mousedown', 'mouseup']);
  const seen = new WeakMap(), wrapped = new WeakMap();
  const add = EventTarget.prototype.addEventListener, remove = EventTarget.prototype.removeEventListener;
  const wrap = fn => {
    let w = wrapped.get(fn);
    if (!w) {
      w = function (event) {
        const t = performance.now();
        try { return typeof fn === 'function' ? fn.call(this, event) : fn.handleEvent(event); } finally {
          let entry = seen.get(event);
          if (!entry) { entry = { type: event.type, ms: 0, calls: 0 }; seen.set(event, entry); B.events.push(entry); }
          entry.ms += performance.now() - t;
          entry.calls++;
        }
      };
      wrapped.set(fn, w);
    }
    return w;
  };
  EventTarget.prototype.addEventListener = function (type, fn, options) { return add.call(this, type, fn && TYPES.has(type) ? wrap(fn) : fn, options); };
  EventTarget.prototype.removeEventListener = function (type, fn, options) { return remove.call(this, type, fn && TYPES.has(type) ? (wrapped.get(fn) || fn) : fn, options); };
  const raf = window.requestAnimationFrame.bind(window);
  window.requestAnimationFrame = cb => raf(t => { const s = performance.now(); try { cb(t); } finally { B.frames.set(t, (B.frames.get(t) || 0) + performance.now() - s); } });
  let contact = false;
  B.contactIntervals = [];
  add.call(window, 'pointerdown', e => { if (e.pointerType === 'pen') contact = true; }, true);
  for (const type of ['pointerup', 'pointercancel']) {
    add.call(window, type, e => { if (e.pointerType === 'pen') contact = false; }, true);
  }
  const tick = t => {
    if (B.last) {
      B.intervals.push(t - B.last);
      if (contact) B.contactIntervals.push(t - B.last);
    }
    B.last = t;
    raf(tick);
  };
  raf(tick);
  B.reset = () => { B.contactIntervals = []; B.events = []; B.frames = new Map(); B.intervals = []; B.last = 0; };
}

// Group by the actual dispatched PointerEvent. Include capture and bubble
// without charging pointermove, idle tasks or the next animation frame to down.
function detailPresses() {
  const events = self.__pressWork = new WeakMap();
  window.addEventListener('pointerdown', e => {
    if (e.pointerType === 'pen') events.set(e, { rect: 0, canvas: 0, reads: 0, draws: 0 });
  }, true);
  function time(proto, name, key, counter) {
    const original = proto[name];
    proto[name] = function (...args) {
      const row = events.get(window.event);
      if (!row) return original.apply(this, args);
      const at = performance.now();
      try { return original.apply(this, args); }
      finally { row[key] += performance.now() - at; row[counter]++; }
    };
  }
  time(Element.prototype, 'getBoundingClientRect', 'rect', 'reads');
  for (const op of ['clearRect', 'stroke', 'fill', 'drawImage']) time(CanvasRenderingContext2D.prototype, op, 'canvas', 'draws');
}

function traceStalls() {
  if (!PerformanceObserver.supportedEntryTypes.includes('long-animation-frame')) return;
  const stalls = self.__stalls = [];
  new PerformanceObserver(list => {
    for (const f of list.getEntries()) {
      const scripts = f.scripts.map(s => ({
        fn: s.sourceFunctionName || s.invoker, ms: Math.round(s.duration), layout: Math.round(s.forcedStyleAndLayoutDuration)
      }));
      stalls.push({ at: Math.round(f.startTime), duration: Math.round(f.duration), blocking: Math.round(f.blockingDuration),
        scripts: scripts.sort((a, b) => b.ms - a.ms).slice(0, 3) });
    }
  }).observe({ type: 'long-animation-frame' });
}

// Only enabled for the v6 PDF preparation probe. Includes the rest of the
// wasm event and output queue before the first post, but excludes PDF assembly
// and upload. Take the first message, since the template can arrive later.
function tracePdfPlans() {
  const plans = self.__plans = [], seen = new Set();
  const api = Object.getOwnPropertyDescriptor(WebAssembly.Instance.prototype, 'exports');
  const bound = new WeakMap();
  let started;
  Object.defineProperty(WebAssembly.Instance.prototype, 'exports', {
    ...api, get() {
      const ex = api.get.call(this);
      if (!ex.ihn_event) return ex;
      if (!bound.has(this)) bound.set(this, { ...ex, ihn_event(...args) {
        started = performance.now();
        return ex.ihn_event(...args);
      } });
      return bound.get(this);
    }
  });
  const post = Worker.prototype.postMessage;
  Worker.prototype.postMessage = function (message, ...rest) {
    const b = message?.bytes;
    if (started !== undefined && b?.[0] === 1 && [1, 2, 9].includes(b[1]) && b.length >= 6) {
      const id = new DataView(b.buffer, b.byteOffset, b.byteLength).getUint32(2, true);
      if (!seen.has(id)) {
        seen.add(id);
        plans.push({ id, firstOp: b[1], ms: Math.round((performance.now() - started) * 100) / 100 });
      }
    }
    return post.call(this, message, ...rest);
  };
}

// Time the browser callbacks that can block the start of the next stroke.
// This covers synchronous work on acknowledgement, after the write has
// committed. It excludes the database transaction itself and driver latency.
function timeJournal() {
  const descriptor = Object.getOwnPropertyDescriptor(IDBTransaction.prototype, 'oncomplete');
  const times = self.__journalTimes = [];
  Object.defineProperty(IDBTransaction.prototype, 'oncomplete', {
    ...descriptor,
    set(fn) {
      if (typeof fn !== 'function' || this.mode !== 'readwrite' || !this.objectStoreNames.contains('ops')) {
        return descriptor.set.call(this, fn);
      }
      descriptor.set.call(this, function (...args) {
        const start = performance.now();
        try { return fn.apply(this, args); }
        finally { times.push(performance.now() - start); }
      });
    }
  });
}

// Keep this opt-in so the standard benchmark has no timer instrumentation.
function timePenGaps({ trackPreviews, trackChunks, trackHistory }) {
  // Before offload the timer also builds the history Blob. With offload
  // count both sending the plan request and handling the worker response.
  let sent = 0, assets = 0;
  if (trackHistory) {
    const rows = self.__history = [];
    const post = Worker.prototype.postMessage;
    Worker.prototype.postMessage = function (...args) {
      if (args[0]?.bytes?.[0] === 2) sent += args[0].bytes.byteLength;
      return post.apply(this, args);
    };
    const handler = Object.getOwnPropertyDescriptor(Worker.prototype, 'onmessage');
    Object.defineProperty(Worker.prototype, 'onmessage', {
      ...handler,
      set(fn) {
        if (typeof fn !== 'function') return handler.set.call(this, fn);
        handler.set.call(this, function (e) {
          if (e.data?.bytes?.[0] !== 2) return fn.call(this, e);
          const t = performance.now(), before = assets;
          try { return fn.call(this, e); }
          finally { rows.push({ part: 'answer', ms: performance.now() - t, asset: assets - before }); }
        });
      }
    });
    self.Blob = new Proxy(Blob, { construct(target, args, ctor) {
      const result = Reflect.construct(target, args, ctor);
      if (result.type === 'application/x-ihn6-version') assets += result.size;
      return result;
    }});
  }
  let chunks = 0;
  if (trackChunks) {
    const transaction = IDBDatabase.prototype.transaction;
    IDBDatabase.prototype.transaction = function (stores, mode, ...rest) {
      const result = transaction.call(this, stores, mode, ...rest);
      if (mode === 'readwrite' && result.objectStoreNames.contains('chunks')) chunks++;
      return result;
    };
  }
  // Attribute a timer to a preview only if it actually draws ink on
  // a detached 1:4 A4 canvas. Do not wrap live or full-page drawing.
  let previewDraws = 0, encodeTime = 0, encodes = 0;
  if (trackPreviews) {
    for (const name of ['toDataURL', 'toBlob']) {
      const original = HTMLCanvasElement.prototype[name];
      HTMLCanvasElement.prototype[name] = function (...args) {
        if (this.width !== 199 || this.height !== 281) return original.apply(this, args);
        const start = performance.now();
        try { return original.apply(this, args); }
        finally { encodes++; encodeTime += performance.now() - start; }
      };
    }
    const get = HTMLCanvasElement.prototype.getContext;
    const wrapped = new WeakSet();
    HTMLCanvasElement.prototype.getContext = function (...args) {
      const ctx = get.apply(this, args);
      if (ctx && !wrapped.has(ctx) && !this.isConnected && this.width === 199 && this.height === 281) {
        wrapped.add(ctx);
        for (const name of ['fill', 'stroke']) {
          const draw = ctx[name];
          ctx[name] = function (...values) {
            previewDraws++;
            return draw.apply(this, values);
          };
        }
      }
      return ctx;
    };
  }
  const timers = self.__gapTimers = [];
  const active = self.__contactTimers = {};
  let up = 0, index = 0, down = false;
  addEventListener('pointerdown', e => { if (e.pointerType === 'pen') { down = true; up = 0; } }, true);
  addEventListener('pointerup', e => {
    if (e.pointerType === 'pen') { down = false; index++; up = performance.now(); }
  }, true);
  const timeout = self.setTimeout;
  self.setTimeout = function (fn, ms, ...args) {
    if (typeof fn !== 'function') return timeout(fn, ms, ...args);
    return timeout(function (...values) {
      if (down) {
        const delay = Math.round(ms || 0);
        active[delay] = (active[delay] || 0) + 1;
      }
      if (!up) return fn.apply(this, values);
      const oldSent = sent, oldAssets = assets;
      const before = previewDraws, writes = chunks, oldEncodes = encodes, oldTime = encodeTime;
      const start = performance.now();
      try { return fn.apply(this, values); }
      finally {
        const ms = performance.now() - start;
        if (trackHistory && (sent !== oldSent || assets !== oldAssets)) {
          self.__history.push({ part: 'prepare', ms, sent: sent - oldSent, asset: assets - oldAssets });
        }
        timers.push({ index, at: start - up, ms, draws: previewDraws - before, checkpoints: chunks - writes,
          encodes: encodes - oldEncodes, encodeTime: encodeTime - oldTime });
      }
    }, ms, ...args);
  };
}

// BENCH_CALLS=1: canvas 2D calls per canvas (class, data-page, backing size) during the repaint window.
function countCanvasCalls() {
  const C = self.__cc = { on: false, by: new Map() };
  const label = c => c instanceof HTMLCanvasElement ? `${c.className || 'canvas'}${c.dataset.page ? '#' + c.dataset.page : ''}${c.isConnected ? '' : '(detached)'} ${c.width}x${c.height}` : `offscreen ${c.width}x${c.height}`;
  for (const proto of [CanvasRenderingContext2D.prototype, self.OffscreenCanvasRenderingContext2D?.prototype].filter(Boolean)) {
    for (const name of Object.getOwnPropertyNames(proto).filter(n => typeof Object.getOwnPropertyDescriptor(proto, n).value === 'function' && n !== 'constructor')) {
      const f = proto[name];
      proto[name] = function (...a) {
        if (C.on) { const k = `${label(this.canvas)} ${name}${name === 'drawImage' ? ' ' + (a[0]?.width + 'x' + a[0]?.height) : ''}`; C.by.set(k, (C.by.get(k) || 0) + 1); }
        return f.apply(this, a);
      };
    }
  }
  for (const k of ['width', 'height']) {
    const d = Object.getOwnPropertyDescriptor(HTMLCanvasElement.prototype, k);
    Object.defineProperty(HTMLCanvasElement.prototype, k, { ...d, set(v) { if (C.on) { const key = `${label(this)} set ${k}`; C.by.set(key, (C.by.get(key) || 0) + 1); } d.set.call(this, v); } });
  }
  addEventListener('DOMContentLoaded', () => new MutationObserver(list => {
    if (!C.on) return;
    for (const m of list) {
      const t = m.target.nodeType === 1 ? m.target : m.target.parentElement;
      const k = `mut ${m.type} ${t?.tagName?.toLowerCase()}${t?.id ? '#' + t.id : ''}${t?.classList?.length ? '.' + [...t.classList].slice(0, 2).join('.') : ''}${m.attributeName ? ' @' + m.attributeName : ''}`;
      C.by.set(k, (C.by.get(k) || 0) + 1);
    }
  }).observe(document, { subtree: true, childList: true, attributes: true, characterData: true }));
  for (const name of ['toDataURL', 'toBlob']) {
    const f = HTMLCanvasElement.prototype[name];
    HTMLCanvasElement.prototype[name] = function (...a) { if (C.on) { const k = `${label(this)} ${name}`; C.by.set(k, (C.by.get(k) || 0) + 1); } return f.apply(this, a); };
  }
}

// A trace includes worker threads and sometimes other pages. Count only
// compilation on the main thread receiving this gesture. Include the first
// move and lift in the second window to catch work shifted off pointerdown.
function firstContactCompile(events) {
  const inputs = events.filter(e => e.ph === 'X' && e.name === 'EventDispatch');
  const down = inputs.find(e => e.args?.data?.type === 'pointerdown');
  if (!down) throw Error('Missing first press in the pen trace');
  const here = e => e.pid === down.pid && e.tid === down.tid && e.ts >= down.ts;
  const up = inputs.find(e => here(e) && e.args?.data?.type === 'pointerup');
  if (!up) throw Error('Missing first lift in the pen trace');
  const compiles = events.filter(e => e.ph === 'X' && e.name === 'wasm.CompileLazy' && here(e));
  function through(event) {
    const calls = compiles.filter(e => e.ts + e.dur <= event.ts + event.dur);
    return { functions: calls.length, compileMs: r2(calls.reduce((sum, e) => sum + e.dur, 0) / 1000) };
  }
  return { dispatchMs: r2(down.dur / 1000), press: through(down), stroke: through(up) };
}

// BENCH_TRACE=1: the repaint window is traced; the result lists the main-thread top-level tasks and the event names
// by total duration (renderer main thread only).
async function startTrace(cdp, compile = false) {
  const events = [];
  const onData = e => events.push(...e.value);
  cdp.on('Tracing.dataCollected', onData);
  const includedCategories = ['devtools.timeline', 'disabled-by-default-devtools.timeline', 'toplevel', 'blink',
    'v8', 'cc', 'gpu', 'blink.animations', 'disabled-by-default-devtools.timeline.frame'];
  if (compile) includedCategories.push('disabled-by-default-v8.wasm', 'v8.wasm');
  await cdp.send('Tracing.start', { transferMode: 'ReportEvents', traceConfig: { includedCategories, recordMode: 'recordAsMuchAsPossible' } });
  return async result => {
    const done = new Promise(res => cdp.once('Tracing.tracingComplete', res));
    await cdp.send('Tracing.end');
    await done;
    cdp.off('Tracing.dataCollected', onData);
    if (compile) result.firstCompile = firstContactCompile(events);
    if (process.env.BENCH_TRACE_DUMP) fs.writeFileSync(process.env.BENCH_TRACE_DUMP, JSON.stringify(events));
    const main = new Set(events.filter(e => e.ph === 'M' && e.name === 'thread_name' && e.args.name === 'CrRendererMain').map(e => `${e.pid}:${e.tid}`));
    const sum = new Map();
    for (const e of events) {
      if (e.ph !== 'X' || !main.has(`${e.pid}:${e.tid}`)) continue;
      const fn = e.args?.data?.functionName || e.args?.data?.url?.split('/').pop()?.split('?')[0] || '';
      const k = `${e.name}${fn ? ' ' + fn : ''}`;
      const v = sum.get(k) || [0, 0]; v[0]++; v[1] += e.dur / 1000; sum.set(k, v);
    }
    return [...sum].sort((a, b) => b[1][1] - a[1][1]).slice(0, 25).map(([k, [n, ms]]) => `${k} ×${n} ${ms.toFixed(1)}ms`);
  };
}

export async function bench({ app = 'v5', root, overlay = null, throttle = 1, runs = 3, only = null, log = () => {} } = {}) {
  root = root || (app === 'v5' ? ensureV5Ref() : REPO);
  if (app === 'v6' && overlay === null && fs.existsSync(path.join(root, 'build', 'index.html'))) overlay = path.join(root, 'build');
  const server = await startServer({ root, overlay });
  const browser = await chromium.launch({ executablePath: chromiumExecutable() });
  const want = name => !only || only.includes(name);
  const out = { app, throttle };

  async function session({ scene, touch = false, library = false } = {}) {
    const density = scene === 'dense-page' ? Number(process.env.BENCH_PEN_DPR || 1) : 1;
    const context = await browser.newContext({ viewport: { width: 1200, height: 900 }, deviceScaleFactor: density, serviceWorkers: 'block', hasTouch: touch, acceptDownloads: true });
    const mock = createMock({ drive: { now: () => Date.now() } });
    addAccounts(mock);
    if (library) fixtures.library(mock);
    const permissions = process.env.BENCH_SHARED_PEN && scene === 'dense-page'
      ? [{ type: 'user', role: 'writer', emailAddress: BEN }] : [];
    const file = scene ? addScene(mock, scene, { title: `${scene}.pdf`, permissions }) : null;
    await mock.install(context);
    await context.addInitScript(entries => { if (!localStorage.getItem('ihn-test-seeded')) { localStorage.setItem('ihn-test-seeded', '1'); for (const [k, v] of Object.entries(entries)) localStorage.setItem(k, v); } }, mock.session(ANA));
    if (!process.env.NO_INSTR) await context.addInitScript(instrument);
    if (process.env.BENCH_CALLS) await context.addInitScript(countCanvasCalls);
    if (process.env.BENCH_JOURNAL) await context.addInitScript(timeJournal);
    if (process.env.BENCH_PEN_GAP_MS) await context.addInitScript(timePenGaps, {
      trackHistory: !!process.env.BENCH_HISTORY_WORK,
      trackPreviews: !!process.env.BENCH_PREVIEW_WORK, trackChunks: !!process.env.BENCH_CHECKPOINT_WORK
    });
    if (process.env.BENCH_STALLS) await context.addInitScript(traceStalls);
    if (process.env.BENCH_PEN_DETAIL) await context.addInitScript(detailPresses);
    if (process.env.BENCH_PDF_PLAN) await context.addInitScript(tracePdfPlans);
    if (process.env.BENCH_INK_MESSAGES) await context.addInitScript(trackInkBroadcasts);
    const page = await context.newPage();
    const errors = []; page.on('pageerror', error => errors.push(error.message));
    // CDP attaches only after the boot or open being timed: with a CDP session attached from the start, 5.18.0's
    // Home stays on its skeleton for ~30 s.
    const s = { context, mock, file, page, errors, cdp: null };
    s.attach = async () => {
      if (s.cdp) return;
      s.cdp = await context.newCDPSession(page);
      await s.cdp.send('Performance.enable');
      if (throttle > 1) await s.cdp.send('Emulation.setCPUThrottlingRate', { rate: throttle });
    };
    s.metrics = async () => { await s.attach(); return Object.fromEntries((await s.cdp.send('Performance.getMetrics')).metrics.map(m => [m.name, m.value])); };
    return s;
  }
  async function openEditor(s, { edit = true } = {}) {
    const t0 = Date.now();
    await s.page.goto(`${server.url}/?drive=${s.file.id}${process.env.BENCH_PRODUCTION ? '' : '&e2e=1'}`);
    const first = await poll(s.page, () => { const c = document.querySelector('canvas.page-canvas'); return c && c.offsetParent && c.width > 0 ? performance.now() : 0; }, 120_000);
    const wall = Date.now() - t0;
    if (edit) {
      await s.page.locator('#mode-toggle-btn').first().click();
      await s.page.waitForFunction(() => { const pen = document.querySelector('[data-tool="pen"]'); return pen && !pen.disabled; }, null, { timeout: 30_000 });
    }
    return { first: Math.round(first), wall };
  }
  const settle = async s => { for (let i = 0; i < 40; i++) { const a = await s.metrics(); await sleep(500); const b = await s.metrics(); if (b.TaskDuration - a.TaskDuration < 0.02) return; } };
  async function canvasRect(s, n = 0) {
    return s.page.evaluate(n => { const c = document.querySelector(`canvas.page-canvas[data-page="${n}"]`); c.scrollIntoView({ block: 'center' }); const r = c.getBoundingClientRect(); return { x: r.left, y: r.top, w: r.width, h: r.height }; }, n);
  }
  // Observe the reader separately. This times message arrival to the
  // first remote canvas paint call. Network and presentation are excluded.
  async function liveReader(s) {
    // Separate top-level windows so the reader has its own frame clock.
    const { targetInfo } = await s.cdp.send('Target.getTargetInfo');
    const control = await browser.newBrowserCDPSession();
    const [page] = await Promise.all([
      s.context.waitForEvent('page'),
      control.send('Target.createTarget', { url: 'about:blank', newWindow: true, browserContextId: targetInfo.browserContextId })
    ]);
    await control.detach();
    page.on('pageerror', e => s.errors.push(e.message));
    await page.addInitScript(() => {
      const starts = window.inkStarts = [];
      const Native = window.BroadcastChannel;
      window.BroadcastChannel = class extends Native {
        constructor(name) {
          super(name);
          if (!name.startsWith('ihn6:')) return;
          this.addEventListener('message', ({ data }) => {
            if (!(data instanceof ArrayBuffer)) return;
            const kind = new Uint8Array(data)[0];
            if (kind === 0x10) starts.push({ at: performance.now() });
            if (kind === 0x11 && starts.length) {
              const row = starts.at(-1);
              if (row.first == null) {
                row.first = performance.now();
                requestAnimationFrame(() => { row.frame = performance.now(); });
              }
            }
            if (kind === 0x12 && starts.length) starts.at(-1).ended = performance.now();
          });
        }
      };
    });
    await openEditor({ page, file: s.file }, { edit: false });
    const overlay = page.locator('canvas.remote-live-overlay[data-page="0"]');
    await page.waitForSelector('canvas.page-canvas[data-page="0"][data-has-page-draw="1"]');
    await overlay.evaluate(el => {
      // Count committed page work separately from the ephemeral live overlay.
      const page = document.querySelector('canvas.page-canvas[data-page="0"]').getContext('2d');
      const work = window.pageWork = { copies: 0, clears: 0, strokes: 0, fills: 0 };
      for (const [op, key] of Object.entries({ drawImage: 'copies', clearRect: 'clears', stroke: 'strokes', fill: 'fills' })) {
        const original = page[op];
        page[op] = function (...args) {
          work[key]++;
          return original.apply(this, args);
        };
      }
      // Consecutive strokes can share a visible overlay. Observe ink,
      // not a visibility change, and avoid expensive bitmap readbacks.
      const ctx = el.getContext('2d');
      for (const op of ['fill', 'stroke']) {
        const original = ctx[op];
        ctx[op] = function (...args) {
          const result = original.apply(this, args);
          const current = window.inkStarts.at(-1);
          if (current?.first != null && !current.ended) current.drawn ??= performance.now() - current.at;
          return result;
        };
      }
    });
    await s.page.bringToFront();
    return async count => {
      const { rows, work } = await page.evaluate(() => ({ rows: window.inkStarts, work: window.pageWork }));
      if (rows.length !== count || rows.some(row => !row.ended || row.first == null)) throw Error('A reader missed a live stroke boundary');
      const delays = rows.flatMap(row => row.drawn == null ? [] : [row.drawn]);
      await page.close();
      return { work, starts: rows.length, frameBeforeEnd: rows.filter(r => r.frame < r.ended).length,
        drawnBeforeEnd: delays.length, overlayP95: delays.length ? r2(pct(delays, 0.95)) : null };
    };
  }
  // Runs `drive` and reports listener time per event of `type`, CPU per step, rAF work and frame intervals.
  async function phase(s, type, steps, drive) {
    await s.page.evaluate(() => __bench.reset());
    const m0 = await s.metrics();
    const t0 = Date.now();
    await drive();
    await sleep(600);
    const m1 = await s.metrics();
    const data = await s.page.evaluate(type => ({ ev: __bench.events.filter(e => e.type === type).map(e => e.ms), all: __bench.events.reduce((n, e) => n + e.ms, 0), frames: [...__bench.frames.values()], intervals: __bench.intervals.slice(1) }), type);
    return { [`${type}Ms`]: r2(data.ev.reduce((a, b) => a + b, 0) / Math.max(1, data.ev.length)), [`${type}P95`]: r2(pct(data.ev, 0.95)), n: data.ev.length, listenersMs: Math.round(data.all),
      cpuPerStep: r2((m1.TaskDuration - m0.TaskDuration) * 1000 / steps), scriptPerStep: r2((m1.ScriptDuration - m0.ScriptDuration) * 1000 / steps),
      rafP95: r2(pct(data.frames, 0.95)), rafMax: r2(Math.max(0, ...data.frames)), frameP95: r2(pct(data.intervals, 0.95)), frameMax: r2(Math.max(0, ...data.intervals)), janky: data.intervals.filter(x => x > 34).length, secs: (Date.now() - t0) / 1000 };
  }
  const mouse = async (s, type, x, y, buttons) => (await s.attach(), s.cdp).send('Input.dispatchMouseEvent', { type, x, y, button: 'left', buttons, clickCount: 1, pointerType: 'pen',
    ...(process.env.BENCH_PRESSURE ? { force: buttons ? 0.5 + 0.3 * Math.sin(x / 8) : 0 } : {}) });
  // Driven by a clock outside the renderer. Awaiting each CDP response would
  // slow the simulated pen exactly when the renderer is falling behind.
  // Measure dispatch and rAF separately. Neither proves display latency.
  async function timedPen(s, r, count, pause, hz, pressTimes) {
    if (!Number.isFinite(hz) || hz < 1 || hz > 500) throw new Error('Invalid pen frequency');
    await s.page.evaluate(() => {
      const rows = window.penContacts = [];
      let current;
      window.addEventListener('pointerdown', e => {
        if (e.pointerType !== 'pen') return;
        const row = current = { dispatch: performance.now() - e.timeStamp };
        if (window.__pressWork) Object.assign(row, { at: e.timeStamp, work: window.__pressWork.get(e) });
        rows.push(row);
        requestAnimationFrame(() => { row.frame = performance.now() - e.timeStamp; });
      }, true);
      for (const kind of ['pointerup', 'pointercancel']) window.addEventListener(kind, e => {
        if (!current || e.pointerType !== 'pen') return;
        current.complete = kind === 'pointerup';
        current.beforeLift = current.frame != null;
        current = null;
      }, true);
    });
    if (process.env.BENCH_SAVE_PAINT) await s.page.evaluate(() => {
      const dot = document.querySelector('#save-indicator');
      const counts = window.savePaint = { writes: 0, started: 0, cancelled: 0 };
      const observer = new MutationObserver(rs => counts.writes += rs.length);
      observer.observe(dot.closest('.mode-toggle-status'), { attributes: true, childList: true, subtree: true });
      for (const [type, key] of [['transitionstart', 'started'], ['transitioncancel', 'cancelled']]) {
        dot.addEventListener(type, e => {
          if (e.pseudoElement === '::after' && e.propertyName === 'background-color') counts[key]++;
        });
      }
    });
    const steps = 15, ms = 1000 / hz;
    const times = [];
    const pen = await phase(s, 'pointermove', count * steps, drive);
    const { rows, down, up, pressCalls, liftCalls } = await s.page.evaluate(() => {
      const times = type => __bench.events.filter(e => e.type === type).map(e => e.ms);
      const calls = type => __bench.events.filter(e => e.type === type).reduce((n, e) => n + e.calls, 0);
      return { rows: window.penContacts, down: times('pointerdown'), up: times('pointerup'), pressCalls: calls('pointerdown'), liftCalls: calls('pointerup') };
    });
    const stats = ns => ({ p50: r2(pct(ns, 0.5)), p95: r2(pct(ns, 0.95)), max: r2(Math.max(...ns)) });
    if (rows.length !== count || rows.some(row => !row.complete || row.frame == null)) {
      throw Error('A timed pen contact was lost, cancelled or never reached an animation frame');
    }
    pen.cadence = { hz, contacts: rows.length, withoutFrameBeforeLift: rows.filter(row => !row.beforeLift).length,
      pressListeners: stats(down), liftListeners: stats(up), pressCalls, liftCalls,
      driverLateness: stats(times), dispatchDelay: stats(rows.map(row => row.dispatch)), firstFrame: stats(rows.map(row => row.frame)) };
    if (process.env.BENCH_PEN_DETAIL) pen.presses = rows.map((row, i) => ({
      at: r2(row.at), dispatch: r2(row.dispatch), frame: r2(row.frame), down: r2(down[i]), up: r2(up[i]),
      ...row.work, rect: r2(row.work.rect), canvas: r2(row.work.canvas), driver: r2(times[i * (steps + 2)])
    }));
    if (process.env.BENCH_SAVE_PAINT) pen.savePaint = await s.page.evaluate(() => window.savePaint);
    return pen;

    async function drive() {
      const tasks = [];
      const start = performance.now();
      for (let n = 0; n < count; n++) {
        const x = r.x + r.w * (0.1 + (n % 6) * 0.13);
        const y = r.y + r.h * (0.15 + (Math.floor(n / 6) % 8) * 0.09);
        for (let k = 0; k <= steps + 1; k++) {
          const due = start + n * ((steps + 1) * ms + pause) + k * ms;
          const delay = due - performance.now();
          if (delay > 0) await sleep(delay);
          times.push(performance.now() - due);
          const type = k === 0 ? 'mousePressed' : k > steps ? 'mouseReleased' : 'mouseMoved';
          const sent = performance.now();
          const response = mouse(s, type, x + k * 3, y + Math.sin(k / 2.5) * 10, k > steps ? 0 : 1);
          tasks.push(k === 0 && pressTimes ? response.then(() => { pressTimes[n] = r2(performance.now() - sent); }) : response);
        }
      }
      await Promise.all(tasks);
      await sleep(pause);
    }
  }

  async function strokes(s, r, count, points, { dx = 2.2, dy = 12, pause = 60, pressTimes } = {}) {
    for (let n = 0; n < count; n++) {
      const sx = r.x + r.w * (0.1 + (n % 6) * 0.13), sy = r.y + r.h * (0.15 + (Math.floor(n / 6) % 8) * 0.09);
      const start = pressTimes && performance.now();
      await mouse(s, 'mousePressed', sx, sy, 1);
      if (pressTimes) pressTimes.push(r2(performance.now() - start));
      for (let k = 1; k <= points; k++) await mouse(s, 'mouseMoved', sx + k * dx, sy + Math.sin(k / 3) * dy, 1);
      await mouse(s, 'mouseReleased', sx + points * dx, sy, 0);
      await sleep(pause);
    }
  }

  try {
    if (want('boot')) {
      const rows = [];
      for (let i = 0; i < runs; i++) {
        const s = await session({ library: true });
        await s.page.goto(`${server.url}/${process.env.BENCH_PRODUCTION ? '' : '?e2e=1'}`);
        const home = await poll(s.page, () => { const c = document.querySelector('#drive-recents .drive-card'); return c && c.offsetParent ? performance.now() : 0; }, 60_000);
        const marks = await s.page.evaluate(() => Object.fromEntries(performance.getEntriesByType('mark').map(m => [m.name, m.startTime])));
        const res = await s.page.evaluate(() => { const e = performance.getEntriesByType('resource'); return { requests: e.length, kb: Math.round(e.reduce((n, r) => n + (r.encodedBodySize || r.transferSize || 0), 0) / 1024) }; });
        let instantiate = null;
        if (app === 'v6') instantiate = await s.page.evaluate(async () => {
          const bytes = await (await fetch('/wasm/ihn.wasm')).arrayBuffer();
          const t0 = performance.now(); const module = await WebAssembly.compile(bytes); const t1 = performance.now();
          const env = {}; for (const i of WebAssembly.Module.imports(module)) env[i.name] = () => 0;
          await WebAssembly.instantiate(module, { env }); const t2 = performance.now();
          return { compile: t1 - t0, instantiate: t2 - t1 };
        });
        rows.push({ home, marks, res, instantiate });
        await s.context.close();
      }
      out.boot = { homeMs: Math.round(median(rows.map(r => r.home))), homeMinMs: Math.round(Math.min(...rows.map(r => r.home))), stalled: rows.filter(r => r.home > 10_000).length, requests: rows[0].res.requests, kb: rows[0].res.kb,
        wasmReadyMs: app === 'v6' ? r2(median(rows.map(r => r.marks['ihn-wasm-ready'] - r.marks['ihn-boot-start']))) : null,
        compileMs: app === 'v6' ? r2(median(rows.map(r => r.instantiate.compile))) : null, instantiateMs: app === 'v6' ? r2(median(rows.map(r => r.instantiate.instantiate))) : null };
      log(`boot ${JSON.stringify(out.boot)}`);
    }
    if (want('open') || want('export')) {
      const rows = [];
      for (let i = 0; i < (want('open') ? runs : 1); i++) {
        const s = await session({ scene: 'dense-20' });
        const opened = await openEditor(s, { edit: false });
        const pages = await poll(s.page, () => document.querySelectorAll('.page-wrapper').length >= 20 ? performance.now() : 0);
        await settle(s);
        await s.attach();
        await s.cdp.send('HeapProfiler.collectGarbage');
        const m = await s.metrics();
        const wasm = await s.page.evaluate(() => self.__IHN_TEST_API__?.wasmMemoryBytes?.() || 0);
        const row = { first: opened.first, pages: Math.round(pages), heapMB: r2(m.JSHeapUsedSize / 1048576), wasmMB: r2(wasm / 1048576), nodes: m.Nodes };
        if (want('export') && i === 0) {
          await s.page.locator('#mode-toggle-btn').first().click().catch(() => {});
          await sleep(500);
          // The button sits in the pages panel (closed): both apps take the dispatched click, as in parity.
          await s.page.locator('#btn-export-pdf').dispatchEvent('click');
          await s.page.locator('#modal-export-confirm').waitFor({ state: 'visible', timeout: 10_000 });
          const t0 = Date.now();
          const download = s.page.waitForEvent('download', { timeout: 120_000 });
          await s.page.locator('#modal-export-confirm').click();
          const d = await download.catch(error => { row.exportError = error.message.split('\n')[0]; return null; });
          row.exportMs = Date.now() - t0;
          if (d) row.exportKB = Math.round(fs.statSync(await d.path()).size / 1024);
          await s.cdp.send('HeapProfiler.collectGarbage');
          const m2 = await s.metrics();
          row.heapAfterExportMB = r2(m2.JSHeapUsedSize / 1048576);
          row.wasmAfterExportMB = r2((await s.page.evaluate(() => self.__IHN_TEST_API__?.wasmMemoryBytes?.() || 0)) / 1048576);
        }
        row.errors = s.errors.length;
        rows.push(row);
        await s.context.close();
      }
      out.open = { firstCanvasMs: median(rows.map(r => r.first)), allPagesMs: median(rows.map(r => r.pages)), heapMB: median(rows.map(r => r.heapMB)), wasmMB: median(rows.map(r => r.wasmMB)), nodes: rows[0].nodes, errors: rows[0].errors };
      if (rows[0].exportMs != null) out.export = { ms: rows[0].exportMs, kb: rows[0].exportKB, error: rows[0].exportError, heapAfterMB: rows[0].heapAfterExportMB, wasmAfterMB: rows[0].wasmAfterExportMB };
      log(`open ${JSON.stringify(out.open)} export ${JSON.stringify(out.export)}`);
    }
    if (only?.includes('longpen')) {
      const s = await session({ scene: 'dense-page' });
      await openEditor(s);
      await settle(s);
      await canvasRect(s, 0);
      await s.page.locator('[data-tool="pen"]').first().click();
      const canvas = s.page.locator('canvas.page-canvas[data-page="0"]');
      await canvas.waitFor({ state: 'visible' });
      out.longpen = await phase(s, 'pointerrawupdate', 128, async () => {
        await canvas.evaluate(holdLongPen);
        if (!await s.page.locator('canvas.pen-tile').first().isVisible()) throw new Error('missing live ink surface');
        await canvas.evaluate(liftLongPen);
      });
      if (s.errors.length) throw new Error(s.errors[0]);
      log(`longpen ${JSON.stringify(out.longpen)}`);
      await s.context.close();
    }
    if (['pen', 'erase', 'lasso', 'scroll', 'zoom'].some(want)) {
      const s = await session({ scene: process.env.BENCH_JOURNAL ? 'versions-30' : 'dense-page' });
      await openEditor(s);
      await settle(s);
      const r = await canvasRect(s, 0);
      const mDense = await s.metrics();
      const t0Dense = Date.now(), mark = name => { if (process.env.BENCH_CALLS) (out.phases ||= []).push(`${name} @${Date.now() - t0Dense}`); };
      out.phases = [];
      if (want('pen')) {
        mark('pen');
        const reader = process.env.BENCH_LIVE_READER ? await liveReader(s) : null;
        await s.page.locator('[data-tool="pen"]').first().click();
        await sleep(300);
        if (process.env.BENCH_PEN_OFFLINE) {
          await s.context.setOffline(true);
          await sleep(500);
        }
        if (process.env.BENCH_JOURNAL) await s.page.evaluate(() => { self.__journalTimes.length = 0; });
        if (process.env.BENCH_CALLS) await s.page.evaluate(() => { __cc.by.clear(); __cc.on = true; });
        const compile = !!process.env.BENCH_TRACE_COMPILE;
        const trace = process.env.BENCH_TRACE || compile ? await startTrace(s.cdp, compile) : null;
        if (process.env.BENCH_STALLS) await s.page.evaluate(() => { if (self.__stalls) self.__stalls.length = 0; });
        if (process.env.BENCH_PDF_PLAN) await s.page.evaluate(() => { self.__plans.length = 0; });
        const pause = Number(process.env.BENCH_PEN_GAP_MS || 60);
        // BENCH_PEN_COUNT=5 BENCH_PEN_GAP_MS=2600 exercises a new contact just as autosave starts.
        // CDP round trip includes browser scheduling and IPC. It does not measure screen latency.
        const count = Number(process.env.BENCH_PEN_COUNT || 12);
        const pressTimes = process.env.BENCH_PEN_GAP_MS ? [] : null;
        const burstStart = Date.now();
        out.pen = process.env.BENCH_PEN_HZ
          ? await timedPen(s, r, count, pause, Number(process.env.BENCH_PEN_HZ), pressTimes)
          : await phase(s, 'pointermove', count * 30, () => strokes(s, r, count, 30, { pause, pressTimes }));
        if (reader) out.pen.reader = await reader(count);
        if (process.env.BENCH_SHARED_PEN) {
          out.pen.sealRequestsMs = s.mock.calls.filter(c => c.at >= burstStart && c.method === 'PATCH'
            && c.path.endsWith('/files/' + s.file.id) && new URL(c.url).searchParams.get('fields') === 'id,version,properties')
            .map(c => c.at - burstStart);
        }
        if (trace) out.pen.trace = await trace(out.pen);
        if (process.env.BENCH_PEN_DPR) out.pen.surface = await s.page.evaluate(() => {
          const tip = document.querySelector('canvas.pen-tile');
          const page = document.querySelector('canvas.page-canvas[data-page="0"]');
          return { dpr: devicePixelRatio, page: [page.width, page.height], tip: tip && [tip.width, tip.height] };
        });
        if (process.env.BENCH_JOURNAL) out.pen.journal = (await s.page.evaluate(() => self.__journalTimes)).map(r2);
        if (process.env.BENCH_INK_MESSAGES) {
          out.pen.inkBroadcasts = await s.page.evaluate(() => window.inkFrames.length);
          out.pen.syncBroadcasts = await s.page.evaluate(() => window.inkSync);
        }
        if (process.env.BENCH_PRESSURE) {
          const times = await s.page.evaluate(() => __bench.contactIntervals);
          out.pen.contact = { frames: times.length, p95: r2(pct(times, 0.95)), max: r2(Math.max(...times)),
            over25: times.filter(t => t > 25).length };
        }
        if (process.env.BENCH_PEN_GAP_MS) {
          await sleep(Math.max(0, 1100 - pause - 600));
          out.pen.timersDuringContact = await s.page.evaluate(() => __contactTimers);
          const timers = await s.page.evaluate(() => __gapTimers);
          const max = rows => r2(Math.max(0, ...rows.map(t => t.ms)));
          if (process.env.BENCH_HISTORY_WORK) out.pen.history = await s.page.evaluate(() => self.__history);
          if (process.env.BENCH_CHECKPOINT_WORK) {
            // Include earlier slices even if a new contact interrupts the job.
            // This window may also include unrelated callbacks. A transaction
            // counts the start of a write, not its IndexedDB acknowledgement.
            out.pen.checkpoints = Array.from({ length: count }, (_, i) => {
              const rows = timers.filter(t => t.index === i + 1 && t.at >= 1100 && t.at < 1450);
              const writes = rows.filter(t => t.checkpoints);
              return { callbacks: rows.length, peak: max(rows), total: r2(rows.reduce((n, t) => n + t.ms, 0)),
                writes: writes.length, writeAt: writes.length ? r2(writes[0].at) : null, writePeak: max(writes) };
            });
          }
          if (process.env.BENCH_PREVIEW_WORK) {
            const work = timers.filter(t => t.draws > 0 || t.encodes > 0);
            out.pen.previewTimers = timers.filter(t => t.encodes > 0 || t.ms > 15);
            out.pen.previewWork = { callbacks: work.length, peak: max(work),
              between: work.filter(t => t.index < count).length,
              after: work.filter(t => t.index === count).length,
              draws: work.reduce((n, t) => n + t.draws, 0), total: r2(work.reduce((n, t) => n + t.ms, 0)) };
          }
          out.pen.gaps = { pause, pressTimes, between: max(timers.filter(t => t.index < count)),
            after: max(timers.filter(t => t.index === count && t.at <= 1100)) };
        }
        if (process.env.BENCH_PDF_PLAN) out.pen.plans = await s.page.evaluate(() => self.__plans);
        if (process.env.BENCH_STALLS) out.pen.stalls = await s.page.evaluate(() =>
          self.__stalls?.sort((a, b) => b.duration - a.duration).slice(0, 5) ?? null);
        if (process.env.BENCH_CALLS) out.pen.calls = await s.page.evaluate(() => {
          __cc.on = false;
          return [...__cc.by].filter(([key]) => / (fill|stroke|clearRect)$/.test(key));
        });
        log(`pen ${JSON.stringify(out.pen)}`);
        await settle(s);
      }
      if (want('erase')) {
        mark('erase');
        await s.page.locator('[data-tool="eraser"]').first().click();
        await sleep(300);
        out.erase = await phase(s, 'pointermove', 6 * 30, () => strokes(s, r, 6, 30, { dx: 6, dy: 30 }));
        log(`erase ${JSON.stringify(out.erase)}`);
        await settle(s);
      }
      if (want('lasso')) {
        mark('lasso');
        await s.page.locator('[data-tool="lasso"]').first().click();
        await sleep(300);
        const cx = r.x + r.w * 0.5, cy = r.y + r.h * 0.4, R = Math.min(r.w, r.h) * 0.25;
        out.lasso = await phase(s, 'pointermove', 48, async () => {
          await mouse(s, 'mousePressed', cx + R, cy, 1);
          for (let k = 1; k <= 48; k++) await mouse(s, 'mouseMoved', cx + R * Math.cos(k / 48 * 2 * Math.PI), cy + R * Math.sin(k / 48 * 2 * Math.PI), 1);
          const t = Date.now();
          await mouse(s, 'mouseReleased', cx + R, cy, 0);
          out.lassoReleaseMs = Date.now() - t;
        });
        await s.page.keyboard.press('Escape').catch(() => {});
        log(`lasso ${JSON.stringify(out.lasso)}`);
        await settle(s);
      }
      // BENCH_QUIET=ms: wait that long (and settle) before scroll and zoom, so that background saves and the Drive
      // export that follow the edits (5.18.0 and v6 schedule them differently) land outside the measured windows.
      const quiet = async () => { if (process.env.BENCH_QUIET) { await sleep(Number(process.env.BENCH_QUIET)); await settle(s); } };
      if (want('scroll')) {
        await quiet();
        mark('scroll');
        await s.page.mouse.move(r.x + r.w / 2, 450);
        out.scroll = await phase(s, 'wheel', 40, async () => { for (let i = 0; i < 40; i++) { await s.page.mouse.wheel(0, i < 20 ? 120 : -120); await sleep(16); } });
        log(`scroll ${JSON.stringify(out.scroll)}`);
        await settle(s);
      }
      if (want('zoom')) {
        await quiet();
        mark('zoom');
        await s.page.mouse.move(r.x + r.w / 2, 450);
        await s.page.keyboard.down('Control');
        out.zoom = await phase(s, 'wheel', 20, async () => { for (let i = 0; i < 20; i++) { await s.page.mouse.wheel(0, i < 10 ? -100 : 100); await sleep(32); } });
        await s.page.keyboard.up('Control');
        log(`zoom ${JSON.stringify(out.zoom)}`);
        await settle(s);
        // One zoom step and the full repaint of the dense page at the new scale, until the CPU is idle again.
        mark('repaint');
        const m0 = await s.metrics();
        const trace = process.env.BENCH_TRACE ? await startTrace(s.cdp) : null;
        if (process.env.BENCH_CALLS) await s.page.evaluate(() => { __cc.by.clear(); __cc.on = true; });
        await s.page.keyboard.down('Control'); await s.page.mouse.wheel(0, -100); await s.page.keyboard.up('Control');
        await settle(s);
        const m1 = await s.metrics();
        out.repaint = { cpuMs: Math.round((m1.TaskDuration - m0.TaskDuration) * 1000) };
        mark('end');
        if (trace) out.repaint.trace = await trace();
        if (process.env.BENCH_CALLS) out.repaint.calls = await s.page.evaluate(() => { __cc.on = false; return [...__cc.by].sort((a, b) => b[1] - a[1]).slice(0, 30).map(([k, n]) => `${k} ×${n}`); });
        log(`repaint ${JSON.stringify(out.repaint)}`);
      }
      // BENCH_TOTAL: CPU of the whole dense-page session (phases, background saves and exports) until it is idle.
      if (process.env.BENCH_TOTAL) {
        await sleep(15_000);
        await settle(s);
        const m = await s.metrics();
        out.total = { cpuMs: Math.round((m.TaskDuration - mDense.TaskDuration) * 1000), scriptMs: Math.round((m.ScriptDuration - mDense.ScriptDuration) * 1000), secs: (Date.now() - t0Dense) / 1000 };
        log(`total ${JSON.stringify(out.total)}`);
      }
      // BENCH_CALLS: the Drive writes of the session (an export landing in a measured window explains its CPU).
      if (process.env.BENCH_CALLS) out.writes = s.mock.calls.filter(c => c.method !== 'GET').map(c => `${c.method} ${c.path.slice(0, 50)} ${c.bytes ?? ''} @${c.at - t0Dense}`);
      out.denseErrors = s.errors.slice(0, 3);
      await s.context.close();
    }
    if (want('pinch')) {
      const s = await session({ scene: 'dense-page', touch: true });
      await openEditor(s);
      await settle(s);
      const r = await canvasRect(s, 0);
      const cx = r.x + r.w / 2, cy = 450;
      await s.attach();
      const touch = (type, points) => s.cdp.send('Input.dispatchTouchEvent', { type, touchPoints: points.map(([x, y], id) => ({ x, y, id })) });
      let sharp;
      const trace = process.env.BENCH_TRACE ? await startTrace(s.cdp) : null;
      out.pinch = await phase(s, 'pointermove', 60, async () => {
        for (let round = 0; round < 2; round++) {
          await touch('touchStart', [[cx - 60, cy], [cx + 60, cy]]);
          for (let k = 1; k <= 30; k++) { const d = 60 + (round ? 30 - k : k) * 4; await touch('touchMove', [[cx - d, cy], [cx + d, cy]]); await sleep(16); }
          await touch('touchEnd', []);
          if (round === 1 && app === 'v6' && process.env.BENCH_ZOOM_SETTLE) {
            // Include the final raster handoff in the same frame sample. This
            // gesture finishes at the 3x cap on a 1x display, on an A4 page.
            const released = Date.now();
            await s.page.waitForFunction(() => {
              const c = document.querySelector('canvas.page-canvas[data-page="0"]');
              return c?.width === 2382 && c.height === 3369 && c.dataset.hasPageDraw === '1' &&
                !window.__IHN_TEST_API__.cmd('editor.pages.state').staged;
            }, null, {timeout: 30000, polling: 50});
            await s.page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(() => resolve()))));
            sharp = Date.now() - released;
          } else await sleep(300);
        }
      });
      if (sharp !== undefined) out.pinch.releaseToSharpMs = sharp;
      if (trace) out.pinch.trace = await trace();
      log(`pinch ${JSON.stringify(out.pinch)}`);
      await s.context.close();
    }
    return out;
  } finally { await browser.close(); await server.close(); }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const args = process.argv.slice(2), opt = (name, fallback) => { const i = args.indexOf(`--${name}`); return i < 0 ? fallback : args[i + 1]; };
  bench({ app: opt('app', 'v5'), root: opt('root') && path.resolve(opt('root')), overlay: opt('overlay') ? path.resolve(opt('overlay')) : null,
    throttle: Number(opt('throttle', 1)), runs: Number(opt('runs', 3)), only: opt('only') ? opt('only').split(',') : null, log: line => console.error(line) }).then(report => {
    const text = JSON.stringify(report, null, 1);
    if (opt('out')) fs.writeFileSync(path.resolve(opt('out')), text + '\n'); else console.log(text);
  }, error => { console.error(error); process.exit(2); });
}
