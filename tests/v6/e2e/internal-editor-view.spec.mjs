// internal-editor-view (BUILD-PLAN W3.2): the editor view against the real host — page rows, at most three active
// canvases with density-aware backing sizes, zoom and pan through the wheel, the resolution resync after the gesture,
// Read/Edit, pull-to-add-page and the fast-scroll thumb — on a v6 container opened through the shared link (the
// container is built as in internal-doc.spec.mjs; 5.x fixtures need W3.4).
import zlib from 'node:zlib';
import { test, expect, seedSession, ANA } from '../mock/fixtures.mjs';

test.use({ serviceWorkers: 'block', deviceScaleFactor: 2, viewport: { width: 1280, height: 800 } });

const ASSET = 'c414cd0e204de974f73753c7e28d7638e7b3691bb8b1a2bab6b25bb7fed7ce77'; // SHA-256 of the image below, `session::FIXTURE_ASSET`
// A 1×1 PNG: the bytes of the photo asset.
const PNG = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==', 'base64');

/** A three-page PDF with `/Keywords` and embedded files, written object by object. */
function containerPdf({ keywords, attachments = [], pages = 3 }) {
  const chunks = [Buffer.from('%PDF-1.7\n%\xe2\xe3\xcf\xd3\n', 'latin1')], offsets = [];
  let size = chunks[0].length;
  const push = buffer => { chunks.push(buffer); size += buffer.length; };
  const object = (number, body, stream) => {
    offsets[number] = size;
    push(Buffer.from(`${number} 0 obj\n${body}\n`, 'latin1'));
    if (stream) { push(Buffer.from('stream\n', 'latin1')); push(stream); push(Buffer.from('\nendstream\n', 'latin1')); }
    push(Buffer.from('endobj\n', 'latin1'));
  };
  const first = 4, files = first + pages;
  const names = attachments.map((a, i) => `(${a.name}) ${files + i * 2} 0 R`).join(' ');
  object(1, `<< /Type /Catalog /Pages 2 0 R${attachments.length ? ` /Names << /EmbeddedFiles << /Names [${names}] >> >>` : ''} >>`);
  object(2, `<< /Type /Pages /Kids [${Array.from({ length: pages }, (_, i) => `${first + i} 0 R`).join(' ')}] /Count ${pages} >>`);
  object(3, `<< /Title (Cuaderno Digital) /Subject (Notas con S-Pen) /Creator (Cuaderno Digital App) /Keywords (${keywords}) >>`);
  for (let i = 0; i < pages; i++) object(first + i, '<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595.5 842.25] >>');
  attachments.forEach((a, i) => {
    object(files + i * 2, `<< /Type /Filespec /F (${a.name}) /UF (${a.name}) /EF << /F ${files + i * 2 + 1} 0 R >> >>`);
    object(files + i * 2 + 1, `<< /Type /EmbeddedFile /Length ${a.data.length} >>`, a.data);
  });
  const count = files + attachments.length * 2, xref = size;
  let table = `xref\n0 ${count}\n0000000000 65535 f \n`;
  for (let n = 1; n < count; n++) table += `${String(offsets[n]).padStart(10, '0')} 00000 n \n`;
  push(Buffer.from(`${table}trailer\n<< /Size ${count} /Root 1 0 R /Info 3 0 R >>\nstartxref\n${xref}\n%%EOF\n`, 'latin1'));
  return Buffer.concat(chunks);
}

