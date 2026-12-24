// 04d-pen-pressure (W7): the S Pen side button erases while held without changing the toolbar tool, and (6.2.1) pen
// ink follows the stylus pressure only slightly — on the v6 fixture container of 04-ink.
import zlib from 'node:zlib';
import { holdLongPen, liftLongPen, replayModes, splitReplayModes, repeatReplayModes, replayPenArcs } from '../fixtures/pen.mjs';
import { test, expect, seedSession, ANA } from '../mock/fixtures.mjs';

test.use({ serviceWorkers: 'block', viewport: { width: 1280, height: 800 } });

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
/** The fixture document as a v6 container in Ana's Drive. */
async function seedContainer(page, mock, { id = 'v6-doc', permissions = [] } = {}) {
  await open(page, '/?e2e=1');
  const snapshot = Buffer.from(await cmd(page, 'doc.session.fixture'), 'base64');
  const data = containerPdf({ keywords: `STROKES_Z:!;IHN6:${zlib.deflateSync(snapshot).toString('base64')}`, attachments: [{ name: `IHN6-${ASSET}`, data: PNG }] });
  mock.drive.addFile({ id, name: 'Fixture.pdf', owner: ANA, data, permissions, modifiedTime: '2026-10-29T09:00:00.000Z' });
  return { snapshot, size: data.length };
}


const session = page => cmd(page, 'doc.session.state');
const history = page => cmd(page, 'editor.history.state');
const state = page => cmd(page, 'editor.pages.state');

/** A stylus stroke through CDP: `points` are [x, y, force] in CSS px; `buttons` 3 = tip + side button. */
async function pen(cdp, points, buttons = 1) {
  const send = (type, p, b) => cdp.send('Input.dispatchMouseEvent', { type, x: p[0], y: p[1], button: 'left', buttons: b, clickCount: 1, pointerType: 'pen', force: p[2] ?? 0.5 });
  await send('mousePressed', points[0], buttons);
  for (const p of points.slice(1)) await send('mouseMoved', p, buttons);
  await send('mouseReleased', points.at(-1), 0);
}

/** Handwriting-like loops: `n` loops from (x, y), `force(t)` along the stroke (t in 0..1). */
function loops(at, x, y, n, force) {
  const out = [];
  const steps = 40 * n;
  for (let i = 0; i <= steps; i++) {
    const t = i / steps, a = t * n * 2 * Math.PI;
    out.push([...at(x + t * n * 46 + 14 * Math.sin(a), y - 22 * Math.sin(a / 2) ** 2 + 8 * Math.cos(a)), force(t)]);
  }
  return out;
}

/** Width of the ink on page-1's bitmap along the vertical line x (page px): the count of inked pixels. */
const inkHeight = (page, x, y0, y1) => page.evaluate(([x, y0, y1]) => {
  const c = document.querySelector('canvas.page-canvas[data-page="0"]');
  const s = c.width / 794;
  const data = c.getContext('2d').getImageData(Math.round(x * s), Math.round(y0 * s), 1, Math.round((y1 - y0) * s)).data;
  let n = 0;
  for (let i = 0; i < data.length; i += 4) if (data[i] < 160 && data[i + 3] > 128) n++;
  return n / s;
}, [x, y0, y1]);

test('the side button erases; pen width follows pressure slightly', async ({ page, context, mock, problems }) => {
  await seedSession(context, mock);
  await seedContainer(page, mock);
  await open(page, '/?drive=v6-doc&e2e=1');
  await opened(page, 'v6-doc');
  await settled(page);
  await expect.poll(async () => (await state(page)).rows.filter(r => r.active && r.drawn).length).toBeGreaterThan(0);
  await page.click('#mode-toggle-btn');
  await expect(page.locator('#editor-view')).not.toHaveClass(/read-only/);
  const base = (await session(page)).live;
  const box = await page.locator('canvas.page-canvas[data-page="0"]').boundingBox();
  const at = (x, y) => [box.x + x * box.width / 794, box.y + y * box.height / 1123];
  const cdp = await context.newCDPSession(page);

  // A light and a heavy line; the light one is erased below.
  const line = (y, f) => Array.from({ length: 29 }, (_, i) => [...at(120 + i * 10, y), f + 0.05 * Math.sin(i)]);
  await pen(cdp, line(260, 0.12));
  await pen(cdp, line(340, 0.9));
  await expect.poll(async () => (await session(page)).live).toBe(base + 2);
  // 6.2.1: the width follows the pressure only slightly (×0.85–×1.15).
  const [light, heavy] = [await inkHeight(page, 260, 250, 270), await inkHeight(page, 260, 330, 350)];
  expect(heavy).toBeGreaterThanOrEqual(light);
  expect(heavy - light).toBeLessThan(1.5);

  // S Pen side button: pressed in the air (a pointerdown with buttons 2 and no pressure), then the tip touches (a
  // chorded move, buttons 3), sweeps across the light line, lifts (buttons 2) and the button is released.
  const tool = await cmd(page, 'editor.input.state');
  const mouse = (type, p, button, buttons, force) => cdp.send('Input.dispatchMouseEvent', { type, x: p[0], y: p[1], button, buttons, clickCount: 1, pointerType: 'pen', force });
  await mouse('mouseMoved', at(260, 230), 'none', 0, 0);
  await mouse('mousePressed', at(260, 230), 'right', 2, 0);
  expect((await cmd(page, 'editor.input.state')).contact).toBe(false);
  await mouse('mousePressed', at(260, 240), 'left', 3, 0.5);
  for (let y = 245; y <= 280; y += 5) await mouse('mouseMoved', at(260, y), 'left', 3, 0.5);
  expect((await cmd(page, 'editor.input.state')).contact).toBe(true);
  await mouse('mouseReleased', at(260, 280), 'left', 2, 0);
  await mouse('mouseReleased', at(260, 280), 'right', 0, 0);
  await expect.poll(() => inkHeight(page, 260, 250, 270)).toBe(0);
  expect((await cmd(page, 'editor.input.state')).tool).toBe(tool.tool);
  expect((await cmd(page, 'editor.input.state')).contact).toBe(false);
  await page.screenshot({ path: test.info().outputPath('side-button.png'), clip: { x: at(90, 220)[0], y: at(90, 220)[1], width: box.width * 420 / 794, height: box.height * 280 / 1123 } });
  // Released: the pen writes again.
  await pen(cdp, [[...at(480, 300), 0.5], [...at(700, 300), 0.5]]);
  await expect.poll(() => inkHeight(page, 600, 290, 310)).toBeGreaterThan(1);
  expect(problems).toEqual([]);
});

