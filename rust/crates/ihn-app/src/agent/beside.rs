//! A file of the person's Drive beside the notebook, to look at while they write. The companion opens it and can
//! write on it; that writing lives in memory, on a layer above the pages: the file is only ever read.

use super::files::{self, File};
use super::ink::{self, Ghost, Paper};
use super::talk::Item;
use crate::abi::{listen, ptr, ret, PointerBatch};
use crate::tag;
use crate::doc::open::pdf as pdfjs;
use crate::dom::Prop;
use crate::drive::client;
use crate::editor::{pages, toolbar, viewport};
use crate::host::{LsOp, Metric};
use ihn_core::render::cmd::Surf;
use ihn_core::render::overlay;
use crate::shell::fx::{self, Response};
use crate::home::cards::esc;
use crate::{shell, App, Host, Io, Mod, Node, Ui};
use ihn_core::codec::Reader;
use ihn_core::jsfmt::num;
use ihn_core::op::Color;

pub const L_CLOSE: u32 = tag(Mod::Agent, 23);
pub const L_SCROLL: u32 = tag(Mod::Agent, 24);
pub const L_LOADED: u32 = tag(Mod::Agent, 25);
pub const L_SIDE: u32 = tag(Mod::Agent, 26);
pub const L_SIZE: u32 = tag(Mod::Agent, 27);
pub const L_SIZE_KEY: u32 = tag(Mod::Agent, 28);

/// `localStorage`: `left|right WIDTH HEIGHT`, the side and the per cent of the screen that the file takes beside and below.
const LS: &str = "inhouse_beside";
const LEAST: f64 = 25.0;
const MOST: f64 = 75.0;

/// Where the file goes and how much room it takes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    left: bool,
    w: f64,
    h: f64,
}

impl Default for Place {
    fn default() -> Self { Place { left: false, w: 50.0, h: 45.0 } }
}

impl Place {
    fn parse(s: &str) -> Place {
        let mut parts = s.split(' ');
        let left = parts.next() == Some("left");
        let mut part = |or: f64| parts.next().and_then(|v| v.parse::<f64>().ok()).filter(|v| (LEAST..=MOST).contains(v)).unwrap_or(or);
        Place { left, w: part(50.0), h: part(45.0) }
    }
    fn text(&self) -> String { format!("{} {} {}", if self.left { "left" } else { "right" }, num(self.w), num(self.h)) }
}

/// The longest side of a page in units of the companion's ink: an A4 page then has those of the notebook.
const LONG: f64 = 1123.0;
/// Pixels between two pages, and the longest side of a page's picture.
const GAP: f64 = 12.0;
const SHARP: f64 = 2600.0;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Step {
    #[default]
    Idle,
    Download,
    Text,
    Open,
    Sizes,
    Picture,
    Draw,
}

struct Page {
    node: Node,
    /// In units of the ink, and in points of the PDF. 0: not known yet.
    w: f64,
    h: f64,
    points: f64,
    /// The picture: its element, its URL and the blob behind it, and how wide it was made.
    img: Option<(Node, String, u32)>,
    px: f64,
    ghosts: Vec<Ghost>,
    sheet: Option<(Node, Surf, (u32, u32), f64)>,
}

pub struct Beside {
    pub file: File,
    step: Step,
    req: u32,
    blob: u32,
    pdf: u32,
    pages: Vec<Page>,
    drawing: usize,
    /// Where to go once the pages are there.
    page: u32,
    notes: Vec<(u32, Item)>,
    color: Option<Color>,
    pen: f64,
    /// Clock of the writing in progress.
    writing: Option<f64>,
    /// The notebook's zoom before it had to share the screen, and since.
    zoom: (f64, f64),
    place: Place,
    /// The pointer on the bar, how far from the edge it took it, and the page and the part of it that stay on top.
    drag: Option<(i32, f64, (usize, f64))>,
}

impl Beside {
    /// The open PDF and its number of pages.
    pub fn pdf(&self) -> Option<(u32, u32)> { (self.pdf != 0 && !self.pages.is_empty()).then_some((self.pdf, self.pages.len() as u32)) }
}

