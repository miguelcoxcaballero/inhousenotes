//! What opening a PDF needs, read by `ihn-pdf` in the reader worker (`host/pdf.js`, role `worker_role::PDF`): page
//! count, Keywords, embedded files, page sizes. pdf.js is only loaded to draw a page, or for a file this reader leaves
//! to it: encrypted, damaged or unreadable ones, so that what they open to and the messages stay pdf.js's.
//!
//! Every message is `[u8 op][u32 req]…` with the file as blob 0 and stands alone: the file is parsed again, which
//! costs less than keeping it. Answers: `[u8 PDF][u8 op][u32 req][u8 ok]` + the data of the pdf.js effect of the same
//! name (`doc::open::pdf`), as `fx::WORKER_POST`, or `fx::WORKER_BLOB` for an embedded file.

use crate::app::worker_role;
use crate::export::assemble::{self, HostSink, HostSource};
use crate::Host;
use ihn_core::codec::{Reader, Writer};
use ihn_pdf::{Pdf, Sink};
use std::cell::RefCell;

/// `[]` → `u32 pages, str keywords, u32 n, n × (str name, f64 size)`.
pub const OPEN: u8 = 1;
/// `[u32 first (1-based)][u32 count]` → `count × (f64 w, f64 h)` at scale 1 (fewer at the end of the file).
pub const PAGES: u8 = 2;
/// `[str name]` → obj = the file, `f64 size`.
pub const ATTACHMENT: u8 = 3;

pub fn worker(host: &mut dyn Host, msg: &[u8]) {
    let mut r = Reader::new(msg);
    let (Some(op), Some(req)) = (r.u8(), r.u32()) else { return };
    let mut w = Writer::default();
    w.u8(worker_role::PDF);
    w.u8(op);
    w.u32(req);
    w.u8(1);
    let head = w.buf.len();
    match answer(host, op, &mut r, &mut w) {
        Some(true) => assemble::post_file(host, "application/octet-stream", &w.buf),
        Some(false) => assemble::post(host, &w),
        None => {
            w.buf.truncate(head);
            w.buf[head - 1] = 0;
            assemble::post(host, &w);
        }
    }
}

/// `Some(true)`: the answer comes with a Blob. `None`: a file for pdf.js.
fn answer(host: &mut dyn Host, op: u8, r: &mut Reader, w: &mut Writer) -> Option<bool> {
    let host = RefCell::new(host);
    let mut src = HostSource::new(&host, 0)?;
    let mut pdf = Pdf::open(&mut src).ok()?;
    if pdf.is_encrypted() || pdf.was_rebuilt() || pdf.page_count() == 0 {
        return None;
    }
    match op {
        OPEN => {
            w.u32(pdf.page_count() as u32);
            w.str(&pdf.info("Keywords").ok()?.unwrap_or_default());
            let files = pdf.attachments().ok()?;
            w.u32(files.len() as u32);
            for f in &files {
                w.str(&f.name);
                w.f64(pdf.attachment_size(f).ok()? as f64);
            }
            Some(false)
        }
        PAGES => {
            let first = (r.u32()?.max(1) - 1) as usize;
            for i in (first..pdf.page_count()).take(r.u32()? as usize) {
                let (width, height) = pdf.page_info(i).ok()?.size();
                w.f64(width);
                w.f64(height);
            }
            Some(false)
        }
        ATTACHMENT => {
            let name = r.str()?;
            let file = pdf.attachments().ok()?.into_iter().find(|f| f.name == name)?;
            let mut sink = HostSink::new(&host);
            let mut size = 0;
            match pdf.attachment_range(&file).ok()? {
                // Stored as it is: the bytes go from Blob to Blob.
                Some((at, len)) if sink.splice(0, at, len) => size = len,
                _ => pdf
                    .attachment_to(&file, &mut |d| {
                        size += d.len() as u64;
                        sink.write(d);
                        true
                    })
                    .ok()?,
            }
            sink.flush();
            w.f64(size as f64);
            Some(true)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::abi::{fam, fx};
    use crate::doc::open::pdf::Opened;
    use crate::host::FakeHost;
    use ihn_pdf::{Builder, Info, Keywords};

    fn file() -> Vec<u8> {
        let mut out = Vec::new();
        let mut b = Builder::new(&mut out, 3);
        (0..3).for_each(|i| b.draw(i, 100.0 + i as f64, 50.0, true, None));
        b.attach("IHN6-big", &mut &[&[0xff, 0xd8][..], &[7; 90_000]].concat()[..], 0.0).unwrap();
        b.attach("text", &mut &[b'a'; 5000][..], 0.0).unwrap();
        b.finish(&Info { title: "", subject: "", creator: "", producer: "", time: 0.0, keywords: Keywords::Packed { prefix: "STROKES_Z:!;IHN6:", data: b"abc" } });
        out
    }

    fn ask(host: &mut FakeHost, op: u8, fill: impl FnOnce(&mut Writer)) -> (u8, Vec<u8>) {
        let mut w = Writer::default();
        w.u8(op);
        w.u32(77);
        fill(&mut w);
        worker(host, &w.buf);
        let buf = std::mem::take(&mut host.out.w.buf);
        // The last record is the answer.
        let (mut r, mut last) = (Reader::new(&buf), (0, &buf[..0]));
        while let (Some(fam::FX), Some(op)) = (r.u8(), r.u8()) {
            last = (op, r.bytes().unwrap());
        }
        let mut r = Reader::new(last.1);
        if last.0 == fx::WORKER_POST {
            r.u32();
        } else {
            (r.str(), r.bytes());
        }
        let msg = r.bytes().unwrap();
        assert_eq!(msg[..6], [worker_role::PDF, op, 77, 0, 0, 0]);
        (msg[6], msg[7..].to_vec())
    }

    #[test]
    fn answers_what_pdf_js_answered() {
        let mut host = FakeHost::default();
        assert_eq!(ask(&mut host, OPEN, |_| {}), (0, vec![]));
        host.blobs.insert(0, file());
        let (ok, data) = ask(&mut host, OPEN, |_| {});
        let opened = Opened::parse(&data).unwrap();
        assert_eq!((ok, opened.pages, &opened.attachments[..]), (1, 3, &[("IHN6-big".to_string(), 90_002.0), ("text".to_string(), 5000.0)][..]));
        assert!(opened.keywords.starts_with("STROKES_Z:!;IHN6:eJ"));
        let (_, data) = ask(&mut host, PAGES, |w| {
            w.u32(2);
            w.u32(9);
        });
        let sizes: Vec<f64> = data.chunks(8).map(|c| f64::from_le_bytes(c.try_into().unwrap())).collect();
        assert_eq!(sizes, [101.0, 50.0, 102.0, 50.0]);
        for (name, size) in [("IHN6-big", 90_002.0f64), ("text", 5000.0)] {
            assert_eq!(ask(&mut host, ATTACHMENT, |w| w.str(name)), (1, size.to_le_bytes().to_vec()));
        }
        assert_eq!(ask(&mut host, ATTACHMENT, |w| w.str("other")), (0, vec![]));
        // Damaged: the cross-reference is gone.
        let cut = file();
        host.blobs.insert(0, cut[..cut.len() - 30].to_vec());
        assert_eq!(ask(&mut host, OPEN, |_| {}), (0, vec![]));
    }
}
