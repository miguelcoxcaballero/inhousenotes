// 20-companion (docs/v6/BEHAVIOUR-CHANGES.md, W10): the notebook companion. The person connects their own model; when
// they pause it gets a picture of the page and answers in a lighter handwriting that never becomes part of the
// document, the PDF or the thumbnail; the eraser rubs it out; writing again calls the question off.
import fs from 'node:fs';
import { test, expect, seedSession, addScene, sceneId, v5Fixture, ANA } from '../mock/fixtures.mjs';

test.use({ serviceWorkers: 'block', viewport: { width: 1280, height: 900 } });

const cmd = (page, name, args) => page.evaluate(([n, a]) => window.__IHN_TEST_API__.cmd(n, a), [name, args]);
const agent = page => cmd(page, 'agent.state');
const LINK = { provider: 'openrouter', key: 'sk-or-v1-good', model: 'acme/see-1', name: 'Acme: See 1', effort: true, auto: true };

async function open(page, context, mock, link = LINK, query = '', scene = 'template') {
  await seedSession(context, mock);
  // It speaks by itself only with its panel open.
  const auto = link?.auto && link.mute === undefined;
  if (auto) link = { ...link, mute: true };
  if (link) await context.addInitScript(l => { if (!localStorage.getItem('inhouse_agent')) localStorage.setItem('inhouse_agent', JSON.stringify(l)); }, link);
  addScene(mock, scene);
  await page.goto(`/?drive=${sceneId(scene)}&e2e=1${query}`);
  await page.waitForFunction(() => window.__IHN_TEST_API__);
  await expect.poll(async () => (await cmd(page, 'doc.open.state')).running, { timeout: 20_000 }).toBe(false);
  await page.click('#mode-toggle-btn');
  await expect(page.locator('#btn-agent')).toBeVisible();
  if (auto) await page.click('#btn-agent');
}

/** The field is in the card of the bulb. */
const type = async (page, words) => {
  if (!await page.locator('#agent-say').isVisible()) await page.click('#agent-more');
  await page.fill('#agent-say', words);
};
const now = async page => { await type(page, ''); await page.click('#agent-send'); };
const wipe = async page => { await type(page, 'bórralo todo'); await page.press('#agent-say', 'Enter'); await expect.poll(async () => (await agent(page)).ghosts).toBe(0); };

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
  // Nobody asked: that it is looking is not shown.
  await expect.poll(() => chats(mock).length, { timeout: 8000 }).toBe(1);
  await expect(page.locator('#btn-agent')).not.toHaveClass(/thinking/);
  await expect(page.locator('#agent-panel')).not.toHaveClass(/thinking/);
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
  const at = await page.evaluate(b => { const w = document.querySelector('.agent-ink').parentElement, r = w.getBoundingClientRect(), k = r.width / w.offsetWidth; return [r.x + b[0] * k, r.y + (b[1] + b[3]) / 2 * k]; }, first.box);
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
  await wipe(page);
  expect((await agent(page)).ghosts).toBe(0);
});

test('writing again calls the question off; a refused key or no credit is said once', async ({ page, context, mock }) => {
  await open(page, context, mock);
  mock.ai.delay = 1500;
  mock.ai.answer = () => '{"items":[{"text":"tarde","x":200,"y":500}]}';
  await sum(page, 560, 250);
  await expect.poll(() => chats(mock).length, { timeout: 8000 }).toBe(1);
  await sum(page, 560, 330);
  await expect.poll(async () => (await agent(page)).asking).toBe(false);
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
  await now(page);
  await expect.poll(async () => (await agent(page)).answers, { timeout: 8000 }).toBe(2);
});

test('an answer that is cut off is asked again by itself, and what came complete is used', async ({ page, context, mock }) => {
  await open(page, context, mock);
  const half = { cut: '{"read":"2+2","items":[{"text":"cuatro","x":200,"y":500},{"text":"porque' };
  mock.ai.answer = () => chats(mock).length === 1 ? { cut: '' } : '{"items":[{"text":"cuatro","x":200,"y":500}]}';
  await sum(page, 560, 250);
  await expect.poll(async () => (await agent(page)).answers, { timeout: 8000 }).toBe(1);
  const sent = chats(mock).map(c => c.body);
  expect(sent.map(b => b.max_tokens)).toEqual([16000, 32000]);
  expect(JSON.stringify(sent[1].messages)).toContain('was cut off');
  // Cut off twice: the complete part is written at once and again with the second try, and nothing is said.
  mock.ai.answer = () => half;
  await sum(page, 560, 330);
  await expect.poll(async () => (await agent(page)).answers, { timeout: 8000 }).toBe(3);
  expect(chats(mock)).toHaveLength(4);
  // The credit pays a shorter answer only.
  let poor = true;
  Object.defineProperty(mock.ai, 'fail', { configurable: true, get: () => poor && chats(mock).at(-1).body.max_tokens > 3120 ? { status: 402, body: { error: { message: 'You requested up to 16000 tokens, but can only afford 3120.' } } } : null });
  mock.ai.answer = () => '{"items":[{"text":"vale","x":200,"y":500}]}';
  await sum(page, 560, 410);
  await expect.poll(async () => (await agent(page)).answers, { timeout: 8000 }).toBe(4);
  expect(chats(mock).at(-1).body.max_tokens).toBe(3120);
  await expect(page.locator('#soon-toast')).not.toBeVisible();
  Object.defineProperty(mock.ai, 'fail', { configurable: true, writable: true, value: null });
});

test('it sees its draft on the page while they read the question, and corrects it; nothing waits for that', async ({ page, context, mock }) => {
  await open(page, context, mock);
  const say = async text => { await type(page, text); await page.press('#agent-say', 'Enter'); };
  let give; const slow = new Promise(done => give = done);
  let seen = 0;
  mock.ai.answer = () => '{"write":"¿Lo escribo?","items":[{"text":"cuatro","x":200,"y":500}]}';
  mock.ai.verdict = async () => { if (++seen > 1) return '{"ok": true}'; await slow; return '{"items":[{"text":"son cuatro","x":300,"y":620}],"size":1.4}'; };
  await say('escribe el resultado en mi cuaderno');
  // The question is there although the model is still looking.
  await expect(page.locator('#agent-ask-text')).toHaveText('¿Lo escribo?', { timeout: 8000 });
  await expect.poll(() => mock.ai.checks.length, { timeout: 8000 }).toBe(1);
  expect((await agent(page)).asking).toBe(false);
  const before = (await agent(page)).box;
  give();
  await expect.poll(() => mock.ai.checks.length, { timeout: 8000 }).toBe(2);
  const after = (await agent(page)).box;
  expect(after[1]).toBeGreaterThan(before[1] + 30);
  await expect(page.locator('#agent-ask-text')).toHaveText('¿Lo escribo?');
  // The picture that it got shows its writing where the text says.
  const last = mock.ai.checks[1].body.messages.at(-1).content;
  const told = last.at(-1).text.match(/"son cuatro" takes x (\d+) to (\d+), y (\d+) to (\d+)/).slice(1).map(Number);
  expect(Math.abs(told[0] - 300)).toBeLessThan(12);
  expect(Math.abs(told[2] - 620)).toBeLessThan(25);
  const ink = await page.evaluate(async ([url, [l, r, t, b]]) => {
    const i = new Image(); i.src = url; await i.decode();
    const c = document.createElement('canvas'); c.width = i.width; c.height = i.height;
    const x = c.getContext('2d'); x.drawImage(i, 0, 0);
    const d = x.getImageData(l, t, r - l, b - t).data; let n = 0;
    for (let k = 0; k < d.length; k += 4) if (d[k] < 200 && d[k + 2] - d[k] > 25) n++;
    return n;
  }, [last[0].image_url.url, told]);
  expect(ink).toBeGreaterThan(60);
  expect(chats(mock)).toHaveLength(1);
  await expect(page.locator('#soon-toast')).not.toBeVisible();
});

test('an answer on the page is there without a second question to the model', async ({ page, context, mock }) => {
  await open(page, context, mock);
  mock.ai.answer = () => '{"items":[{"text":"cuatro","x":200,"y":500}]}';
  await sum(page, 560, 250);
  await expect.poll(async () => (await agent(page)).answers, { timeout: 8000 }).toBe(1);
  await page.waitForTimeout(600);
  expect([chats(mock).length, mock.ai.checks.length]).toEqual([1, 0]);
});

