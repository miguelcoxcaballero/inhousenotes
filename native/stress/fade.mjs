// Same two-layer experiment and candidate as src/fade.rs, in Chromium.
import assert from 'node:assert/strict';
import fs from 'node:fs/promises';
import { chromium } from 'playwright';

const candidate = process.argv[2] === '--candidate';
assert.ok(candidate || process.argv[2] === undefined);
const read = file => fs.readFile(new URL(file, import.meta.url), 'utf8');
const notes = await read('../../index.html');
const layers = [...notes.matchAll(/<style(?:\s[^>]*)?>([\s\S]*?)<\/style>/gi)].map(m => m[1]).join('\n');
assert.ok(layers.includes('#loading-overlay'));
const css = layers + (candidate ? await read('./fixtures/loading-fade.css') : '');
const browser = await chromium.launch({ executablePath: process.env.IHN_CHROMIUM, headless: true });
try {
  const page = await browser.newPage({ viewport: { width: 800, height: 1100 } });
  await page.route('**/*', route => route.abort());
  await page.setContent('<html><body>' +
    '<canvas id="paper" style="position:fixed;left:0;top:0;width:800px;height:1100px"></canvas>' +
    '<div id="loading-overlay" class="visible"></div></body></html>');
  await page.addStyleTag({ content: css });
  const result = await page.evaluate(() => {
    const target = () => document.elementFromPoint(170, 340)?.id;
    const overlay = document.getElementById('loading-overlay');
    const loading = target();
    overlay.classList.add('fading-out');
    overlay.classList.remove('visible');
    const animations = overlay.getAnimations();
    for (const a of animations) a.pause();
    const times = [1, 90, 180, 250, 280, 300, 320, 360, 450];
    const contacts = times.map(ms => {
      for (const a of animations) a.currentTime = ms;
      return { ms, target: target(), opacity: Number(getComputedStyle(overlay).opacity) };
    });
    return { loading, contacts };
  });
  console.log(JSON.stringify({ candidate, version: browser.version(), ...result }, null, 2));
  assert.equal(result.loading, 'loading-overlay');
  assert.ok(result.contacts.some(c => c.opacity > 0 && c.opacity < 1), 'no fade was exercised');
  assert.ok(result.contacts.every(c => c.target === 'paper'), 'the loading overlay still blocks the page during fade-out');
} finally { await browser.close(); }
