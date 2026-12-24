// The web app as another device of the same mock Drive: a tab of Chromium with a release of the web
// (IHN_OLD_ROOT: a checkout with its build/, as for tests/v6/e2e/18-mixed-versions.spec.mjs).
import { chromium } from 'playwright';
import { startServer } from '../../../../../tests/v6/server.mjs';
import { seedSession, ANA } from '../../../../../tests/v6/mock/fixtures.mjs';
import { executablePath } from '../profiles.mjs';

const tabs = new Map();
let browser, server;
export const cmd = (name, command, args) => tabs.get(name).page.evaluate(([n, a]) => window.__IHN_TEST_API__.cmd(n, a), [command, args]);
export const live = async name => (await cmd(name, 'doc.session.state')).live;
export const green = name => tabs.get(name).page.evaluate(() => document.getElementById('save-indicator').classList.contains('saved'));

/** Opens the document in a browser profile of its own and starts to edit. Gives the version of the app. */
export async function open(mock, name, root, id) {
  server ??= await startServer({ root, overlay: `${root}/build` });
  browser ??= await chromium.launch({ executablePath });
  const context = await browser.newContext({ serviceWorkers: 'block', viewport: { width: 1280, height: 800 } });
  await mock.install(context);
  await seedSession(context, mock, ANA);
  // Relay only: Drive is what both have in common.
  await context.addInitScript(() => { const Native = window.RTCPeerConnection; window.RTCPeerConnection = class extends Native { constructor(c) { super({ ...c, iceTransportPolicy: 'relay' }); } }; });
  const page = await context.newPage();
  tabs.set(name, { context, page });
  await page.goto(`${server.url}/?drive=${id}&e2e=1`);
  await page.waitForFunction(id => window.__IHN_TEST_API__?.cmd('doc.open.state').log.some(e => e[0] === id && e[1]), id, { timeout: 30_000 });
  await page.click('#mode-toggle-btn');
  return page.evaluate(() => document.getElementById('inhouse-app-version').textContent.match(/'([^']+)'/)[1]);
}
/** A line as the pen writes it, stored on that device. */
export async function stroke(name) {
  const before = await live(name);
  await cmd(name, 'doc.session.stroke');
  for (;;) {
    const s = await cmd(name, 'doc.session.state');
    if (s.live > before && s.uncommitted === 0) return s.live;
    await new Promise(r => setTimeout(r, 20));
  }
}
export const offline = (name, on) => tabs.get(name).context.setOffline(on);
export async function close(name) { await tabs.get(name).context.close(); tabs.delete(name); }
