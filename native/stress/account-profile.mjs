// Seed the actual Local Storage format in a *new* synthetic profile.
// No navigation or HTTP is allowed outside these two intercepted pages.
import assert from 'node:assert/strict';
import fs from 'node:fs/promises';
import path from 'node:path';
import { chromium } from 'playwright';

const root = path.resolve(process.argv[2]);
assert.equal(path.basename(root), 'app_webview');
await fs.mkdir(root, { mode: 0o700 });
let input = '';
for await (const chunk of process.stdin) input += chunk;
const origins = ['https://inhousenotes.com', 'https://localhost'];
const settings = JSON.parse(input);
assert.deepEqual(Object.keys(settings).sort(), origins);
const browser = await chromium.launchPersistentContext(path.join(root, 'fixture'), {
  executablePath: process.env.IHN_CHROMIUM || undefined, serviceWorkers: 'block'
});
try {
  const page = browser.pages()[0];
  const pages = origins.map(origin => origin + '/empty');
  await browser.route('**/*', route => pages.includes(route.request().url())
    ? route.fulfill({ contentType: 'text/html', body: '<!doctype html>' }) : route.abort());
  for (const origin of origins) {
    await page.goto(origin + '/empty');
    const exact = await page.evaluate(map => {
      for (const [k,v] of Object.entries(map)) localStorage.setItem(k,v);
      return localStorage.length === Object.keys(map).length &&
        Object.entries(map).every(([k,v]) => localStorage.getItem(k) === v);
    }, settings[origin]);
    assert.ok(exact);
  }
} finally {
  await browser.close();
}
await fs.mkdir(path.join(root,'Default'));
await fs.rename(path.join(root,'fixture/Default/Local Storage'), path.join(root,'Default/Local Storage'));
// The browser directory belongs to this process and wasn't present on entry.
await fs.rm(path.join(root,'fixture'), { recursive: true });
