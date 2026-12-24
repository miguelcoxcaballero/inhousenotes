//! Family 2 on its way to the platform: walks each batch of `ihn_core::render::cmd` commands, replaces what only the
//! engine can resolve (canvas elements, blobs, blob URLs, SVG images) and remembers which answers are expected.

use crate::blob::BlobFile;
use crate::host::Core;
use crate::svg::Template;
use crate::ui::Ui;
use ihn_app::abi::Node;
use ihn_core::codec::{Reader, Writer};
use ihn_core::render::cmd::op;
use std::collections::HashMap;
use std::sync::Arc;

/// What an answer to a canvas request becomes.
enum Wanted {
    /// The image as a `data:` URL.
    DataUrl(String),
    /// The image as a Blob.
    Blob(String),
    /// `f64 width, f64 height`.
    Size,
}

#[derive(Default)]
pub struct Canvas {
    /// The element key of each bound surface.
    keys: HashMap<u32, u32>,
    wanted: HashMap<u32, Wanted>,
    /// Files the platform reads an image from, until the image is dropped.
    files: HashMap<u32, Arc<BlobFile>>,
    /// The same for the images of the UI.
    shown: HashMap<u32, Arc<BlobFile>>,
    templates: HashMap<u32, &'static Template>,
}

/// Skips the arguments of a command whose layout is fixed.
fn skip(op: u8, r: &mut Reader) -> Option<()> {
    let f = |r: &mut Reader, n: usize| r.take(8 * n).map(drop);
    match op {
        op::SAVE | op::RESTORE | op::BEGIN_PATH | op::CLIP | op::STROKE | op::FILL | op::PATH_END | op::CLOSE_PATH => Some(()),
        op::DROP | op::SELECT | op::PATH_BEGIN | op::STROKE_PATH | op::FILL_PATH | op::PATH_DROP => r.u32().map(drop),
        op::WIDTH | op::HEIGHT => r.take(8).map(drop),
        op::CTX => r.take(5).map(drop),
        op::SET_TRANSFORM | op::BEZIER_TO => f(r, 6),
        op::SCALE | op::TRANSLATE | op::MOVE_TO | op::LINE_TO => f(r, 2),
        op::ROTATE | op::LINE_WIDTH | op::GLOBAL_ALPHA | op::SHADOW_BLUR => f(r, 1),
        op::QUAD_TO | op::RECT | op::CLEAR_RECT | op::FILL_RECT | op::STROKE_RECT | op::READ_PIXELS => f(r, 4),
        op::ARC | op::ROUND_RECT => f(r, 5),
        op::LINE_CAP | op::LINE_JOIN | op::COMPOSITE => r.u8().map(drop),
        op::FILL_STYLE | op::STROKE_STYLE | op::FILTER | op::SHADOW_COLOR | op::FONT | op::TEXT_ALIGN | op::TEXT_BASELINE => r.bytes().map(drop),
        op::LINE_DASH => {
            let n = r.u8()? as usize;
            f(r, n)
        }
        op::RADIAL_FILL => {
            f(r, 6)?;
            for _ in 0..r.u8()? {
                f(r, 1)?;
                r.bytes()?;
            }
            Some(())
        }
        op::FILL_TEXT => {
            r.bytes()?;
            f(r, 2)
        }
        op::CREATE => {
            r.u32()?;
            if r.u8()? != 0 { r.take(8).map(drop) } else { Some(()) }
        }
        _ => None,
    }
}

impl Core {
    /// Appends one batch to the stream, with the elements of `ui` as the keys the platform knows.
    pub(crate) fn canvas_batch(&mut self, batch: &[u8], ui: Option<&mut Ui>) {
        let mut w = Writer { buf: std::mem::take(&mut self.stream) };
        let mark = w.rec(2, 1);
        if self.canvas_commands(batch, &mut w, ui).is_none() {
            self.log(3, "ihn: malformed canvas batch");
        }
        w.end(mark);
        self.stream = w.buf;
    }