test('a bundled raw pen update preserves the bend before pointermove', async ({ page, context, mock, problems }) => {
  await seedSession(context, mock);
  await seedContainer(page, mock);
  await open(page, '/?drive=v6-doc&e2e=1');
  await opened(page, 'v6-doc');
  await settled(page);
  await page.click('#mode-toggle-btn');
  await expect(page.locator('#editor-view')).not.toHaveClass(/read-only/);
  const base = (await session(page)).live;
  const canvas = page.locator('canvas.page-canvas[data-page="0"]');
  const painted = await canvas.evaluate(node => {
    const rect = node.getBoundingClientRect();
    const point = (type, x, y) => new PointerEvent(type, {
      pointerId: 7, pointerType: 'pen', isPrimary: true, bubbles: true,
      buttons: type === 'pointerup' ? 0 : 1, pressure: type === 'pointerup' ? 0 : 0.5,
      clientX: rect.x + x * rect.width / 794, clientY: rect.y + y * rect.height / 1123
    });
    node.dispatchEvent(point('pointerdown', 180, 400));
    const count = () => window.__IHN_TEST_API__.cmd('editor.pen.state').frames;
    const before = count();
    const samples = [[220, 320], [250, 320], [280, 320], [310, 320], [340, 320], [380, 400]]
      .map(([x, y]) => point('pointerrawupdate', x, y));
    const raw = samples.at(-1);
    Object.defineProperty(raw, 'getCoalescedEvents', { value: () => samples });
    node.dispatchEvent(raw);
    const frames = count() - before;
    node.dispatchEvent(point('pointerup', 380, 400));
    return frames;
  });
  expect(painted).toBe(1);
  await expect.poll(async () => (await session(page)).live).toBe(base + 1);
  await expect.poll(() => inkHeight(page, 280, 310, 330)).toBeGreaterThan(0);
  expect(await inkHeight(page, 280, 390, 410)).toBe(0);
  expect(problems).toEqual([]);
});