fn state(app: &mut App) -> Option<&mut Beside> { app.st.agent.beside.as_mut() }

/// Opens `file` at `page` with `notes` on it. `pdf`: it is open already.
pub fn open(app: &mut App, host: &mut dyn Host, file: File, page: u32, notes: Vec<(u32, Item)>, ink: (Color, f64), pdf: Option<(u32, u32)>) {
    if let Some(b) = state(app).filter(|b| b.file.id == file.id) {
        (b.page, b.color, b.pen) = (page, Some(ink.0), ink.1);
        if !notes.is_empty() {
            b.notes = notes;
        }
        if let Some((pdf, _)) = pdf.filter(|p| p.0 != b.pdf) {
            pdfjs::close(host.out(), pdf);
        }
        return arrive(app, host);
    }
    close(app, host);
    let top = host.rect(Ui::CANVAS_VIEWPORT).y;
    let out = host.out();
    out.style(Ui::EDITOR_VIEW, "--beside-top", Some(&format!("{}px", num(top))));
    out.text(Ui::BESIDE_NAME, &file.name);
    out.html(Ui::BESIDE_PAGES, "<p class=\"beside-wait\">Opening…</p>");
    out.class(Ui::EDITOR_VIEW, "beside", true);
    let place = Place::parse(&host.ls(LsOp::Get, LS, None).unwrap_or_default());
    put(host, place);
    fx::dispatch_resize(host.out());
    let what = files::kind(&file.mime);
    let url = files::content_url(&file);
    app.st.agent.beside = Some(Beside { file, step: Step::Idle, req: 0, blob: 0, pdf: pdf.map_or(0, |p| p.0), pages: Vec::new(), drawing: 0, page, notes, color: Some(ink.0), pen: ink.1, writing: None, zoom: (1.0, 1.0), place, drag: None });
    let was = app.st.editor_viewport.zoom;
    viewport::refit(app, host, was, true);
    let zoom = (was, app.st.editor_viewport.zoom);
    toolbar::make_room(app, host);
    if let Some(b) = state(app) {
        b.zoom = zoom;
    }
    match (pdf, url) {
        (Some((pdf, count)), _) => sizes(app, host, pdf, count),
        (None, Some(url)) => {
            let req = client::request(app, host, Mod::Agent, files::get(&url, what != "text"));
            if let Some(b) = state(app) {
                (b.step, b.req) = (if what == "text" { Step::Text } else { Step::Download }, req);
            }
        }
        _ => fail(host, "This kind of file cannot be opened here."),
    }
}

// ---- its place --------------------------------------------------------------------------------------------------

fn put(host: &mut dyn Host, p: Place) {
    let out = host.out();
    out.class(Ui::EDITOR_VIEW, "beside-left", p.left);
    out.style(Ui::EDITOR_VIEW, "--beside-w", Some(&format!("{}%", num(p.w))));
    out.style(Ui::EDITOR_VIEW, "--beside-h", Some(&format!("{}svh", num(p.h))));
}

fn below(host: &mut dyn Host) -> bool { host.rect(Ui::BESIDE).w >= host.metric(Node::WINDOW, Metric::InnerWidth) - 1.0 }

/// The page at the top of the pane and how much of it is above.
fn anchor(app: &mut App, host: &mut dyn Host) -> (usize, f64) {
    let r = host.rect(Ui::BESIDE_PAGES);
    let Some((first, tops)) = layout(app, host) else { return (0, 0.0) };
    let at = r.y - first.y;
    let i = tops.iter().rposition(|t| *t <= at).unwrap_or(0);
    (i, (at - tops[i]) / first.w.max(1.0))
}

