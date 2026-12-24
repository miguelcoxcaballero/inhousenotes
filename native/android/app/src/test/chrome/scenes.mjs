// The reference pictures of SceneTest: `node scenes.mjs <repo> <dumps> <out dir>`. The canvas commands that Rust makes for
// the scenes of tests/v6/fixtures/traces (`IHN_CMD_DUMP=<dumps> cargo test -p ihn-core render::tests`) go through
// host/canvas.js in Chromium; every canvas of the page and every encoded picture is written as <scene>-<name>.png.
import { createRequire } from 'node:module';
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
const [repo, dumps, out] = process.argv.slice(2);
const { chromium } = createRequire(join(repo, 'package.json'))('playwright');
const SCENES = ['thumbnails', 'ink-pen', 'ink-highlighter', 'page-preview', 'scroll-preview', 'dense-page-erase'];
mkdirSync(out, { recursive: true });
const browser = await chromium.launch({ executablePath: process.env.IHN_CHROMIUM ?? '/opt/pw-browsers/chromium_headless_shell' });
for (const scene of SCENES) {
  const page = await browser.newPage();
  await page.route('**/*', r => r.request().url().endsWith('/canvas.js')
    ? r.fulfill({ contentType: 'text/javascript', body: readFileSync(join(repo, 'host/canvas.js')) })
    : r.fulfill({ contentType: 'text/html', body: '<!doctype html><body>' }));
  await page.goto('http://scene.test/');
  const pictures = await page.evaluate(async ({ dom, segments }) => {
    const nodes = new Map(), answers = new Map();
    for (const [handle, , width, height] of dom) nodes.set(handle, Object.assign(document.createElement('canvas'), { width, height }));
    let memory = new ArrayBuffer(0);
    const blobs = [null], text = new TextDecoder();
    const host = {
      view: () => new DataView(memory), u8: (p, n) => new Uint8Array(memory, p, n), node: h => nodes.get(h) || null,
      obj: () => null, hold: o => (o ? blobs.push(o) - 1 : 0),
      io: (req, status, obj, bytes) => answers.set(req, obj ? blobs[obj] : text.decode(bytes))
    };
    const run = (await import('/canvas.js')).default(host)[2 << 8 | 1];
    const all = segments.map(s => Uint8Array.from(atob(s), c => c.charCodeAt(0)));
    for (const bytes of all) {
      memory = new ArrayBuffer(bytes.length + 4);
      new DataView(memory).setUint32(0, bytes.length, true);
      new Uint8Array(memory, 4).set(bytes);
      run({ p: 4 });
    }
    for (let last = -1, same = 0; same < 10; await new Promise(r => setTimeout(r, 100))) { same = answers.size === last ? same + 1 : 0; last = answers.size; }
    const list = [...nodes].map(([handle, c]) => [`canvas-${handle}`, c.toDataURL('image/png')]);
    for (const [req, a] of answers) {
      const image = await createImageBitmap(typeof a === 'string' ? await (await fetch(a)).blob() : a);
      const c = Object.assign(document.createElement('canvas'), { width: image.width, height: image.height });
      c.getContext('2d').drawImage(image, 0, 0);
      list.push([`encoded-${req}`, c.toDataURL('image/png')]);
    }
    return list;
  }, JSON.parse(readFileSync(join(dumps, `${scene}.json`), 'utf8')));
  for (const [name, url] of pictures) writeFileSync(join(out, `${scene}-${name}.png`), Buffer.from(url.split(',')[1], 'base64'));
  console.log(scene, pictures.map(p => p[0]).join(' '));
  await page.close();
}
await browser.close();