for (const backend of ['canvas', 'no transfer API', 'context loss']) {
  test(`live pressure ink stays under the pen across tile boundaries and commits on lift (${backend})`, async ({ page, context, mock, problems }) => {
    await page.addInitScript(backend => {
      if (backend === 'no transfer API') HTMLCanvasElement.prototype.transferControlToOffscreen = undefined;
    }, backend);
    await seedSession(context, mock);
    await seedContainer(page, mock);
    await open(page, '/?drive=v6-doc&e2e=1');
    await opened(page, 'v6-doc');
    await settled(page);
    await page.click('#mode-toggle-btn');
    const canvas = page.locator('canvas.page-canvas[data-page="0"]');
    await expect(canvas).toHaveAttribute('data-has-page-draw', '1');
    const box = await canvas.boundingBox();
    const base = (await session(page)).live;
    const cdp = await context.newCDPSession(page);
    const event = (type, x) => cdp.send('Input.dispatchMouseEvent', { type, x: box.x + x * box.width / 794,
      y: box.y + 340 * box.height / 1123, button: 'left', buttons: type === 'mouseReleased' ? 0 : 1,
      clickCount: 1, pointerType: 'pen', force: type === 'mouseReleased' ? 0 : 0.5 + 0.35 * Math.sin(x / 6) });
    const tile = page.locator('.page-wrapper[data-page="0"] canvas.pen-tile');
    const livePixel = x => tile.evaluate((el, x) => {
      const page = el.parentElement.querySelector('.page-canvas').getBoundingClientRect();
      const rect = el.getBoundingClientRect();
      const px = (page.left + x * page.width / 794 - rect.left) * el.width / rect.width;
      const py = (page.top + 340 * page.height / 1123 - rect.top) * el.height / rect.height;
      // Inspect the same surface the compositor displays.
      const dest = document.createElement('canvas');
      dest.width = dest.height = 1;
      const ctx = dest.getContext('2d');
      ctx.drawImage(el, Math.floor(px), Math.floor(py), 1, 1, 0, 0, 1, 1);
      return ctx.getImageData(0, 0, 1, 1).data[3];
    }, x);
    // Entering edit mode should pay the binding cost before the first sample.
    await expect(tile).toBeAttached();
    await expect(tile).toBeHidden();
    await event('mousePressed', 120);
    await expect(tile).toBeVisible();
    await expect.poll(() => livePixel(120)).toBeGreaterThan(128);
    if (backend === 'context loss') await tile.evaluate(el => el.dispatchEvent(new Event('contextlost')));
    for (let x = 124; x <= 172; x += 4) await event('mouseMoved', x);
    await expect.poll(() => livePixel(156)).toBeGreaterThan(128);
    expect(await inkHeight(page, 156, 335, 345)).toBe(0);
    for (let x = 176; x <= 260; x += 4) await event('mouseMoved', x);
    await expect.poll(() => livePixel(252)).toBeGreaterThan(128);
    expect(await inkHeight(page, 156, 335, 345)).toBeGreaterThan(0);
    // A single event longer than the small preview falls back to the full cursor.
    await event('mouseMoved', 540);
    const cursor = page.locator('.page-wrapper[data-page="0"] canvas.cursor-overlay');
    await expect(tile).toBeHidden();
    await expect(cursor).toBeVisible();
    // Resume using the small surface during the same contact. The long
    // segment becomes permanent and the previous cursor leaves no pixels.
    await event('mouseMoved', 544);
    await expect(tile).toBeVisible();
    await expect(cursor).toBeHidden();
    await expect.poll(() => livePixel(543)).toBeGreaterThan(128);
    expect(await inkHeight(page, 470, 335, 345)).toBeGreaterThan(0);
    expect(await cursor.evaluate(el => {
      const row = Math.round(el.height * 340 / 1123);
      return el.getContext('2d').getImageData(0, row - 3, el.width, 7).data.some((v, i) => i % 4 === 3 && v);
    })).toBe(false);
    await event('mouseReleased', 548);
    await expect.poll(async () => (await session(page)).live).toBe(base + 1);
    for (const x of [128, 156, 196, 212, 252, 310, 470, 540]) {
      expect(await inkHeight(page, x, 335, 345)).toBeGreaterThan(0);
    }
    await event('mousePressed', 580);
    await expect(tile).toBeVisible();
    await expect.poll(() => livePixel(580)).toBeGreaterThan(128);
    await event('mouseReleased', 580);
    await expect(tile).toBeHidden();
    expect(await inkHeight(page, 580, 335, 345)).toBeGreaterThan(0);
    await expect.poll(async () => (await session(page)).live).toBe(base + 2);
    // Reuse the same surface before the browser gets a chance to present the first tap.
    // The pending cleanup must not erase the next contact.
    await canvas.evaluate(async node => {
      const rect = node.getBoundingClientRect();
      const send = (type, x) => node.dispatchEvent(new PointerEvent(type, {
        pointerId: 7, pointerType: 'pen', isPrimary: true, bubbles: true,
        buttons: type === 'pointerup' ? 0 : 1, pressure: type === 'pointerup' ? 0 : 0.6,
        clientX: rect.x + x * rect.width / 794, clientY: rect.y + 340 * rect.height / 1123
      }));
      send('pointerdown', 600);
      send('pointerup', 600);
      send('pointerdown', 630);
      window.endTap = () => send('pointerup', 630);
      for (let i = 0; i < 4; i++) await new Promise(requestAnimationFrame);
    });
    await expect.poll(() => livePixel(630)).toBeGreaterThan(128);
    await page.evaluate(() => window.endTap());
    await expect.poll(async () => (await session(page)).live).toBe(base + 4);
    for (const x of [600, 630]) expect(await inkHeight(page, x, 335, 345)).toBeGreaterThan(0);
    expect(problems).toEqual([]);
  });
}

test('one continuous pressure stroke keeps all 4097 samples and resets for the next contact', async ({ page, context, mock, problems }) => {
  await seedSession(context, mock);
  await seedContainer(page, mock);
  await open(page, '/?drive=v6-doc&e2e=1');
  await opened(page, 'v6-doc');
  await settled(page);
  await page.click('#mode-toggle-btn');
  const canvas = page.locator('canvas.page-canvas[data-page="0"]');
  await expect(canvas).toHaveAttribute('data-has-page-draw', '1');
  const base = (await session(page)).live;
  const before = await cmd(page, 'editor.pen.state');
  await canvas.evaluate(holdLongPen);
  const held = await cmd(page, 'editor.pen.state');
  expect(held).toMatchObject({ active: true, points: 4097 });
  expect(held.frames - before.frames).toBeGreaterThan(100);
  for (const x of [140, 320, 570]) expect(await inkHeight(page, x, 330, 380)).toBeGreaterThan(0);
  await canvas.evaluate(liftLongPen);
  await canvas.evaluate(node => {
    const rect = node.getBoundingClientRect();
    const point = (type, x, y) => new PointerEvent(type, {
      pointerId: 7, pointerType: 'pen', isPrimary: true, bubbles: true,
      buttons: type === 'pointerup' ? 0 : 1, pressure: 0.5,
      clientX: rect.left + x * rect.width / 794, clientY: rect.top + y * rect.height / 1123
    });
    node.dispatchEvent(point('pointerdown', 200, 425));
    node.dispatchEvent(point('pointermove', 280, 425));
    node.dispatchEvent(point('pointerup', 280, 425));
  });
  await expect.poll(async () => (await session(page)).live).toBe(base + 2);
  expect(await inkHeight(page, 630, 330, 380)).toBeGreaterThan(0);
  expect(await inkHeight(page, 240, 415, 435)).toBeGreaterThan(0);
  expect(problems).toEqual([]);
});