    fn canvas_commands(&mut self, batch: &[u8], w: &mut Writer, mut ui: Option<&mut Ui>) -> Option<()> {
        let mut r = Reader::new(batch);
        // Commands that pass through are copied in runs.
        let mut from = r.buf;
        macro_rules! cut {
            ($at:expr) => {
                w.raw(&from[..from.len() - $at.len()])
            };
        }
        while !r.is_empty() {
            let at = r.buf;
            let code = r.u8()?;
            match code {
                op::BIND => {
                    let (surf, node) = (r.u32()?, r.u32()?);
                    cut!(at);
                    w.u8(op::BIND);
                    w.u32(surf);
                    // An element made from markup has a size no command ever sets.
                    let (key, width, height) = ui.as_mut().map_or((0, 300, 150), |ui| crate::ui::canvas(ui, Node(node)));
                    w.u32(key);
                    for (code, v) in [(op::WIDTH, width), (op::HEIGHT, height)] {
                        w.u8(code);
                        w.u32(surf);
                        w.u32(v);
                    }
                    self.canvas.keys.insert(surf, key);
                    from = r.buf;
                }
                op::WIDTH | op::HEIGHT => {
                    let (surf, v) = (r.u32()?, r.u32()?);
                    if let (Some(ui), Some(key)) = (&mut ui, self.canvas.keys.get(&surf)) {
                        crate::ui::canvas_size(ui, *key, if code == op::WIDTH { "width" } else { "height" }, v);
                    }
                }
                op::DROP => drop(self.canvas.keys.remove(&r.u32()?)),
                op::DRAW_IMAGE => {
                    let (kind, id, argc) = (r.u8()?, r.u32()?, r.u8()?);
                    let mut a = [0f64; 8];
                    for v in a.iter_mut().take(argc as usize) {
                        *v = r.f64()?;
                    }
                    if let Some(t) = self.canvas.templates.get(&id).filter(|_| kind == 1) {
                        cut!(at);
                        t.draw(w, &a[..argc.min(8) as usize]);
                        from = r.buf;
                    }
                }
                op::TO_DATA_URL | op::ASYNC_DATA_URL | op::TO_BLOB => {
                    let (_, req, mime, _) = (r.u32()?, r.u32()?, r.str()?.to_string(), r.f64()?);
                    self.canvas.wanted.insert(req, if code == op::TO_BLOB { Wanted::Blob(mime) } else { Wanted::DataUrl(mime) });
                }
                op::IMAGE_URL | op::IMAGE_BLOB => {
                    let (image, req) = (r.u32()?, r.u32()?);
                    self.canvas.templates.remove(&image);
                    let (mut file, mut url, mut missing) = (None, "", false);
                    if code == op::IMAGE_URL {
                        url = r.str()?;
                        if let Some(t) = Template::named(url) {
                            cut!(at);
                            from = r.buf;
                            self.canvas.templates.insert(image, t);
                            let mut size = Writer::default();
                            size.f64(t.size().0);
                            size.f64(t.size().1);
                            self.io(req, 0, 0, &size.buf);
                            continue;
                        }
                        if url.starts_with("blob:") {
                            file = self.urls.get(url).cloned();
                            missing = file.is_none();
                        }
                    } else {
                        file = self.objs.blob(r.u32()?).cloned();
                        missing = file.is_none();
                    }
                    if !missing && file.is_none() {
                        self.canvas.wanted.insert(req, Wanted::Size);
                        continue;
                    }
                    cut!(at);
                    from = r.buf;
                    let Some(file) = file.and_then(|b| b.to_file(&self.shared.temp).ok()) else {
                        self.io(req, 1, 0, &[]);
                        continue;
                    };
                    self.canvas.wanted.insert(req, Wanted::Size);
                    w.u8(op::IMAGE_URL);
                    w.u32(image);
                    w.u32(req);
                    w.str(&file_url(&file));
                    self.canvas.files.insert(image, file);
                }
                op::IMAGE_DROP => {
                    let image = r.u32()?;
                    self.canvas.files.remove(&image);
                    if self.canvas.templates.remove(&image).is_some() {
                        cut!(at);
                        from = r.buf;
                    }
                }
                _ => skip(code, &mut r)?,
            }
        }
        w.raw(from);
        Some(())
    }

    /// Appends what the UI has painted. The platform cannot read `blob:` URLs: it gets a file, which stays until it
    /// drops the image, because the app may revoke the URL as soon as it has loaded.
    pub(crate) fn paint(&mut self, ui: &mut Ui) {
        const RENDER: u8 = 5;
        const IMAGE_REQ: u8 = 5;
        const IMAGE_FREE: u8 = 6;
        let start = self.stream.len();
        ui.paint(&mut self.stream);
        let painted = self.stream.split_off(start);
        let mut w = Writer { buf: std::mem::take(&mut self.stream) };
        let (mut at, mut from) = (0, 0);
        while let Some(&[family, code, a, b, c, d]) = painted.get(at..at + 6) {
            let end = at + 6 + u32::from_le_bytes([a, b, c, d]) as usize;
            let mut r = Reader::new(painted.get(at + 6..end).unwrap_or_default());
            match (family, code, r.u32()) {
                (RENDER, IMAGE_REQ, Some(image)) => {
                    let url = r.str().filter(|u| u.starts_with("blob:"));
                    if let Some(url) = url {
                        w.raw(&painted[from..at]);
                        from = end;
                        match self.urls.get(url).and_then(|b| b.to_file(&self.shared.temp).ok()) {
                            Some(file) => {
                                let mark = w.rec(RENDER, IMAGE_REQ);
                                w.u32(image);
                                w.str(&file_url(&file));
                                w.end(mark);
                                self.canvas.shown.insert(image, file);
                            }
                            None => self.inbox.push(crate::inbox::Msg::Image { image, size: None }),
                        }
                    }
                }
                (RENDER, IMAGE_FREE, Some(image)) => drop(self.canvas.shown.remove(&image)),
                _ => {}
            }
            at = end;
        }
        w.raw(&painted[from..]);
        self.stream = w.buf;
    }

    /// The platform answered a request of the canvas stream.
    pub(crate) fn canvas_answer(&mut self, req: u32, status: i32, data: Vec<u8>) {
        let Some(wanted) = self.canvas.wanted.remove(&req) else { return };
        let ok = status == 0 && !data.is_empty();
        match wanted {
            _ if !ok => self.io(req, 1, 0, &[]),
            Wanted::Size => self.io(req, 0, 0, &data),
            Wanted::DataUrl(mime) => {
                let url = format!("data:{};base64,{}", image_mime(&data).unwrap_or(&mime), ihn_core::codec::b64_encode(&data, false));
                self.io(req, 0, 0, url.as_bytes());
            }
            Wanted::Blob(mime) => {
                let mime = image_mime(&data).unwrap_or(&mime).to_string();
                self.io_blob(req, 0, crate::blob::Blob::mem(data, &mime));
            }
        }
    }
}

/// Encoders fall back to PNG for types they do not know, and the result says so.
fn image_mime(b: &[u8]) -> Option<&'static str> {
    match b {
        [0x89, b'P', b'N', b'G', ..] => Some("image/png"),
        [0xff, 0xd8, ..] => Some("image/jpeg"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some("image/webp"),
        _ => None,
    }
}

pub(crate) fn file_url(file: &BlobFile) -> String { format!("file://{}", file.path.display()) }
