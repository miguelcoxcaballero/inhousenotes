// 02-home (TESTING §2): tabs, open folder (the zoom runs and ends), breadcrumbs, back / Escape, search (250 ms
// debounce, one refresh), pull-to-refresh issues one list refresh, offline → cached lists + offline status, sync
// badges from seeded `docs` flags, and the sync folder / `ihn6Kind` files never listed.
import { test, expect, seedSession, fixtures, ANA } from '../mock/fixtures.mjs';
import { FOLDER } from '../mock/drive.mjs';

test.use({ serviceWorkers: 'block' });

const cmd = (page, name, args) => page.evaluate(([n, a]) => window.__IHN_TEST_API__.cmd(n, a), [name, args]);
const state = page => cmd(page, 'home.state');
const ids = (page, selector) => page.locator(selector).evaluateAll(nodes => nodes.map(node => node.dataset.driveItemId));
const names = (page, selector) => page.locator(`${selector} .drive-card-title`).evaluateAll(nodes => nodes.map(node => node.getAttribute('title')));
// List requests (not the enumeration, the probe or `about`).
const lists = mock => mock.calls.filter(call => call.host === 'www.googleapis.com' && call.path === '/drive/v3/files' && /[?&]orderBy=/.test(call.url));
const q = call => new URL(call.url).searchParams.get('q');

/** Sync files as SYNC §6 creates them: the folder, a relay file inside it, and one that escaped into My Drive. */
function addSyncFiles(mock) {
  const d = mock.drive, at = '2026-10-29T08:00:00.000Z';
  const folder = d.addFile({ id: 'sync-folder', name: 'Inhouse Notes sync', mimeType: FOLDER, owner: ANA, appProperties: { ihn6Kind: 'folder' }, modifiedTime: at });
  d.addFile({ id: 'sync-relay', name: 'Ideas relay.pdf', owner: ANA, parents: [folder.id], appProperties: { ihn6Kind: 'relay' }, data: Buffer.from('%PDF-1.4\n'), starred: true, modifiedTime: at });
  d.addFile({ id: 'sync-stray', name: 'Ideas stray.pdf', owner: ANA, appProperties: { ihn6Kind: 'asset' }, data: Buffer.from('%PDF-1.4\n'), modifiedTime: at });
}

async function open(page, context, mock, { seed = fixtures.library, url = '/?e2e=1' } = {}) {
  seed(mock);
  await seedSession(context, mock);
  await page.goto(url);
  await page.waitForFunction(() => window.__IHN_TEST_API__);
  expect(await page.evaluate(() => window.__IHN_TEST_API__.ready())).toBe(true);
  await expect(page.locator('#drive-home')).toBeVisible();
  await expect(page.locator('#drive-recents .drive-card').first()).toBeVisible();
  await expect.poll(async () => (await state(page)).requests).toBe(0);
}

