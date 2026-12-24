//! PDF assembly in the export worker's instance (`ihn-pdf`): the export (ARCHITECTURE §8.2), the source rebuilt from
//! an export (§4.5) and the 5.x file without its overlays. Blobs are read in pieces ([`Host::blob`]) and the file
//! leaves in pieces (`fx::WORKER_PART` / `fx::WORKER_COPY`, closed by `fx::WORKER_BLOB`), so neither is ever whole in
//! the module's memory.

use crate::abi::{fam, fx};
use crate::Host;
use ihn_core::codec::{Reader, Writer};
use ihn_core::doc::Doc;
use ihn_core::id::{Hash, Id};
use ihn_core::render::cmd::Img;
use ihn_core::render::{pdfink, PageItems};
use ihn_core::snapshot;
use ihn_pdf::{Builder, Form, Info, Keywords, Overlay, Pdf, Picture, Placement, Sink, Source, StripInk, Use};
use std::cell::RefCell;
use std::collections::BTreeSet;

/// 5.18.0 `buildPdfBlobWithPdfLib`: a page of `w × h` px is a PDF page of `0.75 w × 0.75 h` pt.
const PT_PER_PX: f64 = 0.75;
/// The content stream appended to every inked page (the rebuild removes it again) and the ink's name.
pub const INK: StripInk = StripInk { call: "q /IHN6Ink Do Q", name: "IHN6Ink" };
/// 5.18.0 `buildPdfBlobWithPdfLib` metadata: title, subject, creator.
const META: [&str; 3] = ["Cuaderno Digital", "Notas con S-Pen", "Cuaderno Digital App"];
/// `/Keywords` = this + base64(zlib(snapshot)) (`doc::open::classify` reads it back).
const KEYWORDS: &str = "STROKES_Z:!;IHN6:";
pub const PDF: &str = "application/pdf";
const PRODUCER: &str = "Inhouse Notes";
/// Pages of a rebuilt source at most (`doc::open` accepts 2,000).
const MAX_PAGES: u32 = 100_000;

/// Page background kinds of the plan.
pub const BG_TEMPLATE: u8 = 0;
pub const BG_PDF: u8 = 1;
pub const BG_IMAGE: u8 = 2;
pub const BG_WHITE: u8 = 3;

type Shared<'h> = RefCell<&'h mut dyn Host>;

/// A Blob the worker's JS holds, by the key it came with.
pub struct HostSource<'a, 'h> {
    host: &'a Shared<'h>,
    key: u32,
    size: u64,
}

impl<'a, 'h> HostSource<'a, 'h> {
    /// `None`: no such Blob.
    pub fn new(host: &'a Shared<'h>, key: u32) -> Option<HostSource<'a, 'h>> {
        let size = host.borrow_mut().blob(key, 0.0, &mut []);
        (size >= 0.0).then_some(HostSource { host, key, size: size as u64 })
    }
}

impl Source for HostSource<'_, '_> {
    fn size(&self) -> u64 { self.size }
    fn read(&mut self, at: u64, buf: &mut [u8]) -> bool { self.host.borrow_mut().blob(self.key, at as f64, buf) == self.size as f64 }
    fn key(&self) -> Option<u32> { Some(self.key) }
}

/// Bytes of the module that wait for the next record.
const PIECE: usize = 256 << 10;
/// Source ranges shorter than this are cheaper as bytes than as a record and a read of their own.
const SPLICE_MIN: u64 = 32 << 10;

/// The pieces of the file being made.
pub struct HostSink<'a, 'h> {
    host: &'a Shared<'h>,
    buf: Vec<u8>,
}

impl<'a, 'h> HostSink<'a, 'h> {
    pub fn new(host: &'a Shared<'h>) -> HostSink<'a, 'h> { HostSink { host, buf: Vec::new() } }
    pub fn flush(&mut self) {
        if self.buf.is_empty() {
            return;
        }
        let mut host = self.host.borrow_mut();
        let out = host.out();
        out.room(self.buf.len() + 16);
        let m = out.w.rec(fam::FX, fx::WORKER_PART);
        out.w.raw(&self.buf);
        out.w.end(m);
        host.flush();
        self.buf.clear();
    }
}

