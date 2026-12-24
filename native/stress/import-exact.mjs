// Produce reproducible evidence for the byte-for-byte import scorer. All
// profiles are synthetic and temporary. No profile contents appear in JSON.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import fs from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright';

const sqlite = process.argv[2] === '--sqlite';
assert.ok(process.argv.length === 2 || sqlite && process.argv.length === 3, 'expected [--sqlite]');
const layouts = sqlite ? ['regular', 'flat', 'uncommitted transaction']
  : ['regular', 'flat', 'uncommitted transaction', 'Default directory'];
const root = fileURLToPath(new URL('../../', import.meta.url));
const run = (binary, ...args) => execFileSync(binary, args, {
  cwd: root, encoding: 'utf8', stdio: ['ignore', 'pipe', 'inherit'], timeout: 900_000
}).trim();
const git = (...args) => run('git', ...args);
const date = new Date().toISOString();
const commit = git('rev-parse', 'HEAD');
const dirty = () => !!git('status', '--porcelain', '--', 'native', 'rust', 'host', 'tests/v6', 'index.html');
assert.equal(dirty(), false, 'use a clean checkout');
assert.ok(!process.env.IHN_TEST_BUILD, 'use the local npm run build output');
await fs.access(root + 'build/wasm/ihn-test.wasm');
const version = run(process.env.IHN_CHROMIUM || chromium.executablePath(), '--version');
const args = ['test', '--manifest-path', 'native/Cargo.toml', '--locked', '-p', 'ihn-legacy',
  '--test', 'chromium', '--', '--ignored', '--nocapture', '--exact',
  sqlite ? 'sqlite_notes_match_web_host' : 'offline_notes_match_web_host'];
const output = run('cargo', ...args);
assert.match(output, /^test result: ok\. 1 passed; 0 failed; 0 ignored;/m);
const counts = { 'https://localhost': [], 'https://inhousenotes.com': [] };
for (const [, origin, size] of output.matchAll(/^(https:\/\/\S+) matched all (\d+) bytes$/gm)) {
  assert.ok(Object.hasOwn(counts, origin));
  counts[origin].push(Number(size));
}
for (const matches of Object.values(counts)) {
  assert.equal(matches.length, layouts.length, 'expected comparisons for ' + layouts.join(', '));
  assert.ok(matches[0] > 0 && matches.every(n => n === matches[0]), 'byte counts differ');
}
assert.equal(git('rev-parse', 'HEAD'), commit);
assert.equal(dirty(), false);
console.log(JSON.stringify({ [sqlite ? 'stress.sqliteImportExact' : 'native.importExact']: {
  value: true, command: 'npm run build && node native/stress/import-exact.mjs' + (sqlite ? ' --sqlite' : ''), date, commit, dirty: false,
  scope: 'Synthetic persistent Chromium profiles on both app origins. Web-host serialization vs Rust, ' +
    'including offline edits, flat and nested layouts, store schema, ' +
    (sqlite ? 'opt-in SQLite, WAL recovery and embedded blobs. Decoder only. '
      : 'LevelDB tables, pending scope recovery and external blobs. ') +
    'Checks source bytes and metadata. No real account or physical tablet.',
  details: { layouts, test: 'cargo ' + args.join(' '), browser: version, bytesPerComparison: counts }
} }, null, 2));