test('the canvas handles a pen release once and a missed release still reaches the document fallback', async ({ page, context, mock, problems }) => {
  await seedSession(context, mock);
  await seedContainer(page, mock);
  await open(page, '/?drive=v6-doc&e2e=1');
  await opened(page, 'v6-doc');
  await settled(page);
  await page.click('#mode-toggle-btn');
  const canvas = page.locator('canvas.page-canvas[data-page="0"]');
  await expect(canvas).toHaveAttribute('data-has-page-draw', '1');
  const base = (await session(page)).live;
  await page.evaluate(() => {
    window.releases = [];
    document.addEventListener('pointerup', e => window.releases.push(e.pointerId));
  });
  const box = await canvas.boundingBox();
  const cdp = await context.newCDPSession(page);
  await pen(cdp, [[box.x + 120, box.y + 250, 0.6], [box.x + 230, box.y + 250, 0.6]]);
  expect(await page.evaluate(() => window.releases)).toEqual([]);
  await expect.poll(async () => (await session(page)).live).toBe(base + 1);
  // A synthetic pen cannot be captured, so the release may land outside.
  const { reads, position } = await canvas.evaluate(el => {
    const rect = el.getBoundingClientRect();
    const event = (type, x, buttons) => new PointerEvent(type, { bubbles: true, pointerId: 99,
      pointerType: 'pen', isPrimary: true, clientX: rect.x + x, clientY: rect.y + 310,
      buttons, pressure: buttons ? 0.6 : 0 });
    // The host serializes pressure once per trip across the wasm boundary.
    const down = event('pointerdown', 120, 1);
    const pressure = down.pressure;
    let reads = 0;
    Object.defineProperty(down, 'pressure', { get() { ++reads; return pressure; } });
    el.dispatchEvent(down);
    document.dispatchEvent(event('pointerup', 200, 0));
    el.dispatchEvent(event('pointerup', 200, 0));
    return { reads, position: [down.clientX, down.clientY] };
  });
  expect(reads).toBe(1);
  expect((await cmd(page, 'editor.images.state')).last).toEqual(position);
  expect(await page.evaluate(() => window.releases)).toEqual([99, 99]);
  // The capture listener still owns pen contacts outside the drawing surface.
  await page.evaluate(() => {
    for (const type of ['pointerdown', 'pointerup']) document.body.dispatchEvent(new PointerEvent(type, {
      bubbles: true, pointerId: 100, pointerType: 'pen', clientX: 24, clientY: 28,
      buttons: type === 'pointerdown' ? 1 : 0
    }));
  });
  expect((await cmd(page, 'editor.images.state')).last).toEqual([24, 28]);
  expect((await cmd(page, 'editor.input.state')).contact).toBe(false);
  await expect.poll(async () => (await session(page)).live).toBe(base + 2);
  expect(problems).toEqual([]);
});

test('each matching raw and move sample enters the editor once without dropping move-only ink', async ({ page, context, mock, problems }) => {
  await seedSession(context, mock);
  await seedContainer(page, mock);
  await open(page, '/?drive=v6-doc&e2e=1');
  await opened(page, 'v6-doc');
  await settled(page);
  await page.click('#mode-toggle-btn');
  const canvas = page.locator('canvas.page-canvas[data-page="0"]');
  await expect(canvas).toHaveAttribute('data-has-page-draw', '1');
  const cdp = await context.newCDPSession(page);
  const box = await canvas.boundingBox();
  await canvas.evaluate(el => {
    window.probes = [];
    for (const kind of ['pointerrawupdate', 'pointermove']) el.addEventListener(kind, e => {
      const row = s => [s.timeStamp, s.clientX, s.clientY, s.buttons, s.pressure];
      window.probes.push([kind, row(e), e.getCoalescedEvents().map(row)]);
    });
  });
  const point = (type, x) => cdp.send('Input.dispatchMouseEvent', { type, x: box.x + x * box.width / 794,
    y: box.y + 345 * box.height / 1123, button: 'left', buttons: type === 'mouseReleased' ? 0 : 1,
    clickCount: 1, pointerType: 'pen', force: type === 'mouseReleased' ? 0 : 0.6 });
  const before = await cmd(page, 'editor.input.state');
  await point('mousePressed', 100);
  for (let x = 102; x <= 300; x += 2) await point('mouseMoved', x);
  await point('mouseReleased', 300);
  const after = await cmd(page, 'editor.input.state');
  const probes = await page.evaluate(() => window.probes);
  // Check pairs actually delivered by the browser. A driver without raw
  // events must still work, but would not exercise the optimization here.
  const pairs = probes.filter(([kind, sample, group], i) => kind === 'pointermove' && group.length <= 1
    && probes[i - 1]?.[0] === 'pointerrawupdate' && JSON.stringify(sample) === JSON.stringify(probes[i - 1][1]));
  expect(pairs.length).toBeGreaterThan(50);
  expect(after.events - before.events).toBe(2 + probes.length - pairs.length);
  expect(await inkHeight(page, 180, 335, 355)).toBeGreaterThan(0);
  // A move with a new intermediate point must survive even if the device
  // reports the same endpoint, pressure and timestamp as the raw update.
  await canvas.evaluate(el => {
    const rect = el.getBoundingClientRect();
    const t = performance.now();
    const event = (type, x, y) => {
      const e = new PointerEvent(type, { bubbles: true, pointerId: 7, pointerType: 'pen', isPrimary: true,
        clientX: rect.x + x * rect.width / 794, clientY: rect.y + y * rect.height / 1123,
        buttons: type === 'pointerup' ? 0 : 1, pressure: type === 'pointerup' ? 0 : 0.6 });
      Object.defineProperty(e, 'timeStamp', { value: t });
      return e;
    };
    el.dispatchEvent(event('pointerdown', 320, 420));
    el.dispatchEvent(event('pointerrawupdate', 350, 420));
    const move = event('pointermove', 350, 420);
    Object.defineProperty(move, 'getCoalescedEvents', { value: () => [event('pointermove', 350, 380), move] });
    el.dispatchEvent(move);
    el.dispatchEvent(event('pointermove', 390, 420));
    el.dispatchEvent(event('pointerup', 390, 420));
  });
  expect(await inkHeight(page, 350, 375, 405)).toBeGreaterThan(0);
  expect(await inkHeight(page, 375, 405, 435)).toBeGreaterThan(0);
  expect(problems).toEqual([]);
});

