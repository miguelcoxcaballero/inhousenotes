// Isolate the shipping zoom controls from canvas rasterization. Count unrelated
// work during pans and check that changing scale still updates the displayed value.
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { chromium } from 'playwright';

const source = await readFile(new URL('../../../host/entry.js', import.meta.url), 'utf8');
const controls = source.slice(source.indexOf('function initZoomAndA4Lock()'), source.lastIndexOf('boot().catch'));
const browser = await chromium.launch({ executablePath: process.env.IHN_CHROMIUM || undefined });
try {
  const page = await browser.newPage();
  await page.setContent('<section id="editor-view"><div id="canvas-viewport"><div id="canvas-container"><div class="page-wrapper"></div></div></div></section><button data-ih-zoom="btn"></button><div data-ih-zoom="menu"><input data-ih-zoom="slider" type="range" min="50" max="250"><span data-ih-zoom="value"></span></div>');
  await page.addScriptTag({ content: controls + '\ninitZoomAndA4Lock();' });
  const result = await page.evaluate(async () => {
    const viewport = document.querySelector('#canvas-viewport');
    const canvas = document.querySelector('#canvas-container');
    const value = document.querySelector('[data-ih-zoom="value"]');
    let reads = 0, writes = 0;
    const width = Object.getOwnPropertyDescriptor(Element.prototype, 'clientWidth').get;
    Object.defineProperty(viewport, 'clientWidth', { get() { reads++; return width.call(this); } });
    new MutationObserver(records => writes += records.length).observe(value, { childList: true });
    for (let x = 1; x <= 240; x++) {
      canvas.style.transform = 'translate(' + x + 'px, 0px) scale(1)';
      await Promise.resolve();
    }
    await Promise.resolve();
    const pan = { reads, writes };
    canvas.style.transform = 'translate(240px, 0px) scale(1.5)';
    await Promise.resolve();
    return { pan, zoom: value.textContent };
  });
  console.log(JSON.stringify(result));
  assert.equal(result.zoom, '150%');
  assert.deepEqual(result.pan, { reads: 0, writes: 0 });
} finally { await browser.close(); }