test('tabs, folder zoom, breadcrumbs, back and Escape', async ({ page, context, mock, problems }) => {
  await open(page, context, mock, { seed: m => { fixtures.library(m); addSyncFiles(m); } });

  // Home: recents (PDFs by date), starred and shared previews; no sync file anywhere.
  expect(await names(page, '#drive-recents')).toEqual(['Shared plan.pdf', 'Syllabus.pdf', 'Algebra notes.pdf', 'Journal.pdf', 'Ideas.pdf']);
  expect(await ids(page, '#drive-starred [data-drive-item-id]')).toEqual(['lib-doc-journal']);
  expect((await ids(page, '#drive-shared [data-drive-item-id]')).sort()).toEqual(['lib-doc-shared', 'lib-folder-shared']);
  expect(await page.locator('#drive-home').getAttribute('data-home-tab')).toBe('home');
  // Thumbnails are fetched once, kept on this device and shown from a blob URL.
  await expect(page.locator('#drive-recents .drive-card-preview.is-loaded img[src^="blob:"]')).toHaveCount(5);

  // Tabs.
  for (const tab of ['starred', 'shared', 'files', 'home']) {
    await page.click(`#home-nav [data-home-tab="${tab}"]`);
    expect(await page.locator('#drive-home').getAttribute('data-home-tab')).toBe(tab);
    await expect(page.locator(`#home-nav [data-home-tab="${tab}"]`)).toHaveClass(/is-active/);
    expect(await page.evaluate(() => sessionStorage.getItem('ihn-home-tab'))).toBe(tab);
  }
  await page.click('#home-nav [data-home-tab="files"]');
  expect(await ids(page, '#drive-folders [data-drive-item-id]')).toEqual(['lib-folder-school', 'lib-folder-travel']);
  expect(await ids(page, '#drive-folder-files [data-drive-item-id]')).toEqual(['lib-doc-journal', 'lib-doc-ideas']);

  // Open a folder: the zoom animation runs and ends, the folder view lists its contents.
  await page.locator('#drive-folders [data-drive-item-id="lib-folder-school"]').click();
  expect((await state(page)).stack).toEqual(['My Drive', 'School']);
  await expect.poll(async () => (await state(page)).animating).toBe(false);
  await expect(page.locator('#drive-folder-view')).toBeVisible();
  await expect.poll(() => ids(page, '#drive-view-folders [data-drive-item-id]')).toEqual(['lib-folder-maths']);
  await expect.poll(() => ids(page, '#drive-view-files [data-drive-item-id]')).toEqual(['lib-doc-syllabus']);
  expect((await state(page)).viewOpen).toBe(true);

  // Deeper, then the breadcrumbs.
  await page.locator('#drive-view-folders [data-drive-item-id="lib-folder-maths"]').click();
  await expect.poll(async () => (await state(page)).animating).toBe(false);
  await expect.poll(() => ids(page, '#drive-view-files [data-drive-item-id]')).toEqual(['lib-doc-algebra']);
  expect((await state(page)).stack).toEqual(['My Drive', 'School', 'Maths']);
  expect((await page.locator('#drive-breadcrumbs').innerText()).replace(/\s+/g, ' ')).toMatch(/My Drive.*School.*Maths/);

  // Escape goes up one folder; Back leaves the view.
  await page.keyboard.press('Escape');
  await expect.poll(async () => (await state(page)).stack).toEqual(['My Drive', 'School']);
  await expect.poll(async () => (await state(page)).animating).toBe(false);
  await expect.poll(() => ids(page, '#drive-view-files [data-drive-item-id]')).toEqual(['lib-doc-syllabus']);
  await page.click('#btn-folder-view-back');
  await expect.poll(async () => (await state(page)).stack).toEqual(['My Drive']);
  await expect.poll(async () => { const s = await state(page); return s.viewOpen || s.animating; }).toBe(false);
  await expect(page.locator('#drive-folder-view')).toBeHidden();

  // A breadcrumb jumps straight back to My Drive from two levels down.
  await page.locator('#drive-folders [data-drive-item-id="lib-folder-school"]').click();
  await expect.poll(async () => (await state(page)).animating).toBe(false);
  await page.locator('#drive-view-folders [data-drive-item-id="lib-folder-maths"]').click();
  await expect.poll(async () => (await state(page)).animating).toBe(false);
  await page.locator('#drive-breadcrumbs button, #drive-breadcrumbs [data-crumb-index]').first().click();
  await expect.poll(async () => (await state(page)).stack).toEqual(['My Drive']);
  await expect.poll(async () => { const s = await state(page); return s.viewOpen || s.animating; }).toBe(false);

  // The sync folder and every `ihn6Kind` file stayed out of every list and out of the catalogue.
  const all = await ids(page, '#drive-home [data-drive-item-id]');
  expect(all.filter(id => id.startsWith('sync-'))).toEqual([]);
  expect((await cmd(page, 'home.folder', 'root')).filter(id => id.startsWith('sync-'))).toEqual([]);
  expect(problems).toEqual([]);
});

test('search waits 250 ms and lists once; sync files never match', async ({ page, context, mock, problems }) => {
  await open(page, context, mock, { seed: m => { fixtures.library(m); addSyncFiles(m); } });
  await expect.poll(async () => (await cmd(page, 'drive.home.state')).crawling).toBe(false);
  const before = lists(mock).length;
  await page.locator('#drive-search').pressSequentially('Idea', { delay: 30 });
  expect(lists(mock).length).toBe(before);   // nothing while typing
  await expect.poll(() => lists(mock).length).toBeGreaterThan(before);
  await expect.poll(async () => (await state(page)).requests).toBe(0);
  const sent = lists(mock).slice(before);
  // One refresh: every list at most once, each with the whole term (starred has no name filter in 5.18.0).
  const searched = sent.filter(call => /name contains/.test(q(call)));
  expect(searched.length).toBeGreaterThan(0);
  expect(new Set(sent.map(call => call.url)).size).toBe(sent.length);
  for (const call of searched) expect(q(call)).toContain("name contains 'Idea'");
  expect((await state(page)).search).toBe('Idea');
  expect(await names(page, '#drive-recents')).toEqual(['Ideas.pdf']);
  await page.click('#home-nav [data-home-tab="files"]');
  expect(await ids(page, '#drive-folder-files [data-drive-item-id]')).toEqual(['lib-doc-ideas']);
  expect(await ids(page, '#drive-folders [data-drive-item-id]')).toEqual([]);

  // No results.
  const mark = lists(mock).length;
  await page.locator('#drive-search').fill('zzzz');
  await expect.poll(() => lists(mock).length).toBeGreaterThan(mark);
  await expect.poll(async () => (await state(page)).requests).toBe(0);
  await expect.poll(() => ids(page, '#drive-folder-files [data-drive-item-id]')).toEqual([]);
  await expect(page.locator('#drive-folder-empty')).toBeVisible();
  expect(problems).toEqual([]);
});

