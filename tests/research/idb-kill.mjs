// node tests/research/idb-kill.mjs --mode relaxed|strict --seconds 240 --seed 1 --out <dir>
// Does Chromium drop a whole IndexedDB when it is killed during writes? No code of the app: one page, one store.
// The disk is copied before every new start, so the state that Chromium refuses is kept.
import { chromium } from 'playwright';
import fs from 'node:fs'; import http from 'node:http'; import os from 'node:os'; import path from 'node:path'; import { execFileSync } from 'node:child_process';
const opt = (n, d) => { const i = process.argv.indexOf(`--${n}`); return i < 0 ? d : process.argv[i + 1]; };
const strict = opt('mode', 'relaxed') === 'strict', until = Date.now() + 1000 * opt('seconds', 60), out = opt('out', 'idb'); let seed = +opt('seed', 1);
const random = () => (seed = (seed * 48271) % 2147483647) / 2147483647, sleep = ms => new Promise(r => setTimeout(r, ms));
const server = http.createServer((q, r) => { r.setHeader('content-type', 'text/html'); r.end('<p>x'); }).listen(0); await new Promise(r => server.once('listening', r));
const url = `http://127.0.0.1:${server.address().port}/`, dir = fs.mkdtempSync(path.join(os.tmpdir(), 'idb-')), copy = dir + '-before'; fs.mkdirSync(out, { recursive: true });
const start = async () => { const c = await chromium.launchPersistentContext(dir, { executablePath: process.env.IHN_CHROMIUM || undefined, args: ['--enable-logging=stderr', '--v=0'] }), p = c.pages()[0]; await p.goto(url); return [c, p]; };
const kill = () => { const rows = execFileSync('ps', ['-eo', 'pid=,ppid=,args='], { encoding: 'utf8' }).split('\n').map(l => /^\s*(\d+)\s+(\d+)\s+(.*)$/.exec(l)).filter(Boolean), m = new Set(rows.filter(r => r[3].includes(`--user-data-dir=${dir}`)).map(r => r[1])); for (let g = true; g;) { g = false; for (const r of rows) if (m.has(r[2]) && !m.has(r[1])) { m.add(r[1]); g = true; } } for (const p of m) try { process.kill(+p, 9); } catch { /* gone */ } };
let kills = 0, low = 0, losses = [];
while (Date.now() < until) {
  const [c, p] = await start();
  const got = await p.evaluate(() => new Promise((ok, no) => { let loss = null; const o = indexedDB.open('d', 1); o.onupgradeneeded = e => { loss = `${e.dataLoss} ${e.dataLossMessage}`; o.result.createObjectStore('s'); }; o.onerror = () => no(o.error); o.onsuccess = () => { window.db = o.result; const r = window.db.transaction('s').objectStore('s').count(); r.onsuccess = () => ok({ rows: r.result, loss }); }; }));
  if (got.rows < low) { losses.push({ kill: kills, expected: low, found: got.rows, loss: got.loss }); if (fs.existsSync(copy)) execFileSync('tar', ['czf', path.join(out, `lost-${kills}.tgz`), '-C', copy, '.']); }
  // The page counts what the database confirmed; the last value read before the kill is a lower bound.
  await p.evaluate(([from, strict]) => { window.n = from; (async () => { for (let i = from; ; i++) { const t = window.db.transaction('s', 'readwrite', strict ? { durability: 'strict' } : undefined); t.objectStore('s').put(new Uint8Array(600 + i % 3000), i); await new Promise(r => { t.oncomplete = r; }); window.n = i + 1; await new Promise(r => setTimeout(r, 3)); } })(); }, [got.rows, strict]);
  await sleep(20 + random() * 150); low = await p.evaluate(() => window.n); await sleep(random() * 12);
  kill(); kills++; await c.close().catch(() => {});
  fs.rmSync(copy, { recursive: true, force: true }); fs.cpSync(path.join(dir, 'Default/IndexedDB'), copy, { recursive: true });
}
server.close(); console.log(JSON.stringify({ mode: strict ? 'strict' : 'relaxed', kills, rows: low, losses })); fs.writeFileSync(path.join(out, 'result.json'), JSON.stringify({ strict, kills, losses })); process.exit(0);
