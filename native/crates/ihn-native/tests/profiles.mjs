// Profiles of the old Android app: its WebView data with the 5.x storage of tests/v6/fixtures/v5/storage in it.
// node profiles.mjs <new directory>  →  <directory>/<dump>/Default/…
import fs from 'node:fs';
import path from 'node:path';
import { chromium } from 'playwright';
import { ANA, restoreStorage, storageDump, storageDumps } from '../../../../tests/v6/mock/fixtures.mjs';

const installed = () => {
  const root = '/opt/pw-browsers';
  const name = fs.existsSync(root) && fs.readdirSync(root).filter(d => d.startsWith('chromium_headless_shell-')).sort().at(-1);
  const inner = name && fs.readdirSync(path.join(root, name)).find(d => d.startsWith('chrome'));
  return inner && path.join(root, name, inner, 'chrome-headless-shell');
};
export const executablePath = process.env.IHN_CHROMIUM || installed() || undefined;
const dir = process.argv[1].endsWith('profiles.mjs') && path.resolve(process.argv[2]);
if (dir) fs.mkdirSync(dir);
if (dir) await Promise.all(storageDumps().map(async (name, i) => {
  const context = await chromium.launchPersistentContext(path.join(dir, name), { executablePath, serviceWorkers: 'block',
    args: ['--disable-features=IdbSqliteBackingStore,IdbSqliteOnDiskRollout'] });
  // The app ran at the address of its shell or at the one of the web, as the version was.
  const origin = i % 2 ? 'https://inhousenotes.com' : 'https://localhost';
  await context.route('**', route => route.fulfill({ contentType: 'text/html', body: '<!doctype html>' }));
  const page = context.pages()[0];
  await page.goto(origin + '/empty');
  await restoreStorage(page, storageDump(name));
  // The dumps come from a browser. The app kept the grant that it got from Google, and its token has expired since.
  await page.evaluate(session => localStorage.setItem('inhouse-notes-oauth-v1', JSON.stringify(session)),
    { access_token: 'old', refresh_token: `refresh-${ANA}`, expiresAt: 1793358000000, scope: 'https://www.googleapis.com/auth/drive', email: ANA });
  await page.close();
  await context.close();
}));
