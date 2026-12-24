// Records what Chromium lays out for real app states, as the reference of `ihn-ui`'s layout and paint tests.
//
//   npm run build && node native/tools/record-boxes.mjs [--only welcome,home] [--viewports phone-360] [--shots <dir>]
//
// It drives the app exactly like the parity harness (same mock, clock and scripted states of tests/v6/parity/states)
// and writes, per state and viewport, native/crates/ihn-ui/tests/fixtures/<state>.<viewport>.json.gz:
//   { state, viewport, css, media, html, els, texts }
// `html` is the live DOM (without scripts and styles). `els` and `texts` follow its pre-order: see `snapshot`.
// Screenshots (PNG, device px) go to --shots (default test-results/ihn-ui-shots, not committed), and with them the
// pixels of every shown canvas and large image as <state>.<viewport>.<element>.png: the fixtures do not carry those.
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import zlib from 'node:zlib';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { pageCss } from './page-css.mjs';

const HERE = path.dirname(fileURLToPath(import.meta.url)), REPO = path.resolve(HERE, '..', '..');
const shell = '/opt/pw-browsers';
if (!process.env.IHN_CHROMIUM && fs.existsSync(shell)) {
  for (const d of fs.readdirSync(shell).filter(x => /^chromium_headless_shell-\d+$/.test(x)).sort().reverse()) {
    const hit = fs.readdirSync(path.join(shell, d)).map(x => path.join(shell, d, x, 'chrome-headless-shell')).find(f => fs.existsSync(f));
    if (hit) { process.env.IHN_CHROMIUM = hit; break; }
  }
}
const { startServer } = await import('../../tests/v6/server.mjs');
const matrix = await import('../../tests/v6/parity/matrix.mjs');
const run = await import('../../tests/v6/parity/run.mjs');

// Android lays text out with fractional advances; so does Chromium without this harness flag.
const whole = matrix.CHROMIUM_FLAGS.indexOf('--disable-font-subpixel-positioning');
if (whole >= 0) matrix.CHROMIUM_FLAGS.splice(whole, 1);
matrix.VIEWPORTS['tablet-820'] = { width: 820, height: 1180, dpr: 2, kind: 'tablet', touch: true };
const VIEWPORTS = ['phone-360', 'phone-412', 'tablet-820', 'desktop-1280'];

/** Parity states recorded, with the captures kept (all when omitted). */
const STATES = {
  'welcome/welcome': null, 'welcome/sheet': ['open'],
  'home/tabs': null, 'home/long-list': ['top', 'recents'], 'home/folder-open': ['school', 'exercises'], 'home/search': ['results', 'none'],
  'home/folder-colours': ['first'], 'home/badges': ['uploading'], 'home/skeletons': ['home'], 'home/folder-zoom-open': ['50'],
  'profile-menu/home': null,
  'home-dialogs/create-menu': null, 'home-dialogs/folder-picker': ['nested'], 'home-dialogs/new-folder': null, 'home-dialogs/card-menu': null,
  'home-dialogs/colour-popup': null, 'home-dialogs/trash-slider': null, 'home-dialogs/bin': null, 'home-dialogs/download-app': null, 'home-dialogs/offline-settings': null,
  'share/people': null, 'share/copy': ['anyone-editor'],
  'open/loaded': null, 'open/editor-menu': null, 'open/save-details': null, 'editor-view/edit-mode': null, 'toolbar/pen-presets': null, 'toolbar/eraser-menu': null,
  'pages/panel-edit': null, 'pages/photo-modal': null, 'timeline/list': null, 'timeline/older': null, 'export/modal': null,
  'updater/offer': null, 'updater/channels': null,
};

