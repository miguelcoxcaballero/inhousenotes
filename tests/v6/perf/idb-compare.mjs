// Compare two IndexedDB executors in one disposable browser context.
// Both run on synthetic data and every network request is intercepted.
import { resolve } from 'node:path';
import { chromium } from '@playwright/test';
import { chromiumExecutable } from '../parity/matrix.mjs';

export async function compareIdb(reference, measure, { rate = 1, arg } = {}) {
  if (!reference) throw new Error('Provide the reference host/idb.js file');
  const browser = await chromium.launch({ executablePath: chromiumExecutable() });
  try {
    const page = await browser.newPage({ serviceWorkers: 'block' });
    const origin = 'https://library.test';
    await page.route('**/*', route => {
      const url = new URL(route.request().url());
      if (url.origin !== origin) return route.abort();
      if (url.pathname === '/') return route.fulfill({ contentType: 'text/html', body: '<!DOCTYPE html>' });
      if (url.pathname !== '/before.js' && url.pathname !== '/after.js') return route.abort();
      const path = resolve(url.pathname === '/before.js' ? reference : 'host/idb.js');
      return route.fulfill({ contentType: 'text/javascript', path });
    });
    await page.goto(origin + '/');
    if (rate > 1) {
      const cdp = await page.context().newCDPSession(page);
      await cdp.send('Emulation.setCPUThrottlingRate', { rate });
    }
    return await page.evaluate(measure, arg);
  } finally {
    await browser.close();
  }
}
