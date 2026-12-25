//! The export worker (family 3.7, `host/export-worker.js`): `ihn_app::app::worker` on a thread of its own. The app
//! reads the Blobs through [`Host::blob`] and writes files in pieces; this file holds both.
//!
//! Messages are `[u8 role][u8 op][payload]` with an optional Blob. Role 1 (export): op 1 a Blob of a job, op 2 builds
//! → op 4 the PDF, op 8 cancels, op 9 → op 10 a paper template. Every other message brings at most one Blob: key 0.

use crate::blob::{Blob, BlobFile, BlobReader, Obj, Temp};
use crate::host::Core;
use crate::inbox::{Inbox, Msg};
use crate::platform::{op as ask, Args};
use ihn_app::abi::{chan, fam, fx, Node, OutBuf};
use ihn_app::export::assemble::LAST;
use ihn_app::{Ask, Host, IntlOp, LsOp, Metric, Rect};
use ihn_core::codec::{Reader, Writer};
use std::collections::HashMap;
use std::io::{self, Write};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc;
use std::sync::Arc;

const EXPORT: u8 = 1;
const BUILD: u8 = 2;
const BLOB: u8 = 1;
const BUILT: u8 = 4;
const CANCEL: u8 = 8;
const PAPER: u8 = 9;
const PAPER_DONE: u8 = 10;
/// Papers kept between saves, by size.
const PAPERS: usize = 6;

type Mail = (Vec<u8>, Option<Blob>);

/// The editor's end. Dropping it ends the thread after its current message.
pub struct Worker {
    mail: mpsc::Sender<Mail>,
    /// Builds up to this number are cancelled: the thread stops working on them and their results are dropped.
    retired: Arc<AtomicU32>,
    /// Tells the messages of a stopped worker from those of its successor.
    id: u64,
}

fn job_of(bytes: &[u8]) -> u32 { bytes.get(2..6).map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])) }

impl Core {
    pub(crate) fn worker_effect(&mut self, code: u8, r: &mut Reader) -> Option<()> {
        match code {
            fx::WORKER_START => {
                self.worker = None;
                let id = self.number();
                let (mail, inbox) = mpsc::channel();
                let retired = Arc::new(AtomicU32::new(0));
                let thread = Thread {
                    id,
                    out: OutBuf::default(),
                    local: None,
                    page: self.inbox.clone(),
                    temp: self.shared.temp.clone(),
                    platform: self.platform.clone(),
                    retired: retired.clone(),
                    jobs: HashMap::new(),
                    papers: Vec::new(),
                    last: None,
                    blobs: HashMap::new(),
                    file: None,
                    origin: self.origin,
                };
                let started = std::thread::Builder::new().name("ihn-export".into()).stack_size(8 << 20).spawn(move || thread.run(inbox));
                match started {
                    Ok(_) => self.worker = Some(Worker { mail, retired, id }),
                    Err(e) => self.message(chan::WORKER_ERROR, 0, e.to_string().as_bytes()),
                }
            }
            fx::WORKER_POST => {
                let (obj, bytes) = (r.u32()?, r.bytes()?);
                let blob = self.objs.blob(obj).cloned();
                if let Some(w) = &self.worker {
                    if bytes.starts_with(&[EXPORT, CANCEL]) {
                        w.retired.store(job_of(bytes), Ordering::Release);
                    }
                    let _ = w.mail.send((bytes.to_vec(), blob));
                }
            }
            _ => self.worker = None,
        }
        Some(())
    }

    /// A message of the worker thread, unless it was stopped or the build is no longer wanted.
    fn worker_message(&mut self, id: u64, bytes: Vec<u8>, blob: Option<Blob>) {
        let Some(w) = self.worker.as_ref().filter(|w| w.id == id) else { return };
        if bytes.starts_with(&[EXPORT, BUILT]) && job_of(&bytes) <= w.retired.load(Ordering::Acquire) {
            return;
        }
        let obj = blob.map_or(0, |b| self.objs.hold(Obj::Blob(b)));
        self.message(chan::WORKER, obj, &bytes);
    }
}

struct Thread {
    id: u64,
    out: OutBuf,
    /// The answer of the app for this file (`WORKER_LOCAL`).
    local: Option<Vec<u8>>,
    page: Arc<Inbox>,
    temp: Arc<Temp>,
    platform: Arc<dyn crate::platform::Platform>,
    retired: Arc<AtomicU32>,
    jobs: HashMap<u32, HashMap<u32, Blob>>,
    papers: Vec<((u32, u32), Blob)>,
    /// The last export made here (`ihn_app::export::assemble::LAST`).
    last: Option<Blob>,
    /// The Blobs of the running message.
    blobs: HashMap<u32, BlobReader>,
    /// The file being made, or why it cannot be.
    file: Option<io::Result<Output>>,
    origin: f64,
}

