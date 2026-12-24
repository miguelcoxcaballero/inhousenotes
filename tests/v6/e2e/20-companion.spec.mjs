// 20-companion (docs/v6/BEHAVIOUR-CHANGES.md, W10): the notebook companion. The person connects their own model; when
// they pause it gets a picture of the page and answers in a lighter handwriting that never becomes part of the
// document, the PDF or the thumbnail; the eraser rubs it out; writing again calls the question off.
import fs from 'node:fs';
import { test, expect, seedSession, addScene, sceneId, v5Fixture, ANA } from '../mock/fixtures.mjs';

test.use({ serviceWorkers: 'block', viewport: { width: 1280, height: 900 } });

const cmd = (page, name, args) => page.evaluate(([n, a]) => window.__IHN_TEST_API__.cmd(n, a), [name, args]);
const agent = page => cmd(page, 'agent.state');
const LINK = { provider: 'openrouter', key: 'sk-or-v1-good', model: 'acme/see-1', name: 'Acme: See 1', effort: true, auto: true };

async function open(page, context, mock, link = LINK) {
  await seedSession(context, mock);
  if (link) await context.addInitScript(l => { if (!localStorage.getItem('inhouse_agent')) localStorage.setItem('inhouse_agent', JSON.stringify(l)); }, link);
  addScene(mock, 'template');
  await page.goto(`/?drive=${sceneId('template')}&e2e=1`);
  await page.waitForFunction(() => window.__IHN_TEST_API__);
  await expect.poll(async () => (await cmd(page, 'doc.open.state')).running, { timeout: 20_000 }).toBe(false);
  await page.click('#mode-toggle-btn');
  await expect(page.locator('#btn-agent')).toBeVisible();
}

async function pen(page, points, button = 'left', buttons = 1) {
  const cdp = await page.context().newCDPSession(page);
  const send = (type, [x, y], b) => cdp.send('Input.dispatchMouseEvent', { type, x, y, button, buttons: b, clickCount: 1, pointerType: 'pen', force: 0.5 });
  await send('mousePressed', points[0], buttons);
  for (const p of points.slice(1)) await send('mouseMoved', p, buttons);
  await send('mouseReleased', points.at(-1), 0);
  await cdp.detach();
}
/** Writes "2 + 2 =" by hand near (x, y). */
async function sum(page, x, y) {
  const two = dx => [[0, 8], [6, 0], [13, 2], [14, 9], [7, 18], [0, 26], [8, 26], [16, 25]].map(([a, b]) => [x + dx + a, y + b]);
  for (const s of [two(0), [[x + 26, y + 14], [x + 32, y + 14], [x + 40, y + 14]], [[x + 33, y + 6], [x + 33, y + 14], [x + 33, y + 22]], two(50), [[x + 76, y + 11], [x + 84, y + 11], [x + 92, y + 10]], [[x + 76, y + 18], [x + 84, y + 18], [x + 92, y + 17]]]) await pen(page, s);
}
const chats = mock => mock.ai.calls.filter(c => /completions|messages/.test(c.path));
const written = page => expect.poll(async () => { const s = await agent(page); return s.points > 0 && s.shown === s.points; }, { timeout: 15_000 }).toBe(true);
/** Colours of the companion's canvas: [inked pixels, mean r, g, b of the solid ones]. */
const pixels = page => page.evaluate(() => {
  const c = document.querySelector('.agent-ink');
  if (!c) return [0];
  const d = c.getContext('2d').getImageData(0, 0, c.width, c.height).data;
  let n = 0, r = 0, g = 0, b = 0;
  for (let i = 0; i < d.length; i += 4) if (d[i + 3] > 250) { n++; r += d[i]; g += d[i + 1]; b += d[i + 2]; }
  return [n, r / n, g / n, b / n].map(Math.round);
});

