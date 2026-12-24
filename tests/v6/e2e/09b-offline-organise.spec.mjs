// 09b-offline-organise: the library without a connection. Folders, documents, uploads, names, places, stars, colours
// and the bin change at once, survive a restart and reach Drive once and in order when the connection is back; what
// others changed meanwhile never loses the user's content.
import { test, expect, seedSession, fixtures, ANA, blankPdf } from '../mock/fixtures.mjs';
import { FOLDER } from '../mock/drive.mjs';

// Every step has 15 s at most, so that a failure says which one within seconds.
const STEP = { timeout: 15_000 };
test.use({ serviceWorkers: 'block', viewport: { width: 1280, height: 800 }, actionTimeout: STEP.timeout, navigationTimeout: STEP.timeout });
test.describe.configure({ timeout: 120_000 });

const cmd = (page, name, args) => page.evaluate(([n, a]) => window.__IHN_TEST_API__.cmd(n, a), [name, args]);
const home = page => cmd(page, 'home.state');
const queue = page => cmd(page, 'drive.queue.state');
const session = page => cmd(page, 'doc.session.state');
const card = id => `[data-drive-item-id="${id}"]`;
const named = (mock, name) => [...mock.drive.files.values()].filter(f => f.name === name);
const WAITING = '.document-sync-status';

async function loaded(page) {
  await page.waitForFunction(() => window.__IHN_TEST_API__, null, STEP);
  await expect.poll(async () => { const h = await home(page); return [h.library, h.entries > 0]; }, STEP).toEqual([true, true]);
  await expect.poll(async () => (await home(page)).requests, STEP).toBe(0);
}

/** Home with the small library and reserved ids. */
async function open(page, context, mock) {
  fixtures.library(mock);
  await seedSession(context, mock);
  await page.goto('/?e2e=1');
  await loaded(page);
  await Promise.all([page.waitForResponse(/generateIds/), cmd(page, 'drive.queue.ids')]);
  await page.waitForTimeout(300); // stored
}

async function offline(page, context, mock) {
  mock.offline = true;
  await context.setOffline(true);
  await expect.poll(async () => (await cmd(page, 'shell.state')).offline, STEP).toBe(true);
}
async function online(page, context, mock) {
  mock.offline = false;
  await context.setOffline(false);
  // After `restart` the browser never lost its connection, only Drive did: without the event the app waits for its next probe.
  await page.evaluate(() => window.dispatchEvent(new Event('online')));
  await expect.poll(async () => (await cmd(page, 'shell.state')).offline, STEP).toBe(false);
}
const drained = page => expect.poll(async () => { const q = await queue(page); return [q.rows, q.running]; }, STEP).toEqual([[], false]);

/** A new page of the same browser that starts without Drive. */
async function restart(page, context, mock) {
  await expect.poll(async () => (await queue(page)).unsaved, STEP).toBe(0); // a change is durable once its row is stored
  await page.close();
  await context.setOffline(false); // the app itself comes from this device
  mock.offline = true;
  const next = await context.newPage();
  await next.goto('/?e2e=1');
  await loaded(next);
  await expect.poll(async () => (await cmd(next, 'shell.state')).offline, STEP).toBe(true);
  return next;
}

