// A real service worker upgrade. Count HTTP requests at the server since
// Playwright routes cannot see every request issued by a worker.
import { test, expect } from '@playwright/test';
import { readFileSync } from 'node:fs';
import { createHash } from 'node:crypto';
import { createStaticServer } from '../../../scripts/serve.mjs';

test('a shell upgrade reuses only verified assets and keeps the previous shell on a mixed deployment', async ({ page }) => {
  const script = readFileSync('service-worker.js', 'utf8');
  const current = script.match(/const VERSION='([^']+)'/)[1];
  const old = '6.0.0';
  const original = readFileSync('boot.js');
  const previous = Buffer.concat([original, Buffer.from('\n// older script\n')]);
  const hash = data => createHash('sha256').update(data).digest('hex');
  const server = createStaticServer({ roots: ['build', '.'] });
  const [serve] = server.listeners('request');
  const hits = [];
  let release = 'old';
  server.off('request', serve).on('request', (req, res) => {
    const path = new URL(req.url, 'http://localhost').pathname;
    const send = (type, buffer) => {
      res.writeHead(200, { 'Content-Type': type, 'Cache-Control': 'no-store' });
      res.end(buffer);
    };
    if (path === '/probe') return send('text/html', '<title>Upgrade</title>');
    if (path === '/service-worker.js') return send('application/javascript',
      release === 'old' ? script.replace(current, old) : script);
    if (path === '/favicon.ico') return send('image/x-icon', '');
    if (path === '/offline-assets.js') return serve(req, res);
    hits.push(path);
    if (path === '/boot.js' && release !== 'new') return send('application/javascript', previous);
    if (release === 'old' && (path === '/index.html' || path === '/sync.html')) {
      const body = readFileSync('build' + path, 'utf8').replaceAll(current, old).replaceAll(hash(original), hash(previous));
      return send('text/html', body);
    }
    serve(req, res);
  });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  try {
    await page.goto('http://127.0.0.1:' + server.address().port + '/probe');
    await page.evaluate(async () => {
      await navigator.serviceWorker.register('/service-worker.js', { updateViaCache: 'none' });
      await navigator.serviceWorker.ready;
    });
    await page.waitForFunction(() => !!navigator.serviceWorker.controller);
    const all = hits.splice(0);
    expect(all.length).toBeGreaterThan(200);
    const update = () => page.evaluate(async () => {
      const registration = await navigator.serviceWorker.ready;
      await registration.update();
      const worker = registration.installing || registration.waiting;
      if (!worker) return 'unchanged';
      return new Promise(resolve => {
        worker.addEventListener('statechange', () => {
          if (worker.state === 'activated' || worker.state === 'redundant') resolve(worker.state);
        });
      });
    });

    await page.evaluate(async old => {
      const cache = await caches.open('inhouse-shell-' + old);
      await cache.delete('/icons/diary.svg');
      await cache.put('/icons/agenda.svg', new Response('damaged', { headers: { 'Content-Type': 'image/svg+xml' } }));
    }, old);
    // The CDN has switched the version but still returns old boot.js bytes.
    release = 'mixed';
    expect(await update()).toBe('redundant');
    const active = await page.evaluate(() => navigator.serviceWorker.controller.state);
    expect(active).toBe('activated');
    expect(await page.evaluate(() => caches.keys())).toEqual(['inhouse-shell-' + old]);
    expect(await page.evaluate(async () => (await fetch('/boot.js')).text())).toBe(previous.toString());
    hits.length = 0;
    release = 'new';
    expect(await update()).toBe('activated');
    console.log('Shell HTTP requests on install and upgrade', all.length, hits.length);
    expect(hits.sort()).toEqual(['/boot.js', '/icons/agenda.svg', '/icons/diary.svg', '/index.html',
      '/sync.html', '/wasm/ihn-test-2.wasm', '/wasm/ihn-test.wasm'].sort());
    const report = await page.evaluate(async version => {
      const cache = await caches.open('inhouse-shell-' + version);
      return {
        count: (await cache.keys()).length,
        boot: await (await cache.match('/boot.js')).text(),
        repaired: (await (await cache.match('/icons/agenda.svg')).text()).includes('<svg'),
        wasm: (await cache.match('/wasm/ihn.wasm')).headers.get('content-type')
      };
    }, current);
    expect(report.count).toBe(all.length);
    expect(hash(report.boot)).toBe(hash(original));
    expect(report.repaired).toBe(true);
    expect(report.wasm).toBe('application/wasm');
    await page.context().setOffline(true);
    expect(await page.evaluate(async () => (await fetch('/boot.js')).text())).toBe(original.toString());
    expect(await page.evaluate(async () => (await fetch('/vendor/pdfjs/pdf.worker.min.js')).ok)).toBe(true);
  } finally {
    server.closeAllConnections();
    await new Promise(resolve => server.close(resolve));
  }
});