impl Sink for HostSink<'_, '_> {
    fn write(&mut self, data: &[u8]) {
        self.buf.extend_from_slice(data);
        if self.buf.len() >= PIECE {
            self.flush();
        }
    }
    fn splice(&mut self, key: u32, at: u64, len: u64) -> bool {
        if len < SPLICE_MIN {
            return false;
        }
        self.flush();
        let mut host = self.host.borrow_mut();
        let w = &mut host.out().w;
        let m = w.rec(fam::FX, fx::WORKER_COPY);
        w.u32(key);
        w.f64(at as f64);
        w.f64(len as f64);
        w.end(m);
        true
    }
}

/// Closes the file: the parts become a Blob posted with `msg`.
pub fn post_file(host: &mut dyn Host, mime: &str, msg: &[u8]) {
    let w = &mut host.out().w;
    let m = w.rec(fam::FX, fx::WORKER_BLOB);
    w.str(mime);
    w.bytes(&[]);
    w.bytes(msg);
    w.end(m);
    host.flush();
}

/// A page of the request plan (`export::pdf::begin`): `16-byte id, f64 w, f64 h, u8 bg, u32 key, u32 source page`.
struct Page {
    id: Id,
    w: f64,
    h: f64,
    bg: u8,
    key: u32,
    src: u32,
}

struct Request<'a> {
    pages: Vec<Page>,
    assets: Vec<(Hash, u32)>,
    attach: Vec<(&'a str, u32)>,
    snapshot: &'a [u8],
}

fn request(bytes: &[u8]) -> Option<Request<'_>> {
    let mut r = Reader::new(bytes);
    let n = r.u32()? as usize;
    let mut pages = Vec::with_capacity(n.min(4096));
    for _ in 0..n {
        let id = Id(u128::from_le_bytes(r.take(16)?.try_into().ok()?));
        pages.push(Page { id, w: r.f64()?, h: r.f64()?, bg: r.u8()?, key: r.u32()?, src: r.u32()? });
    }
    let mut assets: Vec<(Hash, u32)> = Vec::new();
    for _ in 0..r.u32()? {
        let h: Hash = r.take(32)?.try_into().ok()?;
        assets.push((h, r.u32()?));
    }
    let mut attach = Vec::new();
    for _ in 0..r.u32()? {
        attach.push((r.str()?, r.u32()?));
    }
    Some(Request { pages, assets, attach, snapshot: r.buf })
}

/// Images already in the file by blob key.
struct Pictures<'a, 'h> {
    host: &'a Shared<'h>,
    done: Vec<(u32, Picture)>,
}

impl Pictures<'_, '_> {
    /// `None`: there is no such Blob.
    fn get(&mut self, b: &mut Builder, key: u32) -> Result<Option<Picture>, ihn_pdf::Error> {
        if let Some(p) = self.done.iter().find(|p| p.0 == key) {
            return Ok(Some(p.1));
        }
        let Some(mut src) = HostSource::new(self.host, key) else { return Ok(None) };
        let p = b.image(&mut src)?;
        self.done.push((key, p));
        Ok(Some(p))
    }
}

