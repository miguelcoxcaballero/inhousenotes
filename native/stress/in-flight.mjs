// These waits block individual network callbacks only, never the main engine.
// The browser starts after the last automatic upload and cannot help the writer.
import assert from 'node:assert/strict';
import { setTimeout as delay } from 'node:timers/promises';

export const faults = ['--edit-in-flight', '--lost-pdf-ack', '--lost-ink-ack', '--block-ink', '--block-pdf'];

// Io replies may finish in a later pump, exactly as with a delayed Android call.
export function intercept(variant, fileId, http) {
  const target = variant === '--late-list' ? 'list' : variant.includes('ink') ? 'ink' : 'pdf';
  const deferred = [];
  let active = false;
  let released = false;
  let hits = 0;
  let withheldOk = false;
  const isMatch = request => {
    const url = new URL(request.url);
    if (variant === '--late-profile') return request.method === 'GET' && url.pathname === '/drive/v3/about'
      && url.searchParams.get('fields')?.includes('emailAddress');
    if (target === 'list') return request.method === 'GET' && url.pathname === '/drive/v3/files';
    if (target === 'pdf') return request.method === 'PATCH' && url.pathname === '/upload/drive/v3/files/' + fileId;
    if (request.method !== 'POST' || url.pathname !== '/upload/drive/v3/files') return false;
    return Buffer.from(request.body, 'base64').includes(Buffer.from('"ihn6Doc":"' + fileId + '"'));
  };
  return {
    arm() { active = true; },
    hit() { return hits > 0; },
    async deliver(requests) {
      const current = await Promise.all(requests.map(async request => {
        if (!active || released || !isMatch(request)) return http(request);
        hits++;
        if (variant.startsWith('--block-')) {
          deferred.push(() => http(request));
          return;
        }
        // Model a successful request before the client sees its reply.
        const reply = await http(request);
        assert.equal(reply.status, 200, 'the fault must follow a successful request');
        withheldOk = true;
        if (variant.startsWith('--lost-')) {
          released = true;
          return { id: request.id, status: -2 };
        }
        deferred.push(() => reply);
      }));
      return current.filter(Boolean);
    },
    async release() {
      released = true;
      assert.ok(hits > 0, 'fault did not reach the expected request');
      if (!variant.startsWith('--block-')) assert.ok(withheldOk);
      return Promise.all(deferred.splice(0).map(f => f()));
    },
    hits() { return hits; },
  };
}

export async function inFlight({ variant, id, gate, native, wait, enqueue, readRemote, original }) {
  // Establish one locally durable edit with all networking paused.
  await native([], false);
  await native([['editor.view.edit', []]]);
  const add = async count => {
    assert.equal((await native([['doc.session.stroke', []]]))[0], true);
    let revision;
    await wait('local durability of stroke ' + count, async () => {
      const [session, save] = await native([['doc.session.state', []], ['doc.save_state.state', []]]);
      assert.equal(session.docId, id);
      assert.equal(session.failed, false);
      assert.notEqual(save.phase, 'saved', 'green during a disconnected or unconfirmed write');
      if (session.live !== 2 + count || session.uncommitted) return false;
      revision = session.vv;
      return true;
    }, 10_000);
    return revision;
  };
  let durable = await add(1);
  gate.arm();
  const started = Date.now();
  await native([], true);
  await wait('intercepted Drive write', async () => {
    const [save] = await native([['doc.save_state.state', []]]);
    if (!gate.hit()) assert.notEqual(save.phase, 'saved', 'green before Drive was contacted');
    return gate.hit();
  }, 30_000);
  let count = 1;
  if (variant === '--edit-in-flight') {
    // The first PDF is already on Drive. Its ack belongs to that revision only.
    assert.ok(!readRemote().equals(original));
    durable = await add(++count);
  }
  let checks = 0;
  if (!variant.startsWith('--lost-')) {
    const until = Date.now() + 1200;
    do {
      const [save] = await native([['doc.save_state.state', []]]);
      assert.notEqual(save.phase, 'saved', 'green with a required write still blocked');
      checks++;
      await delay(12);
    } while (Date.now() < until);
    if (variant === '--block-pdf') assert.ok(readRemote().equals(original));
  }
  enqueue(await gate.release());
  let confirmed, expected;
  await wait('confirmed current revision after ' + variant, async () => {
    // Capture what was already in Drive at the instant we ask for the dot.
    // The next engine frame may itself start another upload.
    const before = readRemote();
    const [session, save, collab] = await native([
      ['doc.session.state', []], ['doc.save_state.state', []], ['collab.state', []]
    ]);
    assert.equal(session.failed, false);
    assert.equal(session.live, 2 + count);
    if (save.phase !== 'saved') return false;
    assert.equal(collab.unsealed, 0, 'green before all local strokes are confirmed');
    assert.ok(!before.equals(original), 'green while Drive still contains the original PDF');
    // The automatic history checkpoint may add a new operation after the
    // pen commit. Require the exact green revision and coverage of the
    // original local version vector, in addition to checking each pen path.
    expected = session.snapshot;
    confirmed = before;
    return true;
  }, 95_000);
  return { confirmed, expected, durable, count, hits: gate.hits(), checks, elapsed: Date.now() - started };
}