test.describe('touch', () => {
  test.use({ hasTouch: true, viewport: { width: 360, height: 800 } });

  for (const cached of [false, true]) {
    test(`signed-in Home paints ${cached ? 'local files before Drive' : 'recent files'} while the editor download is held`, async ({ page, context, mock, problems }) => {
      if (cached) {
        await open(page, context, mock);
        await expect.poll(async () => (await cmd(page, 'drive.home.state')).crawling).toBe(false);
        await expect.poll(async () => (await state(page)).entries).toBeGreaterThanOrEqual(9);
      } else {
        fixtures.library(mock);
        await seedSession(context, mock);
      }
      const requests = [];
      let release;
      const pending = new Promise(resolve => { release = resolve; });
      if (cached) {
        // A returning user must see the stored cards without either response.
        await page.route('https://www.googleapis.com/drive/v3/files*', async route => {
          await pending;
          await route.fallback();
        });
      }
      await page.route('**/wasm/ihn-2.wasm*', async route => {
        const type = route.request().resourceType();
        requests.push(type);
        // A synchronous XHR must be allowed through so it can fail the
        // assertion instead of deadlocking the browser's main thread.
        if (type === 'fetch') await pending;
        await route.continue();
      });
      try {
        await page.goto('/');
        await expect(page.locator('#drive-recents .drive-card').first()).toBeVisible();
        if (cached) await expect(page.locator('#drive-recents [data-drive-item-id="lib-doc-ideas"]')).toBeVisible();
        expect(requests).toEqual(['fetch']);
        expect(await page.evaluate(() => performance.getEntriesByName('ihn-wasm2-ready').length)).toBe(0);
      } finally {
        release();
      }
      await page.waitForFunction(() => performance.getEntriesByName('ihn-wasm2-ready').length);
      expect(problems).toEqual([]);
    });
  }

  test('pull-to-refresh lists once', async ({ page, context, mock, problems }) => {
    await open(page, context, mock);
    await expect.poll(async () => (await cmd(page, 'drive.home.state')).crawling).toBe(false);
    const cdp = await context.newCDPSession(page);
    const touch = (type, y) => cdp.send('Input.dispatchTouchEvent', { type, touchPoints: type === 'touchEnd' ? [] : [{ x: 180, y }] });
    const home = page.locator('#drive-home');

    // A short pull shows the indicator and springs back without a request.
    const before = lists(mock).length;
    await touch('touchStart', 300);
    for (const y of [312, 330, 350]) await touch('touchMove', y);
    await expect(home).toHaveClass(/home-is-pulling/);
    expect(await page.locator('#home-pull-refresh').getAttribute('aria-label')).toBe('Pull to refresh');
    await touch('touchEnd');
    await expect(home).not.toHaveClass(/home-is-pulling/);
    expect(lists(mock).length).toBe(before);

    // Past the threshold (96 px): one refresh.
    await touch('touchStart', 300);
    for (const y of [312, 340, 380, 420]) await touch('touchMove', y);
    expect(await page.locator('#home-pull-refresh').getAttribute('aria-label')).toBe('Release to refresh');
    await touch('touchEnd');
    await expect.poll(() => lists(mock).length).toBeGreaterThan(before);
    await expect.poll(async () => (await state(page)).requests).toBe(0);
    await expect(home).not.toHaveClass(/home-is-refreshing/);
    const sent = lists(mock).slice(before);
    expect(new Set(sent.map(call => call.url)).size).toBe(sent.length);
    expect(sent.filter(call => /mimeType='application\/pdf' and trashed=false$/.test(q(call)) && !/in parents/.test(q(call)))).toHaveLength(1);
    expect(problems).toEqual([]);
  });
});