/// The export of a request plan + snapshot (ARCHITECTURE §8.2): source pages copied unchanged, template and photo
/// pages drawn (white, then the picture), the ink as one Form XObject `/IHN6Ink` behind one extra content stream,
/// image assets attached, `Keywords = "STROKES_Z:!;IHN6:" base64(zlib(snapshot))`. Returns the size of the file.
pub fn build(host: &mut dyn Host, bytes: &[u8]) -> Result<u64, &'static str> {
    let req = request(bytes).ok_or("bad export plan")?;
    let doc: Doc = snapshot::decode(req.snapshot).map_err(|_| "bad export plan")?;
    let time = host.time();
    let host = RefCell::new(host);
    let mut sink = HostSink::new(&host);
    let mut b = Builder::new(&mut sink, req.pages.len());
    let failed = |e: ihn_pdf::Error| e.message();
    b.states(&pdfink::GS);
    let marked: BTreeSet<Id> = doc.items.values().filter(|i| i.is_live()).map(|i| i.page.v).collect();
    // The sources in the order of their first page, each open only while its pages are copied.
    let mut sources: Vec<u32> = Vec::new();
    for p in req.pages.iter().filter(|p| p.bg == BG_PDF) {
        if !sources.contains(&p.key) {
            sources.push(p.key);
        }
    }
    for key in sources {
        let uses: Vec<Use> = req
            .pages
            .iter()
            .enumerate()
            .filter(|(_, p)| p.bg == BG_PDF && p.key == key && p.src >= 1)
            .map(|(slot, p)| Use { slot, page: p.src as usize - 1, inked: marked.contains(&p.id) })
            .collect();
        let mut src = HostSource::new(&host, key).ok_or(ihn_pdf::Error::Read.message())?;
        let mut pdf = Pdf::open(&mut src).map_err(failed)?;
        b.copy(&mut pdf, &uses, None).map_err(failed)?;
    }
    let mut pictures = Pictures { host: &host, done: Vec::new() };
    let key_of = |h: Hash| req.assets.iter().find(|a| a.0 == h).map(|a| Img(a.1));
    for (slot, p) in req.pages.iter().enumerate() {
        if !b.is_filled(slot) {
            // Also a page its source does not have. A picture that is not there leaves the page white.
            let image = if p.bg == BG_TEMPLATE || p.bg == BG_IMAGE { pictures.get(&mut b, p.key).map_err(failed)? } else { None };
            b.draw(slot, p.w * PT_PER_PX, p.h * PT_PER_PX, true, image);
        }
        if !marked.contains(&p.id) {
            continue;
        }
        let mut items = PageItems::collect(&doc, p.id, &key_of);
        items.images.retain(|i| i.img.is_some());
        let Some(ink) = pdfink::content_stream(p.h, &items) else { continue };
        let mut images = Vec::with_capacity(ink.images.len());
        for i in ink.images {
            let key = items.images[i].img.map_or(0, |m| m.0);
            images.push(pictures.get(&mut b, key).map_err(failed)?.ok_or(ihn_pdf::Error::Read.message())?);
        }
        b.ink(slot, INK.call, INK.name, &Form { content: &ink.content, size: (p.w, p.h), images: &images }, Placement::Media);
    }
    for (name, key) in &req.attach {
        if let Some(mut src) = HostSource::new(&host, *key) {
            b.attach(name, &mut src, time).map_err(failed)?;
        }
    }
    let [title, subject, creator] = META;
    let keywords = Keywords::Packed { prefix: KEYWORDS, data: req.snapshot };
    let size = b.finish(&Info { title, subject, creator, producer: PRODUCER, time, keywords });
    sink.flush();
    Ok(size)
}

/// ARCHITECTURE §4.5, the plan of `export::pdf::rebuild_plan`: the pages of the export (blob key 0) that carry a
/// source, with the ink removed, as page numbers `1..=max`; blank pages where nothing is copied.
pub fn rebuild(host: &mut dyn Host, bytes: &[u8]) -> Result<u64, &'static str> {
    let mut r = Reader::new(bytes);
    let mut plan = || {
        let (max, w, h) = (r.u32()?, r.f64()?, r.f64()?);
        let mut uses = Vec::new();
        for _ in 0..r.u32()? {
            let (slot, page) = (r.u32()?.checked_sub(1)? as usize, r.u32()? as usize);
            uses.push(Use { slot, page, inked: false });
        }
        (max <= MAX_PAGES).then_some((max as usize, w, h, uses))
    };
    let (max, w, h, uses) = plan().ok_or("bad rebuild plan")?;
    let failed = |e: ihn_pdf::Error| e.message();
    let host = RefCell::new(host);
    let mut src = HostSource::new(&host, 0).ok_or(ihn_pdf::Error::Read.message())?;
    let mut pdf = Pdf::open(&mut src).map_err(failed)?;
    let mut sink = HostSink::new(&host);
    let mut b = Builder::new(&mut sink, max);
    b.copy(&mut pdf, &uses, Some(INK)).map_err(failed)?;
    for slot in 0..max {
        if !b.is_filled(slot) {
            b.draw(slot, w, h, false, None);
        }
    }
    let size = b.finish(&Info { title: "", subject: "", creator: "", producer: PRODUCER, time: 0.0, keywords: Keywords::Text("") });
    sink.flush();
    Ok(size)
}

