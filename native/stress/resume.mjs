// Exercise a worker and a foreground Activity sharing one actual SQLite
// store and one set of application locks. Responses belong to their engine.
import assert from 'node:assert/strict';

export async function resume({
  background, mock, url, native, wait, openReader, commit, dirty, variant, gate, enqueue,
  blockedId, healthyId, spec, original, started, inspect, freshWeb,
}) {
  const { foreground, stop, signals, config } = background;
  const cancel = variant.endsWith('-stop');
  const close = variant.endsWith('-close');
  const id = variant.endsWith('-neighbor') ? healthyId : blockedId;
  const doc = spec.documents.find(d => d.docId === id);
  const remote = () => Buffer.from(mock.drive.content(id));
  const finished = () => signals.some(c => c.action === 2);
  await wait('accepted worker PDF before delivering its response', async () => {
    await native();
    assert.ok(!finished(), 'worker finished with a pending write');
    return gate.hit();
  }, 35_000);
  assert.ok(!original.get(blockedId).equals(Buffer.from(mock.drive.content(blockedId))));
  const initial = remote();
  const began = Date.now();
  let stopped = false;
  const activity = async (commands = [], online, restart) => {
    if (!stopped && !finished()) await native();
    return foreground(commands, online, restart);
  };
  // In the close case switch the returning editor to offline before it
  // can start an upload. Its only chance to save will be the worker.
  if (close) mock.offline = true;
  await activity([], !close);
  await wait('foreground Activity after worker', async () => {
    const [a, sh] = await activity([['auth.state', []], ['shell.state', []]]);
    return a?.signedIn && sh?.view === 'home' && (!close || sh.offline);
  });
  assert.equal((await activity([['doc.open.open', { id, name: doc.name }]]))[0], true);
  let last;
  await wait('shared document writable in resumed editor', async () => {
    const [s, open, collab] = await activity([
      ['doc.session.state', []], ['doc.open.state', []], ['collab.state', []]
    ]);
    const state = [s?.docId, s?.live, s?.writable, s?.missing, collab?.leader, open.busy].join('/');
    if (process.env.IHN_STRESS_DEBUG && state !== last) console.error('activity', state);
    last = state;
    if (s?.docId !== id || !s.writable || s.missing || open.busy) return false;
    assert.equal(s.failed, false);
    assert.equal(s.snapshot, doc.snapshot);
    return true;
  }, 15_000);
  const openedMs = Date.now() - began;
  await activity([['editor.view.edit', []]]);
  assert.equal((await activity([['doc.session.stroke', []]]))[0], true);
  let durable;
  await wait('resumed foreground edit durable before acknowledgement', async () => {
    const [s, save] = await activity([['doc.session.state', []], ['doc.save_state.state', []]]);
    assert.equal(s.docId, id);
    assert.equal(s.failed, false);
    if (remote().equals(initial)) assert.notEqual(save.phase, 'saved', 'saved before publishing foreground edit');
    if (s.live !== doc.live + 1 || s.uncommitted) return false;
    assert.notEqual(s.vv, doc.vv);
    durable = s;
    return true;
  }, 12_000);
  if (close) {
    assert.ok(remote().equals(initial), 'offline foreground edit already reached Drive');
    await stop(true);
    mock.offline = false;
  }
  if (cancel) {
    await stop();
    stopped = true;
  } else enqueue(await gate.release());

  let green, confirmed;
  const reports = () => signals.filter(c => c.action === 2).map(c => JSON.parse(c.payload));
  if (close) {
    await wait('worker returned after closing the foreground editor', async () => {
      await native();
      return finished();
    }, 205_000);
    const first = reports()[0];
    if (process.env.IHN_STRESS_DEBUG) console.error('first report', JSON.stringify(first),
      'unchanged', remote().equals(initial));
    // A worker scan can race with the new outbox entry. Even if this job
    // missed it, the next cold scan must still find the local edit.
    await background.restart();
    await wait('cold worker scan after offline edit', async () => {
      await native();
      return reports().length === 2;
    }, 205_000);
    assert.deepEqual(reports()[1], { busy: false, pending: 0, errors: [] });
    assert.ok(!remote().equals(initial), 'worker discarded the offline edit after an old PDF response');
    green = remote();
  } else await wait('foreground stroke and PDF after worker overlap', async () => {
    const before = remote();
    const [s, save, c] = await activity([
      ['doc.session.state', []], ['doc.save_state.state', []], ['collab.state', []]
    ]);
    assert.equal(s.docId, id);
    assert.equal(s.failed, false);
    // A thumbnail/layout update may advance the vector by itself. Check
    // the actual stroke and all newer versions in the confirmed PDF.
    assert.equal(s.live, durable.live, 'worker completion replaced or duplicated a more recent edit');
    assert.equal(s.missing, 0);
    if (save.phase !== 'saved') return false;
    assert.equal(c.unsealed, 0);
    assert.ok(!before.equals(initial), 'worker response confirmed a stale PDF');
    assert.equal(s.uncommitted, 0, 'uncommitted edit at green');
    confirmed = s;
    green = before;
    return true;
  }, 105_000);
  const confirmedMs = Date.now() - began;
  if (!stopped) {
    // A worker might report pending work when the Activity now has the
    // file. Let it finish before testing for a final late overwrite.
    await wait('worker returned to WorkManager', async () => {
      if (!finished()) await activity();
      return finished();
    }, 105_000);
    await stop();
    stopped = true;
  }
  const after = remote();
  mock.offline = true;
  await activity([], false, !close);
  await wait('cold resumed Activity offline', async () => {
    const [s] = await activity([['shell.state', []]]);
    return s?.view === 'home' && s.offline;
  });
  assert.equal((await activity([['doc.open.open', { id, name: doc.name }]]))[0], true);
  await wait('fresh native reader still has the stroke', async () => {
    const [s, opening] = await activity([['doc.session.state', []], ['doc.open.state', []]]);
    if (opening?.busy || s.docId !== id || s.missing || !s.writable) return false;
    if (close) confirmed = s;
    else assert.equal(s.snapshot, confirmed.snapshot);
    assert.equal(s.live, durable.live);
    assert.equal(s.failed, false);
    return true;
  });
  mock.offline = false;
  const { browser, reader } = await openReader();
  const expected = { ...doc, ...confirmed };
  for (const pdf of after.equals(green) ? [green] : [green, after]) {
    const checked = await inspect(reader, pdf, expected, activity, durable.vv);
    assert.equal(checked.live, durable.live);
    assert.equal(checked.strokes[1], 1, 'the foreground pen path should occur exactly once');
    if (id === blockedId) {
      assert.deepEqual(checked.assets.filter(a => a.isPng).map(a => a.hash).sort(),
        spec.assets.map(a => a.sha256).sort());
    }
  }
  await freshWeb(browser, mock, url, expected);
  const report = reports();
  assert.equal(report.length, close ? 2 : cancel ? 0 : 1);
  console.log(JSON.stringify({ variant, commit, dirty, config, id, android: spec.android || null, report,
    elapsed: Date.now() - started, openedMs, confirmedMs, initialItems: doc.live, finalItems: durable.live,
    uploads: mock.calls.filter(c => c.method === 'PATCH' && c.path === '/upload/drive/v3/files/' + id && c.status === 200).length,
    scope: 'Rust worker and foreground on one native store. Mock Drive, held worker response, a new durable foreground edit, cold native and web readers. OS scheduling excluded.'
  }, null, 2));
}