const cmd = (page, name, args) => page.evaluate(([n, a]) => window.__IHN_TEST_API__.cmd(n, a), [name, args]);
async function open(page, url) {
  await page.goto(url);
  await page.waitForFunction(() => window.__IHN_TEST_API__);
  expect(await page.evaluate(() => window.__IHN_TEST_API__.ready())).toBe(true);
}
const opened = (page, id, ok = true) => expect.poll(async () => (await cmd(page, 'doc.open.state')).log.some(e => e[0] === id && e[1] === ok), { timeout: 15_000 }).toBe(true);
const settled = page => expect.poll(async () => { const s = await cmd(page, 'doc.open.state'); return !s.running; }, { timeout: 15_000 }).toBe(true);
const media = mock => mock.calls.filter(call => /alt=media/.test(call.url)).length;
/** The fixture document as a v6 container in Ana's Drive. */
async function seedContainer(page, mock, { id = 'v6-doc', permissions = [], fixture = 'fixture' } = {}) {
  await open(page, '/?e2e=1');
  const snapshot = Buffer.from(await cmd(page, 'doc.session.' + fixture), 'base64');
  const data = containerPdf({ keywords: `STROKES_Z:!;IHN6:${zlib.deflateSync(snapshot).toString('base64')}`, attachments: [{ name: `IHN6-${ASSET}`, data: PNG }] });
  mock.drive.addFile({ id, name: 'Fixture.pdf', owner: ANA, data, permissions, modifiedTime: '2026-10-29T09:00:00.000Z' });
  return { snapshot, size: data.length };
}


const state = page => cmd(page, 'editor.pages.state');
const view = page => cmd(page, 'editor.viewport.state');

test('rows, active canvases, zoom resync, read/edit and pull-to-add', async ({ page, context, mock, problems }) => {
  await seedSession(context, mock);
  await seedContainer(page, mock);
  await open(page, '/?drive=v6-doc&e2e=1');
  await opened(page, 'v6-doc');
  await settled(page);
  await expect(page.locator('.page-row')).toHaveCount(3);
  await expect(page.locator('#doc-title')).toHaveText('Fixture');
  await expect(page.locator('#editor-view')).toHaveClass(/read-only/);
  await expect(page.locator('#mode-toggle-label')).toHaveText('Read');
  await expect.poll(async () => (await state(page)).rows.filter(r => r.active && r.drawn).length).toBeGreaterThan(0);
  const s = await state(page);
  expect(s.rows.filter(r => r.active).length).toBeLessThanOrEqual(3);
  expect(s.rows[0]).toMatchObject({ active: true, px: [1588, 2246], scale: 2, lasso: [1072, 1516], cursor: [993, 1404] });
  await expect(page.locator('canvas.page-canvas[data-page="0"]')).toHaveAttribute('data-has-page-draw', '1');
  const v = await view(page);
  expect(v.zoom).toBe(1);
  expect(v.panY).toBe(20);
  // Centred column: (1280 - 794) / 2 - 30.
  expect(v.panX).toBe(213);
  await expect(page.locator('#canvas-container')).toHaveAttribute('style', /translate\(213px, 20px\) scale\(1\)/);
  await page.screenshot({ path: test.info().outputPath('opened.png') });

  // The fallback behind the ink must survive zoom without a second full-page JPEG.
  const canvas = page.locator('canvas.page-canvas[data-page="0"]');
  await expect(canvas).toHaveCSS('background-image', /icons\/bullet-page\.svg/);
  const samples = await canvas.evaluate(async el => {
    const img = new Image();
    img.src = el.style.backgroundImage.slice(5, -2);
    await img.decode();
    const ctx = new OffscreenCanvas(2100, 2970).getContext('2d', { willReadFrequently: true });
    ctx.drawImage(img, 0, 0, 2100, 2970);
    const rgb = (x, y) => Array.from(ctx.getImageData(x, y, 1, 1).data.slice(0, 3));
    return {
      dots: [rgb(200, 193), rgb(1900, 2693)], paper: rgb(225, 193),
      frame: rgb(150, 500), tick: rgb(250, 2768),
      palette: [1012, 1037, 1062, 1087].map(x => rgb(x, 2768)),
    };
  });
  for (const [r, g, b] of samples.dots) {
    expect(r).toBeLessThan(220);
    expect([g, b]).toEqual([r, r]);
  }
  expect(samples.paper).toEqual([255, 255, 255]);
  expect(samples.frame).toEqual([240, 219, 76]);
  expect(samples.tick).toEqual(samples.frame);
  expect(samples.palette).toEqual([[255, 0, 0], [0, 0, 0], [0, 0, 255], [110, 255, 18]]);
  await page.evaluate(() => {
    window.fullSizeJpegs = 0;
    const original = HTMLCanvasElement.prototype.toDataURL;
    HTMLCanvasElement.prototype.toDataURL = function (...args) {
      if (args[0] === 'image/jpeg' && this.width > 2000) window.fullSizeJpegs++;
      return original.apply(this, args);
    };
  });

  // Ctrl+wheel zooms about the mouse; after the gesture the active canvases are re-rastered at the new scale.
  await page.mouse.move(640, 400);
  for (let i = 0; i < 12; i++) { await page.keyboard.down('Control'); await page.mouse.wheel(0, -100); await page.keyboard.up('Control'); }
  await expect.poll(async () => (await view(page)).zoom).toBeGreaterThan(1.9);
  await expect.poll(async () => (await state(page)).rows.find(r => r.active).scale, { timeout: 5000 }).toBeGreaterThan(3.9);
  await page.screenshot({ path: test.info().outputPath('zoomed.png') });
  await expect(canvas).toHaveCSS('background-image', /icons\/bullet-page\.svg/);
  expect(await page.evaluate(() => window.fullSizeJpegs)).toBe(0);
  // Back to 0.5: clamped.
  for (let i = 0; i < 40; i++) { await page.keyboard.down('Control'); await page.mouse.wheel(0, 100); await page.keyboard.up('Control'); }
  await expect.poll(async () => (await view(page)).zoom).toBe(0.5);
  // At 50% on a 2× display each page unit covers one physical pixel, with a 1.5× backing.
  await expect.poll(async () => (await state(page)).rows.filter(r => r.active).length).toBe(2);
  await expect.poll(async () => (await state(page)).rows[0].scale).toBe(1.5);

  // Edit mode: the toggle, then a long scroll down past the end pulls a new page in.
  await page.click('#mode-toggle-btn');
  await expect(page.locator('#editor-view')).not.toHaveClass(/read-only/);
  await expect(page.locator('#mode-toggle-label')).toHaveText('Edit');
  await page.mouse.move(640, 400);
  let pending = false;
  for (let i = 0; i < 40 && !pending; i++) { await page.mouse.wheel(0, 120); pending = (await view(page)).pendingCreate; }
  expect(pending).toBe(true);
  await expect(page.locator('#add-page-indicator')).toHaveCSS('opacity', /^(1|0\.\d+)$/);
  await expect(page.locator('.page-row')).toHaveCount(4, { timeout: 5000 });
  await expect(page.locator('.page-wrapper[data-page="3"] .page-number')).toHaveText('4');
  expect((await cmd(page, 'doc.session.state')).pages).toBe(4);
  await page.screenshot({ path: test.info().outputPath('added.png') });
  expect(problems).toEqual([]);
});

