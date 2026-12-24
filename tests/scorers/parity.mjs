// Evidence for parity.boxes and parity.pixelStates: the native UI against Chromium in every recorded app state.
//
//   npm run build && node native/tools/record-boxes.mjs      what Chromium lays out and shows (fixtures, pictures)
//   node tests/scorers/parity.mjs boxes  [--out file.json]
//   node tests/scorers/parity.mjs pixels [--out file.json] [--only home,share] [--keep] [--diffs dir]
//
// boxes:  elements and text lines that `ihn-ui` places within 0.5 px of Chromium (native/crates/ihn-ui/tests/boxes.rs).
// pixels: what the production renderer of the Android app draws (StreamsTest: Robolectric, HWUI) for the layers that
//   `ihn-ui` paints, against Chromium's screenshot of the same size and density. A pixel differs when its CIE76 ΔE is
//   over 5; a state passes with less than 1 % of such pixels. Nothing is masked. Canvases and network images hold the
//   pixels Chromium had, since a recorded state has no document behind it: they check place, clip and what covers them,
//   not the ink (CanvasTest and the ink tests do). In the updater states the app's own update sheet lies over the page. --keep compares the pictures of the last run without drawing.
// A state without a picture, or whose fixture is not of the current page, counts as different.
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import zlib from 'node:zlib';
import { execFileSync, spawnSync } from 'node:child_process';
import { decodePng, encodePng } from '../v6/parity/compare.mjs';
import { pageCss } from '../../native/tools/page-css.mjs';

const args = process.argv.slice(2), opt = (name, fallback) => { const i = args.indexOf(`--${name}`); return i < 0 ? fallback : args[i + 1]; };
const root = path.resolve(new URL('../..', import.meta.url).pathname), what = args[0];
const fixtures = path.join(root, 'native/crates/ihn-ui/tests/fixtures'), shots = path.join(root, 'test-results/ihn-ui-shots');
const git = (...a) => execFileSync('git', a, { cwd: root, encoding: 'utf8' }).trim();
const run = (cmd, a, cwd, env = {}) => { const r = spawnSync(cmd, a, { cwd: path.join(root, cwd), env: { ...process.env, ...env }, encoding: 'utf8', maxBuffer: 1 << 28 }); return { ok: r.status === 0, text: (r.stdout || '') + (r.stderr || '') }; };
const gunzip = f => zlib.gunzipSync(fs.readFileSync(path.join(fixtures, f)));

const recorded = JSON.parse(fs.readFileSync(path.join(fixtures, 'recorded.json'), 'utf8'));
const stale = pageCss(root) !== gunzip('app.css.gz').toString();
if (stale) console.log(`The fixtures (${recorded.version}) are of another page than index.html: record them again.`);
const SOURCES = ['native/crates/ihn-ui', 'native/Cargo.lock', 'native/tools', 'rust/crates', 'vendor/fonts', 'tests/scorers/parity.mjs', ...(what === 'pixels' ? ['native/android/app/src'] : [])];
const dirty = stale || !!git('status', '--porcelain', '--', ...SOURCES);
const meta = { commit: git('rev-parse', '--short=8', 'HEAD'), date: new Date().toISOString(), dirty };
const states = fs.readdirSync(fixtures).filter(f => f.endsWith('.json.gz') && f !== 'computed.json.gz').map(f => f.slice(0, -8)).sort();
const VIEWS = ['phone-360', 'phone-412', 'tablet-820', 'desktop-1280'];
const views = `${VIEWS.map(v => `${states.filter(s => s.endsWith(`.${v}`)).length} at ${v}`).join(', ')}; page ${recorded.version}, Chromium ${recorded.chromium}`;
const pct = (x, d = 3) => `${(100 * x).toFixed(d)} %`;

let evidence;
if (what === 'boxes') evidence = boxes();
else if (what === 'pixels') evidence = pixels();
else { console.error('parity.mjs boxes|pixels'); process.exit(2); }
const out = path.resolve(opt('out', path.join(root, `test-results/parity-${what}.json`)));
fs.mkdirSync(path.dirname(out), { recursive: true });
fs.writeFileSync(out, JSON.stringify(evidence, null, 1) + '\n');
console.log(`${out}${dirty ? ' (uncommitted or stale: collect.mjs refuses it)' : ''}`);

