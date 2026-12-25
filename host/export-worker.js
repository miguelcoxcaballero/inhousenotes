// Export worker (ARCHITECTURE §12): a second instance of ihn.wasm with its own memory, created by host/entry.js
// (effect family 3.7), and one more by host/pdf.js to read files. Every message is `{bytes, obj}` with bytes =
// `[u8 role][payload]`. Rust does the work (rust/crates/ihn-app: doc/v5open.rs role 0, export/pdf.rs role 1, doc/
// versions.rs role 2, doc/pdfread.rs role 3); this file holds the Blobs, reads the pieces Rust asks for, collects the
// pieces of the file it makes and encodes the paper backgrounds. Classic script: `new Worker(url)`.
'use strict';

const encoder = new TextEncoder(), decoder = new TextDecoder();
const WORKER = 8;
const ROLE_EXPORT = 1, OP_BLOB = 1, OP_BUILD = 2, OP_BUILT = 4, OP_CANCEL = 8, OP_PAPER = 9, OP_PAPER_DONE = 10, OP_HELLO = 11;
let pdfBlobs = false; // Older open tabs expect inline PDF bytes.
// The last export made here (assemble.rs `LAST`): the next one copies the ink of the pages that did not change.
const LAST = 0xffffffff;
let lastPdf = null;
let retiredPdf = 0; // build IDs increase across sessions in the same window
const jobs = new Map(); // export job → Map(key → Blob)
let ex = null, memory = null, version = '', ready = null, local = null;

const u8 = (ptr, len) => new Uint8Array(memory.buffer, ptr, len);
const view = () => new DataView(memory.buffer);

function reader(bytes, at) {
  const v = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  let p = at;
  const r = {
    u8: () => v.getUint8(p++),
    u32: () => { const x = v.getUint32(p, true); p += 4; return x; },
    f64: () => { const x = v.getFloat64(p, true); p += 8; return x; },
    bin: () => { const n = v.getUint32(p, true); p += 4 + n; return bytes.subarray(p - n, p); },
    str: () => decoder.decode(r.bin()),
    rest: () => bytes.subarray(p)
  };
  return r;
}

// ---- Blobs in and out ---------------------------------------------------------------------------------------------

const files = new FileReaderSync();
let blobs = new Map(); // of the running message
// The file being made. Finished pieces become Blobs of a few megabytes at once: the browser keeps those outside the
// memory of this process. Bytes copied from a source are read rather than sliced, so that the result does not depend
// on a Blob whose backing the page may drop.
const PIECE = 4 << 20;
let parts = [], pending = [], held = 0;

function part(bytes) {
  pending.push(bytes);
  held += bytes.byteLength;
  if (held < PIECE) return;
  parts.push(new Blob(pending));
  pending = [];
  held = 0;
}

// Every read of a Blob is a round trip to the browser process: streams that follow each other in a source, page after
// page of images, come from one read of a piece.
let ahead = { blob: null, at: 0, bytes: new Uint8Array(0) }, last = { blob: null, end: 0 };
const NEAR = 64 << 10;

function copy(blob, at, len) {
  const next = last.blob === blob && at >= last.end && at - last.end < NEAR;
  last = { blob, end: at + len };
  for (let p = at; p < at + len;) {
    let from = p - ahead.at;
    if (ahead.blob !== blob || from < 0 || from >= ahead.bytes.length) {
      const end = next ? p + PIECE : Math.min(at + len, p + PIECE);
      ahead = { blob, at: p, bytes: new Uint8Array(files.readAsArrayBuffer(blob.slice(p, end))) };
      from = 0;
      if (!ahead.bytes.length) throw new Error('The file could not be read');
    }
    const piece = ahead.bytes.subarray(from, from + at + len - p);
    part(piece);
    p += piece.length;
  }
}

function read(r) {
  const blob = blobs.get(r.u32()), at = r.f64(), size = r.u32(), ptr = r.u32(), len = r.u32();
  let ok = !!blob;
  if (ok && len) {
    try { u8(ptr, len).set(new Uint8Array(files.readAsArrayBuffer(blob.slice(at, at + len)))); } catch { ok = false; }
  }
  view().setFloat64(size, ok ? blob.size : -1, true);
}

