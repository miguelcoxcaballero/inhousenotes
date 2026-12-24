// node tests/scorers/kill-web.mjs [--kills 100] [--seed 1] [--root .] [--out <file>]   (npm run build first)
// SIGKILLs the whole browser while the web app saves handwriting, reopens the same profile and looks for every stroke the
// store had acknowledged. A process kill, not a power cut: what the operating system already holds survives.
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { chromium } from 'playwright';
import { startServer } from '../v6/server.mjs';
import { createMock } from '../v6/mock/google.mjs';
import { addAccounts, addScene, fixtures, ANA } from '../v6/mock/fixtures.mjs';

const opt = (name, d) => { const i = process.argv.indexOf(`--${name}`); return i < 0 ? d : process.argv[i + 1]; };
const root = path.resolve(opt('root', new URL('../..', import.meta.url).pathname)), kills = Number(opt('kills', 100));
let said = [], before = null, beforeSaid = [];
let seed = Number(opt('seed', 1)) >>> 0;
const random = () => { seed = seed + 0x6d2b79f5 >>> 0; let t = Math.imul(seed ^ seed >>> 15, 1 | seed); t = t + Math.imul(t ^ t >>> 7, 61 | t) ^ t; return ((t ^ t >>> 14) >>> 0) / 4294967296; };
const sleep = ms => new Promise(r => setTimeout(r, ms));
const server = await startServer({ root, overlay: path.join(root, 'build'), port: Number(opt('port', 0)) });
const mock = createMock({ drive: { now: () => Date.now() } }); addAccounts(mock); fixtures.library(mock);
const file = addScene(mock, opt('scene', 'dense-20'), { title: 'kill.pdf' });
const profile = fs.mkdtempSync(path.join(os.tmpdir(), 'ihn-kill-'));
const state = page => page.evaluate(() => { const s = window.__IHN_TEST_API__?.cmd('doc.session.state'); return typeof s === 'string' ? JSON.parse(s) : s; }).catch(() => null);

async function open() {
  const context = await chromium.launchPersistentContext(profile, { executablePath: process.env.IHN_CHROMIUM || undefined, viewport: { width: 1280, height: 900 }, serviceWorkers: 'block' });
  await mock.install(context);
  await context.addInitScript(e => { if (!localStorage.getItem('seeded')) { localStorage.setItem('seeded', '1'); for (const [k, v] of Object.entries(e)) localStorage.setItem(k, v); } }, mock.session(ANA));
  // What reached the page, for a stroke that is missing.
    await context.addInitScript(() => {
    const log = window.__log = []; const t = () => Math.round(performance.now() * 10) / 10;
    for (const k of ['pointerdown', 'pointerup', 'pointercancel', 'lostpointercapture', 'click', 'blur']) window.addEventListener(k, e => { const n = e.target, r = n?.id || n?.className?.baseVal || n?.className || n?.tagName; log.push([t(), k, String(r).slice(0, 40), e.pointerType, e.buttons]); if (k === 'pointerdown') setTimeout(() => log.push([t(), 'down was prevented', e.defaultPrevented]), 0); }, true);
    addEventListener('DOMContentLoaded', () => new MutationObserver(m => { for (const x of m) { if (x.type === 'attributes' && x.target.id === 'editor-view') log.push([t(), 'view', x.target.className]); for (const n of [...x.addedNodes, ...x.removedNodes]) if (n.classList?.contains('page-canvas') || n.querySelector?.('.page-canvas')) log.push([t(), x.addedNodes.length ? 'added' : 'removed', n.className]); } }).observe(document.documentElement, { subtree: true, childList: true, attributes: true, attributeFilter: ['class'] }));
  });
  const page = context.pages()[0] || await context.newPage();
  page.on('console', m => said.push(`${Date.now()} ${m.type()} ${m.text()}`.slice(0, 400))); page.on('pageerror', e => said.push(`${Date.now()} pageerror ${e.message}`));
  await page.goto(`${server.url}/?drive=${file.id}&e2e=1`);
  for (let i = 0; i < 1500; i++) {
    const s = await state(page);
    if (s?.docId === file.id && s.writable && s.persistent && await page.evaluate(() => !!document.querySelector('canvas.page-canvas')?.offsetParent && !document.querySelector('#loading-overlay.visible'))) return { context, page, s };
    await sleep(20);
  }
  throw new Error(`the document did not open: ${JSON.stringify(await state(page))}`);
}
/** Every process of this browser: they all carry the profile's path or descend from the one that does. */
function kill() {
  const rows = execFileSync('ps', ['-eo', 'pid=,ppid=,args='], { encoding: 'utf8', maxBuffer: 1 << 26 }).trim().split('\n').map(l => /^\s*(\d+)\s+(\d+)\s+(.*)$/.exec(l)).filter(Boolean);
  const mine = new Set(rows.filter(r => r[3].includes(`--user-data-dir=${profile}`)).map(r => r[1]));
  for (let grew = true; grew;) { grew = false; for (const r of rows) if (mine.has(r[2]) && !mine.has(r[1])) { mine.add(r[1]); grew = true; } }
  for (const pid of mine) try { process.kill(Number(pid), 'SIGKILL'); } catch { /* already gone */ }
  return mine.size;
}