test('offline: cached lists, the offline line and badges from the docs flags', async ({ page, context, mock, problems }) => {
  await open(page, context, mock);
  await expect.poll(async () => (await cmd(page, 'drive.home.state')).crawling).toBe(false);
  await expect.poll(async () => (await state(page)).entries).toBeGreaterThanOrEqual(9);
  // The documents as the document and sync units leave them: one with unsent changes, one only opened.
  await cmd(page, 'home.seed_docs', [
    { id: 'lib-doc-ideas', created: true, relayPending: true, chunks: true, lastOpenedAt: 2 },
    { id: 'lib-doc-journal', created: true, chunks: true, lastOpenedAt: 1 }
  ]);
  const badge = id => page.locator(`#drive-recents [data-drive-item-id="${id}"] .document-sync-status`);
  await expect(badge('lib-doc-ideas')).toHaveText('Waiting to upload');
  await expect(badge('lib-doc-journal')).toHaveCount(0);
  await cmd(page, 'home.sync', { phase: 'uploading', id: 'lib-doc-ideas' });
  await expect(badge('lib-doc-ideas')).toHaveText('Uploading…');
  await cmd(page, 'home.sync', { phase: 'idle', id: '', errors: [{ id: 'lib-doc-ideas', code: '500', message: 'Drive API error 500: backend', phase: 'uploading' }] });
  await expect(badge('lib-doc-ideas')).toHaveText('Retry upload');
  await cmd(page, 'home.sync', { errors: [] });
  await expect(badge('lib-doc-ideas')).toHaveText('Waiting to upload');

  // The network goes away: the same lists from this device, the offline line, `Saved offline`.
  const shown = await names(page, '#drive-recents');
  mock.offline = true;
  await context.setOffline(true);
  await expect.poll(async () => (await cmd(page, 'shell.state')).offline).toBe(true);
  await expect(page.locator('#drive-status')).toHaveText('Offline · changes stay on this device', { useInnerText: false });
  await expect(badge('lib-doc-ideas')).toHaveText('Saved offline');
  expect((await names(page, '#drive-recents')).sort()).toEqual([...shown].sort());
  await expect(page.locator('#drive-recents [data-drive-item-id="lib-doc-journal"]')).toHaveAttribute('data-offline-available', 'true');
  await expect(page.locator('#drive-recents [data-drive-item-id="lib-doc-syllabus"]')).toHaveAttribute('aria-disabled', 'true');

  // Folders never opened online are browsable (the enumeration filled the catalogue).
  await page.click('#home-nav [data-home-tab="files"]');
  await page.locator('#drive-folders [data-drive-item-id="lib-folder-travel"]').click();
  await expect.poll(async () => (await state(page)).animating).toBe(false);
  expect((await state(page)).stack).toEqual(['My Drive', 'Travel']);
  await page.keyboard.press('Escape');
  await expect.poll(async () => (await state(page)).stack).toEqual(['My Drive']);

  // A reload offline starts from the cache.
  await context.setOffline(false);   // the page itself must load; Drive stays unreachable through the mock
  await page.reload();
  await page.waitForFunction(() => window.__IHN_TEST_API__);
  await page.evaluate(() => window.__IHN_TEST_API__.ready());
  // The Files tab is remembered for this browser tab; the lists come from this device.
  expect(await page.locator('#drive-home').getAttribute('data-home-tab')).toBe('files');
  await expect(page.locator('#drive-folder-files .drive-card').first()).toBeVisible();
  expect(await ids(page, '#drive-folders [data-drive-item-id]')).toEqual(['lib-folder-school', 'lib-folder-travel']);
  expect((await names(page, '#drive-recents')).sort()).toEqual([...shown].sort());
  await expect.poll(async () => (await cmd(page, 'shell.state')).offline).toBe(true);
  await expect(page.locator('#drive-folder-files [data-drive-item-id="lib-doc-ideas"] .document-sync-status')).toHaveText('Saved offline');
  expect(problems).toEqual([]);
});

for (const viewport of [{ width: 390, height: 824 }, { width: 1060, height: 670 }]) {
  test(`folder timeline keeps the parent, turns the lid and covers the viewport without overshoot at ${viewport.width}px`,
    async ({ page, context, mock, problems }) => checkFolderTimeline(page, context, mock, problems, viewport));
}

async function pauseFolderEffects(page) {
  // Pause only the scene's Web Animations. Seek the actual effects to inspect the
  // motion without depending on how many frames the CI machine can present.
  await page.evaluate(() => {
    const animate = Element.prototype.animate;
    Element.prototype.animate = function (...args) {
      const animation = animate.apply(this, args);
      if (this.closest('.drive-folder-transition')) animation.pause();
      return animation;
    };
  });
}

