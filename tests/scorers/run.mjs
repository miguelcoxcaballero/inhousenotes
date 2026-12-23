// node tests/scorers/run.mjs [--evidence docs/native/scores/evidence.json] [--out docs/native/scores/<version>.md]
//
// Evidence: { "<key>": { "value": …, "command": "…", "commit": "…", "date": "…", "scope": "…", "device": "…" } }.
// A criterion without evidence, without its command, or needing a device that is not named, scores 0 and is reported
// as NOT VERIFIED. Nothing here measures: it only judges what a reproducible command recorded.
import fs from 'node:fs';
import { CATEGORIES } from './criteria.mjs';

const opt = (name, fallback) => { const i = process.argv.indexOf(`--${name}`); return i < 0 ? fallback : process.argv[i + 1]; };
const version = /APP_VERSION = '([^']+)'/.exec(fs.readFileSync('index.html', 'utf8'))[1];
const evidence = JSON.parse(fs.readFileSync(opt('evidence', 'docs/native/scores/evidence.json'), 'utf8'));

export function judge(criterion, e) {
  if (!e || e.value === undefined || !e.command || !e.commit) return { score: 0, state: 'NOT VERIFIED' };
  if (criterion.device && !e.device) return { score: 0, state: 'NOT VERIFIED' };
  if (criterion.limit === true) return e.value === true ? { score: 1, state: 'pass' } : { score: 0, state: 'FAIL' };
  const [op, limit] = criterion.limit, v = Number(e.value);
  if (!Number.isFinite(v)) return { score: 0, state: 'NOT VERIFIED' };
  if (op === '=' ? v === limit : op === '<=' ? v <= limit : v >= limit) return { score: 1, state: 'pass' };
  if (!criterion.partial) return { score: 0, state: 'FAIL' };
  return { score: Math.max(0, Math.min(1, (criterion.zero - v) / (criterion.zero - limit))), state: 'partial' };
}

if (process.argv[1]?.endsWith('run.mjs')) {
  let total = 0, all = 0, unverified = 0, md = `# Scores for ${version}\n\n`;
  const rows = [], detail = [];
  for (const cat of CATEGORIES) {
    const sum = cat.criteria.reduce((n, x) => n + x.weight, 0);
    if (sum !== 100) throw new Error(`weights of ${cat.name} add up to ${sum}`);
    let score = 0, open = 0;
    detail.push(`\n## ${cat.id}. ${cat.name}\n\n| Criterion | Weight | Value | Result | Evidence |\n|---|---:|---|---|---|`);
    for (const x of cat.criteria) {
      const e = evidence[x.evidence], r = judge(x, e);
      score += r.score * x.weight;
      if (r.state === 'NOT VERIFIED') open += x.weight;
      detail.push(`| ${x.title} (${x.limit === true ? 'true' : x.limit.join(' ')}) | ${x.weight} | ${e?.value ?? '—'} | ${r.state}${r.state === 'partial' ? ` ${(r.score * 100).toFixed(0)} %` : ''} | ${e?.command ? `\`${e.command}\` @${String(e.commit).slice(0, 7)}${e.scope ? `; ${e.scope}` : ''}${e.device ? `; ${e.device}` : ''}` : 'none'} |`);
    }
    rows.push(`| ${cat.id} | ${cat.name} | **${score.toFixed(1)}** | ${open} |`);
    total += score; all += 1; unverified += open;
  }
  md += `| # | Category | Score | Points not verified |\n|---|---|---:|---:|\n${rows.join('\n')}\n\nMean: **${(total / all).toFixed(1)}**. Target: every category ≥ 95, mean ≥ 97.\n${detail.join('\n')}\n`;
  const out = opt('out', `docs/native/scores/${version}.md`);
  fs.writeFileSync(out, md);
  console.log(md.split('\n## ')[0]);
}
