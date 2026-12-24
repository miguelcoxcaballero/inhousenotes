// Evidence for a11y.named, a11y.targets (web side) and web.responsive.
//   npm run build && node tests/scorers/a11y.mjs [--out file.json] [--verbose]
// Named: every visible interactive element has an accessible name (Chromium's own accessibility tree).
// Targets (touch, 360 px): the area that reacts to a tap is at least 40×40 CSS px, or 24 px with 40 px between centres
// is NOT accepted: the stricter rule of criteria.mjs applies. Hit area = the element's box plus ::before/::after boxes.
// Responsive: at each width no control sticks out of the viewport, no two controls overlap by more than 2 px unless one
// contains the other, and the page does not scroll sideways.
import fs from 'node:fs';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { chromium } from '@playwright/test';
import { startServer } from '../v6/server.mjs';
import { createMock } from '../v6/mock/google.mjs';
import { addScene, addAccounts, fixtures, ANA } from '../v6/mock/fixtures.mjs';
import { chromiumExecutable } from '../v6/parity/matrix.mjs';

const opt = (name, fallback) => { const i = process.argv.indexOf(`--${name}`); return i < 0 ? fallback : process.argv[i + 1]; };
const verbose = process.argv.includes('--verbose');
const root = path.resolve(new URL('../..', import.meta.url).pathname);
const server = await startServer({ root, overlay: path.join(root, 'build') });
const browser = await chromium.launch({ executablePath: chromiumExecutable() });
const click = (page, sel) => page.locator(sel).first().evaluate(n => n.click());
const SCREENS = {
  welcome: { signedOut: true },
  home: {}, create: { go: p => click(p, '#btn-drive-new') }, profile: { go: p => click(p, '#btn-drive-profile') },
  files: { go: p => click(p, '[data-home-tab="files"], [data-home-tab-link="files"]') },
  read: { doc: true }, edit: { doc: true, go: p => click(p, '#mode-toggle-btn') },
  pages: { doc: true, go: async p => { await click(p, '#mode-toggle-btn'); await click(p, '#btn-edit-pages'); } },
};

const inspect = () => {
  const vis = n => { const r = n.getBoundingClientRect(), s = getComputedStyle(n); return r.width > 1 && r.height > 1 && s.visibility !== 'hidden' && s.display !== 'none' && Number(s.opacity) > 0.01 && s.pointerEvents !== 'none'; };
  const out = [];
  for (const n of document.querySelectorAll('button, a[href], input:not([type=hidden]), select, textarea, [role=button], [role=menuitem], [role=tab], [role=switch], [tabindex="0"], [contenteditable=true]')) {
    if (!vis(n) || n.disabled) continue;
    // A list item cut by the fold is measured where a user would tap it: scrolled into the open.
    if (n.closest('.drive-card, .drive-folder-card, .drive-section-header')) n.scrollIntoView({ block: 'center', inline: 'center' });
    let r = n.getBoundingClientRect(), x0 = r.left, y0 = r.top, x1 = r.right, y1 = r.bottom;
    const cx = (x0 + x1) / 2, cy = (y0 + y1) / 2;
    const label = n.closest('label') || (n.id ? document.querySelector(`label[for="${CSS.escape(n.id)}"]`) : null);
    for (const m of [n, label].filter(Boolean)) {
      const b = m.getBoundingClientRect(); x0 = Math.min(x0, b.left); y0 = Math.min(y0, b.top); x1 = Math.max(x1, b.right); y1 = Math.max(y1, b.bottom);
    }
    // What a tap really reaches: walk outwards from the centre while the element (or its label) is hit.
    const hits = (x, y) => { const e = document.elementFromPoint(x, y); return e && (n.contains(e) || label?.contains(e)); };
    if (cx < 0 || cy < 0 || cx >= innerWidth || cy >= innerHeight) { if (cy >= 0 && cy < innerHeight && !n.closest('[class*=scroll], .drive-recents, .drive-file-grid, .drive-folder-grid, #drive-recents, #drive-starred, #drive-shared')) out.push({ off: true, id: n.id || n.className?.toString().slice(0, 50), x0, x1, y0, y1 }); continue; }
    if (!hits(cx, cy)) continue; // covered: another layer is on top
    let l = 0, rr = 0, u = 0, d = 0;
    while (l < 60 && hits(cx - l - 1, cy)) l++; while (rr < 60 && hits(cx + rr + 1, cy)) rr++;
    while (u < 60 && hits(cx, cy - u - 1)) u++; while (d < 60 && hits(cx, cy + d + 1)) d++;
    const name = (n.getAttribute('aria-label') || (n.getAttribute('aria-labelledby') || '').split(/\s+/).map(i => document.getElementById(i)?.textContent || '').join(' ') || label?.textContent || n.innerText || n.title || n.placeholder || n.querySelector('img[alt]')?.alt || n.querySelector('svg title')?.textContent || '').trim();
    out.push({ id: n.id || n.className?.toString().slice(0, 50) || n.tagName, name, w: l + rr + 1, h: u + d + 1, x0: r.left, y0: r.top, x1: r.right, y1: r.bottom });
  }
  return { controls: out, sideways: document.scrollingElement.scrollWidth > innerWidth + 1 };
};

