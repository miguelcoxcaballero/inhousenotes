// node tests/scorers/warnings.mjs <clippy json log>… [--kotlin <gradle log>] [--out <file>]
// Counts distinct compiler and clippy warnings (default lints, all targets) and Kotlin's, and lists them by rule.
import fs from 'node:fs';
import { execFileSync } from 'node:child_process';

const args = process.argv.slice(2), out = args.indexOf('--out'), kt = args.indexOf('--kotlin');
const logs = args.filter((a, i) => !a.startsWith('--') && args[i - 1] !== '--out' && args[i - 1] !== '--kotlin');
const seen = new Map();
for (const log of logs) {
  let finished = false;
  for (const line of fs.readFileSync(log, 'utf8').split('\n')) {
    if (!line.startsWith('{')) continue;
    const m = JSON.parse(line);
    if (m.reason === 'build-finished') finished = m.success;
    if (m.reason !== 'compiler-message' || m.message.level !== 'warning' || !m.message.spans.length) continue;
    const s = m.message.spans.find(x => x.is_primary) || m.message.spans[0];
    seen.set(`${s.file_name}:${s.line_start}:${s.column_start} ${m.message.code?.code || m.message.message}`, m.message.code?.code || 'rustc');
  }
  if (!finished) throw new Error(`${log}: the build did not finish`);
}
if (kt >= 0) {
  const text = fs.readFileSync(args[kt + 1], 'utf8');
  if (!/BUILD SUCCESSFUL/.test(text)) throw new Error('the Kotlin build did not finish');
  for (const l of text.match(/^w: .+$/gm) || []) seen.set(l, 'kotlin');
}
const rules = {};
for (const r of seen.values()) rules[r] = (rules[r] || 0) + 1;
const top = Object.entries(rules).sort((a, b) => b[1] - a[1]);
console.log(`${seen.size} warnings`); for (const [r, n] of top) console.log(String(n).padStart(5), r);
for (const k of [...seen.keys()].slice(0, 400)) console.log('  ', k);
// Only a count that includes Kotlin answers the criterion.
if (out >= 0 && kt >= 0) fs.writeFileSync(args[out + 1], JSON.stringify({ evidence: { 'quality.warnings': {
  value: seen.size, command: 'cargo clippy --workspace --all-targets --message-format=json (rust, native); gradlew :app:compileDebugKotlin; node tests/scorers/warnings.mjs',
  commit: execFileSync('git', ['rev-parse', 'HEAD'], { encoding: 'utf8' }).trim(), date: new Date().toISOString().slice(0, 10),
  scope: top.slice(0, 6).map(([r, n]) => `${r} ${n}`).join(', ') || 'none' } } }, null, 1));
