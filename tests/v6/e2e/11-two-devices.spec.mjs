// 11-two-devices (TESTING §2 row 11 and §4, SYNC §19.3, BUILD-PLAN W4.5): two browser contexts (separate storage,
// one mock Drive) on the same document — real WebRTC between them (Chromium loopback), the Drive relay through the
// mock. (a) P2P: concurrent strokes and erases converge, live ink reaches the other device, latency samples;
// (b) P2P blocked + a signed-in viewer of another account: the relay converges, the viewer sees it and never writes
// or connects; (c) B offline, both edit, B back → converge; (d) two tabs of one context: tab 2 shows tab 1's stroke at
// once, closing the `ihn6-net` holder hands polling and the relay to tab 2; (e) a Drive-side rename reaches the open
// document's title. Presence avatars go `p2p-connecting` → `p2p-connected`.
import zlib from 'node:zlib';
import { holdLongPen, liftLongPen, trackInkBroadcasts } from '../fixtures/pen.mjs';
import { test, expect, seedSession, addScene, ANA, BEN, CHO } from '../mock/fixtures.mjs';

test.use({ serviceWorkers: 'block', viewport: { width: 1280, height: 800 }, launchOptions: { ...(process.env.IHN_CHROMIUM ? { executablePath: process.env.IHN_CHROMIUM } : {}), args: ['--disable-features=WebRtcHideLocalIpsWithMdns'] } });
test.describe.configure({ timeout: 120_000 });

const ASSET = 'c414cd0e204de974f73753c7e28d7638e7b3691bb8b1a2bab6b25bb7fed7ce77'; // SHA-256 of the image below, `session::FIXTURE_ASSET`
const PNG = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==', 'base64');

/** A PDF with `/Keywords` and embedded files: the v6 container of ARCHITECTURE §8.2. */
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
  object(3, `<< /Title (Cuaderno Digital) /Keywords (${keywords}) >>`);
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
async function boot(page, url) {
  await page.goto(url);
  await page.waitForFunction(() => window.__IHN_TEST_API__);
  expect(await page.evaluate(() => window.__IHN_TEST_API__.ready())).toBe(true);
}
const session = page => cmd(page, 'doc.session.state');
const collab = page => cmd(page, 'collab.state');

/** The fixture document as a v6 container in Ana's Drive, shared with `permissions`. */
async function seedDoc(page, mock, { id = 'v6-doc', permissions = [] } = {}) {
  await boot(page, '/?e2e=1');
  const snapshot = Buffer.from(await cmd(page, 'doc.session.fixture'), 'base64');
  const data = containerPdf({ keywords: `STROKES_Z:!;IHN6:${zlib.deflateSync(snapshot).toString('base64')}`, attachments: [{ name: `IHN6-${ASSET}`, data: PNG }] });
  mock.drive.addFile({ id, name: 'Fixture.pdf', owner: ANA, data, permissions, modifiedTime: '2026-10-29T09:00:00.000Z' });
}

/** A device: its own context (storage), signed in as `email`, the mock installed. */
async function device(browser, mock, email = ANA, { block = false } = {}) {
  const context = await browser.newContext({ serviceWorkers: 'block', viewport: { width: 1280, height: 800 } });
  await mock.install(context);
  await seedSession(context, mock, email);
  // P2P blocked: relay-only ICE without a TURN server gathers no candidate, so every connection fails.
  if (block) await context.addInitScript(() => { const Native = window.RTCPeerConnection; window.RTCPeerConnection = class extends Native { constructor(c) { super({ ...c, iceTransportPolicy: 'relay' }); } }; });
  const page = await context.newPage();
  const problems = [], writes = [];
  page.on('pageerror', e => problems.push(`pageerror: ${e.message}`));
  page.on('request', r => { if (/googleapis\.com/.test(r.url()) && r.method() !== 'GET') writes.push(`${r.method()} ${r.url()}`); });
  return { context, page, problems, writes };
}

/** Opens the document and switches to Edit mode (5.18.0 opens shared links in Read mode). */
async function openDoc(page, { edit = true, id = 'v6-doc' } = {}) {
  await boot(page, `/?drive=${id}&e2e=1`);
  await expect.poll(async () => (await cmd(page, 'doc.open.state')).log.some(e => e[0] === id && e[1]), { timeout: 20_000 }).toBe(true);
  await expect.poll(async () => (await collab(page)).active, { timeout: 10_000 }).toBe(true);
  if (edit) {
    await page.click('#mode-toggle-btn');
    await expect(page.locator('#editor-view')).not.toHaveClass(/read-only/);
  }
}

/** A stylus stroke through CDP on page 1 (`points` in page units). */
async function stroke(page, cdp, points, { gap = 0 } = {}) {
  const box = await page.locator('canvas.page-canvas[data-page="0"]').boundingBox();
  const at = p => [box.x + p[0] * box.width / 794, box.y + p[1] * box.height / 1123];
  const send = (type, p, buttons) => cdp.send('Input.dispatchMouseEvent', { type, x: at(p)[0], y: at(p)[1], button: 'left', buttons, clickCount: 1, pointerType: 'pen', force: 0.5 });
  const from = (await cmd(page, 'editor.input.state')).events;
  await send('mousePressed', points[0], 1);
  // A stroke that never began (once in some hundred runs): say what was under the pen.
  if ((await cmd(page, 'editor.input.state')).events === from) console.warn('PEN IGNORED', JSON.stringify(await page.evaluate(([x, y]) => [document.elementsFromPoint(x, y).slice(0, 5).map(e => `${e.tagName}.${e.className}#${e.id}`), document.hasFocus(), document.visibilityState], at(points[0]))), JSON.stringify(await cmd(page, 'editor.input.state')));
  for (const p of points.slice(1)) {
    await send('mouseMoved', p, 1);
    if (gap) await page.waitForTimeout(gap);
  }
  await send('mouseReleased', points.at(-1), 0);
}
const line = (x, y, n = 6) => Array.from({ length: n }, (_, i) => [x + i * 12, y + (i % 2) * 6]);

const same = async (a, b, timeout = 20_000) => {
  await expect.poll(async () => { const [x, y] = [await session(a), await session(b)]; return x.snapshot === y.snapshot && x.live === y.live ? x.live : -1; }, { timeout }).toBeGreaterThan(0);
};

