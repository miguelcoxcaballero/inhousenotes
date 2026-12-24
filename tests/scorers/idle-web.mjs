// node tests/scorers/idle-web.mjs [--seconds 60] [--root .] [--out <file>]   (npm run build first)
// Callbacks of timers, frames and network answers while nobody touches the page: Home and an open, saved document.
import fs from 'node:fs';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { chromium } from 'playwright';
import { startServer } from '../v6/server.mjs';
import { createMock } from '../v6/mock/google.mjs';
import { addAccounts, addScene, fixtures, ANA } from '../v6/mock/fixtures.mjs';

const opt = (name, d) => { const i = process.argv.indexOf(`--${name}`); return i < 0 ? d : process.argv[i + 1]; };
const root = path.resolve(opt('root', '.')), seconds = Number(opt('seconds', 60)), sleep = ms => new Promise(r => setTimeout(r, ms));
const server = await startServer({ root, overlay: path.join(root, 'build') }), browser = await chromium.launch({ executablePath: process.env.IHN_CHROMIUM || undefined });
async function idle(url) {
  const mock = createMock({ drive: { now: () => Date.now() } }); addAccounts(mock); fixtures.library(mock); addScene(mock, 'dense-20');
  const context = await browser.newContext({ viewport: { width: 1280, height: 900 }, serviceWorkers: 'block' }); await mock.install(context);
  await context.addInitScript(e => {
    for (const [k, v] of Object.entries(e)) localStorage.setItem(k, v);
    const n = window.__idle = { timeout: 0, interval: 0, frame: 0, fetch: 0 };
    const wrap = (name, key) => { const old = window[name]; window[name] = (f, ...a) => old.call(window, (...x) => { n[key]++; return typeof f === 'function' ? f(...x) : undefined; }, ...a); };
    wrap('setTimeout', 'timeout'); wrap('setInterval', 'interval'); wrap('requestAnimationFrame', 'frame');
    const f = window.fetch; window.fetch = (...a) => { n.fetch++; return f.apply(window, a); };
  }, mock.session(ANA));
  const page = await context.newPage(); await page.goto(server.url + url); await sleep(15000);
  const read = () => page.evaluate(() => ({ ...window.__idle })), a = await read(); await sleep(seconds * 1000); const b = await read();
  await context.close(); return Object.fromEntries(Object.keys(a).map(k => [k, b[k] - a[k]]));
}
const [home, editor] = await Promise.all([idle('/'), idle('/?drive=scene-dense-20')]);
await browser.close(); await server.close();
const sum = o => (o.timeout + o.interval + o.frame + o.fetch) * 60 / seconds, value = Math.max(sum(home), sum(editor));
console.log(JSON.stringify({ value, home, editor }));
const commit = execFileSync('git', ['rev-parse', 'HEAD'], { cwd: root, encoding: 'utf8' }).trim();
if (opt('out')) fs.writeFileSync(opt('out'), JSON.stringify({ evidence: { 'web.idleWakeups': { value, command: `node tests/scorers/idle-web.mjs --seconds ${seconds}`, commit, date: new Date().toISOString().slice(0, 10), scope: `per minute, the worse of Home ${JSON.stringify(home)} and an open document ${JSON.stringify(editor)}, 15 s after loading, alone in the document` } } }, null, 1));
