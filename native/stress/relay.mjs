// Measure visible ink, not arrival of a network response. Native Android
// pointer batches enter the real Rust engine. A separate Chromium client
// receives changes exclusively via the HTTP mock and paints its real canvas.
import assert from 'node:assert/strict';
import zlib from 'node:zlib';
import { readPdf } from './upgrade-home.mjs';
import { setTimeout as delay } from 'node:timers/promises';
import { performance } from 'node:perf_hooks';

const roundTrip = 150;
const count = Number(process.env.IHN_RELAY_SAMPLES || 48);
const debug = msg => { if (process.env.IHN_STRESS_DEBUG) console.error(msg); };

// Slow HTTP never blocks the sender's frame or input loop. Each callback
// is delivered by the next pump, as it would be on the Android platform.
export function transport(mock, http) {
  mock.latency = roundTrip;
  const replies = [], requests = new Set(), timings = [];
  let failed;
  return {
    dispatch(batch) {
      for (const request of batch) {
        const start = performance.now();
        const task = http(request).then(result => {
          timings.push(performance.now() - start);
          replies.push(result);
        }).catch(e => { failed = e; }).finally(() => requests.delete(task));
        requests.add(task);
      }
    },
    drain() {
      if (failed) throw failed;
      return replies.splice(0);
    },
    async finish() { await Promise.allSettled([...requests]); },
    timings,
  };
}

function distribution(values) {
  assert.ok(values.length);
  const a = [...values].sort((a, b) => a - b);
  const p = q => Math.round(a[Math.ceil(q * a.length) - 1] * 100) / 100;
  return { count: a.length, p50: p(0.5), p95: p(0.95), p99: p(0.99), max: p(1) };
}

// Baseline is recorded before any generated ink. Subsequent checks sample
// only the new stroke's page-space rectangle, excluding padded edges.
async function baseline(page) {
  await page.evaluate(() => {
    const canvas = document.querySelector('canvas.page-canvas[data-page="0"]');
    const { width, height } = canvas;
    const pixels = canvas.getContext('2d').getImageData(0, 0, width, height).data;
    window.__relayBase = { width, height, pixels };
  });
}

async function visible(page, box, live, burst) {
  return page.evaluate(async ({ box, live, burst }) => {
    const { width, height, pixels } = window.__relayBase;
    const x = Math.floor((box[0] + 4) * width / 794);
    const y = Math.floor((box[1] + 4) * height / 1123);
    const w = Math.ceil((box[2] - box[0] - 8) * width / 794);
    const h = Math.ceil((box[3] - box[1] - 8) * height / 1123);
    if (x < 0 || y < 0 || w < 5 || h < 2 || x + w > width || y + h > height) throw Error('ink outside bitmap');
    const start = performance.now();
    let max = 0, target, reads = 0, dims;
    while (performance.now() - start < 32_000) {
      const tick = await new Promise(ok => requestAnimationFrame(ok));
      if (burst) {
        // One session query per frame, even when an entire batch is pending.
        // A single commit may advance the receiver by many strokes.
        const base = window.__relayBase;
        if (base.tick !== tick) {
          base.tick = tick;
          base.live = window.__IHN_TEST_API__.cmd('doc.session.state')?.live;
        }
        if (!(base.live >= live)) continue;
      }
      const c = document.querySelector('canvas.page-canvas[data-page="0"]');
      dims = c && [c.width, c.height];
      if (!c || c.width !== width || c.height !== height || c.closest('.page-offscreen')) continue;
      const rect = c.getBoundingClientRect();
      const cx = rect.x + (x + w / 2) * rect.width / width;
      const cy = rect.y + (y + h / 2) * rect.height / height;
      const over = document.elementFromPoint(cx, cy);
      target = [over?.tagName, over?.className, cx, cy];
      if (document.hidden || over !== c) continue;
      reads++;
      const ink = c.getContext('2d').getImageData(x, y, w, h).data;
      let changed = 0;
      for (let j = 0; j < h; j++) for (let i = 0; i < w; i++) {
        const a = 4 * (j * w + i);
        const b = 4 * ((y + j) * width + x + i);
        if (ink[a + 3] > 170 && ink[a] < 80 && ink[a+1] < 120 && ink[a+2] > 170 &&
            (pixels[b+3] < 120 || Math.min(pixels[b], pixels[b+1], pixels[b+2]) > 184)) changed++;
      }
      max = Math.max(max, changed);
      // The supplied pen is blue (#002fd9). White, template dots and other ink do not qualify.
      if (changed < 20) continue;
      if (burst) return changed;
      const session = window.__IHN_TEST_API__.cmd('doc.session.state');
      if (session?.live === live) return changed;
    }
    const s = window.__IHN_TEST_API__.cmd('doc.session.state');
    throw Error('no visible stroke ' + live + ' on receiver at ' + [x, y, w, h] + ', live=' + s.live +
      ' ' + JSON.stringify({ width, height, dims, max, reads, target }));
  }, { box, live, burst });
}