test('(a) two devices over P2P: live ink, concurrent strokes and erases converge, presence connected', async ({ browser, page, mock, problems }) => {
  await seedDoc(page, mock);
  const A = await device(browser, mock), B = await device(browser, mock);
  await openDoc(A.page);
  const cdpA = await A.context.newCDPSession(A.page);
  // A device alone writes nothing until it edits (SYNC §9.2): A's first stroke publishes its record.
  await stroke(A.page, cdpA, line(100, 200));
  await expect.poll(async () => (await collab(A.page)).unsealed, { timeout: 20_000 }).toBe(0);
  await B.context.addInitScript(() => addEventListener('DOMContentLoaded', () => {
    window.__seen = new Set();
    const row = document.getElementById('presence-avatars');
    new MutationObserver(() => row.querySelectorAll('.presence-avatar-wrapper').forEach(w => window.__seen.add(w.className))).observe(row, { childList: true, subtree: true, attributes: true });
  }));
  await openDoc(B.page);
  // Presence: the newcomer sees A at once, writes its record (Company) and the handshake starts.
  await expect(B.page.locator('#presence-avatars .presence-avatar-wrapper')).toHaveCount(1, { timeout: 10_000 });
  await expect(A.page.locator('#presence-avatars .presence-avatar-wrapper')).toHaveCount(1, { timeout: 30_000 });
  await expect(A.page.locator('#presence-avatars .presence-avatar-wrapper.p2p-connected')).toHaveCount(1, { timeout: 40_000 });
  await expect(B.page.locator('#presence-avatars .presence-avatar-wrapper.p2p-connected')).toHaveCount(1, { timeout: 10_000 });
  await expect(A.page.locator('#presence-avatars .presence-peer-badge')).toHaveCount(1);
  expect(await B.page.evaluate(() => [...window.__seen])).toEqual(expect.arrayContaining(['presence-avatar-wrapper p2p-connecting', 'presence-avatar-wrapper p2p-connected']));
  expect((await collab(A.page)).mode).toBe('Linked');

  // Live ink: while A's pen is down, B holds the stroke in its overlay table.
  const cdpB = await B.context.newCDPSession(B.page);
  const base = (await session(A.page)).live;
  const box = await A.page.locator('canvas.page-canvas[data-page="0"]').boundingBox();
  const at = p => [box.x + p[0] * box.width / 794, box.y + p[1] * box.height / 1123];
  const t0 = Date.now();
  await cdpA.send('Input.dispatchMouseEvent', { type: 'mousePressed', x: at([200, 300])[0], y: at([200, 300])[1], button: 'left', buttons: 1, clickCount: 1, pointerType: 'pen', force: 0.5 });
  for (let i = 1; i < 6; i++) await cdpA.send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: at([200 + i * 15, 300 + i * 4])[0], y: at([200 + i * 15, 300 + i * 4])[1], button: 'left', buttons: 1, pointerType: 'pen', force: 0.5 });
  await expect.poll(async () => (await cmd(B.page, 'collab.live')).length, { timeout: 2_000, intervals: [10] }).toBe(1);
  const liveMs = Date.now() - t0;
  await expect.poll(async () => (await collab(B.page)).overlayPages).toBe(1);
  await cdpA.send('Input.dispatchMouseEvent', { type: 'mouseReleased', x: at([290, 324])[0], y: at([290, 324])[1], button: 'left', buttons: 0, pointerType: 'pen', force: 0.5 });
  await expect.poll(async () => (await session(B.page)).live, { timeout: 5_000 }).toBe(base + 1);
  await expect.poll(async () => (await cmd(B.page, 'collab.live')).length).toBe(0);
  test.info().annotations.push({ type: 'p2p-live-first-point-ms', description: String(liveMs) });

  // Concurrent strokes on both devices.
  const samples = [];
  for (let i = 0; i < 6; i++) {
    const t = Date.now(), before = (await session(B.page)).live;
    await Promise.all([stroke(A.page, cdpA, line(100, 500 + i * 30)), stroke(B.page, cdpB, line(450, 500 + i * 30))]);
    await expect.poll(async () => (await session(B.page)).live, { timeout: 5_000, intervals: [10] }).toBeGreaterThanOrEqual(before + 2);
    samples.push(Date.now() - t);
  }
  await same(A.page, B.page);
  expect((await session(A.page)).live).toBe(base + 13);
  test.info().annotations.push({ type: 'p2p-batch-ms', description: samples.join(',') });

  // Stroke eraser on B removes one of A's strokes on both.
  await B.page.click('#toolbar .tool-btn[data-tool="eraser"]').catch(() => {});
  await B.page.click('#toolbar .tool-btn[data-tool="eraser-stroke"], #toolbar .tool-btn[data-tool="eraser"]').catch(() => {});
  const live = (await session(B.page)).live;
  // While B's eraser is down, A already shows the stroke erased (v5 remote live erase preview).
  const atB = async p => { const bx = await B.page.locator('canvas.page-canvas[data-page="0"]').boundingBox(); return [bx.x + p[0] * bx.width / 794, bx.y + p[1] * bx.height / 1123]; };
  const eraseSend = async (type, p, buttons) => { const [x, y] = await atB(p); await cdpB.send('Input.dispatchMouseEvent', { type, x, y, button: 'left', buttons, clickCount: 1, pointerType: 'pen', force: 0.5 }); };
  await eraseSend('mousePressed', [160, 490], 1);
  await eraseSend('mouseMoved', [160, 520], 1);
  await expect.poll(async () => (await collab(A.page)).erasing, { timeout: 3_000, intervals: [10] }).toBe(1);
  expect((await session(A.page)).live).toBe(live);
  await eraseSend('mouseMoved', [160, 545], 1);
  await eraseSend('mouseReleased', [160, 545], 0);
  await expect.poll(async () => (await session(B.page)).live, { timeout: 5_000 }).toBeLessThan(live);
  await same(A.page, B.page);
  await expect.poll(async () => (await collab(A.page)).erasing).toBe(0);

  // Both relays sealed their batches.
  await expect.poll(async () => (await collab(A.page)).unsealed, { timeout: 20_000 }).toBe(0);
  await expect.poll(async () => (await collab(B.page)).unsealed, { timeout: 20_000 }).toBe(0);
  const records = Object.keys(mock.drive.file('v6-doc').properties).filter(k => k.startsWith('ihn6_'));
  expect(records.length).toBe(2);

  // Popup: own device first, the other device over peer-to-peer.
  await A.page.click('#presence-avatars');
  await expect(A.page.locator('#presence-popup')).not.toHaveClass(/hidden/);
  await expect(A.page.locator('.presence-device-connection')).toHaveCount(2);
  await expect(A.page.locator('.presence-device-connection').nth(1)).toContainText('Peer-to-peer');
  await A.page.keyboard.press('Escape');
  await expect(A.page.locator('#presence-popup')).toHaveClass(/hidden/);
  expect([...A.problems, ...B.problems, ...problems]).toEqual([]);
  await A.context.close();
  await B.context.close();
});