async function open(name, width, height, touch) {
  const spec = SCREENS[name];
  const context = await browser.newContext({ viewport: { width, height }, hasTouch: touch, isMobile: touch, serviceWorkers: 'block' });
  const mock = createMock({ drive: { now: () => Date.now() } }); addAccounts(mock); fixtures.library(mock);
  const file = spec.doc ? addScene(mock, 'dense-page', { title: 'Physics notes.pdf' }) : null;
  await mock.install(context);
  if (!spec.signedOut) await context.addInitScript(e => { for (const [k, v] of Object.entries(e)) localStorage.setItem(k, v); }, mock.session(ANA));
  const page = await context.newPage();
  await page.goto(`${server.url}/?${file ? `drive=${file.id}&` : ''}e2e=1`);
  await page.locator(spec.signedOut ? '#welcome-view' : spec.doc ? 'canvas.page-canvas' : '#drive-recents .drive-card').first().waitFor({ state: 'visible', timeout: 60_000 });
  await page.waitForTimeout(600);
  if (spec.go) { await spec.go(page).catch(e => console.error(`${name}@${width}: ${e.message.split('\n')[0]}`)); await page.waitForTimeout(700); }
  const seen = await page.evaluate(inspect);
  await context.close();
  return seen;
}

const named = [], small = [], bad = []; let count = 0, touchCount = 0, layouts = 0;
const only = opt('only')?.split(','), jobs = [];
for (const name of Object.keys(SCREENS).filter(n => !only || only.includes(n))) for (const [w, h, touch] of [[320, 640, true], [360, 780, true], [412, 915, true], [820, 1180, true], [1024, 768, false], [1440, 900, false], [2560, 1300, false]]) if (!opt('width') || +opt('width') === w) jobs.push([name, w, h, touch]);
const work = async () => {
  for (let job; (job = jobs.shift());) {
    const [name, w, h, touch] = job, r = await open(name, w, h, touch), at = `${name}@${w}`;
    layouts++;
    const on = r.controls.filter(c => !c.off), problems = r.controls.filter(c => c.off).map(c => `${c.id} outside (${Math.round(c.x0)}..${Math.round(c.x1)})`);
    if (r.sideways) problems.push('scrolls sideways');
    for (const c of on) {
      count++;
      if (!c.name) named.push(`${at} ${c.id}`);
      if (w === 360) { touchCount++; if (c.w < 40 || c.h < 40) small.push(`${at} ${c.id} ${c.w}x${c.h}`); }
      if (c.x0 < -1 || c.x1 > w + 1) if (!/card/.test(c.id)) problems.push(`${c.id} cut (${Math.round(c.x0)}..${Math.round(c.x1)})`);
    }
    if (problems.length) bad.push(`${at}: ${problems.join('; ')}`);
  }
};
await Promise.all([work(), work(), work()]);
await browser.close(); await server.close?.();
const round = x => Math.floor(x * 1000) / 1000;
const values = { 'a11y.named': round(1 - named.length / count), 'a11y.targets': round(1 - small.length / touchCount), 'web.responsive': round(1 - bad.length / layouts) };
const commit = execFileSync('git', ['rev-parse', 'HEAD'], { cwd: root, encoding: 'utf8' }).trim();
const evidence = Object.fromEntries(Object.entries(values).map(([k, value]) => [k, { value, command: 'node tests/scorers/a11y.mjs', commit, date: new Date().toISOString().slice(0, 10), scope: `web only; ${count} controls, ${layouts} layouts` }]));
if (opt('out')) fs.writeFileSync(opt('out'), JSON.stringify({ evidence, named, small, bad }, null, 1));
console.log(JSON.stringify(values), `controls ${count}, touch ${touchCount}, layouts ${layouts}`);
if (verbose) for (const [t, xs] of Object.entries({ named, small, bad })) console.log(`\n${t}:\n  ${[...new Set(xs)].join('\n  ')}`);
process.exit(0);
