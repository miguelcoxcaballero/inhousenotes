// Run with IHN_CHROMIUM=/path/to/chromium node tests/v6/perf/interrupt-pdf.mjs [overlay].
// Set BENCH_HISTORY_WORK=1 for automatic history instead of the PDF plan.
// Start a new stroke at the beginning of synchronous worker processing. The
// worker still runs the production wasm. The probe adds two message sends.
import { resolve } from 'node:path';
import { chromium } from '@playwright/test';
import { startServer } from '../server.mjs';
import { createMock } from '../mock/google.mjs';
import { addScene, addAccounts, ANA } from '../mock/fixtures.mjs';
import { chromiumExecutable } from '../parity/matrix.mjs';

const history = process.env.BENCH_HISTORY_WORK === '1';
const server = await startServer({ root: process.cwd(), overlay: resolve(process.argv[2] || 'build') });
const browser = await chromium.launch({ executablePath: chromiumExecutable() });
try {
  const context = await browser.newContext({ viewport: { width: 1100, height: 820 }, serviceWorkers: 'block' });
  const mock = createMock({ drive: { now: () => Date.now() } });
  addAccounts(mock);
  const file = addScene(mock, 'dense-page');
  await mock.install(context);
  await context.route('**/host/export-worker.js*', async route => {
    const response = await route.fetch();
    const code = await response.text();
    const target = 'call(ex.ihn_worker, bytes);';
    if (!code.includes(target)) throw Error('Cannot instrument the worker');
    const condition = history ? 'bytes[0] === 2' : 'bytes[0] === 1 && bytes[1] === 2';
    const report = label => `if (${condition}) postMessage({ probe: '${label}', at: performance.timeOrigin + performance.now() });`;
    await route.fulfill({ response, body: code.replaceAll(target, report('start') + target + report('end')) });
  });
  await context.addInitScript(entries => {
    for (const [k,v] of Object.entries(entries)) localStorage.setItem(k, v);
    const now = () => performance.timeOrigin + performance.now();
    const ink = (type, x, y) => {
      const node = document.querySelector('canvas.page-canvas[data-page="0"]');
      const rect = node.getBoundingClientRect();
      node.dispatchEvent(new PointerEvent(type, { pointerId: 7, pointerType: 'pen', isPrimary: true, bubbles: true,
        buttons: type === 'pointerup' ? 0 : 1, pressure: type === 'pointerup' ? 0 : 0.5,
        clientX: rect.x + x * rect.width / 794, clientY: rect.y + y * rect.height / 1123 }));
    };
    const times = window.probe = {};
    window.firstStroke = () => {
      ink('pointerdown', 130, 280);
      ink('pointermove', 220, 280);
      ink('pointerup', 220, 280);
    };
    let active;
    window.Worker = class extends Worker {
      constructor(...args) {
        super(...args);
        this.addEventListener('message', e => {
          if (!e.data?.probe) return;
          e.stopImmediatePropagation();
          if (e.data.probe === 'start' && !times.start) {
            active = this;
            times.start = e.data.at;
            times.down = now();
            ink('pointerdown', 130, 340);
            times.handled = now();
            let step = 0;
            let previous = times.down;
            times.peakGap = 0;
            const move = () => {
              const t = now();
              times.peakGap = Math.max(times.peakGap, t - previous);
              previous = t;
              ink('pointermove', 130 + ++step * 4, 340 + 4 * Math.sin(step));
              if (step < 30) return requestAnimationFrame(move);
              ink('pointerup', 250, 340);
              times.up = now();
            };
            requestAnimationFrame(move);
          } else if (active === this && e.data.probe === 'end') times.end ??= e.data.at;
        });
      }
      terminate() {
        if (active === this) times.stop ??= now();
        super.terminate();
      }
    };
  }, mock.session(ANA));
  const page = await context.newPage();
  await page.goto(server.url + '/?drive=' + file.id);
  await page.waitForSelector('canvas.page-canvas[data-page="0"][data-has-page-draw="1"]');
  await page.click('#mode-toggle-btn');
  await page.waitForSelector('#editor-view:not(.read-only)');
  await page.evaluate(() => window.firstStroke());
  await page.waitForFunction(() => window.probe.up && (window.probe.stop || window.probe.end), null, { timeout: 30000 });
  const { start, down, handled, stop, end, up, peakGap } = await page.evaluate(() => window.probe);
  console.log(JSON.stringify({ history, peakGap, stop: !!stop, planStartToPen: down - start, penHandler: handled - down,
    penToStopOrReturn: (stop ?? end) - down, contact: up - down }));
} finally {
  await browser.close();
  await server.close();
}