/// v5: app-v5.js:stripOverlaysFromPdfBytes — the file (blob key 0) without the overlay XObject of each listed page
/// (`u32 n × (u32 page, u8 kind, u32 number | str name)`), everything else kept. An error if none was found.
pub fn strip(host: &mut dyn Host, bytes: &[u8]) -> Result<u64, &'static str> {
    let mut r = Reader::new(bytes);
    let mut plan = || {
        let mut refs = Vec::new();
        for _ in 0..r.u32()? {
            let page = r.u32()? as usize;
            refs.push((page, if r.u8()? == 1 { Overlay::Name(r.str()?.to_string()) } else { Overlay::Number(r.u32()?) }));
        }
        Some(refs)
    };
    let refs = plan().ok_or("bad strip plan")?;
    let failed = |e: ihn_pdf::Error| e.message();
    let host = RefCell::new(host);
    let mut src = HostSource::new(&host, 0).ok_or(ihn_pdf::Error::Read.message())?;
    let mut pdf = Pdf::open(&mut src).map_err(failed)?;
    let mut sink = HostSink::new(&host);
    let (size, removed) = ihn_pdf::strip(&mut pdf, &mut sink, &refs).map_err(failed)?;
    if removed == 0 {
        return Err("no overlay found");
    }
    sink.flush();
    Ok(size)
}