test('connecting a model: a bad key is refused, a good one lists the models that see', async ({ page, context, mock }) => {
  await open(page, context, mock, null);
  await page.click('#btn-agent');
  await expect(page.locator('#modal-agent')).toHaveClass(/visible/);
  if (process.env.IHN_SHOTS) { await page.waitForTimeout(500); await page.screenshot({ path: `${process.env.IHN_SHOTS}/connect.png` }); };
  await page.fill('#agent-key', ' sk-or-v1-bad ');
  await page.click('#btn-agent-connect');
  await expect(page.locator('#agent-status')).toHaveText('The key was not accepted.');
  await page.fill('#agent-key', 'sk-or-v1-good');
  await page.press('#agent-key', 'Enter');
  await expect(page.locator('.agent-model')).toHaveCount(2);
  await expect(page.locator('.agent-model').last()).toHaveText('Zeta: Look & LearnFree');
  await expect(page.locator('#agent-key')).toBeHidden();
  if (process.env.IHN_SHOTS) await page.screenshot({ path: `${process.env.IHN_SHOTS}/models.png` });
  await page.fill('#agent-search', 'zeta');
  await expect(page.locator('.agent-model')).toHaveCount(1);
  await page.fill('#agent-search', '');
  await page.locator('.agent-model', { hasText: 'See 1' }).click();
  await expect(page.locator('#modal-agent')).not.toHaveClass(/visible/);
  expect(await page.evaluate(() => JSON.parse(localStorage.getItem('inhouse_agent')))).toEqual(LINK);
  expect(await page.inputValue('#agent-key')).toBe('');
  // Connected: its panel opens by itself. Disconnecting forgets the key.
  await expect(page.locator('#agent-panel')).toHaveClass(/visible/);
  await page.click('#agent-more');
  await expect(page.locator('#agent-model-name')).toHaveText('Acme: See 1');
  await expect(page.locator('#agent-auto-toggle')).toBeChecked();
  if (process.env.IHN_SHOTS) await page.screenshot({ path: `${process.env.IHN_SHOTS}/menu.png` });
  await page.click('#agent-model');
  await page.click('#btn-agent-disconnect');
  expect(await page.evaluate(() => localStorage.getItem('inhouse_agent'))).toBe(null);
});

test('Claude: the key goes in its header and the picture as an image block', async ({ page, context, mock }) => {
  await open(page, context, mock, null);
  await page.click('#btn-agent');
  await page.click('#agent-provider-claude');
  await page.fill('#agent-key', 'sk-ant-good');
  await page.click('#btn-agent-connect');
  await page.locator('.agent-model', { hasText: 'Claude Test' }).click();
  mock.ai.answer = () => '{"read":"2+2=","items":[{"text":"4","x":300,"y":300}]}';
  await sum(page, 560, 300);
  await written(page);
  const { body, headers } = chats(mock)[0];
  expect(headers['anthropic-dangerous-direct-browser-access']).toBe('true');
  expect(body.model).toBe('claude-test');
  expect(body.messages[0].content[0].source.media_type).toBe('image/jpeg');
});