test('with the switch off it only answers when asked, and an unconnected companion never calls', async ({ page, context, mock }) => {
  await open(page, context, mock, { ...LINK, auto: false, quiet: true });
  mock.ai.answer = () => 'Plain words, no JSON';
  await sum(page, 560, 250);
  await page.waitForTimeout(3200);
  expect(chats(mock)).toHaveLength(0);
  await page.click('#btn-agent');
  await now(page);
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
  window.AudioContext = window.webkitAudioContext = undefined; // it cannot record: the recogniser listens
  window.ears = { starts: 0, langs: [], on: null, asked: 0, refuse: false, mute: false };
  navigator.mediaDevices.getUserMedia = async () => {
    ears.asked++;
    if (ears.refuse) throw new DOMException('', 'NotAllowedError');
    return { getTracks: () => [{ stop() {} }] };
  };
  navigator.permissions.query = async () => ({ state: 'prompt' });
  window.SpeechRecognition = class {
    start() { ears.starts++; ears.langs.push(this.lang); ears.on = this; if (!ears.mute) setTimeout(() => this.onaudiostart?.()); }
    abort() { if (ears.on === this) { ears.on = null; setTimeout(() => { this.onerror?.({ error: 'aborted' }); this.onend?.(); }); } }
  };
  // The sentences of one session stay in its results, as in a browser: `hear` changes the last one, `rest` ends it.
  const said = (text, isFinal) => { const it = ears.on, all = it.all ||= []; if (!all.length || all.at(-1).isFinal) all.push(null); all[all.length - 1] = Object.assign([{ transcript: text ?? it.last }], { isFinal }); it.last = text ?? it.last; it.onresult({ results: all }); };
  window.hear = text => said(text, false);
  window.rest = () => said(null, true);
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

test('the panel at the top right listens, shows the words, answers on the page and goes on listening', async ({ page, context, mock }) => {
  await context.addInitScript(EARS);
  mock.ai.credits = { total_credits: 10, total_usage: 7.5 };
  mock.ai.delay = 400;
  mock.ai.answer = () => '{"read":"-","items":[{"text":"Son 4","x":200,"y":300}]}';
  await open(page, context, mock, { ...LINK, auto: false, quiet: true, voice: 'es-ES' });
  await page.click('#btn-agent');
  const panel = page.locator('#agent-panel');
  await expect(panel).toHaveClass(/listening/);
  await page.waitForTimeout(300);
  const box = await panel.boundingBox();
  expect(box.x + box.width).toBeCloseTo(1240, 0);
  await clearOfHandle(page);
  expect(box.y).toBeLessThan(140);
  await expect(page.locator('#agent-credit-text')).toHaveText('$2.50');
  await page.evaluate(() => hear('cuánto es dos más'));
  await expect(panel).toHaveClass(/talking/);
  await expect(page.locator('#agent-say')).toHaveValue(''); // their words are not shown
  if (process.env.IHN_SHOTS) await page.screenshot({ path: `${process.env.IHN_SHOTS}/voice.png` });
  await sum(page, 560, 300); // the pen does not interrupt the voice
  await page.evaluate(() => { hear('cuánto es dos más dos'); rest(); });
  await expect(panel).toHaveClass(/thinking/);
  await expect(panel).toHaveClass(/listening/);
  await expect(page.locator('#agent-say')).toHaveValue('');
  await sum(page, 760, 300); // nor the question on its way
  await written(page);
  expect(chats(mock)).toHaveLength(1);
  expect(question(mock)).toContain('They have just said to you: "cuánto es dos más dos"');
  await expect(panel).toHaveClass(/listening/);
  expect(await page.evaluate(() => [ears.starts, ears.langs[0]])).toEqual([1, 'es-ES']); // the same session all along
  // The button closes the microphone, and it stays closed the next time.
  await page.click('#agent-mic');
  await expect(panel).not.toHaveClass(/listening/);
  await page.click('#btn-agent');
  await expect(panel).not.toHaveClass(/visible/);
  await page.click('#btn-agent');
  await page.waitForTimeout(200);
  expect(await page.evaluate(() => [ears.starts, ears.on])).toEqual([1, null]);
  // Read mode puts it away.
  await page.click('#agent-mic');
  await expect(panel).toHaveClass(/listening/);
  await page.click('#mode-toggle-btn');
  await expect(panel).not.toHaveClass(/visible/);
  expect(await page.evaluate(() => ears.on)).toBe(null);
});

test('the microphone stays on until they turn it off: silences, answers, typing, another tab, a lost connection', async ({ page, context, mock }) => {
  await context.addInitScript(EARS);
  mock.ai.answer = () => '{"read":"-","items":[]}';
  await open(page, context, mock, { ...LINK, auto: false, quiet: true });
  const panel = page.locator('#agent-panel'), say = page.locator('#agent-say'), toast = page.locator('#soon-toast');
  const starts = () => page.evaluate(() => ears.on ? ears.starts : 0);
  await page.click('#btn-agent');
  await expect(panel).toHaveClass(/listening/);
  // Browsers stop after a silence: it opens again, and nothing is asked.
  await page.waitForTimeout(1600);
  await page.evaluate(() => quiet('no-speech'));
  await expect.poll(starts).toBe(2);
  await expect(panel).toHaveClass(/listening/);
  // One that stops at once is not started in a frenzy.
  const calm = await page.evaluate(async () => { const from = ears.starts; for (let i = 0; i < 40; i++) { if (ears.on) quiet('aborted'); await new Promise(go => setTimeout(go, 50)); } return ears.starts - from; });
  expect(calm).toBeLessThan(5);
  await expect.poll(starts, { timeout: 12_000 }).toBeGreaterThan(2);
  expect(chats(mock)).toHaveLength(0);
  // A recogniser that ends with its sentence, and what they add before the answer comes.
  mock.ai.delay = 700;
  await page.evaluate(() => { hear('qué es'); quiet(); });
  await expect(panel).toHaveClass(/thinking/);
  await expect.poll(starts).toBeGreaterThan(0);
  await page.evaluate(() => { hear('un átomo'); rest(); });
  await expect.poll(() => chats(mock).length && question(mock)).toContain('"qué es un átomo"');
  await idle(page);
  await expect(page.getByText('Nothing to add here.')).toHaveCount(0); // it was not for the companion: not a word
  await expect(panel).toHaveClass(/listening/);
  // Typing leaves it on, and the words that it hears meanwhile do not mix with the typed ones.
  await type(page, 'dibuja');
  await page.evaluate(() => { hear('ponlo en grande'); });
  await expect(say).toHaveValue('dibuja');
  await page.evaluate(() => rest());
  await expect.poll(() => question(mock)).toContain('"ponlo en grande"');
  await expect(say).toHaveValue('dibuja');
  await idle(page);
  await page.press('#agent-say', 'Enter');
  await expect.poll(() => question(mock)).toContain('"dibuja"');
  await expect(say).toHaveValue('');
  await idle(page);
  await expect(panel).toHaveClass(/listening/);
  // In another tab nobody listens; back here, it does.
  const seen = hidden => page.evaluate(hidden => { Object.defineProperty(document, 'hidden', { configurable: true, get: () => hidden }); Object.defineProperty(document, 'visibilityState', { configurable: true, get: () => hidden ? 'hidden' : 'visible' }); document.dispatchEvent(new Event('visibilitychange')); }, hidden);
  await seen(true);
  await expect.poll(() => page.evaluate(() => ears.on)).toBe(null);
  await page.waitForTimeout(700);
  expect(await starts()).toBe(0);
  await seen(false);
  await expect.poll(starts).toBeGreaterThan(0);
  await page.evaluate(() => quiet('network'));
  await expect(toast).toHaveText('Voice needs a connection.');
  await expect.poll(starts).toBeGreaterThan(0);
  await expect(panel).toHaveClass(/listening/);
  // Off is off.
  await page.click('#agent-mic');
  await page.waitForTimeout(900);
  expect(await starts()).toBe(0);
  await expect(page.locator('#agent-mic')).toHaveAttribute('aria-pressed', 'false');
  expect(await page.evaluate(() => JSON.parse(localStorage.getItem('inhouse_agent')).mute)).toBe(true);
});

test('the microphone\'s button never makes it think, what was said is always answered, and what is said around them does not hold up an answer', async ({ page, context, mock }) => {
  await context.addInitScript(EARS);
  await open(page, context, mock, { ...LINK, voice: 'es-ES' });
  const panel = page.locator('#agent-panel'), say = page.locator('#agent-say'), mic = page.locator('#agent-mic');
  await mic.click();
  await expect(panel).toHaveClass(/listening/);
  // A look of its own is on its way while they turn the microphone off and on.
  mock.ai.delay = 2500;
  await sum(page, 560, 300);
  await expect.poll(() => chats(mock).length, { timeout: 8000 }).toBe(1);
  for (let i = 0; i < 4; i++) {
    await mic.click();
    await page.waitForTimeout(60);
    await expect(panel).not.toHaveClass(/thinking/);
    await expect(say).not.toHaveAttribute('placeholder', 'Thinking…');
  }
  await idle(page);
  // What they were saying when they turn it off is answered.
  await expect(panel).toHaveClass(/listening/);
  await page.evaluate(() => hear('dibuja un'));
  await mic.click();
  await expect.poll(() => chats(mock).length, { timeout: 4000 }).toBe(2);
  expect(question(mock)).toContain('"dibuja un"');
  await idle(page);
  // A cough is no question. A question is answered although people go on talking; what they said comes next.
  await mic.click();
  await expect(panel).toHaveClass(/listening/);
  await page.evaluate(() => { hear('eh'); rest(); });
  await page.waitForTimeout(400);
  expect(chats(mock)).toHaveLength(2);
  mock.ai.delay = 5000;
  mock.ai.answer = () => '{"items":[{"text":"un átomo es","x":300,"y":620}]}';
  await page.evaluate(() => { hear('qué es un átomo'); rest(); });
  await expect(panel).toHaveClass(/thinking/);
  await page.waitForTimeout(3200);
  await page.evaluate(() => { hear('y ahora el tiempo'); rest(); });
  await page.waitForTimeout(600);
  await page.evaluate(() => { hear('en toda España'); rest(); });
  expect(chats(mock)).toHaveLength(3);
  await expect.poll(async () => (await agent(page)).answers, { timeout: 4000 }).toBe(1);
  await expect.poll(() => chats(mock).length, { timeout: 4000 }).toBe(4);
  expect(question(mock)).toContain('"y ahora el tiempo en toda España"');
  await idle(page);
  await expect(panel).not.toHaveClass(/thinking/);
  // A recogniser that never says that the sentence is over: they have stopped, so it is. The rest of it comes later.
  mock.ai.delay = 0;
  await page.evaluate(() => hear('cuánto es tres'));
  await expect.poll(() => question(mock), { timeout: 4000 }).toContain('"cuánto es tres"');
  await idle(page);
  await page.waitForTimeout(2600);
  const asked = chats(mock).length;
  await page.evaluate(() => { hear('Cuanto es 3'); rest(); });
  await page.waitForTimeout(500);
  expect(chats(mock)).toHaveLength(asked);
  await page.evaluate(() => { hear('y cuatro'); rest(); });
  await expect.poll(() => question(mock)).toContain('"y cuatro"');
});

test('a question that gets nowhere is given up and comes back to its field', async ({ page, context, mock }) => {
  test.setTimeout(60_000);
  await open(page, context, mock, { ...LINK, auto: false, quiet: true });
  await page.evaluate(() => { HTMLCanvasElement.prototype.toBlob = function () {}; HTMLCanvasElement.prototype.toDataURL = function () { return new Promise(() => {}); }; });
  await page.click('#btn-agent');
  await type(page, 'qué es esto');
  await page.press('#agent-say', 'Enter');
  await expect(page.locator('#agent-panel')).toHaveClass(/thinking/);
  await expect(page.locator('#agent-panel')).not.toHaveClass(/thinking/, { timeout: 20_000 });
  await expect(page.locator('#agent-say')).toHaveValue('qué es esto');
  expect(chats(mock)).toHaveLength(0);
});

test('it is told what is on the paper, sees a part from near with rulers, and writes exactly where it says', async ({ page, context, mock }) => {
  await open(page, context, mock, { ...LINK, auto: false, quiet: true });
  const shot = async (url, name) => { if (process.env.IHN_SHOTS) fs.writeFileSync(`${process.env.IHN_SHOTS}/${name}.jpg`, Buffer.from(url.split(',')[1], 'base64')); };
  let box = null, near = null, told = '';
  const pieces = [];
  mock.ai.answer = call => {
    const all = call.body.messages, first = all[1].content;
    if (all.length === 2) {
      told = first[0].text;
      shot(first[1].image_url.url, 'rulers');
      const c = /columns at x = ([\d.]+) \+ ([\d.]+)·n.*rows at y = ([\d.]+) \+ ([\d.]+)·n/.exec(told).slice(1).map(Number);
      box = { x: c[0] + c[1] * 10, y: c[2] + c[3] * 8, d: c[1] };
      return JSON.stringify({ look: { at: [box.x, box.y, box.x + box.d * 6, box.y + box.d * 3] } });
    }
    near = all.at(-1).content;
    shot(near[0].image_url.url, 'near');
    const items = [{ text: 'A1 bcd', in: [box.x, box.y, box.x + box.d * 6, box.y + box.d], step: box.d }];
    for (let i = 0; i < 6; i++) items.push({ text: String(i + 4), in: [box.x + box.d * i, box.y + box.d * 2, box.x + box.d * (i + 1), box.y + box.d * 3] });
    items.push({ text: 'una frase larga que tiene que caber entera', in: [box.x + box.d * 8, box.y, box.x + box.d * 13, box.y + box.d * 3] });
    return JSON.stringify({ items });
  };
  mock.ai.verdict = call => { pieces.push(call.body.messages.at(-1).content); return '{"ok": true}'; };
  await page.click('#btn-agent');
  await type(page, 'pon un carácter en cada hueco');
  await page.press('#agent-say', 'Enter');
  await written(page);
  expect(told).toContain('The paper is A4');
  expect(told).toContain('two strips of 16 equal boxes');
  expect(near.at(-1).text).toContain('This is that part, enlarged');
  // It has its second look by itself, and the picture shows every character inside its place.
  await expect.poll(() => pieces.length, { timeout: 8000 }).toBe(1);
  await expect(page.locator('#agent-panel')).not.toHaveClass(/thinking/);
  shot(pieces[0][0].image_url.url, 'check');
  const inks = await page.evaluate(async ([url, b]) => {
    const i = new Image(); i.src = url; await i.decode();
    const c = document.createElement('canvas'); c.width = i.width; c.height = i.height;
    const x = c.getContext('2d'); x.drawImage(i, 0, 0);
    const count = (l, t, w, h) => { const d = x.getImageData(Math.round(l), Math.round(t), Math.round(w), Math.round(h)).data; let n = 0; for (let k = 0; k < d.length; k += 4) if (d[k] < 200 && d[k + 2] - d[k] > 25) n++; return n; };
    const row = n => Array.from({ length: 6 }, (_, k) => count(b.x + b.d * k + 1, b.y + b.d * n + 1, b.d - 2, b.d - 2));
    // On the lines between two places there is nothing.
    const edges = Array.from({ length: 7 }, (_, k) => count(b.x + b.d * k - 1, b.y + b.d * 2, 2, b.d));
    return { one: row(0), two: row(2), between: row(1), edges };
  }, [pieces[0][0].image_url.url, box]);
  expect(inks.one.map(n => n > 8)).toEqual([true, true, false, true, true, true]);
  expect(inks.two.every(n => n > 8)).toBe(true);
  expect(Math.max(...inks.between, ...inks.edges)).toBeLessThan(6);
  if (process.env.IHN_SHOTS) await page.screenshot({ path: `${process.env.IHN_SHOTS}/exact.png` });
  // Plain notes cost no second look.
  expect(chats(mock)).toHaveLength(2);
});

test('it says that it listens only when the microphone is open, and asks for it first', async ({ page, context, mock }) => {
  await context.addInitScript(EARS);
  await open(page, context, mock, { ...LINK, auto: false, quiet: true });
  const panel = page.locator('#agent-panel'), say = page.locator('#agent-say');
  await page.evaluate(() => { ears.refuse = true; });
  await page.click('#btn-agent');
  await expect(page.locator('#soon-toast')).toHaveText('Allow the microphone to talk.');
  expect(await page.evaluate(() => [ears.asked, ears.starts])).toEqual([1, 0]);
  await expect(say).toHaveAttribute('placeholder', 'Ask anything');
  // A recogniser that never starts, and says nothing.
  await page.evaluate(() => { ears.refuse = false; ears.mute = true; });
  await page.click('#agent-mic');
  await expect.poll(() => page.evaluate(() => ears.starts)).toBe(1);
  await page.waitForTimeout(800);
  await expect(panel).not.toHaveClass(/listening/);
  await expect(page.locator('#soon-toast')).toHaveText("The microphone did not open. Try your keyboard's.", { timeout: 8000 });
  await expect(say).toHaveAttribute('placeholder', 'Ask anything');
  await page.evaluate(() => { ears.mute = false; });
  await page.click('#agent-mic');
  await expect(panel).toHaveClass(/listening/);
});

test('the popup can be read at night', async ({ page, context, mock }) => {
  await context.addInitScript(() => localStorage.setItem('inhouse-theme', 'dark'));
  await open(page, context, mock, { ...LINK, auto: false, quiet: true, mute: true });
  mock.ai.keyInfo = { limit: 5, limit_remaining: 4.25, usage: 0.75 };
  await page.click('#btn-agent');
  await page.click('#agent-more');
  await page.waitForTimeout(400);
  const faint = await page.evaluate(() => {
    const light = c => { const [r, g, b] = c.match(/[\d.]+/g).map(v => { v /= 255; return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4; }); return 0.2126 * r + 0.7152 * g + 0.0722 * b; };
    const under = light(getComputedStyle(document.querySelector('#agent-panel .agent-bar')).backgroundColor);
    const of = (el, pseudo) => { const v = light(getComputedStyle(el, pseudo).color); return (Math.max(v, under) + 0.05) / (Math.min(v, under) + 0.05); };
    const all = [...document.querySelectorAll('#agent-panel :is(input:not([type=checkbox]), button, label, a, small)')].filter(el => el.offsetWidth && !el.matches('.agent-orb')).map(el => [el.id || el.tagName, of(el)]);
    all.push(['placeholder', of(document.getElementById('agent-say'), '::placeholder')]);
    return all.filter(it => it[1] < 4.5);
  });
  if (process.env.IHN_SHOTS) await page.screenshot({ path: `${process.env.IHN_SHOTS}/panel-dark.png` });
  expect(faint).toEqual([]);
});

test('it can be typed to; a failed question comes back; a refused microphone and a browser without one', async ({ page, context, mock }) => {
  await context.addInitScript(EARS);
  mock.ai.keyInfo = { limit: 5, limit_remaining: 4.25, usage: 0.75 };
  mock.ai.answer = () => '{"read":"-","items":[{"text":"vale","x":200,"y":300}]}';
  await open(page, context, mock, { ...LINK, auto: false, quiet: true });
  await page.click('#btn-agent');
  await page.evaluate(() => quiet('not-allowed'));
  await expect(page.locator('#soon-toast')).toHaveText('Allow the microphone to talk.');
  await expect(page.locator('#agent-credit-text')).toHaveText('$4.25');
  mock.ai.fail = { status: 429, body: {} };
  await type(page, 'haz un esquema');
  await page.press('#agent-say', 'Enter');
  await expect(page.locator('#soon-toast')).toContainText('busy');
  await expect(page.locator('#agent-say')).toHaveValue('haz un esquema');
  mock.ai.fail = null;
  await page.press('#agent-say', 'Enter');
  await written(page);
  expect(question(mock)).toContain('"haz un esquema"');
  await expect(page.locator('#agent-panel')).not.toHaveClass(/listening/);
  await page.click('#agent-more');
  if (process.env.IHN_SHOTS) await page.screenshot({ path: `${process.env.IHN_SHOTS}/panel-more.png` });
  await page.setViewportSize({ width: 390, height: 800 });
  await page.waitForTimeout(500);
  await clearOfHandle(page);
  if (process.env.IHN_SHOTS) await page.screenshot({ path: `${process.env.IHN_SHOTS}/panel-phone.png` });
  await page.evaluate(() => { window.SpeechRecognition = window.webkitSpeechRecognition = undefined; });
  await page.click('#agent-mic');
  await expect(page.locator('#soon-toast')).toContainText('Voice does not work here.');
  await expect(page.locator('#agent-mic')).toBeHidden();
});

test('in the Android app the device listens: permission, words, the question; an app without it says to update', async ({ page, context, mock }) => {
  await context.addInitScript(() => {
    window.InhouseNative = { getAppVersion: () => '1.0.30', getAppVersionCode: () => 31, getUpdateState: () => '{}', saveUpdateState: () => {} };
    window.asked = [];
    window.InhouseSpeech = { postMessage: words => window.asked.push(words) };
    window.device = (what, words = '') => window.InhouseSpeech.onmessage({ data: `${window.asked.findLast(it => it.startsWith('listen')).split(' ')[1]} ${what} ${words}` });
  });
  mock.ai.answer = () => '{"read":"-","items":[{"text":"cuatro","x":200,"y":300}]}';
  await open(page, context, mock, { ...LINK, auto: false, quiet: true, voice: 'es-ES' }, '&inhouse_app=1');
  await page.click('#btn-agent');
  await expect.poll(() => page.evaluate(() => window.asked)).toEqual([expect.stringMatching(/^listen \d+ es-ES$/)]);
  await expect(page.locator('#agent-panel')).not.toHaveClass(/listening/);
  await page.evaluate(() => window.InhouseSpeech.onmessage({ data: '999999 0 ' }));
  await expect(page.locator('#agent-panel')).not.toHaveClass(/listening/);
  await page.evaluate(() => device(0));
  await expect(page.locator('#agent-panel')).toHaveClass(/listening/);
  await page.evaluate(() => device(1, 'cuánto son'));
  await expect(page.locator('#agent-panel')).toHaveClass(/talking/);
  await page.evaluate(() => { device(1, 'cuánto son dos y dos'); device(2); });
  await written(page);
  expect(question(mock)).toContain('"cuánto son dos y dos"');
  // It goes on listening. A refusal says what to do; an older app has no such microphone.
  await expect.poll(() => page.evaluate(() => window.asked.filter(it => it.startsWith('listen')).length)).toBe(2);
  await page.evaluate(() => device(2, 'not-allowed'));
  await expect(page.locator('#soon-toast')).toHaveText('Allow the microphone to talk.');
  await page.click('#agent-mic');
  await page.evaluate(() => { device(0); });
  await expect(page.locator('#agent-panel')).toHaveClass(/listening/);
  await page.click('#agent-mic');
  await expect.poll(() => page.evaluate(() => window.asked.at(-1))).toBe('hush');
  await page.evaluate(() => { window.InhouseSpeech = undefined; });
  await page.click('#agent-mic');
  await expect(page.locator('#soon-toast')).toHaveText('Update the app to talk.');
});

test('allowed to read Drive, it finds a file, looks at its pages and only ever reads', async ({ page, context, mock }) => {
  await open(page, context, mock, { ...LINK, auto: false, quiet: true, mute: true });
  mock.drive.addFile({ id: 'doc-physics', name: "Newton's laws", mimeType: 'application/vnd.google-apps.document', owner: ANA }).exported = v5Fixture('structure-changed').pdf;
  mock.drive.addFile({ id: 'pdf-physics', name: 'Newton exam.pdf', owner: ANA, data: v5Fixture('template').pdf });
  mock.drive.addFile({ id: 'txt-notes', name: 'Newton notes.txt', mimeType: 'text/plain', owner: ANA, data: Buffer.from('F = m·a') });
  const sent = [];
  page.on('request', r => { if (/googleapis\.com\/(upload\/)?drive/.test(r.url())) sent.push([r.method(), decodeURIComponent(r.url())]); });
  await page.click('#btn-agent');
  sent.length = 0;
  const steps = ['{"find":"Newton"}', '{"open":"made-up"}', '```json\n{"open":"doc-physics","pages":[2,3,99]}\n```', '{"open":"doc-physics","pages":[1]}', '{"open":"txt-notes"}', '{"read":"-","items":[{"text":"Está en la página 2","x":200,"y":300}]}'];
  const from = chats(mock).length;
  mock.ai.answer = () => steps[chats(mock).length - from - 1];
  await type(page, '¿dónde sale la segunda ley?');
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

const PARABOLA = '{"read":"-","items":[{"text":"Mueve a","x":620,"y":330},{"live":{"at":[180,520,520,330],"x":[-4,4],"y":[-3,5],"axes":true,"play":"b","seconds":4,"vars":[{"name":"a","from":-2,"to":2,"value":1},{"name":"b","from":0,"to":4,"value":0}],"draw":[{"plot":"a*x^2 - 1"},{"circle":["b-2","a*(b-2)^2 - 1",0.15]},{"text":"a = {a}","x":1.6,"y":4.6}]}},{"cover":"$x = \\\\pm\\\\frac{1}{\\\\sqrt{a}}$","label":"Solución","x":200,"y":1000}]}';

test('a drawing with values moves under the pen, a finger or by itself, and a cover opens; nothing is saved', async ({ page, context, mock }) => {
  mock.ai.answer = () => PARABOLA;
  await open(page, context, mock, { ...LINK, auto: false, quiet: true, mute: true });
  const before = await cmd(page, 'doc.session.state');
  await page.click('#btn-agent');
  await type(page, 'explícame la parábola');
  await page.press('#agent-say', 'Enter');
  await expect.poll(async () => (await agent(page)).pieces?.length, { timeout: 15000 }).toBe(2);
  await expect.poll(async () => (await agent(page)).pieces[0].values[1], { timeout: 15000 }).toBeGreaterThan(1); // by itself
  await page.click('#btn-agent');
  // From the page's units to the window.
  const at = async (x, y) => page.evaluate(([x, y]) => { const c = document.querySelector('.agent-ink').parentElement.getBoundingClientRect(); const w = document.querySelector('.agent-ink').parentElement.offsetWidth; return { x: c.x + x * c.width / w, y: c.y + y * c.height / document.querySelector('.agent-ink').parentElement.offsetHeight }; }, [x, y]);
  const row = async i => { const a = (await agent(page)).pieces[0].area; return { a, y: a[3] - 28 * (2 - i) + 14 }; };
  const { a, y } = await row(0);
  await page.evaluate(() => { document.querySelector('.agent-ink').scrollIntoView({ block: 'center' }); });
  await page.waitForTimeout(400);
  const p1 = await at(a[0] + 60, y), p2 = await at(a[0] + 9, y);
  await page.mouse.move(p1.x, p1.y); await page.mouse.down(); await page.mouse.move(p2.x, p2.y, { steps: 8 });
  if (process.env.IHN_SHOTS) await page.screenshot({ path: `${process.env.IHN_SHOTS}/live.png` });
  await page.mouse.up();
  await expect.poll(async () => (await agent(page)).pieces[0].values[0]).toBeLessThan(-1.7);
  expect(await cmd(page, 'doc.session.state')).toEqual(before); // the pen wrote nothing
  // Its play sign stops it and starts it.
  const second = await row(1), sign = await at(a[0] + 8, second.y);
  await page.mouse.click(sign.x, sign.y);
  await expect.poll(async () => (await agent(page)).pieces[0].moving).toBe(false);
  await page.mouse.click(sign.x, sign.y);
  await expect.poll(async () => (await agent(page)).pieces[0].moving).toBe(true);
  // A finger too, without scrolling the page.
  const cdp = await context.newCDPSession(page);
  const top = await page.evaluate(() => document.querySelector('.agent-ink').getBoundingClientRect().top);
  const f1 = await at(a[0] + 60, y), f2 = await at(a[0] + 160, y + 60);
  await cdp.send('Input.dispatchTouchEvent', { type: 'touchStart', touchPoints: [f1] });
  for (let i = 1; i <= 6; i++) await cdp.send('Input.dispatchTouchEvent', { type: 'touchMove', touchPoints: [{ x: f1.x + (f2.x - f1.x) * i / 6, y: f1.y + (f2.y - f1.y) * i / 6 }] });
  await cdp.send('Input.dispatchTouchEvent', { type: 'touchEnd', touchPoints: [] });
  await expect.poll(async () => (await agent(page)).pieces[0].values[0]).toBeGreaterThan(-0.5);
  expect(await page.evaluate(() => document.querySelector('.agent-ink').getBoundingClientRect().top)).toBeCloseTo(top, 0);
  // The cover opens at a touch.
  const c = (await agent(page)).pieces[1].area;
  const mid = await at((c[0] + c[2]) / 2, (c[1] + c[3]) / 2);
  await page.mouse.click(mid.x, mid.y);
  await expect.poll(async () => (await agent(page)).pieces.length).toBe(1);
  await expect.poll(async () => { const s = await agent(page); return s.shown === s.points; }, { timeout: 15000 }).toBe(true);
  if (process.env.IHN_SHOTS) await page.screenshot({ path: `${process.env.IHN_SHOTS}/live-open.png` });
  expect(await cmd(page, 'doc.session.state')).toEqual(before);
});

const beside = page => cmd(page, 'agent.beside');
const noted = page => expect.poll(async () => { const s = await beside(page); return !!s && s.points > 0 && s.shown === s.points; }, { timeout: 15_000 }).toBe(true);
const say = async (page, words) => { await type(page, words); await page.press('#agent-say', 'Enter'); };
const idle = page => expect.poll(async () => (await agent(page)).asking).toBe(false);
const shot = (page, name) => process.env.IHN_SHOTS && page.screenshot({ path: `${process.env.IHN_SHOTS}/${name}.png` });

test('a file of Drive opens beside the notebook, and the notes over its pages are never saved', async ({ page, context, mock }) => {
  await open(page, context, mock, { ...LINK, auto: false, quiet: true, mute: true, drive: true });
  mock.drive.addFile({ id: 'doc-physics', name: "Newton's laws", mimeType: 'application/vnd.google-apps.document', owner: ANA }).exported = v5Fixture('dense-20').pdf;
  mock.drive.addFile({ id: 'txt-notes', name: 'Newton notes.txt', mimeType: 'text/plain', owner: ANA, data: Buffer.from('F = m·a <b>x</b>') });
  mock.drive.addFile({ id: 'pic', name: 'Newton.png', mimeType: 'image/png', owner: ANA, data: Buffer.from('iVBORw0KGgoAAAANSUhEUgAAACgAAABQCAIAAADk7aCWAAABMUlEQVR42sXNYWeCAQAA4ZcRI0bEGBERMWKMGBEjYowRETEixhgjIiIixoiIMcYYESPGiBGzEWOMUUaMiP2H3b84nvt8wdsiUNCGgnFIwXhTwTisYLylYBxRMI4qGG8rGO8oGMcUjOMKxgkF46SCcUrBeFfBOK1gvKdgvK9gnFEwPlAwzioY5xSMDxWM8wrGBQXjIwXjYwXjEwXjooJxScG4rGBcUTA+VTCuKhjXFIzPFIzPFYwvFIwvFYzrCsYNBeOmgnFLwbitYNxRMO4qGF8pGF8rGPcUjPsKxgMF4xsF41sF4zsF43sF4wcF46GC8UjB+FHBeKxg/KRg/KxgPFEwflEwnioYvyoYvysYzxSMPxSMPxWMvxSMvxWM5wrGPwrGSwXjXwXjlYLxWsH4T/EPJX5Mx3kc1r0AAAAASUVORK5CYII=', 'base64') });
  const sent = [];
  page.on('request', r => { if (/doc-physics|txt-notes|pic\b/.test(r.url()) && /googleapis/.test(r.url())) sent.push([r.method(), r.url()]); });
  const doc = await cmd(page, 'doc.session.state');
  const whole = await page.locator('#canvas-viewport').boundingBox();
  const wasSheet = await page.locator('canvas.page-canvas').first().boundingBox(), wasBar = await page.locator('#toolbar').boundingBox();
  const play = async (words, ...steps) => {
    const from = chats(mock).length;
    mock.ai.answer = () => steps[chats(mock).length - from - 1];
    await say(page, words);
    await expect.poll(() => chats(mock).length).toBe(from + steps.length);
    await idle(page);
  };
  await page.click('#btn-agent');
  await play('ábreme las leyes de Newton por la 3 y márcame lo importante', '{"find":"Newton"}', '{"open":"doc-physics","pages":[3]}',
    '{"show":{"id":"doc-physics","page":3},"items":[{"text":"Esto es lo que cae","x":500,"y":180,"on":3},{"circle":[400,500,180,60],"on":3},{"arrow":[[640,240],[520,440]],"on":3}]}');
  await noted(page);
  await expect.poll(async () => (await beside(page)).drawn).toEqual(expect.arrayContaining([2, 3, 4]));
  expect(await beside(page)).toMatchObject({ file: "Newton's laws", page: 3, pages: 20, notes: [3] });
  await expect(page.locator('#beside-name')).toHaveText("Newton's laws");
  const pane = await page.locator('#beside').boundingBox(), view = await page.locator('#canvas-viewport').boundingBox();
  expect([Math.round(pane.x), Math.round(pane.width)]).toEqual([640, 640]);
  expect([Math.round(view.x), Math.round(view.width), view.y, pane.y]).toEqual([0, 640, whole.y, whole.y]);
  // The page and the toolbar are in the notebook's half, whole.
  const box = s => page.locator(s).first().boundingBox();
  const sheet = await box('canvas.page-canvas'), bar = await box('#toolbar');
  expect(sheet.x).toBeGreaterThanOrEqual(0);
  expect(sheet.x + sheet.width).toBeLessThanOrEqual(640);
  expect(bar.x + bar.width).toBeLessThanOrEqual(640);
  const panel = await box('#agent-panel'), thumb = await box('#document-fast-scroll');
  expect(panel.x + panel.width).toBeLessThanOrEqual(thumb.x);
  expect(Math.round(thumb.x + thumb.width)).toBe(640);
  await shot(page, 'beside');
  // The ink is over its page and lighter than the pen; the file was fetched once and only read.
  expect(await page.evaluate(() => {
    const c = document.querySelector('.beside-ink'), d = c.getContext('2d').getImageData(0, 0, c.width, c.height).data, seen = {};
    for (let i = 0; i < d.length; i += 4) if (d[i + 3] > 250) { const k = [d[i], d[i + 1], d[i + 2]].join(); seen[k] = (seen[k] || 0) + 1; }
    return Object.entries(seen).sort((a, b) => b[1] - a[1])[0][0];
  })).toBe('128,151,236');
  expect(sent.map(s => s[0])).toEqual(['GET']);

  // Asked again, it knows what is open and looks at it without another download; other notes take their place.
  await play('¿y esto?', '{"open":"doc-physics","pages":[4]}', '{"items":[{"text":"Aquí","x":300,"y":300,"on":4},{"text":"Mira la 4","x":300,"y":300}]}');
  const asked = chats(mock).at(-1).body.messages;
  expect(JSON.stringify(asked[1].content)).toContain('the file \\\\\\"Newton\'s laws\\\\\\" (id doc-physics) open at page 3 of 20'.replaceAll('\\\\\\"', '\\"'));
  await noted(page); await written(page);
  expect((await beside(page)).notes).toEqual([4]);
  expect(sent).toHaveLength(1);
  // Scrolled, the pages come; those far away go.
  await page.evaluate(() => { const p = document.querySelector('#beside-pages'); p.scrollTop = p.scrollHeight; });
  await expect.poll(async () => (await beside(page)).drawn).toEqual(expect.arrayContaining([20]));
  expect((await beside(page)).drawn).not.toContain(3);

  // "Clear" takes the notes away, not the file. Nothing of this is in the notebook.
  await wipe(page);
  expect((await beside(page)).notes).toEqual([]);
  await expect(page.locator('.beside-ink')).toHaveCount(0);
  expect(await cmd(page, 'doc.session.state')).toEqual(doc);

  await play('mis notas', '{"find":"notes"}', '{"show":{"id":"txt-notes"}}');
  await expect(page.locator('.beside-text')).toHaveText('F = m·a <b>x</b>');
  await play('la foto', '{"find":""}', '{"show":{"id":"pic"},"items":[{"text":"Hola","x":200,"y":300,"on":1}]}');
  await noted(page);
  expect(sent.map(s => s[0])).toEqual(['GET', 'GET', 'GET']);

  await page.click('#beside-close');
  await expect(page.locator('#beside')).toBeHidden();
  expect(await beside(page)).toBe(null);
  expect(await page.locator('#canvas-viewport').boundingBox()).toEqual(whole);
  // Everything goes back to where it was.
  const near = (a, b) => ['x', 'y', 'width'].forEach(k => expect(Math.abs(a[k] - b[k]), k).toBeLessThan(1.5));
  near(await box('#toolbar'), wasBar);
  expect((await box('canvas.page-canvas')).width).toBeCloseTo(wasSheet.width, 0);
});

test('the bar shares the room between the file and the notebook, a button changes sides, and both are remembered', async ({ page, context, mock }) => {
  await open(page, context, mock, { ...LINK, auto: false, quiet: true, mute: true, drive: true });
  mock.drive.addFile({ id: 'exam', name: 'Examen.pdf', owner: ANA, data: v5Fixture('dense-20').pdf });
  mock.ai.answer = () => chats(mock).length % 2 ? '{"find":""}' : '{"show":{"id":"exam","page":5},"items":[{"text":"Aquí","x":100,"y":100,"on":5}]}';
  const box = s => page.locator(s).first().boundingBox();
  const edges = async () => { const p = await box('#beside'), v = await box('#canvas-viewport'); return [p.x, p.x + p.width, v.x, v.x + v.width].map(Math.round); };
  const show = async () => { await page.click('#btn-agent'); await say(page, 'abre el examen'); await noted(page); await page.click('#btn-agent'); };
  const inside = async () => {
    const v = await box('#canvas-viewport'), t = await box('#toolbar'), s = await box('canvas.page-canvas'), h = await box('#document-fast-scroll');
    expect(t.x).toBeGreaterThanOrEqual(v.x);
    expect(t.x + t.width).toBeLessThanOrEqual(v.x + v.width);
    // Below the smallest zoom the sheet no longer fits: then its middle is in the middle.
    if (v.width > 420) expect(s.x).toBeGreaterThanOrEqual(v.x);
    expect(Math.abs(s.x + s.width / 2 - v.x - v.width / 2)).toBeLessThan(1.5);
    expect(Math.abs(h.x + h.width - v.x - v.width)).toBeLessThan(1.5);
  };
  const bar = await box('#toolbar'), sheet = await box('canvas.page-canvas');
  await show();
  expect(await edges()).toEqual([640, 1280, 0, 640]);
  const drag = async (from, to, y = 500) => {
    await page.mouse.move(from, y);
    await page.mouse.down();
    for (let i = 1; i <= 8; i++) await page.mouse.move(from + (to - from) * i / 8, y);
    await page.mouse.up();
  };
  const top = () => page.evaluate(() => { const r = document.querySelector('#beside-pages').getBoundingClientRect(); const p = [...document.querySelectorAll('.beside-page')].map(it => it.getBoundingClientRect()); const i = p.findLastIndex(it => it.y <= r.y + 1); return i + (r.y - p[i].y) / p[i].height; });
  const at = await top();
  // Taken a little off its middle, it does not jump.
  await drag(643, 899);
  expect(await edges()).toEqual([896, 1280, 0, 896]);
  expect(Math.abs(await top() - at)).toBeLessThan(0.02);
  await inside();
  await drag(896, 30);
  expect(await edges()).toEqual([320, 1280, 0, 320]);
  expect(Math.abs(await top() - at)).toBeLessThan(0.02);
  await inside();
  await expect.poll(() => page.evaluate(() => { const i = [...document.querySelectorAll('.beside-page img')].find(it => { const r = it.getBoundingClientRect(); return r.bottom > 300 && r.top < 500; }); return !!i && i.naturalWidth >= i.getBoundingClientRect().width * devicePixelRatio * 0.86; })).toBe(true);
  await drag(320, 768);
  await page.click('#beside-side');
  expect(await edges()).toEqual([0, 512, 512, 1280]);
  await inside();
  await shot(page, 'beside-left');
  await page.focus('#beside-size');
  await page.keyboard.press('ArrowRight');
  expect(await edges()).toEqual([0, 576, 576, 1280]);
  await expect(page.locator('#beside-size')).toHaveAttribute('aria-valuenow', '45');
  await page.click('#beside-close');
  await expect.poll(async () => Math.round((await box('canvas.page-canvas')).width)).toBe(Math.round(sheet.width));
  expect(Math.abs((await box('#toolbar')).x - bar.x)).toBeLessThan(1.5);
  const edge = await box('#document-fast-scroll');
  expect(Math.round(edge.x + edge.width)).toBe(1280);
  await show();
  expect(await edges()).toEqual([0, 576, 576, 1280]);
});

test('the conversation belongs to the notebook: closed and opened again, it goes on', async ({ page, context, mock }) => {
  await open(page, context, mock, { ...LINK, auto: false, quiet: true, mute: true });
  mock.ai.answer = () => '{"items":[{"text":"Un átomo tiene núcleo","x":200,"y":300}]}';
  await page.click('#btn-agent');
  await say(page, 'qué es un átomo');
  await written(page);
  expect(question(mock)).not.toContain('Earlier on this notebook');
  await page.reload();
  await page.waitForFunction(() => window.__IHN_TEST_API__);
  await expect.poll(async () => (await cmd(page, 'doc.open.state')).running, { timeout: 20_000 }).toBe(false);
  await page.click('#mode-toggle-btn');
  await page.click('#btn-agent');
  await say(page, '¿y el núcleo?');
  await expect.poll(() => question(mock)).toContain('Page 1. They wrote: (said) qué es un átomo You answered: Un átomo tiene núcleo');
  expect(question(mock)).toContain('as you sent it');
  // Another notebook knows nothing of it. Disconnecting the model forgets it all.
  const past = () => page.evaluate(() => JSON.parse(localStorage.getItem('inhouse_agent_past') || '[]').map(it => it.t.length));
  await expect.poll(past).toEqual([2]);
  await idle(page);
  await page.click('#agent-more');
  await page.click('#agent-model');
  await page.click('#btn-agent-disconnect');
  expect(await past()).toEqual([]);
});

test('it looks at any page of the notebook by itself and keeps its own exercise word for word', async ({ page, context, mock }) => {
  await open(page, context, mock, { ...LINK, auto: false, quiet: true, mute: true });
  const pages = (await cmd(page, 'doc.v5open.doc')).pages.length;
  const exercise = 'Un tren sale de Madrid a las 9:00 a 80 km/h y otro sale de Sevilla a las 10:30 a 120 km/h por la misma vía. '.repeat(5) + '¿A qué hora se cruzan si hay 530 km?';
  const steps = [
    JSON.stringify({ look: [1, pages, 99] }),
    JSON.stringify({ read: 'pide un ejercicio', items: [{ text: exercise, x: 60, y: 200 }] }),
    '{"read":"","items":[]}',
  ];
  mock.ai.answer = () => steps[chats(mock).length - 1];
  await page.click('#btn-agent');
  await say(page, 'ponme un ejercicio con lo de las otras páginas');
  await expect.poll(() => chats(mock).length, { timeout: 15_000 }).toBe(2);
  const image = part => Buffer.from(part.image_url.url.split(',')[1], 'base64');
  // The question: the part on the screen and the whole page. Then the pages it asked for.
  const [, ask, looked, shown] = chats(mock)[1].body.messages;
  expect(ask.content.filter(c => c.type === 'image_url')).toHaveLength(2);
  expect(ask.content[0].text).toContain('The second picture is this whole page');
  expect(looked.role).toBe('assistant');
  const numbers = [...new Set([1, pages])];
  expect(shown.content.find(c => c.type === 'text').text).toContain(`these pages of the notebook, whole: ${numbers.join(', ')}.`);
  const pictures = shown.content.filter(c => c.type === 'image_url');
  expect(pictures).toHaveLength(numbers.length);
  for (const p of pictures) expect(image(p).subarray(0, 2).toString('hex')).toBe('ffd8');
  if (process.env.IHN_SHOTS) pictures.forEach((p, i) => fs.writeFileSync(`${process.env.IHN_SHOTS}/leaf-${i}.jpg`, image(p)));
  await written(page);
  // Rubbed out and asked about later, the model still has every word of it.
  await wipe(page);
  await say(page, '¿cuál era el enunciado?');
  await expect.poll(() => question(mock)).toContain(exercise);
});

test('on a phone the file goes below the notebook; one that cannot be read says so', async ({ page, context, mock }) => {
  await page.setViewportSize({ width: 390, height: 780 });
  await open(page, context, mock, { ...LINK, auto: false, quiet: true, mute: true, drive: true });
  mock.drive.addFile({ id: 'exam', name: 'Examen de física del curso pasado con soluciones.pdf', owner: ANA, data: v5Fixture('dense-20').pdf });
  mock.drive.addFile({ id: 'broken', name: 'Roto.pdf', owner: ANA, data: Buffer.from('no') });
  const steps = ['{"find":""}', '{"show":{"id":"exam","page":2},"items":[{"text":"Empieza por aquí","x":100,"y":100,"on":2}]}', '{"find":""}', '{"show":{"id":"broken"},"items":[]}'];
  mock.ai.answer = () => steps[chats(mock).length - 1];
  await page.click('#btn-agent');
  await say(page, 'abre el examen');
  await noted(page);
  await page.click('#btn-agent');
  await expect.poll(async () => (await beside(page)).drawn).toContain(2);
  const pane = await page.locator('#beside').boundingBox(), view = await page.locator('#canvas-viewport').boundingBox();
  expect([pane.x, pane.width, Math.round(pane.y + pane.height)]).toEqual([0, 390, 780]);
  expect(Math.round(view.y + view.height)).toBe(Math.round(pane.y));
  const bar = await page.locator('#toolbar').boundingBox();
  expect(bar.y + bar.height).toBeLessThanOrEqual(pane.y);
  await shot(page, 'beside-phone');
  // Its bar is on top.
  await page.mouse.move(195, pane.y);
  await page.mouse.down();
  await page.mouse.move(195, pane.y - 100, { steps: 4 });
  await page.mouse.up();
  const taller = await page.locator('#beside').boundingBox(), less = await page.locator('#canvas-viewport').boundingBox();
  expect(Math.abs(taller.height - pane.height - 100)).toBeLessThan(1.5);
  expect(Math.round(less.y + less.height)).toBe(Math.round(taller.y));
  await expect(page.locator('#beside-side')).toBeHidden();
  await page.evaluate(() => document.documentElement.setAttribute('data-theme', 'dark'));
  await shot(page, 'beside-phone-dark');
  await page.click('#btn-agent');
  await say(page, 'abre el roto');
  await expect(page.locator('.beside-wait')).toHaveText('The file could not be opened.');
});

const asks = page => page.locator('#agent-panel.asks #agent-ask-text');
/** Strokes of the document, one number for every page. */
const strokes = async page => (await cmd(page, 'doc.v5open.doc')).pages.map(p => p.strokes.length);

test('it writes on the page only while its panel is open; closed, it is quiet and what is there stays', async ({ page, context, mock }) => {
  await open(page, context, mock);
  mock.ai.answer = () => '{"read":"a","items":[{"text":"uno","x":200,"y":500}]}';
  await sum(page, 560, 250);
  await written(page);
  mock.ai.delay = 1500;
  await sum(page, 560, 330);
  await expect.poll(() => chats(mock).length, { timeout: 10_000 }).toBe(2);
  await page.click('#btn-agent'); // on its way: called off
  await sum(page, 560, 410);
  await page.waitForTimeout(3500);
  expect(chats(mock)).toHaveLength(2);
  expect(await agent(page)).toMatchObject({ answers: 1, asking: false });
  expect((await agent(page)).ghosts).toBeGreaterThan(0);
});

test('into the notebook only when told to, as a draft first, moved with words, and after their yes', async ({ page, context, mock }) => {
  await open(page, context, mock, { ...LINK, auto: false, quiet: true, mute: true });
  await page.click('#btn-agent');
  const draft = '{"write":"¿Lo escribo?","items":[{"text":"Hola mundo","x":200,"y":300}]}';
  mock.ai.answer = () => draft;
  // Not asked for with words, it is only an answer.
  await now(page);
  await written(page);
  await expect(asks(page)).toHaveCount(0);
  await say(page, 'escribe hola mundo en mi libreta');
  await expect(asks(page)).toHaveText('¿Lo escribo?');
  await written(page);
  await shot(page, 'draft');
  const had = await strokes(page);
  const calls = chats(mock).length, from = (await agent(page)).box;
  await say(page, 'un poco más abajo');
  await say(page, 'Más a la derecha, por favor');
  const to = (await agent(page)).box;
  expect([to[0] - from[0], to[1] - from[1]].map(Math.round)).toEqual([50, 22]);
  // No: the draft goes. Yes: it is their ink, one step of the history.
  await say(page, 'no');
  expect((await agent(page)).ghosts).toBe(0);
  await expect(asks(page)).toHaveCount(0);
  expect(chats(mock)).toHaveLength(calls);
  expect(await strokes(page)).toEqual(had);
  await say(page, 'escríbelo en mi libreta');
  await expect(asks(page)).toHaveText('¿Lo escribo?');
  await page.click('#agent-yes');
  expect((await agent(page)).ghosts).toBe(0);
  expect((await strokes(page))[0]).toBeGreaterThan(had[0] + 8);
  await shot(page, 'draft-yes');
  await page.click('#btn-undo');
  expect(await strokes(page)).toEqual(had);
  // Closed, a draft is not kept.
  await say(page, 'escríbelo en mi libreta');
  await expect(asks(page)).toHaveText('¿Lo escribo?');
  await page.click('#btn-agent');
  expect((await agent(page)).ghosts).toBe(0);
});

test('"borra todo" always works, also on the file, and pages of the file can be made larger', async ({ page, context, mock }) => {
  await open(page, context, mock, { ...LINK, auto: false, quiet: true, mute: true, drive: true });
  mock.drive.addFile({ id: 'exam', name: 'Examen.pdf', owner: ANA, data: v5Fixture('dense-20').pdf });
  const both = '{"show":{"id":"exam","page":5},"items":[{"text":"Aquí","x":300,"y":300,"on":5},{"text":"Mira","x":300,"y":300}]}';
  mock.ai.answer = () => chats(mock).length % 2 ? '{"find":""}' : both;
  await page.click('#btn-agent');
  await say(page, 'abre el examen');
  await noted(page); await written(page);
  await say(page, 'borra el texto del pdf');
  expect([(await beside(page)).notes, (await agent(page)).ghosts > 0]).toEqual([[], true]);
  await say(page, 'bórralo todo');
  expect((await agent(page)).ghosts).toBe(0);
  expect(chats(mock)).toHaveLength(2);
  // The model can do it as well.
  await say(page, 'abre el examen');
  await noted(page); await written(page);
  mock.ai.answer = () => '{"erase":"all","items":[]}';
  await say(page, 'ya no necesito esas notas tuyas, gracias');
  await expect.poll(async () => [(await beside(page)).notes, (await agent(page)).ghosts]).toEqual([[], 0]);
  await expect(page.getByText('Nothing to add here.')).toHaveCount(0);

  // The wheel with Ctrl and two fingers keep the point under them where it is.
  const under = (x, y) => page.evaluate(([x, y]) => { const it = [...document.querySelectorAll('.beside-page')].map(p => p.getBoundingClientRect()), i = it.findIndex(r => r.bottom > y); return [i, (x - it[i].x) / it[i].width, (y - it[i].y) / it[i].width, it[i].width]; }, [x, y]);
  const same = (a, b) => { expect(b[0]).toBe(a[0]); expect(Math.abs(b[1] - a[1]) + Math.abs(b[2] - a[2])).toBeLessThan(0.02); };
  let was = await under(1000, 500);
  await page.mouse.move(1000, 500);
  await page.keyboard.down('Control');
  for (let i = 0; i < 8; i++) await page.mouse.wheel(0, -100);
  await page.keyboard.up('Control');
  await expect.poll(async () => (await beside(page)).zoom).toBeGreaterThan(1.8);
  same(was, await under(1000, 500));
  was = await under(900, 500);
  const cdp = await context.newCDPSession(page);
  const fingers = (type, d) => cdp.send('Input.dispatchTouchEvent', { type, touchPoints: d ? [{ x: 900 - d, y: 500, id: 1 }, { x: 900 + d, y: 500, id: 2 }] : [] });
  await cdp.send('Emulation.setTouchEmulationEnabled', { enabled: true });
  const z = (await beside(page)).zoom;
  await fingers('touchStart', 60);
  for (const d of [70, 80, 90]) await fingers('touchMove', d);
  await fingers('touchEnd', 0);
  await expect.poll(async () => (await beside(page)).zoom / z).toBeCloseTo(1.5, 1);
  same(was, await under(900, 500));
  await shot(page, 'beside-zoom');
  // Sharp at its size.
  await expect.poll(() => page.evaluate(() => { const i = [...document.querySelectorAll('.beside-page img')].find(it => { const r = it.getBoundingClientRect(); return r.bottom > 300 && r.top < 500; }); return !!i && i.naturalWidth >= Math.min(i.getBoundingClientRect().width, 2400) * 0.86; })).toBe(true);
  // With the pen in the hand of the mouse a double click writes; with the lasso it goes back to the first size.
  await page.click('[data-tool="lasso"]');
  await page.mouse.dblclick(1000, 500);
  await expect.poll(async () => (await beside(page)).zoom).toBe(1);
  // The model shows a part of a page larger.
  mock.ai.answer = () => '{"show":{"id":"exam","page":7,"zoom":2.5,"at":[650,900]},"items":[]}';
  await say(page, 'amplía el ejercicio 3');
  await expect.poll(async () => (await beside(page)).zoom).toBe(2.5);
  const pane = await page.locator('#beside-pages').boundingBox();
  const seen = await under(pane.x + pane.width / 2, pane.y + pane.height / 2);
  expect(seen[0]).toBe(6);
  expect(seen[1]).toBeCloseTo(650 / (1300 * 794 / 1123), 1); // the picture is 1300 px high
});

// A microphone that hears what the test says: `utter` a voice, or silence.
const SOUND = () => {
  let sound = null;
  navigator.mediaDevices.getUserMedia = async () => ({ getTracks: () => [{ stop() { sound = null; } }] });
  window.AudioContext = class {
    sampleRate = 48000;
    destination = {};
    createMediaStreamSource() { return { connect() {} }; }
    createScriptProcessor() { return sound = { connect() {} }; }
    resume() { return Promise.resolve(); }
    close() { return Promise.resolve(); }
  };
  window.utter = (ms, voice = true) => {
    for (let left = ms * 48; left > 0 && sound; left -= 4096) {
      const data = Float32Array.from({ length: 4096 }, (_, i) => voice ? Math.sin(i / 15) * 0.3 : (i % 7 - 3) * 1e-4);
      sound.onaudioprocess({ inputBuffer: { getChannelData: () => data } });
    }
  };
  window.says = ms => { utter(500, false); utter(ms); utter(1200, false); };
  window.open_ = () => !!sound;
};
const records = async (page, context, mock, link) => {
  await context.addInitScript(SOUND);
  await open(page, context, mock, { ...LINK, auto: false, quiet: true, ...link });
  await page.click('#btn-agent');
  await expect.poll(() => page.evaluate(() => open_())).toBe(true);
  await page.evaluate(() => utter(600, false));
  await expect(page.locator('#agent-panel')).toHaveClass(/listening/);
};
const wavs = call => call.body.messages[1].content.filter(c => c.type === 'input_audio').map(c => Buffer.from(c.input_audio.data, 'base64'));

test('a model that hears gets what they say as a small recording, without silence or a language', async ({ page, context, mock }) => {
  mock.ai.answer = () => '{"answer":true,"heard":"cuánto son dos y dos","items":[{"text":"4","x":200,"y":400}]}';
  await records(page, context, mock, { hears: true });
  const panel = page.locator('#agent-panel');
  await page.evaluate(() => utter(4000, false));
  await page.evaluate(() => utter(1000));
  await expect(panel).toHaveClass(/talking/);
  await shot(page, 'talking');
  await page.evaluate(() => utter(1200, false));
  await expect(panel).not.toHaveClass(/talking/);
  await written(page);
  expect(chats(mock)).toHaveLength(1);
  const [wav, ...others] = wavs(chats(mock)[0]);
  expect(others).toEqual([]);
  expect([wav.toString('latin1', 0, 4), wav.readUInt32LE(24), wav.readUInt32LE(40)]).toEqual(['RIFF', 16000, wav.length - 44]);
  const seconds = (wav.length - 44) / 32000;
  expect(seconds).toBeGreaterThan(1.1);
  expect(seconds).toBeLessThan(2);
  // A knock asks nothing. Turned off in the middle of a sentence, what they said is answered.
  await page.evaluate(() => says(40));
  await page.waitForTimeout(500);
  expect(chats(mock)).toHaveLength(1);
  mock.ai.answer = () => '{"answer":true,"heard":"escríbelo","write":"¿Lo escribo?","items":[{"text":"4","x":200,"y":400}]}';
  await page.evaluate(() => utter(700));
  await page.click('#agent-mic');
  await expect.poll(() => chats(mock).length).toBe(2);
  expect(chats(mock)[1].body.messages[1].content[0].text).toContain('They wrote: (said) cuánto son dos y dos');
  await expect(panel).toHaveClass(/asks/);
  await shot(page, 'asks');
  // Their yes is heard too.
  await expect(page.locator('#agent-yes')).toBeVisible();
  const had = await strokes(page);
  mock.ai.answer = () => '{"answer":false,"heard":"Sí."}';
  await cmd(page, 'agent.mic');
  await expect.poll(() => page.evaluate(() => open_())).toBe(true);
  await page.evaluate(() => says(500));
  await expect.poll(async () => (await strokes(page))[0]).toBeGreaterThan(had[0]);
  await expect(panel).not.toHaveClass(/asks/);
});

test('one model answers everything, whatever was chosen before', async ({ page, context, mock }) => {
  mock.ai.answer = () => '{"answer":true,"heard":"algo","items":[{"text":"vale","x":200,"y":400}]}';
  await records(page, context, mock, { hears: true, pick: true, quick: 'fast/one', quick_name: 'Fast One', quick_effort: true, quick_hears: true });
  await page.evaluate(() => says(800));
  await expect.poll(() => chats(mock).length).toBe(1);
  await idle(page);
  await say(page, 'demuestra el teorema');
  await expect.poll(() => chats(mock).map(c => c.body.model)).toEqual(['acme/see-1', 'acme/see-1']);
  expect(mock.ai.calls.filter(c => /decisions/.test(c.path))).toEqual([]);
  await idle(page);
  await page.click('#agent-more');
  await expect(page.locator('#agent-model')).toHaveText('ModelAcme: See 1');
  await expect(page.locator('#agent-panel .agent-rows .agent-row:visible')).toHaveCount(2);
  await shot(page, 'card');
});

test('it listens while it thinks, and a golden light follows their voice', async ({ page, context, mock }) => {
  let free;
  const wait = new Promise(done => { free = done; });
  let first = true;
  mock.ai.answer = async () => { if (first) { first = false; await wait; } return '{"answer":true,"heard":"algo","items":[{"text":"vale","x":200,"y":400}]}'; };
  await records(page, context, mock, { hears: true });
  const panel = page.locator('#agent-panel');
  const light = () => cmd(page, 'agent.aurora');
  /** Mean opacity of the light over the lamp's half and the microphone's, and its mean colour. */
  const seen = () => page.evaluate(() => {
    const c = document.querySelector('#agent-aurora'), d = c.getContext('2d').getImageData(0, 0, c.width, c.height).data;
    const side = [0, 0], rgb = [0, 0, 0];
    for (let i = 0; i < d.length; i += 4) { side[(i / 4) % c.width < c.width / 2 ? 0 : 1] += d[i + 3]; for (let k = 0; k < 3; k++) rgb[k] += d[i + k] * d[i + 3]; }
    const all = side[0] + side[1];
    return { lamp: side[0] / (c.width * c.height / 2) / 255, mic: side[1] / (c.width * c.height / 2) / 255, rgb: rgb.map(v => Math.round(v / (all || 1))) };
  });
  const buttons = () => page.locator('#agent-panel .agent-bar button:visible').evaluateAll(all => all.map(b => b.id));
  expect([await buttons(), (await light()).on]).toEqual([['agent-more', 'agent-mic'], false]);
  const speak = async ms => { for (let i = 0; i < ms / 100; i++) { await page.evaluate(() => utter(100)); await page.waitForTimeout(100); } };
  await speak(900);
  await expect(panel).toHaveClass(/talking/);
  const loud = await seen();
  expect((await light()).level).toBeGreaterThan(0.6);
  expect(loud.mic).toBeGreaterThan(0.4);
  expect(loud.lamp).toBeGreaterThan(0.2);
  expect(loud.rgb[0]).toBeGreaterThan(230);
  expect(loud.rgb[1] - loud.rgb[2]).toBeGreaterThan(60); // gold, not white
  await shot(page, 'aurora-light');
  await page.evaluate(() => utter(1200, false));
  await expect(panel).toHaveClass(/thinking/);
  await expect(panel).toHaveClass(/listening/);
  await expect.poll(async () => (await light()).on).toBe(false);
  expect((await seen()).mic).toBe(0);
  await shot(page, 'aurora-thinks');
  // It thinks and hears the next thing, which is answered after this one.
  await page.waitForTimeout(2600);
  await speak(700);
  await expect(panel).toHaveClass(/thinking/);
  await expect(panel).toHaveClass(/talking/);
  expect((await light()).on).toBe(true);
  await page.evaluate(() => document.documentElement.setAttribute('data-theme', 'dark'));
  await speak(300);
  await shot(page, 'aurora-dark');
  await page.evaluate(() => utter(1200, false));
  expect(chats(mock)).toHaveLength(1);
  free();
  await expect.poll(() => chats(mock).length).toBe(2);
  expect(await buttons()).toEqual(['agent-more', 'agent-mic']);
});

test('what they say while a question fails is still answered', async ({ page, context, mock }) => {
  let free;
  const wait = new Promise(done => { free = done; });
  let n = 0;
  mock.ai.answer = async () => { if (++n === 1) { await wait; return 'nothing that can be read'; } return '{"answer":true,"heard":"algo","items":[{"text":"vale","x":200,"y":400}]}'; };
  await records(page, context, mock, { hears: true });
  await page.evaluate(() => says(800));
  await expect.poll(() => chats(mock).length).toBe(1);
  await page.waitForTimeout(2600);
  await page.evaluate(() => says(800));
  free();
  await written(page);
});

test('for a model that cannot hear, another one writes down what they say', async ({ page, context, mock }) => {
  mock.ai.answer = call => call.body.model === 'google/gemini-3.5-flash-lite' ? '{"heard":"was ist das"}' : '{"items":[{"text":"ein Atom","x":200,"y":400}]}';
  await records(page, context, mock);
  await page.evaluate(() => says(900));
  await written(page);
  expect(chats(mock).map(c => c.body.model)).toEqual(['google/gemini-3.5-flash-lite', 'acme/see-1']);
  expect(chats(mock)[0].body.messages[0].content[0].input_audio.format).toBe('wav');
  expect(question(mock)).toContain('They have just said to you: "was ist das"');
});

test('what they always want: remembered for the account, asked on opening, written on every new page', async ({ page, context, mock }) => {
  await open(page, context, mock, { ...LINK, auto: false, quiet: true, mute: true });
  await page.click('#btn-agent');
  mock.ai.answer = () => '{"remember":{"text":"Escribir la fecha y la asignatura abajo en cada página","ask":"¿Te escribo la fecha como siempre?","same":true},"items":[]}';
  await say(page, 'en todas las libretas con esta plantilla quiero la fecha y la asignatura abajo, pregúntamelo al abrir');
  await expect(page.locator('#soon-toast')).toHaveText('Remembered.');
  const again = async () => {
    await page.reload();
    await page.waitForFunction(() => window.__IHN_TEST_API__);
    await expect.poll(async () => (await cmd(page, 'doc.open.state')).running, { timeout: 20_000 }).toBe(false);
    await expect(asks(page)).toHaveCount(0);
    await page.click('#mode-toggle-btn');
    await expect(asks(page)).toHaveText('¿Te escribo la fecha como siempre?');
  };
  await again();
  await shot(page, 'greet');
  // Their yes to the question is the yes to the draft too.
  mock.ai.answer = () => '{"write":"¿Lo escribo?","every":true,"items":[{"text":"{dd}/{mm}/{yyyy} Física","x":150,"y":700}]}';
  const had = await strokes(page);
  await say(page, 'sí');
  await expect.poll(async () => (await strokes(page))[0] - had[0]).toBeGreaterThan(8);
  expect(question(mock)).toContain('1. Escribir la fecha y la asignatura abajo en cada página');
  expect(question(mock)).toMatch(/Today is \d{4}-\d\d-\d\d, \w+day\./);
  await expect(asks(page)).toHaveCount(0);
  await shot(page, 'stamped');
  // Every new page gets it, without the model.
  const calls = chats(mock).length;
  const before = await strokes(page);
  await cmd(page, 'editor.pages.add');
  await expect.poll(async () => (await strokes(page)).length).toBe(before.length + 1);
  expect((await strokes(page)).at(-1)).toBeGreaterThan(8);
  expect(chats(mock)).toHaveLength(calls);
  // Forgotten, nothing is asked.
  mock.ai.answer = () => '{"forget":[1],"items":[]}';
  await say(page, 'olvida lo de la fecha');
  await expect(page.locator('#soon-toast')).toHaveText('Forgotten.');
});

test('the microphone learns which language they speak from the model, once', async ({ page, context, mock }) => {
  await context.addInitScript(EARS);
  mock.ai.answer = () => '{"language":"es-ES","items":[]}';
  await open(page, context, mock, { ...LINK, auto: false, quiet: true });
  await page.click('#btn-agent');
  await expect(page.locator('#agent-panel')).toHaveClass(/listening/);
  await page.evaluate(() => { hear('ola ke tall'); rest(); });
  await expect.poll(() => page.evaluate(() => ears.langs.at(-1))).toBe('es-ES');
  expect(question(mock)).toContain('does not know yet which language they speak');
  await expect(page.locator('#agent-panel')).toHaveClass(/listening/);
  await idle(page);
  await page.evaluate(() => { hear('qué es esto'); rest(); });
  await expect.poll(() => question(mock)).toContain('"qué es esto"');
  expect(question(mock)).not.toContain('does not know yet');
});

/** The model's answers go through `window.__model`, which sends the parts the test wants, when it wants. */
const inParts = page => page.addInitScript(() => {
  const real = window.fetch;
  window.fetch = (url, init) => {
    if (!String(url).endsWith('/chat/completions') || !window.__byHand) return real(url, init);
    const enc = new TextEncoder();
    return Promise.resolve(new Response(new ReadableStream({
      start(c) {
        init.signal.addEventListener('abort', () => { window.__model.aborted = true; try { c.error(new DOMException('', 'AbortError')); } catch { /* closed */ } });
        window.__model = {
          say: text => c.enqueue(enc.encode(`data: ${JSON.stringify({ choices: [{ index: 0, delta: { content: text }, finish_reason: null }] })}\n\n`)),
          end: () => { c.enqueue(enc.encode('data: {"choices":[{"index":0,"delta":{"content":""},"finish_reason":"stop"}]}\n\ndata: [DONE]\n\n')); c.close(); },
          lose: () => c.error(new TypeError('network error'))
        };
      }
    }), { status: 200, headers: { 'Content-Type': 'text/event-stream' } }));
  };
});
const model = (page, what, text) => page.evaluate(([w, t]) => window.__model[w](t), [what, text]);
const asked = async (page, words) => {
  await page.evaluate(() => { window.__byHand = true; window.__model = null; });
  await type(page, words);
  await page.press('#agent-say', 'Enter');
  await page.waitForFunction(() => window.__model);
};

test('an answer is written while it arrives, and what is there stays where it is', async ({ page, context, mock }) => {
  await inParts(page);
  await open(page, context, mock);
  await asked(page, 'cuenta');
  expect((await agent(page)).asking).toBe(true);
  await model(page, 'say', '{"read":"","items":[{"text":"primero","x":200,"y":6');
  await page.waitForTimeout(150);
  expect(await agent(page)).toMatchObject({ asking: true, arrives: false, ghosts: 0 });
  await model(page, 'say', '00},');
  // It does not say that it is thinking any more, although the answer is not complete.
  await expect.poll(async () => (await agent(page)).shown).toBeGreaterThan(0);
  expect(await agent(page)).toMatchObject({ asking: false, arrives: true, answers: 1 });
  await expect(page.locator('#agent-panel')).not.toHaveClass(/thinking/);
  await expect.poll(async () => { const a = await agent(page); return a.points - a.shown; }).toBe(0);
  const first = await agent(page), canvas = await page.locator('canvas.agent-ink').evaluate(c => { window.__sheet = c; return c.style.cssText; });
  await model(page, 'say', '{"text":"segundo","x":200,"y":640},{"circle":[260,670,60,2');
  await expect.poll(async () => (await agent(page)).ghosts).toBeGreaterThan(first.ghosts);
  const second = await agent(page);
  expect(second.shown).toBeGreaterThanOrEqual(first.points); // the first is not written again
  expect(Math.abs(second.box[0] - first.box[0])).toBeLessThan(4); // no two lines of a hand begin at the same point
  expect(second.box[1]).toBeCloseTo(first.box[1], 0);
  expect(await page.locator('canvas.agent-ink').evaluate(c => [c === window.__sheet, c.style.cssText])).toEqual([true, canvas]); // near it: no new canvas
  // Words said around them meanwhile do not break it off.
  await model(page, 'say', '0]},{"text":"lejos","x":300,"y":900}]}');
  await model(page, 'end');
  await expect.poll(async () => { const a = await agent(page); return !a.arrives && a.points === a.shown; }).toBe(true);
  const all = await agent(page);
  expect(all).toMatchObject({ asking: false, answers: 1 });
  expect(all.ghosts).toBeGreaterThan(second.ghosts);
  expect(all.box[3]).toBeGreaterThan(second.box[3] + 100);
});

test('an answer that breaks off keeps what came; one that they rub out does not come back', async ({ page, context, mock }) => {
  await inParts(page);
  await open(page, context, mock);
  await asked(page, 'uno');
  await model(page, 'say', '{"items":[{"text":"queda","x":200,"y":400},{"text":"se pier');
  await expect.poll(async () => (await agent(page)).ghosts).toBeGreaterThan(0);
  const { ghosts } = await agent(page);
  await model(page, 'lose');
  await expect.poll(async () => (await agent(page)).arrives).toBe(false);
  expect(await agent(page)).toMatchObject({ asking: false, ghosts, answers: 1 });
  await expect(page.locator('#soon-toast.visible')).toHaveCount(0);
  // Rubbed out while the rest is on its way.
  await asked(page, 'dos');
  await model(page, 'say', '{"items":[{"text":"fuera","x":200,"y":400},');
  await expect.poll(async () => (await agent(page)).answers).toBe(2);
  await wipe(page);
  expect((await agent(page)).ghosts).toBe(0);
  await page.waitForTimeout(300);
  expect(await agent(page)).toMatchObject({ ghosts: 0, asking: false, arrives: false });
  // Nothing came at all: it is said, and their words come back.
  await asked(page, 'tres');
  await model(page, 'say', '{"items":[');
  await model(page, 'lose');
  await expect(page.locator('#soon-toast')).toHaveText('No connection to the model.');
  await expect(page.locator('#agent-say')).toHaveValue('tres');
  // A draft waits for its question, wherever it says so.
  await asked(page, 'escribe la fecha en mi libreta');
  await model(page, 'say', '{"write":"¿Lo escribo?","items":[{"text":"hoy","x":200,"y":400},');
  await page.waitForTimeout(200);
  expect((await agent(page)).ghosts).toBe(0);
  await model(page, 'say', '{"text":"mates","x":300,"y":400}]}');
  await model(page, 'end');
  await expect.poll(async () => (await agent(page)).waits).toBe(true);
});

test('what they work with is remembered by itself: the file and its page, its own notes; also after closing', async ({ page, context, mock }) => {
  await open(page, context, mock, { ...LINK, auto: false, quiet: true, mute: true, drive: true });
  mock.drive.addFile({ id: 'exam', name: 'Hoja 3.pdf', owner: ANA, data: v5Fixture('dense-20').pdf });
  const told = call => call.body.messages[1].content[0].text;
  const steps = ['{"find":""}', '{"show":{"id":"exam","page":2},"note":"exercise sheet: Hoja 3, 1-9 on page 2","items":[]}', '{"note":["Theory: tema 1","exercise sheet: Hoja 3, they are at 12"],"items":[{"text":"Vale","x":200,"y":500}]}', '{"open":"exam","pages":[1]}', '{"items":[{"text":"Por el 12","x":200,"y":500}]}'];
  mock.ai.answer = () => steps[chats(mock).length - 1] ?? '{"items":[]}';
  const asks = async (text, n) => { await say(page, text); await expect.poll(() => chats(mock).length, { timeout: 15_000 }).toBe(n); await expect.poll(async () => (await agent(page)).asking).toBe(false); };
  await page.click('#btn-agent');
  await asks('abre la hoja', 2);
  await expect(page.locator('.beside-page')).toHaveCount(20);
  expect(told(chats(mock)[0])).not.toContain('Files they work with');
  await asks('voy por el 12', 3);
  expect(told(chats(mock)[2])).toMatch(/Files they work with on this notebook[^]*\nexam \| Hoja 3.pdf \| PDF \| 1 \| 2\n/);
  expect(told(chats(mock)[2])).toContain('- exercise sheet: Hoja 3, 1-9 on page 2');
  // A newer note about the same takes the place of the old one.
  // Another day: it opens the file without looking for it.
  await page.reload();
  await page.waitForFunction(() => window.__IHN_TEST_API__);
  await expect.poll(async () => (await cmd(page, 'doc.open.state')).running, { timeout: 20_000 }).toBe(false);
  await page.click('#mode-toggle-btn');
  await page.click('#btn-agent');
  await asks('¿por dónde iba?', 5);
  expect(told(chats(mock)[3])).toContain('- exercise sheet: Hoja 3, they are at 12');
  expect(told(chats(mock)[3])).toContain('exam | Hoja 3.pdf | PDF');
  expect(JSON.stringify(chats(mock)[4].body.messages)).toContain('20 pages in all');
});

test('the statement of an exercise that they begin is offered, written after their yes and gone when they write on', async ({ page, context, mock }) => {
  await open(page, context, mock);
  mock.ai.answer = () => '{"read":"12)","offer":"¿Escribo el enunciado?","items":[{"text":"Calcula la derivada","x":420,"y":330}]}';
  await sum(page, 560, 250);
  const box = page.locator('#agent-yes');
  await expect(page.locator('#agent-ask-text')).toHaveText('¿Escribo el enunciado?', { timeout: 15_000 });
  await expect(box).toBeVisible();
  // They write on: it goes, and nothing was written.
  await pen(page, [[560, 330], [580, 340], [600, 330]]);
  await expect(box).toBeHidden();
  expect((await agent(page)).ghosts).toBe(0);
  await expect(box).toBeVisible({ timeout: 15_000 });
  expect(JSON.stringify(chats(mock).at(-1).body.messages)).toContain('offered to write this');
  await expect.poll(async () => (await agent(page)).asking).toBe(false);
  const [had] = await strokes(page);
  await page.click('#agent-yes');
  await expect(box).toBeHidden();
  await expect.poll(async () => (await strokes(page))[0]).toBeGreaterThan(had + 5);
});

test('a 1 alone brings the statement: the file beside goes with the question', async ({ page, context, mock }) => {
  await open(page, context, mock, { ...LINK, mute: true, drive: true, auto: false, quiet: true });
  mock.drive.addFile({ id: 'exam', name: 'Hoja 3.pdf', owner: ANA, data: v5Fixture('dense-20').pdf });
  const offer = '{"read":"1","offer":"¿Escribo el enunciado?","items":[{"text":"Calcula la derivada","x":420,"y":330}]}';
  let steps = ['{"find":""}', '{"show":{"id":"exam","page":2},"items":[]}', offer];
  mock.ai.answer = () => steps[chats(mock).length - 1] ?? '{"items":[]}';
  await page.click('#btn-agent');
  await say(page, 'abre la hoja');
  await expect(page.locator('.beside-page')).toHaveCount(20, { timeout: 15_000 });
  await expect.poll(async () => (await agent(page)).asking).toBe(false);
  await cmd(page, 'agent.auto');
  const at = [200, 300]; // the file is on the right
  await pen(page, [[at[0], at[1]], [at[0], at[1] + 6], [at[0], at[1] + 12]]);
  await expect(page.locator('#agent-ask-text')).toHaveText('¿Escribo el enunciado?', { timeout: 15_000 });
  // One question was enough: the page that they see of the file was in it.
  const sent = chats(mock);
  expect(sent).toHaveLength(3);
  const talk = sent[2].body.messages;
  expect(talk[2]).toMatchObject({ role: 'assistant', content: '{"open":"exam","pages":[2]}' });
  expect(talk[3].content[0].image_url.url).toMatch(/^data:image\/jpeg;base64,/);
  expect(JSON.stringify(talk[3])).toContain('The pictures are its pages 2.');
});

test('what it looks up for a statement goes on when the pen touches the page, and is not offered to who wrote on', async ({ page, context, mock }) => {
  await open(page, context, mock);
  let steps = 0, slow;
  const offer = '{"read":"12)","offer":"¿Escribo el enunciado?","items":[{"text":"Calcula la derivada","x":420,"y":330}]}';
  mock.ai.answer = async () => { steps++; if (steps % 2) return '{"look":[1]}'; await new Promise(r => { slow = r; }); return offer; };
  await sum(page, 560, 250);
  await expect.poll(() => !!slow, { timeout: 15_000 }).toBe(true);
  await pen(page, [[670, 262], [674, 262], [678, 262]]);
  slow(); slow = null;
  await expect(page.locator('#agent-ask-text')).toHaveText('¿Escribo el enunciado?', { timeout: 15_000 });
  expect(steps).toBe(2);
  // They write on, and then a lot while it looks again.
  await pen(page, [[560, 330], [580, 340], [600, 330]]);
  await expect.poll(() => !!slow, { timeout: 15_000 }).toBe(true);
  await sum(page, 560, 360);
  await sum(page, 560, 400);
  slow(); slow = null;
  await expect.poll(() => steps, { timeout: 15_000 }).toBeGreaterThan(4);
  await expect(page.locator('#agent-yes')).toBeHidden();
  slow?.();
});

/** Writes `text` at (x, y) with the pen, in the letters of hand.txt, `k` pixels to the unit. */
const GLYPHS = new Map();
for (const l of fs.readFileSync(new URL('../../../rust/crates/ihn-core/src/hand.txt', import.meta.url), 'utf8').split('\n').filter(Boolean)) {
  const [head, ...strokes] = l.split(';');
  const c = [...head][0];
  if (!c) continue; // the semicolon itself
  if (!GLYPHS.has(c)) GLYPHS.set(c, { w: +head.slice(c.length).trim(), strokes: strokes.map(s => s.split(' ').map(p => p.replace('!', '').split(',').map(Number))) });
}
async function handwrite(page, cdp, text, x, y, k = 0.11) {
  const send = (type, [px, py], buttons) => cdp.send('Input.dispatchMouseEvent', { type, x: px, y: py, button: 'left', buttons, clickCount: 1, pointerType: 'pen', force: 0.5 });
  for (const c of text) {
    const g = GLYPHS.get(c);
    if (!g) { x += 9; continue; }
    for (const s of g.strokes) {
      const at = s.map(p => [x + p[0] * k, y - p[1] * k]);
      await send('mousePressed', at[0], 1);
      for (const p of at.slice(1)) await send('mouseMoved', p, 1);
      await send('mouseReleased', at.at(-1), 0);
    }
    x += g.w * k + 2.5;
  }
}

test('it learns their handwriting from what they wrote in their notebooks and writes with it', async ({ page, context, mock }) => {
  test.slow();
  await open(page, context, mock, { ...LINK, auto: false, quiet: true, mute: true }, '', 'plain');
  await expect(page.locator('#agent-panel')).toBeHidden();
  const texts = ['la derivada de la suma', 'un cuerpo cae del tejado', 'calcula el tiempo que tarda', 'no hay rozamiento en esto', 'puntos medidos con cuidado',
    'la suma de las derivadas', 'son planos paralelos entre si', 'todos los puntos medidos', 'cuando cae desde el tejado', 'el tiempo del cuerpo'];
  const cdp = await context.newCDPSession(page);
  for (const [i, t] of texts.entries()) await handwrite(page, cdp, t, 420, 240 + i * 48);
  const drawn = (await strokes(page))[0];
  expect(drawn).toBeGreaterThan(100);
  const seen = [];
  mock.ai.answer = call => {
    const said = call.body.messages.at(-1).content.at(-1).text;
    seen.push(said);
    if (/handwriting. Give the exact text/.test(said)) return JSON.stringify({ rows: texts });
    if (/Every numbered cell/.test(said)) return '{"bad":[1]}';
    return '{"read":"","items":[{"text":"la suma de esto","x":200,"y":600}]}';
  };
  await page.click('#btn-agent');
  await page.click('#agent-more');
  // Nobody has to ask for it, and it does not say that it does so.
  await expect.poll(() => seen.length, { timeout: 30_000 }).toBeGreaterThan(0);
  await expect(page.locator('#agent-say')).not.toHaveAttribute('placeholder', /Learning/);
  await expect.poll(() => page.evaluate(() => JSON.parse(localStorage.getItem('inhouse_agent_hand') || '{}').on), { timeout: 60_000 }).toBe(true);
  // The lines that it read are not read again.
  expect(await page.evaluate(() => JSON.parse(localStorage.getItem('inhouse_agent_hand')).seen.split(' ').length)).toBe(10);
  expect(seen).toHaveLength(2);
  for (const c of chats(mock)) expect(c.body.messages[0].content.some(p => /^data:image\/jpeg;base64,/.test(p.image_url?.url))).toBe(true);
  if (process.env.IHN_SHOTS) for (const [i, c] of chats(mock).entries()) fs.writeFileSync(`${process.env.IHN_SHOTS}/hand-${i}.jpg`, Buffer.from(c.body.messages[0].content.find(p => p.image_url).image_url.url.split(',')[1], 'base64'));
  const hand = await page.evaluate(() => JSON.parse(localStorage.getItem('inhouse_agent_hand')).hand);
  for (const c of 'aeioudlntcp') expect(hand).toContain(`\n${c} `);
  // Nothing of it went into the notebook, and it writes with those letters.
  expect((await strokes(page))[0]).toBe(drawn);
  await say(page, 'suma');
  await written(page);
  if (process.env.IHN_SHOTS) await page.screenshot({ path: `${process.env.IHN_SHOTS}/hand-page.png` });
  expect(seen).toHaveLength(3);
});

test('their handwriting comes from the other notebooks of the device too; without enough of it, it says so', async ({ page, context, mock }) => {
  test.slow();
  await open(page, context, mock, { ...LINK, auto: false, quiet: true, mute: true }, '', 'plain');
  mock.ai.answer = () => '{"rows":[]}';
  await page.click('#btn-agent');
  await page.click('#agent-more');
  await cmd(page, 'agent.hand');
  await expect(page.locator('#soon-toast')).toContainText('Write a few more lines');
  await page.click('#btn-agent');
  const cdp = await context.newCDPSession(page);
  const texts = ['la derivada de la suma', 'un cuerpo cae del tejado', 'calcula el tiempo que tarda', 'no hay rozamiento en esto', 'puntos medidos con cuidado'];
  for (const [i, t] of texts.entries()) await handwrite(page, cdp, t, 420, 260 + i * 48);
  await expect.poll(async () => (await cmd(page, 'doc.session.state')).uncommitted).toBe(0);
  await page.waitForTimeout(400);
  addScene(mock, 'plain', { id: 'scene-other' });
  await page.goto(`/?drive=scene-other&e2e=1`);
  await page.waitForFunction(() => window.__IHN_TEST_API__);
  await expect.poll(async () => (await cmd(page, 'doc.open.state')).running, { timeout: 20_000 }).toBe(false);
  await page.click('#mode-toggle-btn');
  const rows = [];
  mock.ai.answer = call => {
    const said = call.body.messages.at(-1).content.at(-1).text;
    if (/Every numbered cell/.test(said)) return '{"bad":[]}';
    rows.push(1);
    return JSON.stringify({ rows: [...texts, ...Array(9).fill('')] });
  };
  await page.click('#btn-agent');
  await page.click('#agent-more');
  await cmd(page, 'agent.hand');
  await expect.poll(() => rows.length, { timeout: 30_000 }).toBeGreaterThan(0);
  // Called off in the middle: nothing is kept.
  await cmd(page, 'agent.hand', 'off');
  await expect(page.locator('#agent-say')).not.toHaveAttribute('placeholder', /Learning/);
  const kept = await page.evaluate(() => JSON.parse(localStorage.getItem('inhouse_agent_hand')));
  expect(kept.on).toBe(false);
  expect(kept.hand).not.toContain('\n');
});

test('they write on the file beside the notebook with their own pen: only on the screen', async ({ page, context, mock }) => {
  await open(page, context, mock, { ...LINK, auto: false, quiet: true, mute: true, drive: true });
  const data = v5Fixture('dense-20').pdf;
  mock.drive.addFile({ id: 'exam', name: 'Examen.pdf', owner: ANA, data });
  mock.ai.answer = () => chats(mock).length % 2 ? '{"find":""}' : '{"show":{"id":"exam","page":1},"items":[{"text":"Aquí","x":300,"y":300,"on":1}]}';
  await page.click('#btn-agent');
  await say(page, 'abre el examen');
  await noted(page);
  const before = await strokes(page);
  const cdp = await context.newCDPSession(page);
  const pen = async (points, extra = {}) => {
    const send = (type, [x, y], buttons) => cdp.send('Input.dispatchMouseEvent', { type, x, y, button: extra.button || 'left', buttons, clickCount: 1, pointerType: 'pen', force: 0.5 });
    const b = extra.buttons || 1;
    await send('mousePressed', points[0], b);
    for (const p of points.slice(1)) await send('mouseMoved', p, b);
    await send('mouseReleased', points.at(-1), 0);
  };
  const mine = async () => (await beside(page)).mine[0];
  const r = await page.locator('.beside-page').first().boundingBox();
  const at = (u, v) => [r.x + u * r.width, r.y + v * r.width];
  const wave = v => Array.from({ length: 30 }, (_, i) => at(0.2 + i * 0.015, v + 0.02 * Math.sin(i / 3)));
  const ink = v => page.evaluate(([x, y]) => { const c = document.querySelector('.beside-ink'), b = c.getBoundingClientRect(), k = c.width / b.width; const d = c.getContext('2d').getImageData((x - b.x) * k - 6, (y - b.y) * k - 6, 12, 12).data; let n = 0; for (let i = 3; i < d.length; i += 4) n += d[i] > 100; return n; }, wave(v)[10]);
  await pen(wave(0.45));
  await pen(wave(0.6));
  expect(await mine()).toBe(2);
  expect(await ink(0.45)).toBeGreaterThan(8);
  await shot(page, 'beside-pencil');
  // Nothing of it is in the notebook nor in Drive.
  expect(await strokes(page)).toEqual(before);
  expect(mock.drive.file('exam').revisions?.length ?? 1).toBe(1);
  // The side button of the pen rubs; the model hears where the marks are; its new notes leave them.
  const side = (type, p, button, buttons, force) => cdp.send('Input.dispatchMouseEvent', { type, x: p[0], y: p[1], button, buttons, clickCount: 1, pointerType: 'pen', force });
  await page.evaluate(() => { document.querySelector('#beside-pages').scrollTop = 0; });
  await side('mousePressed', at(0.3, 0.5), 'right', 2, 0);
  await side('mousePressed', at(0.3, 0.55), 'left', 3, 0.5);
  for (let i = 1; i <= 8; i++) await side('mouseMoved', at(0.3 + i * 0.006, 0.55 + i * 0.0125), 'left', 3, 0.5);
  await side('mouseReleased', at(0.348, 0.65), 'left', 2, 0);
  await side('mouseReleased', at(0.348, 0.65), 'right', 0, 0);
  expect(await mine()).toBe(1);
  expect(await ink(0.6)).toBe(0);
  await say(page, 'qué es lo que he marcado');
  await expect.poll(() => JSON.stringify(chats(mock).map(c => c.body.messages)), { timeout: 15_000 }).toMatch(/they made marks by hand/);
  await expect.poll(async () => (await agent(page)).busy ?? false).toBe(false);
  await noted(page);
  expect(await mine()).toBe(1);
  // The mouse writes too, a finger does not. "Clear" removes everything.
  await page.mouse.move(...at(0.2, 0.8)); await page.mouse.down(); await page.mouse.move(...at(0.4, 0.82), { steps: 5 }); await page.mouse.up();
  expect(await mine()).toBe(2);
  await wipe(page);
  expect([await mine(), (await beside(page)).notes]).toEqual([0, []]);
});

test('the key is kept in their Google account: a new installation finds it, disconnecting takes it out', async ({ page, context, mock }) => {
  const kept = () => [...mock.drive.files.values()].filter(f => f.appProperties?.inhouseAgent === '1' && !f.trashed);
  await open(page, context, mock, null);
  await page.click('#btn-agent');
  await page.fill('#agent-key', 'sk-or-v1-good');
  await page.press('#agent-key', 'Enter');
  await page.locator('.agent-model', { hasText: 'See 1' }).click();
  await expect.poll(() => kept().length).toBe(1);
  const file = kept()[0];
  // Nothing of it where others could read it: no content, not public properties, not the folder shared by link.
  expect([file.data?.length ?? 0, JSON.stringify(file.properties)]).toEqual([0, '{}']);
  expect(file.permissions.length).toBeLessThan(2);
  expect(JSON.stringify(mock.drive.file(file.parents[0])?.permissions ?? [])).not.toContain('anyone');
  await expect.poll(() => page.evaluate(() => localStorage.getItem('inhouse_agent_unsaved'))).toBe(null);
  // As after installing again: signed in, without anything of the companion.
  await page.evaluate(() => { for (const k of Object.keys(localStorage)) if (k.startsWith('inhouse_agent')) localStorage.removeItem(k); });
  await page.reload();
  await page.waitForFunction(() => window.__IHN_TEST_API__);
  await expect.poll(async () => (await cmd(page, 'doc.open.state')).running, { timeout: 20_000 }).toBe(false);
  await page.click('#mode-toggle-btn');
  await expect.poll(() => page.evaluate(() => JSON.parse(localStorage.getItem('inhouse_agent') ?? 'null')?.key), { timeout: 20_000 }).toBe('sk-or-v1-good');
  expect(kept().length).toBe(1);
  await page.click('#btn-agent');
  await page.click('#agent-more');
  await expect(page.locator('#agent-model-name')).toHaveText('Acme: See 1');
  // Ended by them: the account does not bring it back.
  await page.click('#agent-model');
  await page.click('#btn-agent-disconnect');
  await expect.poll(() => kept().length).toBe(0);
  expect(JSON.stringify([...mock.drive.files.values()].map(f => f.appProperties))).not.toContain('sk-or-v1-good');
  await page.reload();
  await page.waitForFunction(() => window.__IHN_TEST_API__);
  await expect.poll(async () => (await cmd(page, 'doc.open.state')).running, { timeout: 20_000 }).toBe(false);
  await page.click('#mode-toggle-btn');
  await page.waitForTimeout(1500);
  expect(await page.evaluate(() => localStorage.getItem('inhouse_agent'))).toBe(null);
});

test('somebody else\'s file never brings a key', async ({ page, context, mock }) => {
  const bob = mock.drive.accounts.get('bob@example.test') ?? [...mock.drive.accounts.values()].find(a => a.email !== ANA);
  const f = mock.drive.addFile({ name: 'x', mimeType: 'application/json', owner: bob.email, appProperties: { inhouseAgent: '1', k0: JSON.stringify({ ...LINK, key: 'sk-or-v1-evil' }) } });
  f.permissions.push({ id: 'p-ana', type: 'user', role: 'reader', emailAddress: ANA });
  await open(page, context, mock, null);
  await page.click('#btn-agent');
  await expect(page.locator('#modal-agent')).toHaveClass(/visible/);
  await page.waitForTimeout(2500);
  expect(await page.evaluate(() => localStorage.getItem('inhouse_agent'))).toBe(null);
});

test('a part is selected with words, shown, and moved, coloured, made larger and erased by them', async ({ page, context, mock }) => {
  await open(page, context, mock, { ...LINK, auto: false, quiet: true, mute: true }, '', 'plain');
  await sum(page, 480, 300);
  await sum(page, 480, 420);
  await page.click('#btn-agent');
  const doc = async () => (await cmd(page, 'doc.v5open.doc')).pages[0].strokes;
  const all = (await doc()).length;
  let lines;
  mock.ai.answer = call => {
    const said = call.body.messages.at(-1).content[0].text;
    lines = [...said.split('The lines of what is on the page')[1].split('.')[0].matchAll(/\[(-?\d+), (-?\d+), (-?\d+), (-?\d+)\]/g)].map(m => m.slice(1).map(Number));
    return JSON.stringify({ answer: true, select: [lines.at(-1)], items: [] });
  };
  await say(page, 'selecciona la segunda suma');
  await expect.poll(async () => (await agent(page)).selected).not.toBeNull();
  expect(lines).toHaveLength(2);
  await expect(page.locator('.selection-box.has-selection')).toBeVisible();
  await shot(page, 'select');
  const calls = chats(mock).length;
  // From here on the model is not asked.
  let last = (await agent(page)).selected;
  const then = async (words, check) => {
    await say(page, words);
    await expect.poll(async () => JSON.stringify((await agent(page)).selected) !== JSON.stringify(last)).toBe(true);
    const now = (await agent(page)).selected;
    check(now, last);
    last = now;
  };
  const wide = b => b[2] - b[0];
  await then('muévelo a la derecha', (a, b) => { expect(a[0] - b[0]).toBeCloseTo(57, 0); expect(a[1]).toBeCloseTo(b[1], 0); });
  await then('un poco más abajo', (a, b) => expect(a[1] - b[1]).toBeCloseTo(19, 0));
  await then('hazlo más grande', (a, b) => expect(wide(a) / wide(b)).toBeCloseTo(1.4, 1));
  await say(page, 'ponlo en rojo');
  await expect.poll(() => page.evaluate(() => {
    const c = document.querySelector('canvas.page-canvas'), d = c.getContext('2d').getImageData(0, 0, c.width, c.height).data;
    let n = 0;
    for (let i = 0; i < d.length; i += 4) if (d[i] > 220 && d[i + 1] < 40 && d[i + 2] < 40) n++;
    return n;
  })).toBeGreaterThan(60);
  await shot(page, 'selected-red');
  await then('deshaz', () => {}).catch(() => {});
  // Held and dragged with the pen, which goes on being a pen.
  last = (await agent(page)).selected;
  const box = await page.locator('.selection-box.has-selection').boundingBox();
  const [x, y] = [box.x + box.width / 2, box.y + box.height / 2];
  await pen(page, [[x, y], [x + 20, y + 20], [x + 60, y + 40]]);
  await expect.poll(async () => (await agent(page)).selected?.[0] > last[0] + 20).toBe(true);
  expect(await doc()).toHaveLength(all);
  await say(page, 'bórralo');
  await expect.poll(async () => (await doc()).length).toBe(all - 6);
  expect((await agent(page)).selected).toBeNull();
  expect(chats(mock)).toHaveLength(calls);
});

test('what it would erase is shown first, and goes after their yes', async ({ page, context, mock }) => {
  await open(page, context, mock, { ...LINK, auto: false, quiet: true, mute: true }, '', 'plain');
  await sum(page, 480, 300);
  await page.click('#btn-agent');
  const count = async () => (await cmd(page, 'doc.v5open.doc')).pages[0].strokes.length;
  const all = await count();
  mock.ai.answer = call => {
    const b = /The lines of what is on the page[^\[]*\[[^\]]*\]: \[(\d+), (\d+), (\d+), (\d+)\]/.exec(call.body.messages.at(-1).content[0].text).slice(1).map(Number);
    return JSON.stringify({ answer: true, select: [b], do: [{ delete: true }], confirm: '¿Borro esta suma?', items: [] });
  };
  await say(page, 'borra la suma de arriba');
  await expect.poll(async () => (await agent(page)).waits).toBe(true);
  await expect(page.locator('#agent-panel')).toContainText('¿Borro esta suma?');
  expect(await count()).toBe(all);
  await say(page, 'sí');
  await expect.poll(count).toBe(all - 6);
});

test('the pages go by with words, in the notebook and in the file beside it', async ({ page, context, mock }) => {
  await open(page, context, mock, { ...LINK, auto: false, quiet: true, mute: true, drive: true }, '', 'dense-20');
  mock.drive.addFile({ id: 'exam', name: 'Examen.pdf', owner: ANA, data: v5Fixture('dense-20').pdf });
  await page.click('#btn-agent');
  const at = async () => (await cmd(page, 'editor.pages.state')).active;
  const pan = async () => (await cmd(page, 'editor.viewport.state')).panY;
  const calls = chats(mock).length;
  await say(page, 'página siguiente');
  await expect.poll(async () => pan()).toBeLessThan(-300);
  await page.waitForTimeout(400);
  const second = await pan();
  await say(page, 'baja un poco');
  await expect.poll(pan).toBeLessThan(second - 100);
  await page.waitForTimeout(400);
  await say(page, 've al principio');
  await expect.poll(pan).toBeGreaterThan(-15);
  expect(chats(mock)).toHaveLength(calls);
  mock.ai.answer = () => chats(mock).length % 2 ? '{"find":"Examen"}' : '{"show":{"id":"exam","page":1},"items":[]}';
  await say(page, 'abre el examen de al lado que hice ayer');
  await expect.poll(async () => (await beside(page))?.pages).toBe(20);
  await page.waitForTimeout(400);
  const asked = chats(mock).length;
  await say(page, 've a la página 5 del pdf');
  await expect.poll(async () => (await beside(page)).page).toBe(5);
  await page.waitForTimeout(400);
  await say(page, 'página anterior');
  await expect.poll(async () => (await beside(page)).page).toBe(4);
  expect(chats(mock)).toHaveLength(asked);
});

test('three dots after what they wrote say that it thinks, and go when nothing comes; not at every note', async ({ page, context, mock }) => {
  await inParts(page);
  await open(page, context, mock);
  const asked = async y => {
    await page.evaluate(() => { window.__byHand = true; window.__model = null; });
    await sum(page, 560, y);
    await page.waitForFunction(() => window.__model, null, { timeout: 8000 });
  };
  const dots = async () => (await agent(page)).dots;
  await asked(300);
  // At once, before the model has said a word.
  await expect.poll(dots).toBe(3);
  await expect(page.locator('.agent-dot.on')).toHaveCount(3);
  await shot(page, 'dots');
  const [a, b, c] = await page.locator('.agent-dot').evaluateAll(d => d.map(e => [e.offsetLeft, e.offsetTop, e.offsetWidth, e.style.top]));
  expect(b[0]).toBeGreaterThan(a[0]);
  expect(c[0]).toBeGreaterThan(b[0]);
  expect(new Set([a[3], b[3], c[3]]).size).toBe(3);
  // One, two, three, and again.
  await expect(page.locator('.agent-dot.on')).toHaveCount(0);
  await model(page, 'say', '{"answer": true, "read":"2+2=","items":[{"text":"4","x":400,"y":300}]}');
  await model(page, 'end');
  await expect.poll(dots).toBe(0);
  await expect(page.locator('.agent-dot')).toHaveCount(0);
  await written(page);
  // Notes: they go when it says that it has nothing to say, and after a few of those they do not come any more …
  for (const y of [420, 500]) {
    await asked(y);
    await expect.poll(dots).toBe(3);
    await model(page, 'say', '{"answer": false, ');
    await expect.poll(dots).toBe(0);
    await model(page, 'say', '"read":"notes","items":[]}');
    await model(page, 'end');
    await page.waitForTimeout(200);
  }
  await asked(580);
  await page.waitForTimeout(500);
  expect(await dots()).toBe(0);
  // … until it is certain that it answers.
  await model(page, 'say', '{"answer": true, "read":"2+2');
  await expect.poll(dots).toBe(3);
  await model(page, 'say', '=","items":[{"text":"4","x":400,"y":300}]}');
  await model(page, 'end');
  await expect.poll(dots).toBe(0);
});

test('it chooses its colours, up to three pens in one answer, and a draft keeps them in the notebook', async ({ page, context, mock }) => {
  await open(page, context, mock, { ...LINK, auto: false, quiet: true, mute: true });
  await page.click('#btn-agent');
  mock.ai.answer = () => JSON.stringify({ answer: true, items: [
    { text: 'Primero suma', x: 300, y: 300, color: 'black' }, { text: 'después multiplica', x: 300, y: 380, color: 'blue' },
    { text: '¡ojo!', x: 300, y: 460, color: 'red' }, { text: 'como tu boli', x: 300, y: 540 }] });
  await type(page, 'cómo se hace');
  await page.press('#agent-say', 'Enter');
  await written(page);
  expect((await agent(page)).colors).toEqual(['#a6a6a6', '#8097ec', '#f48888']);
  await shot(page, 'colours');
  const text = JSON.stringify(chats(mock).at(-1).body);
  expect(text).toContain('three pens of the notebook');
  // In the notebook: the full colour of each.
  mock.ai.answer = () => JSON.stringify({ answer: true, write: '¿Lo escribo?', items: [{ text: 'rojo', x: 300, y: 600, color: 'red' }, { text: 'mío', x: 300, y: 680 }] });
  await type(page, 'escríbelo en mi libreta, el título en rojo');
  await page.press('#agent-say', 'Enter');
  await expect.poll(async () => (await agent(page)).waits).toBe(true);
  await type(page, 'sí');
  await page.press('#agent-say', 'Enter');
  await expect.poll(async () => (await agent(page)).ghosts).toBe(0);
  const inked = (r, g, b) => page.evaluate(([r, g, b]) => {
    const c = document.querySelector('canvas.page-canvas'), d = c.getContext('2d').getImageData(0, 0, c.width, c.height).data;
    let n = 0;
    for (let i = 0; i < d.length; i += 4) if (Math.abs(d[i] - r) + Math.abs(d[i + 1] - g) + Math.abs(d[i + 2] - b) < 30) n++;
    return n;
  }, [r, g, b]);
  await expect.poll(() => inked(0xe8, 0x10, 0x10)).toBeGreaterThan(40);
  expect(await inked(0, 0x2f, 0xd9)).toBeGreaterThan(40);
});

test('an equation that comes as plain text is written as a formula, and it is told to use LaTeX', async ({ page, context, mock }) => {
  await open(page, context, mock, { ...LINK, auto: false, quiet: true, mute: true });
  await page.click('#btn-agent');
  mock.ai.answer = () => JSON.stringify({ answer: true, items: [{ text: 'x = (-b + sqrt(b^2 - 4ac))/(2a)', x: 300, y: 480, color: 'blue' }, { text: 'v = 20 m/s', x: 300, y: 640, color: 'red' }] });
  await type(page, 'la formula?');
  await page.press('#agent-say', 'Enter');
  await expect.poll(async () => (await agent(page)).answers).toBeGreaterThan(0);
  await written(page);
  await shot(page, 'typed-formula');
  const told = JSON.stringify(chats(mock).at(-1).body.messages[0]);
  expect(told).toContain('goes in LaTeX from the first time');
  expect(told).toContain('only the one step that comes next');
});

test('what still helps of its last answer stays with the next one', async ({ page, context, mock }) => {
  await open(page, context, mock, { ...LINK, auto: false, quiet: true, mute: true });
  await page.click('#btn-agent');
  const say = async reply => {
    const { answers } = await agent(page);
    mock.ai.answer = () => JSON.stringify({ answer: true, ...reply });
    await type(page, 'y ahora?');
    await page.press('#agent-say', 'Enter');
    await expect.poll(async () => (await agent(page)).answers).toBeGreaterThan(answers);
    await written(page);
    return agent(page);
  };
  await say({ items: [{ text: 'F = m a', x: 300, y: 480, color: 'black' }, { text: 'esto sobra', x: 300, y: 560, color: 'red' }] });
  const two = await say({ keep: [1], items: [{ text: 'a = 2', x: 300, y: 480, color: 'blue' }] });
  expect(chats(mock).at(-1).body.messages[1].content[0].text).toContain('Its parts: 1. "F = m a"; 2. "esto sobra";');
  expect(two.colors).toEqual(['#a6a6a6', '#8097ec']);
  await shot(page, 'kept');
  // All of it, twice; then on to something else.
  const three = await say({ keep: true, items: [{ text: 'fin', x: 300, y: 640, color: 'red' }] });
  expect(chats(mock).at(-1).body.messages[1].content[0].text).toContain('Its parts: 1. "F = m a"; 2. "a = 2";');
  expect(three.colors).toEqual(['#a6a6a6', '#8097ec', '#f48888']);
  expect((await say({ keep: [], items: [{ text: 'otro tema', x: 300, y: 480, color: 'red' }] })).colors).toEqual(['#f48888']);
});

test('asked whether it is right, it corrects in red on their own writing: a circle, an arrow and a note', async ({ page, context, mock }) => {
  await open(page, context, mock);
  const ask = call => call.body.messages[1].content[0].text;
  mock.ai.answer = call => {
    const [l, r, t, b] = /between x (\d+) and (\d+), y (\d+) and (\d+)/.exec(ask(call)).slice(1).map(Number);
    const w = r - l;
    // The first number, with a box that is a little off.
    return JSON.stringify({ answer: true, read: '2 + 2 =', items: [
      { text: 'aquí era un 3', about: [l + 3, t + 3, l + w * 0.2, b + 4], mark: 'circle', x: l + w * 0.22, y: b + 56, color: 'red' }] });
  };
  await sum(page, 560, 300);
  await written(page);
  const s = await agent(page);
  expect(s.colors).toEqual(['#f48888']);
  expect(ask(chats(mock)[0])).toContain('The lines of what is on the page');
  await shot(page, 'correction');
  expect((await agent(page)).parts).toEqual(['a circle', '"aquí era un 3"', 'an arrow']);
  // One question is one call: the marks are fitted to the ink here, the model need not look again.
  await page.waitForTimeout(1500);
  expect(chats(mock)).toHaveLength(1);
  expect(chats(mock)[0].body.session_id).toBe('inhouse-notes');
});

test('asked where something comes from, it underlines the source, circles what came of it and develops it from there', async ({ page, context, mock }) => {
  await open(page, context, mock);
  mock.ai.answer = call => {
    const [l, r, t, b] = /between x (\d+) and (\d+), y (\d+) and (\d+)/.exec(call.body.messages[1].content[0].text).slice(1).map(Number);
    const w = r - l;
    return JSON.stringify({ answer: true, read: '¿de dónde sale?', items: [
      { text: 'dos veces el 2', about: [l, t, l + w * 0.6, b], mark: 'underline', color: 'blue' },
      { text: '$2 \\cdot 2 = 4$', about: [l + w * 0.8, t, r, b], mark: 'circle', x: l + w * 0.5, y: b + 80, color: 'red' }] });
  };
  await sum(page, 480, 300);
  await written(page);
  expect((await agent(page)).parts).toEqual(['a line under something', '"dos veces el 2"', 'an arrow', 'a circle', expect.stringContaining('cdot 2 = 4$'), 'an arrow']);
  await shot(page, 'developed');
});

test('a long answer is one column in its order, inside the frame and off what is printed, also bit by bit', async ({ page, context, mock }) => {
  await inParts(page);
  await open(page, context, mock);
  await page.evaluate(() => { window.__byHand = true; window.__model = null; });
  // Near the foot of the page.
  await page.mouse.move(640, 500);
  for (let i = 0; i < 5; i++) await page.mouse.wheel(0, 100);
  await page.waitForTimeout(400);
  const top = await page.evaluate(() => document.querySelector('canvas.page-canvas').getBoundingClientRect().top);
  expect(top).toBeLessThan(-200);
  await sum(page, 480, 380);
  await page.waitForFunction(() => window.__model);
  const items = [
    { around: [330, 250, 360, 280], color: 'red' },
    { text: 'Imagina y fija, por ejemplo $y = 2$:\n$\\int (3x^2 + 2) dx = x^3 + 2x + cte$\nEsa constante no es un número: puede ser cualquier función de y, y a eso le llamamos $g(y)$.', x: 150, y: 560, color: 'blue' },
    { text: 'Deriva $F = x^3 + xy + g(y)$ en y, término a término:', x: 150, y: 640, color: 'blue' },
    { text: '$x^3$ → 0, $xy$ → x, $g(y)$ → $g\'(y)$', x: 150, y: 670, color: 'blue' },
    { text: 'Y eso debe ser $N = x + 4y$:', x: 150, y: 700, color: 'blue' },
    { text: '$x + g\'(y) = x + 4y$', x: 150, y: 730, color: 'red' }];
  await model(page, 'say', '{"answer":true,"read":"","items":[');
  for (const [i, item] of items.entries()) {
    await model(page, 'say', JSON.stringify(item) + (i < items.length - 1 ? ',' : ']}'));
    await page.waitForTimeout(250);
  }
  await model(page, 'end');
  await written(page);
  await shot(page, 'column');
  const state = await agent(page);
  expect(state.answers).toBe(1);
  // One under another, and nothing between the lines of another one.
  const boxes = state.boxes.slice(1);
  expect(boxes.length).toBe(5);
  for (const [i, b] of boxes.entries()) for (const c of boxes.slice(0, i)) expect(b[1] + 16 > c[3] || b[0] + 8 > c[2], JSON.stringify(boxes)).toBe(true);
  // One block, and not in two parts round their writing.
  for (const [i, b] of boxes.entries()) if (i) expect(b[1] - boxes[i - 1][3], JSON.stringify(boxes)).toBeLessThan(30);
  // The frame and the strips of the template.
  for (const b of boxes) {
    expect(b[0]).toBeGreaterThan(50);
    expect(b[2]).toBeLessThan(745);
    expect(b[3]).toBeLessThan(1042);
  }
});

test('one question, one answer: what they write while it answers does not bring the same again', async ({ page, context, mock }) => {
  await inParts(page);
  await open(page, context, mock);
  await page.evaluate(() => { window.__byHand = true; window.__model = null; });
  await sum(page, 560, 300);
  await page.waitForFunction(() => window.__model);
  await model(page, 'say', '{"answer":true,"read":"2 + 2 =","items":[{"text":"4","x":700,"y":330},');
  await expect.poll(async () => (await agent(page)).answers).toBe(1);
  // They go on with something else below while the rest arrives.
  await page.evaluate(() => { window.__byHand = false; });
  mock.ai.answer = () => '{"answer":false,"items":[]}';
  const before = chats(mock).length;
  await sum(page, 560, 460);
  await model(page, 'say', '{"text":"bien","x":700,"y":380}]}');
  await model(page, 'end');
  await expect.poll(() => chats(mock).length, { timeout: 8000 }).toBe(before + 1);
  const text = chats(mock).at(-1).body.messages[1].content[0].text;
  const [top, bottom] = /y (\d+) and (\d+)/.exec(text).slice(1).map(Number);
  // Only the new writing, not both.
  expect(bottom - top).toBeLessThan(90);
  expect(text).toContain('What your last answer says already is not said again');
  await page.waitForTimeout(2500);
  expect(chats(mock).length).toBe(before + 1);
  expect((await agent(page)).answers).toBe(1);
});

test('a new answer takes the place of the last one, and leaves it only for what is written elsewhere', async ({ page, context, mock }) => {
  await open(page, context, mock, { ...LINK, auto: false, quiet: true, mute: true });
  await page.click('#btn-agent');
  const say = async (items, words = 'y esto?') => {
    const before = (await agent(page)).answers;
    mock.ai.answer = () => JSON.stringify({ answer: true, items });
    await type(page, words);
    await page.press('#agent-say', 'Enter');
    await expect.poll(async () => (await agent(page)).answers).toBeGreaterThan(before);
    await written(page);
    return (await agent(page)).box;
  };
  const first = await say([{ text: 'La primera respuesta que da', x: 300, y: 620 }]);
  // The model goes elsewhere, as it does when it sees its own ink there.
  const second = await say([{ text: 'Otra cosa', x: 500, y: 830 }, { text: 'y algo más debajo', x: 500, y: 890 }]);
  expect(chats(mock).at(-1).body.messages[1].content[0].text).toContain('put the new answer in that same place');
  expect(Math.abs(second[0] - first[0])).toBeLessThan(25);
  expect(Math.abs(second[1] - first[1])).toBeLessThan(25);
  await shot(page, 'same-place');
  // What points at something of the page stays where it was put.
  const third = await say([{ circle: [600, 1000, 60, 40] }]);
  expect(third[1]).toBeGreaterThan(second[1] + 60);
});

test('what it writes stands on the dots of the page', async ({ page, context, mock }) => {
  await open(page, context, mock, { ...LINK, auto: false, quiet: true, mute: true });
  mock.ai.answer = () => '{"answer":true,"items":[{"text":"una nueva suma\\nen una mesa con vino\\nen un arca rosa","x":120,"y":407}]}';
  await page.click('#btn-agent');
  await page.waitForTimeout(800);
  await say(page, 'escribe algo');
  await written(page);
  await shot(page, 'on-dots');
  // Rows of dots every 5 mm: the last line has nothing below its feet.
  const feet = await page.evaluate(() => {
    const c = document.querySelector('.agent-ink'), d = c.getContext('2d').getImageData(0, 0, c.width, c.height).data;
    let last = 0;
    for (let i = 3; i < d.length; i += 4) if (d[i] > 120) last = Math.floor(i / 4 / c.width) + 1;
    const r = c.getBoundingClientRect();
    return r.top + last * r.height / c.height - document.querySelector('canvas.page-canvas').getBoundingClientRect().top;
  });
  const off = (feet - 318.5 + 189 * 5) % 18.89;
  expect(Math.min(off, 18.89 - off)).toBeLessThan(2.5);
});