test.describe('standard density', () => {
  test.use({ deviceScaleFactor: 1 });
  test('300% zoom gives one backing pixel per screen pixel', async ({ page, context, mock, problems }) => {
    await seedSession(context, mock);
    await seedContainer(page, mock);
    await open(page, '/?drive=v6-doc&e2e=1');
    await opened(page, 'v6-doc');
    await settled(page);
    const canvas = page.locator('canvas.page-canvas[data-page="0"]');
    await expect(canvas).toHaveAttribute('data-has-page-draw', '1');
    await expect.poll(async () => (await state(page)).rows[0].px).toEqual([1191, 1685]);
    await canvas.evaluate(el => {
      const draw = CanvasRenderingContext2D.prototype.drawImage;
      window.templateCopies = 0;
      CanvasRenderingContext2D.prototype.drawImage = function (src, ...args) {
        if (this.canvas === el && src instanceof HTMLCanvasElement &&
            src.width === el.width && src.height === el.height) window.templateCopies++;
        return draw.call(this, src, ...args);
      };
    });
    await page.mouse.move(640, 400);
    await page.keyboard.down('Control');
    // Chromium may combine wheel events delivered in one frame. Drive
    // to the zoom limit before measuring the actual backing size.
    for (let i = 0; i < 26 && (await view(page)).zoom < 3; i++) {
      await page.mouse.wheel(0, -100);
      await page.evaluate(() => new Promise(requestAnimationFrame));
    }
    await page.keyboard.up('Control');
    await expect.poll(async () => (await view(page)).zoom).toBe(3);
    await expect.poll(async () => (await state(page)).rows[0].px).toEqual([2382, 3369]);
    const size = await canvas.evaluate(el => {
      const box = el.getBoundingClientRect();
      return [el.width - Math.round(box.width), el.height - Math.round(box.height)];
    });
    expect(size).toEqual([0, 0]);
    const pixels = await canvas.evaluate(async (el, compare) => {
      const ctx = el.getContext('2d');
      const u = el.width / 21;
      const at = (x, y) => [...ctx.getImageData(x * u, y * u, 1, 1).data];
      let hash;
      if (compare) {
        const data = ctx.getImageData(0, 0, el.width, el.height).data;
        hash = [...new Uint8Array(await crypto.subtle.digest('SHA-256', data))].map(x => x.toString(16).padStart(2, '0')).join('');
      }
      return {copies: window.templateCopies, hash, paper:at(1,1), frame:at(1.5,10), dot:at(2,1.93),
        patches:[0,1,2,3].map(i => at(10.125 + 0.25*i,27.68))};
    }, !!process.env.IHN_ZOOM_REFERENCE);
    // Exact bitmap comparison is only meaningful with the same Chromium build and GPU.
    if (process.env.IHN_ZOOM_REFERENCE) expect(pixels.hash).toBe(process.env.IHN_ZOOM_REFERENCE);
    expect(pixels).toMatchObject({
      copies:0, paper:[255,255,255,255], frame:[240,219,76,255],
      patches:[[255,0,0,255],[0,0,0,255],[0,0,255,255],[110,255,18,255]]
    });
    expect(pixels.dot[0]).toBeGreaterThanOrEqual(168);
    expect(pixels.dot[0]).toBeLessThan(190);
    expect(pixels.dot).toEqual([pixels.dot[0], pixels.dot[0], pixels.dot[0], 255]);
    expect(problems).toEqual([]);
  });
});


