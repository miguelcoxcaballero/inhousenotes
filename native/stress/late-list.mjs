// Isolate an old authenticated response from the last known network.
// Only the time of its delivery changes. No online lifecycle event until
// the offline edit has been committed and the editor has closed.
import assert from 'node:assert/strict';
import { setTimeout as delay } from 'node:timers/promises';

export const offlineModes = ['--late-list', '--early-list', '--late-list-repeat'];

export async function offlineRace({
  native, mock, startNative, wait, id, gate, original, variant, enqueue, settle, verify,
}) {
  const early = variant === '--early-list';
  const repeat = variant === '--late-list-repeat';
  gate.arm();
  await startNative();
  await wait('native document and outstanding Drive list', async () => {
    const [s] = await native([['doc.session.state', []]]);
    return s?.docId === id && s.live === 2 && s.writable && gate.hit();
  }, 10_000);
  if (early) enqueue(await gate.release());
  await settle();
  mock.offline = true;
  const start = Date.now();
  const checkpoints = [];
  const sample = async (label, online) => {
    const [s, home, jobs] = await native([['shell.state', []], ['home.state', []], ['export.headless.state', []]], online);
    const point = { label, ms: Date.now() - start, view: s.view, offline: s.offline, pending: home.pending, jobs: jobs.runs };
    if (process.env.IHN_STRESS_DEBUG) console.error('checkpoint', JSON.stringify(point));
    checkpoints.push(point);
    return point;
  };
  assert.equal((await sample('disconnected', false)).offline, true);
  if (!early) enqueue(await gate.release());
  await native([['editor.view.edit', []]]);
  await sample('after successful listing');
  assert.equal((await native([['doc.session.stroke', []]]))[0], true);
  let durable;
  await wait('durable disconnected pen edit', async () => {
    const [s, save] = await native([['doc.session.state', []], ['doc.save_state.state', []]]);
    assert.equal(s.failed, false);
    assert.notEqual(save.phase, 'saved', 'unpublished pen stroke at green');
    if (s.live !== 3 || s.uncommitted) return false;
    durable = s.vv;
    return true;
  }, 6000);
  assert.equal((await native([['android.back', []]]))[0], true);
  await wait('Home after disconnect', async () => {
    const [shell] = await native([['shell.state', []]]);
    return shell.view === 'home';
  });
  const returned = await sample('Home');
  assert.ok(returned.pending > 0, 'no pending badge for an offline stroke');
  if (repeat) await sample('second offline event', false);
  while (Date.now() - start < 3200) {
    await native();
    await delay(15);
  }
  const last = await sample('before reconnect');
  assert.equal(last.view, 'home');
  assert.ok(last.pending > 0);
  const remote = () => Buffer.from(mock.drive.content(id));
  assert.ok(remote().equals(original), 'Drive changed while offline');
  const offlineThroughout = checkpoints.every(c => c.offline);
  mock.offline = false;
  const connected = Date.now();
  await native([], true);
  let uploaded;
  await wait('automatic upload after reconnect', async () => {
    const [jobs, s] = await native([['export.headless.state', []], ['shell.state', []]]);
    assert.equal(s.view, 'home');
    if (jobs.errors.length) throw Error(jobs.errors.join(', '));
    if (jobs.running || !jobs.done.includes(id)) return false;
    uploaded = remote();
    assert.ok(!uploaded.equals(original));
    return true;
  }, 100_000);
  const reconnectedMs = Date.now() - connected;
  const after = await sample('uploaded');
  assert.equal(after.offline, false);
  assert.equal(after.pending, 0);
  return { held: gate.hits(), offlineThroughout, checkpoints, reconnectedMs,
    uploaded: await verify(uploaded, durable), scope: 'Rust Android lifecycle and Drive mock. A successful list response straddles the loss of network. Cold PDF.js read after automatic upload.' };
}
