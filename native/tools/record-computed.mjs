// Records Chromium's computed styles of real app states for the cascade test of ihn-ui (tests/cascade.rs).
//   node native/tools/record-computed.mjs
// Input: the page snapshots of record-boxes.mjs (native/crates/ihn-ui/tests/fixtures/<state>.<viewport>.json.gz).
// Output: tests/fixtures/computed.json.gz
//   { props, values: [text], styles: [[value index per prop]], cases: [{ name, theme, force, els: [style index], before: {el: style}, after: {…} }] }
// The root is display:none while reading, so that lengths stay as computed (`50%`, `auto`) and nothing animates.
import fs from 'node:fs';
import path from 'node:path';
import zlib from 'node:zlib';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright';

const REPO = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const dir = path.join(REPO, 'native/crates/ihn-ui/tests/fixtures');
const read = f => zlib.gunzipSync(fs.readFileSync(path.join(dir, f))).toString();
const css = read('app.css.gz');
const shell = process.env.CHROME || fs.readdirSync('/opt/pw-browsers').filter(d => d.startsWith('chromium_headless_shell-')).flatMap(d => fs.readdirSync(`/opt/pw-browsers/${d}`).map(s => `/opt/pw-browsers/${d}/${s}/chrome-headless-shell`)).find(f => fs.existsSync(f));

export const PROPS = `display position top right bottom left width height min-width min-height max-width max-height aspect-ratio box-sizing
margin-top margin-right margin-bottom margin-left padding-top padding-right padding-bottom padding-left
border-top-width border-right-width border-bottom-width border-left-width border-top-style border-right-style border-bottom-style border-left-style
border-top-color border-right-color border-bottom-color border-left-color
border-top-left-radius border-top-right-radius border-bottom-right-radius border-bottom-left-radius
overflow-x overflow-y z-index flex-direction flex-wrap flex-grow flex-shrink flex-basis order align-items align-self align-content justify-content justify-items justify-self
row-gap column-gap grid-template-columns grid-template-rows grid-auto-rows grid-auto-flow grid-column-start grid-column-end grid-row-start grid-row-end
font-family font-size font-weight font-style font-variant-numeric line-height letter-spacing text-align text-transform white-space overflow-wrap word-break
text-overflow -webkit-line-clamp vertical-align text-decoration-line text-underline-offset color visibility opacity background-color background-image background-size background-position background-repeat
box-shadow text-shadow outline-width outline-style outline-color outline-offset transform transform-origin perspective perspective-origin transform-style backface-visibility
filter backdrop-filter clip-path mask-image object-fit object-position isolation will-change contain container-type content appearance
fill stroke stroke-width stroke-linecap stroke-linejoin stroke-dasharray stroke-dashoffset fill-rule
pointer-events cursor touch-action user-select overscroll-behavior-x overscroll-behavior-y scroll-snap-type scroll-snap-align
transition-property transition-duration transition-delay transition-timing-function animation-name animation-duration animation-delay animation-timing-function animation-iteration-count animation-direction animation-fill-mode`.split(/\s+/);

const all = fs.readdirSync(dir).filter(f => /\.json\.gz$/.test(f) && f !== 'computed.json.gz').map(f => f.replace('.json.gz', '')).sort();
// Every state once, going round the viewports; four states on all of them; forced interaction states on some.
const vps = ['phone-360', 'phone-412', 'tablet-820', 'desktop-1280'];
const states = [...new Set(all.map(n => n.split('.')[0]))];
const full = ['welcome-welcome', 'home-tabs-home', 'editor-view-edit-mode', 'share-people'];
const cases = [];
states.forEach((s, i) => { for (const [j, v] of vps.entries()) if (all.includes(`${s}.${v}`) && (full.includes(s) || j === i % 4)) cases.push({ name: `${s}.${v}`, theme: '', force: [] }); });
for (const s of full) for (const v of ['phone-412', 'desktop-1280']) {
  cases.push({ name: `${s}.${v}`, theme: 'flip', force: [] });
  for (const force of [['hover'], ['active', 'hover'], ['focus', 'focus-visible', 'focus-within']]) cases.push({ name: `${s}.${v}`, theme: '', force });
}

const browser = await chromium.launch({ executablePath: shell });
const values = [], valueIndex = new Map(), styles = [], styleIndex = new Map();
const val = v => { if (!valueIndex.has(v)) { valueIndex.set(v, values.length); values.push(v); } return valueIndex.get(v); };
const sty = list => { const k = list.map(val).join(); if (!styleIndex.has(k)) { styleIndex.set(k, styles.length); styles.push(k.split(',').map(Number)); } return styleIndex.get(k); };
for (const c of cases) {
  const fx = JSON.parse(read(`${c.name}.json.gz`));
  const context = await browser.newContext({ viewport: { width: fx.vp[0], height: fx.vp[1] }, deviceScaleFactor: fx.vp[2], hasTouch: !fx.media.fine, isMobile: !fx.media.fine, colorScheme: fx.media.dark ? 'dark' : 'light', javaScriptEnabled: true });
  const page = await context.newPage();
  await page.route('**/*', r => r.abort());
  let root = fx.root;
  if (c.theme) root = root.includes('data-theme="dark"') ? root.replace('data-theme="dark"', 'data-theme="light"') : root.replace('data-theme="light"', 'data-theme="dark"');
  await page.setContent(`<!DOCTYPE html><html${root}><head><meta name="viewport" content="width=device-width,initial-scale=1,viewport-fit=cover"><style>${css}</style><style>html{display:none!important}</style></head>${fx.html}</html>`, { waitUntil: 'commit' });
  if (c.force.length) {
    const cdp = await context.newCDPSession(page);
    await cdp.send('DOM.enable'); await cdp.send('CSS.enable');
    const { root: doc } = await cdp.send('DOM.getDocument', { depth: -1 });
    const { nodeIds } = await cdp.send('DOM.querySelectorAll', { nodeId: doc.nodeId, selector: 'body *' });
    for (const nodeId of nodeIds) await cdp.send('CSS.forcePseudoState', { nodeId, forcedPseudoClasses: c.force });
  }
  const got = await page.evaluate(props => {
    const skip = ['script', 'style', 'link', 'noscript', 'iframe', 'template', 'meta', 'title'];
    const els = [], before = {}, after = {};
    const read = (e, pseudo) => { const s = getComputedStyle(e, pseudo); return props.map(p => !pseudo && p === 'transform' ? e.computedStyleMap().get(p).toString() : s.getPropertyValue(p)); };
    const walk = e => {
      if (skip.includes(e.localName)) return;
      const i = els.length;
      els.push(read(e));
      for (const [p, o] of [['::before', before], ['::after', after]]) if (!['none', 'normal'].includes(getComputedStyle(e, p).content)) o[i] = read(e, p);
      for (const k of e.children) walk(k);
    };
    walk(document.body);
    return { els, before, after };
  }, PROPS);
  const map = o => Object.fromEntries(Object.entries(o).map(([k, v]) => [k, sty(v)]));
  c.page = fx.html.length;
  c.els = got.els.map(sty); c.before = map(got.before); c.after = map(got.after);
  console.log(c.name, c.theme, c.force.join('+'), c.els.length, 'styles', styles.length, 'values', values.length);
  await context.close();
}
await browser.close();
const file = path.join(dir, 'computed.json.gz');
fs.writeFileSync(file, zlib.gzipSync(JSON.stringify({ props: PROPS, values, styles, cases }), { level: 9 }));
console.log(fs.statSync(file).size);