test('adjacent dense pages both finish painting and keep their ink after a zoom', async ({ page, context, mock, problems }) => {
  await page.setViewportSize({ width: 1280, height: 1600 });
  await seedSession(context, mock);
  await seedContainer(page, mock, {fixture: 'dense-fixture'});
  await open(page, '/?drive=v6-doc&e2e=1');
  await opened(page, 'v6-doc');
  const complete = async () => {
    const s = await state(page);
    return !s.staged && s.rows.slice(0, 2).every(r => r.active && r.drawn);
  };
  await expect.poll(complete, { timeout: 10000 }).toBe(true);
  const checkInk = async () => {
    for (const i of [0, 1]) {
      const darkness = await page.locator('canvas.page-canvas[data-page="' + i + '"]').evaluate(canvas => {
        const scale = canvas.width / 794;
        const pixel = canvas.getContext('2d').getImageData(50 * scale, 240 * scale, 1, 1).data;
        return [...pixel];
      });
      expect(darkness[3]).toBe(255);
      expect(Math.max(...darkness.slice(0, 3))).toBeLessThan(80);
    }
  };
  await checkInk();
  // Every frame during a dense zoom must show the old ink or its
  // replacement. Neither page should be read back and stretched first.
  await page.evaluate(() => {
    const pages = [0,1].map(i => document.querySelector('canvas.page-canvas[data-page="'+i+'"]'));
    const status = window.zoomPaint = { copies:0, blank:0, samples:0, running:true };
    for (const C of [CanvasRenderingContext2D, globalThis.OffscreenCanvasRenderingContext2D].filter(Boolean)) {
      const draw = C.prototype.drawImage;
      C.prototype.drawImage = function(src, ...args) {
        if (status.running && (pages.includes(src) ||
            (pages.includes(this.canvas) && src.width === this.canvas.width && src.height === this.canvas.height))) status.copies++;
        return draw.call(this, src, ...args);
      };
    }
    const sample = () => {
      if (!status.running) return;
      for (let i = 0; i < pages.length; ++i) {
        const canvas = document.querySelector('canvas.page-canvas[data-page="'+i+'"]');
        if (!canvas) { status.blank++; continue; }
        const scale = canvas.width / 794;
        const pixel = canvas.getContext('2d').getImageData(50 * scale, 240 * scale, 1, 1).data;
        status.samples++;
        if (pixel[3] < 255 || Math.max(...pixel.slice(0,3)) >= 80) status.blank++;
      }
      requestAnimationFrame(sample);
    };
    requestAnimationFrame(sample);
  });
  await page.mouse.move(640, 1050);
  await page.keyboard.down('Control');
  for (let i = 0; i < 3; i++) await page.mouse.wheel(0, -100);
  await page.keyboard.up('Control');
  await expect.poll(async () => (await state(page)).rows.slice(0, 2).every(r => r.scale > 2)).toBe(true);
  await expect.poll(complete, { timeout: 10000 }).toBe(true);
  await checkInk();
  const paint = await page.evaluate(() => {
    window.zoomPaint.running = false;
    return window.zoomPaint;
  });
  expect(paint.samples).toBeGreaterThan(2);
  expect(paint).toMatchObject({copies:0, blank:0});
  // The replacement must receive pen events with the new scale, and keep the original ink.
  await page.click('#mode-toggle-btn');
  await expect(page.locator('#editor-view')).not.toHaveClass(/read-only/);
  const cdp = await context.newCDPSession(page);
  const before = (await cmd(page, 'doc.session.state')).live;
  const canvas = page.locator('canvas.page-canvas[data-page="0"]');
  await expect(canvas).toHaveCount(1);
  const box = await canvas.boundingBox();
  const point = {x: Math.round(box.x + box.width / 2), y: Math.round(box.y + box.height * 0.6)};
  const read = () => canvas.evaluate((el, {x,y}) => {
    const rect = el.getBoundingClientRect();
    const cx = (x - rect.x) * el.width / rect.width, cy = (y - rect.y) * el.height / rect.height;
    return Array.from(el.getContext('2d').getImageData(cx - 3, cy - 3, 7, 7).data);
  }, point);
  const original = await read();
  for (const [type, dx, buttons] of [['mousePressed',-35,1],['mouseMoved',0,1],['mouseMoved',35,1],['mouseReleased',35,0]]) {
    await cdp.send('Input.dispatchMouseEvent', {type, x:point.x+dx, y:point.y, button:'left', buttons, clickCount:1, pointerType:'pen', force:0.5});
  }
  await cdp.detach();
  await expect.poll(async () => (await cmd(page, 'doc.session.state')).live).toBe(before+1);
  expect(await read()).not.toEqual(original);
  await checkInk();
  expect(problems).toEqual([]);
});

