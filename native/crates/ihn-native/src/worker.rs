//! The export worker (family 3.7, `host/export-worker.js`): `ihn_app::app::worker` on a thread of its own, with the
//! PDF work of its plans done by `ihn-pdf`.
//!
//! Messages are `[u8 role][u8 op][payload]` with an optional Blob. Role 0 (5.x import): op 1 runs in the app, op 2
//! strips overlays. Role 1 (export): op 1 a Blob of a job, op 2 the plan → op 4 the PDF, op 5 → op 6 the rebuilt
//! source, op 8 cancels, op 9 → op 10 a paper template.

use crate::blob::{Blob, BlobFile, Obj, Temp};
use crate::host::Core;
use crate::inbox::{Inbox, Msg};
use crate::pdf::BlobSource;
use crate::platform::{op as ask, Args};
use ihn_app::abi::{chan, fam, fx, Node, OutBuf};
use ihn_app::{Ask, Host, IntlOp, LsOp, Metric, Rect};
use ihn_core::codec::{Reader, Writer};
use ihn_pdf::{Builder, Form, Info, Keywords, Overlay, Pdf, Placement, StripInk, Use};
use std::collections::HashMap;
use std::io::Write;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc;
use std::sync::Arc;

const IMPORT: u8 = 0;
const EXPORT: u8 = 1;
const STRIP: u8 = 2;
const BLOB: u8 = 1;
const BUILT: u8 = 4;
const REBUILD: u8 = 5;
const REBUILT: u8 = 6;
const META: u8 = 7;
const CANCEL: u8 = 8;
const PAPER: u8 = 9;
const PAPER_DONE: u8 = 10;
/// Papers kept between saves, by size.
const PAPERS: usize = 6;
const INK: &str = "IHN6Ink";
const PDF: &str = "application/pdf";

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
}

type Res<T> = Result<T, String>;
fn text(e: impl std::fmt::Display) -> String { e.to_string() }
fn short() -> String { "The export plan is incomplete".into() }

/// A PDF being written to a temporary file.
struct Output {
    file: Option<std::io::BufWriter<std::fs::File>>,
    blob: Arc<BlobFile>,
    failed: Option<String>,
}

impl Output {
    fn new(temp: &Temp) -> Res<Output> {
        let blob = BlobFile::temp(temp.path());
        let file = std::fs::File::create(&blob.path).map_err(text)?;
        Ok(Output { file: Some(std::io::BufWriter::with_capacity(256 << 10, file)), blob, failed: None })
    }
    fn finish(mut self, size: u64) -> Res<Blob> {
        if let (None, Some(mut f)) = (&self.failed, self.file.take()) {
            if let Err(e) = f.flush() {
                self.failed = Some(e.to_string());
            }
        }
        match self.failed {
            Some(e) => Err(e),
            None => Ok(Blob::file(self.blob, size, PDF)),
        }
    }
}

impl ihn_pdf::Sink for Output {
    fn write(&mut self, data: &[u8]) {
        if let (None, Some(f)) = (&self.failed, &mut self.file) {
            if let Err(e) = f.write_all(data) {
                self.failed = Some(e.to_string());
            }
        }
    }
}

