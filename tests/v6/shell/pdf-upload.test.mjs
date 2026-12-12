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
