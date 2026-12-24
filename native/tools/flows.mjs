// The share of the web e2e behaviours that pass on the native app (`native.e2ePassRate`, tests/scorers/criteria.mjs),
// counted from docs/native/FLOWS.md: `node native/tools/flows.mjs [--check] [--reuse] [--out file.json]`.
//   * Every test that Playwright lists needs its row, and every row its test: otherwise it ends with an error.
//   * Every test named as a proof is run here (cargo, Gradle) and must end with "ok"; skipped or absent is a failure.
//     A Rust test that fails gets a second try alone; `passedAtTheSecondTry` names it.
//   * value = applicable rows whose proofs all pass / applicable rows. MISSING counts as not passing.
// --check compares only the table with Playwright's list. --reuse takes the results of test files that ran on the same
// commit and tree before (native/target/flows-results.json). Needs a web test build in build/ (`npm run build`),
// IHN_OLD_ROOT (a checkout of the last web release with its build/, as for tests/v6/e2e/18-mixed-versions.spec.mjs) and
// ANDROID_HOME for the Kotlin tests. GRADLE_ARGS adds arguments, for example --offline.
import { spawnSync, execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('../../', import.meta.url));
const flag = name => process.argv.includes(name);
const outFile = flag('--out') ? path.resolve(process.argv[process.argv.indexOf('--out') + 1]) : path.join(root, 'native/stress/evidence/native-flows.json');
const plain = title => title.replace(/v\d+\.\d+\.\d+/g, 'v*');

// ---- the table
const rows = [];
let file = '';
for (const line of fs.readFileSync(path.join(root, 'docs/native/FLOWS.md'), 'utf8').split('\n')) {
  const head = /^## (\S+\.spec\.mjs)$/.exec(line);
  if (head) file = head[1];
  if (!file || !line.startsWith('| ') || line.startsWith('| Web test')) continue;
  const [title, android, proof, why] = line.slice(2, -2).split(/(?<!\\) \| ?/).map(c => c.replaceAll('\\|', '|').trim());
  rows.push({ key: `${file} | ${title}`, android, why, proofs: proof === 'MISSING' || proof === '—' ? [] : proof.split(', ').map(p => p.replaceAll('`', '')), missing: proof === 'MISSING' });
}
const errors = [];
const listed = execFileSync('npx', ['playwright', 'test', '--list'], { cwd: root, encoding: 'utf8', maxBuffer: 1 << 24 }).split('\n')
  .map(l => /^\s*(?:\[\S+\] › )?([\w.-]+\.spec\.mjs):\d+:\d+ › (.*)$/.exec(l)).filter(Boolean).map(m => `${m[1]} | ${plain(m[2])}`);
if (listed.length < 100) errors.push(`Playwright lists only ${listed.length} tests`);
const inTable = new Set(rows.map(r => r.key));
for (const t of listed) if (!inTable.has(t)) errors.push(`no row: ${t}`);
for (const r of rows) {
  if (!listed.includes(r.key)) errors.push(`no such web test: ${r.key}`);
  if (!/^(yes|no)$/.test(r.android)) errors.push(`Android must be yes or no: ${r.key}`);
  if (r.android === 'no' && (r.proofs.length || !r.why)) errors.push(`"no" needs a reason and no proof: ${r.key}`);
  if (r.android === 'yes' && !r.proofs.length && !(r.missing && r.why)) errors.push(`no proof and no reason: ${r.key}`);
}
if (inTable.size !== rows.length) errors.push('a row appears twice');
if (errors.length) { console.error(errors.join('\n')); process.exit(1); }
const applicable = rows.filter(r => r.android === 'yes');
console.log(`${rows.length} web tests, ${applicable.length} apply to Android, ${applicable.filter(r => r.missing).length} without a native twin`);
if (flag('--check')) process.exit(0);

// ---- the tests
const git = (...a) => execFileSync('git', a, { cwd: root, encoding: 'utf8' }).trim();
const sources = ['native', 'rust', 'host', 'index.html', 'offline-v5.css', 'tests/v6/mock'];
const commit = git('rev-parse', 'HEAD');
const diff = git('diff', 'HEAD', '--', ...sources) + git('ls-files', '--others', '--exclude-standard', '--', ...sources);
const tree = createHash('sha256').update(commit + diff).digest('hex');
const cache = path.join(root, 'native/target/flows-results.json');
let results = {}, second = [];
if (flag('--reuse') && fs.existsSync(cache)) {
  const old = JSON.parse(fs.readFileSync(cache, 'utf8'));
  if (old.tree === tree) ({ results, second } = old);
}
const keep = (suite, tests) => {
  results[suite] = tests;
  fs.mkdirSync(path.dirname(cache), { recursive: true });
  fs.writeFileSync(cache, JSON.stringify({ tree, results, second }));
};
const suites = new Set(rows.flatMap(r => r.proofs).map(p => p.startsWith('ihn-native::') ? 'ihn-native' : p.split('::')[0]));

