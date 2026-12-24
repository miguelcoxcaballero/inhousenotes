// node scripts/release.mjs <x.y.z> "<Spanish note for the README, 2-20 words>"
// Bumps every place that names the published version, builds, and copies the generated files over the tree (AGENTS.md).
import fs from 'node:fs';
import { execFileSync } from 'node:child_process';

const [next, note] = process.argv.slice(2);
if (!/^\d+\.\d+\.\d+$/.test(next || '') || !note) throw new Error('usage: release.mjs <x.y.z> "<note>"');
const current = /APP_VERSION = '([^']+)'/.exec(fs.readFileSync('index.html', 'utf8'))[1];
if (current === next) throw new Error(`already ${next}`);
const files = ['index.html', 'sync.html', 'service-worker.js', 'package.json', 'package-lock.json', 'README.md',
  'tests/v6/e2e/00-boot.spec.mjs', 'tests/v6/e2e/14-updater.spec.mjs', 'tests/v6/e2e/14b-sw-upgrade.spec.mjs'];
for (const file of files) {
  let text = fs.readFileSync(file, 'utf8');
  if (!text.includes(current)) throw new Error(`${file} does not name ${current}`);
  if (file === 'README.md') text = text.replace(new RegExp(`^${current.replaceAll('.', '\\.')} · .*$`, 'm'), `${next} · ${note}`);
  fs.writeFileSync(file, text.replaceAll(current, next));
}
execFileSync('npm', ['run', 'build'], { stdio: 'inherit', env: { ...process.env, CI: '1' } });
fs.cpSync('build', '.', { recursive: true });
console.log(`${current} -> ${next}`);
