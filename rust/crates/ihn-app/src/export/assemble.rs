//! PDF assembly in the export worker's instance (`ihn-pdf`): the export (ARCHITECTURE §8.2), the source rebuilt from
//! an export (§4.5) and the 5.x file without its overlays. Blobs are read in pieces ([`Host::blob`]) and the file
//! leaves in pieces (`fx::WORKER_PART` / `fx::WORKER_COPY`, closed by `fx::WORKER_BLOB`), so neither is ever whole in
//! the module's memory.

use crate::abi::{fam, fx};
use crate::Host;
use ihn_core::codec::{Reader, Writer};
use ihn_core::doc::Doc;
use ihn_core::id::{Hash, Id};
use ihn_core::op::Color;
use ihn_core::render::cmd::Img;
use ihn_core::render::{pdfink, PageItems};
use ihn_core::snapshot;
use ihn_pdf::{Builder, Form, Info, Keywords, Overlay, Pdf, Picture, Placement, Sink, Source, StripInk, Use};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

/// 5.18.0 `buildPdfBlobWithPdfLib`: a page of `w × h` px is a PDF page of `0.75 w × 0.75 h` pt.
const PT_PER_PX: f64 = 0.75;
/// The content stream appended to every inked page (the rebuild removes it again) and the ink's name.
pub const INK: StripInk = StripInk { call: "q /IHN6Ink Do Q", name: "IHN6Ink" };
/// 5.18.0 `buildPdfBlobWithPdfLib` metadata: title, subject, creator.
const META: [&str; 3] = ["Cuaderno Digital", "Notas con S-Pen", "Cuaderno Digital App"];
/// `/Keywords` = this + base64(zlib(snapshot)) (`doc::open::classify` reads it back).
const KEYWORDS: &str = "STROKES_Z:!;IHN6:";
/// On a page that is white because the engine could not read its source: never take it for the source.
const MISSING: &str = "IHN6Missing";
pub const PDF: &str = "application/pdf";
const PRODUCER: &str = "Inhouse Notes";
/// Pages of a rebuilt source at most (`doc::open` accepts 2,000).
const MAX_PAGES: u32 = 100_000;

/// Page background kinds of the plan.
pub const BG_TEMPLATE: u8 = 0;
pub const BG_PDF: u8 = 1;
pub const BG_IMAGE: u8 = 2;
pub const BG_WHITE: u8 = 3;

/// The key of the last export this worker made: its script keeps the Blob.
pub const LAST: u32 = u32::MAX;

/// Ink of an export that the next one can take over.
struct Inked {
    /// [`fingerprint`] of what is drawn.
    print: u64,
    at: u64,
    len: u64,
    /// `InkStream::images`.
    images: Vec<usize>,
}

/// The last export of this worker. A save changes a page or two; the ink of the others is compressed there already.
#[derive(Default)]
struct Kept {
    size: u64,
    pages: BTreeMap<Id, Inked>,
}

