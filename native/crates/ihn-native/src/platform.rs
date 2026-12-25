//! The seam to Android: [`Platform`] and the argument layouts of its requests (docs/native/CONTRACTS.md §3.2 documents
//! the same for the Kotlin side; this file is the source of truth).

use crate::blob::{Blob, PartRef};
use ihn_core::codec::Writer;
use std::path::Path;

/// What the engine asks of the system. Every method may be called from any thread and must not block.
pub trait Platform: Send + Sync {
    /// Schedule `Engine::pump` on the engine's thread.
    fn wake(&self);
    /// Start request `req`; it is answered with `Remote::complete`.
    fn request(&self, req: u32, op: u8, args: &[u8]);
    /// Locale-dependent formatting (`ihn_app::host::IntlOp`).
    fn intl(&self, op: u32, input: &str) -> String;
    fn log(&self, level: u32, text: &str);
}

/// `intl` operations beyond `ihn_app::host::IntlOp`.
pub mod intl {
    /// `family\0weight\0italic\0text` (`ihn_ui::computed::Family`; italic 0 or 1): the width of every UTF-16 unit in ems,
    /// shaped as the platform draws it, separated by spaces.
    pub const ADVANCES: u32 = 64;
    /// `family\0weight\0italic`: ascent, descent, line gap and x-height in ems, separated by spaces.
    pub const METRICS: u32 = 65;
}

/// Request ids of the engine; canvas requests keep the ids of the app, whose module numbers stay below 48.
pub const REQ_TAG: u32 = 0xfe << 24;

pub mod op {
    pub const HTTP: u8 = 1;
    pub const OPEN_URL: u8 = 2;
    pub const OAUTH: u8 = 3;
    pub const SHARE: u8 = 4;
    pub const PICK_FILES: u8 = 5;
    pub const SAVE_PDF: u8 = 6;
    pub const CLIPBOARD_WRITE: u8 = 7;
    pub const CLIPBOARD_READ: u8 = 8;
    pub const PDF_RENDER: u8 = 9;
    pub const IMAGE_DECODE: u8 = 10;
    pub const UPDATE_SETTINGS: u8 = 11;
    pub const NOTIFY: u8 = 12;
    pub const FULLSCREEN: u8 = 13;
    pub const BACKGROUND_SYNC: u8 = 14;
    pub const SECRET: u8 = 15;
    pub const PDF_CLOSE: u8 = 16;
    pub const CANVAS_ENCODE: u8 = 17;
    pub const CANCEL: u8 = 18;
    pub const EXIT: u8 = 19;
    pub const SELECT: u8 = 20;
    /// `u32 id, str language` (BCP 47; empty: the device's): turns one utterance into text, told in `chan::SPEECH` messages.
    pub const LISTEN: u8 = 21;
    pub const HUSH: u8 = 22;
}

/// Answers.
pub mod status {
    pub const DONE: i32 = 0;
    pub const UNAVAILABLE: i32 = -1;
    pub const FAILED: i32 = -2;
    pub const CANCELLED: i32 = -3;
    /// `HTTP`: no body bytes for `idle_ms`.
    pub const IDLE: i32 = -5;
}

/// `message` channels beyond `ihn_app::abi::chan`.
pub mod chan {
    /// `u32 req`: the response headers of an `HTTP` request arrived.
    pub const HEADERS: u8 = 0x80;
    /// `u32 req, bytes`: a part of the body of a good answer to a request with `http::PARTS`, before the whole.
    pub const PART: u8 = 0x83;
    pub const FILES: u8 = 0x81;
    pub const MEMORY: u8 = 0x82;
}

/// `lifecycle` codes beyond `ihn_app::abi::life`.
pub mod life {
    pub const DEEP_LINK: u8 = 64;
    pub const FLUSH: u8 = 65;
}

/// Arguments of a request.
#[derive(Default)]
pub struct Args(pub Vec<u8>);

impl Args {
    pub fn new() -> Args { Args::default() }
    fn with(mut self, f: impl FnOnce(&mut Writer)) -> Args {
        let mut w = Writer { buf: std::mem::take(&mut self.0) };
        f(&mut w);
        self.0 = w.buf;
        self
    }
    pub fn u8(self, v: u8) -> Args { self.with(|w| w.u8(v)) }
    pub fn u32(self, v: u32) -> Args { self.with(|w| w.u32(v)) }
    pub fn f64(self, v: f64) -> Args { self.with(|w| w.f64(v)) }
    pub fn str(self, v: &str) -> Args { self.with(|w| w.str(v)) }
    pub fn bytes(self, v: &[u8]) -> Args { self.with(|w| w.bytes(v)) }
    pub fn path(self, v: &Path) -> Args { self.str(&v.to_string_lossy()) }
}

/// Flags of an `HTTP` request.
pub mod http {
    pub const NO_STORE: u32 = 1;
    pub const HEAD_ONLY: u32 = 2;
    /// Sends the body also in parts, as they arrive (`chan::PART`).
    pub const PARTS: u32 = 4;
}

/// `HTTP` arguments; `out` streams the response body to a file.
pub fn http(method: &str, url: &str, headers: &str, flags: u32, idle_ms: f64, body: Option<&Blob>, out: Option<&Path>) -> Args {
    let mut a = Args::new().str(method).str(url).str(headers).u32(flags).f64(idle_ms).u32(body.map_or(0, |b| b.parts().len() as u32));
    for part in body.into_iter().flat_map(Blob::parts) {
        a = match part {
            PartRef::Mem(b) => a.u8(1).bytes(b),
            PartRef::File(p, off, len) => a.u8(2).path(p).f64(off as f64).f64(len as f64),
        };
    }
    match out {
        Some(p) => a.path(p),
        None => a.str(""),
    }
}

/// A file the platform hands over (`PICK_FILES`, `CLIPBOARD_READ`, dropped files).
pub fn read_files(r: &mut ihn_core::codec::Reader) -> Option<Vec<Blob>> {
    let n = r.u32()?;
    (0..n)
        .map(|_| {
            let (path, name, mime, size, modified) = (r.str()?, r.str()?, r.str()?, r.f64()?, r.f64()?);
            let mut blob = Blob::file(crate::blob::BlobFile::temp(path.into()), size as u64, mime);
            blob.name = name.into();
            blob.modified = modified;
            Some(blob)
        })
        .collect()
}