impl Thread {
    fn run(mut self, mail: mpsc::Receiver<Mail>) {
        for (bytes, blob) in mail {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.handle(&bytes, blob)));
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
            match (family, code) {
                (fam::FX, fx::WORKER_LOCAL) => self.local = Some(p.buf.to_vec()),
                (fam::FX, fx::WORKER_BLOB) => {
                    if let (Some(mime), Some(data), Some(msg)) = (p.str(), p.bytes(), p.bytes()) {
                        self.post(msg.to_vec(), Some(crate::fx::spill(data.to_vec(), mime, &self.temp)));
                    }
                }
                (fam::FX, fx::WORKER_POST) => {
                    if let (Some(_), Some(msg)) = (p.u32(), p.bytes()) {
                        self.post(msg.to_vec(), None);
                    }
                }
                _ => {}
            }
        }
    }

    fn handle(&mut self, bytes: &[u8], blob: Option<Blob>) {
        let mut r = Reader::new(bytes.get(2..).unwrap_or(&[]));
        match (bytes.first(), bytes.get(1)) {
            (Some(&IMPORT), Some(&STRIP)) => {
                let req = r.u32().unwrap_or(0);
                let out = blob.ok_or_else(short).and_then(|b| self.strip(&mut r, &b)).unwrap_or_else(|e| {
                    self.platform.log(2, &format!("stripOverlaysFromPdfBytes failed: {e}"));
                    None
                });
                let mut w = Writer::default();
                w.raw(&[IMPORT, STRIP]);
                w.u32(req);
                w.u8(out.is_some() as u8);
                w.f64(out.as_ref().map_or(0.0, |b| b.len() as f64));
                self.post(w.buf, out);
            }
            (Some(&EXPORT), Some(&CANCEL)) => drop(self.jobs.remove(&job_of(bytes))),
            (Some(&EXPORT), Some(&PAPER)) => self.paper(bytes),
            (Some(&EXPORT), Some(&BLOB)) => {
                if let (Some(job), Some(key)) = (r.u32(), r.u32()) {
                    let files = self.jobs.entry(job).or_default();
                    files.extend(blob.map(|b| (key, b)));
                }
            }
            (Some(&EXPORT), Some(&REBUILD)) => {
                let job = job_of(bytes);
                let out = blob.ok_or_else(short).and_then(|b| self.rebuild(&mut r, &b)).inspect_err(|e| self.platform.log(2, &format!("Source rebuild failed: {e}"))).ok();
                self.answer(REBUILT, job, out.is_some(), &[], out);
            }
            _ => {
                self.call(bytes);
                if let Some(plan) = self.local.take() {
                    self.assemble(&plan);
                }
            }
        }
    }

    fn strip(&self, r: &mut Reader, blob: &Blob) -> Res<Option<Blob>> {
        let mut refs = Vec::new();
        for _ in 0..r.u32().ok_or_else(short)? {
            let (page, named) = (r.u32().ok_or_else(short)?, r.u8().ok_or_else(short)? != 0);
            refs.push((page as usize, if named { Overlay::Name(r.str().ok_or_else(short)?.into()) } else { Overlay::Number(r.u32().ok_or_else(short)?) }));
        }
        let mut source = BlobSource::new(blob);
        let mut pdf = Pdf::open(&mut source).map_err(text)?;
        let mut out = Output::new(&self.temp)?;
        let (size, removed) = ihn_pdf::strip(&mut pdf, &mut out, &refs).map_err(text)?;
        let blob = out.finish(size)?;
        Ok((removed > 0).then_some(blob))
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

    fn assemble(&mut self, plan: &[u8]) {
        let mut r = Reader::new(plan);
        let Some(job) = r.take(2).and_then(|_| r.u32()) else { return };
        let files = self.jobs.remove(&job).unwrap_or_default();
        if self.gone(job) {
            return;
        }
        match self.build(job, &mut r, &files) {
            Ok(Some(blob)) => self.answer(BUILT, job, true, &(blob.len() as u32).to_le_bytes(), Some(blob)),
            Ok(None) => {}
            Err(_) if self.gone(job) => {}
            Err(e) => {
                self.platform.log(2, &format!("PDF export failed: {e}"));
                self.answer(BUILT, job, false, e.as_bytes(), None);
            }
        }
    }

    /// `assemble` of `host/export-worker.js`; `None`: cancelled.
    fn build(&mut self, job: u32, r: &mut Reader, files: &HashMap<u32, Blob>) -> Res<Option<Blob>> {
        struct Page<'a> {
            w: f64,
            h: f64,
            draw: u8,
            key: u32,
            size: (f64, f64),
            content: &'a str,
            images: Vec<u32>,
        }
        let plan = (|| {
            let ink = r.str()?;
            let states = (0..r.u32()?).map(|_| Some((r.str()?, r.f64()?, r.str()?))).collect::<Option<Vec<_>>>()?;
            let sources = (0..r.u32()?)
                .map(|_| Some((r.u32()?, (0..r.u32()?).map(|_| Some((r.u32()? as usize, r.u32()? as usize))).collect::<Option<Vec<_>>>()?)))
                .collect::<Option<Vec<_>>>()?;
            let pages = (0..r.u32()?)
                .map(|_| {
                    Some(Page {
                        w: r.f64()?,
                        h: r.f64()?,
                        draw: r.u8()?,
                        key: r.u32()?,
                        size: (r.f64()?, r.f64()?),
                        content: r.str()?,
                        images: (0..r.u32()?).map(|_| r.u32()).collect::<Option<_>>()?,
                    })
                })
                .collect::<Option<Vec<_>>>()?;
            let attach = (0..r.u32()?).map(|_| Some((r.str()?, r.u32()?))).collect::<Option<Vec<_>>>()?;
            Some((ink, states, sources, pages, attach))
        })();
        let Some((ink, states, sources, pages, attach)) = plan else { return Err(short()) };
        let snapshot = r.buf;
        let file = |key: u32| files.get(&key).ok_or("A file of the export is missing");
        let mut output = Output::new(&self.temp)?;
        let mut out = Builder::new(&mut output, pages.len());
        out.states(&states);
        for (key, uses) in &sources {
            if self.gone(job) {
                return Ok(None);
            }
            let mut source = BlobSource::new(file(*key)?);
            let mut pdf = Pdf::open(&mut source).map_err(text)?;
            let uses: Vec<Use> = uses
                .iter()
                .filter(|u| u.1 < pdf.page_count())
                .map(|&(slot, page)| Use { slot, page, inked: pages.get(slot).is_some_and(|p| !p.content.is_empty()) })
                .collect();
            out.copy(&mut pdf, &uses, None).map_err(text)?;
        }
        let mut pictures = HashMap::new();
        for (slot, p) in pages.iter().enumerate() {
            if self.gone(job) {
                return Ok(None);
            }
            let mut picture = |out: &mut Builder, key: u32| -> Res<ihn_pdf::Picture> {
                if let Some(p) = pictures.get(&key) {
                    return Ok(*p);
                }
                let p = out.image(&mut BlobSource::new(file(key)?)).map_err(text)?;
                pictures.insert(key, p);
                Ok(p)
            };
            if !out.is_filled(slot) {
                let image = if p.draw & 2 != 0 && files.contains_key(&p.key) { Some(picture(&mut out, p.key)?) } else { None };
                out.draw(slot, p.w, p.h, p.draw & 1 != 0, image);
            }
            if p.content.is_empty() {
                continue;
            }
            let images = p.images.iter().map(|k| picture(&mut out, *k)).collect::<Res<Vec<_>>>()?;
            out.ink(slot, ink, INK, &Form { content: p.content, size: p.size, images: &images }, Placement::Visible);
        }
        let time = crate::clock::wall_ms();
        for (name, key) in &attach {
            if self.gone(job) {
                return Ok(None);
            }
            if let Some(b) = files.get(key) {
                out.attach(name, &mut BlobSource::new(b), time).map_err(text)?;
            }
        }
        // The app names the metadata; an empty snapshot leaves the plain prefix of the keywords.
        self.call(&answer(META, job, true, &[]));
        let meta = self.local.take().unwrap_or_default();
        let mut m = Reader::new(&meta);
        let (Some(title), Some(subject), Some(creator), Some(prefix)) = (m.str(), m.str(), m.str(), m.str()) else { return Err(short()) };
        let size = out.finish(&Info { title, subject, creator, producer: "Inhouse Notes", time, keywords: Keywords::Packed { prefix, data: snapshot } });
        if self.gone(job) {
            return Ok(None);
        }
        output.finish(size).map(Some)
    }

    /// `rebuild` of `host/export-worker.js`.
    fn rebuild(&self, r: &mut Reader, blob: &Blob) -> Res<Blob> {
        let plan = (|| {
            r.u32()?;
            let (max, w, h, ink) = (r.u32()? as usize, r.f64()?, r.f64()?, r.str()?);
            let pairs = (0..r.u32()?).map(|_| Some((r.u32()? as usize, r.u32()? as usize))).collect::<Option<Vec<_>>>()?;
            Some((max, w, h, ink, pairs))
        })();
        let Some((max, w, h, ink, pairs)) = plan else { return Err(short()) };
        let mut source = BlobSource::new(blob);
        let mut pdf = Pdf::open(&mut source).map_err(text)?;
        // One page per number: the last pair wins.
        let mut from: Vec<Option<usize>> = vec![None; max];
        for (n, page) in pairs {
            if page < pdf.page_count() && (1..=max).contains(&n) {
                from[n - 1] = Some(page);
            }
        }
        let uses: Vec<Use> = from.iter().enumerate().filter_map(|(slot, page)| Some(Use { slot, page: (*page)?, inked: false })).collect();
        let mut output = Output::new(&self.temp)?;
        let mut out = Builder::new(&mut output, max);
        out.copy(&mut pdf, &uses, Some(StripInk { call: ink, name: INK })).map_err(text)?;
        for slot in 0..max {
            if !out.is_filled(slot) {
                out.draw(slot, w, h, false, None);
            }
        }
        let info = Info { title: "", subject: "", creator: "", producer: "Inhouse Notes", time: crate::clock::wall_ms(), keywords: Keywords::Text("") };
        let size = out.finish(&info);
        output.finish(size)
    }
}

fn answer(op: u8, job: u32, ok: bool, tail: &[u8]) -> Vec<u8> {
    let mut w = Writer::default();
    w.raw(&[EXPORT, op]);
    w.u32(job);
    w.u8(ok as u8);
    w.raw(tail);
    w.buf
}
