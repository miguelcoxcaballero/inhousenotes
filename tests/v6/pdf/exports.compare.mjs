// The files recorded from two builds (exports.config.mjs), in pdf.js: page sizes and rotation, metadata, embedded
// files and, pixel by pixel, the pages.
import fs from 'node:fs';
import path from 'node:path';
import { test, expect } from '@playwright/test';

const { IHN_OLD: old, IHN_OUT: out } = process.env;
for (const name of fs.readdirSync(old).filter(f => f.endsWith('.pdf'))) {
  test(name, async ({ page }) => {
    await page.route('**/pdf-file/*', route => {
      const [dir, file] = [route.request().url().endsWith('?old') ? old : out, decodeURIComponent(new URL(route.request().url()).pathname.split('/').pop())];
      return route.fulfill({ body: fs.readFileSync(path.join(dir, file)), contentType: 'application/pdf' });
    });
    await page.route('**/compare.html', route => route.fulfill({ body: '<!doctype html><title>c</title>', contentType: 'text/html' }));
    await page.goto('/compare.html');
    await page.addScriptTag({ url: '/vendor/pdfjs/pdf.min.js' });
    test.setTimeout(180_000);
    const [a, b, pixels] = await page.evaluate(async name => {
      pdfjsLib.GlobalWorkerOptions.workerSrc = '/vendor/pdfjs/pdf.worker.min.js';
      const open = async which => pdfjsLib.getDocument({ url: `/pdf-file/${encodeURIComponent(name)}?${which}`, cMapUrl: '/vendor/pdfjs/cmaps/', cMapPacked: true, standardFontDataUrl: '/vendor/pdfjs/standard_fonts/' }).promise;
      const facts = async doc => {
        const { info } = await doc.getMetadata(), files = {};
        for (const [key, f] of Object.entries(await doc.getAttachments() || {})) files[key] = f.content.length;
        const pages = [];
        for (let i = 1; i <= doc.numPages; i++) {
          const p = await doc.getPage(i);
          pages.push([p.view, p.rotate, (await p.getAnnotations()).map(a => [a.subtype, a.rect])]);
        }
        return { pages, title: info.Title, subject: info.Subject, creator: info.Creator, container: /^STROKES_Z:!;IHN6:/.test(info.Keywords), files };
      };
      const draw = async (doc, i) => {
        const p = await doc.getPage(i), viewport = p.getViewport({ scale: 1.5 }), canvas = document.createElement('canvas');
        canvas.width = viewport.width; canvas.height = viewport.height;
        const context = canvas.getContext('2d', { willReadFrequently: true });
        await p.render({ canvasContext: context, viewport }).promise;
        return context.getImageData(0, 0, canvas.width, canvas.height).data;
      };
      const [x, y] = [await open('old'), await open('new')], pixels = [];
      for (let i = 1; i <= Math.min(x.numPages, 12); i++) {
        const [p, q] = [await draw(x, i), await draw(y, i)];
        let bad = 0, worst = 0, ink = 0;
        for (let k = 0; k < p.length; k++) {
          const d = Math.abs(p[k] - q[k]);
          if (d) { bad++; worst = Math.max(worst, d); }
          if (p[k] < 250) ink++;
        }
        pixels.push([bad, worst, ink > 0]);
      }
      return [await facts(x), await facts(y), pixels];
    }, name);
    console.log(name, fs.statSync(path.join(old, name)).size, '→', fs.statSync(path.join(out, name)).size, JSON.stringify(pixels));
    // Attached history has the ids and times of its run: only its number is compared.
    const files = x => Object.values(x.files).length;
    expect(files(b)).toBe(files(a));
    expect({ ...b, files: 0 }).toEqual({ ...a, files: 0 });
    expect(b.container).toBe(true);
    for (const [bad] of pixels) expect.soft(bad).toBe(0);
  });
}
