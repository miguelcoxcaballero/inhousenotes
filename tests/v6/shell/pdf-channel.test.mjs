import { test } from 'node:test';
import assert from 'node:assert/strict';
import { writeAndroidPdf } from '../../../host/pdf-channel.js';

test('binary Android packets stay bounded and carry the complete PDF in order', async () => {
  const size = 12 * 1024 * 1024 + 1;
  const bytes = Buffer.alloc(size);
  for (let i = 0; i < bytes.length; i++) bytes[i] = i % 251;
  let at = 0, seq = 0, total = 0;
  const channel = {
    postMessage(data) {
      assert.ok(data instanceof ArrayBuffer);
      const header = new DataView(data);
      assert.equal(header.getUint32(0, true), 0xffffffff);
      assert.equal(header.getUint32(4, true), seq);
      assert.equal(header.getFloat64(8, true), size);
      const nameSize = header.getUint32(16, true);
      assert.equal(Buffer.from(data, 20, nameSize).toString(), seq ? '' : 'Física.pdf');
      const chunk = Buffer.from(data, 20 + nameSize);
      assert.ok(chunk.equals(bytes.subarray(at, at + 180000)));
      total += data.byteLength;
      at += chunk.length;
      this.onmessage({ data: '4294967295:' + seq++ });
    }
  };
  await writeAndroidPdf(channel, 0xffffffff, new Blob([bytes]), 'Física.pdf', 180000);
  assert.equal(at, size);
  assert.equal(seq, 70);
  assert.equal(total, size + 70 * 20 + Buffer.byteLength('Física.pdf'));
  assert.ok(total < 4 * Math.ceil(size / 3));
  assert.equal(channel.onmessage, null);
});

test('a late read cannot post to the next Android file after timeout', async t => {
  let expire, release;
  t.mock.method(globalThis, 'setTimeout', fn => { expire = fn; });
  t.mock.method(Blob.prototype, 'arrayBuffer', () => new Promise(resolve => { release = resolve; }));
  const messages = [];
  const channel = { postMessage: value => messages.push(value) };
  const writing = writeAndroidPdf(channel, 41, new Blob(['one']), 'one.pdf', 180000);
  expire();
  await assert.rejects(writing, /timeout/);
  const next = () => {};
  channel.onmessage = next;
  release(new ArrayBuffer(23));
  await Promise.resolve();
  assert.equal(channel.onmessage, next);
  assert.deepEqual(messages, ['cancel:41']);
});