thread_local! {
    static KEPT: RefCell<Kept> = RefCell::default();
}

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
        if len < SPLICE_MIN && key != LAST {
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

/// Scripts of releases up to 6.2 know `fx::WORKER_BLOB` but not the pieces before it: with one of them a finished build
/// would be posted as the last piece alone. They do not know `fx::BLOB_READ` either.
fn hosted(host: &mut dyn Host) -> Result<(), &'static str> {
    if host.blob(u32::MAX, 0.0, &mut []) == -2.0 {
        return Err("the export worker is of another release");
    }
    Ok(())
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

fn warn(host: &Shared, what: &str, e: ihn_pdf::Error) {
    host.borrow_mut().log(2, &format!("export: {what} is not in the PDF: {}", e.message()));
}

impl Pictures<'_, '_> {
    /// `None`: there is no such Blob. A picture the engine cannot take is not drawn: the document has it in its
    /// attachments and must reach Drive.
    fn get(&mut self, b: &mut Builder, key: u32) -> Result<Option<Picture>, ihn_pdf::Error> {
        if let Some(p) = self.done.iter().find(|p| p.0 == key) {
            return Ok(Some(p.1));
        }
        let Some(mut src) = HostSource::new(self.host, key) else { return Ok(None) };
        let p = match b.image(&mut src) {
            Err(e) if e != ihn_pdf::Error::Read => {
                warn(self.host, "a picture", e);
                Picture::default()
            }
            p => p?,
        };
        self.done.push((key, p));
        Ok(Some(p))
    }
}

/// The export of a request plan + snapshot (ARCHITECTURE §8.2): source pages copied unchanged, template and photo
/// pages drawn (white, then the picture), the ink as one Form XObject `/IHN6Ink` behind one extra content stream,
/// image assets attached, `Keywords = "STROKES_Z:!;IHN6:" base64(zlib(snapshot))`. Returns the size of the file.
///
/// A source that the engine cannot read does not stop the document from reaching Drive: its pages are white in the
/// file and the source itself travels as an attachment, like an image, where every release finds it.
pub fn build(host: &mut dyn Host, bytes: &[u8]) -> Result<u64, &'static str> {
    hosted(host)?;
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
    let mut unread = Vec::new();
    for key in sources {
        let uses: Vec<Use> = req
            .pages
            .iter()
            .enumerate()
            .filter(|(_, p)| p.bg == BG_PDF && p.key == key && p.src >= 1)
            .map(|(slot, p)| Use { slot, page: p.src as usize - 1, inked: marked.contains(&p.id) })
            .collect();
        let mut src = HostSource::new(&host, key).ok_or(ihn_pdf::Error::Read.message())?;
        let mut copy = || {
            let mut pdf = Pdf::open(&mut src)?;
            b.copy(&mut pdf, &uses, None)?;
            // Pages beyond the end of the source are white, any other is there.
            Ok(uses.iter().all(|u| b.is_filled(u.slot) || u.page >= pdf.page_count()))
        };
        match copy() {
            Ok(true) => {}
            Ok(false) => return Err("a page of the source was not copied"),
            Err(ihn_pdf::Error::Read) => return Err(ihn_pdf::Error::Read.message()),
            Err(e) => {
                warn(&host, "a source PDF", e);
                unread.push(key);
            }
        }
    }
    let kept = KEPT.take();
    let mut last = HostSource::new(&host, LAST).filter(|s| s.size == kept.size);
    let mut inked = BTreeMap::new();
    let mut pictures = Pictures { host: &host, done: Vec::new() };
    let key_of = |h: Hash| req.assets.iter().find(|a| a.0 == h).map(|a| Img(a.1));
    for (slot, p) in req.pages.iter().enumerate() {
        if !b.is_filled(slot) {
            // Also a page its source does not have. A picture that is not there leaves the page white.
            let image = if p.bg == BG_TEMPLATE || p.bg == BG_IMAGE { pictures.get(&mut b, p.key).map_err(failed)? } else { None };
            let image = image.filter(|i| i.num != 0);
            b.draw(slot, p.w * PT_PER_PX, p.h * PT_PER_PX, true, image);
            if p.bg == BG_PDF && unread.contains(&p.key) {
                b.mark(slot, MISSING);
            }
        }
        if !marked.contains(&p.id) {
            continue;
        }
        let mut items = PageItems::collect(&doc, p.id, &key_of);
        items.images.retain(|i| i.img.is_some());
        let print = fingerprint(p.h, &items);
        let known = kept.pages.get(&p.id).filter(|k| last.is_some() && k.print == print);
        let ink = match known {
            Some(k) => pdfink::InkStream { content: String::new(), images: k.images.clone() },
            None => match pdfink::content_stream(p.h, &items) {
                Some(ink) => ink,
                None => continue,
            },
        };
        let mut images = Vec::with_capacity(ink.images.len());
        for &i in &ink.images {
            let key = items.images[i].img.map_or(0, |m| m.0);
            images.push(pictures.get(&mut b, key).map_err(failed)?.ok_or(ihn_pdf::Error::Read.message())?);
        }
        let form = Form { content: &ink.content, packed: known.map(|k| (k.at, k.len)), size: (p.w, p.h), images: &images };
        let last = last.as_mut().map(|s| s as &mut dyn Source);
        let (at, len) = b.ink(slot, INK.call, INK.name, &form, Placement::Media, last).map_err(failed)?;
        inked.insert(p.id, Inked { print, at, len, images: ink.images });
    }
    for (name, key) in &req.attach {
        if let Some(mut src) = HostSource::new(&host, *key) {
            b.attach(name, &mut src, time).map_err(failed)?;
        }
    }
    for (hash, key) in req.assets.iter().filter(|a| unread.contains(&a.1)) {
        let mut src = HostSource::new(&host, *key).ok_or(ihn_pdf::Error::Read.message())?;
        b.attach(&format!("IHN6-{}", crate::store::sv::hex(hash)), &mut src, time).map_err(failed)?;
    }
    let [title, subject, creator] = META;
    let keywords = Keywords::Packed { prefix: KEYWORDS, data: req.snapshot };
    let size = b.finish(&Info { title, subject, creator, producer: PRODUCER, time, keywords });
    sink.flush();
    KEPT.set(Kept { size, pages: inked });
    Ok(size)
}