async function checkFolderTimeline(page, context, mock, problems, viewport) {
  await page.setViewportSize(viewport);
  await open(page, context, mock);
  await page.click('#home-nav [data-home-tab="files"]');
  await expect(page.locator('#drive-recents .drive-card-preview.is-loaded img')).toHaveCount(5);
  await pauseFolderEffects(page);
  const scene = page.locator('.drive-folder-transition');
  async function check(backwards, parent = '') {
    await expect(scene.locator('.drive-folder-contents > .drive-folder-view')).toHaveCount(1);
    if (parent) await expect(scene.locator('.drive-folder-transition-backdrop h2')).toHaveText(parent);
    if (!backwards) {
      // The decoded Recents image has to be present while the cover is still moving.
      await expect(scene.locator('.drive-folder-contents .drive-card-preview.is-loaded img')).toHaveCount(1);
    }
    const result = await scene.evaluate((layer, back) => {
      const ghost = layer.querySelector('.drive-folder-ghost');
      const surface = ghost.querySelector(':scope > .drive-folder-contents');
      const cover = ghost.querySelector(':scope > .drive-folder-cover');
      const paper = ghost.querySelector(':scope > .drive-folder-sheets');
      const content = surface.firstElementChild;
      const shade = surface.querySelector(':scope > .drive-folder-shade');
      const effects = [ghost, cover, paper, surface, shade].map(el => el.getAnimations()[0]);
      const duration = effects[0].effect.getTiming().duration;
      const all = layer.getAnimations({subtree:true});
      const seek = t => { for (const a of all) a.currentTime = a.effect.getTiming().duration * t; };
      const widths = [], corners = [];
      const seekOpen = t => seek(back ? 1 - t : t);
      for (let i = 0; i <= 20; i++) {
        seek((back ? 20-i : i) / 20);
        const {left, top, width} = ghost.getBoundingClientRect();
        widths.push(width);
        corners.push({left, top});
      }
      const box = layer.getBoundingClientRect(), end = content.getBoundingClientRect();
      const alignment = ['left', 'top', 'right', 'bottom'].map(k => Math.abs(box[k] - end[k]));
      const tint = getComputedStyle(surface).getPropertyValue('--contents-bg').trim();
      const inside = getComputedStyle(content).getPropertyValue('--folder-color').trim();
      // Neither axis may reverse. At half-time the lid must have cleared the
      // first column with the live cards already readable underneath it.
      const straight = ['left','top'].every(k => corners.every((p,i) => !i ||
        (p[k] - corners[i-1][k]) * Math.sign(corners.at(-1)[k] - corners[0][k]) >= -0.02));
      const shadow = t => {
        seekOpen(t);
        const board = ghost.getBoundingClientRect();
        return [(shade.getBoundingClientRect().left - board.left) / board.width, +getComputedStyle(shade).opacity];
      };
      const [edge1, cast] = shadow(.26), [edge2] = shadow(.37), [, gone] = shadow(.65);
      seekOpen(.5);
      const clear = cover.getBoundingClientRect().right <= content.getBoundingClientRect().left + 1 &&
        +getComputedStyle(surface).opacity === 1;
      seek(back ? 0.63 : 0.32);
      const hinge = new DOMMatrix(getComputedStyle(cover).transform);
      const revealed = +getComputedStyle(surface).opacity;
      const paperOpacity = +getComputedStyle(paper).opacity;
      return { aligned: Math.max(...alignment), straight, clear, shadowMoves: edge2 < edge1 && cast > 0 && gone === 0,
        sameTint: !!inside && tint === inside,
        balanced: effects.every(a => a.effect.getTiming().duration === duration),
        monotonic: widths.every((w, i) => !i || w >= widths[i-1]),
        turning: Math.abs(hinge.m13), revealed, paperOpacity };
    }, backwards);
    expect(result).toMatchObject({ straight: true, clear: true, shadowMoves: true, sameTint: true, balanced: true, monotonic: true, paperOpacity: 0 });
    expect(result.aligned).toBeLessThan(1);
    expect(result.turning).toBeGreaterThan(0.35);
    expect(result.revealed).toBeGreaterThan(0);
    await scene.evaluate(layer => layer.getAnimations({subtree:true}).forEach(a => a.finish()));
    await expect(scene).toHaveCount(0);
  }
  await page.locator('#drive-folders [data-drive-item-id="lib-folder-school"]').click();
  await check(false);
  await page.locator('#drive-view-folders [data-drive-item-id="lib-folder-maths"]').click();
  await check(false, 'School');
  await page.keyboard.press('Escape');
  await check(true);
  await page.click('#btn-folder-view-back');
  await check(true);
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await page.locator('#drive-folders [data-drive-item-id="lib-folder-school"]').click();
  await expect(page.locator('#drive-folder-view')).toBeVisible();
  await expect(scene).toHaveCount(0);
  expect(problems).toEqual([]);
}