async function files(page) {
  await page.click('#home-nav [data-home-tab="files"]');
}
async function newFolder(page, button, name) {
  await page.click(button);
  await expect(page.locator('#new-folder-name')).toBeFocused();
  await page.keyboard.type(name);
  await page.keyboard.press('Enter');
  await expect(page.locator('#modal-new-folder')).not.toHaveClass(/visible/);
}
async function menu(page, grid, id, action) {
  // By mouse: a card without a copy on this device is greyed out (aria-disabled), which Playwright's click waits on;
  // its menu works. Centred: the tab bar covers the bottom.
  const more = page.locator(`${grid} ${card(id)} .drive-card-more`);
  await more.evaluate(node => node.scrollIntoView({ block: 'center' }));
  await page.waitForTimeout(150);
  const box = await more.boundingBox();
  await page.mouse.click(box.x + box.width / 2, box.y + box.height / 2);
  await page.locator(`body > .drive-card-dropdown:not(.hidden) button[data-action="${action}"]`).click();
}
async function enter(page, grid, id) {
  await page.locator(`${grid} ${card(id)}`).click();
  await expect.poll(async () => { const h = await home(page); return [h.folder, h.animating]; }, STEP).toEqual([id, false]);
}
async function move(page, grid, id, to) {
  await menu(page, grid, id, 'move');
  await expect(page.locator('#folder-picker-title')).toHaveText('Move file');
  await expect(page.locator('#folder-picker-file-path')).not.toHaveText('Current: loading...');
  for (const name of to) await page.locator('#folder-picker-list .folder-picker-item', { hasText: name }).click();
  await page.click('#folder-picker-confirm');
  await expect(page.locator('#modal-folder-picker')).not.toHaveClass(/visible/);
}
async function bin(page, grid, id) {
  await menu(page, grid, id, 'trash');
  await expect(page.locator('#modal-trash-file')).toHaveClass(/visible/);
  const handle = await page.locator('#trash-slider-handle').boundingBox();
  const slider = await page.locator('#trash-slider').boundingBox();
  await page.mouse.move(handle.x + handle.width / 2, handle.y + handle.height / 2);
  await page.mouse.down();
  await page.mouse.move(slider.x + slider.width / 2, handle.y + 10, { steps: 4 });
  await page.mouse.move(slider.x + slider.width - 2, handle.y + 10, { steps: 4 });
  await page.mouse.up();
  await expect(page.locator('#modal-trash-file')).not.toHaveClass(/visible/);
}
async function draw(page) {
  const canvas = page.locator('canvas.page-canvas[data-page="0"]');
  const box = await canvas.boundingBox();
  const cdp = await page.context().newCDPSession(page);
  const send = (type, x, y, buttons) => cdp.send('Input.dispatchMouseEvent', { type, x: box.x + x, y: box.y + y, button: 'left', buttons, clickCount: 1, pointerType: 'pen', force: 0.5 });
  await send('mousePressed', 120, 150, 1);
  for (let i = 1; i < 8; i++) await send('mouseMoved', 120 + i * 14, 150 + (i % 2) * 7, 1);
  await send('mouseReleased', 218, 157, 0);
}

test('a folder, a document in it, its name, place and star without a connection', async ({ page, context, mock, problems }) => {
  await open(page, context, mock);
  const before = mock.drive.files.size;
  await offline(page, context, mock);
  await files(page);

  // New folder: listed at once, waiting like a document.
  await newFolder(page, '#btn-drive-new-folder', 'Offline trip');
  const folderCard = page.locator('#drive-folders .drive-folder-card', { hasText: 'Offline trip' });
  await expect(folderCard).toBeVisible();
  await expect(folderCard.locator(WAITING)).toHaveText('Saved offline');
  const folder = await folderCard.getAttribute('data-drive-item-id');
  expect(folder).not.toMatch(/^local-/);

  // A document in the folder Drive does not know.
  await enter(page, '#drive-folders', folder);
  await page.click('#btn-folder-view-new-pdf');
  await expect(page.locator('#folder-picker-breadcrumbs .folder-picker-breadcrumb')).toHaveText(['My Drive', 'Offline trip']);
  await page.fill('#folder-picker-name', 'Plan');
  await page.click('#folder-picker-confirm');
  await expect.poll(async () => (await session(page))?.name, STEP).toBe('Plan');
  const doc = (await session(page)).docId;
  await draw(page);
  await expect.poll(async () => { const s = await session(page); return [s.live, s.uncommitted]; }, STEP).toEqual([1, 0]);
  await page.locator('#doc-title').click();
  await page.keyboard.press('Control+a');
  await page.keyboard.type('Route');
  await page.keyboard.press('Enter');
  await page.click('#btn-drive-home svg');
  await expect(page.locator('#drive-home')).toBeVisible();
  const inside = page.locator(`#drive-view-files ${card(doc)}`).first();
  await expect(inside).toContainText('Route');
  await expect(inside.locator(WAITING)).toHaveText('Saved offline');

  // Restart in the middle: everything is still there.
  page = await restart(page, context, mock);
  expect(mock.drive.files.size).toBe(before);
  await expect(page.locator(`#drive-recents ${card(doc)}`)).toContainText('Route');
  await menu(page, '#drive-recents', doc, 'star');
  await expect(page.locator(`#drive-starred ${card(doc)}`)).toBeVisible();
  await files(page);
  await expect(page.locator(`#drive-folders ${card(folder)}`)).toContainText('Offline trip');
  await menu(page, '#drive-folders', folder, 'star');
  await page.click('#home-nav [data-home-tab="home"]');
  await move(page, '#drive-recents', doc, ['Travel']);
  page = await restart(page, context, mock);
  await expect(page.locator(`#drive-starred ${card(doc)}`)).toBeVisible();
  await files(page);
  await enter(page, '#drive-folders', 'lib-folder-travel');
  await expect(page.locator(`#drive-view-files ${card(doc)}`).first()).toContainText('Route');

  await online(page, context, mock);
  await drained(page);
  await expect.poll(() => mock.drive.file(doc)?.name, STEP).toBe('Route.pdf');
  await drained(page);
  await expect.poll(() => [mock.drive.file(doc).parents, mock.drive.accounts.get(ANA).starred.has(doc)], STEP).toEqual([['lib-folder-travel'], true]);
  expect(named(mock, 'Offline trip').map(f => [f.id, f.mimeType])).toEqual([[folder, FOLDER]]);
  expect(mock.drive.accounts.get(ANA).starred.has(folder)).toBe(true);
  expect([...mock.drive.files.values()].filter(f => /Plan|Route/.test(f.name)).length).toBe(1);
  await expect(page.locator(`#drive-home ${WAITING}`)).toHaveCount(0, STEP);
  expect(problems).toEqual([]);
});