test('hover and pan skip ink sampling but the first hover recovers a missing pen release', async ({ page, context, mock, problems }) => {
  await seedSession(context, mock);
  await seedContainer(page, mock);
  await open(page, '/?drive=v6-doc&e2e=1');
  await opened(page, 'v6-doc');
  await settled(page);
  await page.click('#mode-toggle-btn');
  const canvas = page.locator('canvas.page-canvas[data-page="0"]');
  await expect(canvas).toHaveAttribute('data-has-page-draw', '1');
  const initial = (await session(page)).live;
  const counts = await canvas.evaluate(el => {
    const rect = el.getBoundingClientRect();
    let reads = 0;
    const event = (type, x, buttons, pointerType = 'pen') => {
      const e = new PointerEvent(type, { pointerType, pointerId: 7, isPrimary: true,
        bubbles: true, cancelable: true, buttons, pressure: buttons & 1 ? 0.6 : 0,
        clientX: rect.x + x * rect.width / 794, clientY: rect.y + 340 * rect.height / 1123 });
      Object.defineProperty(e, 'getCoalescedEvents', { value: () => { reads++; return []; } });
      el.dispatchEvent(e);
    };
    const hover = () => {
      reads = 0;
      for (let i = 0; i < 120; i++) event('pointermove', 100 + i, 0);
      return reads;
    };
    const idle = hover();
    reads = 0;
    event('pointerdown', 180, 1, 'touch');
    event('pointermove', 183, 1, 'touch');
    event('pointerup', 183, 0, 'touch');
    const pan = reads;
    event('pointerdown', 140, 1);
    event('pointermove', 220, 1);
    // An in-air move without an up must still reach the active contact once.
    event('pointermove', 260, 0);
    return { idle, pan, after: hover() };
  });
  expect(counts).toEqual({ idle: 0, pan: 0, after: 0 });
  await expect.poll(async () => (await session(page)).live).toBe(initial + 1);
  expect(await inkHeight(page, 180, 335, 345)).toBeGreaterThan(0);
  expect(problems).toEqual([]);
});

test('a relocated pen preview never exposes the previous line at the new tip', async ({ page, context, mock, problems }) => {
  await seedSession(context, mock);
  await seedContainer(page, mock);
  await open(page, '/?drive=v6-doc&e2e=1');
  await opened(page, 'v6-doc');
  await settled(page);
  await page.click('#mode-toggle-btn');
  const canvas = page.locator('canvas.page-canvas[data-page="0"]');
  await expect(canvas).toHaveAttribute('data-has-page-draw', '1');
  const base = (await session(page)).live;
  const samples = await canvas.evaluate(async node => {
    const rect = node.getBoundingClientRect();
    const tile = node.parentElement.querySelector('.pen-tile');
    const copy = document.createElement('canvas');
    copy.width = tile.width;
    copy.height = tile.height;
    const ctx = copy.getContext('2d', { willReadFrequently: true });
    const send = (type, x, y) => node.dispatchEvent(new PointerEvent(type, {
      pointerId: 7, pointerType: 'pen', isPrimary: true, bubbles: true,
      buttons: type === 'pointerup' ? 0 : 1, pressure: type === 'pointerup' ? 0 : 0.6,
      clientX: rect.x + x * rect.width / 794, clientY: rect.y + y * rect.height / 1123
    }));
    const inspect = () => {
      ctx.clearRect(0, 0, tile.width, tile.height);
      ctx.drawImage(tile, 0, 0);
      const x = tile.width / 2, y = tile.height / 2;
      const ink = (dx, dy, w, h) => ctx.getImageData(x + dx, y + dy, w, h).data
        .some((v, i) => i % 4 === 3 && v > 100);
      return { dot: ink(-3, -3, 6, 6), horizontal: ink(12, -4, 45, 8), vertical: ink(-4, 12, 8, 45) };
    };
    send('pointerdown', 130, 270);
    send('pointermove', 180, 270);
    for (let i = 0; i < 4; i++) await new Promise(requestAnimationFrame);
    const previous = inspect();
    send('pointerup', 180, 270);
    send('pointerdown', 460, 340);
    const atContact = inspect();
    send('pointermove', 460, 390);
    const displayed = [inspect()];
    for (let i = 0; i < 3; i++) {
      await new Promise(requestAnimationFrame);
      displayed.push(inspect());
    }
    // Force a new origin within the same stroke. At the relocation
    // frame there must be no copy of the vertical line ahead of the tip.
    const repositions = [];
    let last = tile.style.transform;
    for (let y = 400; y <= 560; y += 10) {
      send('pointermove', 460, y);
      await new Promise(requestAnimationFrame);
      if (tile.style.transform !== last) {
        last = tile.style.transform;
        repositions.push(inspect());
      }
    }
    send('pointerup', 460, 560);
    return { previous, atContact, displayed, repositions };
  });
  expect(samples.previous.horizontal).toBe(true);
  expect(samples.atContact).toEqual({ dot: true, horizontal: false, vertical: false });
  for (const sample of samples.displayed) expect(sample).toEqual({ dot: true, horizontal: false, vertical: true });
  expect(samples.repositions.length).toBeGreaterThan(0);
  for (const sample of samples.repositions) expect(sample.vertical).toBe(false);
  await expect.poll(async () => (await session(page)).live).toBe(base + 2);
  expect(await inkHeight(page, 150, 265, 275)).toBeGreaterThan(0);
  expect(await inkHeight(page, 480, 335, 345)).toBe(0);
  expect(problems).toEqual([]);
});

