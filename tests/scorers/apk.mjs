// node tests/scorers/apk.mjs <release or debug apk> --commit <commit it was built from> [--out <file>]
// What is inside the APK: references to a web view in any dex, Capacitor or Cordova, scripts and JavaScript engines.
import fs from 'node:fs';
import { execFileSync } from 'node:child_process';

const apk = process.argv[2], out = process.argv.indexOf('--out'), from = process.argv.indexOf('--commit');
if (from < 0) throw new Error('--commit: the commit the APK was built from');
const run = (...a) => execFileSync('unzip', a, { maxBuffer: 1 << 29 });
const names = run('-Z1', apk).toString().trim().split('\n'), dex = names.filter(n => /^classes\d*\.dex$/.test(n));
if (!dex.length) throw new Error('no dex in the APK');
/** The strings of a dex: type descriptors ("Landroid/webkit/…;") and names used by reflection. */
const strings = name => run('-p', apk, name).toString('latin1').match(/[\x20-\x7e]{6,}/g) || [];
const all = dex.flatMap(strings), hits = re => [...new Set(all.filter(s => re.test(s)))];
// MimeTypeMap is a table of file types: it starts no web view. Everything else of the package counts.
const web = hits(/androidx?[/.]webkit[/.]/).filter(s => !/^\[*Landroid\/webkit\/MimeTypeMap;$/.test(s));
const capacitor = [...hits(/com[/.]getcapacitor|org[/.]apache[/.]cordova/i), ...names.filter(n => /capacitor|cordova/i.test(n))];
const script = names.filter(n => /\.(js|mjs|wasm|html?)$/i.test(n) || /lib(v8|jsc|hermes|quickjs|duktape|webview|chromium)[^/]*\.so$/i.test(n));
const commit = execFileSync('git', ['rev-parse', '--verify', `${process.argv[from + 1]}^{commit}`], { encoding: 'utf8' }).trim(), date = new Date().toISOString().slice(0, 10);
const row = (value, found) => ({ value, command: `node tests/scorers/apk.mjs ${apk.split('/').pop()}`, commit, date, scope: `${names.length} files, ${dex.length} dex; found: ${found.slice(0, 8).join(', ') || 'none'}` });
const evidence = { 'apk.webviewRefs': row(web.length, web), 'apk.capacitorRefs': row(capacitor.length, capacitor), 'apk.scriptFiles': row(script.length, script) };
for (const [k, e] of Object.entries(evidence)) console.log(k, e.value, '·', e.scope);
if (out > 0) fs.writeFileSync(process.argv[out + 1], JSON.stringify({ evidence }, null, 1));
