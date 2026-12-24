// Renders the reference pictures of RenderTest with Chromium: `node ref.mjs <repo> <out dir>`.
import { createRequire } from 'node:module';
import { readFileSync, mkdirSync, readdirSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
const [repo, out] = process.argv.slice(2);
const { chromium } = createRequire(join(repo, 'package.json'))('playwright');
const here = dirname(fileURLToPath(import.meta.url));
mkdirSync(out, { recursive: true });
const face = (family, weight, i) => `@font-face{font-family:'${family}';font-weight:${weight};src:url(data:font/ttf;base64,${readFileSync(join(repo, 'vendor/fonts', `ui-${i}.ttf`)).toString('base64')})}`;
const fonts = [['Comfortaa', 400, 0], ['Comfortaa', 500, 1], ['Comfortaa', 600, 2], ['Comfortaa', 700, 3], ['DM Sans', 400, 4], ['DM Sans', 500, 5], ['DM Sans', 600, 6]].map(a => face(...a)).join('');
const browser = await chromium.launch({ executablePath: process.env.IHN_CHROMIUM ?? '/opt/pw-browsers/chromium_headless_shell' });
for (const f of readdirSync(here).filter(f => f.endsWith('.html'))) {
  const page = await browser.newPage({ viewport: { width: 400, height: 600 }, deviceScaleFactor: 2 });
  await page.setContent(`<style>${fonts}*{margin:0;padding:0;box-sizing:border-box}body{width:400px;height:600px;position:relative;overflow:hidden}body *{position:absolute}</style>` + readFileSync(join(here, f), 'utf8'));
  await page.evaluate(async () => { await document.fonts.ready; await Promise.all([...document.fonts].map(f => f.load())); await (window.ready ?? 0); });
  await page.screenshot({ path: join(out, f.replace('.html', '.png')) });
  const widths = await page.evaluate(() => [...document.querySelectorAll('[data-t]')].map(e => [e.dataset.t, e.getBoundingClientRect().width]));
  if (widths.length) writeFileSync(join(out, f.replace('.html', '.json')), JSON.stringify(Object.fromEntries(widths)));
  await page.close();
}
await browser.close();