test('after a pause it answers in a lighter ink that never enters the notebook', async ({ page, context, mock }) => {
  await open(page, context, mock);
  let seen = null;
  mock.ai.delay = 500;
  mock.ai.answer = call => {
    seen = call.body;
    const m = /between x (\d+) and (\d+), y (\d+) and (\d+)/.exec(call.body.messages[1].content[0].text).slice(1).map(Number);
    return '```json\n' + JSON.stringify({ read: '2 + 2 =', items: [{ text: '4  ¡bien!', x: m[1] + 16, y: m[2] - 10 }, { text: 'Ahora prueba con 12 + 15: suma primero las unidades y luego las decenas.', x: m[0], y: m[3] + 30 }, { circle: [(m[0] + m[1]) / 2, (m[2] + m[3]) / 2, (m[1] - m[0]) / 2 + 24, 40] }] }) + '\n```';
  };
  const before = await cmd(page, 'doc.v5open.doc');
  await sum(page, 560, 300);
  await expect(page.locator('#btn-agent')).toHaveClass(/thinking/, { timeout: 8000 });
  await written(page);
  await expect(page.locator('#btn-agent')).not.toHaveClass(/thinking/);
  expect(chats(mock)).toHaveLength(1);
  const image = Buffer.from(seen.messages[1].content[1].image_url.url.split(',')[1], 'base64');
  expect(image.subarray(0, 2).toString('hex')).toBe('ffd8');
  if (process.env.IHN_SHOTS) {
    fs.writeFileSync(`${process.env.IHN_SHOTS}/seen.jpg`, image);
    fs.writeFileSync(`${process.env.IHN_SHOTS}/asked.txt`, seen.messages[1].content[0].text);
    await page.screenshot({ path: `${process.env.IHN_SHOTS}/answer.png` });
  }
  // The pen is #002FD9: its ink is half way to white.
  const state = await agent(page);
  expect(state.color).toBe('#8097ec');
  const [n, r, g, b] = await pixels(page);
  expect(n).toBeGreaterThan(300);
  expect([r, g, b].map((v, i) => Math.abs(v - [0x80, 0x97, 0xec][i]) < 6)).toEqual([true, true, true]);
  // The document holds the six strokes of the pen and nothing else.
  const strokes = d => JSON.stringify(d).split('"tool"').length;
  const after = await cmd(page, 'doc.v5open.doc');
  expect(strokes(after) - strokes(before)).toBeLessThanOrEqual(6);
  expect((await cmd(page, 'editor.pen.state')).strokes).toBe(6);
  expect(JSON.stringify(after).toLowerCase()).not.toContain('8097ec');
  // Reopened: it is gone.
  await page.reload();
  await page.waitForFunction(() => window.__IHN_TEST_API__);
  await expect.poll(async () => (await cmd(page, 'doc.open.state')).running, { timeout: 20_000 }).toBe(false);
  expect((await agent(page)).ghosts).toBe(0);
  await expect(page.locator('.agent-ink')).toHaveCount(0);
});

test('the eraser rubs a phrase out, a new answer replaces the old one, an empty one keeps it', async ({ page, context, mock }) => {
  await open(page, context, mock);
  mock.ai.answer = () => '{"read":"a","items":[{"text":"uno","x":200,"y":500},{"text":"dos","x":600,"y":500}]}';
  await sum(page, 560, 250);
  await written(page);
  const first = await agent(page);
  const at = await page.evaluate(([x, y]) => { const r = document.querySelector('.agent-ink').getBoundingClientRect(); return [r.x, r.y + r.height / 2, r.width]; }, []);
  await page.click('#btn-eraser');
  const y = at[1];
  await pen(page, Array.from({ length: 12 }, (_, i) => [at[0] - 10 + i * 6, y]));
  await expect.poll(async () => (await agent(page)).ghosts).toBeLessThan(first.ghosts);
  const left = (await agent(page)).ghosts;
  expect(left).toBeGreaterThan(0);
  await page.locator('#toolbar [data-tool="pen"]').first().click();
  mock.ai.answer = () => '{"read":"b","items":[]}';
  await sum(page, 560, 330);
  await expect.poll(() => chats(mock).length, { timeout: 10_000 }).toBe(2);
  await expect.poll(async () => (await agent(page)).asking).toBe(false);
  expect((await agent(page)).ghosts).toBe(left);
  // The second question remembers the first.
  expect(chats(mock)[1].body.messages[1].content[0].text).toContain('They wrote: a You answered: uno / dos');
  await page.click('#btn-agent');
  await page.click('#agent-more');
  await page.click('#agent-clear');
  expect((await agent(page)).ghosts).toBe(0);
});

