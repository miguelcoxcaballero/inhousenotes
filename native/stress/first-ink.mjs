// Each trial gets a new process, SQLite store, Drive file and synthetic
// account. Dual-editor trials also get a fresh Chromium context. Alternate the
// order so neither first touch nor the delayed control always goes first.
import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('../../', import.meta.url));
const git = (...args) => execFileSync('git', args, { cwd: root, encoding: 'utf8' }).trim();
const commit = git('rev-parse', 'HEAD');
const dirty = !!process.env.IHN_TEST_BUILD || !!git('status', '--porcelain', '--', 'native', 'rust', 'host', 'tests/v6', 'index.html');
const rounds = Number(process.argv[2] || 12);
assert.ok(Number.isInteger(rounds) && rounds >= 1 && rounds <= 100);
assert.ok(process.argv[3] === undefined || process.argv[3] === '--native');
const mode = process.argv[3] === '--native' ? '--first-native' : '--first-ink';
const date = new Date().toISOString();
const trials = [];

function run(wait) {
  const result = spawnSync(process.execPath, [path.join(root, 'native/stress/cross.mjs'), mode], {
    cwd: root, encoding: 'utf8', env: { ...process.env, IHN_STRESS_DEBUG: '1',
      IHN_PEN_WAIT_MS: String(wait), IHN_PEN_LAYOUT: '0' }
  });
  const lines = result.stderr.split('\n');
  const get = prefix => {
    const line = lines.find(s => s.startsWith(prefix));
    assert.ok(line, 'missing ' + prefix + ' diagnostics');
    return JSON.parse(line.slice(prefix.length));
  };
  if (result.error) throw result.error;
  const accepted = result.status === 0;
  if (accepted) {
    const report = JSON.parse(result.stdout);
    assert.equal(report.commit, commit);
    assert.equal(report.variant, mode);
    assert.equal(report.waitMs, wait);
    assert.equal(report.layoutProbe, false);
  } else {
    // Infrastructure failures, browser errors and timeouts are not lost strokes.
    assert.equal(result.status, 1);
    assert.match(result.stderr, /native editor did not accept pen stroke 1\b/);
    const later = get('later ');
    assert.equal(later.live, 2);
    assert.equal(later.pen.strokes, 0);
  }
  const observation = get(accepted ? 'accepted ' : 'after pen ');
  const { consumed, downSurface, input, pen } = observation;
  assert.equal(consumed.length, 14);
  assert.equal(pen.strokes, Number(accepted));
  assert.equal(input.tool, 'pen');
  const [x,y,w,h] = downSurface.canvas;
  assert.ok(x <= 170 && x + w > 261 && y <= 333 && y + h > 347, 'pen trajectory misses the canvas');
  return { wait, ...downSurface, downConsumed: !!consumed[0], events: input.events, accepted };
}

for (let i = 0; i < rounds; ++i) {
  for (const wait of i % 2 ? [450, 0] : [0, 450]) {
    const trial = run(wait);
    trials.push(trial);
    console.error('attempt', i + 1, 'wait', wait, 'fade', trial.fade, 'accepted', trial.accepted);
  }
}
assert.equal(git('rev-parse', 'HEAD'), commit);
const missed = trials.filter(t => !t.accepted);
console.log(JSON.stringify({ [mode === '--first-native' ? 'stress.nativeFirstInkLosses' : 'stress.firstInkLosses']: {
  value: missed.length, date, commit, dirty, command: 'npm run build && node native/stress/first-ink.mjs ' + rounds + (mode === '--first-native' ? ' --native' : ''),
  scope: 'Rust Android pointer ABI on Linux. New session and first active page, 150 ms mock delay, synthetic data only. No Android hardware timing.',
  details: { mode, rounds, missedImmediately: missed.filter(t => !t.wait).length,
    missedAfterDelay: missed.filter(t => t.wait).length, missedDuringFade: missed.filter(t => t.fade).length,
    acceptedDuringFade: trials.filter(t => t.fade && t.accepted).length, trials }
} }, null, 2));
if (missed.length) process.exitCode = 1;