function boxes() {
  const report = path.join(root, 'test-results/parity-boxes-report.json');
  fs.mkdirSync(path.dirname(report), { recursive: true }); fs.rmSync(report, { force: true });
  const r = run('cargo', ['test', '-p', 'ihn-ui', '--locked', '-j2', '--test', 'boxes', '--', '--nocapture'], 'native', { IHN_REPORT: report, IHN_ONLY: '' });
  if (!fs.existsSync(report)) { console.error(r.text.slice(-4000)); process.exit(1); }
  const d = JSON.parse(fs.readFileSync(report, 'utf8'));
  if (d.states.length !== states.length) throw new Error(`${d.states.length} of ${states.length} states measured`);
  const worst = d.states.filter(s => s.off).sort((a, b) => b.off / b.boxes - a.off / a.boxes);
  for (const s of worst) { console.log(`${s.state}: ${s.off} of ${s.boxes}`); for (const m of s.misses.slice(0, 20)) console.log(`   ${m[0]} ${m[1]}\n      chrome ${m[2]}\n      ours   ${m[3]}`); }
  const value = (d.boxes - d.off) / d.boxes;
  console.log(`${d.boxes - d.off} of ${d.boxes} boxes and text lines within 0.5 px: ${pct(value)}; client, offset and scroll sizes ${d.sizes - d.sizesOff} of ${d.sizes}`);
  return { 'parity.boxes': { value, command: 'node tests/scorers/parity.mjs boxes', ...meta, scope: `${d.boxes} elements and text lines of ${states.length} recorded states (${views}); ${d.off} off${worst.length ? `, in ${worst.slice(0, 5).map(s => `${s.state} (${s.off})`).join(', ')}` : ''}` } };
}

function pixels() {
  const only = (opt('only', '') || '').split(',').filter(Boolean), mine = states.filter(s => !only.length || only.some(o => s.includes(o)));
  const pictures = path.join(root, 'native/android/app/build/parity'), streams = path.join(root, 'native/target/ihn-streams');
  if (!args.includes('--keep')) {
    for (const s of mine) for (const f of [`${streams}/${s}.bin`, `${streams}/${s}.images.bin`, `${streams}/${s}.canvases.bin`, `${pictures}/${s}.png`]) fs.rmSync(f, { force: true });
    const r = run('cargo', ['test', '-p', 'ihn-ui', '--locked', '-j2', '--test', 'paint', 'every_state'], 'native', { IHN_STREAMS: streams, IHN_ONLY: only.join(',') });
    if (!r.ok) { console.error(r.text.slice(-4000)); process.exit(1); }
    if (mine.some(s => s.startsWith('updater-'))) gradle('*UpdaterTest*');
    // In parts: one JVM for all of them would hold the machine for many minutes.
    for (let i = 0; i < mine.length; i += 24) {
      const part = mine.slice(i, i + 24), t = Date.now();
      const g = gradle('*StreamsTest', `-Pihn.states=${part.join(',')}`);
      console.log(`drew ${part.filter(s => fs.existsSync(`${pictures}/${s}.png`)).length} of ${part.length} states in ${Math.round((Date.now() - t) / 1000)} s`);
      if (!g.ok) console.log(g.text.split('\n').filter(l => /FAILED|Error|Exception|failed|^e: /.test(l)).slice(0, 12).join('\n'));
    }
  }
  const rows = mine.map(s => ({ state: s, ...compare(path.join(pictures, `${s}.png`), path.join(shots, `${s}.png`), s) })).sort((a, b) => b.share - a.share);
  const good = rows.filter(r => r.share < 0.01).length, value = good / rows.length;
  console.log(`${'state'.padEnd(52)} ΔE > 5     in text  elsewhere  mean ΔE`);
  for (const r of rows) console.log(`${r.state.padEnd(52)} ${r.why || `${pct(r.share).padStart(9)} ${pct(r.text).padStart(9)} ${pct(r.share - r.text).padStart(9)}  ${r.mean.toFixed(3)}`}`);
  console.log(`${good} of ${rows.length} states under 1 %`);
  const real = rows.filter(r => !r.why), avg = f => real.reduce((a, r) => a + f(r), 0) / Math.max(1, real.length);
  return { 'parity.pixelStates': { value, command: 'node tests/scorers/parity.mjs pixels', ...meta, dirty: dirty || !!only.length, scope: `${good} of ${rows.length} states under 1 % (${views}); CIE76 ΔE, nothing masked, canvases and network images hold Chromium's pixels; ${pct(avg(r => r.share), 2)} of the pixels differ on average, ${pct(avg(r => r.text), 2)} inside text lines; worst ${rows.slice(0, 5).map(r => `${r.state} ${r.why || pct(r.share, 2)}`).join(', ')}` } };
}