test('large directory formats visible dates only and preserves card targets across batches', async ({ page, context, mock, problems }) => {
  test.setTimeout(60_000);
  await page.setViewportSize({ width: 390, height: 824 });
  // 260 documents cross the 256-child path boundary. All have a usable PDF.
  const count = 259;
  await open(page, context, mock, { seed: m => {
    fixtures.library(m);
    const data = m.drive.content('lib-doc-syllabus');
    for (let i = 0; i < count; i++) {
      m.drive.addFile({ id: 'bulk-' + String(i).padStart(3, '0'), name: 'Lesson ' + i + '.pdf', owner: ANA,
        data, parents: ['lib-folder-school'], modifiedTime: '2026-10-19T08:00:00.000Z' });
    }
  } });
  await page.click('#home-nav [data-home-tab="files"]');
  const folder = page.locator('#drive-folders [data-drive-item-id="lib-folder-school"]');
  const cards = page.locator('#drive-view-files [data-drive-item-id]');
  await folder.click();
  await expect(cards).toHaveCount(count + 1);
  await expect.poll(async () => (await state(page)).animating).toBe(false);
  const pages = () => lists(mock).map(call => new URL(call.url).searchParams)
    .filter(params => params.get('q').includes('lib-folder-school') && params.has('pageToken'))
    .map(params => params.get('pageToken'));
  await expect.poll(pages).toEqual(['page-100', 'page-200']);
  await expect.poll(async () => (await state(page)).requests).toBe(0);
  await page.click('#btn-folder-view-back');
  await expect.poll(async () => (await state(page)).animating).toBe(false);
  // A repeated page token must not spin or replace the full cached listing with 100 items.
  const broken = mock.inject({ query: /[&?]pageToken=page-100/, status: 200, body: { files: [], nextPageToken: 'page-100' } });
  await page.evaluate(() => {
    window.dateCalls = 0;
    const fn = Date.prototype.toLocaleDateString;
    Date.prototype.toLocaleDateString = function (...args) { window.dateCalls++; return fn.apply(this, args); };
  });
  await folder.click();
  await expect.poll(async () => (await state(page)).animating).toBe(false);
  await expect(cards).toHaveCount(count + 1);
  await expect.poll(() => broken.hits).toBe(1);
  await expect.poll(async () => (await state(page)).requests).toBe(0);
  expect(pages()).toEqual(['page-100', 'page-200', 'page-100']);
  expect(await page.evaluate(() => window.dateCalls)).toBeLessThan(count);
  const expected = ['lib-doc-syllabus', ...Array.from({ length: count }, (_, i) => 'bulk-' + String(i).padStart(3, '0'))];
  expect(await ids(page, '#drive-view-files [data-drive-item-id]')).toEqual(expected);
  for (const index of [3, 4, count]) {
    const card = cards.nth(index);
    await card.scrollIntoViewIfNeeded();
    await expect(card.locator('.drive-card-sub')).toHaveText(/Edited/);
    await expect(card.locator('.drive-card-title')).toHaveAttribute('title', 'Lesson ' + (index - 1) + '.pdf');
  }
  await cards.last().locator('.drive-card-more').click();
  await page.locator('body > .drive-card-dropdown:not(.hidden) [data-action="star"]').click();
  await expect.poll(() => mock.drive.accounts.get(ANA).starred.has(expected.at(-1))).toBe(true);
  await cards.last().click();
  await expect.poll(async () => (await cmd(page, 'doc.session.state')).docId, { timeout: 15_000 }).toBe(expected.at(-1));
  expect(problems).toEqual([]);
});

test('folder zoom fills the first screen and returns to a scrolled child without a jump', async ({ page, context, mock, problems }) => {
  await page.setViewportSize({ width: 1060, height: 900 });
  await open(page, context, mock, { seed: m => {
    fixtures.library(m);
    for (let i = 0; i < 80; i++) {
      m.drive.addFile({ id: 'group-' + i, name: 'Group ' + String(i).padStart(2, '0'),
        owner: ANA, mimeType: FOLDER, parents: ['lib-folder-school'] });
    }
  } });
  await page.click('#home-nav [data-home-tab="files"]');
  const folder = page.locator('#drive-folders [data-drive-item-id="lib-folder-school"]');
  const grid = page.locator('#drive-view-folders');
  const scroll = page.locator('#drive-folder-view-scroll');
  const child = grid.locator('[data-drive-item-id="group-63"]');
  const settled = () => expect.poll(async () => (await state(page)).animating).toBe(false);
  await folder.click();
  await settled();
  await expect(grid.locator('[data-drive-item-id]')).toHaveCount(81);
  await page.click('#btn-folder-view-back');
  await settled();
  await pauseFolderEffects(page);
  const scene = page.locator('.drive-folder-transition');
  await grid.evaluate(el => {
    const observer = new MutationObserver(() => {
      if (!el.querySelector('.drive-folder-art')) return;
      window.firstMount = el.childElementCount;
      observer.disconnect();
    });
    observer.observe(el, {childList:true});
  });
  const finish = async () => {
    await scene.evaluate(layer => layer.getAnimations({subtree:true}).forEach(a => a.finish()));
    await settled();
  };
  await folder.click();
  await expect(scene.locator('#drive-view-folders .drive-folder-art').first()).toBeAttached();
  const coverage = await scroll.evaluate(el => {
    const layer = el.closest('.drive-folder-transition');
    for (const a of layer.getAnimations({subtree:true})) a.currentTime = a.effect.getTiming().duration * 0.9;
    const bottom = el.getBoundingClientRect().bottom;
    const cards = [...el.querySelectorAll('.drive-folder-card')];
    const visible = cards.filter(c => {
      const r = c.getBoundingClientRect();
      return r.height > 0 && r.top < bottom;
    });
    return { count:visible.length, bottomGap:bottom-visible.at(-1).getBoundingClientRect().bottom, empty:visible.some(c => !c.querySelector('.drive-folder-art')),
      lazy:cards.at(-1).classList.contains('drive-card-deferred') };
  });
  expect(coverage.count).toBeGreaterThan(8);
  expect(coverage.bottomGap).toBeLessThan(42);
  expect(await page.evaluate(() => window.firstMount)).toBeLessThan(40);
  expect(coverage).toMatchObject({empty:false, lazy:true});
  await finish();
  await expect(grid.locator('[data-drive-item-id]')).toHaveCount(81);
  await child.evaluate(el => el.scrollIntoView({block:'center', behavior:'instant'}));
  await expect(child.locator('.drive-folder-art')).toBeVisible();
  const before = await scroll.evaluate(el => el.scrollTop);
  expect(before).toBeGreaterThan(100);
  await child.click();
  await expect(scene.locator('#drive-folder-view-title')).toHaveText('Group 63');
  await finish();
  await page.click('#btn-folder-view-back');
  await expect(child.locator('.drive-folder-art')).toBeAttached();
  await finish();
  await expect(child).toBeInViewport();
  expect(Math.abs(await scroll.evaluate(el => el.scrollTop) - before)).toBeLessThan(2);
  expect(problems).toEqual([]);
});