/// Everything [`pdfink::content_stream`] draws from, in 64 bits.
fn fingerprint(h: f64, items: &PageItems) -> u64 {
    let mut state = 0xcbf2_9ce4_8422_2325_u64;
    let mut add = |v: u64| state = (state.rotate_left(23) ^ v).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    add(h.to_bits());
    for i in &items.images {
        [i.cx, i.cy, i.w, i.h, i.rotation].iter().for_each(|v| add(v.to_bits()));
    }
    for (kind, list) in [&items.covers, &items.strokes].iter().enumerate() {
        add(list.len() as u64);
        for s in list.iter() {
            add((kind as u64) << 8 | s.tool as u64);
            match s.color {
                Color::Hex(v) => add(*v as u64),
                Color::Css(v) => v.bytes().for_each(|b| add(b as u64)),
            }
            add(s.width.to_bits());
            add(s.xy.len() as u64);
            s.xy.iter().for_each(|v| add(v.to_bits()));
            add(s.p.map_or(0, |p| p.len() as u64 + 1));
            s.p.iter().flat_map(|p| p.iter()).for_each(|v| add(v.to_bits() as u64));
        }
    }
    state ^ state >> 29
}

/// ARCHITECTURE §4.5, the plan of `export::pdf::rebuild_plan`: the pages of the export (blob key 0) that carry a
/// source, with the ink removed, as page numbers `1..=max`; blank pages where nothing is copied.
///
/// The result is stored under the hash of the source, so anything but every page asked for is an error.
pub fn rebuild(host: &mut dyn Host, bytes: &[u8]) -> Result<u64, &'static str> {
    hosted(host)?;
    let mut r = Reader::new(bytes);
    let mut plan = || {
        let (max, w, h, call) = (r.u32()?, r.f64()?, r.f64()?, r.str()?);
        let mut uses = Vec::new();
        for _ in 0..r.u32()? {
            let (slot, page) = (r.u32()?.checked_sub(1)? as usize, r.u32()? as usize);
            uses.push(Use { slot, page, inked: false });
        }
        // A plan read wrongly must not pass for one of pages that are not there.
        (max <= MAX_PAGES && call == INK.call && !uses.is_empty() && r.buf.is_empty()).then_some((max as usize, w, h, uses))
    };
    let (max, w, h, uses) = plan().ok_or("bad rebuild plan")?;
    let failed = |e: ihn_pdf::Error| e.message();
    let host = RefCell::new(host);
    let mut src = HostSource::new(&host, 0).ok_or(ihn_pdf::Error::Read.message())?;
    let mut pdf = Pdf::open(&mut src).map_err(failed)?;
    for u in &uses {
        if u.page < pdf.page_count() && pdf.page(u.page).map_err(failed)?.has(MISSING) {
            return Err("the export has the source as an attachment");
        }
    }
    let mut sink = HostSink::new(&host);
    let mut b = Builder::new(&mut sink, max);
    b.copy(&mut pdf, &uses, Some(INK)).map_err(failed)?;
    if !uses.iter().all(|u| b.is_filled(u.slot)) {
        return Err("the export does not have the pages of the source");
    }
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
    hosted(host)?;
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
        worker(&mut host, &rebuild_request(3, true, &[(1, 5), (2, 0)]));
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

    /// A save changes a page: the ink of the others comes compressed from the export before, and nobody can tell.
    #[test]
    fn the_next_export_takes_over_the_ink_that_did_not_change() {
        use ihn_core::op::{Body, Tool};
        let mut doc = session::fixture();
        let pages = [(BG_WHITE, 0, 0), (BG_IMAGE, 3, 0), (BG_PDF, 4, 1), (BG_WHITE, 0, 0)];
        let build = |host: &mut FakeHost, doc: &Doc| {
            worker(host, &request_of(doc, &pages));
            let copied = host.out.w.buf.windows(10).filter(|w| w[..2] == [fam::FX, fx::WORKER_COPY] && w[6..] == LAST.to_le_bytes()).count();
            (posted(host).pop().unwrap().1.unwrap(), copied)
        };
        let host = || {
            let mut host = FakeHost::default();
            host.blobs.insert(3, png());
            host.blobs.insert(4, source(3));
            host
        };
        let mut h = host();
        let (first, copied) = build(&mut h, &doc);
        assert_eq!(copied, 0);
        h.blobs.insert(LAST, first.clone());
        let (again, copied) = build(&mut h, &doc);
        assert!(again == first && copied > 0, "{copied}");
        let all = copied;

        // One more stroke: its page is drawn, the others are copied, and the file is the one made from nothing.
        let page = doc.order()[0];
        let mut author = ihn_core::doc::Author::new(ihn_core::id::IdGen::new(ihn_core::id::ActorId(77), 0), 0);
        let mut tx = ihn_core::doc::Tx::new(&doc, &mut author, 1_766_000_000_000);
        tx.add_stroke(page, Body::Stroke { tool: Tool::Pen, color: Color::Hex(0x12_3456), width: 2.0, xy: vec![1.0, 2.0, 30.0, 40.0, 70.0, 20.0], p: None });
        let batch = tx.commit();
        doc.apply(&batch);
        h.blobs.insert(LAST, again);
        let (edited, copied) = build(&mut h, &doc);
        assert!(copied < all, "{copied} of {all}");
        let (fresh, copied) = build(&mut host(), &doc);
        assert!(copied == 0 && edited == fresh);
        // A Blob that is not the last export is not used.
        h.blobs.insert(LAST, vec![0; 50]);
        assert!(build(&mut h, &doc) == (fresh, 0));
    }

    /// The message as 6.2.132 writes it (`call`), tabs of which use this worker during a release.
    fn rebuild_request(max: u32, call: bool, pairs: &[(u32, u32)]) -> Vec<u8> {
        let mut w = Writer::default();
        w.u8(5);
        w.u32(12);
        w.u32(max);
        w.f64(595.28);
        w.f64(841.89);
        if call {
            w.str("q /IHN6Ink Do Q");
        }
        w.u32(pairs.len() as u32);
        for p in pairs {
            w.u32(p.0);
            w.u32(p.1);
        }
        w.buf
    }

    #[test]
    fn a_rebuilt_source_has_every_page_asked_for_or_is_an_error() {
        for n in [5u32, 13, 20, 60] {
            let mut host = FakeHost::default();
            host.blobs.insert(0, source(n as usize));
            let pairs: Vec<_> = (0..n).map(|i| (i + 1, i)).collect();
            worker(&mut host, &rebuild_request(n, true, &pairs));
            let (msg, blob) = posted(&mut host).pop().unwrap();
            assert_eq!(msg[6], 1);
            let blob = blob.unwrap();
            let mut src = &blob[..];
            let mut pdf = Pdf::open(&mut src).unwrap();
            assert_eq!((pdf.page_count(), pdf.page_info(0).unwrap().size()), (n as usize, (100.0, 200.0)));
            // Another layout, pages that the export does not have (all, one), none, page numbers beyond the end.
            let missing: Vec<_> = pairs.iter().map(|p| (p.0, p.1 + n)).collect();
            let one: Vec<_> = pairs.iter().map(|p| (p.0, p.1 + 1)).collect();
            for (max, call, pairs) in [(n, false, &pairs), (n, true, &missing), (n, true, &one), (n, true, &Vec::new()), (n - 1, true, &pairs)] {
                worker(&mut host, &rebuild_request(max, call, pairs));
                let (msg, blob) = posted(&mut host).pop().unwrap();
                assert!(msg[6] == 0 && blob.is_none());
            }
        }
    }

    /// The script of an earlier release with this module: it leaves out the pieces of a file, so there must be none.
    #[test]
    fn a_script_of_another_release_gets_an_explicit_failure() {
        struct Old(FakeHost);
        impl Host for Old {
            fn out(&mut self) -> &mut crate::abi::OutBuf { self.0.out() }
            fn flush(&mut self) {}
            fn rect(&mut self, n: crate::abi::Node) -> crate::Rect { self.0.rect(n) }
            fn metric(&mut self, n: crate::abi::Node, m: crate::Metric) -> f64 { self.0.metric(n, m) }
            fn now(&self) -> f64 { 0.0 }
            fn time(&self) -> f64 { 0.0 }
            fn random(&mut self, _: &mut [u8]) {}
            fn ls(&mut self, _: crate::LsOp, _: &str, _: Option<&str>) -> Option<String> { None }
            fn intl(&mut self, _: crate::IntlOp, _: &str) -> String { String::new() }
            fn log(&mut self, _: u32, _: &str) {}
            fn ask(&mut self, _: crate::Ask, _: &str) -> String { String::new() }
        }
        let doc = session::fixture();
        let mut host = Old(FakeHost::default());
        let mut ask = |role: u8, msg: &[u8]| {
            crate::app::worker(&mut host, &[&[role], msg].concat());
            let (msg, blob) = posted(&mut host.0).pop().unwrap();
            assert!(blob.is_none());
            msg
        };
        assert_eq!(ask(1, &request_of(&doc, &[(BG_WHITE, 0, 0)]))[..7], [1, 4, 9, 0, 0, 0, 0]);
        assert_eq!(ask(1, &rebuild_request(1, true, &[(1, 0)])), [1, 6, 12, 0, 0, 0, 0]);
        assert_eq!(ask(0, &[2, 5, 0, 0, 0, 0, 0, 0, 0]), [0, 2, 5, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    }

    /// The other messages of a 6.2.132 page, byte for byte: overlay strip and paper. (The build and the rebuild are in
    /// the tests around, the 5.x parse in `doc::v5open`.)
    #[test]
    fn the_messages_of_6_2_132_are_served() {
        let mut host = FakeHost::default();
        host.blobs.insert(0, source(2));
        // `[0][2][u32 req][u32 n × (u32 page, u8 1, str name | u8 0, u32 number)]`.
        let mut w = Writer::default();
        w.raw(&[0, 2]);
        w.u32(5);
        w.u32(2);
        w.u32(0);
        w.u8(1);
        w.str("Bg");
        w.u32(1);
        w.u8(0);
        w.u32(4000);
        crate::app::worker(&mut host, &w.buf);
        let (msg, blob) = posted(&mut host).pop().unwrap();
        let blob = blob.unwrap();
        assert_eq!(msg, [&[0u8, 2, 5, 0, 0, 0, 1][..], &(blob.len() as f64).to_le_bytes()].concat());
        let mut src = &blob[..];
        let mut pdf = Pdf::open(&mut src).unwrap();
        assert_eq!((pdf.page_count(), pdf.images(0).unwrap().len()), (2, 0));
        // `[1][9][u32 job][u32 key][u32 w][u32 h]` → the drawing for the script.
        crate::app::worker(&mut host, &[&[1u8, 9][..], &[7u32, 3, 794, 1123].iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>()].concat());
        let buf = std::mem::take(&mut host.out.w.buf);
        let mut r = Reader::new(&buf);
        assert_eq!((r.u8(), r.u8()), (Some(fam::FX), Some(fx::WORKER_LOCAL)));
        let batch = r.bytes().unwrap();
        assert_eq!(batch[..4], (batch.len() as u32 - 4).to_le_bytes());
    }

    /// What the engine cannot read does not keep a document from Drive, and goes there as it is.
    #[test]
    fn an_unreadable_source_or_picture_is_attached_and_the_rest_is_saved() {
        let doc = session::fixture();
        let mut host = FakeHost::default();
        host.blobs.insert(4, source(3));
        let locked = b"%PDF-1.7\nnothing the engine can read".to_vec();
        host.blobs.insert(5, locked.clone());
        host.blobs.insert(3, b"GIF89a".to_vec());
        let mut msg = request_of(&doc, &[(BG_PDF, 5, 1), (BG_PDF, 4, 2), (BG_IMAGE, 3, 0)]);
        // The assets of the request: one more, the source.
        let at = 1 + 4 + 4 + 3 * (16 + 8 + 8 + 1 + 4 + 4);
        let n = u32::from_le_bytes(msg[at..at + 4].try_into().unwrap());
        msg.splice(at..at + 4, [&(n + 1).to_le_bytes()[..], &[0xab; 32], &5u32.to_le_bytes()].concat());
        worker(&mut host, &msg);
        let (msg, blob) = posted(&mut host).pop().unwrap();
        assert_eq!(msg[6], 1);
        let blob = blob.unwrap();
        let mut src = &blob[..];
        let mut pdf = Pdf::open(&mut src).unwrap();
        assert!(!pdf.was_rebuilt());
        assert_eq!((0..3).map(|i| pdf.page_info(i).unwrap().size()).collect::<Vec<_>>(), [(595.5, 842.25), (110.0, 200.0), (595.5, 842.25)]);
        let files = pdf.attachments().unwrap();
        let file = files.iter().find(|f| f.name == format!("IHN6-{}", "ab".repeat(32))).unwrap();
        let mut got = Vec::new();
        pdf.attachment_to(file, &mut |d| {
            got.extend_from_slice(d);
            true
        })
        .unwrap();
        assert!(got == locked);
        // Another device does not take the white page for the source (this message is also what a 6.2.132 page sends).
        host.blobs.insert(0, blob);
        worker(&mut host, &rebuild_request(1, true, &[(1, 0)]));
        assert_eq!(posted(&mut host).pop().unwrap(), (vec![1, 6, 12, 0, 0, 0, 0], None));
        worker(&mut host, &rebuild_request(2, true, &[(2, 1)]));
        assert_eq!(posted(&mut host).pop().unwrap().0[6], 1);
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
        // A source that is gone.
        let plan = request_of(&doc, &[(BG_PDF, 4, 1)]);
        assert_eq!(answer(&mut host, &plan), "The file could not be read");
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