test('coalesced pen moves never retrace raw points with a shared timestamp', async ({ page, context, mock, problems }) => {
  await seedSession(context, mock);
  await seedContainer(page, mock);
  await open(page, '/?drive=v6-doc&e2e=1');
  await opened(page, 'v6-doc');
  await settled(page);
  await page.click('#mode-toggle-btn');
  const canvas = page.locator('canvas.page-canvas[data-page="0"]');
  await expect(canvas).toHaveAttribute('data-has-page-draw', '1');
  const samples = await canvas.evaluate(el => {
    const rect = el.getBoundingClientRect();
    const t = performance.now();
    let arc = false;
    const point = (type, x) => {
      const e = new PointerEvent(type, { bubbles: true, pointerId: 7, pointerType: 'pen', isPrimary: true,
        clientX: rect.x + x * rect.width / 794,
        clientY: rect.y + (arc ? 420 - 80 * Math.sin((x - 101) * Math.PI / 380) : 250 + (x % 3) * 4) * rect.height / 1123,
        buttons: type === 'pointerup' ? 0 : 1, pressure: type === 'pointerup' ? 0 : 0.6 });
      Object.defineProperty(e, 'timeStamp', { value: t });
      return e;
    };
    const send = (type, ...xs) => {
      const e = point(type, xs.at(-1));
      if (xs.length > 1) Object.defineProperty(e, 'getCoalescedEvents', { value: () => xs.map(x => point(type, x)) });
      el.dispatchEvent(e);
    };
    const state = () => window.__IHN_TEST_API__.cmd('editor.pen.state').points;
    send('pointerdown', 100);
    send('pointerrawupdate', 110);
    send('pointerrawupdate', 120, 130);
    const raw = state();
    send('pointermove', 110, 120, 130);
    const replay = state();
    send('pointerrawupdate', 140, 150);
    send('pointermove', 140, 150, 160);
    const extra = state();
    // A real reversal through identical coordinates without raw events is intentional.
    send('pointermove', 150, 140, 130);
    const reversal = state();
    send('pointerup', 130);
    const events = () => window.__IHN_TEST_API__.cmd('editor.input.state').events;
    send('pointerdown', 100);
    const start = events();
    for (let i = 0; i < 120; i++) {
      const x = 101 + i * 4;
      send('pointerrawupdate', x, x + 1);
      send('pointerrawupdate', x + 2, x + 3);
      send('pointermove', x, x + 1, x + 2, x + 3);
    }
    const burst = { points: state(), events: events() - start };
    send('pointerup', 580);
    // A long frame can group multiple reports from a high-rate stylus.
    // Replaying the same samples adds a chord back to the start.
    arc = true;
    send('pointerdown', 100);
    const group = Array.from({ length: 96 }, (_, i) => 101 + i * 4);
    for (let i = 0; i < group.length; i += 16) send('pointerrawupdate', ...group.slice(i, i + 16));
    const buffered = state();
    send('pointermove', ...group, 490);
    const drained = state();
    send('pointerup', 490);
    arc = false;
    // A long raw-only contact can still end in a short replay. Match
    // across the ring boundary without discarding the new final point.
    send('pointerdown', 100);
    const long = Array.from({ length: 270 }, (_, i) => 101 + i);
    for (let i = 0; i < long.length; i += 10) send('pointerrawupdate', ...long.slice(i, i + 10));
    send('pointermove', ...long.slice(-30), 390);
    const wrapped = state();
    send('pointerup', 390);
    // A real reversal can pass through two earlier positions on a
    // low-resolution clock. The order must match before we skip a move.
    const reverseMiddle = [false, true].map(acknowledged => {
      send('pointerdown', 100);
      send('pointerrawupdate', 110, 120, 130, 140, 150);
      if (acknowledged) send('pointermove', 110, 120, 130, 140, 150);
      send('pointermove', 130, 120);
      const points = state();
      send('pointerup', 120);
      return points;
    });
    return { raw, replay, extra, reversal, burst, buffered, drained, wrapped, reverseMiddle };
  });
  expect.soft(samples).toEqual({ raw: 4, replay: 4, extra: 7, reversal: 10,
    burst: { points: 481, events: 240 }, buffered: 97, drained: 98, wrapped: 272, reverseMiddle: [8, 8] });
  await expect.poll(() => inkHeight(page, 291, 335, 345)).toBeGreaterThan(0);
  expect(await inkHeight(page, 291, 415, 425)).toBe(0);
  expect(problems).toEqual([]);
});

