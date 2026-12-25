// node tests/scorers/collect.mjs <file or directory>…
// Copies what the measuring scripts wrote (web.mjs, a11y.mjs, native/stress/evidence/) into the evidence the scorers
// judge. It never edits a value: unknown keys, results of an uncommitted tree and entries without a command are refused.
import fs from 'node:fs';
import path from 'node:path';
import { CATEGORIES } from './criteria.mjs';

const target = 'docs/native/scores/evidence.json', known = new Set(CATEGORIES.flatMap(c => c.criteria.map(x => x.evidence)));
const evidence = JSON.parse(fs.readFileSync(target, 'utf8'));
const files = process.argv.slice(2).flatMap(p => fs.statSync(p).isDirectory() ? fs.readdirSync(p).filter(f => f.endsWith('.json')).sort().map(f => path.join(p, f)) : [p]);
let taken = 0;
// The shards of one "Kill web" run count as one result: the losses add up, and so do the kills in the scope.
const kills = files.filter(f => /^kill-\d+\.json$/.test(path.basename(f))).map(f => JSON.parse(fs.readFileSync(f, 'utf8')));
if (kills.length > 1) {
  const all = kills.map(k => k.evidence['web.killLosses']), sum = k => kills.reduce((n, x) => n + x.detail[k], 0);
  if (new Set(all.map(e => e.commit)).size !== 1) throw new Error('the shards are of different commits');
  evidence['web.killLosses'] = { ...all[0], value: sum('losses'), scope: `${sum('attempts')} SIGKILLs of Chromium during saves in ${kills.length} runs, ${sum('acknowledged')} acknowledged strokes, IndexedDB` };
  console.log('web.killLosses', evidence['web.killLosses'].value, evidence['web.killLosses'].scope); taken++;
}
for (const file of files) {
  if (kills.length > 1 && /^kill-\d+\.json$/.test(path.basename(file))) continue;
  const raw = JSON.parse(fs.readFileSync(file, 'utf8')), set = raw.evidence || raw;
  for (const [key, e] of Object.entries(set)) {
    if (!e || typeof e !== 'object' || !('value' in e)) continue;
    const why = !known.has(key) ? 'no criterion uses it' : e.dirty ? 'measured on an uncommitted tree' : !e.command || !e.commit ? 'no command or commit' : '';
    if (why) { console.log(`skipped ${key} (${path.basename(file)}): ${why}`); continue; }
    const { value, command, commit, date, scope, device } = e;
    evidence[key] = { value, command, commit, date, scope, device }; taken++;
  }
}
fs.writeFileSync(target, JSON.stringify(Object.fromEntries(Object.entries(evidence).sort(([a], [b]) => a < b ? -1 : 1)), null, 1) + '\n');
console.log(`${taken} results from ${files.length} files`);