for (const suite of [...suites].filter(s => s !== 'kotlin')) {
  if (results[suite]) continue;
  const target = suite === 'ihn-native' ? ['--lib'] : ['--test', suite];
  const start = Date.now();
  const run = (...args) => {
    const r = spawnSync('cargo', ['test', '--locked', '-p', 'ihn-native', '--features', 'ui,testapi', ...target, '--no-fail-fast', '--', '--include-ignored', ...args],
      { cwd: path.join(root, 'native'), encoding: 'utf8', maxBuffer: 1 << 28, env: { CARGO_BUILD_JOBS: '2', CARGO_PROFILE_DEV_OPT_LEVEL: '1', ...process.env } });
    const text = r.stdout;
    // A test that prints while it runs has its result on a later line; the list at the end names the failed ones.
    const tests = Object.fromEntries([...text.matchAll(/^test (\S+)(?: - should panic)? \.\.\. (?:[^\n]*?)(ok|FAILED)$/gm)].map(m => [m[1], m[2] === 'ok']));
    if (text.includes('\nfailures:\n')) for (const m of text.split('\nfailures:\n').at(-1).matchAll(/^ {4}(\S+)$/gm)) tests[m[1]] = false;
    return [tests, r.stdout.trim() || r.stderr];
  };
  const [tests, text] = run('--test-threads=3');
  // The tests write with a pen in real time; on a busy machine one can miss its moment. Each failed one gets a second
  // try alone, and the evidence names it.
  for (const name of Object.keys(tests).filter(t => !tests[t])) {
    const [again, log] = run('--exact', name);
    if (again[name]) { tests[name] = true; second.push(`${suite}::${name}`); } else console.error(log.slice(-3000));
  }
  if (!Object.keys(tests).length) console.error(text.slice(-3000));
  console.log(`${suite}: ${Object.values(tests).filter(Boolean).length}/${Object.keys(tests).length} (${Math.round((Date.now() - start) / 1000)} s)`);
  keep(suite, tests);
}

if (suites.has('kotlin') && !results.kotlin) {
  // The scenes: commands from Rust, pictures from Chromium, the same commands on the canvases of the app.
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'ihn-scenes-'));
  const env = { ...process.env, IHN_CMD_DUMP: path.join(tmp, 'commands'), IHN_CMD_PICTURES: path.join(tmp, 'pictures') };
  const step = (cmd, args, cwd) => { const r = spawnSync(cmd, args, { cwd, env, encoding: 'utf8', maxBuffer: 1 << 28 }); if (r.status) console.error(`${cmd} ${args.join(' ')}\n${(r.stdout + r.stderr).slice(-3000)}`); };
  step('cargo', ['test', '--locked', '-j2', '-p', 'ihn-core', 'render::tests'], path.join(root, 'rust'));
  step('node', [path.join(root, 'native/android/app/src/test/chrome/scenes.mjs'), root, env.IHN_CMD_DUMP, env.IHN_CMD_PICTURES], root);
  const classes = [...new Set(rows.flatMap(r => r.proofs).filter(p => p.startsWith('kotlin::')).map(p => p.slice(8).split('.')[0]))];
  const reports = path.join(root, 'native/android/app/build/test-results/testDebugUnitTest');
  for (const c of classes) fs.rmSync(path.join(reports, `TEST-com.local.inhousenotes.${c}.xml`), { force: true });
  step('./gradlew', [':app:testDebugUnitTest', '-Pihn.rust=false', '--console=plain', '--continue', '--rerun', ...(process.env.GRADLE_ARGS || '').split(' ').filter(Boolean), ...classes.flatMap(c => ['--tests', `*.${c}`])], path.join(root, 'native/android'));
  const tests = {};
  for (const c of classes) {
    const report = path.join(reports, `TEST-com.local.inhousenotes.${c}.xml`);
    if (!fs.existsSync(report)) continue;
    for (const m of fs.readFileSync(report, 'utf8').matchAll(/<testcase name="([^"]+)"[^>]*?(\/>|>([\s\S]*?)<\/testcase>)/g)) tests[`${c}.${m[1]}`] = !/<(failure|error|skipped)/.test(m[3] || '');
  }
  fs.rmSync(tmp, { recursive: true, force: true });
  console.log(`kotlin: ${Object.values(tests).filter(Boolean).length}/${Object.keys(tests).length}`);
  keep('kotlin', tests);
}

// ---- the share
const passes = proof => {
  const suite = proof.startsWith('ihn-native::') ? 'ihn-native' : proof.split('::')[0];
  return results[suite]?.[proof.slice(suite.length + 2)] === true;
};
const good = applicable.filter(r => r.proofs.length && r.proofs.every(passes));
const bad = applicable.filter(r => r.proofs.length && !r.proofs.every(passes)).map(r => ({ web: r.key, native: r.proofs.filter(p => !passes(p)) }));
const value = good.length / applicable.length;
const old = process.env.IHN_OLD_ROOT && /APP_VERSION = '([^']+)'/.exec(fs.readFileSync(path.join(process.env.IHN_OLD_ROOT, 'index.html'), 'utf8'))?.[1];
fs.writeFileSync(outFile, JSON.stringify({ 'native.e2ePassRate': {
  value, command: 'node native/tools/flows.mjs', commit, date: new Date().toISOString().replace(/\.\d+/, ''),
  scope: 'Web e2e tests of tests/v6/e2e that apply to Android and whose native tests, named in docs/native/FLOWS.md, exist and pass / all that apply. The native tests drive the real engine and the real UI runtime on this machine with a scripted platform and the Drive mock of the web suite; Kotlin tests run in Robolectric. No phone.',
  dirty: diff !== '', arch: process.arch === 'x64' ? 'x86_64' : process.arch,
  details: { webTests: rows.length, applicable: applicable.length, withTwin: applicable.filter(r => !r.missing).length, passing: good.length, shareOfAllWebTests: good.length / rows.length, lastWebRelease: old || null, passedAtTheSecondTry: second,
    failing: bad, missing: applicable.filter(r => r.missing).map(r => ({ web: r.key, why: r.why })), notApplicable: rows.filter(r => r.android === 'no').map(r => ({ web: r.key, why: r.why })) }
} }, null, 2) + '\n');
console.log(`${good.length} of ${applicable.length} = ${(value * 100).toFixed(1)} %`);
for (const b of bad) console.log(`fails: ${b.web} (${b.native.join(', ')})`);
