// git show 5d8465b:host/idb.js > /tmp/old-idb.js
// IHN_CHROMIUM=/usr/bin/chromium node tests/v6/perf/journal-write.mjs /tmp/old-idb.js
// Exercise both transaction executors against real, disposable IndexedDB databases.
import { compareIdb } from './idb-compare.mjs';

console.log(JSON.stringify(await compareIdb(process.argv[2], measure, { rate: 4 })));

async function measure() {
  const create = async name => {
    const { default: install } = await import('/' + name + '.js');
    let complete;
    const commands = install({ io: (id, status, unused, bytes) => complete(status, bytes) });
    const call = (op, args, expected = 0) => new Promise((resolve, reject) => {
      complete = (status, data) => status === expected ? resolve(data) : reject(new Error('IDB status ' + status));
      let i = 0;
      const next = () => args[i++];
      commands[0x300 | op]({ u8: next, u32: next, f64: next, str: next, copy: next });
    });
    await call(0x20, [1, 1, name, 1, 1000, 5000, 2, 'docs', 'ops']);
    return (ops, status) => call(0x22, [2, 1, 1, ops.length, ...ops.flat()], status);
  };
  const clients = { before: await create('before'), after: await create('after') };
  const key = i => [7, 3, 5, 'file', 5, 'actor', 4, i];
  const put = (i, bytes, add = 0) => [2, 1, add, ...key(i), 6, bytes];
  const get = i => [1, 1, ...key(i)];
  const patch = i => [6, 0, 5, 'file', 2, 2, 2, 'seq', 'actor', 4, i, 2, 'flags', 'export_pending', 3];
  const check = (v, message) => { if (!v) throw new Error(message); };
  const sample = new Uint8Array(512).fill(42);
  const stats = [];
  const median = rows => +rows.sort((a,b) => a - b)[Math.floor(rows.length / 2)].toFixed(2);
  for (const n of [1, 64, 1024]) {
    const results = { before: [], after: [] };
    const inputs = Array.from({ length: n }, (_, i) => put(i, sample));
    const ops = [...inputs, patch(n), get(n - 1)];
    for (let k = 0; k < 10; k++) {
      for (const name of k % 2 ? ['after', 'before'] : ['before', 'after']) {
        const start = performance.now();
        const reply = await clients[name](ops);
        const ms = performance.now() - start;
        if (k) results[name].push(ms);
        const existed = k > 0 || n > 1;
        check(reply.subarray(0, n).every(x => x === 0) && reply[n] === (existed ? 3 : 2), 'Wrong result positions');
        check(reply.length === n + 6 + sample.length && reply.at(-1) === 42, 'Bad read after write');
      }
    }
    stats.push({ n, before: median(results.before), after: median(results.after) });
  }
  // An incoming queue and a local pen append share stores even on
  // separate connections. Measure when the second write can commit.
  const writers = { before: await create('before'), after: await create('after') };
  const incoming = Array.from({ length: 1024 }, (_, i) => put(i, sample));
  const local = { before: [], after: [] };
  for (let k = 0; k < 6; k++) {
    for (const name of k % 2 ? ['after', 'before'] : ['before', 'after']) {
      const queued = clients[name](incoming);
      const start = performance.now();
      const seq = 2000 + k;
      const reply = await writers[name]([put(seq, sample, 1), patch(seq)]);
      const ms = performance.now() - start;
      if (k) local[name].push(ms);
      check(reply.length === 2 && reply[0] === 0 && reply[1] === 3, 'Local append failed');
      check((await queued).length === incoming.length, 'Incomplete import');
    }
  }
  stats.push({ n: 'localBehind1024', before: median(local.before), after: median(local.after) });
  // Count callback registrations separately to keep the timer clean.
  // Read-modify-write still needs its get. Each group of blind writes
  // uses at most one continuation and reports to Rust only on commit.
  const proto = IDBRequest.prototype;
  const descriptor = Object.getOwnPropertyDescriptor(proto, 'onsuccess');
  let handlers = 0;
  Object.defineProperty(proto, 'onsuccess', {
    ...descriptor,
    set(fn) { handlers++; descriptor.set.call(this, fn); }
  });
  try {
    const counts = { n: 'callbacksFor1024' };
    for (const [name, client] of Object.entries(clients)) {
      handlers = 0;
      const reply = await client([...incoming, patch(1024), get(1023)]);
      check(reply[1024] === 3 && reply.at(-1) === 42, 'Lost a result');
      counts[name] = handlers;
    }
    stats.push(counts);
  } finally {
    Object.defineProperty(proto, 'onsuccess', descriptor);
  }
  for (const client of Object.values(clients)) {
    // Duplicate in the middle must abort earlier and later inserts and leave the old value intact.
    const writes = Array.from({ length: 70 }, (_, i) => put(1100 + i, sample, 1));
    writes.splice(38, 0, put(0, new Uint8Array([99]), 1));
    await client(writes, -7);
    const reply = await client([get(1100), get(1137), get(1138), get(1169), get(0)]);
    check(reply.subarray(0, 4).every(x => x === 0) && reply.length === 9 + sample.length && reply.at(-1) === 42, 'Incomplete rollback');
    // A failure at a yield boundary must also suppress every later group.
    const large = new Uint8Array(65536);
    await client([put(1200, large, 1), put(0, large, 1), put(1201, large, 1)], -7);
    check((await client([get(1200), get(1201)])).join() === '0,0', 'Partial chunk write');
  }
  // Compare every key, value and sequence marker, including the late
  // patch(1024) after the local writer advanced to 2005.
  const scan = [[1, 0, 5, 'file'], [4, 1, 0, 0, 0]];
  const original = await clients.before(scan);
  const updated = await clients.after(scan);
  check(original.length === updated.length && original.every((v, i) => updated[i] === v), 'Final journal differs');
  return stats;
}