test('scroll previews retain ink from both ends of a dense draw list', async ({ page, context, mock, problems }) => {
  await page.setViewportSize({ width: 1280, height: 1600 });
  await seedSession(context, mock);
  await seedContainer(page, mock, { fixture: 'dense-fixture' });
  await open(page, '/?drive=v6-doc&e2e=1');
  await opened(page, 'v6-doc');
  await expect.poll(async () => (await state(page)).rows.slice(0, 2).filter(r => r.preview).length, { timeout: 10000 }).toBe(2);
  const hits = await page.evaluate(async () => {
    let count = 0;
    for (const i of [0, 1]) {
      const url = window.__IHN_TEST_API__.cmd('editor.pages.preview', i);
      const image = new Image();
      image.src = url;
      await image.decode();
      const canvas = document.createElement('canvas');
      canvas.width = image.width;
      canvas.height = image.height;
      const ctx = canvas.getContext('2d');
      ctx.drawImage(image, 0, 0);
      // The fixture has 800 closely spaced horizontal lines beginning at y=30.
      const dark = y => Math.max(...ctx.getImageData(14, y, 1, 1).data.slice(0, 3)) < 110;
      if (dark(10) && dark(204)) count++;
    }
    return count;
  });
  expect(hits).toBeGreaterThanOrEqual(2);
  expect(problems).toEqual([]);
});