test('(b) relay only, and a viewer of another account that never writes or connects', async ({ browser, page, mock, problems }) => {
  await seedDoc(page, mock, { permissions: [{ type: 'user', role: 'writer', emailAddress: BEN }, { type: 'user', role: 'reader', emailAddress: CHO }] });
  mock.latency = 100;
  const A = await device(browser, mock, ANA, { block: true }), B = await device(browser, mock, BEN, { block: true }), V = await device(browser, mock, CHO, { block: true });
  await openDoc(A.page);
  const cdpA = await A.context.newCDPSession(A.page);
  await stroke(A.page, cdpA, line(100, 200));
  await expect.poll(async () => (await collab(A.page)).unsealed, { timeout: 20_000 }).toBe(0);
  await openDoc(B.page);
  await openDoc(V.page, { edit: false });
  expect((await session(V.page)).writable).toBe(false);
  await expect(B.page.locator('#presence-avatars .presence-avatar-wrapper')).toHaveCount(1, { timeout: 10_000 });
  await expect(A.page.locator('#presence-avatars .presence-avatar-wrapper')).toHaveCount(1, { timeout: 30_000 });
  // The viewer shows both editors and is shown by nobody.
  await expect(V.page.locator('#presence-avatars .presence-avatar-wrapper')).toHaveCount(2, { timeout: 30_000 });
  expect(['Company', 'RelayOnly']).toContain((await collab(A.page)).mode);
  const cdpB = await B.context.newCDPSession(B.page);
  const base = (await session(A.page)).live;
  const samples = [];
  for (let i = 0; i < 4; i++) {
    const t = Date.now();
    await stroke(A.page, cdpA, line(100, 400 + i * 40));
    await expect.poll(async () => (await session(B.page)).live, { timeout: 10_000, intervals: [50] }).toBe(base + 1 + i * 2);
    samples.push(Date.now() - t);
    await stroke(B.page, cdpB, line(400, 400 + i * 40));
    await page.waitForTimeout(150);
  }
  await same(A.page, B.page, 15_000);
  await same(A.page, V.page, 15_000);
  // Relay-only presence: no P2P classes.
  await expect(A.page.locator('#presence-avatars .presence-avatar-wrapper.p2p-connected')).toHaveCount(0);
  expect(V.writes).toEqual([]);
  expect(Object.keys(mock.drive.file('v6-doc').properties).filter(k => k.startsWith('ihn6_')).length).toBe(2);
  samples.sort((x, y) => x - y);
  test.info().annotations.push({ type: 'relay-ms', description: samples.join(',') });
  expect(samples[Math.floor(samples.length * 0.95)] ?? samples.at(-1)).toBeLessThan(4000);
  expect([...A.problems, ...B.problems, ...V.problems, ...problems]).toEqual([]);
  for (const d of [A, B, V]) await d.context.close();
});

test('(c) one device offline, both edit, back online → converge', async ({ browser, page, mock, problems }) => {
  await seedDoc(page, mock);
  const A = await device(browser, mock, ANA, { block: true }), B = await device(browser, mock, ANA, { block: true });
  await openDoc(A.page);
  await openDoc(B.page);
  const cdpA = await A.context.newCDPSession(A.page), cdpB = await B.context.newCDPSession(B.page);
  const base = (await session(A.page)).live;
  await B.context.setOffline(true);
  await B.page.evaluate(() => window.dispatchEvent(new Event('offline')));
  await stroke(A.page, cdpA, line(100, 300));
  await stroke(B.page, cdpB, line(400, 300));
  await stroke(B.page, cdpB, line(400, 340));
  await A.page.waitForTimeout(1500);
  expect((await session(A.page)).live).toBe(base + 1);
  await B.context.setOffline(false);
  await B.page.evaluate(() => window.dispatchEvent(new Event('online')));
  await same(A.page, B.page, 30_000);
  expect((await session(A.page)).live).toBe(base + 3);
  await expect.poll(async () => (await collab(B.page)).unsealed, { timeout: 20_000 }).toBe(0);
  expect([...A.problems, ...B.problems, ...problems]).toEqual([]);
  await A.context.close();
  await B.context.close();
});

test('(d) two tabs of one context: instant tab delivery, the net lock moves to tab 2 when tab 1 closes', async ({ browser, page, mock, problems }) => {
  await seedDoc(page, mock);
  const A = await device(browser, mock);
  const tab2 = await A.context.newPage();
  await openDoc(A.page);
  await openDoc(tab2);
  await expect.poll(async () => (await collab(A.page)).leader).toBe(true);
  expect((await collab(tab2)).leader).toBe(false);
  const cdp = await A.context.newCDPSession(A.page);
  const base = (await session(A.page)).live;
  await stroke(A.page, cdp, line(100, 300));
  await expect.poll(async () => (await session(tab2)).live, { timeout: 2_000, intervals: [20] }).toBe(base + 1);
  await A.page.close();
  await expect.poll(async () => (await collab(tab2)).leader, { timeout: 10_000 }).toBe(true);
  const cdp2 = await A.context.newCDPSession(tab2);
  await stroke(tab2, cdp2, line(100, 400));
  await expect.poll(async () => (await collab(tab2)).unsealed, { timeout: 20_000 }).toBe(0);
  // A fresh device sees both strokes through the relay.
  const C = await device(browser, mock);
  await openDoc(C.page, { edit: false });
  await expect.poll(async () => (await session(C.page)).live, { timeout: 20_000 }).toBe(base + 2);
  expect([...A.problems, ...C.problems, ...problems]).toEqual([]);
  await A.context.close();
  await C.context.close();
});