/// The app's worker functions only write records; there is no page here.
impl Host for Thread {
    fn out(&mut self) -> &mut OutBuf { &mut self.out }
    fn flush(&mut self) { self.apply() }
    fn rect(&mut self, _: Node) -> Rect { Rect::default() }
    fn metric(&mut self, _: Node, _: Metric) -> f64 { 0.0 }
    fn now(&self) -> f64 { crate::clock::monotonic_ms() - self.origin }
    fn time(&self) -> f64 { crate::clock::wall_ms() }
    fn random(&mut self, buf: &mut [u8]) {
        use std::io::Read;
        if std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(buf)).is_err() {
            panic!("/dev/urandom cannot be read");
        }
    }
    fn ls(&mut self, _: LsOp, _: &str, _: Option<&str>) -> Option<String> { None }
    fn intl(&mut self, _: IntlOp, _: &str) -> String { String::new() }
    fn log(&mut self, level: u32, msg: &str) { self.platform.log(level, msg) }
    fn ask(&mut self, _: Ask, _: &str) -> String { String::new() }
    fn blob(&mut self, key: u32, at: f64, buf: &mut [u8]) -> f64 {
        let Some(b) = self.blobs.get_mut(&key) else { return -1.0 };
        if buf.is_empty() || b.read_at(at as u64, buf).is_ok() { b.len as f64 } else { -1.0 }
    }
}

/// A file written in pieces to the directory of temporary Blobs.
struct Output {
    file: io::BufWriter<std::fs::File>,
    blob: Arc<BlobFile>,
    size: u64,
}

impl Output {
    fn new(temp: &Temp) -> io::Result<Output> {
        let blob = BlobFile::temp(temp.path());
        let file = std::fs::File::create(&blob.path)?;
        Ok(Output { file: io::BufWriter::with_capacity(256 << 10, file), blob, size: 0 })
    }
    fn write(&mut self, data: &[u8]) -> io::Result<()> {
        self.size += data.len() as u64;
        self.file.write_all(data)
    }
    fn finish(mut self, mime: &str) -> io::Result<Blob> {
        self.file.flush()?;
        Ok(Blob::file(self.blob, self.size, mime))
    }
}