test('writing again calls the question off; a refused key or no credit is said once', async ({ page, context, mock }) => {
  await open(page, context, mock);
  mock.ai.delay = 1500;
  mock.ai.answer = () => '{"items":[{"text":"tarde","x":200,"y":500}]}';
  await sum(page, 560, 250);
  await expect(page.locator('#btn-agent')).toHaveClass(/thinking/, { timeout: 8000 });
  await expect.poll(() => chats(mock).length).toBe(1);
  await sum(page, 560, 330);
  await expect(page.locator('#btn-agent')).not.toHaveClass(/thinking/);
  await page.waitForTimeout(1700);
  expect((await agent(page)).answers).toBe(0);
  await written(page);
  expect(chats(mock)).toHaveLength(2);
  mock.ai.delay = 0;
  mock.ai.fail = { status: 402, body: { error: { message: 'Insufficient credits' } } };
  await sum(page, 560, 410);
  await expect(page.locator('#soon-toast')).toHaveText('There is no credit left on this key.', { timeout: 8000 });
  const calls = chats(mock).length;
  await sum(page, 760, 410);
  await page.waitForTimeout(3000);
  expect(chats(mock)).toHaveLength(calls); // no more automatic questions
  mock.ai.fail = null;
  await page.click('#btn-agent');
  await page.click('#agent-more');
  await page.click('#agent-now');
  await expect.poll(async () => (await agent(page)).answers, { timeout: 8000 }).toBe(2);
});

test('with the switch off it only answers when asked, and an unconnected companion never calls', async ({ page, context, mock }) => {
  await open(page, context, mock, { ...LINK, auto: false });
  mock.ai.answer = () => 'Plain words, no JSON';
  await sum(page, 560, 250);
  await page.waitForTimeout(3200);
  expect(chats(mock)).toHaveLength(0);
  await page.click('#btn-agent');
  await page.click('#agent-more');
  await page.click('#agent-now');
  await written(page);
  expect(chats(mock)).toHaveLength(1);
  await page.setViewportSize({ width: 390, height: 800 });
  await page.waitForTimeout(600);
  if (process.env.IHN_SHOTS) await page.screenshot({ path: `${process.env.IHN_SHOTS}/phone.png` });
});

test('formulas in LaTeX are written by hand, also when the model forgets to double its backslashes', async ({ page, context, mock }) => {
  await open(page, context, mock);
  mock.ai.answer = () => String.raw`{"read":"f","items":[{"text":"Usa la fórmula:\n$$x = \frac{-b \pm \sqrt{b^2 - 4ac}}{2a}$$\ny queda $x = \frac{3}{4}$","x":120,"y":620},{"text":"$\int_0^1 x^2 dx = \frac{1}{3}$","x":700,"y":640}]}`.replaceAll('\\\\', '\\');
  await sum(page, 560, 250);
  await written(page);
  const state = await agent(page);
  expect(state.box[3] - state.box[1]).toBeGreaterThan(90); // three rows, one of them two storeys high
  if (process.env.IHN_SHOTS) await page.screenshot({ path: `${process.env.IHN_SHOTS}/latex.png` });
});

// A recogniser that hears what the test says.
const EARS = () => {
  window.ears = { starts: 0, langs: [], on: null };
  window.SpeechRecognition = class {
    start() { ears.starts++; ears.langs.push(this.lang); ears.on = this; }
    abort() { if (ears.on === this) { ears.on = null; setTimeout(() => { this.onerror?.({ error: 'aborted' }); this.onend?.(); }); } }
  };
  window.hear = text => ears.on.onresult({ results: [[{ transcript: text }]] });
  window.quiet = error => { const it = ears.on; ears.on = null; if (error) it.onerror({ error }); it.onend(); };
};
// The scroll handle at the right edge stays free, wherever it is.
const clearOfHandle = async page => {
  const [panel, handle] = await page.evaluate(() => ['#agent-panel', '#document-fast-scroll'].map(s => { const r = document.querySelector(s).getBoundingClientRect(); return { left: r.left, right: r.right, width: r.width }; }));
  expect(handle.width).toBeGreaterThan(20);
  expect(panel.left).toBeGreaterThanOrEqual(8);
  expect(panel.right).toBeLessThanOrEqual(handle.left);
};
const question = mock => chats(mock).at(-1).body.messages[1].content[0].text;

