// IHN_CHROMIUM=/usr/bin/chromium node tests/v6/perf/ink-frames.mjs [overlay] [cpu-slowdown]
// Sample displayed pixels from Chromium's compositor, including the handoff on lift.
// These are screencast frames, so the results include CDP overhead and can miss frames.
// This is a relative check on the shipping wasm, not a physical stylus latency measurement.
import { resolve } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { chromium } from '@playwright/test';
import { startServer } from '../server.mjs';
import { createMock } from '../mock/google.mjs';
import { addScene, addAccounts, ANA } from '../mock/fixtures.mjs';
import { chromiumExecutable } from '../parity/matrix.mjs';

const server = await startServer({ root: process.cwd(), overlay: resolve(process.argv[2] || 'build') });
const browser = await chromium.launch({ executablePath: chromiumExecutable() });
try {
  const context = await browser.newContext({ viewport: { width: 1100, height: 820 }, serviceWorkers: 'block' });
  const mock = createMock({ drive: { now: () => Date.now() } });
  addAccounts(mock);
  const file = addScene(mock, 'template');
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
  const frames = [];
  cdp.on('Page.screencastFrame', e => {
    frames.push({ t: e.metadata.timestamp * 1000, data: e.data });
    void cdp.send('Page.screencastFrameAck', { sessionId: e.sessionId });
  });
  await cdp.send('Page.startScreencast', { format: 'png', everyNthFrame: 1 });
  await sleep(350);
  if (!frames.length) throw new Error('No reference frame before the first press');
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
    await sleep(130);
    strokes.push({ x, y, down, move, up, end: Date.now() });
  }
  await cdp.send('Page.stopScreencast');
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
      const row = { first: null, line: null, dropped: 0 };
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
        if (frame.t >= move && ink(14)) row.line ??= Math.round(frame.t - move);
        else if (row.line !== null) missing('line', frame);
        image.close();
      }
      results.push(row);
    }
    reference.close();
    return results;
  }, { strokes, frames });
  console.log(JSON.stringify({ frames: frames.length, results }));
  if (results.some(r => r.first === null || r.line === null || r.dropped)) process.exitCode = 1;
} finally {
  await browser.close();
  await server.close();
}