/// Puts the file in another place; what they see of it and of the notebook stays where it was.
fn settle(app: &mut App, host: &mut dyn Host, place: Place, held: (usize, f64)) {
    let now = app.st.editor_viewport.zoom;
    let Some(b) = state(app) else { return };
    b.place = place;
    // The size of the notebook follows the room, up to the one it had, unless they chose another meanwhile.
    let most = if now == b.zoom.1 { b.zoom.0 } else { now };
    b.zoom.0 = most;
    put(host, place);
    viewport::refit(app, host, most, true);
    let zoom = app.st.editor_viewport.zoom;
    if let Some(b) = state(app) {
        b.zoom.1 = zoom;
    }
    toolbar::keep_clear(app, host);
    crate::home::scroll::schedule(app, host);
    if let Some((first, tops)) = layout(app, host) {
        let r = host.rect(Ui::BESIDE_PAGES);
        let to = host.metric(Ui::BESIDE_PAGES, Metric::ScrollTop) + first.y + tops[held.0.min(tops.len() - 1)] + held.1 * first.w - r.y;
        host.out().prop(Ui::BESIDE_PAGES, "scrollTop", Prop::Num(to.max(0.0)));
    }
}

/// They let the file where it is now: it is remembered, and drawn as sharp as its new size asks for.
fn settled(app: &mut App, host: &mut dyn Host) {
    let Some(place) = state(app).map(|b| b.place) else { return };
    host.ls(LsOp::Set, LS, Some(&place.text()));
    let part = if below(host) { place.h } else { place.w };
    host.out().attr(Ui::BESIDE_SIZE, "aria-valuenow", Some(&num(ihn_core::jsmath::round(part))));
    fx::dispatch_resize(host.out());
    show(app, host);
}

/// To the other side.
pub fn side(app: &mut App, host: &mut dyn Host) {
    let held = anchor(app, host);
    let Some(place) = state(app).map(|b| Place { left: !b.place.left, ..b.place }) else { return };
    settle(app, host, place, held);
    settled(app, host);
}

/// The bar between the file and the notebook.
#[inline(never)]
pub fn size(app: &mut App, host: &mut dyn Host, p: &PointerBatch) -> u32 {
    let Some(place) = state(app).map(|b| b.place) else { return 0 };
    let under = below(host);
    let whole = if under { host.metric(Node::WINDOW, Metric::InnerHeight) } else { host.metric(Node::WINDOW, Metric::InnerWidth) }.max(1.0);
    // Pixels that the file would take with its edge under the pointer.
    let reach = if under { whole - p.raw.y } else if place.left { p.raw.x } else { whole - p.raw.x };
    match p.kind {
        ptr::DOWN if p.button == 0 => {
            let held = anchor(app, host);
            let r = host.rect(Ui::BESIDE);
            if let Some(b) = state(app) {
                b.drag = Some((p.pointer_id, if under { r.h } else { r.w } - reach, held));
            }
            host.out().pointer_capture(Ui::BESIDE_SIZE, p.pointer_id, true);
        }
        ptr::MOVE => {
            let Some((_, off, held)) = state(app).and_then(|b| b.drag).filter(|d| d.0 == p.pointer_id) else { return 0 };
            let part = ((reach + off) / whole * 100.0).clamp(LEAST, MOST);
            settle(app, host, if under { Place { h: part, ..place } } else { Place { w: part, ..place } }, held);
        }
        ptr::UP | ptr::CANCEL | ptr::LOST_CAPTURE => {
            if state(app).and_then(|b| b.drag.take_if(|d| d.0 == p.pointer_id)).is_some() {
                settled(app, host);
            }
            return 0;
        }
        _ => return 0,
    }
    ret::PREVENT_DEFAULT | ret::STOP_PROPAGATION
}

/// The arrows move the bar.
pub fn size_key(app: &mut App, host: &mut dyn Host, key: &str) {
    let Some(place) = state(app).map(|b| b.place) else { return };
    let under = below(host);
    let by = match key {
        "ArrowUp" if under => 5.0,
        "ArrowDown" if under => -5.0,
        "ArrowRight" if !under => if place.left { 5.0 } else { -5.0 },
        "ArrowLeft" if !under => if place.left { -5.0 } else { 5.0 },
        _ => return,
    };
    let held = anchor(app, host);
    let new = |v: f64| (v + by).clamp(LEAST, MOST);
    settle(app, host, if under { Place { h: new(place.h), ..place } } else { Place { w: new(place.w), ..place } }, held);
    settled(app, host);
}