test('the panel at the top right listens, shows the words, answers on the page and listens again', async ({ page, context, mock }) => {
  await context.addInitScript(EARS);
  mock.ai.credits = { total_credits: 10, total_usage: 7.5 };
  mock.ai.delay = 400;
  mock.ai.answer = () => '{"read":"-","items":[{"text":"Son 4","x":200,"y":300}]}';
  await open(page, context, mock, { ...LINK, auto: false, voice: 'es-ES' });
  await page.click('#btn-agent');
  const panel = page.locator('#agent-panel');
  await expect(panel).toHaveClass(/listening/);
  await page.waitForTimeout(300);
  const box = await panel.boundingBox();
  expect(box.x + box.width).toBeCloseTo(1240, 0);
  await clearOfHandle(page);
  expect(box.y).toBeLessThan(140);
  await expect(page.locator('#agent-left')).toHaveText('$2.50');
  await page.evaluate(() => hear('cuánto es dos más'));
  await expect(page.locator('#agent-say')).toHaveValue('cuánto es dos más');
  if (process.env.IHN_SHOTS) await page.screenshot({ path: `${process.env.IHN_SHOTS}/voice.png` });
  await sum(page, 560, 300); // the pen does not interrupt the voice
  await page.evaluate(() => { hear('cuánto es dos más dos'); quiet(); });
  await expect(panel).toHaveClass(/thinking/);
  await expect(page.locator('#agent-say')).toHaveValue('');
  await sum(page, 760, 300); // nor the question on its way
  await written(page);
  expect(chats(mock)).toHaveLength(1);
  expect(question(mock)).toContain('They have just said to you: "cuánto es dos más dos"');
  await expect(panel).toHaveClass(/listening/);
  expect(await page.evaluate(() => [ears.starts, ears.langs[0]])).toEqual([2, 'es-ES']);
  // The button closes the microphone, and it stays closed the next time.
  await page.click('#agent-mic');
  await expect(panel).not.toHaveClass(/listening/);
  await page.click('#agent-hide');
  await expect(panel).not.toHaveClass(/visible/);
  await page.click('#btn-agent');
  await page.waitForTimeout(200);
  expect(await page.evaluate(() => ears.starts)).toBe(2);
  // Read mode puts it away.
  await page.click('#agent-mic');
  await expect(panel).toHaveClass(/listening/);
  await page.click('#mode-toggle-btn');
  await expect(panel).not.toHaveClass(/visible/);
  expect(await page.evaluate(() => ears.on)).toBe(null);
});

test('it can be typed to; a failed question comes back; a refused microphone and a browser without one', async ({ page, context, mock }) => {
  await context.addInitScript(EARS);
  mock.ai.keyInfo = { limit: 5, limit_remaining: 4.25, usage: 0.75 };
  mock.ai.answer = () => '{"read":"-","items":[{"text":"vale","x":200,"y":300}]}';
  await open(page, context, mock, { ...LINK, auto: false });
  await page.click('#btn-agent');
  await page.evaluate(() => quiet('not-allowed'));
  await expect(page.locator('#soon-toast')).toHaveText('Allow the microphone to talk.');
  await expect(page.locator('#agent-left')).toHaveText('$4.25');
  mock.ai.fail = { status: 429, body: {} };
  await page.fill('#agent-say', 'haz un esquema');
  await page.press('#agent-say', 'Enter');
  await expect(page.locator('#soon-toast')).toContainText('busy');
  await expect(page.locator('#agent-say')).toHaveValue('haz un esquema');
  mock.ai.fail = null;
  await page.press('#agent-say', 'Enter');
  await written(page);
  expect(question(mock)).toContain('"haz un esquema"');
  await expect(page.locator('#agent-panel')).not.toHaveClass(/listening/);
  await page.click('#agent-more');
  await expect(page.locator('#agent-credit-text')).toHaveText('$4.25 left');
  await page.selectOption('#agent-voice', 'de-DE');
  expect(await page.evaluate(() => JSON.parse(localStorage.getItem('inhouse_agent')).voice)).toBe('de-DE');
  if (process.env.IHN_SHOTS) await page.screenshot({ path: `${process.env.IHN_SHOTS}/panel-more.png` });
  await page.setViewportSize({ width: 390, height: 800 });
  await page.waitForTimeout(500);
  await clearOfHandle(page);
  if (process.env.IHN_SHOTS) await page.screenshot({ path: `${process.env.IHN_SHOTS}/panel-phone.png` });
  await page.evaluate(() => { window.SpeechRecognition = window.webkitSpeechRecognition = undefined; });
  await page.click('#agent-mic');
  await expect(page.locator('#agent-mic')).toBeHidden();
});