/** Runs in the page: the DOM as markup, and per node (pre-order) what Chromium computed. */
function snapshot() {
  const SKIP = new Set(['SCRIPT', 'STYLE', 'LINK', 'NOSCRIPT', 'IFRAME', 'TEMPLATE', 'META', 'TITLE']);
  const VOID = new Set(['AREA', 'BASE', 'BR', 'COL', 'EMBED', 'HR', 'IMG', 'INPUT', 'SOURCE', 'TRACK', 'WBR']);
  const round = v => Math.round(v * 1000) / 1000;
  const rect = r => [round(r.x), round(r.y), round(r.width), round(r.height)];
  const text = s => s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/\u00a0/g, '&nbsp;');
  const out = [], els = [], texts = [], pictures = {}, blobs = new Map();
  const pixels = n => {
    const copy = document.createElement('canvas');
    copy.width = n.naturalWidth || n.width; copy.height = n.naturalHeight || n.height;
    copy.getContext('2d').drawImage(n, 0, 0);
    return copy.toDataURL();
  };
  const range = document.createRange();
  const attrs = n => Array.from(n.attributes, a => ` ${a.name}="${a.value.replace(/^blob:.*/, b => blobs.get(b) || (blobs.set(b, `blob:${blobs.size + 1}`), blobs.get(b))) /* random */.replace(/&/g, '&amp;').replace(/"/g, '&quot;')}"`).join('');
  // What animations in flight show right now: the reader applies it as inline style. They stand still until the
  // screenshot is taken.
  const moving = new Map();
  window.__still = document.getAnimations().filter(a => a.playState === 'running');
  for (const a of window.__still) a.pause();
  for (const a of document.getAnimations()) {
    const n = a.effect?.target;
    if (!n || a.effect.pseudoElement) continue;
    const props = moving.get(n) || {}, style = getComputedStyle(n);
    for (const k of a.effect.getKeyframes()) for (const p of Object.keys(k)) {
      if (['offset', 'computedOffset', 'easing', 'composite'].includes(p)) continue;
      const name = p.startsWith('--') ? p : p === 'cssOffset' ? 'offset' : p.replace(/^webkit/, 'Webkit').replace(/[A-Z]/g, c => '-' + c.toLowerCase());
      props[name] = style.getPropertyValue(name);
    }
    moving.set(n, props);
  }
  const hovered = Array.from(document.querySelectorAll(':hover')).pop();
  const walk = (n, svg) => {
    if (SKIP.has(n.tagName)) return;
    const index = els.length, tag = n.localName, style = getComputedStyle(n);
    const e = { t: tag }, box = n.getClientRects().length > 0;
    if (n.id) e.id = n.id;
    if (box && !(svg && tag !== 'svg')) e.r = rect(n.getBoundingClientRect());
    if (svg && tag !== 'svg') e.svg = 1;
    if (box && !svg) {
      e.c = [n.clientWidth, n.clientHeight, n.offsetWidth, n.offsetHeight];
      if (style.overflowX !== 'visible' || style.overflowY !== 'visible') e.s = [n.scrollWidth, n.scrollHeight];
      if (n.scrollLeft || n.scrollTop) e.o = [round(n.scrollLeft), round(n.scrollTop)];
      if (style.visibility === 'hidden') e.h = 1;
    }
    if (tag === 'input' || tag === 'textarea') { e.v = n.value; if (n.checked) e.k = 1; }
    if (tag === 'select') e.v = n.selectedIndex;
    if (tag === 'img' && n.naturalWidth) {
      e.n = [n.naturalWidth, n.naturalHeight];
      // The mock's covers are tiny: their pixels go along.
      if (!n.src.startsWith('data:')) try {
        const data = pixels(n);
        if (n.naturalWidth <= 64 && n.naturalHeight <= 64) e.p = data; else if (box) pictures[index] = data;
      } catch { e.p = n.currentSrc; /* another origin: `fetched` has it */ }
    }
    if (tag === 'canvas') { e.n = [n.width, n.height]; if (box && n.width && n.height) pictures[index] = pixels(n); }
    if (tag === 'dialog' && n.open && n.matches(':modal')) e.m = 1;
    if (moving.has(n)) e.a = moving.get(n);
    if (n === hovered) e.y = 1;
    if (n === document.activeElement && n !== document.body) e.f = 1;
    els.push(e);
    out.push(`<${tag}${attrs(n)}>`);
    if (VOID.has(n.tagName)) return;
    let rank = 0;
    for (let c = n.firstChild; c;) {
      if (c.nodeType === 1) { walk(c, svg || tag === 'svg'); c = c.nextSibling; continue; }
      if (c.nodeType !== 3) { c = c.nextSibling; continue; }
      let data = '', boxes = [];
      for (; c && c.nodeType === 3; c = c.nextSibling) { data += c.data; range.selectNodeContents(c); boxes.push(...Array.from(range.getClientRects(), rect)); }
      out.push(text(data));
      if (!svg && tag !== 'svg' && data.trim()) texts.push([index, rank++, boxes.filter(b => b[2] > 0 || b[3] > 0)]);
    }
    if (tag === 'textarea' && !n.firstChild) out.push('');
    out.push(`</${tag}>`);
  };
  walk(document.body, false);
  return {
    root: attrs(document.documentElement), html: out.join(''), els, texts, pictures,
    media: { dark: matchMedia('(prefers-color-scheme: dark)').matches, hover: matchMedia('(hover: hover)').matches, fine: matchMedia('(pointer: fine)').matches },
    vp: [innerWidth, innerHeight, devicePixelRatio], doc: [document.documentElement.scrollWidth, document.documentElement.scrollHeight],
    top: Array.from(document.querySelectorAll('dialog')).filter(d => d.open && d.matches(':modal')).map(d => d.id),
  };
}

