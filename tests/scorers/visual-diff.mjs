// Pixel differences between two builds of the web app over its main screens: what does a release change on screen?
//   node tests/scorers/visual-diff.mjs --a <released tree> --b <new tree> --out <dir> [--width 360,820,1280]
// Each tree is served as committed. Writes <screen>-<width>-{a,b,diff}.png for every screen that differs.
import fs from 'node:fs';
import path from 'node:path';
import { chromium } from 'playwright';
import { startServer } from '../v6/server.mjs';
import { createMock } from '../v6/mock/google.mjs';
import { addAccounts, addScene, fixtures, ANA } from '../v6/mock/fixtures.mjs';

const args = process.argv.slice(2), opt = (name, d) => { const i = args.indexOf(`--${name}`); return i < 0 ? d : args[i + 1]; };
const out = path.resolve(opt('out', 'visual')), widths = opt('width', '360,820,1280').split(',').map(Number), NOW = Date.parse('2026-10-30T10:00:00Z');
fs.mkdirSync(out, { recursive: true });
const sleep = ms => new Promise(r => setTimeout(r, ms));
const click = selector => async page => { await page.locator(selector).first().click({ timeout: 4000 }); };
const SCREENS = [
  ['welcome', '/', null, false],
  ['home', '/'],
  ['home-dark', '/', null, true, 'dark'],
  ['home-files', '/', click('#home-nav [data-home-tab="files"]')],
  ['home-create', '/', click('#btn-drive-new')],
  ['home-profile', '/', click('#btn-drive-profile')],
  ['home-folder', '/', click('#drive-folders [data-drive-item-id="lib-folder-school"]')],
  ['home-bin', '/', click('#btn-drive-bin')],
  ['editor', '/?drive=scene-dense-20'],
  ['editor-dark', '/?drive=scene-dense-20', null, true, 'dark'],
  ['editor-pen', '/?drive=scene-dense-20', click('#mode-toggle-btn')],
  ['editor-pages', '/?drive=scene-dense-20', click('#btn-edit-pages')],
  ['editor-share', '/?drive=scene-dense-20', click('#btn-drive-share')],
  ['editor-lasso', '/?drive=scene-dense-20', async page => { await click('#mode-toggle-btn')(page); await click('#toolbar .tool-btn[data-tool="lasso"]')(page); }]
];
const only = opt('only'), browser = await chromium.launch({ executablePath: process.env.IHN_CHROMIUM || undefined });
async function shoot(root) {
  const server = await startServer({ root }), shots = new Map();
  for (const width of widths) for (const [name, url, act, signed = true, theme = 'light'] of SCREENS) {
    if (only && !name.startsWith(only)) continue;
    const context = await browser.newContext({ viewport: { width, height: width < 600 ? 800 : 900 }, hasTouch: width < 1000, isMobile: width < 1000, serviceWorkers: 'block', colorScheme: theme, reducedMotion: 'reduce', deviceScaleFactor: 1 });
    const mock = createMock({ drive: { now: () => NOW } }); addAccounts(mock); fixtures.library(mock); addScene(mock, 'dense-20'); await mock.install(context);
    await context.addInitScript(([entries, dark]) => { for (const [k, v] of Object.entries(entries)) localStorage.setItem(k, v); localStorage.setItem('inhouse-theme', dark ? 'dark' : 'light'); }, [signed ? mock.session(ANA, { now: NOW }) : {}, theme === 'dark']);
    const page = await context.newPage(); await page.clock.install({ time: NOW });
    let note = '';
    await page.goto(server.url + url); await page.addStyleTag({ content: '#btn-agent { display: none !important }' }); await sleep(url === '/' ? 1800 : 3500);
    if (act) try { await act(page); await sleep(700); } catch { note = 'no control'; }
    await page.evaluate(() => document.querySelectorAll('[data-app-version]').forEach(e => { e.style.visibility = 'hidden'; }));
    shots.set(`${name}-${width}`, { png: await page.screenshot({ animations: 'disabled', caret: 'hide' }), note });
    await context.close();
  }
  await server.close(); return shots;
}
const [a, b] = await Promise.all([shoot(path.resolve(opt('a'))), shoot(path.resolve(opt('b')))]);
const page = await browser.newPage(), rows = [];
for (const [key, one] of a) {
  const two = b.get(key), url = p => `data:image/png;base64,${p.png.toString('base64')}`;
  const r = await page.evaluate(async ([ua, ub]) => {
    const load = async u => { const i = new Image(); i.src = u; await i.decode(); const c = new OffscreenCanvas(i.width, i.height), x = c.getContext('2d'); x.drawImage(i, 0, 0); return x.getImageData(0, 0, i.width, i.height); };
    const [p, q] = await Promise.all([load(ua), load(ub)]); let n = 0, x0 = 1e9, y0 = 1e9, x1 = -1, y1 = -1; const o = new ImageData(p.width, p.height);
    for (let i = 0; i < p.data.length; i += 4) {
      const d = Math.max(Math.abs(p.data[i] - q.data[i]), Math.abs(p.data[i + 1] - q.data[i + 1]), Math.abs(p.data[i + 2] - q.data[i + 2])), hit = d > 12;
      if (hit) { n++; const x = i / 4 % p.width, y = Math.floor(i / 4 / p.width); x0 = Math.min(x0, x); y0 = Math.min(y0, y); x1 = Math.max(x1, x); y1 = Math.max(y1, y); }
      o.data.set(hit ? [255, 0, 0, 255] : [p.data[i], p.data[i + 1], p.data[i + 2], 60], i);
    }
    const c = new OffscreenCanvas(p.width, p.height); c.getContext('2d').putImageData(o, 0, 0); const bytes = new Uint8Array(await (await c.convertToBlob()).arrayBuffer());
    return { n, share: n / (p.width * p.height), box: n ? [x0, y0, x1, y1] : null, diff: n ? btoa(Array.from(bytes, v => String.fromCharCode(v)).join('')) : null };
  }, [url(one), url(two)]);
  rows.push({ screen: key, pixels: r.n, percent: +(100 * r.share).toFixed(3), box: r.box, note: one.note || two.note });
  if (r.n) { fs.writeFileSync(path.join(out, `${key}-a.png`), one.png); fs.writeFileSync(path.join(out, `${key}-b.png`), two.png); fs.writeFileSync(path.join(out, `${key}-diff.png`), Buffer.from(r.diff, 'base64')); }
}
await browser.close();
console.table(rows); fs.writeFileSync(path.join(out, 'report.json'), JSON.stringify(rows, null, 1));
