// Observe two Home screens after independent offline pen edits. A queue
// completion entry alone does not prove (or disprove) that Drive has them.
import assert from 'node:assert/strict';
import { setTimeout as delay } from 'node:timers/promises';
import zlib from 'node:zlib';

export const pairModes = ['--pair-direct', '--pair-late', '--pair-quick', '--pair-idle', '--pair-raw'];

// Decode the bytes captured at a specific acknowledgement, even if an
// independent writer has since published a different revision.
export async function revision({ reader, readPdf, native, durable }, data) {
  const pdf = await readPdf(reader, data);
  const encoded = pdf.keywords.split(';IHN6:')[1]?.split(';')[0];
  assert.ok(encoded);
  const raw = zlib.inflateSync(Buffer.from(encoded, 'base64'), { maxOutputLength: 16 << 20 });
  const [doc] = await native([['read.snapshot', raw.toString('base64'), durable]]);
  return { dark: pdf.dark, pages: pdf.pages, live: doc.live, coverage: doc.coverage, strokes: doc.strokes, fingerprint: doc.fingerprint };
}

export async function verifyPair({ mock, id, ctx, variant, native, cmd, readPdf, pdfReader, held, durable }) {
  const started = Date.now();
  const timeline = [];
  const names = ['shell.state', 'home.state', 'export.headless.state', 'doc.session.state', 'collab.state'];
  const state = ([sh, home, jobs, doc, c]) => {
    assert.equal(sh.view, 'home');
    return { offline: sh.offline, pending: home.pending, runs: jobs.runs, running: jobs.running,
      done: jobs.done.includes(id), errors: jobs.errors, active: !!c.active, live: doc.live ?? null };
  };
  const file = () => mock.drive.file(id);
  const bytes = () => Buffer.from(mock.drive.content(id));
  const ack = [null, null], ackMs = [null, null];
  const sample = async (label, reconnect) => {
    const before = file().revisions.length;
    const a = state(await native(names.map(n => [n, []])));
    const b = state(await Promise.all(names.map(n => cmd(n))));
    const current = [a, b];
    const n = file().revisions.length;
    for (const [i, client] of current.entries()) {
      if (client.pending === 0 && !ack[i] && reconnect) {
        // Use the last revision known before asking for the status. Keep
        // a separate note if this poll straddled a write.
        ack[i] = Buffer.from(file().revisions[before - 1].data);
        ackMs[i] = { elapsed: Date.now() - reconnect, duringWrite: n !== before };
      }
    }
    const row = { ms: Date.now() - started, label, revisions: n, native: a, web: b };
    const prior = timeline.at(-1);
    if (!prior || JSON.stringify({ ...prior, ms: 0 }) !== JSON.stringify({ ...row, ms: 0 })) {
      if (process.env.IHN_STRESS_DEBUG) console.error('pair', JSON.stringify(row));
      timeline.push(row);
    }
    return current;
  };
  const before = await sample('before reconnect');
  assert.ok(before.every(c => c.pending === 1), 'missing pending document before reconnect');
  if (variant === '--pair-idle' || variant === '--pair-late') {
    while (Date.now() - started < 3200) {
      await sample('disconnected');
      await delay(32);
    }
  }
  mock.offline = false;
  const reconnect = Date.now();
  await ctx.setOffline(false);
  await native([], true);
  let stableSince, finished = false;
  let revisionCount = file().revisions.length;
  while (Date.now() - reconnect < 100_000) {
    const current = await sample('online', reconnect);
    const n = file().revisions.length;
    if (revisionCount !== n || current.some(c => c.offline || c.pending || c.running || c.errors.length)) {
      stableSince = undefined;
    } else {
      stableSince ??= Date.now();
      if (Date.now() - stableSince >= 1000) { finished = true; break; }
    }
    revisionCount = n;
    await delay(32);
  }
  // Snapshot before opening any reader. This also runs when a queue stalls.
  const finalBytes = bytes();
  const elapsed = Date.now() - reconnect;
  const reader = await pdfReader();
  const decode = data => revision({ reader, readPdf, native, durable }, data);
  const final = await decode(finalBytes);
  const atClear = [];
  for (const data of ack) atClear.push(data ? await decode(data) : null);
  const confirmed = atClear.map((doc, i) => {
    if (doc && doc.coverage[i] && doc.strokes[i + 1] === 1) return true;
    // A write during the read of both Home screens is inconclusive.
    return ackMs[i]?.duringWrite ? null : false;
  });
  return { held, timeline, finished, elapsed, ackMs, atClear, confirmed, final,
    scope: 'Rust native editor and Chromium. Independent local commits on one synthetic PDF. Drive mock. Inspect first badge clear per editor and exact final PDF even on a timeout.' };
}