test('allowed to read Drive, it finds a file, looks at its pages and only ever reads', async ({ page, context, mock }) => {
  await open(page, context, mock, { ...LINK, auto: false, mute: true });
  mock.drive.addFile({ id: 'doc-physics', name: "Newton's laws", mimeType: 'application/vnd.google-apps.document', owner: ANA }).exported = v5Fixture('structure-changed').pdf;
  mock.drive.addFile({ id: 'pdf-physics', name: 'Newton exam.pdf', owner: ANA, data: v5Fixture('template').pdf });
  mock.drive.addFile({ id: 'txt-notes', name: 'Newton notes.txt', mimeType: 'text/plain', owner: ANA, data: Buffer.from('F = m·a') });
  const sent = [];
  page.on('request', r => { if (/googleapis\.com\/(upload\/)?drive/.test(r.url())) sent.push([r.method(), decodeURIComponent(r.url())]); });
  await page.click('#btn-agent');
  await page.click('#agent-more');
  await expect(page.locator('#agent-drive-toggle')).not.toBeChecked();
  // Not allowed: the model is not told about Drive and an errand of its own goes nowhere.
  mock.ai.answer = () => '{"find":"newton"}';
  await page.fill('#agent-say', 'busca newton');
  await page.press('#agent-say', 'Enter');
  await expect.poll(() => chats(mock).length).toBe(1);
  await expect.poll(async () => (await agent(page)).asking).toBe(false);
  expect(chats(mock)[0].body.messages[0].content).not.toContain('Google Drive');
  expect(sent.filter(([, u]) => u.includes('newton'))).toEqual([]);

  await page.check('#agent-drive-toggle');
  expect(await page.evaluate(() => JSON.parse(localStorage.getItem('inhouse_agent')).drive)).toBe(true);
  sent.length = 0;
  const steps = ['{"find":"Newton"}', '{"open":"made-up"}', '```json\n{"open":"doc-physics","pages":[2,3,99]}\n```', '{"open":"doc-physics","pages":[1]}', '{"open":"txt-notes"}', '{"read":"-","items":[{"text":"Está en la página 2","x":200,"y":300}]}'];
  const from = chats(mock).length;
  mock.ai.answer = () => steps[chats(mock).length - from - 1];
  await page.fill('#agent-say', '¿dónde sale la segunda ley?');
  await page.press('#agent-say', 'Enter');
  await written(page);
  expect(chats(mock)).toHaveLength(from + steps.length);
  const said = chats(mock).at(-1).body.messages;
  const got = n => said[2 * n + 1].content;
  const words = n => got(n).at(-1).text;
  expect(said.map(m => m.role).slice(1)).toEqual(Array.from({ length: 11 }, (_, i) => (i % 2 ? 'assistant' : 'user')));
  expect(words(1)).toContain("doc-physics | Newton's laws | Google document");
  expect(words(1)).toContain('pdf-physics | Newton exam.pdf | PDF');
  expect(words(2)).toContain('no such file');
  expect(words(3)).toContain('3 pages in all. The pictures are its pages 2, 3.');
  expect(got(3)).toHaveLength(3);
  const picture = Buffer.from(got(3)[0].image_url.url.split(',')[1], 'base64');
  expect(picture.subarray(0, 2).toString('hex')).toBe('ffd8');
  expect(picture.length).toBeGreaterThan(5000);
  expect(got(3)[0].image_url.url).not.toBe(got(3)[1].image_url.url);
  if (process.env.IHN_SHOTS) fs.writeFileSync(`${process.env.IHN_SHOTS}/drive-page.jpg`, picture);
  expect(words(4)).toContain('its pages 1');
  expect(words(5)).toContain('F = m·a');
  const ours = sent.filter(([, u]) => /doc-physics|txt-notes|pdf-physics|contains 'Newton'/.test(u));
  expect(ours.map(([m]) => m)).toEqual(['GET', 'GET', 'GET']); // the list, the document once, the text
});
