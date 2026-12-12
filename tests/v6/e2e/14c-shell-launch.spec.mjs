// Exercise a real controlling worker. Playwright routes cannot reliably hold a
// navigation after interception, so the HTTP server itself delays the HTML.
import { test, expect } from '@playwright/test';
import { createStaticServer } from '../../../scripts/serve.mjs';

test('installed Home and Android sync start locally while explicit reload still checks the network', async ({ context }) => {
  const server = createStaticServer({ roots: ['build', '.'] });
  const [serve] = server.listeners('request');
  const hits = [];
  let slow = false;
  server.off('request', serve).on('request', (req, res) => {
    const url = new URL(req.url, 'http://localhost');
    // context.route would force Chromium into reload mode on every request.
    res.setHeader('Content-Security-Policy', "script-src 'self' 'wasm-unsafe-eval' 'unsafe-inline'");
    if (slow && ['/', '/index.html', '/sync.html'].includes(url.pathname)) {
      hits.push(url.pathname);
      return setTimeout(() => serve(req, res), 1100);
    }
    serve(req, res);
  });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  const origin = 'http://127.0.0.1:' + server.address().port;
  const initial = await context.newPage();
  try {
    await initial.goto(origin);
    await initial.evaluate(() => navigator.serviceWorker.ready.then(() => true));
    await initial.waitForFunction(() => !!navigator.serviceWorker.controller);
    // A previous tab can announce itself while the next worker is installing.
    await initial.evaluate(async () => {
      await caches.open('inhouse-shell-5.17.0');
      await caches.open('inhouse-shell-999.0.0');
      navigator.serviceWorker.controller.postMessage('ihn6-hello');
    });
    await expect.poll(() => initial.evaluate(() => caches.keys())).not.toContain('inhouse-shell-5.17.0');
    await expect.poll(() => initial.evaluate(() => caches.keys())).toContain('inhouse-shell-999.0.0');
    slow = true;
    const timings = [];
    for (const query of ['?inhouse_app=1', '?inhouse_app=1&offline-worker=1', 'sync.html?inhouse_app=1&offline-worker=1', '']) {
      const tab = await context.newPage();
      const worker = query.includes('offline-worker');
      const started = Date.now();
      const res = await tab.goto(origin + '/' + query, { waitUntil: 'commit' });
      timings.push(Date.now() - started);
      expect(res.fromServiceWorker()).toBe(true);
      await tab.waitForLoadState('domcontentloaded');
      expect(await tab.locator('#editor-view').count()).toBe(worker ? 0 : 1);
      await tab.close();
    }
    console.log('Warm launch navigation ms', timings);
    expect(hits).toEqual([]);
    // Manual reload is the escape hatch for users who want the latest release immediately.
    expect((await initial.reload()).ok()).toBe(true);
    expect(hits).toEqual(['/']);
    // A missing entry should still be repaired by the server.
    await initial.evaluate(async () => {
      const shell = (await caches.keys()).find(key => key.startsWith('inhouse-shell-') && !key.endsWith('999.0.0'));
      await (await caches.open(shell)).delete('/index.html');
    });
    const recovered = await context.newPage();
    await recovered.goto(origin + '/?inhouse_app=1');
    await expect(recovered.locator('#welcome-view')).toBeVisible();
    expect(hits).toEqual(['/', '/']);
    await context.setOffline(true);
    await recovered.reload();
    await expect(recovered.locator('#welcome-view')).toBeVisible();
  } finally {
    server.closeAllConnections();
    await new Promise(resolve => server.close(resolve));
  }
});