async function reopenInk(page, canvas) {
  // The automatic history entry is part of the canonical snapshot.
  // Wait for its own journal write too, or pagehide can add it after
  // we read the expected hash even though all pen samples are intact.
  await expect.poll(async () => (await cmd(page, 'doc.versions.state')).captures).toBeGreaterThan(0);
  await expect.poll(async () => (await session(page)).uncommitted).toBe(0);
  const saved = (await session(page)).snapshot;
  await open(page, '/?drive=v6-doc&e2e=1');
  await opened(page, 'v6-doc');
  await settled(page);
  await expect(canvas).toHaveAttribute('data-has-page-draw', '1');
  expect((await session(page)).snapshot).toBe(saved);
}

test('resampled move positions stay out of pen previews and saved ink', async ({ page, context, mock, problems }) => {
  await seedSession(context, mock);
  await seedContainer(page, mock);
  await open(page, '/?drive=v6-doc&e2e=1');
  await opened(page, 'v6-doc');
  await settled(page);
  await page.click('#mode-toggle-btn');
  const canvas = page.locator('canvas.page-canvas[data-page="0"]');
  await expect(canvas).toHaveAttribute('data-has-page-draw', '1');
  const base = (await session(page)).live;
  const cases = ['move only', 'raw replay', 'raw suffix', 'raw suffix plus new point'];
  const samples = await canvas.evaluate(async (node, cases) => {
    const rect = node.getBoundingClientRect();
    const tile = node.parentElement.querySelector('.pen-tile');
    const seen = [];
    for (const [i, mode] of cases.entries()) {
      // The display event is resampled away from a horizontal line. Its
      // coalesced samples are the real ones, even on a coarse event clock.
      const t = performance.now();
      const point = (type, x, y = 0) => {
        const e = new PointerEvent(type, {
          bubbles: true, isPrimary: true, pointerId: 7, pointerType: 'pen',
          buttons: type === 'pointerup' ? 0 : 1, pressure: type === 'pointerup' ? 0 : 0.6,
          clientX: rect.x + (150 + i * 120 + x) * rect.width / 794,
          clientY: rect.y + (350 + y) * rect.height / 1123
        });
        Object.defineProperty(e, 'timeStamp', { value: t });
        return e;
      };
      node.dispatchEvent(point('pointerdown', 0));
      if (mode !== 'move only') {
        for (const x of [8, 16, 24]) node.dispatchEvent(point('pointerrawupdate', x));
      }
      const xs = [[8, 16, 24], [8, 16, 24], [16, 24], [16, 24, 32]][i];
      const move = point('pointermove', xs.at(-1), 24);
      Object.defineProperty(move, 'getCoalescedEvents', { value: () => xs.map(x => point('pointermove', x)) });
      node.dispatchEvent(move);
      await new Promise(requestAnimationFrame);
      const ctx = tile.getContext('2d');
      const visible = (y, h) => ctx.getImageData(tile.width / 2 + 5, tile.height / 2 + y, 80, h).data
        .some((v, j) => j % 4 === 3 && v > 100);
      seen.push({ mode, points: window.__IHN_TEST_API__.cmd('editor.pen.state').points,
        line: visible(-4, 8), ghost: visible(9, 60) });
      node.dispatchEvent(point('pointerup', xs.at(-1)));
    }
    return seen;
  }, cases);
  await expect.poll(async () => (await session(page)).live).toBe(base + cases.length);
  expect.soft(samples).toEqual(cases.map((mode, i) => ({ mode, points: i === 3 ? 5 : 4, line: true, ghost: false })));
  const checkLines = async () => {
    for (const [i, mode] of cases.entries()) {
      const x = 150 + 120 * i + (i === 3 ? 32 : 24);
      expect(await inkHeight(page, x - 2, 345, 355), mode).toBeGreaterThan(0);
      expect.soft(await inkHeight(page, x, 360, 375), mode).toBe(0);
    }
  };
  await checkLines();
  await reopenInk(page, canvas);
  await checkLines();
  expect(problems).toEqual([]);
});