export async function measureDrive({ variant, page, cmd, native, wait, link, mock, id, commit, dirty, date, pdfReader }) {
  assert.ok(Number.isInteger(count) && count > 0 && count <= 48);
  const single = variant === '--first-native';
  const local = single || variant === '--first-ink';
  const prime = variant === '--relay-active';
  const burst = prime || variant === '--relay-burst';
  if (prime) assert.ok(count >= 2, 'the active burst needs a primer and at least one test stroke');
  await native([['editor.view.edit', []]]);
  await wait('active canvases', async () => {
    const [a] = await native([['editor.pages.state', []]]);
    const editors = single ? [a] : [a, await cmd('editor.pages.state')];
    return editors.every(p => p.rows[0]?.drawn && p.rows[0].active);
  });
  if (!local) {
    // A separate probe covers input during the opening animation. Start
    // network timing once the native overlay is out of the hit tree.
    await wait('native loading fade gone', async () => {
      const [surface] = await native([['android.surface', []]]);
      return surface.canvas && !surface.fade && !surface.loading && !surface.modal;
    });
  }
  // Private files may have no presence record until a first edit.
  // Include discovery in the first measurement instead of priming it.
  const boxes = ink => ink.pages[0].boxes;
  const [ink] = await native([['editor.pages.ink', []]]);
  let prior = boxes(ink);
  assert.equal(prior.length, 2);
  if (!single) await baseline(page);
  const inspect = async () => {
    const [pen, input, view, editor, surface] = await native([
      ['editor.pen.state', []], ['editor.input.state', []], ['editor.view.state', []],
      ['editor.pages.state', []], ['android.surface', []]
    ]);
    return { pen, input, view, page: editor.rows[0], surface };
  };
  if (local) {
    const ms = Number(process.env.IHN_PEN_WAIT_MS || 0);
    assert.ok(ms >= 0 && ms <= 2000);
    const end = performance.now() + ms;
    while (performance.now() < end) { await native(); await delay(8); }
    // Querying geometry can itself force a layout. Inspect before contact
    // only in the explicit control run. A missed first stroke must be visible.
    if (process.env.IHN_PEN_LAYOUT === '1') debug('before pen ' + JSON.stringify(await inspect()));
  }
  const records = [];
  let firstGreen;
  const captureGreen = (s, save, collab) => {
    if (firstGreen || save.phase !== 'saved') return;
    assert.equal(s.live, count + 2, 'green before all local strokes were present');
    assert.equal(s.uncommitted, 0, 'green before the last local commit');
    assert.equal(collab.unsealed, 0, 'green with unsealed strokes');
    firstGreen = { time: performance.now(), bytes: Buffer.from(mock.drive.content(id)), revision: s };
  };
  const confirmationState = [['doc.session.state', []], ['doc.save_state.state', []], ['collab.state', []]];
  const settle = async list => {
    await wait('visible Drive ink for ' + list.length + ' strokes', async () => {
      for (const r of list) if (r.error) throw r.error;
      if (list.every(r => r.seen)) return true;
      if (records.length === count && !firstGreen) captureGreen(...await native(confirmationState));
      else await native();
      return false;
    }, 40_000);
    const onWeb = boxes(await cmd('editor.pages.ink'));
    assert.equal(onWeb.length, prior.length);
    for (const r of list) {
      assert.ok(onWeb.some(b => b.every((v, j) => Math.abs(v - r.box[j]) < 0.1)), 'ink geometry changed');
    }
  };
  for (let i = 0; i < count; ++i) {
    const start = performance.now();
    let lifted, downSurface;
    const consumed = [];
    for (let step = 0; step < 14; step++) {
      if (step === 13) lifted = performance.now();
      const commands = [['android.pen', [i, step]]];
      // Inspect AFTER dispatching DOWN, before the next frame, to avoid
      // forcing a layout before the event being tested.
      if (local && step === 0) commands.push(['android.surface', []]);
      const [{ up, consumed: used }, surface] = await native(commands);
      if (surface) downSurface = surface;
      consumed.push(Number(used));
      assert.equal(up, step === 13);
      if (!up) await delay(Math.max(0, (step + 1) * 1000 / 120 - (performance.now() - start)));
    }
    const [s, ink] = await native([['doc.session.state', []], ['editor.pages.ink', []]]);
    if (s.live !== i + 3) {
      debug('after pen ' + JSON.stringify({ consumed, downSurface, ...await inspect() }));
      const until = performance.now() + 1500;
      while (performance.now() < until) { await native(); await delay(8); }
      debug('later ' + JSON.stringify({ live: (await native([['doc.session.state', []]]))[0].live, ...await inspect() }));
    }
    assert.equal(s.live, i + 3, 'native editor did not accept pen stroke ' + (i + 1));
    assert.equal(s.failed, false);
    const next = boxes(ink);
    assert.equal(next.length, prior.length + 1);
    const fresh = next.filter(box => !prior.some(a => a.every((v, j) => v === box[j])));
    assert.equal(fresh.length, 1);
    prior = next;
    if (i === 0) debug('first stroke box ' + fresh[0]);
    if (local) {
      const elapsedMs = Math.round(performance.now() - start);
      debug('accepted ' + JSON.stringify({ consumed, downSurface, ...await inspect() }));
      await wait('first native stroke durable', async () => {
        const [after] = await native([['doc.session.state', []]]);
        return after.live === 3 && !after.failed && !after.uncommitted;
      }, 5000);
      return { variant, date, commit, dirty, elapsedMs, waitMs: Number(process.env.IHN_PEN_WAIT_MS || 0),
        layoutProbe: process.env.IHN_PEN_LAYOUT === '1', scope: single ? 'Native editor on the first active page, without Chromium or remote timing.' :
          'One local stroke after both editors report active first pages. No remote timing.' };
    }
    const record = { box: fresh[0], start, lifted };
    records.push(record);
    // The receiver continues painting while the next contact is injected.
    // Rejections are captured immediately, even before a burst finishes.
    visible(page, record.box, s.live, burst).then(n => {
      record.seen = performance.now();
      record.pixels = n;
      debug('Drive paint ' + (i + 1) + ': ' + Math.round(record.seen - lifted) + ' ms from lift');
    }, e => { record.error = e; });
    if (!burst || (prime && i === 0)) await settle([record]);
    else if (i + 1 < count) await delay(12);
  }
  if (burst) await settle(records);
  const fromDown = records.map(r => r.seen - r.start);
  const fromLift = records.map(r => r.seen - r.lifted);
  const paint = records.map(r => r.pixels);
  const areas = records.map(r => r.box);
  const active = prime ? records.slice(1) : records;
  const lastLift = active.at(-1).lifted;
  const visibleBeforeLift = active.filter(r => r.seen <= lastLift).length;
  let final;
  await wait('final native and web snapshots and PDF confirmations', async () => {
    const [a, sa, c] = await native(confirmationState);
    captureGreen(a, sa, c);
    const b = await cmd('doc.session.state');
    const sb = await cmd('doc.save_state.state');
    if (a.snapshot !== b.snapshot || a.vv !== b.vv || sa.phase !== 'saved' || sb.phase !== 'saved') return false;
    assert.equal(a.live, count + 2);
    assert.equal(c.unsealed, 0);
    assert.equal(c.peersConnected, 0);
    assert.equal((await cmd('collab.state')).peersConnected, 0);
    final = { revision: a, bytes: Buffer.from(mock.drive.content(id)), time: performance.now() };
    return true;
  }, 95_000);
  const reader = await pdfReader();
  const verify = async copy => {
    const pdf = await readPdf(reader, copy.bytes);
    const payload = pdf.keywords?.split(';IHN6:')[1]?.split(';')[0];
    assert.ok(pdf.pages === 1 && pdf.dark > 5 && payload, 'confirmed PDF is blank or not editable');
    const raw = zlib.inflateSync(Buffer.from(payload, 'base64'), { maxOutputLength: 16 << 20 }).toString('base64');
    const [uploaded] = await native([['read.snapshot', raw, copy.revision.vv]]);
    assert.equal(uploaded.fingerprint, copy.revision.snapshot, 'green before Drive contains every stroke');
    assert.equal(uploaded.live, count + 2);
    assert.equal(uploaded.items, count + 2);
    return uploaded;
  };
  assert.ok(firstGreen, 'native editor did not confirm the last save');
  const uploaded = await verify(firstGreen);
  if (!firstGreen.bytes.equals(final.bytes)) await verify(final);
  assert.equal(firstGreen.revision.snapshot, final.revision.snapshot);
  const files = [...mock.drive.files.values()].filter(f => f.appProperties?.ihn6Doc === id);
  const media = mock.calls.filter(c => c.method === 'GET' && c.status === 200 &&
    files.some(f => c.path === '/drive/v3/files/' + f.id) && c.url.includes('alt=media')).length;
  assert.ok(media, 'no Drive relay read was observed');
  assert.equal(new Set(areas.map(String)).size, count);
  const http = distribution(link.timings);
  assert.ok(http.p50 >= roundTrip - 1);
  const full = !dirty && count === 48;
  const down = distribution(fromDown);
  const key = burst ? (prime ? 'stress.relayActive' : 'stress.relayBurst') : full ? 'sync.relayP95' : 'stress.relayP95';
  return { [key]: {
    value: Number((down.p95 / 1000).toFixed(5)), date, commit, dirty,
    command: 'npm run build && ' + (count === 48 ? '' : 'IHN_RELAY_SAMPLES=' + count + ' ') + 'node native/stress/cross.mjs ' + variant,
    scope: 'Rust Android pointer ABI on Linux to a visible Chromium canvas. Drive HTTP mock only. P95 seconds from pen down to new committed pixels. No physical display timing. ' +
      (prime ? 'First stroke serial then continuous writing.' : burst ? 'Continuous from cold open.' : 'One stroke at a time.'),
    details: { delayPerRequestMs: roundTrip, firstStrokeMs: Math.round(fromDown[0]), fromDownMs: down, fromLiftMs: distribution(fromLift),
      httpMs: http, relayReads: media, minimumNewBluePixels: Math.min(...paint), distinctAreas: new Set(areas.map(String)).size,
      pdfItems: uploaded.items, pdfBytes: final.bytes.length, nativeGreenAfterLastLiftMs: Math.round(firstGreen.time - lastLift),
      bothConfirmedAndVisibleMs: Math.round(final.time - lastLift),
      ...(burst ? { burst: { count: active.length, visibleBeforeLift, durationMs: Math.round(lastLift - active[0].start),
        lastPaintAfterLiftMs: Math.round(Math.max(...active.map(r => r.seen)) - lastLift),
        fromDownMs: distribution(active.map(r => r.seen - r.start)) } } : {}),
      samplesMs: fromDown.map(v => Math.round(v)) }
  } };
}
