// IHN_CHROMIUM=/usr/bin/chromium node tests/v6/perf/ink-frames.mjs [overlay] [cpu-slowdown]
// BENCH_INK_LATENCY=1 measures press and lift through Chromium's EventLatency
// without PNG recording. Run again without it to check the actual pixels.
// BENCH_REPLAY=1 checks the production tip bitmap for chords after repeated input.
// BENCH_REPLAY=repeat repeats a batch after a move already reached its tip.
// BENCH_REPLAY=split replays a single raw batch across two display moves.
// BENCH_JOURNAL=1 measures dispatch, journal requests and lift to IndexedDB completion.
// Add BENCH_DENSE=1 to write on a page with 2,400 existing strokes.
// BENCH_LONG_MOVE=1 counts page repaints after one movement too wide for the tip.
// BENCH_QUICK_LIFT=1 starts the next stroke immediately and checks for old pixels at the new location.
// BENCH_CANVAS_TRACE=1 counts canvas resources produced on the input thread.
// Compare timings separately without tracing, which adds renderer overhead.
// Sample displayed pixels from Chromium's compositor, including the handoff on lift.
// These are screencast frames, so the results include CDP overhead and can miss frames.
// This is a relative check on the shipping wasm, not a physical stylus latency measurement.
import { resolve } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { chromium } from '@playwright/test';
import { startServer } from '../server.mjs';
import { createMock } from '../mock/google.mjs';
import { addScene, addAccounts, ANA } from '../mock/fixtures.mjs';
import { replayModes, splitReplayModes, repeatReplayModes, replayPenArcs } from '../fixtures/pen.mjs';
import { chromiumExecutable } from '../parity/matrix.mjs';

const server = await startServer({ root: process.cwd(), overlay: resolve(process.argv[2] || 'build') });
const browser = await chromium.launch({ executablePath: chromiumExecutable() });
try {
  await run();
} finally {
  await browser.close();
  await server.close();
}