test('(e) a Drive-side rename reaches the open document and stays', async ({ browser, page, mock, problems }) => {
  await seedDoc(page, mock, { permissions: [{ type: 'user', role: 'writer', emailAddress: BEN }] });
  const A = await device(browser, mock, ANA, { block: true });
  await openDoc(A.page);
  await expect.poll(async () => (await collab(A.page)).phase, { timeout: 15_000 }).toMatch(/Live/);
  // B renames from Home: a metadata PATCH of the name (Drive keeps the content).
  const token = mock.drive.accounts.get(BEN).token;
  mock.drive.handle({ method: 'PATCH', url: 'https://www.googleapis.com/drive/v3/files/v6-doc?fields=id,name', headers: { authorization: `Bearer ${token}`, 'content-type': 'application/json' }, body: Buffer.from(JSON.stringify({ name: 'Renamed.pdf' })) });
  await expect.poll(async () => (await session(A.page)).name, { timeout: 30_000 }).toBe('Renamed');
  await expect(A.page.locator('#doc-title')).toHaveText('Renamed');
  await A.page.waitForTimeout(2_000);
  expect((await session(A.page)).name).toBe('Renamed');
  expect([...A.problems, ...problems]).toEqual([]);
  await A.context.close();
});

test('two solo editors discover concurrent work on the first save without P2P', async ({ browser, page, mock, problems }) => {
  await seedDoc(page, mock);
  const A = await device(browser, mock, ANA, { block: true });
  const B = await device(browser, mock, ANA, { block: true });
  try {
    await Promise.all([openDoc(A.page), openDoc(B.page)]);
    for (const d of [A, B]) {
      await expect(d.page.locator('canvas.page-canvas[data-page="0"]')).toHaveAttribute('data-has-page-draw', '1');
      await expect.poll(async () => (await collab(d.page)).mode).toBe('Alone');
    }
    const base = (await session(A.page)).live;
    const cdpA = await A.context.newCDPSession(A.page), cdpB = await B.context.newCDPSession(B.page);
    await stroke(A.page, cdpA, line(120, 310));
    await expect.poll(async () => (await session(A.page)).live).toBe(base + 1);
    // Stagger the edits so B publishes after A, before either PDF is exported.
    await A.page.waitForTimeout(700);
    const started = Date.now();
    await stroke(B.page, cdpB, line(410, 340));
    await expect.poll(async () => {
      const [x, y] = await Promise.all([session(A.page), session(B.page)]);
      return x.live === base + 2 && y.live === x.live && x.snapshot === y.snapshot;
    }, { timeout: 9000, intervals: [100] }).toBe(true);
    test.info().annotations.push({type:'first-convergence-ms', description:String(Date.now() - started)});
    expect(A.writes.some(w => w.includes('/files/v6-doc?fields=id,version,properties'))).toBe(true);
    expect([...A.problems, ...B.problems, ...problems]).toEqual([]);
  } finally {
    await Promise.all([A.context.close(), B.context.close()]);
  }
});

test('both editors confirm the second shared PDF and a fresh reader gets every stroke from that PDF alone', async ({ browser, page, mock, problems }) => {
  await seedDoc(page, mock);
  const a = await device(browser, mock, ANA, { block: true });
  const b = await device(browser, mock, ANA, { block: true });
  const clients = [a, b];
  try {
    await Promise.all(clients.map(d => openDoc(d.page)));
    const pens = await Promise.all(clients.map(d => d.context.newCDPSession(d.page)));
    const base = (await session(a.page)).live;
    for (let round = 0; round < 2; round++) {
      const revisions = mock.drive.file('v6-doc').revisions.length;
      for (const i of [round, 1 - round]) {
        const p = clients[i].page;
        await expect(p.locator('canvas.page-canvas[data-page="0"]')).toHaveAttribute('data-has-page-draw', '1');
        await stroke(p, pens[i], line(100 + i * 240, 200 + round * 140));
        await expect(p.locator('#save-indicator')).not.toHaveClass(/\bsaved\b/);
      }
      const start = Date.now();
      await expect.poll(async () => {
        const [x, y] = await Promise.all(clients.map(d => session(d.page)));
        return x.live === base + 2 * (round + 1) && y.live === x.live && x.snapshot === y.snapshot;
      }, { timeout: 12000 }).toBe(true);
      await Promise.all(clients.map(d => expect(d.page.locator('#save-indicator')).toHaveClass(/\bsaved\b/, { timeout: 16000 })));
      expect(mock.drive.file('v6-doc').revisions.length).toBeGreaterThan(revisions);
      test.info().annotations.push({type: 'shared-pdf-ms', description: String(Date.now() - start)});
    }
    const reader = await device(browser, mock, ANA, { block: true });
    clients.push(reader);
    await reader.context.route(/\/files\/[^/?]+\?.*alt=media/, route =>
      route.request().url().includes('/files/v6-doc?') ? route.fallback() : route.abort());
    await openDoc(reader.page, { edit: false });
    expect((await session(reader.page)).snapshot).toBe((await session(a.page)).snapshot);
    expect([...problems, ...clients.flatMap(d => d.problems)]).toEqual([]);
  } finally {
    await Promise.all(clients.map(d => d.context.close()));
  }
});

test('a passive editor sees the first shared stroke without waiting for the solo poll', async ({ browser, page, mock, problems }) => {
  await seedDoc(page, mock, { permissions: [{ type: 'user', role: 'writer', emailAddress: BEN }] });
  const A = await device(browser, mock, ANA, { block: true });
  const B = await device(browser, mock, BEN, { block: true });
  try {
    await Promise.all([openDoc(A.page), openDoc(B.page, { edit: false })]);
    for (const d of [A, B]) {
      await expect.poll(async () => (await collab(d.page)).mode).toBe('Alone');
    }
    const base = (await session(B.page)).live;
    // The second device never draws or sends any discovery-triggering edits.
    await A.page.waitForTimeout(3000);
    const started = Date.now();
    const cdp = await A.context.newCDPSession(A.page);
    await stroke(A.page, cdp, line(120, 310));
    await expect.poll(async () => (await session(B.page)).live, { timeout: 8000, intervals: [100] }).toBe(base + 1);
    test.info().annotations.push({type: 'passive-editor-ms', description: String(Date.now() - started)});
    // History may be committed after the first stroke has already been sent.
    await expect.poll(async () => (await session(B.page)).snapshot === (await session(A.page)).snapshot,
      { timeout: 12_000 }).toBe(true);
    expect([...A.problems, ...B.problems, ...problems]).toEqual([]);
  } finally {
    await Promise.all([A.context.close(), B.context.close()]);
  }
});

