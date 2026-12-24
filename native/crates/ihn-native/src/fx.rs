//! Family 3, op by op: decodes an effect record and starts it. The arguments, statuses and results of every op are the
//! ones of `host/entry.js`, `idb.js`, `fetch.js`, `pdf.js`, `peer.js` and `platform.js`.

use crate::blob::{Blob, Obj};
use crate::host::Core;
use crate::inbox::Msg;
use crate::net::Source;
use crate::store::{db, value, TxJob};
use ihn_app::abi::fx;
use ihn_app::store::sv::R;
use ihn_app::store::status;
use ihn_core::codec::{Reader, Writer};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::sync::Arc;

/// Results up to this size are read on the engine's thread when they are in memory already.
const SMALL: u64 = 64 << 10;

#[derive(Default)]
pub struct StoreFx {
    /// Operations of `TX_PART` records waiting for their `TX`; `None` once one was broken.
    parts: (u32, Vec<u8>, Vec<Blob>, bool),
    /// `OPEN`s under way: request → its timeout.
    opens: HashMap<u32, Option<(u64, u64)>>,
}

impl Core {
    /// Runs one effect; `None` when the record is malformed or the op does not exist.
    pub(crate) fn effect(&mut self, code: u8, payload: &[u8]) -> Option<()> {
        let mut r = Reader::new(payload);
        let r = &mut r;
        match code {
            fx::OBJ_RELEASE => drop(self.objs.release(r.u32()?)),
            fx::TEST_RESULT => self.test_result = Some(r.str()?.into()),
            fx::READY => self.ready = true,
            fx::TIMER_SET => {
                let (id, ms, repeat) = (r.u32()?, r.f64()?, r.u8()? != 0);
                let now = self.now();
                self.timers.set(id, ms, repeat, now);
            }
            fx::TIMER_CLEAR => self.timers.clear(r.u32()?),
            fx::RAF_REQUEST => self.timers.raf = true,
            fx::RAF_CANCEL => self.timers.raf = false,
            fx::IDLE_REQUEST => {
                let (id, timeout) = (r.u32()?, r.f64()?);
                let now = self.now();
                self.timers.idle(id, timeout, now);
            }
            fx::IDLE_CANCEL => self.timers.idle_cancel(r.u32()?),
            0x20..=0x26 => self.store_effect(code, r)?,
            0x30 => self.fetch(r)?,
            0x31 => self.fetch_abort(r.u32()?),
            0x38..=0x3e => self.blob_effect(code, r)?,
            0x50..=0x55 => self.pdf_effect(code, r)?,
            0x60..=0x67 => self.peer_effect(code, r)?,
            0x70..=0x72 => self.worker_effect(code, r)?,
            // No service worker and no Cache Storage: the only window is this version.
            0x73 => {
                let req = r.u32()?;
                self.io(req, 0, 0, br#"{"windows":1,"v6":1}"#);
            }
            0x74 => {
                let req = r.u32()?;
                self.io(req, 0, 0, &[]);
            }
            0x78 => self.digest(r)?,
            0x80 => {
                let (req, name, flags) = (r.u32()?, r.str()?, r.u8()?);
                self.shared.locks.request(&self.inbox, req, name, flags & 1 != 0, flags & 2 != 0);
            }
            0x81 => self.shared.locks.release(self.inbox.engine, r.u32()?),
            0x82 => {
                let (req, prefix) = (r.u32()?, r.str()?);
                let v = self.shared.locks.query(prefix).encode();
                self.io(req, 0, 0, &v);
            }
            0x90 => self.deflate(r)?,
            0xa0..=0xdf => self.system_effect(code, r)?,
            _ => return None,
        }
        Some(())
    }

    // ---- 3.2 store ----

    fn store_effect(&mut self, code: u8, r: &mut Reader) -> Option<()> {
        let engine = self.inbox.engine;
        match code {
            0x20 => {
                let (req, id, name, version, _blocked, timeout) = (r.u32()?, r.u32()?, r.str()?, r.u32()?, r.f64()?, r.f64()?);
                let stores = (0..r.u32()?).map(|_| r.str().map(String::from)).collect::<Option<Vec<_>>>()?;
                let timer = (timeout > 0.0).then(|| {
                    self.after(timeout, move |core| {
                        if core.store.opens.remove(&req).is_some() {
                            core.io(req, status::TIMEOUT, 0, b"open timed out");
                        }
                    })
                });
                self.store.opens.insert(req, timer);
                let inbox = self.inbox.clone();
                self.shared.open_db(engine, id, name, version, stores, Box::new(move |result| {
                    inbox.push(Msg::Call(Box::new(move |core| match core.store.opens.remove(&req) {
                        Some(timer) => {
                            if let Some(t) = timer {
                                core.forget(t);
                            }
                            match result {
                                Ok(()) => core.io(req, status::OK, 0, &[]),
                                Err(e) => core.io(req, e.0, 0, e.1.as_bytes()),
                            }
                        }
                        // A late success after the app gave up: do not keep the connection.
                        None if result.is_ok() => core.shared.close_db(core.inbox.engine, id),
                        None => {}
                    })));
                }));
            }
            0x21 => self.shared.close_db(engine, r.u32()?),
            0x22 => {
                let (req, db, flags, n) = (r.u32()?, r.u32()?, r.u8()?, r.u32()?);
                let (mut before, mut ops, mut blobs, mut broken) = (0, Vec::new(), Vec::new(), false);
                if flags & 4 != 0 {
                    (before, ops, blobs, broken) = std::mem::take(&mut self.store.parts);
                }
                broken |= !self.take_ops(r.buf, n, &mut ops, &mut blobs);
                if broken {
                    self.fail(req, "ihn: a stored file is gone or the operation is malformed");
                    return Some(());
                }
                let job = TxJob { write: flags & 1 != 0, durable: flags & 1 != 0 && !self.lazy(&ops, before + n), ops, n: before + n, blobs };
                let inbox = self.inbox.clone();
                self.shared.transact(engine, db, job, Box::new(move |result| inbox.push(Msg::Store { req, result })));
            }
            0x26 => {
                let n = r.u32()?;
                let (mut before, mut ops, mut blobs, broken) = std::mem::take(&mut self.store.parts);
                let ok = self.take_ops(r.buf, n, &mut ops, &mut blobs);
                before += n;
                self.store.parts = (before, ops, blobs, broken || !ok);
            }
            0x23 => {
                let (req, name) = (r.u32()?, r.str()?);
                let inbox = self.inbox.clone();
                self.shared.delete_db(name, Box::new(move |result| match result {
                    Ok(()) => inbox.io(req, status::OK, Vec::new()),
                    Err(e) => inbox.io(req, e.0, e.1.into_bytes()),
                }));
            }
            0x24 => {
                let (req, name, fields) = (r.u32()?, r.str()?, r.str()?);
                let inbox = self.inbox.clone();
                self.shared.v5_info(name, fields, Box::new(move |result| match result {
                    Ok(Some(v)) => inbox.io(req, status::OK, v.encode()),
                    Ok(None) => inbox.io(req, ihn_app::store::v5::MISSING, Vec::new()),
                    Err(e) => inbox.io(req, e.0, e.1.into_bytes()),
                }));
            }
            _ => {
                let (req, name, store) = (r.u32()?, r.str()?, r.str()?);
                let mut v = R(*r);
                let after = v.value()?;
                let (limit, max_bytes) = (v.0.u32()?, v.0.f64()?);
                let inbox = self.inbox.clone();
                self.shared.v5_read(name, store, after, limit, max_bytes, Box::new(move |result| match result.transpose() {
                    Some(result) => inbox.push(Msg::Store { req, result }),
                    None => inbox.io(req, ihn_app::store::v5::MISSING, Vec::new()),
                }));
            }
        }
        Some(())
    }

    /// Appends operations, exchanging the handles of their blobs for places in `blobs`: the app may release a handle
    /// right after this record.
    fn take_ops(&self, bytes: &[u8], n: u32, ops: &mut Vec<u8>, blobs: &mut Vec<Blob>) -> bool {
        let base = ops.len();
        ops.extend_from_slice(bytes);
        let mut at = Vec::new();
        if value::walk_ops(bytes, n, &mut |o| at.push(base + o)).is_none() {
            return false;
        }
        for o in at {
            let id = u32::from_le_bytes([ops[o], ops[o + 1], ops[o + 2], ops[o + 3]]);
            let Some(blob) = self.objs.blob(id) else { return false };
            ops[o..o + 4].copy_from_slice(&(db::NEW + blobs.len() as u32).to_le_bytes());
            blobs.push(blob.clone());
        }
        true
    }

    /// The catalog is a copy of what Drive has: losing its last writes in a power cut costs a refresh, so they do not
    /// wait for the disk. Everything else does, whatever durability the record asks for.
    fn lazy(&self, ops: &[u8], n: u32) -> bool {
        const CATALOG: u8 = 4;
        value::ops_stores(ops, n).iter().all(|s| *s == CATALOG)
    }

    // ---- 3.3 blobs, 3.8 digest, 3.10 deflate ----

    fn blob_effect(&mut self, code: u8, r: &mut Reader) -> Option<()> {
        match code {
            0x38 => {
                let (obj, mime, bytes) = (r.u32()?, r.str()?, r.bytes()?);
                self.objs.set(obj, Obj::Blob(Blob::mem(bytes.to_vec(), mime)));
            }
            0x39 => {
                let (obj, src, start, end, mime) = (r.u32()?, r.u32()?, r.f64()?, r.f64()?, r.str()?);
                if let Some(b) = self.objs.blob(src) {
                    let mut s = b.slice(start, end);
                    s.mime = if mime.is_empty() { b.mime.clone() } else { mime.to_ascii_lowercase() };
                    self.objs.set(obj, Obj::Blob(s));
                }
            }
            0x3a => {
                let (obj, mime) = (r.u32()?, r.str()?);
                let parts: Vec<Option<&Blob>> = (0..r.u32()?).map(|_| r.u32().map(|id| self.objs.blob(id))).collect::<Option<_>>()?;
                // Never send just the metadata when a PDF handle was lost.
                if let Some(parts) = parts.into_iter().collect::<Option<Vec<_>>>() {
                    let joined = Blob::concat(parts, mime);
                    self.objs.set(obj, Obj::Blob(joined));
                }
            }
            0x3b => {
                let (req, src, start, end) = (r.u32()?, r.u32()?, r.f64()?, r.f64()?);
                let Some(b) = self.objs.blob(src).map(|b| b.slice(start.max(0.0), end)) else {
                    self.fail(req, "No such blob");
                    return Some(());
                };
                if b.len() <= SMALL && !b.footprint().1 {
                    let data = b.read().unwrap_or_default();
                    self.io(req, 0, 0, &data);
                    return Some(());
                }
                let reply = self.reply(req);
                self.pool.run(move || match b.read() {
                    Ok(data) => reply.send(0, None, data),
                    Err(e) => reply.fail(e),
                });
            }
            0x3c => {
                let (req, src) = (r.u32()?, r.u32()?);
                let Some(b) = self.objs.blob(src).cloned() else {
                    self.fail(req, "No such blob");
                    return Some(());
                };
                let url = self.blob_url(b);
                self.io(req, 0, 0, url.as_bytes());
            }
            0x3d => drop(self.urls.remove(r.str()?)),
            _ => {
                let (req, src) = (r.u32()?, r.u32()?);
                let Some(b) = self.objs.blob(src) else {
                    self.fail(req, "No such blob");
                    return Some(());
                };
                let mut w = Writer::default();
                w.f64(b.len() as f64);
                w.str(&b.mime);
                w.str(&b.name);
                w.f64(b.modified);
                self.io(req, 0, 0, &w.buf);
            }
        }
        Some(())
    }

    /// `URL.createObjectURL(blob)`.
    pub(crate) fn blob_url(&mut self, blob: Blob) -> String {
        let url = format!("blob:https://inhousenotes.com/{:x}", self.number());
        self.urls.insert(url.clone(), blob);
        url
    }

    fn digest(&mut self, r: &mut Reader) -> Option<()> {
        let req = r.u32()?;
        let Source::Some(blob) = self.source(r)? else {
            self.fail(req, "No such blob");
            return Some(());
        };
        let hash = |b: &Blob| -> std::io::Result<Vec<u8>> {
            use sha2::Digest;
            let mut h = sha2::Sha256::new();
            b.copy_to(&mut h)?;
            Ok(h.finalize().to_vec())
        };
        if blob.len() <= SMALL && !blob.footprint().1 {
            let data = hash(&blob).unwrap_or_default();
            self.io(req, 0, 0, &data);
            return Some(());
        }
        let reply = self.reply(req);
        self.pool.run(move || match hash(&blob) {
            Ok(data) => reply.send(0, None, data),
            Err(e) => reply.fail(e),
        });
        Some(())
    }

    fn deflate(&mut self, r: &mut Reader) -> Option<()> {
        let (req, flags) = (r.u32()?, r.u8()?);
        let Source::Some(blob) = self.source(r)? else {
            self.fail(req, "No such blob");
            return Some(());
        };
        let (reply, temp) = (self.reply(req), self.shared.temp.clone());
        self.pool.run(move || match code_stream(&blob, flags) {
            Ok(data) if flags & 4 != 0 => {
                let size = (data.len() as f64).to_le_bytes().to_vec();
                reply.send(0, Some(spill(data, "", &temp)), size);
            }
            Ok(data) => reply.send(0, None, data),
            Err(e) => reply.fail(e),
        });
        Some(())
    }
}

/// A large result goes to a file, so that the memory of the engine only holds what is being worked on.
pub(crate) fn spill(data: Vec<u8>, mime: &str, temp: &Arc<crate::blob::Temp>) -> Blob {
    if data.len() > 4 << 20 {
        let path = temp.path();
        if std::fs::write(&path, &data).is_ok() {
            return Blob::file(crate::blob::BlobFile::temp(path), data.len() as u64, mime);
        }
        let _ = std::fs::remove_file(&path);
    }
    Blob::mem(data, mime)
}

/// `CompressionStream` / `DecompressionStream`: flags 1 inflate, 2 zlib wrapper (else raw).
fn code_stream(blob: &Blob, flags: u8) -> std::io::Result<Vec<u8>> {
    use flate2::{write, Compression};
    let input = blob.read()?;
    let mut out = Vec::new();
    if flags & 1 == 0 {
        if flags & 2 != 0 {
            let mut e = write::ZlibEncoder::new(&mut out, Compression::default());
            e.write_all(&input)?;
            e.finish()?;
        } else {
            let mut e = write::DeflateEncoder::new(&mut out, Compression::default());
            e.write_all(&input)?;
            e.finish()?;
        }
        return Ok(out);
    }
    // The browser refuses a truncated stream and bytes after its end.
    let used = if flags & 2 != 0 {
        let mut d = flate2::bufread::ZlibDecoder::new(&input[..]);
        d.read_to_end(&mut out)?;
        d.total_in()
    } else {
        let mut d = flate2::bufread::DeflateDecoder::new(&input[..]);
        d.read_to_end(&mut out)?;
        d.total_in()
    };
    if used != input.len() as u64 {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "Junk found after end of compressed data."));
    }
    Ok(out)
}
