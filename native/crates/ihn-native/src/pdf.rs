//! PDF ops (family 3.4, `host/pdf.js`): structure, metadata and embedded files come from `ihn-pdf` on the pool, page
//! rasters from the platform (`PDF_RENDER`).

use crate::blob::{Blob, BlobFile, BlobReader, Obj};
use crate::host::Core;
use crate::inbox::Msg;
use crate::platform::{op, Args};
use ihn_core::codec::{Reader, Writer};
use ihn_pdf::{Pdf, Source};
use std::sync::{Arc, Mutex};

const TOO_LARGE: i32 = -2;
const TOO_MANY: i32 = -3;

/// An open document. The parsed structure is not kept: a document is opened once, and its attachments are read once.
#[derive(Debug)]
pub struct Doc {
    blob: Blob,
    /// Size in points of every page as it is seen.
    pages: Vec<(f64, f64)>,
    files: Vec<(String, u64)>,
    keywords: String,
    /// The file the renderer reads.
    file: Mutex<Option<Arc<BlobFile>>>,
}

/// A blob as the source of the PDF engine.
pub struct BlobSource(BlobReader);

impl BlobSource {
    pub fn new(blob: &Blob) -> BlobSource { BlobSource(BlobReader::new(blob)) }
}

impl Source for BlobSource {
    fn size(&self) -> u64 { self.0.len }
    fn read(&mut self, at: u64, buf: &mut [u8]) -> bool { self.0.read_at(at, buf).is_ok() }
}

/// `/^(application/pdf|application/octet-stream)(?:\s*;.*)?$/i`: the only pattern the app sends.
fn is_pdf_type(mime: &str) -> bool {
    let kind = mime.split(';').next().unwrap_or("").trim_end();
    kind.eq_ignore_ascii_case("application/pdf") || kind.eq_ignore_ascii_case("application/octet-stream")
}

fn open(blob: Blob, max_pages: u32, many: &str) -> Result<Doc, (i32, String)> {
    let failed = |e: ihn_pdf::Error| (-1, e.to_string());
    let mut source = BlobSource::new(&blob);
    let mut pdf = Pdf::open(&mut source).map_err(failed)?;
    if pdf.page_count() < 1 || pdf.page_count() > max_pages as usize {
        return Err((TOO_MANY, many.into()));
    }
    // Damaged extras do not stop a document whose pages can be read.
    let keywords = pdf.info("Keywords").ok().flatten().unwrap_or_default();
    let list = pdf.attachments().unwrap_or_default();
    let files = list.iter().map(|a| (a.name.clone(), pdf.attachment_size(a).unwrap_or(0))).collect();
    let pages = (0..pdf.page_count()).map(|i| pdf.page_info(i).map(|p| p.size())).collect::<Result<_, _>>().map_err(failed)?;
    drop(pdf);
    Ok(Doc { blob, pages, files, keywords, file: Mutex::default() })
}

fn attachment(blob: &Blob, name: &str, temp: &Arc<crate::blob::Temp>) -> Result<Blob, String> {
    let mut source = BlobSource::new(blob);
    let mut pdf = Pdf::open(&mut source).map_err(|e| e.to_string())?;
    let list = pdf.attachments().map_err(|e| e.to_string())?;
    // Later entries of a name replace earlier ones, as in the object pdf.js builds.
    let found = list.iter().rev().find(|a| a.name == name).ok_or("No such attachment")?;
    if let Ok(Some((at, n))) = pdf.attachment_range(found) {
        return Ok(blob.slice(at as f64, (at + n) as f64));
    }
    let mut data = Vec::new();
    pdf.attachment_to(found, &mut |part| {
        data.extend_from_slice(part);
        true
    })
    .map_err(|e| e.to_string())?;
    Ok(crate::fx::spill(data, "", temp))
}

/// `#rrggbb`, `#rgb` or a basic name as ARGB.
fn colour(css: &str) -> u32 {
    let hex = css.strip_prefix('#').unwrap_or("");
    let rgb = match hex.len() {
        6 => u32::from_str_radix(hex, 16).ok(),
        3 => u32::from_str_radix(hex, 16).ok().map(|v| ((v >> 8 & 15) << 16 | (v >> 4 & 15) << 8 | v & 15) * 0x11),
        _ => (css == "black").then_some(0),
    };
    0xff00_0000 | rgb.unwrap_or(0xff_ffff)
}

impl Core {
    fn pdf(&mut self, req: u32, id: u32) -> Option<Arc<Doc>> {
        match self.objs.get(id) {
            Some(Obj::Pdf(d)) => Some(d.clone()),
            _ => {
                self.fail(req, "No such PDF");
                None
            }
        }
    }

