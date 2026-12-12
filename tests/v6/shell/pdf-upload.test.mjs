import { test } from 'node:test';
import assert from 'node:assert/strict';
import installFetch from '../../../host/fetch.js';

const reader = (...fields) => {
  const next = () => fields.shift();
  return { u8: next, u32: next, f64: next, str: next };
};

for (const missing of [false, true]) {
  test(missing ? 'a missing PDF stops the upload before fetch' : 'multipart upload preserves every byte after the source handles are released', async t => {
    const objs = new Map([[1, new Blob(['head'])], [3, new Blob(['tail'])]]);
    if (!missing) objs.set(2, new Blob([Uint8Array.of(0, 255, 13, 10)]));
    const requests = [];
    t.mock.method(globalThis, 'fetch', async (_, { body }) => {
      requests.push(body);
      return new Response('ok');
    });
    const result = await new Promise(resolve => {
      const fx = installFetch({ objs, obj: id => objs.get(id), io: (_, status) => resolve(status) });
      fx[0x33a](reader(4, '', 3, 1, 2, 3));
      for (const id of [1, 2, 3]) objs.delete(id);
      fx[0x330](reader(9, 'PATCH', 'https://example.invalid/', '', 0, 0, 0, 2, 4, 0, -1));
    });
    assert.equal(result, missing ? -1 : 200);
    assert.equal(requests.length, missing ? 0 : 1);
    if (!missing) assert.deepEqual(Buffer.from(await requests[0].arrayBuffer()), Buffer.from('head\x00\xff\r\ntail', 'latin1'));
  });
}

for (const streamed of [true, false]) {
  test(streamed ? 'a Drive revision uses the browser Blob directly' : 'a shorter body timeout retains per-chunk progress', async t => {
    const data = Uint8Array.of(0x25, 0x50, 0x44, 0x46, 0x00, 0xff);
    const response = new Response(data, { headers: { 'Content-Type': 'application/pdf' } });
    t.mock.method(globalThis, 'fetch', async () => response);
    const read = t.mock.method(response.body, 'getReader');
    const blob = t.mock.method(response, 'blob');
    let held;
    const result = await new Promise(resolve => {
      const fx = installFetch({
        hold(file) { held = file; return 42; },
        io: (id, status, obj, payload) => resolve({ id, status, obj, payload })
      });
      fx[0x330](reader(1, 'GET', 'https://example.invalid/', '', 2, 30000, streamed ? 30000 : 15000, 0));
    });
    assert.equal(result.status, 200);
    assert.equal(result.obj, 42);
    assert.equal(blob.mock.callCount(), Number(streamed));
    if (streamed) assert.equal(held, await blob.mock.calls[0].result);
    else assert.equal(read.mock.callCount(), 1);
    assert.equal(held.type, 'application/pdf');
    assert.deepEqual(new Uint8Array(await held.arrayBuffer()), data);
    const view = new DataView(result.payload.buffer);
    assert.equal(view.getFloat64(4 + view.getUint32(0, true), true), data.length);
  });
}

for (const abort of [true, false]) {
  test(abort ? 'cancel a pending Drive Blob' : 'a pending Drive Blob respects the request deadline', async t => {
    const started = Promise.withResolvers();
    t.mock.method(globalThis, 'fetch', async (_, { signal }) => ({
      status: 200, headers: new Headers(),
      blob() {
        started.resolve();
        return new Promise((_, reject) => signal.addEventListener('abort', () => reject(signal.reason)));
      }
    }));
    const done = Promise.withResolvers();
    const fx = installFetch({ io: (id, status, obj) => done.resolve({ id, status, obj }) });
    fx[0x330](reader(17, 'GET', 'https://example.invalid/', '', 2, abort ? 30000 : 20, 30000, 0));
    await started.promise;
    if (abort) fx[0x331](reader(17));
    assert.deepEqual(await done.promise, { id: 17, status: abort ? -3 : -5, obj: 0 });
  });
}

test('byte responses hand the host original chunks, including subarray offsets and empty chunks', async t => {
  const chunks = [Uint8Array.of(9, 255, 0, 8).subarray(1, 3), new Uint8Array(), Uint8Array.of(1, 2, 3)];
  const body = new ReadableStream({ start(c) {
    for (const chunk of chunks) c.enqueue(chunk);
    c.close();
  } });
  const response = new Response(body, { status: 409, headers: { 'x-test': 'yes' } });
  t.mock.method(globalThis, 'fetch', async () => response);
  const read = t.mock.method(Blob.prototype, 'arrayBuffer');
  const done = Promise.withResolvers();
  const fx = installFetch({ io: (...args) => done.resolve(args) });
  fx[0x330](reader(1, 'GET', 'https://example.invalid/', '', 0, 5000, 1500, 0));
  const [id, status, obj, prefix, parts] = await done.promise;
  assert.deepEqual([id, status, obj], [1, 409, 0]);
  assert.equal(read.mock.callCount(), 0);
  assert.equal(new DataView(prefix.buffer).getUint32(0, true), prefix.length - 4);
  assert.equal(new TextDecoder().decode(prefix.subarray(4)), 'x-test: yes\n');
  assert.equal(parts.length, chunks.length);
  for (const [index, chunk] of chunks.entries()) assert.equal(parts[index], chunk);
});

test('a failed response never delivers partial sync data', async t => {
  let sent = false;
  const body = new ReadableStream({ pull(c) {
    if (!sent) c.enqueue(Uint8Array.of(0, 1, 2));
    else c.error(new Error('interrupted'));
    sent = true;
  } });
  t.mock.method(globalThis, 'fetch', async () => new Response(body));
  const done = Promise.withResolvers();
  const fx = installFetch({ io: (...args) => done.resolve(args) });
  fx[0x330](reader(4, 'GET', 'https://example.invalid/', '', 0, 5000, 1500, 0));
  const [id, status, obj, message, parts] = await done.promise;
  assert.deepEqual([id, status, obj, parts], [4, -1, 0, undefined]);
  assert.equal(new TextDecoder().decode(message), 'interrupted');
});