/// Writes on the file that is open, in place of what was written there before.
pub fn annotate(app: &mut App, host: &mut dyn Host, page: u32, notes: Vec<(u32, Item)>, ink: (Color, f64)) {
    if let Some(b) = state(app) {
        (b.page, b.notes, b.color, b.pen) = (page, notes, Some(ink.0), ink.1);
        arrive(app, host);
    }
}

fn fail(host: &mut dyn Host, why: &str) { host.out().html(Ui::BESIDE_PAGES, &format!("<p class=\"beside-wait\">{}</p>", esc(why))); }

fn sizes(app: &mut App, host: &mut dyn Host, pdf: u32, count: u32) {
    let req = app.req(Mod::Agent);
    let Some(b) = state(app) else { return };
    (b.pdf, b.step, b.req, b.drawing) = (pdf, Step::Sizes, req, count as usize);
    // The rest of a very long file is as the first page until it is drawn.
    pdfjs::pages(host.out(), req, pdf, 1, count.min(200));
}

/// Takes the results of its own requests.
pub fn io(app: &mut App, host: &mut dyn Host, io: &Io) -> bool {
    let next = app.req(Mod::Agent);
    let Some(b) = state(app).filter(|b| b.step != Step::Idle && b.req == io.req) else { return false };
    let step = std::mem::take(&mut b.step);
    let good = if matches!(step, Step::Download | Step::Text) { (200..300).contains(&io.status) } else { io.status >= 0 };
    let blob = std::mem::take(&mut b.blob);
    if !good {
        for obj in [blob, io.obj].into_iter().filter(|&o| o != 0) {
            host.out().obj_release(obj);
        }
        if step != Step::Draw {
            fail(host, if io.status == 403 { "Drive does not let this file be read." } else { "The file could not be opened." });
        }
        return true;
    }
    match step {
        Step::Idle => {}
        Step::Text => {
            let text = Response::parse(io.data).text().chars().take(200_000).collect::<String>();
            host.out().html(Ui::BESIDE_PAGES, &format!("<pre class=\"beside-text\">{}</pre>", esc(&text)));
        }
        Step::Download if files::kind(&b.file.mime) == "picture" => {
            (b.blob, b.step, b.req) = (io.obj, Step::Picture, next);
            fx::blob_url(host.out(), next, io.obj);
        }
        Step::Download => {
            (b.blob, b.step, b.req) = (io.obj, Step::Open, next);
            pdfjs::open(host.out(), next, io.obj);
        }
        Step::Picture => {
            let url = std::str::from_utf8(io.data).unwrap_or("").to_string();
            let out = host.out();
            out.html(Ui::BESIDE_PAGES, "");
            let node = out.insert_html(Ui::BESIDE_PAGES, Node::NONE, "<div class=\"beside-page\"></div>");
            let img = out.insert_html(node, Node::NONE, &format!("<img alt=\"\" src=\"{}\">", esc(&url)));
            out.listen(img, "load", L_LOADED, listen::ONCE);
            b.pages.push(Page { node, w: 0.0, h: 0.0, points: 0.0, img: Some((img, url, blob)), px: SHARP, ghosts: Vec::new(), sheet: None });
        }
        Step::Open => {
            host.out().obj_release(blob);
            let count = pdfjs::Opened::parse(io.data).map_or(1, |o| o.pages);
            sizes(app, host, io.obj, count);
        }
        Step::Sizes => {
            let mut r = Reader::new(io.data);
            let count = b.drawing.max(1);
            let mut last = (595.0, 842.0);
            let out = host.out();
            out.html(Ui::BESIDE_PAGES, "");
            for _ in 0..count {
                if let (Some(w), Some(h)) = (r.f64(), r.f64()) {
                    if w > 1.0 && h > 1.0 {
                        last = (w, h);
                    }
                }
                let k = LONG / last.0.max(last.1);
                let node = out.insert_html(Ui::BESIDE_PAGES, Node::NONE, &format!("<div class=\"beside-page\" style=\"aspect-ratio: {} / {}\"></div>", num(last.0), num(last.1)));
                b.pages.push(Page { node, w: last.0 * k, h: last.1 * k, points: last.0, img: None, px: 0.0, ghosts: Vec::new(), sheet: None });
            }
            arrive(app, host);
        }
        Step::Draw => {
            let (i, mut r) = (b.drawing, Reader::new(io.data));
            let url = r.str().unwrap_or("").to_string();
            if let Some(p) = b.pages.get_mut(i) {
                let img = host.out().insert_html(p.node, p.sheet.as_ref().map_or(Node::NONE, |s| s.0), &format!("<img alt=\"\" src=\"{}\">", esc(&url)));
                forget(host, p);
                p.img = Some((img, url, io.obj));
            }
            show(app, host);
        }
    }
    true
}