// The out-buffer of the worker instance (abi.rs `fx`): 0x56 = read a piece of a Blob now; 0x57/0x58 = the next piece
// of the file; 0x75 `str type, bytes data, bytes msg` → post `{bytes: msg, obj: Blob}`; 0x71 `u32 obj, bytes` → post
// `{bytes}`; 0x76 = an answer for this file (`local`).
function flush() {
  const base = ex.ihn_out_ptr(), out = u8(base, ex.ihn_out_len());
  for (let p = 0; p < out.length;) {
    const op = out[p + 1], size = view().getUint32(base + p + 2, true), r = reader(out.subarray(p + 6, p + 6 + size), 0);
    p += 6 + size;
    if (op === 0x56) read(r);
    else if (op === 0x57) part(r.rest().slice());
    else if (op === 0x58) copy(blobs.get(r.u32()), r.f64(), r.f64());
    else if (op === 0x76) local = r.rest().slice();
    else if (op === 0x75) {
      const type = r.str(), obj = new Blob([...parts, ...pending, r.bin()], { type });
      const message = r.bin().slice();
      if (message[0] === ROLE_EXPORT && message[1] === OP_BUILT) lastPdf = obj;
      post(message, obj);
    } else if (op === 0x71) {
      r.u32();
      post(r.bin().slice());
    }
  }
  ex.ihn_out_reset();
}

function post(bytes, obj) {
  if (obj && !pdfBlobs && bytes[0] === ROLE_EXPORT && bytes[1] === OP_BUILT) {
    const data = new Uint8Array(files.readAsArrayBuffer(obj)), all = new Uint8Array(7 + data.length);
    all.set(bytes.subarray(0, 7));
    all.set(data, 7);
    [bytes, obj] = [all, undefined];
  }
  self.postMessage({ bytes, obj }, [bytes.buffer]);
}

// ---- the module ---------------------------------------------------------------------------------------------------

function call(fn, bytes) {
  [parts, pending, held] = [[], [], 0];
  const ptr = ex.ihn_alloc(bytes.length);
  u8(ptr, bytes.length).set(bytes);
  try { fn(ptr, bytes.length); } finally { ex.ihn_free(ptr, bytes.length); }
  flush();
  [parts, pending, held] = [[], [], 0];
  ahead = { blob: null, at: 0, bytes: new Uint8Array(0) };
  last = { blob: null, end: 0 };
}

const env = {
  host_flush: () => flush(),
  host_rect: () => {},
  host_metric: () => 0,
  host_now: () => performance.now(),
  host_time: () => Date.now(),
  host_random: (ptr, len) => { crypto.getRandomValues(u8(ptr, len)); },
  host_ls: () => -1,
  host_intl: () => -1,
  host_log: (level, ptr, len) => console[['debug', 'info', 'warn', 'error'][level] || 'log'](decoder.decode(u8(ptr, len)))
};

async function start(module, module2) {
  // 6.2: the second part of ihn.wasm (scripts/split-wasm.mjs), instantiated against this instance when first needed.
  let second = null;
  env.host_split = () => { second ||= new WebAssembly.Instance(module2, { env, p: ex }); };
  const instance = await WebAssembly.instantiate(module, { env });
  ex = instance.exports;
  memory = ex.memory;
  // Config (abi.rs `Config`): four empty strings, flags = WORKER (Rust creates no `App` then), zeros.
  const config = new Uint8Array(48);
  config[16] = WORKER;
  call(ex.ihn_init, config);
}

async function init(module, module2) {
  await start(module, module2);
  // A tab opened before this script was published hands over the module of its own release, which cannot make PDFs
  // without pdf-lib. It does not know this question; the published module is loaded instead.
  if (current()) return;
  const compile = async path => WebAssembly.compile(await (await fetch(new URL(path, self.location.href), { cache: 'no-cache' })).arrayBuffer());
  await start(...await Promise.all(['../wasm/ihn.wasm', '../wasm/ihn-2.wasm'].map(compile)));
  if (!current()) throw new Error('The export worker is of another release');
}

function current() {
  local = null;
  call(ex.ihn_worker, answer(OP_HELLO, 0, true));
  const yes = !!local;
  local = null;
  return yes;
}