function gradle(tests, ...more) { return run('./gradlew', [':app:testDebugUnitTest', '--tests', tests, '-Pihn.rust=false', ...more, '--console=plain', '--info'], 'native/android', { ANDROID_HOME: process.env.ANDROID_HOME || path.join(os.homedir(), 'android-sdk') }); }

/** Share of the pixels with ΔE over 5, and of those inside a text line. */
function compare(ours, chrome, state) {
  if (!fs.existsSync(ours)) return { share: 1, why: 'no picture' };
  if (!fs.existsSync(chrome)) return { share: 1, why: 'no picture of Chromium: run native/tools/record-boxes.mjs' };
  const a = decodePng(fs.readFileSync(ours)), b = decodePng(fs.readFileSync(chrome));
  if (a.width !== b.width || a.height !== b.height) return { share: 1, why: `${a.width}×${a.height}, not ${b.width}×${b.height}` };
  const fx = JSON.parse(gunzip(`${state}.json.gz`)), dpr = fx.vp[2], n = a.width * a.height, lines = new Uint8Array(n);
  for (const [, , rects] of fx.texts) for (const [x, y, w, h] of rects) {
    const x0 = Math.max(0, Math.floor(x * dpr) - 1), x1 = Math.min(a.width, Math.ceil((x + w) * dpr) + 1);
    for (let j = Math.max(0, Math.floor(y * dpr)); j < Math.min(a.height, Math.ceil((y + h) * dpr)); j++) if (x1 > x0) lines.fill(1, j * a.width + x0, j * a.width + x1);
  }
  let far = 0, text = 0, sum = 0;
  const p = a.data, q = b.data, marks = opt('diffs') && Buffer.alloc(n * 4, 255);
  for (let i = 0, k = 0; i < n; i++, k += 4) {
    const same = p[k] === q[k] && p[k + 1] === q[k + 1] && p[k + 2] === q[k + 2], d = same ? 0 : deltaE(p, q, k);
    sum += d;
    if (d > 5) { far++; if (lines[i]) text++; }
    if (marks) { const g = 200 + (p[k + 1] >> 3); marks[k] = d > 5 ? 255 : g; marks[k + 1] = marks[k + 2] = d > 5 ? 0 : g; }
  }
  if (marks) { fs.mkdirSync(opt('diffs'), { recursive: true }); fs.writeFileSync(path.join(opt('diffs'), `${state}.png`), encodePng({ width: a.width, height: a.height, data: marks })); }
  return { share: far / n, text: text / n, mean: sum / n };
}
function deltaE(p, q, k) {
  const A = lab(p[k], p[k + 1], p[k + 2]), l = A[0], a = A[1], b = A[2], B = lab(q[k], q[k + 1], q[k + 2]);
  return Math.hypot(l - B[0], a - B[1], b - B[2]);
}
/** sRGB to CIELAB (D65). */
function lab(r, g, b) {
  lab.linear ||= Float64Array.from({ length: 256 }, (_, v) => (v /= 255) <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4);
  const R = lab.linear[r], G = lab.linear[g], B = lab.linear[b], f = t => t > 216 / 24389 ? Math.cbrt(t) : (24389 / 27 * t + 16) / 116;
  const x = f((0.4124564 * R + 0.3575761 * G + 0.1804375 * B) / 0.95047), y = f(0.2126729 * R + 0.7151522 * G + 0.072175 * B), z = f((0.0193339 * R + 0.119192 * G + 0.9503041 * B) / 1.08883);
  return [116 * y - 16, 500 * (x - y), 200 * (y - z)];
}