/// A picture was decoded: now its shape is known.
pub fn loaded(app: &mut App, host: &mut dyn Host) {
    let Some(p) = state(app).and_then(|b| b.pages.first()) else { return };
    let r = host.rect(p.node);
    if let Some(p) = state(app).and_then(|b| b.pages.first_mut()).filter(|_| r.w > 1.0 && r.h > 1.0) {
        let k = LONG / r.w.max(r.h);
        (p.w, p.h) = (r.w * k, r.h * k);
        arrive(app, host);
    }
}

/// The pages are there: writes the notes and goes to the page.
fn arrive(app: &mut App, host: &mut dyn Host) {
    let mut seed = [0u8; 8];
    host.random(&mut seed);
    let Some(b) = state(app).filter(|b| b.pages.first().is_some_and(|p| p.w > 0.0)) else { return };
    let at = (b.page.max(1) as usize).min(b.pages.len()) - 1;
    let notes = std::mem::take(&mut b.notes);
    let mut top = None;
    if !notes.is_empty() {
        wipe(app, host);
        let Some(b) = state(app) else { return };
        for i in 0..b.pages.len() {
            let items: Vec<Item> = notes.iter().filter(|n| n.0 as usize == i + 1).map(|n| n.1.clone().moved((0.0, 0.0), files::SIDE / LONG)).collect();
            if items.is_empty() {
                continue;
            }
            let p = &mut b.pages[i];
            p.ghosts = ink::compose(&Paper { doc: None, w: p.w, h: p.h, size: 10.5, pen: b.pen, seed: u64::from_le_bytes(seed) }, &items).0;
            if i == at && !p.ghosts.is_empty() {
                top = Some(ink::bounds(&p.ghosts)[1] / p.w);
            }
        }
    }
    // The page at the top, or what was written on it in the middle.
    let r = host.rect(Ui::BESIDE_PAGES);
    let Some((first, tops)) = layout(app, host) else { return };
    let mut to = tops[at];
    if let Some(y) = top.map(|y| y * first.w).filter(|y| *y > r.h * 0.6) {
        to += y - r.h * 0.4;
    }
    let to = host.metric(Ui::BESIDE_PAGES, Metric::ScrollTop) + first.y + to - r.y - GAP;
    host.out().prop(Ui::BESIDE_PAGES, "scrollTop", Prop::Num(to.max(0.0)));
    let still = app.cfg.has(crate::abi::mode::REDUCED_MOTION);
    let Some(b) = state(app) else { return };
    let mut any = false;
    for g in b.pages.iter_mut().flat_map(|p| &mut p.ghosts) {
        if still {
            g.shown = g.p.len();
        }
        any |= g.shown < g.p.len();
    }
    if any {
        b.writing = Some(f64::NAN);
        app.sched.frame(host.out(), Mod::Agent);
    }
    show(app, host);
    ink_all(app, host);
}