/** Row counts of every store, and the keys and sizes of the small ones: what the disk held. */
const stores = page => page.evaluate(async () => {
  const ask = r => new Promise((ok, no) => { r.onsuccess = () => ok(r.result); r.onerror = () => no(r.error); }), out = {};
  for (const { name, version } of await indexedDB.databases()) {
    const db = await ask(indexedDB.open(name)), row = out[`${name} v${version}`] = {};
    for (const s of db.objectStoreNames) {
      const st = db.transaction(s).objectStore(s), keys = await ask(st.getAllKeys());
      row[s] = { rows: keys.length, keys: keys.slice(-200).map(k => JSON.stringify(k)) };
      if (keys.length < 60) row[s].values = (await ask(db.transaction(s).objectStore(s).getAll())).map(v => JSON.stringify(v, (_, x) => x instanceof ArrayBuffer ? `bytes ${x.byteLength}` : ArrayBuffer.isView(x) ? `bytes ${x.byteLength}` : typeof x === 'bigint' ? String(x) : x)?.slice(0, 500));
    }
    db.close();
  }
  return { out, local: Object.fromEntries(Object.entries(localStorage).map(([k, v]) => [k, /token|session/i.test(k) ? `${v.length} chars` : v.slice(0, 300)])) };
}).catch(e => ({ error: String(e) }));


const result = { attempts: 0, acknowledged: 0, unacknowledgedKept: 0, losses: 0, lost: [], reopenMs: [] };
let acked = null, sent = 0;
for (let k = 0; k <= kills; k++) {
  const began = Date.now(), { context, page, s } = await open();
  result.reopenMs.push(Date.now() - began);
  if (acked !== null) {
    if (s.live < acked) {
      result.losses += acked - s.live; result.lost.push({ kill: k, acknowledged: acked, found: s.live });
      // Everything that explains it, then stop: the next session would write over the evidence.
      result.evidence = { stateBefore: before, saidBefore: beforeSaid, state: s, said, storesAfter: await stores(page) };
      if (opt('out')) { await context.close(); execFileSync('tar', ['czf', opt('out').replace(/json$/, 'profile.tgz'), '--exclude=*Cache*', '-C', profile, '.']); }
      break;
    }
    result.unacknowledgedKept += Math.max(0, s.live - acked);
    if (s.live > acked + sent) throw new Error(`strokes appeared from nowhere: ${s.live} > ${acked} + ${sent}`);
  }
  if (k === kills) { await context.close(); break; }
  if (await page.evaluate(() => document.querySelector('#editor-view').classList.contains('read-only'))) await page.click('#mode-toggle-btn');
  const cdp = await context.newCDPSession(page), box = await page.locator('canvas.page-canvas').first().boundingBox();
  const at = [];
  const stroke = async () => {
    const x = box.x + 60 + random() * (box.width - 200), y = Math.max(box.y, 90) + 40 + random() * 500; at.push([Math.round(x), Math.round(y)]);
    for (const [type, d, buttons] of [['mousePressed', 0, 1], ['mouseMoved', 12, 1], ['mouseMoved', 28, 1], ['mouseReleased', 30, 0]])
      await cdp.send('Input.dispatchMouseEvent', { type, x: x + d, y: y + d / 3, button: 'left', buttons, clickCount: 1, pointerType: 'pen', force: 0.5 });
  };
  const from = s.live, n = 1 + Math.floor(random() * 3);
  for (let i = 0; i < n; i++) await stroke();
  let now; for (let i = 0; i < 500; i++) { now = await state(page); if (now?.live === from + n && now.uncommitted === 0) break; await sleep(4); }
  if (now?.live !== from + n || now.uncommitted !== 0) {
    await sleep(3000);
    if (opt('out')) await page.screenshot({ path: opt('out').replace(/json$/, 'png') }).catch(() => {});
    throw new Error(`not acknowledged at ${k}: wanted ${from + n} from ${from}; after 3 s more ${JSON.stringify(await state(page))}; strokes ${JSON.stringify(at)}; page ${JSON.stringify(box)}; events ${JSON.stringify(await page.evaluate(() => window.__log).catch(() => null))}; ${said.slice(-6).join(' | ')}`);
  }
  acked = now.live; result.acknowledged += n; sent = 2;
  // Two more strokes are on their way to the store when the browser dies.
  before = { now, stores: await stores(page) }; beforeSaid = said; said = [];
  stroke().then(stroke).catch(() => {});
  await sleep(random() * 45);
  if (!kill()) throw new Error('no browser process found');
  result.attempts++;
  await context.close().catch(() => {});
}
await server.close(); fs.rmSync(profile, { recursive: true, force: true });
result.reopenMs.sort((a, b) => a - b); result.reopenMs = { p50: result.reopenMs[result.reopenMs.length >> 1], max: result.reopenMs.at(-1) };
const commit = execFileSync('git', ['rev-parse', 'HEAD'], { cwd: root, encoding: 'utf8' }).trim();
console.log(JSON.stringify({ ...result, evidence: undefined }));
if (opt('out')) fs.writeFileSync(opt('out'), JSON.stringify({ evidence: { 'web.killLosses': { value: result.losses, command: `node tests/scorers/kill-web.mjs --kills ${kills}`, commit, date: new Date().toISOString().slice(0, 10), scope: `${result.attempts} SIGKILLs of Chromium during saves, ${result.acknowledged} acknowledged strokes, IndexedDB` } }, detail: result }, null, 1));
if (result.losses) process.exitCode = 1;
