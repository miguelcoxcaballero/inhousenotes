// The save of a document over a PDF: time in the export worker (plan → PDF) and memory of the renderer process
// (resident set above what it had before the export, sampled every 20 ms from /proc).
//   node tests/v6/perf/export-source.mjs [--root <built checkout>] [--runs 3] FILE.pdf|5.x scene…
import fs from 'node:fs';
import path from 'node:path';
import { chromium } from '@playwright/test';
import { startServer } from '../server.mjs';
import { createMock } from '../mock/google.mjs';
import { addAccounts, v5Fixture, ANA } from '../mock/fixtures.mjs';
import { chromiumExecutable } from '../parity/matrix.mjs';
import { REPO } from '../parity/run.mjs';

const args = process.argv.slice(2), take = (name, or) => { const i = args.indexOf(name); return i < 0 ? or : args.splice(i, 2)[1]; };
const root = path.resolve(take('--root', REPO)), runs = Number(take('--runs', 3));
const median = list => list.slice().sort((a, b) => a - b)[Math.floor((list.length - 1) / 2)];
const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));
const server = await startServer({ root, overlay: path.join(root, 'build') });

async function run(data) {
  const browser = await chromium.launch({ executablePath: chromiumExecutable() });
  const context = await browser.newContext({ viewport: { width: 1200, height: 900 }, serviceWorkers: 'block' });
  const mock = createMock({ drive: { now: () => Date.now() } });
  addAccounts(mock);
  mock.drive.addFile({ id: 'file', name: 'P.pdf', owner: ANA, data, modifiedTime: '2026-10-29T09:00:00.000Z' });
  await mock.install(context);
  await context.addInitScript(session => {
    for (const [k, v] of Object.entries(session)) localStorage.setItem(k, v);
    window.exportsDone = [];
    window.Worker = class extends Worker {
      postMessage(m, ...rest) {
        if (m?.bytes?.[0] === 1 && m.bytes[1] === 2) { window.exportStarted = performance.now(); performance.mark('export'); }
        super.postMessage(m, ...rest);
      }
      set onmessage(handler) {
        super.onmessage = function(event) {
          const b = event.data?.bytes;
          if (b?.[0] === 1 && b[1] === 4) window.exportsDone.push([performance.now() - window.exportStarted, b[6], event.data.obj?.size]);
          return handler.call(this, event);
        };
      }
    };
  }, mock.session(ANA));
  const page = await context.newPage();
  const cmd = (name, a) => page.evaluate(([n, v]) => window.__IHN_TEST_API__.cmd(n, v), [name, a]);
  const until = async (what, test) => { const end = Date.now() + 120_000; while (!await test().catch(() => false)) { if (Date.now() > end) throw new Error(`timeout: ${what}`); await sleep(50); } };
  await page.goto(`${server.url}/?drive=file&e2e=1`);
  await until('open', async () => (await cmd('doc.open.state')).log.some(e => e[1]));
  await until('drawn', async () => (await cmd('editor.pages.state')).rows[0]?.drawn === true);
  await until('assets', async () => (await cmd('doc.session.state')).missing === 0);
  const cdp = await browser.newBrowserCDPSession();
  const pids = (await cdp.send('SystemInfo.getProcessInfo')).processInfo.filter(p => p.type === 'renderer').map(p => p.id);
  const rss = () => pids.reduce((sum, pid) => { try { return sum + Number(/VmRSS:\s+(\d+)/.exec(fs.readFileSync(`/proc/${pid}/status`, 'utf8'))[1]) / 1024; } catch { return sum; } }, 0);
  await page.click('#mode-toggle-btn');
  await sleep(3000);
  const before = rss();
  let peak = before;
  const sampler = setInterval(() => { peak = Math.max(peak, rss()); }, 20);
  await cmd('doc.session.stroke');
  await page.click('#btn-drive-home svg');
  await until('export', () => page.evaluate(() => window.exportsDone.length > 0));
  clearInterval(sampler);
  const [ms, ok, size] = (await page.evaluate(() => window.exportsDone))[0];
  await browser.close();
  if (!ok) throw new Error('the export failed');
  return { ms, size, before, extra: peak - before };
}

for (const what of args) {
  const data = what.endsWith('.pdf') ? fs.readFileSync(what) : v5Fixture(what).pdf, all = [];
  for (let i = 0; i < runs; i++) all.push(await run(data));
  const of = key => Math.round(median(all.map(r => r[key])));
  console.log(JSON.stringify({ source: path.basename(what), sourceMB: +(data.length / 1048576).toFixed(1), exportMs: of('ms'), exportBytes: of('size'), rssBeforeMB: of('before'), peakExtraMB: of('extra'), runs: all.map(r => [Math.round(r.ms), Math.round(r.extra)]) }));
}
await server.close();
process.exit(0);
