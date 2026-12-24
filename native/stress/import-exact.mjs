// Produce reproducible evidence for the byte-for-byte import scorer. All
// profiles are synthetic and temporary. No profile contents appear in JSON.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import fs from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright';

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
  '--test', 'chromium', '--', '--ignored', '--nocapture', '--exact', 'offline_notes_match_web_host'];
const output = run('cargo', ...args);
assert.match(output, /^test result: ok\. 1 passed; 0 failed; 0 ignored;/m);
const counts = { 'https://localhost': [], 'https://inhousenotes.com': [] };
for (const [, origin, size] of output.matchAll(/^(https:\/\/\S+) matched all (\d+) bytes$/gm)) {
  assert.ok(Object.hasOwn(counts, origin));
  counts[origin].push(Number(size));
}
for (const matches of Object.values(counts)) {
  assert.equal(matches.length, 3, 'expected normal, pending scope and Default directory comparisons');
  assert.ok(matches[0] > 0 && matches.every(n => n === matches[0]), 'byte counts differ');
}
assert.equal(git('rev-parse', 'HEAD'), commit);
assert.equal(dirty(), false);
console.log(JSON.stringify({ 'native.importExact': {
  value: true, command: 'npm run build && node native/stress/import-exact.mjs', date, commit, dirty: false,
  scope: 'Synthetic persistent Chromium profiles on both app origins. Web-host serialization vs Rust, ' +
    'including offline edits, store schema, LevelDB tables, pending scope recovery and external blobs. ' +
    'Checks source bytes and metadata. No real account or physical tablet.',
  details: { test: 'cargo ' + args.join(' '), browser: version, bytesPerComparison: counts }
} }, null, 2));