/** The fonts of Android on every machine, and no others: the app names several platform fonts, and fontconfig would guess. */
function pinSystemFont() {
  const file = path.join(os.tmpdir(), `ihn-fonts-${process.pid}.conf`), fonts = path.join(REPO, 'native/crates/ihn-ui/tests/fixtures/fonts');
  const rule = (from, to) => `<match target="pattern"><test qual="any" name="family"><string>${from}</string></test><edit name="family" mode="assign_replace" binding="strong"><string>${to}</string></edit></match>`;
  // Without these a density of 1 gets fully hinted glyphs with whole-pixel advances.
  const plain = '<match target="pattern"><edit name="hintstyle" mode="append"><const>hintslight</const></edit><edit name="antialias" mode="append"><bool>true</bool></edit><edit name="rgba" mode="append"><const>none</const></edit></match>';
  const rules = ['system-ui', 'sans-serif', 'Arial', 'Helvetica', 'Google Sans Text', '-apple-system', 'BlinkMacSystemFont', 'Segoe UI'].map(f => rule(f, 'Roboto')).concat(rule('monospace', 'Droid Sans Mono'));
  fs.writeFileSync(file, `<?xml version="1.0"?><!DOCTYPE fontconfig SYSTEM "fonts.dtd"><fontconfig><dir>${fonts}</dir><cachedir>${path.join(os.tmpdir(), 'ihn-fonts-cache')}</cachedir>${plain}${rules.join('')}</fontconfig>`);
  process.env.FONTCONFIG_FILE = file;
}