    pub(crate) fn pdf_effect(&mut self, code: u8, r: &mut Reader) -> Option<()> {
        if code == 0x55 {
            if let Some(Obj::Pdf(d)) = self.objs.release(r.u32()?) {
                if let Some(f) = &*crate::store::lock(&d.file) {
                    self.platform.request(0, op::PDF_CLOSE, &Args::new().path(&f.path).0);
                }
            }
            return Some(());
        }
        // `pdf_prepare`: there is no library to load.
        if code == 0x50 {
            return Some(());
        }
        let req = r.u32()?;
        let id = r.u32()?;
        if code == 0x51 {
            let (max_bytes, _types, _pixels, max_pages, large, many) = (r.f64()?, r.str()?, r.f64()?, r.u32()?, r.str()?, r.str()?.to_string());
            let blob = self.objs.blob(id).filter(|b| !b.is_empty() && b.len() as f64 <= max_bytes && (b.mime.is_empty() || is_pdf_type(&b.mime)));
            let Some(blob) = blob.cloned() else {
                self.io(req, TOO_LARGE, 0, large.as_bytes());
                return Some(());
            };
            let inbox = self.inbox.clone();
            let guard = self.reply(req);
            self.pool.run(move || {
                let doc = match open(blob, max_pages, &many) {
                    Ok(doc) => doc,
                    Err((code, text)) => return guard.send(code, None, text.into_bytes()),
                };
                inbox.push(Msg::Call(Box::new(move |core| {
                    guard.disarm();
                    let mut w = Writer::default();
                    w.u32(doc.pages.len() as u32);
                    w.str(&doc.keywords);
                    w.u32(doc.files.len() as u32);
                    for (name, size) in &doc.files {
                        w.str(name);
                        w.f64(*size as f64);
                    }
                    let obj = core.objs.hold(Obj::Pdf(Arc::new(doc)));
                    core.io(req, 0, obj, &w.buf);
                })));
            });
            return Some(());
        }
        let Some(doc) = self.pdf(req, id) else { return Some(()) };
        match code {
            0x52 => {
                let (first, count) = (r.u32()? as usize, r.u32()? as usize);
                let mut w = Writer::default();
                for (x, y) in doc.pages.iter().skip(first.max(1) - 1).take(count) {
                    w.f64(*x);
                    w.f64(*y);
                }
                self.io(req, 0, 0, &w.buf);
            }
            0x53 => {
                let (name, reply, temp) = (r.str()?.to_string(), self.reply(req), self.shared.temp.clone());
                self.pool.run(move || match attachment(&doc.blob, &name, &temp) {
                    Ok(b) => {
                        let size = (b.len() as f64).to_le_bytes().to_vec();
                        reply.send(0, Some(b), size);
                    }
                    Err(e) => reply.fail(e),
                });
            }
            0x54 => {
                let (page, scale, fill, mime, quality) = (r.u32()?, r.f64()?, colour(r.str()?), r.str()?.to_string(), r.f64()?);
                if page == 0 || page as usize > doc.pages.len() {
                    self.fail(req, "Invalid page request.");
                    return Some(());
                }
                self.pdf_file(doc, req, move |core, file| {
                    let out = core.shared.temp.path();
                    let args = Args::new().path(&file.path).u32(page - 1).f64(scale).u32(fill).str(&mime).f64(quality).path(&out);
                    core.ask(op::PDF_RENDER, args, move |core, code, data| {
                        // The source must exist until the page is drawn.
                        drop(file);
                        let mut r = Reader::new(&data);
                        let (Some(w), Some(h), Some(size)) = (r.u32().filter(|_| code == 0), r.u32(), r.f64()) else {
                            let _ = std::fs::remove_file(&out);
                            let text = String::from_utf8_lossy(&data);
                            return core.fail(req, if code == 0 || text.is_empty() { "The page could not be drawn" } else { &text });
                        };
                        let blob = Blob::file(BlobFile::temp(out), size as u64, &mime);
                        let mut a = Writer::default();
                        a.str(&core.blob_url(blob.clone()));
                        a.f64(w as f64);
                        a.f64(h as f64);
                        let obj = core.objs.hold(Obj::Blob(blob));
                        core.io(req, 0, obj, &a.buf);
                    });
                });
            }
            _ => return None,
        }
        Some(())
    }

    /// Runs `then` with the document as a file; a document in memory is written once.
    fn pdf_file(&mut self, doc: Arc<Doc>, req: u32, then: impl FnOnce(&mut Core, Arc<BlobFile>) + Send + 'static) {
        if let Some(f) = crate::store::lock(&doc.file).clone() {
            return then(self, f);
        }
        let (inbox, temp, guard) = (self.inbox.clone(), self.shared.temp.clone(), self.reply(req));
        self.pool.run(move || {
            // Two first pages at once: the lock makes the second one wait for the file.
            let file = {
                let mut slot = crate::store::lock(&doc.file);
                match &*slot {
                    Some(f) => Ok(f.clone()),
                    None => doc.blob.to_file(&temp).inspect(|f| *slot = Some(f.clone())),
                }
            };
            match file {
                Ok(f) => inbox.push(Msg::Call(Box::new(move |core| {
                    guard.disarm();
                    then(core, f);
                }))),
                Err(e) => guard.fail(e),
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn types_and_colours() {
        for (t, ok) in [("application/pdf", true), ("Application/PDF ; a=b", true), ("application/octet-stream", true), ("text/html", false), ("application/pdfx", false)] {
            assert_eq!(is_pdf_type(t), ok, "{t}");
        }
        assert_eq!(["#ffffff", "#102030", "#123", "white", "black"].map(colour), [0xffff_ffff, 0xff10_2030, 0xff11_2233, 0xffff_ffff, 0xff00_0000]);
    }
}