async function penInput(a) {
  const cdp = await a.context.newCDPSession(a.page);
  const canvas = a.page.locator('canvas.page-canvas[data-page="0"]');
  await expect(canvas).toHaveAttribute('data-has-page-draw', '1');
  const box = await canvas.boundingBox();
  return (type, x) => cdp.send('Input.dispatchMouseEvent', { type, x: box.x + x * box.width / 794,
    y: box.y + 250 * box.height / 1123, button: 'left', buttons: type === 'mouseReleased' ? 0 : 1,
    pointerType: 'pen', force: 0.6, clickCount: 1 });
}

test('a solo commit sends the journal without broadcasting save status, then a second tab gets the next edit', async ({ browser, page, mock, problems }) => {
  await seedDoc(page, mock);
  const a = await device(browser, mock);
  try {
    await a.page.addInitScript(trackInkBroadcasts);
    await openDoc(a.page);
    const base = (await session(a.page)).live;
    const cdp = await a.context.newCDPSession(a.page);
    await stroke(a.page, cdp, line(101, 200));
    await expect.poll(() => a.page.evaluate(() => window.inkSync.batches)).toBeGreaterThan(0);
    expect(await a.page.evaluate(() => window.inkSync.presence)).toBe(0);
    const tab = await a.context.newPage();
    await openDoc(tab, { edit: false });
    await expect.poll(async () => (await session(tab)).live).toBe(base + 1);
    await stroke(a.page, cdp, line(101, 235));
    await expect.poll(async () => (await session(tab)).live).toBe(base + 2);
    await expect.poll(() => a.page.evaluate(() => window.inkSync.presence)).toBeGreaterThan(0);
    expect([...a.problems, ...problems]).toEqual([]);
  } finally {
    await a.context.close();
  }
});

test('solo ink skips broadcasts and a second tab sees the in-progress stroke from its first point', async ({ browser, page, mock, problems }) => {
  await seedDoc(page, mock);
  const a = await device(browser, mock);
  try {
    await a.page.addInitScript(trackInkBroadcasts);
    await openDoc(a.page);
    const base = (await session(a.page)).live;
    const send = await penInput(a);
    await send('mousePressed', 100);
    for (let x = 104; x <= 180; x += 4) await send('mouseMoved', x);
    expect(await a.page.evaluate(() => window.inkFrames)).toEqual([]);
    const tab = await a.context.newPage();
    await openDoc(tab, { edit: false });
    await expect.poll(async () => (await cmd(tab, 'collab.live'))[0]?.points, { timeout: 3000 }).toBe(21);
    await send('mouseMoved', 184);
    await expect.poll(async () => (await cmd(tab, 'collab.live'))[0]?.points, { timeout: 3000 }).toBe(22);
    expect((await session(tab)).live).toBe(base);
    // No additional pen motion while another reader joins. Existing readers
    // should keep the prefix and all readers must see the next point.
    const late = await a.context.newPage();
    await openDoc(late, { edit: false });
    await expect.poll(async () => (await cmd(late, 'collab.live'))[0]?.points, { timeout: 3000 }).toBe(22);
    await send('mouseMoved', 188);
    for (const reader of [tab, late]) {
      await expect.poll(() => cmd(reader, 'collab.live')).toMatchObject([{ ended: false, points: 23 }]);
    }
    await send('mouseReleased', 188);
    await expect.poll(async () => (await session(late)).live).toBe(base + 1);
    await expect.poll(() => cmd(late, 'collab.live')).toEqual([]);
    await same(a.page, late);
    await expect.poll(async () => (await session(tab)).live).toBe(base + 1);
    await expect.poll(async () => (await cmd(tab, 'collab.live')).length).toBe(0);
    expect(await a.page.evaluate(() => window.inkFrames[0])).toBe(0x10);
    expect([...a.problems, ...problems]).toEqual([]);
  } finally {
    await a.context.close();
  }
});

test('a tab requesting a full document during contact gets one snapshot with the new ink after lift', async ({ browser, page, mock, problems }) => {
  await seedDoc(page, mock);
  const a = await device(browser, mock);
  try {
    await a.page.addInitScript(() => {
      const Native = window.BroadcastChannel;
      window.BroadcastChannel = class extends Native {
        constructor(name) {
          super(name);
          if (!name.startsWith('ihn6:')) return;
          const tab = window.observerTab = new Native(name);
          window.snapshots = [];
          window.liveSamples = 0;
          tab.onmessage = ({ data }) => {
            const frame = new Uint8Array(data);
            if (frame[0] === 0x11) window.liveSamples++;
            if (frame[0] !== 0x08) return;
            let start = 1;
            while (frame[start++] & 128) {} // Skip the length prefix.
            // Compare the actual wire bytes with the editor's snapshot hash.
            let h = 0x6c62272e07bb014262b821756295c58dn;
            for (const byte of frame.subarray(start)) h = BigInt.asUintN(128, (h ^ BigInt(byte)) * 0x1000000000000000000013bn);
            window.snapshots.push(h.toString(16).padStart(32, '0'));
          };
        }
      };
    });
    await openDoc(a.page);
    const base = (await session(a.page)).live;
    const send = await penInput(a);
    await send('mousePressed', 100);
    // Have(empty version vector) asks for history older than the local journal.
    await a.page.evaluate(() => {
      for (let i = 0; i < 3; i++) window.observerTab.postMessage(Uint8Array.of(0x02, 0).buffer);
    });
    await send('mouseMoved', 180);
    await expect.poll(() => a.page.evaluate(() => window.liveSamples)).toBeGreaterThan(0);
    expect(await a.page.evaluate(() => window.snapshots)).toEqual([]);
    await send('mouseReleased', 180);
    await expect.poll(() => a.page.evaluate(() => window.snapshots.length), { intervals: [20] }).toBe(1);
    const saved = await session(a.page);
    expect(saved.live).toBe(base + 1);
    expect(saved.uncommitted).toBe(0);
    expect(await a.page.evaluate(() => window.snapshots)).toEqual([saved.snapshot]);
    expect([...a.problems, ...problems]).toEqual([]);
  } finally {
    await a.context.close();
  }
});