test('colour, move, bin, restore and an upload without a connection', async ({ page, context, mock, problems }) => {
  await open(page, context, mock);
  await files(page);
  await enter(page, '#drive-folders', 'lib-folder-school'); // seen once: browsable later
  await page.keyboard.press('Escape');
  await page.reload();
  await loaded(page);
  await offline(page, context, mock);

  await files(page);
  await menu(page, '#drive-folders', 'lib-folder-travel', 'color');
  await page.locator('body > .drive-color-popup [data-color="#f83a22"]').click();
  await move(page, '#drive-folder-files', 'lib-doc-ideas', ['School', 'Maths']);
  await expect(page.locator(`#drive-folder-files ${card('lib-doc-ideas')}`)).toHaveCount(0);
  await page.click('#home-nav [data-home-tab="home"]');
  await bin(page, '#drive-recents', 'lib-doc-journal');
  await expect(page.locator(`#drive-home ${card('lib-doc-journal')}`)).toHaveCount(0);

  await page.click('#btn-drive-bin');
  await expect(page.locator('#drive-bin-list .bin-item-name', { hasText: 'Journal.pdf' })).toBeVisible();
  const row = page.locator('#drive-bin-list .bin-item', { hasText: 'Journal.pdf' });
  await row.locator('.bin-item-more').click();
  await row.locator('button[data-action="restore"]').click();
  await expect(row).toHaveCount(0);
  await page.click('#drive-bin-close');
  await expect(page.locator(`#drive-recents ${card('lib-doc-journal')}`)).toBeVisible();
  await bin(page, '#drive-recents', 'lib-doc-syllabus');

  // A device file for a folder: kept here until Drive takes it.
  await page.click('#btn-drive-new');
  const chooser = page.waitForEvent('filechooser');
  await page.click('#drive-upload-file');
  await (await chooser).setFiles({ name: 'Scan.pdf', mimeType: 'application/pdf', buffer: Buffer.from(blankPdf()) });
  await expect(page.locator('#folder-picker-title')).toHaveText('Upload file');
  await page.locator('#folder-picker-list .folder-picker-item', { hasText: 'Travel' }).click();
  await page.click('#folder-picker-confirm');
  await expect(page.locator('#modal-folder-picker')).not.toHaveClass(/visible/);
  await expect(page.locator('#drive-status')).toHaveText('Saved on this device: Scan.pdf'); // said once it is stored

  page = await restart(page, context, mock);
  await online(page, context, mock);
  await drained(page);
  const d = mock.drive;
  expect(d.file('lib-folder-travel').folderColorRgb).toBe('#f83a22');
  expect(d.file('lib-doc-ideas').parents).toEqual(['lib-folder-maths']);
  expect([d.file('lib-doc-journal').trashed, d.file('lib-doc-syllabus').trashed]).toEqual([false, true]);
  expect(named(mock, 'Scan.pdf').map(f => f.parents)).toEqual([['lib-folder-travel']]);
  expect(Buffer.compare(d.content(named(mock, 'Scan.pdf')[0].id), Buffer.from(blankPdf()))).toBe(0);
  expect(problems).toEqual([]);
});

