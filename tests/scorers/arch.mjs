// node tests/scorers/arch.mjs [--out <file>]
// What reading the repository can prove: how much code both platforms share, one markup, no pen prediction.
import fs from 'node:fs';
import path from 'node:path';
import { execFileSync } from 'node:child_process';

const git = (...a) => execFileSync('git', a, { encoding: 'utf8', maxBuffer: 1 << 26 }).trim();
const files = git('ls-files').split('\n'), read = f => fs.readFileSync(f, 'utf8');
/** Lines with code: no blanks, comments, or Rust `mod tests`. */
const count = f => {
  let text = read(f); if (f.endsWith('.rs')) text = text.replace(/\n#\[cfg\(test\)\]\nmod tests \{[\s\S]*$/, '');
  return text.split('\n').filter(l => l.trim() && !/^\s*(\/\/|\/\*|\*)/.test(l)).length;
};
const GROUPS = {
  shared: f => /^rust\/crates\/ihn-(core|sync|app|pdf)\/src\//.test(f),
  web: f => /^rust\/crates\/ihn-wasm\/src\//.test(f) || /^(host\/.*|boot|service-worker)\.js$/.test(f),
  android: f => /^native\/crates\/ihn-(native|jni|legacy)\/src\//.test(f) || /^native\/android\/app\/src\/main\/.*\.(kt|java)$/.test(f),
};
// Presentation: what puts pixels on a screen or reads its input (the criterion leaves it out on both sides).
const presentation = f => /^native\/crates\/ihn-ui\//.test(f) || /\/(ui|render|a11y)\/[^/]+\.kt$/.test(f);
const tests = f => /(^|\/)(tests?|sim|testapi|\w+_tests)(\.rs|\/)/.test(f), lines = {}, list = {};
for (const [name, is] of Object.entries(GROUPS)) {
  list[name] = files.filter(f => is(f) && !presentation(f) && !tests(f) && /\.(rs|js|kt|java)$/.test(f));
  lines[name] = list[name].reduce((n, f) => n + count(f), 0);
}
const share = lines.shared / (lines.shared + lines.web + lines.android);

// One markup: the native app compiles in the very index.html and stylesheets the web page loads.
const assets = 'native/crates/ihn-native/src/assets.rs';
const included = [...read(assets).matchAll(/include_str!\("([^"]+)"\)/g)].map(m => path.normalize(path.join(path.dirname(assets), m[1])));
const linked = [...read('index.html').matchAll(/<link[^>]+rel="stylesheet"[^>]*>/g)].map(m => /href="([^"?]+)/.exec(m[0])?.[1].replace(/^\.?\//, '')).filter(h => h && !/^https?:/.test(h));
const missing = linked.filter(h => !included.includes(h)), copies = files.filter(f => /^native\/.*\.(html|css)$/.test(f) && !/\/css\/ua\.css$|\/tests?\//.test(f));
const single = included.includes('index.html') && !missing.length && !copies.length;

// No prediction: nothing asks the platform for predicted points, and the test that rejects them exists.
const asks = [...list.web, ...files.filter(f => /^native\/.*\/src\/main\/.*\.(kt|java|kts)$|build\.gradle\.kts$/.test(f))].filter(f => /getPredictedEvents|MotionEventPredictor|MotionPredictor|motionprediction/.test(read(f)));
const guard = /fn legacy_predictions_never_enter_the_preview_or_committed_ink/.test(read('rust/crates/ihn-app/src/editor/input.rs'));

const stamp = { command: 'node tests/scorers/arch.mjs', commit: git('rev-parse', 'HEAD'), date: new Date().toISOString().slice(0, 10), dirty: git('status', '--porcelain', '-uno', '--', 'rust', 'host', 'native', 'index.html') !== '' };
const evidence = {
  'arch.sharedLogicShare': { value: +share.toFixed(4), ...stamp, scope: `code lines: shared ${lines.shared}, web only ${lines.web}, Android only ${lines.android}; screen output and input left out` },
  'arch.singleMarkup': { value: single, ...stamp, scope: `compiled in: ${included.join(', ')}; missing ${missing.join(', ') || 'none'}; copies ${copies.join(', ') || 'none'}` },
  'native.noPrediction': { value: !asks.length && guard, ...stamp, scope: `platform calls: ${asks.join(', ') || 'none'}; unit test present: ${guard}` },
};
const at = process.argv.indexOf('--out'); if (at > 0) fs.writeFileSync(process.argv[at + 1], JSON.stringify({ evidence }, null, 1));
for (const [k, e] of Object.entries(evidence)) console.log(k, e.value, '·', e.scope, e.dirty ? '(uncommitted tree)' : '');