async function run() {
  const context = await browser.newContext({ viewport: { width: 1100, height: 820 }, serviceWorkers: 'block' });
  const mock = createMock({ drive: { now: () => Date.now() } });
  addAccounts(mock);
  const file = addScene(mock, process.env.BENCH_DENSE ? 'dense-page' : 'template');
  await mock.install(context);
  await context.addInitScript(entries => {
    for (const [k,v] of Object.entries(entries)) localStorage.setItem(k, v);
  }, mock.session(ANA));
  const page = await context.newPage();
  await page.goto(server.url + '/?drive=' + file.id);
  const canvas = page.locator('canvas.page-canvas[data-page="0"][data-has-page-draw="1"]');
  await canvas.waitFor();
  await page.click('#mode-toggle-btn');
  await page.waitForSelector('#editor-view:not(.read-only)');
  await sleep(900);
  const rect = await canvas.boundingBox();
  const cdp = await context.newCDPSession(page);
  await cdp.send('Emulation.setCPUThrottlingRate', { rate: Number(process.argv[3] || 4) });
  if (process.env.BENCH_JOURNAL) {
    // Exercise the real editor, with one short stroke per frame. Observe
    // only transactions that add a local batch, excluding metadata sync.
    await cdp.send('Performance.enable');
    const metrics = async () => Object.fromEntries((await cdp.send('Performance.getMetrics')).metrics.map(m => [m.name, m.value]));
    const start = await metrics();
    const result = await canvas.evaluate(async node => {
      const proto = IDBObjectStore.prototype;
      const methods = { add: proto.add, get: proto.get, put: proto.put };
      const rows = new Map(), commits = [];
      const count = 48;
      const rect = node.getBoundingClientRect();
      const starts = [], cost = [[], [], []];
      try {
        for (const [name, method] of Object.entries(methods)) {
          proto[name] = function (...args) {
            const tx = this.transaction;
            if (name === 'add' && this.name === 'ops') {
              const row = { start: starts[rows.size], get: 0, put: 0 };
              rows.set(tx, row);
              commits.push(new Promise((resolve, reject) => {
                tx.addEventListener('complete', () => { row.ms = performance.now() - row.start; resolve(); });
                tx.addEventListener('abort', () => reject(new Error('Journal transaction aborted')));
              }));
            }
            if (this.name === 'docs' && rows.has(tx)) rows.get(tx)[name]++;
            return method.apply(this, args);
          };
        }
        const intervals = [];
        let last = await new Promise(requestAnimationFrame);
        for (let i = 0; i < count; i++) {
          const x = 130 + (i % 8) * 55, y = 250 + Math.floor(i / 8) * 50;
          for (const [j, type] of ['pointerdown', 'pointermove', 'pointerup'].entries()) {
            const event = new PointerEvent(type, {
              pointerType: 'pen', pointerId: 7, isPrimary: true, bubbles: true,
              buttons: j === 2 ? 0 : 1, pressure: j === 2 ? 0 : 0.6,
              clientX: rect.x + (x + j * 14) * rect.width / 794, clientY: rect.y + y * rect.height / 1123
            });
            const at = performance.now();
            if (j === 2) starts.push(at);
            node.dispatchEvent(event);
            cost[j].push(performance.now() - at);
          }
          const now = await new Promise(requestAnimationFrame);
          intervals.push(now - last);
          last = now;
        }
        const queued = count - rows.size;
        const deadline = performance.now() + 10000;
        while (rows.size < count && performance.now() < deadline) await new Promise(requestAnimationFrame);
        await Promise.all(commits);
        if (rows.size !== count) throw Error('Expected ' + count + ' appends, got ' + rows.size);
        const times = Array.from(rows.values(), r => r.ms).sort((a,b) => a - b);
        const sum = name => Array.from(rows.values()).reduce((s,r) => s + r[name], 0);
        // Synchronous dispatch only, in down/move/up order. The first
        // contact can also incur lazy compilation or canvas allocation.
        const first = cost.map(samples => +samples[0].toFixed(2));
        const dispatch = cost.map(samples => +(samples.reduce((s, n) => s + n, 0) / count).toFixed(2));
        return { count, queued, first, dispatch, reads: sum('get'), writes: sum('put'), liftToCommitMedian: +times[23].toFixed(1),
          p95: +times[45].toFixed(1), framesOver25: intervals.filter(t => t > 25).length };
      } finally {
        Object.assign(proto, methods);
      }
    });
    const end = await metrics();
    const perStroke = key => +((end[key] - start[key]) * 1000 / result.count).toFixed(2);
    console.log(JSON.stringify({ ...result, taskMs: perStroke('TaskDuration'), scriptMs: perStroke('ScriptDuration') }));
    return;
  }
  if (process.env.BENCH_LONG_MOVE) {
    // A wide movement followed by ordinary handwriting, all in one contact.
    // Count submissions to each surface without reading pixels mid-frame.
    await cdp.send('Performance.enable');
    const taskMs = async () => (await cdp.send('Performance.getMetrics')).metrics.find(m => m.name === 'TaskDuration').value * 1000;
    const start = await taskMs();
    const result = await canvas.evaluate(async node => {
      const cls = ['page-canvas', 'cursor-overlay', 'pen-tile'];
      const calls = [0, 0, 0];
      const rect = node.getBoundingClientRect();
      const proto = CanvasRenderingContext2D.prototype;
      const originals = { stroke: proto.stroke, fill: proto.fill };
      const frame = () => new Promise(requestAnimationFrame);
      for (const [method, f] of Object.entries(originals)) {
        proto[method] = function (...args) {
          if (this.canvas.parentNode === node.parentNode) {
            const index = cls.findIndex(c => this.canvas.classList.contains(c));
            if (index >= 0) calls[index]++;
          }
          return f.apply(this, args);
        };
      }
      const send = (type, x, y, pressure) => node.dispatchEvent(new PointerEvent(type, {
        pointerId: 7, pointerType: 'pen', isPrimary: true, bubbles: true,
        buttons: type === 'pointerup' ? 0 : 1, pressure, clientX: rect.x + x * rect.width / 794,
        clientY: rect.y + y * rect.height / 1123
      }));
      try {
        send('pointerdown', 130, 340, 0.6);
        send('pointermove', 430, 340, 0.4);
        await frame();
        const cursor = node.parentElement.querySelector('.cursor-overlay');
        const visible = () => getComputedStyle(cursor).visibility === 'visible';
        const wide = visible();
        calls.fill(0);
        const intervals = [];
        let last = await frame();
        for (let i = 1; i <= 96; i++) {
          send('pointermove', 430 + i * 2, 340 + 12 * Math.sin(i / 6), 0.55 + 0.2 * Math.cos(i / 7));
          const now = await frame();
          intervals.push(+(now - last).toFixed(2));
          last = now;
        }
        const draws = Object.fromEntries(cls.map((c, i) => [c, calls[i]]));
        const fullCursor = visible();
        send('pointerup', 622, 340 + 12 * Math.sin(16), 0);
        intervals.sort((a, b) => a - b);
        return { wide, fullCursor, draws, p95: intervals[91], max: intervals.at(-1), over25: intervals.filter(t => t > 25).length };
      } finally {
        Object.assign(proto, originals);
      }
    });
    const taskPerMove = +((await taskMs() - start) / 96).toFixed(2);
    console.log(JSON.stringify({ ...result, taskPerMove }));
    return;
  }
  if (process.env.BENCH_REPLAY) {
    const modes = process.env.BENCH_REPLAY === 'repeat' ? repeatReplayModes
      : process.env.BENCH_REPLAY === 'split' ? splitReplayModes : replayModes;
    const rows = await canvas.evaluate(replayPenArcs, { modes, rows: 6, y: 245 });
    const arcs = rows.filter(r => r.arc).length, ghosts = rows.filter(r => r.chord).length;
    console.log(JSON.stringify({ samples: rows.length, arcs, ghosts }));
    if (arcs !== rows.length || ghosts) process.exitCode = 1;
    return;
  }
  // Optional synthetic dispatch probe. No OS, rendering or sampling time.
  // Run before installing any measurement listeners.
  const hover = process.env.BENCH_HOVER ? await canvas.evaluate(el => {
    const events = Array.from({ length: 1200 }, (_, i) => new PointerEvent('pointermove', {
      pointerType: 'pen', pointerId: 7, isPrimary: true, bubbles: true,
      buttons: 0, pressure: 0, clientX: 420 + i % 100, clientY: 210
    }));
    const dispatch = () => {
      const t = performance.now();
      for (const event of events) el.dispatchEvent(event);
      return performance.now() - t;
    };
    dispatch();
    return Array.from({ length: 5 }, dispatch);
  }) : undefined;
  // Measure from capture to the next animation frame. A raw update may
  // have reached the drawing tool before the corresponding pointermove.
  if (process.env.BENCH_INK_TIMING) await page.evaluate(() => {
    const now = () => performance.timeOrigin + performance.now();
    const events = self.penTiming = [];
    for (const type of ['pointerdown', 'pointermove']) {
      window.addEventListener(type, e => {
        if (e.pointerType !== 'pen') return;
        const row = { type, start: now() };
        events.push(row);
        requestAnimationFrame(() => { row.frame = now(); });
      }, true);
    }
  });
  const latency = !!process.env.BENCH_INK_LATENCY;
  if (latency && process.env.BENCH_CANVAS_TRACE) throw Error('Run the two traces separately');
  const trace = [];
  if (latency) {
    cdp.on('Tracing.dataCollected', e => {
      for (const event of e.value) if (event.name === 'EventLatency') trace.push(event);
    });
    await cdp.send('Tracing.start', { transferMode: 'ReportEvents', traceConfig: { includedCategories: ['input'] } });
  }
  if (process.env.BENCH_CANVAS_TRACE) {
    cdp.on('Tracing.dataCollected', e => {
      for (const event of e.value) {
        if (event.ph === 'X' && (event.name === 'Canvas2DResourceProvider::ProduceCanvasResource'
            || (event.name === 'EventDispatch' && event.args?.data?.type === 'pointerdown'))) trace.push(event);
      }
    });
    await cdp.send('Tracing.start', { transferMode: 'ReportEvents',
      traceConfig: { includedCategories: ['devtools.timeline', 'blink'], recordMode: 'recordAsMuchAsPossible' } });
  }
  const frames = [];
  cdp.on('Page.screencastFrame', e => {
    frames.push({ t: e.metadata.timestamp * 1000, data: e.data });
    void cdp.send('Page.screencastFrameAck', { sessionId: e.sessionId });
  });
  if (!latency) await cdp.send('Page.startScreencast', { format: 'png', everyNthFrame: 1 });
  await sleep(350);
  if (!latency && !frames.length) throw new Error('No reference frame before the first press');
  const strokes = [];
  for (let i = 0; i < 12; i++) {
    const x = Math.round(rect.x + rect.width * (0.21 + 0.19 * (i % 4)));
    const y = Math.round(Math.max(rect.y, 100) + 60 + Math.floor(i / 4) * 90);
    const send = (type, dx) => cdp.send('Input.dispatchMouseEvent', { type, x: x + dx, y, button: 'left',
      buttons: type === 'mouseReleased' ? 0 : 1, force: type === 'mouseReleased' ? 0 : 0.8, pointerType: 'pen' });
    const down = Date.now();
    await send('mousePressed', 0);
    await sleep(120);
    const move = Date.now();
    await send('mouseMoved', 18);
    await sleep(140);
    const up = Date.now();
    await send('mouseReleased', 18);
    if (!process.env.BENCH_QUICK_LIFT || i === 11) await sleep(130);
    strokes.push({ x, y, down, move, up, end: Date.now() });
  }
  if (!latency) await cdp.send('Page.stopScreencast');
  if (latency || process.env.BENCH_CANVAS_TRACE) {
    const complete = new Promise(resolve => cdp.once('Tracing.tracingComplete', resolve));
    await cdp.send('Tracing.end');
    await complete;
  }
  if (latency) {
    console.log(JSON.stringify({ presentationMs: presentationTimes(trace, strokes.length) }));
    return;
  }

  let canvasResources;
  if (process.env.BENCH_CANVAS_TRACE) {
    const presses = trace.filter(e => e.name === 'EventDispatch');
    if (presses.length !== strokes.length) throw Error('Incomplete pen trace');
    const produced = trace.filter(e => e.name !== 'EventDispatch' && e.pid === presses[0].pid && e.tid === presses[0].tid);
    if (!produced.length) throw Error('No canvas resource events in this Chromium trace');
    // Count requests in the first 80 ms after dispatch, before the move.
    canvasResources = { total: produced.length, afterPress: presses.map(e => {
      const start = e.ts + e.dur;
      return produced.filter(p => p.ts >= start && p.ts < start + 80_000).length;
    }) };
  }
  const samples = await page.evaluate(() => self.penTiming);
  // PNG frames can finish encoding out of order.
  frames.sort((a, b) => a.t - b.t);
  // Decode after the last contact, outside the measured page.
  const decoder = await browser.newPage();
  const results = await decoder.evaluate(async ({ strokes, frames }) => {
    const ctx = new OffscreenCanvas(7, 7).getContext('2d', { willReadFrequently: true });
    const results = [];
    const decode = async frame => createImageBitmap(await (await fetch('data:image/png;base64,' + frame.data)).blob());
    const reference = await decode(frames[0]);
    for (const { x, y, down, move, up, end } of strokes) {
      function sample(image, dx) {
        ctx.drawImage(image, x + dx - 3, y - 3, 7, 7, 0, 0, 7, 7);
        return ctx.getImageData(0, 0, 7, 7).data;
      }
      // Ignore existing handwriting and template dots in the sample window.
      const base = { 0: sample(reference, 0), 14: sample(reference, 14) };
      const row = { first: null, line: null, dropped: 0, ghosts: 0 };
      function missing(pixel, frame) {
        row.dropped++;
        (row.gaps ??= []).push({ pixel, fromLift: Math.round(frame.t - up), fromPress: Math.round(frame.t - down) });
      }
      for (const frame of frames.filter(f => f.t >= down && f.t < end)) {
        const image = await decode(frame);
        function ink(dx) {
          const pixels = sample(image, dx), before = base[dx];
          for (let j = 0; j < pixels.length; j += 4) {
            if (before[j] + before[j + 1] + before[j + 2] - pixels[j] - pixels[j + 1] - pixels[j + 2] > 315) return true;
          }
          return false;
        }
        if (ink(0)) row.first ??= Math.round(frame.t - down);
        else if (row.first !== null) missing('first', frame);
        // Before the first move only a dot is valid. In a rapid handoff
        // the previously presented 18px line must never follow the new tip.
        if (frame.t < move && ink(14)) row.ghosts++;
        if (frame.t >= move && ink(14)) row.line ??= Math.round(frame.t - move);
        else if (row.line !== null) missing('line', frame);
        image.close();
      }
      results.push(row);
    }
    reference.close();
    return results;
  }, { strokes, frames });
  for (const [i, row] of results.entries()) {
    const { down, move, up } = strokes[i];
    // A stroke visible only after lift is a failure even if its final pixels are correct.
    row.beforeLift = row.line !== null && move + row.line < up;
    if (!samples) continue;
    const intervals = (at, until, type) => {
      const t = samples.find(e => e.type === type && e.start >= at - 1 && e.start < until);
      if (!t?.frame) return null;
      const round = n => Math.round(n * 10) / 10;
      return { wait: round(t.start - at), raf: round(t.frame - t.start) };
    };
    row.down = intervals(down, move, 'pointerdown');
    row.move = intervals(move, up, 'pointermove');
  }
  console.log(JSON.stringify({ frames: frames.length, hover, canvasResources, results }));
  if (results.some(r => r.first === null || !r.beforeLift || r.dropped || r.ghosts)) process.exitCode = 1;
}

// CDP sends the stylus as mouse input with pointerType=pen. Drag events
// often end without a display frame (independent canvas). Counting those
// as presented underreports latency, so only pair displayed presses/lifts.
function presentationTimes(trace, count) {
  const starts = new Map(), times = { down: [], up: [] };
  for (const e of trace.sort((a, b) => a.ts - b.ts)) {
    const key = e.pid + '/' + e.id2?.local;
    if (e.ph === 'b') starts.set(key, e);
    if (e.ph !== 'e') continue;
    const start = starts.get(key);
    starts.delete(key);
    const info = start?.args?.event_latency;
    if (info?.display_trace_id == null) continue;
    const ms = (e.ts - start.ts) / 1000;
    if (info.event_type === 'MOUSE_PRESSED') times.down.push(ms);
    if (info.event_type === 'MOUSE_RELEASED') times.up.push(ms);
  }
  if (times.down.length !== count || times.up.length !== count) {
    throw Error('Missing display frame in Chromium input trace: ' + JSON.stringify(times));
  }
  return times;
}