impl Thread {
    fn run(mut self, mail: mpsc::Receiver<Mail>) {
        for (bytes, blob) in mail {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.handle(&bytes, blob)));
            self.blobs.clear();
            self.file = None;
            if result.is_err() {
                self.out.w.buf.clear();
                self.local = None;
                self.page.push(Msg::Message { chan: chan::WORKER_ERROR, obj: None, data: b"Worker failed".to_vec() });
            }
        }
    }

    fn post(&self, bytes: Vec<u8>, blob: Option<Blob>) {
        let id = self.id;
        self.page.push(Msg::Call(Box::new(move |core| core.worker_message(id, bytes, blob))));
    }

    /// `[role][op][u32 job][u8 ok]` + tail.
    fn answer(&self, op: u8, job: u32, ok: bool, tail: &[u8], blob: Option<Blob>) { self.post(answer(op, job, ok, tail), blob) }

    fn gone(&self, job: u32) -> bool { job <= self.retired.load(Ordering::Acquire) }

    /// Runs the app's side of the worker.
    fn call(&mut self, bytes: &[u8]) {
        ihn_app::app::worker(self, bytes);
        self.apply();
    }

    fn apply(&mut self) {
        let buf = std::mem::take(&mut self.out.w.buf);
        let mut r = Reader::new(&buf);
        while let (Some(family), Some(code), Some(p)) = (r.u8(), r.u8(), r.bytes()) {
            let mut p = Reader::new(p);
            if family == fam::FX {
                match code {
                    fx::WORKER_LOCAL => self.local = Some(p.buf.to_vec()),
                    fx::WORKER_PART => self.piece(|_, out| out.write(p.buf)),
                    fx::WORKER_COPY => {
                        if let (Some(key), Some(at), Some(len)) = (p.u32(), p.f64(), p.f64()) {
                            self.piece(|blobs, out| copy(blobs.get_mut(&key), at as u64, len as u64, out));
                        }
                    }
                    fx::WORKER_BLOB => {
                        if let (Some(mime), Some(data), Some(msg)) = (p.str(), p.bytes(), p.bytes()) {
                            self.finish(mime, data, msg);
                        }
                    }
                    fx::WORKER_POST => {
                        if let (Some(_), Some(msg)) = (p.u32(), p.bytes()) {
                            self.file = None;
                            self.post(msg.to_vec(), None);
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    /// Adds to the file being made. After a failure the rest is dropped, and `finish` tells.
    fn piece(&mut self, write: impl FnOnce(&mut HashMap<u32, BlobReader>, &mut Output) -> io::Result<()>) {
        let file = self.file.get_or_insert_with(|| Output::new(&self.temp));
        if let Ok(out) = file {
            if let Err(e) = write(&mut self.blobs, out) {
                *file = Err(e);
            }
        }
    }

    /// The file is complete: pieces + `data`.
    fn finish(&mut self, mime: &str, data: &[u8], msg: &[u8]) {
        let blob = match self.file.take() {
            None => Ok(crate::fx::spill(data.to_vec(), mime, &self.temp)),
            Some(file) => file.and_then(|mut out| out.write(data).and_then(|()| out.finish(mime))),
        };
        match blob {
            Ok(b) => {
                if msg.starts_with(&[EXPORT, BUILT]) {
                    self.last = Some(b.clone());
                }
                self.post(msg.to_vec(), Some(b))
            }
            Err(e) => {
                self.platform.log(2, &format!("A file cannot be written: {e}"));
                if msg.starts_with(&[EXPORT, BUILT]) {
                    self.answer(BUILT, job_of(msg), false, e.to_string().as_bytes(), None);
                } else {
                    // What the page expects without a file is the same as after a failure of the worker.
                    self.page.push(Msg::Message { chan: chan::WORKER_ERROR, obj: None, data: e.to_string().into_bytes() });
                }
            }
        }
    }

    fn handle(&mut self, bytes: &[u8], blob: Option<Blob>) {
        match bytes {
            [EXPORT, CANCEL, ..] => drop(self.jobs.remove(&job_of(bytes))),
            [EXPORT, PAPER, ..] => self.paper(bytes),
            [EXPORT, BLOB, ..] => {
                let mut r = Reader::new(&bytes[2..]);
                if let (Some(job), Some(key)) = (r.u32(), r.u32()) {
                    self.jobs.entry(job).or_default().extend(blob.map(|b| (key, b)));
                }
            }
            [EXPORT, BUILD, ..] => {
                let job = job_of(bytes);
                let files = self.jobs.remove(&job).unwrap_or_default();
                if !self.gone(job) {
                    let last = self.last.take().map(|b| (LAST, BlobReader::new(&b)));
                    self.blobs = files.iter().map(|(k, b)| (*k, BlobReader::new(b))).chain(last).collect();
                    self.call(bytes);
                }
            }
            _ => {
                self.blobs.extend(blob.map(|b| (0, BlobReader::new(&b))));
                self.call(bytes);
                self.local = None;
            }
        }
    }

    /// Draws a page template once per size and keeps the JPEG.
    fn paper(&mut self, bytes: &[u8]) {
        let mut r = Reader::new(&bytes[2..]);
        let (Some(job), Some(key), Some(w), Some(h)) = (r.u32(), r.u32(), r.u32(), r.u32()) else { return };
        if self.gone(job) {
            return;
        }
        let mut blob = self.papers.iter().find(|p| p.0 == (w, h)).map(|p| p.1.clone());
        if blob.is_none() {
            self.call(bytes);
            if let Some(batch) = self.local.take() {
                blob = self.encode(batch);
            }
            if let Some(b) = &blob {
                if self.papers.len() >= PAPERS {
                    self.papers.remove(0);
                }
                self.papers.push(((w, h), b.clone()));
            }
        }
        if self.gone(job) {
            return;
        }
        let ok = blob.is_some();
        self.jobs.entry(job).or_default().extend(blob.map(|b| (key, b)));
        self.answer(PAPER_DONE, job, ok, &key.to_le_bytes(), None);
    }

    /// The platform draws the batch (`[u32 length][commands]`) and encodes it.
    fn encode(&self, batch: Vec<u8>) -> Option<Blob> {
        let (tx, rx) = mpsc::channel();
        self.page.push(Msg::Call(Box::new(move |core| {
            core.ask(ask::CANVAS_ENCODE, Args(batch), move |_, code, data| {
                let _ = tx.send((code == 0 && data.starts_with(&[0xff, 0xd8])).then_some(data));
            });
        })));
        // The sender goes away with the engine, so this cannot wait for ever.
        rx.recv().ok().flatten().map(|data| Blob::mem(data, "image/jpeg"))
    }

}

fn copy(from: Option<&mut BlobReader>, mut at: u64, mut len: u64, out: &mut Output) -> io::Result<()> {
    let from = from.ok_or(io::ErrorKind::NotFound)?;
    let mut buf = vec![0; len.min(256 << 10) as usize];
    while len > 0 {
        let n = len.min(buf.len() as u64) as usize;
        from.read_at(at, &mut buf[..n])?;
        out.write(&buf[..n])?;
        at += n as u64;
        len -= n as u64;
    }
    Ok(())
}

fn answer(op: u8, job: u32, ok: bool, tail: &[u8]) -> Vec<u8> {
    let mut w = Writer::default();
    w.raw(&[EXPORT, op]);
    w.u32(job);
    w.u8(ok as u8);
    w.raw(tail);
    w.buf
}
