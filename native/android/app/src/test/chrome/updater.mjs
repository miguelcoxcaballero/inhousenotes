// The states of the shared update sheet that the parity suite has no captures of: `node updater.mjs <repo> <out dir>`.
// The vendor's own script and styles, unchanged, on an empty page. UpdaterTest compares the native sheet with them.
import { createRequire } from 'node:module';
import { readFileSync, mkdirSync } from 'node:fs';
import { join } from 'node:path';
const [repo, out] = process.argv.slice(2);
const { chromium } = createRequire(join(repo, 'package.json'))('playwright');
mkdirSync(out, { recursive: true });
const web = f => readFileSync(join(repo, 'vendor/inhouse-services-updater/web', f), 'utf8');
const repository = 'miguelcoxcaballero/inhousenotes', size = 6815744;
const release = { version: '1.0.30', versionCode: 31, apkUrl: `https://github.com/${repository}/releases/download/android-v1.0.30/inhouse-notes-release-v1.0.30.apk`, apkSha256: 'ab'.repeat(32), apkSizeBytes: size, changelog: 'Inhouse Notes 6.', releasedAt: '2026-12-20T10:00:00+00:00' };
const browser = await chromium.launch({ executablePath: process.env.IHN_CHROMIUM ?? '/opt/pw-browsers/chromium_headless_shell' });
for (const [name, viewport, deviceScaleFactor] of [['phone-360', { width: 360, height: 800 }, 3], ['tablet-820', { width: 820, height: 1180 }, 2]]) {
  const page = await browser.newPage({ viewport, deviceScaleFactor });
  await page.route('**/*', r => {
    const u = new URL(r.request().url());
    if (u.hostname === 'notes.test') return r.fulfill({ contentType: 'text/html', body: '<!doctype html><meta name="viewport" content="width=device-width"><body style="margin:0;background:#f5f5f0">' });
    const channel = /([AB])\.json/.exec(u.pathname)?.[1];
    if (u.hostname === 'raw.githubusercontent.com' && channel) return r.fulfill({ json: { schemaVersion: 1, channel, latest: release, releases: [release] }, headers: { 'access-control-allow-origin': '*' } });
    return r.fulfill({ status: 404, headers: { 'access-control-allow-origin': '*' }, body: '' });
  });
  const shot = async state => { await page.waitForTimeout(700); await page.mouse.move(1, 1); await page.screenshot({ path: join(out, `${state}.${name}.png`) }); };
  const start = async () => {
    await page.goto('https://notes.test/');
    await page.evaluate(() => { localStorage.clear(); window.InhouseNative = { installInhouseUpdate() {}, getInstallState: () => 'null' }; });
    // The app's own `header` rule on phones reaches into the sheet (index.html).
    await page.addStyleTag({ content: '@media (max-width: 720px) { header { gap: 8px } }' });
    await page.addStyleTag({ content: web('updater.css') });
    await page.addScriptTag({ content: web('updater.js') });
    await page.evaluate(repository => { window.u = InhouseServicesUpdater.create({ appId: 'notes', appName: 'Inhouse Notes', repository, installedVersion: '1.0.29', installedVersionCode: 30 }); u.settings(); }, repository);
  };
  const result = r => page.evaluate(r => window.handleInhouseUpdateResult(r), r);
  await start();
  await page.click('.isu-item:has(#isu-channel-A)');
  await page.click('text=I understand');
  await shot('slide');
  await start();
  await page.evaluate(() => u.check({ manual: true }));
  await page.waitForSelector('[data-isu-install]');
  await page.click('[data-isu-install]');
  await shot('started');
  await result({ status: 'downloading', downloadedBytes: size / 2, totalBytes: size }); await shot('half');
  await result({ status: 'permission_required' }); await shot('permission');
  await result({ status: 'error', message: 'Broken' }); await shot('error');
  await result({ status: 'ready' }); await shot('ready');
  await result({ status: 'installed' }); await shot('installed');
  await page.close();
}
await browser.close();