test('handwriting extends one scroll thumbnail, undo rebuilds the exact ink', async ({ page, context, mock, problems }) => {
  await seedSession(context, mock);
  await seedContainer(page, mock, { fixture: 'dense-fixture' });
  await page.addInitScript(() => {
    window.previews = [];
    const encode = HTMLCanvasElement.prototype.toBlob;
    HTMLCanvasElement.prototype.toBlob = function(done, type, quality) {
      if (type !== 'image/jpeg' || quality !== 0.65 || this.width !== 199 || this.height !== 281) {
        return encode.apply(this, arguments);
      }
      const entry = { canvas: this, url: this.toDataURL(type, quality) };
      window.previews.push(entry);
      const hold = window.holdNext;
      window.holdNext = false;
      return encode.call(this, blob => {
        if (!hold) return done(blob);
        // Keep a real JPEG in flight until the next generation is visible.
        window.finishOlder = () => new Promise(resolve => {
          const read = FileReader.prototype.readAsDataURL;
          FileReader.prototype.readAsDataURL = function(file) {
            if (file === blob) {
              FileReader.prototype.readAsDataURL = read;
              this.addEventListener('loadend', () => setTimeout(resolve, 0), { once: true });
            }
            return read.apply(this, arguments);
          };
          done(blob);
        });
      }, type, quality);
    };
  });
  await open(page, '/?drive=v6-doc&e2e=1');
  await opened(page, 'v6-doc');
  await expect.poll(async () => (await state(page)).rows.slice(0, 2).filter(r => r.preview).length).toBe(2);
  await page.click('#mode-toggle-btn');
  const box = await page.locator('canvas.page-canvas[data-page="0"]').boundingBox();
  const cdp = await context.newCDPSession(page);
  const mark = async (y) => {
    const n = await page.evaluate(() => window.previews.length);
    for (const [type, dx, buttons] of [['mousePressed',0,1],['mouseMoved',60,1],['mouseMoved',120,1],['mouseReleased',120,0]]) {
      await cdp.send('Input.dispatchMouseEvent', {type, x:box.x+420+dx, y:box.y+y, button:'left', buttons, clickCount:1, pointerType:'pen', force:0.8});
    }
    await expect.poll(() => page.evaluate(() => window.previews.length)).toBe(n + 1);
    return n;
  };
  const cached = () => cmd(page, 'editor.pages.preview', 0);
  const initial = await cached();
  await page.evaluate(() => { window.holdNext = true; });
  const first = await mark(300);
  await page.waitForFunction(() => window.finishOlder !== undefined);
  expect(await cached()).toBe(initial);
  const second = await mark(380);
  const expected = await page.evaluate(i => window.previews[i].url, second);
  await expect.poll(cached).toBe(expected);
  await page.evaluate(() => window.finishOlder());
  expect(await cached()).toBe(expected);
  await cdp.detach();
  await page.click('#btn-undo');
  await expect.poll(() => page.evaluate(() => window.previews.length)).toBe(second + 2);
  await expect.poll(cached).toBe(await page.evaluate(i => window.previews[i].url, first));
  expect(await page.evaluate(([i, j]) => {
    const { canvas, url } = window.previews[i], added = window.previews[j], undo = window.previews[j + 1];
    return { reused: added.canvas === canvas, changed: added.url !== url, restored: undo.url === url,
      rebuilt: undo.canvas !== canvas, released: !canvas.width && !canvas.height };
  }, [first, second])).toEqual({ reused: true, changed: true, restored: true, rebuilt: true, released: true });
  expect(problems).toEqual([]);
});