async function main() {
  pinSystemFont();
  const args = process.argv.slice(2), opt = (name, fallback) => { const i = args.indexOf(`--${name}`); return i < 0 ? fallback : args[i + 1]; };
  const only = opt('only', '').split(',').filter(Boolean), views = opt('viewports', VIEWPORTS.join(',')).split(',');
  const out = path.resolve(opt('out', path.join(REPO, 'native/crates/ihn-ui/tests/fixtures'))), shots = path.resolve(opt('shots', path.join(REPO, 'test-results/ihn-ui-shots')));
  const themes = opt('themes', 'light').split(',');
  fs.mkdirSync(out, { recursive: true }); fs.mkdirSync(shots, { recursive: true });
  const css = pageCss(REPO, path.join(REPO, 'build'));
  fs.writeFileSync(path.join(out, 'app.css.gz'), zlib.gzipSync(css, { level: 9 }));

  // Other state files (e2e helpers) may register states too: only those named above run.
  const registry = new Map(), dir = path.join(REPO, 'tests/v6/parity/states');
  for (const file of new Set(Object.keys(STATES).map(s => s.split('/')[0]))) await import(pathToFileURL(path.join(dir, `${file}.mjs`)).href);
  for (const s of run.states()) registry.set(s.name, s);

  const server = await startServer({ root: REPO, overlay: path.join(REPO, 'build') });
  let failed = 0, chromium = '';
  for (const [name, keep] of Object.entries(STATES)) {
    if (only.length && !only.some(o => name.includes(o))) continue;
    const state = registry.get(name);
    if (!state) { console.error(`no state ${name}`); failed++; continue; }
    for (const view of views) for (const theme of themes) {
      const cell = { viewport: view, theme, mode: state.only?.modes?.[0] || 'web' };
      if (state.only?.viewports && !state.only.viewports.includes(view) && !(view === 'tablet-820' && state.only.viewports.includes('tablet-800'))) continue;
      // The display itself has this density, as a phone's has: layout, borders and boxes keep to its pixels. An emulated
      // density only magnifies a page laid out for 1.
      const { dpr } = matrix.VIEWPORTS[view], flag = `--force-device-scale-factor=${dpr}`;
      matrix.CHROMIUM_FLAGS.push(flag);
      const browser = await run.launchBrowser(), t = new run.Driver({ browser, baseUrl: server.url, cell, side: 'b', state, trace: false });
      chromium = browser.version();
      matrix.CHROMIUM_FLAGS.splice(matrix.CHROMIUM_FLAGS.indexOf(flag), 1);
      const open = browser.newContext.bind(browser);
      browser.newContext = async options => {
        const context = await open(options), page = context.newPage.bind(context);
        context.newPage = async () => {
          const p = await page(), { width, height } = options.viewport;
          if (dpr !== 1) await (await context.newCDPSession(p)).send('Emulation.setDeviceMetricsOverride', { width, height, screenWidth: width, screenHeight: height, deviceScaleFactor: 0, mobile: !!options.isMobile });
          return p;
        };
        return context;
      };
      let count = 0, fetched = null;
      t.capture = async label => {
        // The app draws its own update sheet, which knows no pointer: nothing is hovered. Elsewhere the reader repeats the hover.
        if (name.startsWith('updater/')) { await t.page.mouse.move(1, 1); await new Promise(done => setTimeout(done, 400)); }
        await t.settle();
        if (keep && !keep.includes(label)) return;
        const id = `${name.replace('/', '-')}${label ? `-${label}` : ''}.${view}${theme === 'light' ? '' : `.${theme}`}`;
        const { pictures, ...data } = await t.page.evaluate(snapshot);
        for (const e of data.els) if (/^http/.test(e.p || '')) e.p = fetched.get(e.p);
        for (const f of fs.readdirSync(shots)) if (f.startsWith(`${id}.`)) fs.rmSync(path.join(shots, f));
        for (const [n, url] of Object.entries(pictures)) fs.writeFileSync(path.join(shots, `${id}.${n}.png`), Buffer.from(url.slice(url.indexOf(',') + 1), 'base64'));
        const pending = Date.now();
        await t.page.screenshot({ path: path.join(shots, `${id}.png`), caret: 'hide', animations: 'allow', scale: 'device' });
        await t.page.evaluate(() => { for (const a of window.__still) a.play(); });
        fs.writeFileSync(path.join(out, `${id}.json.gz`), zlib.gzipSync(JSON.stringify({ state: name, capture: label, viewport: view, theme, ...data }), { level: 9 }));
        count++;
        console.log(`ok   ${id} ${data.els.filter(e => e.r).length} boxes, ${data.texts.filter(x => x[2].length).length} texts (${Date.now() - pending} ms)`);
      };
      try {
        await t.start();
        fetched = new Map();
        t.page.on('response', r => { if (/^image\/(?!svg)/.test(r.headers()['content-type'] || '')) r.body().then(b => fetched.set(r.url(), `data:${r.headers()['content-type']};base64,${b.toString('base64')}`), () => {}); });
        // A lazy image inside a hidden view is never fetched; newer Chromium reports it as not complete, and the
        // harness would wait for it.
        await t.context.addInitScript(() => {
          const d = Object.getOwnPropertyDescriptor(HTMLImageElement.prototype, 'complete');
          Object.defineProperty(HTMLImageElement.prototype, 'complete', { ...d, get() { return d.get.call(this) || (this.loading === 'lazy' && !this.getClientRects().length); } });
        });
        await state.script(t); if (!count && !keep) await t.capture('');
      }
      catch (error) { console.error(`FAIL ${name} [${view}] ${error.message.split('\n')[0]}`); failed++; }
      if (t.problems.length) console.log('     ' + t.problems.slice(0, 5).join('\n     '));
      await t.stop(); await browser.close();
    }
  }
  if (!only.length) {
    const version = /APP_VERSION = '([^']+)'/.exec(fs.readFileSync(path.join(REPO, 'index.html'), 'utf8'))[1];
    fs.writeFileSync(path.join(out, 'recorded.json'), JSON.stringify({ version, date: new Date().toISOString(), chromium, viewports: views }) + '\n');
  }
  await server.close();
  process.exit(failed ? 1 : 0);
}
main().catch(error => { console.error(error); process.exit(2); });