test('a remote append on dense paper paints only the new stroke, undo restores the old pixels', async ({ browser, mock }) => {
  const { id } = addScene(mock, 'dense-page', { title: 'Dense.pdf' });
  const a = await device(browser, mock);
  try {
    await openDoc(a.page, { id });
    const reader = await a.context.newPage();
    reader.on('pageerror', e => a.problems.push(e.message));
    await openDoc(reader, { id, edit: false });
    await same(a.page, reader);
    const base = (await session(reader)).live;
    expect(base).toBeGreaterThan(2000);
    const canvas = reader.locator('canvas.page-canvas[data-page="0"][data-has-page-draw="1"]');
    await canvas.evaluate(el => {
      const ctx = el.getContext('2d');
      window.fullPaints = 0;
      for (const op of ['clearRect', 'drawImage']) {
        const original = ctx[op];
        ctx[op] = function (...args) {
          window.fullPaints++;
          return original.apply(this, args);
        };
      }
    });
    const unchanged = () => canvas.evaluate(el => {
      const scale = el.width / 794;
      const data = el.getContext('2d').getImageData(110 * scale, 240 * scale, 60 * scale, 20 * scale).data;
      const initial = window.initialInk ??= data;
      return data.length === initial.length && data.every((value, i) => value === initial[i]);
    });
    await unchanged();
    await stroke(a.page, await a.context.newCDPSession(a.page), [[100, 250], [140, 250], [180, 250]]);
    await expect.poll(async () => (await session(reader)).live).toBe(base + 1);
    await expect.poll(unchanged).toBe(false);
    expect(await reader.evaluate(() => window.fullPaints)).toBe(0);
    await a.page.click('#btn-undo');
    await expect.poll(async () => (await session(reader)).live).toBe(base);
    await expect.poll(unchanged).toBe(true);
    await a.page.click('#btn-redo');
    await expect.poll(unchanged).toBe(false);
    await same(a.page, reader);

    // Provisional erasures hide runs before the batch arrives. The next
    // normal paint must resume with the committed order, including undo.
    await reader.evaluate(() => { delete window.initialInk; });
    await unchanged();
    await a.page.click('#btn-eraser');
    const erase = await penInput(a);
    await erase('mousePressed', 125);
    await erase('mouseMoved', 160);
    await expect.poll(async () => (await collab(reader)).erasing).toBe(1);
    await expect.poll(unchanged).toBe(false);
    expect((await session(reader)).live).toBe(base + 1);
    await erase('mouseReleased', 160);
    await expect.poll(async () => (await session(reader)).live).toBeLessThan(base + 1);
    await expect.poll(async () => (await collab(reader)).erasing).toBe(0);
    await a.page.click('#btn-undo');
    await expect.poll(unchanged).toBe(true);
    await same(a.page, reader);
    expect(a.problems).toEqual([]);
  } finally {
    await a.context.close();
  }
});

test('finishing a local stroke keeps ink that arrived during contact visible on the same page', async ({ browser, page, mock, problems }) => {
  await seedDoc(page, mock);
  const a = await device(browser, mock);
  try {
    await openDoc(a.page);
    const b = await a.context.newPage();
    await openDoc(b);
    const base = (await session(a.page)).live;
    const send = await penInput(a);
    const canvas = a.page.locator('canvas.page-canvas[data-page="0"]');
    const ink = () => canvas.evaluate(el => {
      const unit = el.width / 794;
      const ctx = el.getContext('2d');
      const dark = (x, y) => {
        const pixels = ctx.getImageData(x * unit - 3, y * unit - 3, 7, 7).data;
        for (let i = 0; i < pixels.length; i += 4) {
          if (pixels[i + 3] > 170 && pixels[i] + pixels[i + 1] + pixels[i + 2] < 430) return true;
        }
        return false;
      };
      return [dark(140, 250), dark(415, 340)];
    });
    expect(await ink()).toEqual([false, false]);
    await send('mousePressed', 100);
    await send('mouseMoved', 180);
    const other = await a.context.newCDPSession(b);
    await stroke(b, other, [[380,340],[415,340],[450,340]]);
    await expect.poll(async () => (await session(a.page)).live).toBe(base + 1);
    await send('mouseReleased', 180);
    await expect.poll(async () => (await session(a.page)).live).toBe(base + 2);
    await same(a.page, b);
    await expect.poll(ink, { timeout: 3000 }).toEqual([true, true]);
    expect([...a.problems, ...problems]).toEqual([]);
  } finally {
    await a.context.close();
  }
});

for (const [kind, fixture, label] of [[8, 'dense-fixture', 'full copy'], [3, 'dense-batch', 'large batch']]) {
test(`receiving a ${label} while writing waits for a pause and keeps the local stroke`, async ({ browser, mock, problems }) => {
  const a = await device(browser, mock);
  const { page } = a;
  try {
    await page.addInitScript(kind => {
      const Native = window.BroadcastChannel;
      window.BroadcastChannel = class extends Native {
        set onmessage(fn) {
          if (!this.name.startsWith('ihn6:') || !fn) { super.onmessage = fn; return; }
          window.incomingTab = new Native(this.name);
          window.mergeTimes = [];
          super.onmessage = event => {
            const start = performance.now();
            fn.call(this, event);
            if (new Uint8Array(event.data)[0] === kind) window.mergeTimes.push(performance.now() - start);
          };
        }
      };
    }, kind);
    await boot(page, '/?e2e=1');
    expect(await cmd(page, 'doc.create.new', { folder: '', name: 'Local' })).toBe(true);
    await expect.poll(async () => (await collab(page)).active).toBe(true);
    const send = await penInput(a);
    const payload = await cmd(page, 'doc.session.' + fixture);
    await send('mousePressed', 100);
    await send('mouseMoved', 130);
    await page.evaluate(([kind, base64]) => {
      const body = Uint8Array.from(atob(base64), c => c.charCodeAt(0));
      const header = kind === 3 ? [kind, 1] : [kind];
      for (let n = body.length; ; n >>>= 7) {
        header.push(n < 128 ? n : (n & 127) | 128);
        if (n < 128) break;
      }
      const frame = new Uint8Array(header.length + body.length);
      frame.set(header);
      frame.set(body, header.length);
      for (let i = 0; i < 3; i++) window.incomingTab.postMessage(frame.buffer);
    }, [kind, payload]);
    await page.waitForFunction(() => window.mergeTimes?.length === 3);
    if (process.env.BENCH_RECEIVE) console.log(label, 'ms', JSON.stringify(await page.evaluate(() => window.mergeTimes)));
    // Give the old per-frame queue enough opportunities to decode and
    // partially apply a large batch while the pen is still on the page.
    await page.evaluate(async () => {
      for (let i = 0; i < 16; i++) await new Promise(requestAnimationFrame);
    });
    await send('mouseMoved', 180);
    expect((await session(page)).pages).toBe(1);
    // Rest the tip in place. The quiet window starts on release, even
    // when the last move was a long time ago. Keep the local journal
    // available immediately, before the next letter.
    await page.waitForTimeout(300);
    await page.evaluate(() => {
      window.afterLift = new Promise(resolve => {
        window.addEventListener('pointerup', () => setTimeout(() => {
          const { pages, live } = window.__IHN_TEST_API__.cmd('doc.session.state');
          resolve({ pages, live });
        }, 70), { once: true, capture: true });
      });
    });
    await send('mouseReleased', 180);
    expect.soft(await page.evaluate(() => window.afterLift)).toEqual({ pages: 1, live: 1 });
    await expect.poll(async () => (await session(page)).live).toBe(1604);
    expect(await session(page)).toMatchObject({ pages: 4, uncommitted: 0 });
    expect([...a.problems, ...problems]).toEqual([]);
  } finally {
    await a.context.close();
  }
});
}