// ---- export role: jobs, cancellation, paper -------------------------------------------------------------------------

function answer(op, job, ok, tail) {
  const out = new Uint8Array(7 + (tail ? tail.length : 0)), v = new DataView(out.buffer);
  out[0] = ROLE_EXPORT; out[1] = op; v.setUint32(2, job, true); out[6] = ok ? 1 : 0;
  if (tail) out.set(tail, 7);
  return out;
}

// Keep only compressed paper between saves. A job with several page sizes draws one at a
// time so high-quality export never needs a full-size canvas per size simultaneously.
const paperJpegs = new Map();
let paperQueue = Promise.resolve();
async function encodePaper(bytes, job) {
  const { default: install } = await import(`./canvas.js?v=${version}`);
  if (job <= retiredPdf) return null;
  call(ex.ihn_worker, bytes);
  const batch = local;
  local = null;
  if (!batch) return null;
  const dv = new DataView(batch.buffer, batch.byteOffset, batch.byteLength);
  return new Promise(resolve => {
    const host = {
      offscreen: true, view: () => dv, u8: (p, n) => batch.subarray(p, p + n),
      hold: blob => blob, io: (_, status, blob) => resolve(status === 0 ? blob : null)
    };
    install(host)[2 << 8 | 1]({ p: 4 });
  });
}

function keep(job, key, blob) {
  if (!jobs.has(job)) jobs.set(job, new Map());
  jobs.get(job).set(key, blob);
}

async function paper(bytes) {
  const r = reader(bytes, 2), job = r.u32(), key = r.u32(), size = `${r.u32()}x${r.u32()}`;
  if (job <= retiredPdf) return;
  let blob = paperJpegs.get(size);
  if (!blob && typeof OffscreenCanvas === 'function') {
    try {
      const result = await encodePaper(bytes, job);
      if (result?.size && result.type === 'image/jpeg') {
        if (paperJpegs.size >= 6) paperJpegs.delete(paperJpegs.keys().next().value);
        paperJpegs.set(size, result);
        blob = result;
      }
    } catch { /* use the editor canvas on browsers without worker 2D or JPEG support */ }
  }
  if (job <= retiredPdf) return;
  if (blob) keep(job, key, blob);
  post(answer(OP_PAPER_DONE, job, !!blob, bytes.subarray(6, 10)));
}

function build(bytes) {
  const job = reader(bytes, 2).u32();
  blobs = jobs.get(job) || new Map();
  jobs.delete(job);
  if (job <= retiredPdf) return;
  if (lastPdf) blobs.set(LAST, lastPdf);
  lastPdf = null;
  try {
    call(ex.ihn_worker, bytes);
  } catch (error) {
    // A trap (out of memory) ends the module; the page starts a new worker after an uncaught error.
    console.warn('PDF export failed:', error);
    post(answer(OP_BUILT, job, false, encoder.encode(String(error?.message || error))));
    throw error;
  }
}

self.onmessage = event => {
  const data = event.data || {};
  if (data.type === 'init') {
    version = data.version || '';
    pdfBlobs = data.pdfBlobs === true;
    ready = init(data.module, data.module2);
    return;
  }
  const bytes = data.bytes instanceof Uint8Array ? data.bytes : new Uint8Array(data.bytes || 0);
  ready.then(() => {
    if (bytes[0] === ROLE_EXPORT) {
      if (bytes[1] === OP_CANCEL) {
        retiredPdf = reader(bytes, 2).u32();
        jobs.delete(retiredPdf);
        return;
      }
      if (bytes[1] === OP_PAPER) {
        paperQueue = paperQueue.then(() => paper(bytes));
        return paperQueue;
      }
      if (bytes[1] === OP_BLOB) {
        const r = reader(bytes, 2);
        if (data.obj) keep(r.u32(), r.u32(), data.obj);
        return;
      }
      if (bytes[1] === OP_BUILD) return build(bytes);
    }
    // Every other message brings at most one Blob: key 0.
    blobs = new Map(data.obj ? [[0, data.obj]] : []);
    call(ex.ihn_worker, bytes);
    blobs.clear();
    // An uncaught error reaches the page as the worker's `error` event (CHAN.WORKER_ERROR).
  }).catch(error => setTimeout(() => { throw error; }));
};