test('Back during a folder zoom reverses the same lid and contents without jumping', async ({ page, context, mock, problems }) => {
  await open(page, context, mock);
  await page.click('#home-nav [data-home-tab="files"]');
  const school = page.locator('#drive-folders [data-drive-item-id="lib-folder-school"]');
  const maths = page.locator('#drive-view-folders [data-drive-item-id="lib-folder-maths"]');
  const scene = page.locator('.drive-folder-transition');
  await pauseFolderEffects(page);
  const interrupt = async (card, parent, fraction) => {
    await card.click();
    await expect(scene.locator('#drive-folder-view')).toBeAttached();
    const result = await scene.evaluate((layer, fraction) => {
      const ghost = layer.querySelector('.drive-folder-ghost');
      const lid = ghost.querySelector(':scope > .drive-folder-cover');
      const animations = layer.getAnimations({subtree:true}).filter(a => a.effect.getTiming().fill === 'both');
      for (const a of animations) a.currentTime = a.effect.getTiming().duration * fraction;
      const sample = () => [ghost, lid].map(node => getComputedStyle(node).transform);
      const before = sample();
      document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
      const after = sample();
      return { same: ghost.isConnected && layer.isConnected, before, after };
    }, fraction);
    expect(result.same).toBe(true);
    expect(result.after).toEqual(result.before);
    await expect(scene).toHaveCount(0, {timeout: 2000});
    expect((await state(page)).stack).toEqual(parent);
    await expect(card).toBeVisible();
    await expect(card.locator('.drive-folder-art')).toBeVisible();
    expect(await page.locator('#drive-folder-view').count()).toBe(1);
  };
  await interrupt(school, ['My Drive'], 0);
  await interrupt(school, ['My Drive'], 0.32);
  await school.click();
  await expect(scene.locator('#drive-folder-view')).toBeAttached();
  await scene.evaluate(layer => layer.getAnimations({subtree:true}).forEach(a => a.finish()));
  await expect(scene).toHaveCount(0);
  await expect(maths).toBeVisible();
  await interrupt(maths, ['My Drive', 'School'], 0.7);
  await expect(page.locator('#drive-folder-view-title')).toHaveText('School');
  await expect(page.locator('#drive-view-files [data-drive-item-id="lib-doc-syllabus"]')).toBeVisible();
  expect(problems).toEqual([]);
});


test('a cold folder shows the first Drive results under the moving lid', async ({ page, context, mock, problems }) => {
  await page.setViewportSize({ width: 390, height: 824 });
  await open(page, context, mock);
  await page.click('#home-nav [data-home-tab="files"]');
  await pauseFolderEffects(page);
  // A second device adds these after the local library has been scanned.
  const parent = 'lib-folder-travel';
  expect(await cmd(page, 'home.folder', parent)).toEqual([]);
  const data = mock.drive.content('lib-doc-syllabus');
  for (let i = 0; i < 32; i++) {
    mock.drive.addFile({ id: 'travel-' + i, name: 'Ticket ' + i + '.pdf', owner: ANA, data, parents: [parent] });
  }
  const requests = () => lists(mock).filter(call => q(call).includes(parent)).length;
  await page.locator('#drive-folders [data-drive-item-id="lib-folder-travel"]').click();
  const scene = page.locator('.drive-folder-transition');
  await expect(scene.locator('#drive-folder-view-title')).toHaveText('Travel');
  await expect.poll(requests, {timeout: 3000}).toBe(2);
  const grid = scene.locator('#drive-view-files');
  await expect(grid.locator('.drive-card-title').first()).toHaveText(/Ticket/);
  await expect(grid.locator('.drive-card-deferred').first()).toBeAttached();
  expect((await state(page)).animating).toBe(true);
  await scene.evaluate(layer => layer.getAnimations({subtree:true}).forEach(a => a.finish()));
  await expect(scene).toHaveCount(0);
  await expect(page.locator('#drive-view-files [data-drive-item-id]')).toHaveCount(32);
  await expect.poll(async () => (await state(page)).requests).toBe(0);
  expect(requests()).toBe(2);
  expect(problems).toEqual([]);
});