for (const reader of [BEN, ANA]) {
  const who = reader === ANA ? 'returning owner' : 'shared editor';
  test(`a passive editor receives ink during uninterrupted handwriting without P2P (${who})`, async ({ browser, page, mock, problems }) => {
    const permissions = reader === ANA ? [] : [{ type: 'user', role: 'writer', emailAddress: BEN }];
    await seedDoc(page, mock, { permissions });
    const a = await device(browser, mock, ANA, { block: true });
    const b = await device(browser, mock, reader, { block: true });
    try {
      if (reader === ANA) {
        // Only the first installation has written here. After leaving
        // its own record is the only evidence of a previous session.
        await openDoc(a.page);
        const pen = await a.context.newCDPSession(a.page);
        await stroke(a.page, pen, line(120, 180));
        await expect(a.page.locator('#save-indicator')).toHaveClass(/\bsaved\b/, { timeout: 20_000 });
        await a.page.click('#btn-drive-home svg');
        await expect(a.page.locator('#drive-home')).toBeVisible();
        await expect.poll(() => Object.entries(mock.drive.file('v6-doc').properties)
          .some(([k, v]) => k.startsWith('ihn6_') && v.split('|').at(-1).includes('l'))).toBe(true);
      }
      await Promise.all([openDoc(a.page), openDoc(b.page, { edit: false })]);
      for (const d of [a, b]) await expect.poll(async () => (await collab(d.page)).mode).toBe('Alone');
      await same(a.page, b.page);
      const base = (await session(b.page)).live;
      const cdp = await a.context.newCDPSession(a.page);
      const start = Date.now();
      let strokes = 0, visible = 0;
      while (Date.now() - start < 7500) {
        await stroke(a.page, cdp, line(120 + 50 * (strokes % 10), 280 + 22 * Math.floor(strokes / 10), 4));
        strokes++;
        if (!visible && (await session(b.page)).live > base) visible = Date.now() - start;
        await a.page.waitForTimeout(70);
      }
      expect(strokes).toBeGreaterThan(10);
      expect(visible).toBeGreaterThan(0);
      test.info().annotations.push({ type: 'continuous-first-ms', description: String(visible) });
      await same(a.page, b.page, 25_000);
      expect((await session(b.page)).live).toBe(base + strokes);
      expect([...a.problems, ...b.problems, ...problems]).toEqual([]);
    } finally {
      await Promise.all([a.context.close(), b.context.close()]);
    }
  });
}

test('two writers starting in the same millisecond keep independent live lines', async ({ browser, page, mock, problems }) => {
  await seedDoc(page, mock);
  const a = await device(browser, mock);
  try {
    await openDoc(a.page);
    const b = await a.context.newPage();
    await openDoc(b);
    const reader = await a.context.newPage();
    await openDoc(reader, { edit: false });
    const first = await penInput(a);
    const second = await penInput({ context: a.context, page: b });
    const base = (await session(reader)).live;
    const time = Date.now();
    for (const writer of [a.page, b]) await writer.evaluate(t => {
      const now = Date.now;
      Date.now = () => t;
      window.restoreClock = () => { Date.now = now; };
    }, time);
    const lengths = async () => (await cmd(reader, 'collab.live')).map(s => s.points).sort();
    await first('mousePressed', 90);
    // Contact itself publishes the dot, even if the nib then stays still.
    await expect.poll(lengths).toEqual([1]);
    await first('mouseMoved', 105);
    await expect.poll(lengths).toEqual([2]);
    await second('mousePressed', 510);
    await expect.poll(lengths).toEqual([1, 2]);
    for (const writer of [a.page, b]) await writer.evaluate(() => window.restoreClock());
    await second('mouseMoved', 520);
    await second('mouseMoved', 530);
    await expect.poll(lengths, { timeout: 3000 }).toEqual([2, 3]);
    await second('mouseReleased', 530);
    await expect.poll(lengths).toEqual([2]);
    await first('mouseMoved', 120);
    await expect.poll(lengths).toEqual([3]);
    await first('mouseReleased', 120);
    await expect.poll(lengths).toEqual([]);
    await expect.poll(async () => (await session(reader)).live).toBe(base + 2);
    await same(a.page, b);
    expect([...a.problems, ...problems]).toEqual([]);
  } finally {
    await a.context.close();
  }
});

test('a late InkEnd removes the live overlay when the committed stroke arrived first', async ({ browser, page, mock, problems }) => {
  await seedDoc(page, mock);
  const a = await device(browser, mock);
  try {
    await a.page.addInitScript(() => {
      const send = BroadcastChannel.prototype.postMessage;
      BroadcastChannel.prototype.postMessage = function (bytes) {
        if (this.name.startsWith('ihn6:') && bytes instanceof ArrayBuffer && new Uint8Array(bytes)[0] === 0x12) {
          window.deliverEnd = () => send.call(this, bytes);
          return;
        }
        return send.apply(this, arguments);
      };
    });
    await openDoc(a.page);
    const reader = await a.context.newPage();
    await openDoc(reader, { edit: false });
    const base = (await session(reader)).live;
    const send = await penInput(a);
    await send('mousePressed', 90);
    await send('mouseMoved', 105);
    const live = () => cmd(reader, 'collab.live');
    await expect.poll(live).toMatchObject([{ ended: false, points: 2 }]);
    await send('mouseReleased', 105);
    await expect.poll(async () => (await session(reader)).live).toBe(base + 1);
    expect(await live()).toMatchObject([{ ended: false }]);
    await a.page.evaluate(() => window.deliverEnd());
    await expect.poll(live, { timeout: 2000 }).toEqual([]);
    await same(a.page, reader);
    expect([...problems, ...a.problems]).toEqual([]);
  } finally {
    await a.context.close();
  }
});