test('replaying the same pen path with different pressure, tilt, target or summary position adds no chord', async ({ page, context, mock, problems }) => {
  await seedSession(context, mock);
  await seedContainer(page, mock);
  await open(page, '/?drive=v6-doc&e2e=1');
  await opened(page, 'v6-doc');
  await settled(page);
  await page.click('#mode-toggle-btn');
  const canvas = page.locator('canvas.page-canvas[data-page="0"]');
  await expect(canvas).toHaveAttribute('data-has-page-draw', '1');
  const modes = replayModes;
  const samples = await canvas.evaluate(replayPenArcs, { modes, rows: 1, y: 400 });
  expect.soft(samples).toEqual(modes.map(() => ({ points: 7, arc: true, chord: false })));
  const split = await canvas.evaluate(replayPenArcs, { modes: splitReplayModes, rows: 1, y: 610 });
  expect.soft(split).toEqual(splitReplayModes.map(() => ({ points: 7, arc: true, chord: false })));
  const repeated = await canvas.evaluate(replayPenArcs, { modes: repeatReplayModes, rows: 1, y: 295 });
  expect.soft(repeated).toEqual(repeatReplayModes.map(() => ({ points: 7, arc: true, chord: false })));
  const real = await canvas.evaluate(replayPenArcs, { modes: ['single original', 'newer move'], rows: 1, y: 510 });
  expect(real).toEqual([0, 1].map(() => ({ points: 8, arc: true, chord: true })));
  const checkArcs = async () => {
    for (const x of [150, 260]) expect(await inkHeight(page, x, 499, 530)).toBeGreaterThan(0);
    for (const [i, mode] of repeatReplayModes.entries()) {
      const x = 150 + i * 110;
      expect(await inkHeight(page, x, 255, 270), mode).toBeGreaterThan(0);
      expect.soft(await inkHeight(page, x, 284, 315), mode).toBe(0);
    }
    for (const [i, mode] of splitReplayModes.entries()) {
      const x = 150 + i * 110;
      expect(await inkHeight(page, x, 570, 585), mode).toBeGreaterThan(0);
      expect.soft(await inkHeight(page, x, 599, 630), mode).toBe(0);
    }
    for (const [i, mode] of modes.entries()) {
      const x = 150 + i * 110;
      expect(await inkHeight(page, x, 360, 375), mode).toBeGreaterThan(0);
      expect.soft(await inkHeight(page, x, 389, 420), mode).toBe(0);
    }
  };
  await checkArcs();
  await reopenInk(page, canvas);
  await checkArcs();
  expect(problems).toEqual([]);
});

test('ink looks the same when the pen lifts and after the page is painted again', async ({ page, context, mock, problems }) => {
  test.setTimeout(90_000);
  await seedSession(context, mock);
  await seedContainer(page, mock);
  await open(page, '/?drive=v6-doc&e2e=1');
  await opened(page, 'v6-doc');
  await settled(page);
  await page.click('#mode-toggle-btn');
  const canvas = page.locator('canvas.page-canvas[data-page="0"]');
  await expect(canvas).toHaveAttribute('data-has-page-draw', '1');
  const base = (await session(page)).live;
  const count = 12;
  await canvas.evaluate(async (node, count) => {
    const rect = node.getBoundingClientRect();
    const send = (type, x, y, pressure) => node.dispatchEvent(new PointerEvent(type, {
      pointerId: 7, pointerType: 'pen', isPrimary: true, bubbles: true, buttons: type === 'pointerup' ? 0 : 1,
      pressure: type === 'pointerup' ? 0 : pressure, clientX: rect.x + x * rect.width / 794, clientY: rect.y + y * rect.height / 1123,
    }));
    for (let k = 0; k < count; k++) {
      // Loops, waves and long fast lines; the last two have no pressure of their own.
      const n = 20 + k * 9, step = [1.2, 3, 7][k % 3], at = i => [90 + (k % 3) * 210 + i * step * 0.6 + 14 * Math.sin(i * 0.5), 420 + Math.floor(k / 3) * 70 + 16 * Math.cos(i * 0.37)];
      const force = i => k >= count - 2 ? 0.5 : Math.min(0.9, 0.05 + i * 0.04) - 0.1 * Math.sin(i / 5);
      send('pointerdown', ...at(0), force(0));
      for (let i = 1; i < n; i++) {
        send('pointermove', ...at(i), force(i));
        if (i % (2 + k % 5) === 0) await new Promise(requestAnimationFrame);
      }
      send('pointerup', ...at(n - 1), 0);
      await new Promise(requestAnimationFrame);
    }
  }, count);
  await expect.poll(async () => (await session(page)).live).toBe(base + count);
  const pixels = () => canvas.evaluate(node => {
    const c = Object.assign(document.createElement('canvas'), { width: node.width, height: node.height });
    const ctx = c.getContext('2d');
    ctx.drawImage(node, 0, 0);
    return { w: node.width, h: node.height, data: Array.from(new Uint32Array(ctx.getImageData(0, Math.floor(node.height * 0.33), node.width, Math.floor(node.height * 0.4)).data.buffer)) };
  });
  const lifted = await pixels();
  await page.reload();
  await page.waitForFunction(() => window.__IHN_TEST_API__);
  await opened(page, 'v6-doc');
  await settled(page);
  await expect.poll(async () => (await session(page)).live).toBe(base + count);
  await expect(canvas).toHaveAttribute('data-has-page-draw', '1');
  const worst = async () => {
    const again = await pixels();
    expect([again.w, again.h]).toEqual([lifted.w, lifted.h]);
    let max = 0, changed = 0;
    again.data.forEach((v, i) => {
      if (v === lifted.data[i]) return;
      changed++;
      for (const shift of [0, 8, 16, 24]) max = Math.max(max, Math.abs((v >>> shift & 255) - (lifted.data[i] >>> shift & 255)));
    });
    return { max, changed };
  };
  const inked = lifted.data.filter(v => v !== lifted.data[0]).length;
  expect(inked).toBeGreaterThan(2000);
  let last;
  await expect.poll(async () => (last = await worst()).max <= 2 || JSON.stringify(last), { timeout: 10_000, message: 'largest channel difference at most 2' }).toBe(true);
  expect(problems).toEqual([]);
});
