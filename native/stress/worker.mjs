// The same Rust engine, storage and flags used by Android's Headless.kt.
// Consume the platform callbacks, without issuing any app test commands or
// relying on an open editor. The Android scheduler and renderer are outside
// this Linux probe.
import assert from 'node:assert/strict';
import fs from 'node:fs/promises';

export const workerModes = ['--worker', '--worker-control'].flatMap(prefix =>
  ['', '-stop-ack', '-denied', '-offline', '-resume', '-resume-stop', '-resume-neighbor', '-resume-close'].map(suffix => prefix + suffix));

// Read the actual APK configuration. A future Kotlin flag change must
// change this probe as well. Unknown flag expressions fail explicitly.
export async function workerConfig(variant) {
  const root = new URL('../android/app/src/main/kotlin/com/local/inhousenotes/', import.meta.url);
  const [headless, config] = await Promise.all(['sync/Headless.kt', 'core/Config.kt']
    .map(file => fs.readFile(new URL(file, root), 'utf8')));
  const start = headless.match(/\bval\s+config\s*=\s*Config\(\s*([^,]+),\s*412f,\s*915f,\s*1f,/);
  assert.ok(start, 'update the probe for the current Headless.kt constructor');
  const bits = Object.fromEntries([...config.matchAll(/const\s+val\s+([A-Z_]+)\s*=\s*(\d+)/g)]
    .map(([,name,n]) => [name, Number(n)]));
  const names = start[1].trim().split(/\s+or\s+/).map(item => {
    const name = item.match(/^Config\.(APP|HEADLESS|ONLINE|HIDDEN)$/)?.[1];
    assert.ok(name && Number.isInteger(bits[name]), 'unrecognized worker option ' + item);
    return name;
  });
  const control = variant.startsWith('--worker-control');
  const mask = names.reduce((v, name) => v | bits[name], 0);
  return { names, mask, control, flags: control ? mask & ~bits.HIDDEN : mask };
}

export async function workerProbe({ signals, restart, mock, variant, wait, native, original, ids, blockedId, started }) {
  const interrupted = variant.endsWith('-stop-ack');
  const offline = variant.endsWith('-offline');
  const denied = variant.endsWith('-denied');
  const attempts = [];
  const patched = id => mock.calls.filter(c => c.method === 'PATCH' &&
    c.path === '/upload/drive/v3/files/' + id && c.status === 200).length;
  const fault = denied && mock.inject({ method: 'PATCH', path: '/upload/drive/v3/files/' + blockedId, status: 403,
    reason: 'insufficientFilePermissions', message: 'File is temporarily read-only', times: Infinity });
  if (offline) mock.offline = true;
  const report = () => {
    const complete = signals.filter(c => c.action === 2);
    assert.ok(complete.length <= 1, 'multiple completion callbacks for one worker');
    return complete.length ? JSON.parse(complete[0].payload) : null;
  };
  const time = () => Date.now() - started;
  const observe = label => attempts.push({
    label, afterMs: time(), report: report(),
    requests: mock.calls.length, uploads: Object.fromEntries(ids.map(id => [id, patched(id)]))
  });
  const startAgain = async () => {
    signals.length = 0;
    await restart();
  };
  const finish = async label => {
    await wait(label, async () => {
      if (!report()) await native();
      return !!report();
    }, process.env.IHN_WORKER_INSPECT ? 14_000 : 215_000);
    observe(label);
    const result = report();
    if (process.env.IHN_STRESS_DEBUG) console.error('worker', JSON.stringify(attempts.at(-1)));
    assert.equal(result.busy, false);
    assert.ok(Number.isInteger(result.pending) && result.pending >= 0);
    assert.ok(Array.isArray(result.errors));
    return result;
  };
  if (interrupted) {
    await wait('first successful worker PATCH, reply in transit', async () => {
      await native();
      assert.equal(report(), null, 'the worker finished without a confirmed PATCH');
      return ids.some(id => patched(id));
    }, 40_000);
    observe('stopped before acknowledgement');
    await startAgain();
  }
  if (offline || denied) {
    const first = await finish('report work pending');
    if (denied) assert.ok(fault.hits > 0);
    assert.ok(first.pending || first.errors.length, 'transient failure falsely drained the queue');
    for (const id of ids) {
      if (!offline && id !== blockedId) continue;
      assert.equal(patched(id), 0);
      assert.ok(original.get(id).equals(Buffer.from(mock.drive.content(id))));
    }
    mock.clearInjections();
    mock.offline = false;
    await startAgain();
  }
  const done = await finish('worker completion');
  // Return the platform's own failure report before failing the CLI so
  // a clean-run diagnostic can be saved without claiming any success.
  if (done.pending || done.errors.length) return { drained: false, attempts };
  assert.deepEqual(done, { busy: false, pending: 0, errors: [] });
  const atCompletion = new Map(ids.map(id => [id, Buffer.from(mock.drive.content(id))]));
  for (const id of ids) {
    assert.ok(patched(id), 'success without uploading ' + id);
    assert.ok(!original.get(id).equals(atCompletion.get(id)), 'success before Drive changed ' + id);
  }
  const writes = ids.map(patched);
  // A new WorkManager scan after a successful completion must be a no-op.
  await startAgain();
  const next = await finish('empty worker after complete restart');
  assert.deepEqual(next, done);
  assert.deepEqual(ids.map(patched), writes, 'worker uploaded again after reporting success');
  for (const id of ids) assert.ok(atCompletion.get(id).equals(Buffer.from(mock.drive.content(id))));
  return { drained: true, attempts };
}