test('repeating a live header mid-stroke does not erase the line or lose the next point', async ({ browser, page, mock, problems }) => {
  await seedDoc(page, mock);
  const a = await device(browser, mock);
  try {
    await a.page.addInitScript(() => {
      const send = BroadcastChannel.prototype.postMessage;
      BroadcastChannel.prototype.postMessage = function (bytes) {
        if (this.name.startsWith('ihn6:') && bytes instanceof ArrayBuffer && new Uint8Array(bytes)[0] === 0x10) {
          window.replayHeader = () => send.call(this, bytes);
        }
        return send.apply(this, arguments);
      };
    });
    await openDoc(a.page);
    const reader = await a.context.newPage();
    await openDoc(reader, { edit: false });
    const base = (await session(reader)).live;
    const send = await penInput(a);
    const live = () => cmd(reader, 'collab.live');
    await send('mousePressed', 90);
    await send('mouseMoved', 105);
    await expect.poll(live).toMatchObject([{ ended: false, points: 2 }]);
    await a.page.evaluate(() => window.replayHeader());
    await send('mouseMoved', 120);
    await expect.poll(live, { timeout: 2500 }).toMatchObject([{ ended: false, points: 3 }]);
    await send('mouseReleased', 120);
    await expect.poll(async () => (await session(reader)).live).toBe(base + 1);
    await expect.poll(live).toEqual([]);
    await same(a.page, reader);
    expect([...problems, ...a.problems]).toEqual([]);
  } finally {
    await a.context.close();
  }
});

test('a lift before the next animation frame sends every remaining point before InkEnd', async ({ browser, page, mock, problems }) => {
  await seedDoc(page, mock);
  const a = await device(browser, mock);
  try {
    await a.page.addInitScript(() => {
      const send = BroadcastChannel.prototype.postMessage;
      window.liveOrder = [];
      addEventListener('pointerdown', e => { window.livePenId = e.pointerId; }, true);
      BroadcastChannel.prototype.postMessage = function (bytes) {
        if (this.name.startsWith('ihn6:') && bytes instanceof ArrayBuffer) {
          const frame = new Uint8Array(bytes);
          // Both the offset and count fit into one byte for this short stroke.
          if (frame[0] === 0x11) window.liveOrder.push([frame[9], frame[10]]);
          if (frame[0] === 0x12) window.liveOrder.push('end');
        }
        return send.apply(this, arguments);
      };
    });
    await openDoc(a.page);
    const reader = await a.context.newPage();
    await openDoc(reader, { edit: false });
    const base = (await session(reader)).live;
    const send = await penInput(a);
    await send('mousePressed', 90);
    await send('mouseMoved', 105);
    await expect.poll(() => cmd(reader, 'collab.live')).toMatchObject([{ ended: false, points: 2 }]);
    await a.page.locator('canvas.page-canvas[data-page="0"]').evaluate(el => {
      const box = el.getBoundingClientRect();
      // Use the active pen id from the original contact.
      const id = window.livePenId;
      for (let i = 1; i <= 3; i++) el.dispatchEvent(new PointerEvent(i < 3 ? 'pointermove' : 'pointerup', {
        bubbles: true, isPrimary: true, pointerId: id, pointerType: 'pen', buttons: i < 3 ? 1 : 0,
        pressure: i < 3 ? 0.6 : 0, clientX: box.x + (105 + 15 * i) * box.width / 794, clientY: box.y + 250 * box.height / 1123
      }));
    });
    await expect.poll(async () => (await session(reader)).live).toBe(base + 1);
    expect(await a.page.evaluate(() => window.liveOrder)).toEqual([[0, 1], [1, 1], [2, 3], 'end']);
    await same(a.page, reader);
    expect([...problems, ...a.problems]).toEqual([]);
  } finally {
    await a.context.close();
  }
});

test('late readers get all 4097 samples in order without repainting the stationary pen', async ({ browser, page, mock, problems }) => {
  await seedDoc(page, mock);
  const a = await device(browser, mock);
  try {
    await a.page.addInitScript(() => {
      const send = BroadcastChannel.prototype.postMessage;
      window.packetSizes = [];
      BroadcastChannel.prototype.postMessage = function (bytes) {
        if (this.name.startsWith('ihn6:') && bytes instanceof ArrayBuffer && new Uint8Array(bytes)[0] === 0x11) {
          window.packetSizes.push(bytes.byteLength);
        }
        return send.apply(this, arguments);
      };
    });
    await openDoc(a.page);
    const base = (await session(a.page)).live;
    const canvas = a.page.locator('canvas.page-canvas[data-page="0"]');
    await canvas.evaluate(holdLongPen);
    const readers = [];
    let frames;
    for (let i = 0; i < 2; i++) {
      const tab = await a.context.newPage();
      readers.push(tab);
      await openDoc(tab, { edit: false });
      await expect.poll(() => cmd(tab, 'collab.live')).toMatchObject([{ ended: false, points: 4097 }]);
      const state = await cmd(a.page, 'editor.pen.state');
      if (i === 0) frames = state.frames;
      else expect(state.frames).toBe(frames);
    }
    const sizes = await a.page.evaluate(() => window.packetSizes);
    expect(sizes).toHaveLength(4);
    expect(Math.max(...sizes)).toBeLessThanOrEqual(60 * 1024);
    await canvas.evaluate(liftLongPen);
    for (const tab of readers) {
      await expect.poll(async () => (await session(tab)).live).toBe(base + 1);
      await expect.poll(() => cmd(tab, 'collab.live')).toEqual([]);
      await same(a.page, tab);
    }
    expect([...problems, ...a.problems]).toEqual([]);
  } finally {
    await a.context.close();
  }
});