/// The box of the first page in the window, and the top of every page below it.
fn layout(app: &mut App, host: &mut dyn Host) -> Option<(crate::host::Rect, Vec<f64>)> {
    let first = host.rect(state(app)?.pages.first()?.node);
    let mut y = 0.0;
    let tops = state(app)?.pages.iter().map(|p| {
        let top = y;
        y += first.w * p.h / p.w.max(1.0) + GAP;
        top
    }).collect();
    Some((first, tops))
}

/// The page in the middle of what they see.
pub fn current(app: &mut App, host: &mut dyn Host) -> u32 {
    let r = host.rect(Ui::BESIDE_PAGES);
    let Some((first, tops)) = layout(app, host) else { return 1 };
    let at = r.y + r.h * 0.4 - first.y;
    tops.iter().rposition(|t| *t <= at).unwrap_or(0) as u32 + 1
}

/// Draws the pages on the screen and around it, one at a time, and lets go of those far away.
pub fn show(app: &mut App, host: &mut dyn Host) {
    let r = host.rect(Ui::BESIDE_PAGES);
    let Some((first, tops)) = layout(app, host) else { return };
    let (dpr, req) = (app.cfg.dpr.max(1.0), app.req(Mod::Agent));
    let Some(b) = state(app).filter(|b| b.pdf != 0) else { return };
    let near = |i: usize, p: &Page, by: f64| first.y + tops[i] < r.bottom() + r.h * by && first.y + tops[i] + first.w * p.h / p.w.max(1.0) > r.y - r.h * by;
    let mut want: Option<(f64, usize)> = None;
    for (i, p) in b.pages.iter_mut().enumerate() {
        // One that has to be a good deal larger than it was made is made again.
        let small = (first.w * dpr).min(SHARP) > p.px * 1.15;
        if (p.img.is_none() || small) && near(i, p, 1.0) {
            let far = (first.y + tops[i] - r.y).abs();
            if want.is_none_or(|w| far < w.0) {
                want = Some((far, i));
            }
        } else if p.img.is_some() && !near(i, p, 4.0) {
            forget(host, p);
        }
    }
    if let (Some((_, i)), Step::Idle) = (want, b.step) {
        let p = &mut b.pages[i];
        let px = (first.w * dpr).min(SHARP * p.w / p.w.max(p.h));
        p.px = (first.w * dpr).min(SHARP);
        (b.step, b.req, b.drawing) = (Step::Draw, req, i);
        pdfjs::render(host.out(), req, b.pdf, i as u32 + 1, px / p.points.max(1.0));
    }
}

fn forget(host: &mut dyn Host, p: &mut Page) {
    let Some((img, url, blob)) = p.img.take() else { return };
    let out = host.out();
    out.remove(img);
    out.release(img);
    fx::url_revoke(out, &url);
    out.obj_release(blob);
}

// ---- its ink ----------------------------------------------------------------------------------------------------

/// Draws the notes of every page that has some.
fn ink_all(app: &mut App, host: &mut dyn Host) {
    let Some((first, _)) = layout(app, host) else { return };
    let dpr = app.cfg.dpr.max(1.0);
    for i in 0..state(app).map_or(0, |b| b.pages.len()) {
        let Some(p) = state(app).and_then(|b| b.pages.get(i)).filter(|p| !p.ghosts.is_empty()) else { continue };
        if p.sheet.is_none() {
            let scale = (first.w * dpr).min(SHARP) / p.w;
            let px = ((p.w * scale).ceil() as u32, (p.h * scale).ceil() as u32);
            let node = host.out().insert_html(p.node, Node::NONE, &format!("<canvas class=\"beside-ink\" aria-hidden=\"true\" width=\"{}\" height=\"{}\"></canvas>", px.0, px.1));
            let surf = pages::with_gfx(app, |_, g| g.cmds.bind(node.0));
            if let Some(p) = state(app).and_then(|b| b.pages.get_mut(i)) {
                p.sheet = Some((node, surf, px, scale));
            }
        }
        pages::with_gfx(app, |app, g| {
            let Some(b) = app.st.agent.beside.as_ref() else { return };
            let p = &b.pages[i];
            let (Some(s), Some(color)) = (&p.sheet, &b.color) else { return };
            let refs: Vec<_> = p.ghosts.iter().filter(|g| g.shown > 0).map(|g| super::stroke(g, color, g.shown)).collect();
            overlay::remote_redraw(&mut g.cmds, &mut g.paths, s.1, s.2, s.3, &refs);
        });
    }
    pages::flush(app, host);
}

