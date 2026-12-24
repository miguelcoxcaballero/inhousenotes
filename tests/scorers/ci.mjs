// node tests/scorers/ci.mjs --chaos <run id> [--green <commit> <workflow name>…] [--out <file>]
// Evidence from finished GitHub runs, read through `gh api`. Nothing is assumed: a shard or workflow that is missing,
// still running or red makes the value false (or counts as failures), never a gap.
import fs from 'node:fs';
import { execFileSync } from 'node:child_process';

const REPO = 'repos/miguelcoxcaballero/inhousenotes/actions', args = process.argv.slice(2);
const gh = (path, raw) => { const t = execFileSync('gh', ['api', `${REPO}/${path}`], { encoding: 'utf8', maxBuffer: 1 << 28 }); return raw ? t : JSON.parse(t); };
const after = flag => { const i = args.indexOf(flag); if (i < 0) return null; const e = args.findIndex((a, k) => k > i && a.startsWith('--')); return args.slice(i + 1, e < 0 ? undefined : e); };
const evidence = {}, date = new Date().toISOString().slice(0, 10);
const command = `node tests/scorers/ci.mjs ${args.filter((a, i) => a !== '--out' && args[i - 1] !== '--out').map(a => / /.test(a) ? `"${a}"` : a).join(' ')}`;

const chaos = after('--chaos')?.[0];
if (chaos) {
  const run = gh(`runs/${chaos}`), jobs = gh(`runs/${chaos}/jobs?per_page=60`).jobs;
  if (run.name !== 'Sync chaos' || run.status !== 'completed') throw new Error(`${chaos} is not a finished "Sync chaos" run`);
  let seeds = 0, failures = 0, green = 0;
  for (const job of jobs) {
    const log = gh(`jobs/${job.id}/logs`, true), range = /seeds (\d+) to (\d+)\s*$/m.exec(log);
    if (!range) throw new Error(`no seeds in ${job.name}`);
    seeds += range[2] - range[1] + 1;
    const bad = /(\d+) of \d+ seeds failed/.exec(log);
    if (bad) failures += +bad[1]; else if (!/test result: ok/.test(log)) failures++;
    green += (log.match(/is green at \d+ but the PDF/g) || []).length;
  }
  if (seeds < 10_000) throw new Error(`only ${seeds} seeds`);
  const row = (value, scope) => ({ value, command, commit: run.head_sha, date, scope: `${seeds} new seeds, simulated Drive; ${scope}` });
  evidence['sync.simFailures'] = row(failures, '1 to 5 devices and tabs, refused, lost, repeated, stale and cut answers, crashes, offline periods');
  // Only once the simulator also compares the images in the PDF of a green device (docs/native/PLAN.md, cycle 5).
  if (/images of a green device/.test(gh(`jobs/${jobs[0].id}/logs`, true))) evidence['sync.falseGreen'] = row(green, 'strokes, pages and images of a green device are in the PDF');
}

const green = after('--green');
if (green) {
  const [commit, ...names] = green;
  if (!/^[0-9a-f]{40}$/.test(commit) || !names.length) throw new Error('--green needs a full commit and the names of the workflows');
  const runs = gh(`runs?head_sha=${commit}&per_page=100`).workflow_runs;
  const state = names.map(n => { const r = runs.filter(x => x.name === n).sort((a, b) => b.run_number - a.run_number)[0]; return [n, r ? r.conclusion || r.status : 'missing', r?.id]; });
  evidence['ci.green'] = { value: state.every(s => s[1] === 'success'), command, commit, date, scope: state.map(s => `${s[0]} ${s[2] || ''}: ${s[1]}`).join('; ') };
}
for (const [k, e] of Object.entries(evidence)) console.log(k, e.value, '·', e.scope);
const out = args.indexOf('--out');
if (out >= 0) fs.writeFileSync(args[out + 1], JSON.stringify({ evidence }, null, 1));