/// `fx::WORKER_POST` of a message without an object.
pub fn post(host: &mut dyn Host, msg: &Writer) {
    let w = &mut host.out().w;
    let m = w.rec(fam::FX, fx::WORKER_POST);
    w.u32(0);
    w.bytes(&msg.buf);
    w.end(m);
    host.flush();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::worker_role;
    use crate::doc::session;
    use crate::export::pdf::worker;
    use crate::host::FakeHost;

    /// What the worker's JS does with the records: the posted messages with their Blobs.
    fn posted(host: &mut FakeHost) -> Vec<(Vec<u8>, Option<Vec<u8>>)> {
        let buf = std::mem::take(&mut host.out.w.buf);
        let (mut r, mut parts, mut out) = (Reader::new(&buf), Vec::new(), Vec::new());
        while let (Some(family), Some(op)) = (r.u8(), r.u8()) {
            let mut p = Reader::new(r.bytes().unwrap());
            assert_eq!(family, fam::FX);
            match op {
                fx::WORKER_PART => parts.extend_from_slice(p.buf),
                fx::WORKER_COPY => {
                    let (key, at, len) = (p.u32().unwrap(), p.f64().unwrap() as usize, p.f64().unwrap() as usize);
                    parts.extend_from_slice(&host.blobs[&key][at..at + len]);
                }
                fx::WORKER_BLOB => {
                    assert_eq!(p.str(), Some("application/pdf"));
                    parts.extend_from_slice(p.bytes().unwrap());
                    out.push((p.bytes().unwrap().to_vec(), Some(std::mem::take(&mut parts))));
                }
                fx::WORKER_POST => {
                    assert_eq!(p.u32(), Some(0));
                    out.push((p.bytes().unwrap().to_vec(), None));
                }
                _ => panic!("{op:#x}"),
            }
        }
        out
    }

    /// A PDF of `n` pages (100 × 200 pt, then 10 wider each), with a large incompressible image on the first.
    fn source(n: usize) -> Vec<u8> {
        let mut out = Vec::new();
        let mut b = Builder::new(&mut out, n);
        let mut jpg = vec![0xff, 0xd8, 0xff, 0xc0, 0, 11, 8, 0, 16, 0, 16, 1, 1, 0x11, 0];
        jpg.resize(100_000, 7);
        let p = b.image(&mut &jpg[..]).unwrap();
        for i in 0..n {
            b.draw(i, 100.0 + 10.0 * i as f64, 200.0, false, (i == 0).then_some(p));
        }
        b.finish(&Info { title: "", subject: "", creator: "", producer: "", time: 0.0, keywords: Keywords::Text("") });
        out
    }

    fn png() -> Vec<u8> {
        // 1 × 1, opaque grey.
        let mut d = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\0\0\0\0\0\0\0\0".to_vec();
        let z = ihn_pdf::flate::deflate(&[0, 99], ihn_pdf::flate::Level::Best);
        d.extend((z.len() as u32).to_be_bytes());
        d.extend(b"IDAT");
        d.extend(&z);
        d.extend([0; 4]);
        d.extend(b"\0\0\0\0IEND\0\0\0\0");
        d
    }

    fn request_of(doc: &Doc, pages: &[(u8, u32, u32)]) -> Vec<u8> {
        let order = doc.order().to_vec();
        let mut w = Writer::default();
        w.u8(2);
        w.u32(9);
        w.u32(pages.len() as u32);
        for (i, (bg, key, src)) in pages.iter().enumerate() {
            w.raw(&order[i % order.len()].0.to_le_bytes());
            w.f64(794.0);
            w.f64(1123.0);
            w.u8(*bg);
            w.u32(*key);
            w.u32(*src);
        }
        w.u32(1);
        w.raw(&session::FIXTURE_ASSET);
        w.u32(3);
        w.u32(2);
        w.str("IHN6-x");
        w.u32(3);
        w.str("IHN6-gone");
        w.u32(99);
        w.raw(&snapshot::encode(doc).0);
        w.buf
    }

    #[test]
    fn a_build_is_the_whole_export_and_its_source_comes_back() {
        let doc = session::fixture();
        let mut host = FakeHost::default();
        host.blobs.insert(3, png());
        host.blobs.insert(4, source(3));
        host.blobs.insert(7, png());
        // Pages of one source in any order, a page it does not have, a template, a photo, white.
        let pages = [(BG_PDF, 4, 2), (BG_TEMPLATE, 7, 0), (BG_PDF, 4, 9), (BG_IMAGE, 3, 0), (BG_WHITE, 0, 0), (BG_PDF, 4, 1), (BG_TEMPLATE, 8, 0)];
        worker(&mut host, &request_of(&doc, &pages));
        let mut got = posted(&mut host);
        assert_eq!(got.len(), 1);
        let (msg, blob) = got.pop().unwrap();
        let pdf_bytes = blob.unwrap();
        let mut r = Reader::new(&msg);
        assert_eq!((r.u8(), r.u8(), r.u32(), r.u8(), r.u32()), (Some(worker_role::EXPORT), Some(4), Some(9), Some(1), Some(pdf_bytes.len() as u32)));
        assert!(r.buf.is_empty());

        let mut src = &pdf_bytes[..];
        let mut pdf = Pdf::open(&mut src).unwrap();
        let a4 = (595.5, 842.25);
        let sizes: Vec<_> = (0..pdf.page_count()).map(|i| pdf.page_info(i).unwrap().size()).collect();
        assert_eq!(sizes, [(110.0, 200.0), a4, a4, a4, a4, (100.0, 200.0), a4]);
        let order = doc.order().to_vec();
        let marked = |i: usize| doc.items.values().any(|x| x.is_live() && x.page.v == order[i % order.len()]);
        let mut inked = 0;
        for i in 0..pages.len() {
            let text = String::from_utf8(pdf.content(i).unwrap()).unwrap();
            let ink = text.trim_end().ends_with(INK.call);
            assert!(!ink || marked(i));
            inked += ink as u32;
            assert_eq!(text.contains("1 1 1 rg"), ![0, 5].contains(&i), "{i}");
            assert_eq!(text.contains("/Bg Do"), [1, 3, 5].contains(&i), "{i}");
        }
        assert!(inked > 0);
        assert_eq!(pdf.info("Title").unwrap().as_deref(), Some("Cuaderno Digital"));
        assert_eq!(pdf.info("Subject").unwrap().as_deref(), Some("Notas con S-Pen"));
        assert_eq!(pdf.info("Creator").unwrap().as_deref(), Some("Cuaderno Digital App"));
        let keywords = pdf.info("Keywords").unwrap().unwrap();
        let (kind, payload) = crate::doc::open::classify(&keywords);
        assert_eq!(kind, crate::doc::open::Kind::V6);
        let z = ihn_core::codec::b64_decode(payload.as_bytes()).unwrap();
        assert_eq!(ihn_pdf::flate::inflate(&z, 1 << 24), (snapshot::encode(&doc).0, Ok(())));
        let files = pdf.attachments().unwrap();
        assert_eq!(files.iter().map(|f| &f.name[..]).collect::<Vec<_>>(), ["IHN6-x"]);

        // The rebuilt source: page numbers of the source, blank where the export has nothing.
        host.blobs.insert(0, pdf_bytes.clone());
        let mut w = Writer::default();
        w.u8(5);
        w.u32(12);
        w.u32(3);
        w.f64(595.28);
        w.f64(841.89);
        w.u32(2);
        [(1, 5), (2, 0)].iter().for_each(|p: &(u32, u32)| {
            w.u32(p.0);
            w.u32(p.1);
        });
        worker(&mut host, &w.buf);
        let (msg, blob) = posted(&mut host).pop().unwrap();
        assert_eq!(msg, [1, 6, 12, 0, 0, 0, 1]);
        let blob = blob.unwrap();
        let mut src = &blob[..];
        let mut pdf = Pdf::open(&mut src).unwrap();
        let sizes: Vec<_> = (0..3).map(|i| pdf.page_info(i).unwrap().size()).collect();
        assert_eq!(sizes, [(100.0, 200.0), (110.0, 200.0), (595.28, 841.89)]);
        assert!(!String::from_utf8(pdf.content(0).unwrap()).unwrap().contains("IHN6"));
        assert_eq!(pdf.images(0).unwrap().len(), 1);
    }

    #[test]
    fn what_cannot_be_built_is_answered_with_the_reason() {
        let doc = session::fixture();
        let answer = |host: &mut FakeHost, msg: &[u8]| {
            worker(host, msg);
            let (msg, blob) = posted_after_failure(host);
            assert!(blob.is_none());
            assert_eq!(msg[6], 0);
            String::from_utf8(msg[7..].to_vec()).unwrap()
        };
        // Parts of a failed build stay behind without a Blob; the JS drops them with the next message.
        fn posted_after_failure(host: &mut FakeHost) -> (Vec<u8>, Option<Vec<u8>>) { posted(host).pop().unwrap() }
        let mut host = FakeHost::default();
        assert_eq!(answer(&mut host, &[2, 9, 0, 0, 0, 1, 2, 3]), "bad export plan");
        // A source that is gone, that is no PDF, an image that is no image.
        let plan = request_of(&doc, &[(BG_PDF, 4, 1)]);
        assert_eq!(answer(&mut host, &plan), "The file could not be read");
        host.blobs.insert(4, b"nothing of a PDF".to_vec());
        assert_eq!(answer(&mut host, &plan), "The file is not a readable PDF");
        host.blobs.insert(4, b"GIF89a".to_vec());
        assert_eq!(answer(&mut host, &request_of(&doc, &[(BG_IMAGE, 4, 0)])), "The image is not a readable JPEG or PNG");
        assert_eq!(answer(&mut host, &[5, 9, 0, 0, 0, 1]), "");
    }

    #[test]
    fn a_strip_answers_only_when_it_removed_something() {
        let mut host = FakeHost::default();
        host.blobs.insert(0, source(2));
        let mut run = |name: &str| {
            let mut w = Writer::default();
            w.u8(2);
            w.u32(5);
            w.u32(1);
            w.u32(0);
            w.u8(1);
            w.str(name);
            crate::doc::v5open::worker(&mut host, &w.buf);
            posted(&mut host).pop().unwrap()
        };
        assert_eq!(run("Other"), ([&[0, 2, 5, 0, 0, 0, 0][..], &[0; 8]].concat(), None));
        let (msg, blob) = run("Bg");
        let blob = blob.unwrap();
        assert_eq!((msg[6], &msg[7..]), (1, &(blob.len() as f64).to_le_bytes()[..]));
        let mut src = &blob[..];
        let mut pdf = Pdf::open(&mut src).unwrap();
        assert_eq!((pdf.page_count(), pdf.images(0).unwrap().len()), (2, 0));
        assert!(blob.len() < 5000, "the picture is gone: {}", blob.len());
    }
}