/// The next stretch of the writing in progress.
pub fn frame(app: &mut App, host: &mut dyn Host, t: f64) {
    let Some(b) = state(app) else { return };
    let Some(then) = b.writing else { return };
    let mut left = if then.is_nan() { 8.0 } else { (t - then).clamp(0.0, 50.0) } / 1000.0 * super::SPEED * 1.4;
    for g in b.pages.iter_mut().flat_map(|p| &mut p.ghosts) {
        while g.shown < g.p.len() && left > 0.0 {
            if g.shown > 0 {
                let q = &g.xy[2 * g.shown - 2..2 * g.shown + 2];
                left -= ihn_core::jsmath::hypot(q[2] - q[0], q[3] - q[1]);
            }
            g.shown += 1;
        }
    }
    let more = b.pages.iter().flat_map(|p| &p.ghosts).any(|g| g.shown < g.p.len());
    b.writing = more.then_some(t);
    if more {
        app.sched.frame(host.out(), Mod::Agent);
    }
    ink_all(app, host);
}

/// Removes the notes.
pub fn wipe(app: &mut App, host: &mut dyn Host) {
    let Some(b) = state(app) else { return };
    b.writing = None;
    let mut sheets = Vec::new();
    for p in &mut b.pages {
        p.ghosts.clear();
        sheets.extend(p.sheet.take());
    }
    if sheets.is_empty() {
        return;
    }
    pages::with_gfx(app, |_, g| sheets.iter().for_each(|s| g.cmds.drop_surf(s.1)));
    pages::flush(app, host);
    for s in sheets {
        host.out().remove(s.0);
        host.out().release(s.0);
    }
}

pub fn close(app: &mut App, host: &mut dyn Host) {
    wipe(app, host);
    let Some(mut b) = app.st.agent.beside.take() else { return };
    if matches!(b.step, Step::Download | Step::Text) {
        client::abort(app, host, b.req);
    }
    for p in &mut b.pages {
        forget(host, p);
        host.out().release(p.node);
    }
    let out = host.out();
    if b.blob != 0 {
        out.obj_release(b.blob);
    }
    if b.pdf != 0 {
        pdfjs::close(out, b.pdf);
    }
    out.html(Ui::BESIDE_PAGES, "");
    out.class(Ui::EDITOR_VIEW, "beside", false);
    if shell::view(app) == shell::View::Editor {
        fx::dispatch_resize(host.out());
        // Back to the size it had, unless they chose another meanwhile.
        let now = app.st.editor_viewport.zoom;
        viewport::refit(app, host, if now == b.zoom.1 { b.zoom.0 } else { now }, false);
        crate::home::scroll::schedule(app, host);
    }
    toolbar::make_room(app, host);
}

/// `{file, page, pages, drawn: [n], notes: [n], points, shown}` for the tests.
pub fn test_state(app: &mut App, host: &mut dyn Host) -> String {
    let page = current(app, host);
    let Some(b) = state(app) else { return "null".into() };
    let list = |f: &dyn Fn(&Page) -> bool| b.pages.iter().enumerate().filter(|(_, p)| f(p)).map(|(i, _)| (i + 1).to_string()).collect::<Vec<_>>().join(",");
    let all = || b.pages.iter().flat_map(|p| &p.ghosts);
    format!(
        "{{\"file\":{},\"page\":{page},\"pages\":{},\"drawn\":[{}],\"notes\":[{}],\"points\":{},\"shown\":{}}}",
        crate::testapi::json_str(&b.file.name), b.pages.len(), list(&|p| p.img.is_some()), list(&|p| !p.ghosts.is_empty()),
        all().map(|g| g.p.len()).sum::<usize>(), all().map(|g| g.shown).sum::<usize>()
    )
}
