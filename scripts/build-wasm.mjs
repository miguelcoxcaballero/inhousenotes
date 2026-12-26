// `npm run build`: the reproducible v6 build (ARCHITECTURE §14.1). Compiles rust/ to wasm, checks the ABI, the
// import allowlist, the exact-maths gate and the size budgets, and writes the generated files to build/:
//   build/wasm/ihn.wasm + ihn-2.wasm, build/wasm/ihn-test.wasm + ihn-test-2.wasm (e2e), build/offline-assets.js,
//   build/host/main.js, build/native-assets.json, build/index.html
// 6.2: each wasm is split in two (scripts/split-wasm.mjs): what boots the app and shows Home, and the rest.
// IHN_SPLIT_PROFILE=1 writes an unsplit, instrumented ihn-test.wasm instead (scripts/profile-wasm-split.mjs).
// Nothing generated is committed on the v6 branch; `tests/v6/server.mjs --overlay build` serves build/ over the tree.
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync } from 'node:fs';
import { mkdir, readFile, rm, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { gzipSync } from 'node:zlib';
import { build as bundle } from 'esbuild';
import { hostAssets } from './host-assets.mjs';
import { instrument, split } from './split-wasm.mjs';

const root = fileURLToPath(new URL('../', import.meta.url)).replace(/[\\/]$/, '');
const out = join(root, 'build');
const IMPORTS = ['host_flush', 'host_rect', 'host_metric', 'host_now', 'host_time', 'host_random', 'host_ls', 'host_intl', 'host_log'];
const EXPORTS = ['memory', 'ihn_abi', 'ihn_alloc', 'ihn_free', 'ihn_init', 'ihn_event', 'ihn_frame', 'ihn_out_ptr', 'ihn_out_len', 'ihn_out_reset', 'ihn_worker'];
// W6.2s/W6.2t/W6.2z/W6.2y/W6.2x (docs/v6/NOTES-W6.2s.md, …, NOTES-W6.2x.md): the design budget (480 KB / 160 KB
// gzip / 100 KB JS) is not reachable without dropping features or splitting the module; these are the measured
// production sizes after W6.2x (wasm 1,340,739 / 597,941 bytes gzip -9, first-party JS 121,316 bytes) plus 5 %,
// rounded up to the byte. Any growth beyond that fails the build. ihn-test.wasm is not budgeted.
// 6.2: `wasm` is the first part of ihn.wasm (what boots the app and shows Home), `wasm2` the second one, fetched
// after boot: measured at 6.2.0 (571,242 / 260,990 and 818,156 / 365,833 bytes gzip -9) plus 5 %.
// The PDF engine (ihn-pdf) moved into `wasm2`: it replaces pdf-lib (525,099 / 206,660 bytes gzip -9), and pdf.js
// (1,407,216 / 378,955) is only loaded to draw a PDF page. 6.3.0 measured:
// 639,267 / 287,504 and 1,056,562 / 470,817 bytes gzip -9, plus 5 %.
// 6.4.0: the companion: its handwriting alphabet and instructions are data, which all live in `wasm` (+5 KB gzip); its
// code is in `wasm2`, fetched after boot (+59 KB, +20 KB gzip).
// 6.4.1: mathematical signs of the alphabet and the names of the LaTeX commands (+8 KB, +4 KB gzip of data).
// 6.6.0: talking to the companion, its panel, and Google Drive for it (+17 KB, +7 KB gzip in `wasm2`).
// 6.7.0: drawings with values and covers in the companion (their texts for the model are data, which stays in `wasm`).
// 6.8.0: a file of Drive beside the notebook, with notes over its pages (+15 KB in the second module).
// 6.10.0: edits that were not sent have a second copy, which the boot reads (doc/unsent.rs, +10 KB).
// 6.11.0: whole pages of the notebook for the companion, its full memory and the place it leaves free (+8 KB, +3.6 KB gzip).
// Also drafts, orders without the model, the general memory, zoom beside and the last view (+10 KB, and +24 KB in `wasm2`).
// 6.12.0: longer answers, a cut one asked again, the companion looks at its drafts (+1 KB, second part +7 KB).
// 6.13.0: the companion measures the page, sees parts of it from near and writes in exact places (+4.6 KB, second part +11 KB).
// 6.14.0: the answer is written while it arrives; the companion keeps notes and the files of each notebook, and offers
// the statement of an exercise (+5 KB, of which 2 KB are its instructions; second part +13 KB).
// 6.15.0: their own handwriting in the companion (+3 KB and +33 KB gzipped): reads their notebooks, cuts the letters, writes with them.
// 6.16.0: their own pen on the file beside the notebook (second part +3 KB, +1.3 KB gzip).
// 6.17.0: an export takes the ink of unchanged pages from the one before (+4 KB, +2 KB gzip).
// 6.18.0: the companion's connection is kept in the person's Google account (+0.2 KB, second part +4 KB, +2 KB gzip).
// 6.19.0: the statement of an exercise from its number alone (+0.9 KB, second part +1 KB).
// 6.20.0: their words about a selection and the view (+15 KB of texts and lists), rules of the paper, their letter made
// tidy and learnt by itself (second part +55 KB).
// 6.22.0: hearing them, choosing who answers (+5 kB in ihn-2).
// 6.21.0: how they write is measured, and half letters are told from whole ones (+3.5 KB, second part +5.7 KB).
// 6.25.0: colours, corrections, parts of an answer that stay (+2.5 KB, second part +10 KB).
// 6.25.3: formulas typed as text are read (second part +13 KB).
const LIMITS = { wasm: 775000, wasmGzip: 349000, wasm2: 1508000, wasm2Gzip: 679500, js: 127382 };

function run(command, args, env = {}) {
  const result = spawnSync(command, args, { cwd: root, stdio: 'inherit', env: { ...process.env, ...env, CARGO_TARGET_DIR: join(root, 'rust/target') } }); // where `linked` reads it, whatever the caller set
  if (result.error) throw result.error;
  if (result.status) process.exit(result.status);
}
const node = (script, ...args) => run(process.execPath, [join('scripts', script), ...args]);
const sha256 = bytes => createHash('sha256').update(bytes).digest('hex');

node('gen-ui-ids.mjs', '--check');
node('check-math.mjs');

// Paths never reach the binary: the workspace has no dependencies, and both prefixes are remapped anyway.
const cargoHome = process.env.CARGO_HOME || join(process.env.HOME || process.env.USERPROFILE || '', '.cargo');
const linked = join(root, 'rust/target/wasm32-unknown-unknown/release/ihn.wasm');
// W6.2s: binaryen's wasm-opt -Os (npm devDependency, pinned) removes what LLVM leaves behind: -12 % raw, which is
// also compile time. Without node_modules/binaryen (a checkout that shares an older node_modules) the unoptimised
// binary is used and the sizes are only reported; CI (`npm ci`) always has it.
// Exactly the features rustc 1.90 enables for wasm32-unknown-unknown (its `target_features` section, which `strip`
// removes), so wasm-opt validates the input and never emits anything newer.
// W6.2z: `--low-memory-unused` lets wasm-opt fold small constant address offsets into the load/store `offset`
// immediates. Its assumption (nothing reads or writes the first 1 KiB of memory) holds for rustc's wasm32 layout: the
// stack comes first and grows down from 1 MiB, statics start at 1 MiB, the heap after them, so addresses below 1024
// are only touched by a stack within 1 KiB of overflowing (measured: -37 KB raw, -9 KB gzip). Then
// `--merge-similar-functions` (functions that differ only in constants share one body) and a second `-Os` round
// over the result (-7 KB raw, -3 KB gzip; `--converge` would give -0.1 KB more for 40 s per variant).
// W6.2y: `--reorder-functions-by-name` then sorts the function bodies by their (mangled) symbol name, which puts the
// functions of one module next to each other, so gzip finds their repeated instruction sequences inside its 32 KiB
// window (measured: +6.6 KB raw from longer call indices, -12.3 KB gzip). Only the order of the bodies and the
// indices that refer to them change; exports, imports and the table keep their meaning. The names come from the
// linker's name section, kept for this step (`CARGO_PROFILE_RELEASE_STRIP=debuginfo` below) and removed with the
// producers and target-features sections afterwards, so the output has exactly the sections it had before.
// W6.2y: `-ocimfs 20` (`--one-caller-inline-max-function-size`, an option of the inlining passes inside both `-Os`
// rounds): binaryen inlines a function that has a single caller only up to 20 instructions instead of at any size.
// LLVM already inlined what it found worth it; the large single-caller bodies binaryen inlined on top grew the code
// and moved it away from its own module's functions (measured on the name-ordered output: -6.0 KB raw, -5.4 KB
// gzip; 10-30 all give the same, 50 and above lose most of it). Tiny bodies are still inlined.
// `-aimfs 4` (`--always-inline-max-function-size`, default 2): bodies of up to 4 instructions (field getters, small
// wrappers) are inlined at every call site; the call sequence they replace is about as long (measured: -0.4 KB raw,
// -0.4 KB gzip; 5 and above grow the code).
const WASM_OPT = ['-ocimfs', '20', '-aimfs', '4', '-Os', '--low-memory-unused', '--merge-similar-functions', '-Os', '--reorder-functions-by-name'];
// The names stay through the split (the profile lists functions by name) and are removed afterwards.
const STRIP = ['--strip-debug', '--strip-producers', '--strip-target-features'];
// Functions that stay in the first module (one name per line; produced by scripts/profile-wasm-split.mjs).
const KEEP = join(root, 'scripts/wasm-split-keep.txt');
const PROFILE = process.env.IHN_SPLIT_PROFILE === '1';
const WASM_FEATURES = ['bulk-memory', 'bulk-memory-opt', 'call-indirect-overlong', 'multivalue', 'mutable-globals', 'nontrapping-float-to-int', 'reference-types', 'sign-ext'];
const wasmOpt = join(root, 'node_modules/binaryen/bin/wasm-opt');
const optimised = existsSync(wasmOpt);
if (!optimised && process.env.CI) throw new Error('node_modules/binaryen is missing: run npm ci');
if (!optimised) console.warn('node_modules/binaryen is missing: wasm-opt skipped, size budgets reported only');

// Builds, optimises and checks one variant. W6.2t: two variants from the same sources:
// - `wasm/ihn.wasm` (production): no test API;
// - `wasm/ihn-test.wasm` (`--features testapi`): the same crates plus `testapi::dispatch` and every module's
//   `test_cmd` in the module table. host/main.js loads it only with `?e2e=1` on localhost (e2e, parity, perf).
async function build(features) {
  run(process.env.CARGO || 'cargo', ['build', '--manifest-path', 'rust/Cargo.toml', '-p', 'ihn-wasm', '--release',
    '--target', 'wasm32-unknown-unknown', '--locked', ...features, ...(process.env.IHN_CARGO_JOBS ? ['-j', process.env.IHN_CARGO_JOBS] : [])],
    // W6.2y: the symbol names stay in the linked binary for wasm-opt's `--reorder-functions-by-name` (see WASM_OPT).
    { RUSTFLAGS: `--remap-path-prefix=${cargoHome}=/cargo --remap-path-prefix=${root}=.`, CARGO_PROFILE_RELEASE_STRIP: optimised ? 'debuginfo' : 'true' });
  if (!optimised) throw new Error('the split build needs node_modules/binaryen (npm ci)');
  // `-g` keeps the name section (wasm-opt drops it otherwise): the split profile names functions.
  run(process.execPath, [wasmOpt, ...WASM_OPT, '-g', ...WASM_FEATURES.map(f => `--enable-${f}`), linked, '-o', `${linked}.opt`]);
  const named = await readFile(`${linked}.opt`);
  const strip = async (bytes, name) => {
    const path = `${linked}.${name}`;
    await writeFile(path, bytes);
    // After the module boundary is fixed, the shell has many near-identical
    // forwarding stubs. Share their bodies and optimize the resulting calls.
    // Keep the profiling binary intact so its marks still identify each path.
    const finalPass = name === 'profile' ? [] : [
      '-ocimfs', '20', '-aimfs', '4', '--low-memory-unused',
      ...(name === 'first' ? ['--merge-similar-functions', '-Os'] : ['-Oz', '-Oz'])
    ];
    run(process.execPath, [wasmOpt, ...finalPass, ...STRIP, ...WASM_FEATURES.map(f => `--enable-${f}`), path, '-o', `${path}.out`]);
    return readFile(`${path}.out`);
  };
  if (PROFILE) {
    const { bytes, names } = instrument(named);
    return { first: await strip(bytes, 'profile'), second: null, names };
  }
  const keep = new Set(existsSync(KEEP) ? (await readFile(KEEP, 'utf8')).split('\n').map(line => line.trim()).filter(line => line && !line.startsWith('#')) : []);
  const parts = split(named, keep);
  const first = await strip(parts.first, 'first'), second = await strip(parts.second, 'second');
  console.log(`split${features.length ? ' (test)' : ''}: ${parts.kept} functions in the first module, ${parts.moved} in the second`);

  // Each part imports only ABI functions (the second one also the first one's exports, module `p`), and together
  // they import exactly the ABI allowlist plus `host_split`.
  const secondModule = await WebAssembly.compile(second);
  const own = WebAssembly.Module.imports(await WebAssembly.compile(first)).map(entry => `${entry.module}.${entry.name}:${entry.kind}`);
  const theirs = WebAssembly.Module.imports(secondModule).filter(entry => entry.module !== 'p').map(entry => `${entry.module}.${entry.name}:${entry.kind}`);
  const allowed = [...IMPORTS, 'host_split'].map(name => `env.${name}:function`).sort();
  const found = [...new Set([...own, ...theirs])].sort();
  if (found.join() !== allowed.join() || theirs.includes('env.host_split:function')) {
    throw new Error(`Wasm imports differ from the ABI allowlist:\n  found   ${found.join(' ')}\n  allowed ${allowed.join(' ')}`);
  }
  const module = await WebAssembly.compile(first);
  const exported = WebAssembly.Module.exports(module).map(entry => entry.name);
  const missing = EXPORTS.filter(name => !exported.includes(name));
  if (missing.length) throw new Error(`Wasm exports missing: ${missing.join(', ')}`);
  const stubs = Object.fromEntries(IMPORTS.map(name => [name, () => 0]));
  let instance;
  stubs.host_split = () => new WebAssembly.Instance(secondModule, { env: stubs, p: instance.exports });
  instance = await WebAssembly.instantiate(module, { env: stubs });
  if (instance.exports.ihn_abi() !== 6) throw new Error(`ABI mismatch: ihn_abi() = ${instance.exports.ihn_abi()}`);
  // The two parts fit together: the second one instantiates against the first and fills the table.
  stubs.host_split();
  return { first, second };
}

const test = await build(['--features', 'testapi']);
const prod = await build([]);
const wasm = prod.first;
if (PROFILE) prod.second = new Uint8Array(0);

const gzip = gzipSync(wasm, { level: 9 }).length;
const gzip2 = gzipSync(prod.second, { level: 9 }).length;
// 6.26.0: arrows from what they wrote to what is said about it, one answer for a question, sign-in that waits (+3 kB).
// 6.27.0: what is printed is told from the rules, and an answer is one block inside the frame (+13 kB).
// IHN_SIZE_REPORT_ONLY=1 (local test builds only, never CI): the budgets are reported instead of enforced (W3.1);
// the same applies when wasm-opt was skipped.
const sizeError = message => { if (process.env.IHN_SIZE_REPORT_ONLY === '1' || !optimised) console.warn(`SIZE BUDGET EXCEEDED (reported only): ${message}`); else throw new Error(message); };
if (!PROFILE && wasm.length > LIMITS.wasm) sizeError(`ihn.wasm is ${wasm.length} bytes (limit ${LIMITS.wasm})`);
if (!PROFILE && gzip > LIMITS.wasmGzip) sizeError(`ihn.wasm is ${gzip} bytes gzipped (limit ${LIMITS.wasmGzip})`);
if (!PROFILE && prod.second.length > LIMITS.wasm2) sizeError(`ihn-2.wasm is ${prod.second.length} bytes (limit ${LIMITS.wasm2})`);
if (!PROFILE && gzip2 > LIMITS.wasm2Gzip) sizeError(`ihn-2.wasm is ${gzip2} bytes gzipped (limit ${LIMITS.wasm2Gzip})`);

// Measure exactly the JavaScript shipped in the offline shell, plus the service worker.
await rm(out, { recursive: true, force: true });
await mkdir(join(out, 'wasm'), { recursive: true });
const entry = 'host/main.js';
await bundle({
  absWorkingDir: root,
  entryPoints: ['host/entry.js'],
  outfile: join(out, entry),
  format: 'esm',
  bundle: true,
  minify: true,
  target: 'es2020',
  banner: { js: '// Generated from host/entry.js by npm run build.' }
});
const scripts = ['boot.js', 'service-worker.js', ...hostAssets];
let jsBytes = 0;
for (const script of scripts) jsBytes += (await readFile(join(script === entry ? out : root, script))).length;
if (jsBytes > LIMITS.js) sizeError(`First-party JS is ${jsBytes} bytes (limit ${LIMITS.js})`);

await writeFile(join(out, 'wasm/ihn.wasm'), wasm);
await writeFile(join(out, 'wasm/ihn-2.wasm'), prod.second); // empty in a profiling build (not split)
await writeFile(join(out, 'wasm/ihn-test.wasm'), test.first);
if (test.second) await writeFile(join(out, 'wasm/ihn-test-2.wasm'), test.second);
if (test.names) await writeFile(join(out, 'split-names.json'), JSON.stringify(test.names));
if (prod.names) await writeFile(join(out, 'split-names-prod.json'), JSON.stringify(prod.names));
node('build-offline-assets.mjs', '--out', 'build');
node('build-native-assets.mjs', '--out', 'build');

console.log(`ihn.wasm: ${wasm.length} bytes (${gzip} gzip -9) + ihn-2.wasm: ${prod.second.length} bytes (${gzip2} gzip -9), first-party JS: ${jsBytes} bytes in ${scripts.length} files`);
console.log(`ihn-test.wasm (e2e only, not budgeted): ${test.first.length} bytes (${gzipSync(test.first, { level: 9 }).length} gzip -9)${PROFILE ? ' — instrumented for the split profile' : ''}`);
for (const file of [entry, 'wasm/ihn.wasm', 'wasm/ihn-2.wasm', 'wasm/ihn-test.wasm', ...(test.second ? ['wasm/ihn-test-2.wasm'] : []), 'offline-assets.js', 'native-assets.json', 'index.html', 'sync.html']) {
  if (!existsSync(join(out, file))) throw new Error(`build/${file} was not written`);
  console.log(`${sha256(await readFile(join(out, file)))}  build/${file}`);
}