test('Back on a cold opening ignores the late listing from Drive', async ({ page, context, mock, problems }) => {
  await open(page, context, mock);
  await page.click('#home-nav [data-home-tab="files"]');
  await pauseFolderEffects(page);
  mock.drive.addFile({ id: 'late', name: 'Late.pdf', owner: ANA, data: mock.drive.content('lib-doc-syllabus'),
    parents: ['lib-folder-travel'] });
  mock.inject({ query: /lib-folder-travel/, hold: true, times: 2 });
  await page.locator('#drive-folders [data-drive-item-id="lib-folder-travel"]').click();
  await expect.poll(() => mock.held.length).toBe(2);
  await page.keyboard.press('Escape');
  await expect(page.locator('.drive-folder-transition')).toHaveCount(0);
  mock.release();
  await expect.poll(async () => (await state(page)).requests).toBe(0);
  expect((await state(page)).stack).toEqual(['My Drive']);
  expect(await ids(page, '#drive-folder-files [data-drive-item-id]')).toEqual(['lib-doc-journal', 'lib-doc-ideas']);
  await expect(page.locator('#drive-folder-view')).toBeHidden();
  expect(problems).toEqual([]);
});

test('a remote rename moves a folder to the front without replacing its neighbours', async ({ page, context, mock, problems }) => {
  await open(page, context, mock);
  await page.click('#home-nav [data-home-tab="files"]');
  const selector = '#drive-folders [data-drive-item-id]';
  const school = 'lib-folder-school', travel = 'lib-folder-travel';
  expect(await ids(page, selector)).toEqual([school, travel]);
  await page.locator(selector).first().evaluate(el => { window.savedSchool = el; });
  const changed = mock.drive.file(travel);
  changed.name = 'Art';
  changed.modifiedTime = Date.now();
  await cmd(page, 'home.refresh_quiet');
  await expect.poll(() => ids(page, selector)).toEqual([travel, school]);
  await expect.poll(async () => (await state(page)).requests).toBe(0);
  expect(await page.locator(selector).last().evaluate(el => el === window.savedSchool)).toBe(true);
  await page.locator(selector).first().click();
  await expect(page.locator('#drive-folder-view-title')).toHaveText('Art');
  expect(problems).toEqual([]);
});

test('recents and files reconcile a renamed PDF, insertions and removals in a single refresh', async ({ page, context, mock, problems }) => {
  await open(page, context, mock);
  const recent = '#drive-recents [data-drive-item-id]';
  const root = '#drive-folder-files [data-drive-item-id]';
  const journal = 'lib-doc-journal', ideas = 'lib-doc-ideas';
  expect(await ids(page, root)).toEqual([journal, ideas]);
  const untouched = (await ids(page, recent)).filter(id => id !== ideas);
  const changed = mock.drive.file(ideas);
  const now = Date.parse('2026-11-02T08:00:00Z');
  changed.name = 'Edited.pdf';
  changed.modifiedTime = now;
  const refresh = async () => {
    await cmd(page, 'home.refresh_quiet');
    await expect.poll(async () => (await state(page)).requests).toBe(0);
  };
  await refresh();
  expect(await ids(page, root)).toEqual([ideas, journal]);
  expect(await ids(page, recent)).toEqual([ideas, ...untouched]);
  expect((await names(page, recent))[0]).toBe('Edited.pdf');
  mock.drive.file(journal).trashed = true;
  mock.drive.addFile({ id: 'notes-new', name: 'New.pdf', data: mock.drive.content(ideas), owner: ANA, modifiedTime: now + 5000 });
  await refresh();
  expect(await ids(page, root)).toEqual(['notes-new', ideas]);
  expect((await ids(page, recent)).slice(0, 2)).toEqual(['notes-new', ideas]);
  expect(await ids(page, recent)).not.toContain(journal);
  expect(problems).toEqual([]);
});

test('signed-in startup keeps the first placeholders and skips the hidden welcome illustration', async ({ page, context, mock, problems }) => {
  const requests = [];
  page.on('request', request => {
    if (new URL(request.url()).pathname === '/icons/welcome-pages.svg') requests.push(request.url());
  });
  await page.addInitScript(() => {
    window.startupCards = {};
    new MutationObserver(records => {
      for (const { target, addedNodes } of records) {
        if (!['drive-recents', 'drive-shared', 'drive-starred', 'drive-folders', 'drive-folder-files'].includes(target.id)) continue;
        for (const node of addedNodes) {
          if (node.matches?.('.drive-card-skeleton, .drive-folder-card-skeleton')) {
            window.startupCards[target.id] = (window.startupCards[target.id] || 0) + 1;
          }
        }
      }
    }).observe(document, { childList: true, subtree: true });
  });
  await open(page, context, mock);
  expect.soft(await page.evaluate(() => window.startupCards)).toEqual({
    'drive-recents': 6, 'drive-starred': 6, 'drive-shared': 6, 'drive-folders': 4, 'drive-folder-files': 8
  });
  expect(requests).toEqual([]);
  await expect(page.locator('#drive-home .drive-card-skeleton')).toHaveCount(0);
  expect(problems).toEqual([]);
});
