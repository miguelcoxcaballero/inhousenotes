// Request the local PDF after two independent disconnected edits.
// Reconnect while the requests are still pending. Inspect each download,
// the PDF at the first saved state, and the final Drive revision.
import assert from 'node:assert/strict';
import fs from 'node:fs/promises';
import { setTimeout as delay } from 'node:timers/promises';
import { revision } from './pair.mjs';

export const returnModes = ['--offline-export-return','--offline-export-conflict',
  '--offline-export-native-first','--offline-export-web-first'];

export async function exportOnReturn({ variant, mock, id, page, ctx, cmd, native, pdfReader, readPdf, delivered, edits }) {
  const started = Date.now();
  const nativeFirst = variant.endsWith('-native-first');
  const webFirst = variant.endsWith('-web-first');
  const contents = () => Buffer.from(mock.drive.content(id));
  const baseline = contents();
  const errors = [];
  let download, receivedAt, deliveredAt, joinedAt, finished = false;
  const ack = [null,null];
  const ackAt = [null,null];
  const firstSaved = [null,null];
  const firstVectors = [null,null];
  const events = [];
  const names = ['export.user.state','doc.save_state.state','doc.session.state','shell.state'];
  const status = ([user,save,doc,shell]) => ({
    busy:user.running, error:user.log.some(e => e.startsWith('error:')),
    save:save.phase, live:doc.live, offline:shell.offline
  });
  const at = () => Date.now()-started;
  const inspect = async () => {
    // Each engine's commands are observed in a single turn. If processing
    // callbacks sent a PATCH in that same turn, use the *earlier* PDF.
    const revisions = () => mock.drive.file(id).revisions;
    const before = [revisions().length];
    const a = await native(names.map(n => [n,[]]));
    before.push(revisions().length);
    const b = await page.evaluate(keys => keys.map(n => window.__IHN_TEST_API__.cmd(n)), names);
    const after = [before[1],revisions().length];
    const snapshot = [status(a),status(b)];
    const phase = JSON.stringify(snapshot);
    if (phase !== inspect.previous) {
      if (events.length < 50) events.push({ at:at(), state:snapshot });
      if (process.env.IHN_STRESS_DEBUG) console.error('return',at(),phase);
      inspect.previous = phase;
    }
    if (delivered()) deliveredAt ??= at();
    for (const [i,s] of snapshot.entries()) {
      if (!ack[i] && s.save === 'saved') {
        const doc = [a,b][i][2];
        firstVectors[i] = doc.vv;
        firstSaved[i] = { revision:before[i], duringWrite:before[i]!==after[i],
          live:doc.live, fingerprint:doc.snapshot };
        ack[i] = Buffer.from(revisions()[before[i]-1].data);
        ackAt[i] = at();
      }
    }
    const joined = a[2].snapshot === b[2].snapshot && a[2].vv === b[2].vv && a[2].live === 4 && b[2].live === 4;
    if (joined) joinedAt ??= at();
    return {snapshot, joined};
  };
  page.waitForEvent('download',{ timeout:125_000 })
    .then(async d => { download=await fs.readFile(await d.path()); receivedAt=at(); })
    .catch(e => errors.push(e.name));
  const [android, web] = edits;
  assert.equal(android.name, web.name);
  await cmd('export.user.export',{name:web.name});
  await native([['export.user.export',{name:android.name}]]);
  do {
    const {snapshot} = await inspect();
    assert.ok(snapshot.every(s => s.offline && s.save !== 'saved'));
    await delay(20);
  } while (at() < 450);
  assert.ok(contents().equals(baseline));
  const conflict = variant.endsWith('-conflict') && mock.inject({
    method:'PATCH', path:'/upload/drive/v3/files/' + id, query:/uploadType=multipart/,
    status:412, reason:'conditionNotMet', times:1
  });
  const reconnect = at();
  mock.offline = false;
  if (!nativeFirst) await ctx.setOffline(false);
  if (!webFirst) await native([],true);
  if (nativeFirst || webFirst) {
    // Pump both editors during the stagger. No sleeping through the
    // foreground callback that arms the first Drive export.
    while (at()-reconnect < 1000) { await inspect(); await delay(20); }
    if (nativeFirst) await ctx.setOffline(false);
    else await native([],true);
  }
  let stable;
  while (at()-reconnect < 115_000) {
    const { snapshot, joined } = await inspect();
    if (errors.length || snapshot.some(s => s.error)) break;
    if (joined && delivered() && download && snapshot.every(s => !s.busy && !s.offline && s.save === 'saved')) {
      stable ??= at();
      if (at()-stable >= 600) { finished=true; break; }
    } else stable=undefined;
    await delay(28);
  }
  const elapsed = at();
  const finalBytes = contents();
  const reader = await pdfReader();
  const shared = {reader, readPdf, native, durable:edits.map(s => s.vv)};
  const decode = data => data ? revision(shared,data) : null;
  const deliveries = [await decode(delivered()), await decode(download)];
  async function decodeSaved(bytes,i) {
    if (!bytes) return null;
    // A concurrent editor can already have uploaded a superset. Check
    // the full vector seen at this first green state, including peer
    // operations, instead of requiring byte equality with an older view.
    const v = await revision({ ...shared, durable:[...shared.durable,firstVectors[i]] },bytes);
    v.visibleCovered = v.coverage.pop();
    v.sameSnapshot = v.fingerprint === firstSaved[i].fingerprint;
    return v;
  }
  const saved = [await decodeSaved(ack[0],0),await decodeSaved(ack[1],1)];
  const final = await decode(finalBytes);
  const confirmed = saved.map((v,i) => {
    if (v && v.coverage[i] && v.strokes[i+1]===1 && v.visibleCovered && v.strokes[0]===2 &&
        v.live >= firstSaved[i].live && v.pages===1 && v.dark>5) return true;
    return firstSaved[i]?.duringWrite ? null : false;
  });
  return { scope:'Local Drive mock. Offline mobile and browser pen edits, explicit PDF requests, then reconnect. All times in ms from export.',
    reconnect, joinedAt, deliveredAt, receivedAt, elapsed, finished, errors,
    forcedConflicts:conflict?.hits || 0, ackAt, firstSaved, confirmed, deliveries, saved, final, events };
}