test('lost answers and a Drive that fails make nothing twice', async ({ page, context, mock, problems }) => {
  await open(page, context, mock);
  await offline(page, context, mock);
  await files(page);
  await newFolder(page, '#btn-drive-new-folder', 'Once');
  const id = await page.locator('#drive-folders .drive-folder-card', { hasText: 'Once' }).getAttribute('data-drive-item-id');
  await menu(page, '#drive-folders', id, 'star');
  mock.inject({ method: 'POST', path: '/drive/v3/files', lost: true, times: 1 });
  const busy = mock.inject({ method: 'PATCH', path: `/drive/v3/files/${id}`, status: 503, times: 2 });
  await online(page, context, mock);
  await expect(page.locator(`#drive-folders ${card(id)} ${WAITING}`)).toHaveText(/Waiting to upload|Saved offline/);
  await drained(page);
  expect(named(mock, 'Once').map(f => f.id)).toEqual([id]);
  expect(busy.hits).toBe(2);
  expect(mock.drive.accounts.get(ANA).starred.has(id)).toBe(true);
  expect(problems).toEqual([]);
});

test('what others changed meanwhile loses nothing', async ({ page, context, mock, problems }) => {
  await open(page, context, mock);
  await files(page);
  await offline(page, context, mock);
  // A folder made in Travel and a document moved there; Travel is deleted elsewhere, Ideas renamed.
  await enter(page, '#drive-folders', 'lib-folder-travel');
  await newFolder(page, '#btn-folder-view-new-folder', 'Hotels');
  await expect(page.locator('.drive-folder-card', { hasText: 'Hotels' }).first()).toBeVisible();
  page = await restart(page, context, mock);
  await files(page);
  await move(page, '#drive-folder-files', 'lib-doc-ideas', ['Travel']);
  await page.click('#home-nav [data-home-tab="home"]');
  await menu(page, '#drive-recents', 'lib-doc-journal', 'star'); // unstar
  mock.drive.files.delete('lib-folder-travel');
  mock.drive.files.delete('lib-doc-journal');
  mock.drive.file('lib-doc-ideas').name = 'Ideas (other device).pdf';
  await online(page, context, mock);
  await drained(page);
  expect(named(mock, 'Hotels').length).toBe(1);
  await files(page);
  await expect(page.locator('#drive-folders .drive-folder-card', { hasText: 'Hotels' })).toBeVisible();
  await expect(page.locator('#drive-folder-files .drive-card', { hasText: 'Ideas (other device)' })).toBeVisible(STEP);
  await expect(page.locator('#drive-status')).toContainText(/not moved|saved in My Drive|no longer in Drive/);
  await expect(page.locator(`#drive-home ${card('lib-doc-journal')}`)).toHaveCount(0, STEP);
  expect(problems).toEqual([]);
});

test('previews seen once are there after a restart without a connection', async ({ page, context, mock, problems }) => {
  await open(page, context, mock);
  const loadedIds = p => p.locator('#drive-recents .drive-card').evaluateAll(cards => cards
    .filter(c => { const i = c.querySelector('.drive-card-preview.is-loaded img'); return i && i.complete && i.naturalWidth > 0; })
    .map(c => c.dataset.driveItemId || c.closest('[data-drive-item-id]')?.dataset.driveItemId).sort());
  await expect.poll(async () => (await loadedIds(page)).length, STEP).toBe(5);
  const before = await loadedIds(page);
  await page.waitForTimeout(500); // stored
  page = await restart(page, context, mock);
  await expect.poll(() => loadedIds(page), STEP).toEqual(before);
  expect(problems).toEqual([]);
});

test('two tabs without a connection send everything once', async ({ page, context, mock, problems }) => {
  await open(page, context, mock);
  const other = await context.newPage();
  await other.goto('/?e2e=1');
  await loaded(other);
  await offline(page, context, mock);
  await expect.poll(async () => (await cmd(other, 'shell.state')).offline, STEP).toBe(true);
  for (const [tab, name] of [[page, 'From A'], [other, 'From B']]) {
    await tab.bringToFront();
    await files(tab);
    await newFolder(tab, '#btn-drive-new-folder', name);
    await expect(tab.locator('#drive-folders .drive-folder-card', { hasText: name })).toBeVisible();
  }
  await online(page, context, mock);
  await drained(page);
  await drained(other);
  expect([named(mock, 'From A').length, named(mock, 'From B').length]).toEqual([1, 1]);
  expect(problems).toEqual([]);
});
