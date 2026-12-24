// Optional on software-only emulators. Start as a returning test user when
// the emulated session provider is too slow for a cold authentication probe.
// Nothing is read from the host account or from an existing device profile.
import assert from 'node:assert/strict';
import fs from 'node:fs/promises';
import path from 'node:path';
import { chromium } from 'playwright';
import { ANA } from '../../tests/v6/mock/fixtures.mjs';

export async function provision({ adb, shell, mock, pkg, out }) {
  assert.equal(process.env.IHN_SOFTWARE_AVD, '1');
  assert.equal(pkg, 'com.local.inhousenotes');
  assert.match(await adb('get-serialno'), /^emulator-\d+$/);
  assert.equal(await shell('getprop', 'ro.kernel.qemu'), '1');
  assert.equal(await shell('getprop', 'ro.debuggable'), '1');
  assert.equal(await shell('getprop', 'sys.boot_completed'), '1');
  const account = mock.session(ANA, { expiresInMs: 4 * 60 * 60_000 });
  const token = JSON.parse(account['drive-token-v1']);
  assert.equal(ANA, 'ana@example.test');
  assert.equal(account['drive-hint-email'], ANA);
  assert.equal(token.token, 'token-' + ANA);
  account['inhouse-notes-oauth-v1'] = JSON.stringify({
    access_token: token.token, scope: token.grantedScopes,
    expiresAt: token.expiry, client_id: 'mock', email: ANA
  });
  const dir = await fs.mkdtemp(path.join(out, 'synthetic-'));
  try {
    const browser = await chromium.launchPersistentContext(path.join(dir, 'browser'), {
      executablePath: process.env.IHN_CHROMIUM || undefined, serviceWorkers: 'block'
    });
    try {
      const blank = 'https://inhousenotes.com/empty';
      await browser.route('**/*', r => r.request().url() === blank ?
        r.fulfill({ contentType: 'text/html', body: '<!doctype html>' }) : r.abort());
      const page = browser.pages()[0];
      await page.goto(blank);
      await page.evaluate(data => {
        for (const [k,v] of Object.entries(data)) localStorage.setItem(k,v);
      }, account);
    } finally { await browser.close(); }
    const source = path.join(dir,'app_webview');
    await fs.cp(path.join(dir, 'browser/Default/Local Storage'),
      path.join(source, 'Default/Local Storage'), { recursive: true, force: false, errorOnExist: true });
    const data = '/data/user/0/' + pkg;
    const dest = data + '/app_webview';
    await adb('root');
    try {
      await adb('wait-for-device');
      assert.equal(await shell('id','-u'), '0');
      assert.equal(await shell('am','get-current-user'), '0');
      const uid = await shell('stat','-c','%u',data);
      assert.match(uid,/^[1-9]\d{4,5}$/);
      assert.equal(await shell('test ! -e ' + dest + ' && test ! -e ' + data + '/files/ihn && echo fresh'), 'fresh');
      await adb('push', source, dest);
      await shell('chown -R ' + uid + ':' + uid + ' ' + dest + ' && restorecon -RF ' + dest);
    } finally {
      await adb('unroot');
      await adb('wait-for-device');
    }
    assert.equal(await shell('id','-u'), '2000');
  } finally { await fs.rm(dir, { recursive: true, force: true }); }
}
