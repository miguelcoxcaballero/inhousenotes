//! Validate each framed record, count actual live-ink draw commands, and answer
//! image requests as unavailable (the host has no Android pixels to encode).
use ihn_core::codec::Reader;
use ihn_core::render::cmd::op;
use ihn_native::ui::LIVE_INK;
use std::collections::BTreeSet;

#[derive(Default)]
pub struct Display {
    live: BTreeSet<u32>,
    selected: u32,
    pub ink: usize,
    pub requests: usize,
}
impl Display {
    pub fn consume(&mut self, buf: &[u8], mut reply: impl FnMut(u32)) -> Option<()> {
        let mut r = Reader::new(buf);
        while !r.buf.is_empty() {
            let (family, code, payload) = (r.u8()?, r.u8()?, r.bytes()?);
            if family == 2 {
                if code != 1 {
                    return None;
                }
                self.canvas(Reader::new(payload), &mut reply)?;
            }
        }
        Some(())
    }
    fn canvas(&mut self, mut r: Reader, reply: &mut dyn FnMut(u32)) -> Option<()> {
        while let Some(code) = r.u8() {
            match code {
                op::CREATE => {
                    r.u32()?;
                    if r.u8()? != 0 {
                        r.take(8)?;
                    }
                }
                op::BIND => {
                    let (surf, key) = (r.u32()?, r.u32()?);
                    if key & LIVE_INK != 0 {
                        self.live.insert(surf);
                    } else {
                        self.live.remove(&surf);
                    }
                }
                op::DROP => {
                    self.live.remove(&r.u32()?);
                }
                op::CTX | op::SELECT => {
                    self.selected = r.u32()?;
                    if code == op::CTX {
                        r.u8()?;
                    }
                }
                op::TO_DATA_URL | op::ASYNC_DATA_URL | op::TO_BLOB | op::IMAGE_URL => {
                    r.u32()?;
                    let req = r.u32()?;
                    r.bytes()?;
                    if code != op::IMAGE_URL {
                        r.f64()?;
                    }
                    self.requests += 1;
                    reply(req);
                }
                op::STROKE | op::FILL | op::STROKE_PATH | op::FILL_PATH => {
                    if matches!(code, op::STROKE_PATH | op::FILL_PATH) {
                        r.u32()?;
                    }
                    self.ink += usize::from(self.live.contains(&self.selected));
                }
                op::DRAW_IMAGE => {
                    r.u8()?;
                    r.u32()?;
                    let n = r.u8()?;
                    if !matches!(n, 2 | 4 | 8) {
                        return None;
                    }
                    r.take(8 * n as usize)?;
                }
                op::SAVE
                | op::RESTORE
                | op::BEGIN_PATH
                | op::CLIP
                | op::PATH_END
                | op::CLOSE_PATH => {}
                op::IMAGE_DROP | op::PATH_BEGIN | op::PATH_DROP => {
                    r.u32()?;
                }
                op::WIDTH
                | op::HEIGHT
                | op::ROTATE
                | op::LINE_WIDTH
                | op::GLOBAL_ALPHA
                | op::SHADOW_BLUR => {
                    r.take(8)?;
                }
                op::SET_TRANSFORM | op::BEZIER_TO => {
                    r.take(48)?;
                }
                op::SCALE | op::TRANSLATE | op::MOVE_TO | op::LINE_TO => {
                    r.take(16)?;
                }
                op::QUAD_TO
                | op::RECT
                | op::CLEAR_RECT
                | op::FILL_RECT
                | op::STROKE_RECT
                | op::READ_PIXELS => {
                    r.take(32)?;
                }
                op::ARC | op::ROUND_RECT => {
                    r.take(40)?;
                }
                op::LINE_CAP | op::LINE_JOIN | op::COMPOSITE => {
                    r.u8()?;
                }
                op::FILL_STYLE
                | op::STROKE_STYLE
                | op::FILTER
                | op::SHADOW_COLOR
                | op::FONT
                | op::TEXT_ALIGN
                | op::TEXT_BASELINE => {
                    r.bytes()?;
                }
                op::LINE_DASH => {
                    let n = r.u8()?;
                    r.take(8 * n as usize)?;
                }
                op::RADIAL_FILL => {
                    r.take(48)?;
                    for _ in 0..r.u8()? {
                        r.f64()?;
                        r.bytes()?;
                    }
                }
                op::FILL_TEXT => {
                    r.bytes()?;
                    r.take(16)?;
                }
                _ => return None,
            }
        }
        Some(())
    }
}

#[test]
fn count_only_ink_on_the_live_surface() {
    use ihn_core::codec::Writer;
    let mut w = Writer::default();
    let m = w.rec(2, 1);
    w.u8(op::BIND);
    w.u32(1);
    w.u32(7 | LIVE_INK);
    w.u8(op::SELECT);
    w.u32(1);
    w.u8(op::FILL_PATH);
    w.u32(12);
    w.u8(op::SELECT);
    w.u32(2);
    w.u8(op::FILL);
    w.u8(op::TO_BLOB);
    w.u32(2);
    w.u32(44);
    w.str("image/png");
    w.f64(1.);
    w.end(m);
    let mut d = Display::default();
    d.consume(&w.buf, |req| assert_eq!(req, 44)).unwrap();
    assert_eq!((d.ink, d.requests), (1, 1));
    w.buf.pop();
    assert!(d.consume(&w.buf, |_| panic!()).is_none());
}
