// Records Chromium's values in the middle of the app's animations and of transitions, for tests/motion.rs of ihn-ui.
//   node native/tools/record-anim.mjs
// Every `animation` declaration of the stylesheets runs on a box of its own; pairs of styles run as transitions.
// Output: tests/motion/recorded.json.gz { css: [{ decl, at: [[t, { prop: value }]] }], pairs: [{ a, b, transition, at }] }
import fs from 'node:fs';
import path from 'node:path';
import zlib from 'node:zlib';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright';

const REPO = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const dir = path.join(REPO, 'native/crates/ihn-ui/tests/motion');
const html = fs.readFileSync(path.join(REPO, 'index.html'), 'utf8');
const css = [fs.readFileSync(path.join(REPO, 'offline-v5.css'), 'utf8'), html.match(/<style>([^]*?)<\/style>/)[1], fs.readFileSync(path.join(REPO, 'shared/inhouse-services-updater/updater.css'), 'utf8')].join('\n');
const shell = fs.readdirSync('/opt/pw-browsers').filter(d => d.startsWith('chromium_headless_shell-')).flatMap(d => fs.readdirSync(`/opt/pw-browsers/${d}`).map(s => `/opt/pw-browsers/${d}/${s}/chrome-headless-shell`)).find(f => fs.existsSync(f));
const PROPS = ['opacity', 'transform', 'filter', 'background-color', 'color', 'box-shadow', 'width', 'height', 'left', 'top', 'border-top-color', 'border-top-left-radius', 'stroke-dashoffset', 'visibility', 'background-position-x', 'max-height', 'margin-top', 'clip-path'];
const decls = [...new Set([...css.matchAll(/[\s;{]animation:\s*([^;}]+)/g)].map(m => m[1].replace('!important', '').trim()))].filter(d => !/^none/.test(d)).map(d => d.replace(/var\(--isu-(\w+)\)/g, (_, n) => css.match(new RegExp(`--isu-${n}:\\s*([^;]+);`))[1]));
const T = 'all 1000ms linear', E = 'all 1000ms cubic-bezier(.2,.8,.2,1)';
const pairs = [
  ['transform:none', 'transform:translate(40px,-20px) scale(1.5)', T], ['transform:translateY(100%)', 'transform:translateY(0)', E], ['transform:rotate(-20deg) translateX(10px)', 'transform:rotate(340deg) translateX(50%)', T],
  ['transform:translate(10px,10px) rotate(90deg)', 'transform:scale(2)', T], ['transform:matrix(1,0,0,1,30,40)', 'transform:matrix(0,2,-2,0,0,0)', T], ['transform:perspective(400px) rotateY(0deg)', 'transform:perspective(400px) rotateY(80deg)', T],
  ['transform:rotateX(10deg) translateZ(20px)', 'transform:translate3d(5px,6px,7px)', T], ['opacity:0', 'opacity:1', E], ['opacity:.2;transform:scale(.9)', 'opacity:1;transform:none', 'opacity 400ms ease, transform 1000ms ease-in-out 100ms'],
  ['background-color:transparent', 'background-color:#ff8000', T], ['background-color:rgba(255,0,0,.2)', 'background-color:rgba(0,0,255,.8)', T], ['color:#123456', 'color:#fedcba', E],
  ['box-shadow:none', 'box-shadow:0 4px 12px 2px rgba(0,0,0,.4)', T], ['box-shadow:0 1px 2px red', 'box-shadow:0 10px 20px 4px blue, 0 0 4px #0008', T], ['box-shadow:inset 0 1px 2px red', 'box-shadow:0 10px 20px blue', T],
  ['filter:none', 'filter:blur(8px)', T], ['filter:brightness(1)', 'filter:brightness(.5) saturate(2)', T], ['width:40px', 'width:200px', T], ['width:40px', 'width:50%', T], ['width:auto', 'width:200px', T],
  ['left:0', 'left:calc(100% - 30px)', T], ['border-top:2px solid red', 'border-top:2px solid lime', T], ['border-radius:4px', 'border-radius:50%', T], ['visibility:hidden', 'visibility:visible', T], ['visibility:visible', 'visibility:hidden', T],
  ['max-height:0', 'max-height:300px', E], ['margin-top:-10px', 'margin-top:30px', T], ['display:block;opacity:0', 'display:flex;opacity:1', T], ['clip-path:inset(0 0 0 0)', 'clip-path:inset(10px 20% 0 4px)', T],
  ['transform:none', 'transform:translateX(100px)', 'transform 1000ms steps(4,end)'], ['transform:none', 'transform:translateX(100px)', 'transform 1000ms linear -300ms'], ['stroke-dashoffset:100', 'stroke-dashoffset:0', T],
];
const browser = await chromium.launch({ executablePath: shell });
const page = await (await browser.newContext({ viewport: { width: 412, height: 915 }, deviceScaleFactor: 1 })).newPage();
await page.setContent(`<!DOCTYPE html><html><head><style>${css}</style></head><body><div id="host" style="position:absolute;left:0;top:0;width:400px;height:300px"></div></body></html>`);
const box = 'position:absolute;width:100px;height:60px;';
const out = await page.evaluate(async ({ decls, pairs, box, PROPS }) => {
  const host = document.getElementById('host');
  const read = (e, more) => { const s = getComputedStyle(e); return Object.fromEntries(PROPS.filter(p => more.includes(p)).map(p => [p, s.getPropertyValue(p)])); };
  const css = [], out = [];
  for (const decl of decls) {
    host.innerHTML = `<div style="${box}animation:${decl.replaceAll('"', "'")}"></div>`;
    const e = host.firstChild, a = e.getAnimations()[0];
    if (!a) { css.push({ decl, at: [] }); continue; }
    a.pause();
    const t = a.effect.getComputedTiming(), once = t.delay + t.duration, at = [];
    const props = [...new Set(a.effect.getKeyframes().flatMap(k => Object.keys(k)))].map(k => k.replace(/[A-Z]/g, c => '-' + c.toLowerCase()));
    for (const f of [0, .03, .1, .25, .5, .7, .9, .99, 1.3]) { a.currentTime = once * f; at.push([once * f, read(e, props)]); }
    css.push({ decl, props, at });
  }
  for (const [a, b, transition] of pairs) {
    host.innerHTML = `<div style="${box}${a}"></div>`;
    const e = host.firstChild, at = [];
    getComputedStyle(e).opacity;
    e.style.cssText = `${box}${b};transition:${transition}`;
    const list = e.getAnimations();
    list.forEach(x => x.pause());
    const props = b.split(';').map(p => p.split(':')[0].trim()).map(p => ({ 'border-top': 'border-top-color', 'border-radius': 'border-top-left-radius' })[p] || p);
    for (const t of [0, 10, 100, 250, 333, 500, 750, 900, 999, 1101]) { list.forEach(x => { x.currentTime = t; }); at.push([t, read(e, props)]); }
    out.push({ a, b, transition, running: list.map(x => x.transitionProperty).sort(), at });
  }
  return { css, pairs: out };
}, { decls, pairs, box, PROPS });
await browser.close();
const file = path.join(dir, 'recorded.json.gz');
fs.writeFileSync(file, zlib.gzipSync(JSON.stringify({ box, ...out }), { level: 9 }));
console.log(out.css.length, 'animations', out.pairs.length, 'transitions', fs.statSync(file).size);
