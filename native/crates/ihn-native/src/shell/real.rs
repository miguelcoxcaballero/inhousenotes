use super::*;
use crate::ui::Ui;
use ihn_app::abi::{dom_op as op, ev, kind, listen, mode, ptr, ret, DomEvent, Node, OutBuf, PointerBatch};
use ihn_app::{LsOp, Metric};
use ihn_core::codec::Writer;
use ihn_ui::dom::Obj;
use ihn_ui::tree::Id;
use std::collections::HashSet;

/// High byte of the listener ids of this file.
pub const TAG: u8 = 0xfd;
/// Node handles of this file: far above what the app ever has at once (they index a table).
const HANDLES: u32 = 100_000;
/// For one op at a time.
const TEMP: Node = Node(HANDLES);

pub fn with<T>(c: &mut Ctx, f: impl FnOnce(&mut Shell, &mut Ui, &mut Core) -> T) -> Option<T> {
    let ui = c.ui.as_deref_mut()?;
    let mut s = std::mem::take(&mut c.core.shell);
    let r = f(&mut s, ui, c.core);
    c.core.shell = s;
    Some(r)
}

// ---- the tree ----

fn some(n: Id) -> bool { !n.is_none() }
fn ops(ui: &mut Ui, write: impl FnOnce(&mut OutBuf)) {
    let mut out = OutBuf::default();
    write(&mut out);
    let mut r = Reader::new(&out.w.buf);
    while let (Some(_), Some(op)) = (r.u8(), r.u8()) {
        let Some(payload) = r.bytes() else { break };
        ui.apply(op, payload);
    }
}
fn temp<T>(ui: &mut Ui, n: Id, f: impl FnOnce(&mut Ui) -> T) -> T {
    ui.doc.set(TEMP.0, if some(n) { Obj::Node(n) } else { Obj::None });
    let r = f(ui);
    ui.doc.forget(TEMP.0);
    r
}
fn click(ui: &mut Ui, n: Id) { temp(ui, n, |ui| ops(ui, |o| o.click(TEMP))) }
fn metric(ui: &mut Ui, n: Id, m: Metric) -> f64 { temp(ui, n, |ui| ui.metric(TEMP, m)) }
fn has(ui: &Ui, n: Id, class: &str) -> bool { ui.doc.tree.element(n).is_some_and(|e| e.classes.iter().any(|c| *c == class)) }
fn style(ui: &mut Ui, n: Id, name: &str, v: &str) { ui.doc.inline(n, name, Some(v)) }
fn class(ui: &mut Ui, n: Id, name: &str, on: bool) {
    if some(n) {
        ui.doc.class(n, name, on)
    }
}
fn attr(ui: &mut Ui, n: Id, name: &str, v: Option<&str>) {
    if some(n) {
        ui.doc.attr(n, name, v)
    }
}
fn find(ui: &mut Ui, sel: &str) -> Id { ui.doc.query(Id::DOCUMENT, sel) }
fn value(ui: &Ui, n: Id) -> Option<f64> { ui.doc.tree.element(n)?.form.as_ref()?.value.trim().parse().ok() }
fn inside(r: ihn_app::Rect, x: f64, y: f64) -> bool { (r.x..r.x + r.w).contains(&x) && (r.y..r.y + r.h).contains(&y) }
fn js(v: f64) -> String { ihn_core::jsfmt::num(v) }

// ---- boot.js ----

const CARD: &str = r#"<div class="drive-card-skeleton" aria-hidden="true"><div class="skeleton-bar title"></div><div class="skeleton-preview"></div></div>"#;
const FOLDER: &str = r#"<div class="drive-folder-card-skeleton" aria-hidden="true"><div class="skeleton-icon"></div><div class="skeleton-bar"></div></div>"#;

pub fn boot(c: &mut Ctx, dark: bool) {
    let Some(ui) = c.ui.as_deref_mut() else { return };
    let dark = c.core.shared.ls.get("inhouse-theme").filter(|t| !t.is_empty()).map_or(dark, |t| t == "dark");
    let color = if dark { "#151515" } else { "#f5f5f0" };
    ui.doc.attr(Id::HTML, "data-theme", Some(if dark { "dark" } else { "light" }));
    style(ui, Id::HTML, "background-color", color);
    let meta = ui.doc.by_id("app-theme-color");
    attr(ui, meta, "content", Some(color));
    let signed_in = c.core.sys.boot_signed_in;
    ui.doc.attr(Id::HTML, "data-boot-destination", Some(if signed_in { "drive" } else { "welcome" }));
    ui.doc.attr(Id::HTML, "data-inhouse-app", Some("true"));
    // The fonts are part of the app.
    let welcome = ui.doc.by_id("welcome-view");
    class(ui, welcome, "fonts-ready", true);
    if signed_in {
        class(ui, welcome, "hidden", true);
        let home = ui.doc.by_id("drive-home");
        class(ui, home, "hidden", false);
        for (id, html, n) in [("drive-recents", CARD, 6), ("drive-starred", CARD, 6), ("drive-shared", CARD, 6), ("drive-folders", FOLDER, 4), ("drive-folder-files", CARD, 8)] {
            let list = ui.doc.by_id(id);
            if some(list) {
                ui.doc.set_html(list, &html.repeat(n));
            }
        }
        let status = ui.doc.by_id("drive-status");
        if some(status) {
            ui.doc.set_html(status, r#"<span class="drive-status-skeleton" aria-hidden="true"></span>"#);
            attr(ui, status, "aria-label", Some("Loading your Drive"));
        }
    }
    // The zoom moves the page with touches of its own, sent to the listeners of the app.
    c.core.shell.viewport = ui.doc.by_id("canvas-viewport");
}

// ---- Back ----

pub fn back(ui: &mut Ui) -> bool {
    let (home, editor) = (ui.doc.by_id("drive-home"), ui.doc.by_id("editor-view"));
    let editing = !has(ui, editor, "hidden");
    // A modal must never turn Back into a confirmation or a document exit.
    let modal = find(ui, ".modal-overlay.visible");
    if some(modal) {
        let close = ui.doc.query(modal, r#"[id$="-cancel"], .panel-close, #btn-close-share-modal, #drive-bin-close"#);
        click(ui, close);
        return true;
    }
    let close = find(
        ui,
        ".save-debug-backdrop.visible .save-debug-close, #presence-popup:not(.hidden) .presence-popup-close, #pages-panel.visible #panel-close, #timeline-panel.visible #btn-close-timeline",
    );
    if some(close) {
        click(ui, close);
    } else if some(find(ui, ".drive-profile-menu:not(.hidden), .drive-card-dropdown:not(.hidden), .drive-color-popup")) {
        click(ui, Id::BODY);
    } else if some(find(ui, "#drive-create-menu:not([hidden])")) {
        let b = ui.doc.by_id("btn-drive-new");
        click(ui, b);
    } else if !editing && (has(ui, home, "hidden") || !has(ui, home, "folder-open")) {
        // Nothing of Home is open: Back leaves the app.
        return false;
    } else {
        let title = ui.doc.by_id("doc-title");
        if editing && some(title) && ui.doc.tree.focus == title {
            temp(ui, title, |ui| ops(ui, |o| o.blur(TEMP)));
        }
        let b = ui.doc.by_id(if editing { "btn-drive-home" } else { "btn-folder-view-back" });
        click(ui, b);
    }
    true
}

// ---- pills ----

/// The pill's two edges on springs: the one ahead is stiffer, and speed swells the lens.
#[derive(Default)]
struct Spring {
    a: f64,
    b: f64,
    va: f64,
    vb: f64,
    to: (f64, f64),
    bulge: f64,
    vbulge: f64,
    placed: bool,
    moving: bool,
    t: f64,
}

impl Spring {
    /// True: it is there already.
    fn set(&mut self, start: f64, size: f64, at_once: bool, now: f64) -> bool {
        self.to = (start, start + size.max(16.0));
        if at_once || !self.placed {
            self.rest();
            self.placed = true;
            return true;
        }
        if !self.moving {
            (self.moving, self.t) = (true, now);
        }
        false
    }
    fn rest(&mut self) {
        (self.a, self.b) = self.to;
        (self.va, self.vb, self.vbulge, self.bulge, self.moving) = (0.0, 0.0, 0.0, 1.0, false);
    }
    fn reset(&mut self) { (self.moving, self.placed) = (false, false) }
    /// One frame; whether it looks in motion.
    fn step(&mut self, now: f64) -> bool {
        let dt = ((now - self.t) / 1e3).clamp(0.004, 0.025);
        self.t = now;
        let (soft, stiff) = ((235.0, 18.5), (430.0, 24.5));
        let ((ka, da), (kb, db)) = if self.to.0 + self.to.1 >= self.a + self.b { (soft, stiff) } else { (stiff, soft) };
        self.va += (-ka * (self.a - self.to.0) - da * self.va) * dt;
        self.vb += (-kb * (self.b - self.to.1) - db * self.vb) * dt;
        self.a += self.va * dt;
        self.b = (self.b + self.vb * dt).max(self.a + 16.0);
        let speed = self.va.abs() + self.vb.abs();
        let away = (self.a - self.to.0).abs() + (self.b - self.to.1).abs();
        self.vbulge += (-320.0 * (self.bulge - 1.0 - (speed / 1150.0).min(0.24)) - 20.0 * self.vbulge) * dt;
        self.bulge = (self.bulge + self.vbulge * dt).clamp(0.94, 1.26);
        let visible = speed > 16.0 || away > 1.5 || (self.bulge - 1.0).abs() > 0.015;
        if speed < 1.2 && away < 0.35 && (self.bulge - 1.0).abs() < 0.004 {
            self.rest();
            return false;
        }
        visible
    }
}

/// What decides where a pill is.
#[derive(Default, Clone, Copy, PartialEq)]
struct Seen {
    active: u32,
    /// The toolbar lies down.
    flat: bool,
    hidden: bool,
    size: (f64, f64),
}

#[derive(Default)]
struct Pill {
    root: Id,
    pill: Id,
    lens: Id,
    spring: Spring,
    seen: Seen,
    /// The element under the pill; 0 after a reset.
    on: u32,
    /// The other axis: position and size.
    cross: (f64, f64),
    started: bool,
    placed: bool,
}

impl Pill {
    fn new(ui: &mut Ui, root: &str, pill: &str, lens: &str) -> Pill {
        let root = find(ui, root);
        if root.is_none() {
            return Pill::default();
        }
        let first = ui.doc.tree[root].first;
        ui.doc.insert_html(root, first, &format!(r#"<span class="{pill}" aria-hidden="true"><span class="{lens}"></span></span>"#));
        let pill = ui.doc.tree[root].first;
        let lens = ui.doc.tree[pill].first;
        Pill { root, pill, lens, ..Pill::default() }
    }

    fn client(&self, ui: &mut Ui) -> (f64, f64) { (metric(ui, self.root, Metric::ClientWidth), metric(ui, self.root, Metric::ClientHeight)) }

    fn hide(&mut self, ui: &mut Ui, name: &str) {
        style(ui, self.pill, "opacity", "0");
        class(ui, self.root, name, false);
        self.spring.reset();
        self.on = 0;
    }
    fn show(&mut self, ui: &mut Ui, name: &str) {
        class(ui, self.root, name, true);
        style(ui, self.pill, "opacity", "1");
    }

    /// Whether something changed, and whether the pill jumps to its place.
    fn compare(&mut self, now: Seen, resized: bool) -> Option<bool> {
        let old = std::mem::replace(&mut self.seen, now);
        let grown = (old.size.0 - now.size.0).abs() > 2.0 || (old.size.1 - now.size.1).abs() > 2.0;
        if !grown {
            self.seen.size = old.size;
        }
        let first = !std::mem::replace(&mut self.started, true);
        let jump = first || resized || grown || old.hidden != now.hidden;
        (jump || old.active != now.active || old.flat != now.flat).then_some(jump)
    }

    fn draw(&self, ui: &mut Ui, moving: bool, down: bool, with_cross: bool) {
        let (at, size) = (self.spring.a, self.spring.b - self.spring.a);
        class(ui, self.pill, "is-moving", moving);
        let (w, h) = if down { (self.cross.1, size) } else { (size, self.cross.1) };
        style(ui, self.pill, "width", &format!("{}px", js(w)));
        if with_cross {
            style(ui, self.pill, "height", &format!("{}px", js(h)));
        }
        let (x, y) = if down { (self.cross.0, at) } else { (at, self.cross.0) };
        style(ui, self.pill, "transform", &format!("translate3d({}px,{}px,0)", js(x), js(y)));
        style(ui, self.lens, "transform", &format!("scale{}({:.4})", if down { "X" } else { "Y" }, self.spring.bulge));
    }
}

// ---- zoom and A4 lock ----

#[derive(Default)]
struct Zoom {
    button: Id,
    menu: Id,
    slider: Id,
    value: Id,
    row: Id,
    toggle: Id,
    cal_row: Id,
    content: Id,
    editor: Id,
    on: bool,
    lock: bool,
    cal: f64,
    dragging: bool,
    was_a4: bool,
    /// Zoom and children of the content at the last frame.
    seen: (f64, Id, Id),
    hidden: bool,
    touches: HashSet<i32>,
    /// Fit to A4 at this time: after the editor opened, or in the next frame.
    fit_at: Option<f64>,
}

/// A pointer listener of the app on the page's viewport.
struct Target {
    id: u32,
    node: Node,
    code: u8,
    flags: u8,
}

#[derive(Default)]
pub struct Shell {
    on: bool,
    viewport: Id,
    targets: Vec<Target>,
    toolbar: Pill,
    nav: Pill,
    home: Id,
    /// A finger slides along the navigation.
    scrub: bool,
    pivot_until: Option<f64>,
    resized: bool,
    layout_at: Option<f64>,
    zoom: Zoom,
    /// A wait of this file is over.
    due: bool,
}

const fn id(n: u32) -> u32 { (TAG as u32) << 24 | n }
const BUTTON: u32 = id(1);
const OUTSIDE: u32 = id(2);
const SLIDE_START: u32 = id(3);
const SLIDE_CHANGE: u32 = id(4);
const SLIDE_INPUT: u32 = id(5);
const RELEASE: u32 = id(6);
const CANCELLED: u32 = id(7);
const VALUE: u32 = id(8);
const TOGGLE: u32 = id(9);
const LESS: u32 = id(10);
const MORE: u32 = id(11);
const WHEEL: u32 = id(12);
const PAGE_DOWN: u32 = id(13);
const PAGE_MOVE: u32 = id(14);
const NAV_DOWN: u32 = id(15);
const NAV_MOVE: u32 = id(16);

impl Shell {
    pub fn moving(&self) -> bool { self.on && (self.toolbar.spring.moving || self.nav.spring.moving || self.due || self.resized) }

    pub fn resized(&mut self, now: f64) {
        self.resized = true;
        self.layout_at = Some(now + 140.0);
    }

    pub fn watch(&mut self, ui: &mut Ui, code: u8, payload: &[u8]) {
        let mut r = Reader::new(payload);
        match code {
            op::LISTEN if some(self.viewport) => {
                let mut read = || {
                    let node = Node(r.u32()?);
                    r.str()?;
                    Some(Target { node, id: r.u32()?, flags: r.u8()?, code: r.u8()? })
                };
                let Some(t) = read().filter(|t| t.code & 128 != 0) else { return };
                if ui.doc.node(t.node.0) == self.viewport {
                    self.targets.retain(|o| (o.id, o.code) != (t.id, t.code));
                    self.targets.push(t);
                }
            }
            op::UNLISTEN => {
                if let Some(id) = r.u32() {
                    self.targets.retain(|t| t.id != id);
                }
            }
            _ => {}
        }
    }

    pub fn start(&mut self, ui: &mut Ui, core: &mut Core) {
        self.on = true;
        self.toolbar = Pill::new(ui, "#toolbar", "toolbar-liquid-pill", "toolbar-liquid-lens");
        self.nav = Pill::new(ui, "#home-nav .home-nav-capsule", "home-nav-glider", "home-nav-glider-lens");
        self.home = ui.doc.by_id("drive-home");
        let part = |ui: &mut Ui, name: &str| find(ui, &format!(r#"[data-ih-zoom="{name}"]"#));
        let z = &mut self.zoom;
        z.button = part(ui, "btn");
        z.menu = part(ui, "menu");
        z.slider = part(ui, "slider");
        z.value = part(ui, "value");
        z.row = part(ui, "a4-row");
        z.toggle = part(ui, "a4-toggle");
        z.cal_row = part(ui, "a4-cal");
        let (less, more) = (part(ui, "a4-dec"), part(ui, "a4-inc"));
        z.content = ui.doc.by_id("canvas-container");
        z.editor = ui.doc.by_id("editor-view");
        z.on = [z.button, z.menu, z.slider, z.value, z.content, self.viewport].into_iter().all(some);
        z.hidden = has(ui, z.editor, "hidden");
        let ls = |k: &str| core.shared.ls.get(k);
        z.lock = ls("ihn_a4_lock").as_deref() == Some("1");
        z.cal = ls("ihn_a4_cal").and_then(|v| v.trim().parse().ok()).filter(|v| (0.75..=2.2).contains(v)).unwrap_or(0.0);

        let active = listen::CAPTURE | listen::ACTIVE;
        let mut all = vec![(self.nav.root, "pointerdown", NAV_DOWN, 0), (self.nav.root, "pointermove", NAV_MOVE, 0)];
        if z.on {
            all.extend([
                (z.button, "click", BUTTON, 0),
                (z.slider, "pointerdown", SLIDE_START, 0),
                (z.slider, "change", SLIDE_CHANGE, 0),
                (z.slider, "input", SLIDE_INPUT, 0),
                (z.value, "click", VALUE, 0),
                (z.toggle, "change", TOGGLE, 0),
                (less, "click", LESS, 0),
                (more, "click", MORE, 0),
                (self.viewport, "wheel", WHEEL, active),
                (self.viewport, "pointerdown", PAGE_DOWN, active),
                (self.viewport, "pointermove", PAGE_MOVE, active),
            ]);
        }
        for (i, (n, ..)) in all.iter().enumerate() {
            ui.doc.set(HANDLES + 1 + i as u32, if some(*n) { Obj::Node(*n) } else { Obj::None });
        }
        ops(ui, |o| {
            for (i, (_, ty, id, flags)) in all.iter().enumerate() {
                o.listen(Node(HANDLES + 1 + i as u32), ty, *id, *flags);
            }
            o.listen(Node::DOCUMENT, "pointerdown", OUTSIDE, 0);
            o.listen(Node::WINDOW, "pointerup", RELEASE, listen::CAPTURE);
            o.listen(Node::WINDOW, "pointercancel", CANCELLED, listen::CAPTURE);
        });
        if self.zoom.on {
            self.zoom.was_a4 = self.locked(ui, core);
            self.sync(ui, core);
        }
    }

    pub fn frame(&mut self, ui: &mut Ui, core: &mut Core, now: f64) {
        if !self.on {
            return;
        }
        self.due = false;
        let resized = std::mem::take(&mut self.resized);
        if resized {
            wake(core, 141.0);
        }
        let still = core.flags & mode::REDUCED_MOTION != 0;
        self.toolbar_frame(ui, core, now, resized, still);
        self.nav_frame(ui, now, resized, still);
        if self.zoom.on {
            self.zoom_frame(ui, core);
        }
    }

    fn toolbar_frame(&mut self, ui: &mut Ui, core: &mut Core, now: f64, resized: bool, still: bool) {
        let bar = self.toolbar.root;
        if bar.is_none() {
            return;
        }
        if self.pivot_until.is_some_and(|t| core.now() >= t) {
            self.pivot_until = None;
            class(ui, bar, "is-pivoting-to-h", false);
            class(ui, bar, "is-pivoting-to-v", false);
        }
        let active = ui.doc.query(bar, ".tool-btn.active");
        let flat = has(ui, bar, "horizontal");
        let seen = Seen { active: active.0, flat, hidden: has(ui, self.zoom.editor, "hidden"), size: self.toolbar.client(ui) };
        let turned = self.toolbar.started && self.toolbar.seen.flat != flat;
        let p = &mut self.toolbar;
        if let Some(mut jump) = p.compare(seen, resized) {
            let (w, h) = (metric(ui, active, Metric::OffsetWidth), metric(ui, active, Metric::OffsetHeight));
            if active.is_none() || w == 0.0 || h == 0.0 {
                return p.hide(ui, "has-liquid-pill");
            }
            if turned {
                p.spring.reset();
                p.on = 0;
                jump = true;
                if p.placed && !still {
                    class(ui, bar, "is-pivoting-to-h", false);
                    class(ui, bar, "is-pivoting-to-v", false);
                    // The animation starts again even when the same class comes back.
                    metric(ui, bar, Metric::OffsetWidth);
                    class(ui, bar, if flat { "is-pivoting-to-h" } else { "is-pivoting-to-v" }, true);
                    self.pivot_until = Some(core.now() + 420.0);
                    wake(core, 421.0);
                }
            }
            let changed = p.on != 0 && p.on != active.0;
            (p.on, p.placed) = (active.0, true);
            p.show(ui, "has-liquid-pill");
            let (x, y) = (metric(ui, active, Metric::OffsetLeft), metric(ui, active, Metric::OffsetTop));
            let (at, size) = if flat { (x, w) } else { (y, h) };
            p.cross = if flat { (y, h) } else { (x, w) };
            if p.spring.set(at, size, still || (jump && !changed), now) {
                p.draw(ui, false, !flat, true);
            }
        }
        if p.spring.moving {
            let moving = p.spring.step(now);
            p.draw(ui, moving, !flat, true);
        }
    }

    fn nav_frame(&mut self, ui: &mut Ui, now: f64, resized: bool, still: bool) {
        let bar = self.nav.root;
        if bar.is_none() {
            return;
        }
        let active = ui.doc.query(bar, ".home-nav-tab.is-active");
        let size = self.nav.client(ui);
        let seen = Seen { active: active.0, flat: true, hidden: has(ui, self.home, "hidden"), size };
        let p = &mut self.nav;
        if let Some(jump) = p.compare(seen, resized) {
            if active.is_none() || size.0 == 0.0 || size.1 == 0.0 {
                return p.hide(ui, "has-liquid-glider");
            }
            let pill = ui.doc.query(active, ".home-nav-pill");
            let (outer, inner) = (ui.rect_of(bar), ui.rect_of(if some(pill) { pill } else { active }));
            if inner.w > 0.0 {
                let changed = p.on != 0 && p.on != active.0;
                p.on = active.0;
                p.show(ui, "has-liquid-glider");
                if p.spring.set(inner.x - outer.x, inner.w, still || (jump && !changed), now) {
                    p.draw(ui, false, false, false);
                }
            }
        }
        if p.spring.moving {
            let moving = p.spring.step(now);
            p.draw(ui, moving, false, false);
        }
    }

    // ---- zoom ----

    fn view(&self, ui: &mut Ui) -> (f64, f64) {
        let v = ui.viewport();
        let or = |a: f64, b: f32| if a > 0.0 { a } else { b as f64 };
        (or(metric(ui, self.viewport, Metric::ClientWidth), v.w), or(metric(ui, self.viewport, Metric::ClientHeight), v.h))
    }
    fn can_a4(&self, ui: &mut Ui, core: &Core) -> bool {
        let (w, h) = self.view(ui);
        w >= 820.0 && (core.touch_points == 0 || w > h)
    }
    /// The A4 lock is on and there is room for it.
    fn locked(&self, ui: &mut Ui, core: &Core) -> bool { self.zoom.lock && self.can_a4(ui, core) }
    fn zoom_now(&self, ui: &Ui) -> f64 {
        let css = ui.doc.inline_text(self.zoom.content);
        let n = css.split_once("scale(").and_then(|(_, t)| t.split(|c: char| !c.is_ascii_digit() && c != '.').next()?.parse::<f64>().ok());
        n.filter(|v| *v != 0.0).unwrap_or(1.0).clamp(0.5, 3.0)
    }
    fn page(&self, ui: &mut Ui) -> Id { ui.doc.query(self.zoom.content, ".page-wrapper") }
    fn page_width(&self, ui: &mut Ui) -> f64 {
        let page = self.page(ui);
        let w = metric(ui, page, Metric::OffsetWidth);
        if w > 0.0 { w } else { 794.0 }
    }
    fn a4(&self, ui: &mut Ui, core: &Core) -> f64 {
        let (page, (w, h)) = (self.page_width(ui), self.view(ui));
        let own = if self.zoom.cal > 0.0 {
            self.zoom.cal
        } else if core.touch_points > 0 {
            0.79 * w / page
        } else if w < h {
            0.70 * w / page
        } else {
            let screen = (ui.viewport().w as f64).max(w);
            if screen > 2000.0 { 0.36 * screen / page } else { 0.66 * screen / page }
        };
        own.min(((w - 48.0) / page).max(0.85)).clamp(0.75, 2.2)
    }
    fn fit(&mut self, ui: &mut Ui, core: &mut Core) {
        let z = self.a4(ui, core);
        self.apply(ui, core, z, true);
    }

    /// One pinch of two fingers around the middle of the view.
    fn apply(&mut self, ui: &mut Ui, core: &mut Core, zoom: f64, center: bool) {
        let by = zoom.clamp(0.5, 2.5) / self.zoom_now(ui);
        if !center && (by - 1.0).abs() < 0.002 {
            return;
        }
        let r = ui.rect_of(self.viewport);
        if r.w == 0.0 || r.h == 0.0 {
            return;
        }
        let (x, y) = (r.x + r.w * 0.5, r.y + r.h * 0.5);
        let mut from = x;
        let page = if center { self.page(ui) } else { Id::NONE };
        if some(page) {
            let p = ui.rect_of(page);
            if p.w > 0.0 {
                from = p.x + p.w * 0.5;
            }
        }
        let (d0, d1) = (50.0, (50.0 * by).max(5.0));
        for (k, first, x) in [(ptr::DOWN, true, from - d0), (ptr::DOWN, false, from + d0), (ptr::MOVE, true, x - d1), (ptr::MOVE, false, x + d1), (ptr::UP, true, x - d1), (ptr::UP, false, x + d1)] {
            self.finger(ui, core, k, first, x, y);
        }
    }

    /// A touch the app gets as if the page had made it.
    fn finger(&self, ui: &Ui, core: &mut Core, k: u8, first: bool, x: f64, y: f64) {
        let path: Vec<u32> = ui.doc.chain(self.viewport).into_iter().flat_map(|n| ui.doc.handles(Obj::Node(n)).to_vec()).collect();
        for t in self.targets.iter().filter(|t| t.code == 128 | k && t.flags & listen::BARREL_START == 0) {
            let mut w = Writer::default();
            w.u32(t.id);
            w.u32(t.node.0);
            w.u8(k);
            w.u8(ptr::TOUCH);
            w.i32(if first { 9901 } else { 9902 });
            w.i32(0);
            w.u32(ev::EXACT | if first { ev::PRIMARY } else { 0 });
            for v in [x, y, core.now()] {
                w.f64(v);
            }
            for v in [if k == ptr::UP { 0.0f32 } else { 0.5 }, 0.0, 0.0] {
                w.u32(v.to_bits());
            }
            w.u32((k != ptr::UP) as u32);
            w.u32(0);
            w.u32(path.len() as u32);
            for h in &path {
                w.u32(*h);
            }
            core.event(kind::POINTER, w.buf);
        }
    }

    fn sync(&mut self, ui: &mut Ui, core: &Core) {
        let can = self.can_a4(ui, core);
        let zoom = (self.zoom_now(ui) * 100.0).round();
        let z = &self.zoom;
        let locked = can && z.lock;
        class(ui, z.row, "hidden", !can);
        class(ui, z.cal_row, "visible", locked);
        if some(z.toggle) {
            ui.doc.set_checked(z.toggle, locked);
        }
        attr(ui, z.slider, "disabled", locked.then_some(""));
        class(ui, z.button, "is-a4-locked", locked);
        if !z.dragging {
            ui.doc.set_value(z.slider, &js(zoom.clamp(50.0, 250.0)), true);
        }
        let text = if locked { "A4".into() } else { format!("{}%", js(zoom)) };
        if ui.doc.tree.text_content(z.value) != text {
            ui.doc.set_text(z.value, &text);
        }
    }

    fn place(&self, ui: &mut Ui, core: &Core) {
        let z = &self.zoom;
        let (r, v) = (ui.rect_of(z.button), ui.viewport());
        let (vw, vh) = (v.w as f64, v.h as f64);
        let (w, h) = (216.0, if self.can_a4(ui, core) { if z.lock { 126.0 } else { 92.0 } } else { 54.0 });
        let (left, top) = if has(ui, self.toolbar.root, "horizontal") {
            (r.x + r.w / 2.0 - w / 2.0, if r.y > h + 24.0 { r.y - h - 10.0 } else { r.y + r.h + 10.0 })
        } else {
            (if r.x < vw / 2.0 { r.x + r.w + 12.0 } else { r.x - w - 12.0 }, (r.y - 10.0).min(vh - h - 16.0).max(60.0))
        };
        style(ui, z.menu, "left", &format!("{}px", js(left.min(vw - w - 12.0).max(12.0).round())));
        style(ui, z.menu, "top", &format!("{}px", js(top.round())));
    }

    fn open(&mut self, ui: &mut Ui, core: &Core, on: bool) {
        let z = &self.zoom;
        class(ui, z.menu, "visible", on);
        attr(ui, z.menu, "aria-hidden", Some(if on { "false" } else { "true" }));
        class(ui, z.button, "is-zoom-open", on);
        attr(ui, z.button, "aria-expanded", Some(if on { "true" } else { "false" }));
        if on {
            let eraser = ui.doc.by_id("eraser-menu");
            class(ui, eraser, "visible", false);
            self.sync(ui, core);
            self.place(ui, core);
        }
    }

    fn zoom_frame(&mut self, ui: &mut Ui, core: &mut Core) {
        let hidden = has(ui, self.zoom.editor, "hidden");
        let now = core.now();
        if std::mem::replace(&mut self.zoom.hidden, hidden) != hidden {
            if hidden {
                self.open(ui, core, false);
            } else {
                self.sync(ui, core);
                if self.locked(ui, core) {
                    self.zoom.fit_at = Some(now + 180.0);
                    wake(core, 181.0);
                }
            }
        }
        if self.layout_at.is_some_and(|t| now >= t) {
            self.layout_at = None;
            let locked = self.locked(ui, core);
            self.sync(ui, core);
            if has(ui, self.zoom.menu, "visible") {
                self.place(ui, core);
            }
            if !hidden {
                if locked {
                    self.fit(ui, core);
                } else if self.zoom.was_a4 && !self.can_a4(ui, core) {
                    let z = ((self.view(ui).0 - 32.0) / self.page_width(ui)).clamp(0.5, 1.0);
                    self.apply(ui, core, z, true);
                }
            }
            self.zoom.was_a4 = locked;
        }
        if hidden {
            return;
        }
        if self.zoom.fit_at.is_some_and(|t| now >= t) {
            self.zoom.fit_at = None;
            if self.locked(ui, core) {
                self.fit(ui, core);
            }
        }
        // A pan changes the transform on every input sample while its zoom stays constant.
        let content = &ui.doc.tree[self.zoom.content];
        let (first, last) = (content.first, content.last);
        let seen = (self.zoom_now(ui), first, last);
        let old = std::mem::replace(&mut self.zoom.seen, seen);
        if old == seen {
            return;
        }
        if old.0 != seen.0 {
            self.sync(ui, core);
        }
        if self.zoom.fit_at.is_none() && self.locked(ui, core) && some(self.page(ui)) && (seen.0 / self.a4(ui, core) - 1.0).abs() > 0.02 {
            self.zoom.fit_at = Some(now);
            self.due = true;
        }
    }

    fn calibrate(&mut self, ui: &mut Ui, core: &mut Core, by: f64) {
        if !self.locked(ui, core) {
            return;
        }
        let now = if self.zoom.cal > 0.0 { self.zoom.cal } else { self.a4(ui, core) };
        self.zoom.cal = (now + by).clamp(0.75, 2.2);
        core.ls(LsOp::Set, "ihn_a4_cal", Some(&format!("{:.3}", self.zoom.cal)));
        self.fit(ui, core);
    }

    pub fn event(&mut self, ui: &mut Ui, core: &mut Core, k: u32, payload: &[u8]) -> u32 {
        if k == kind::POINTER {
            return PointerBatch::decode(payload).map_or(0, |e| self.pointer(ui, core, &e));
        }
        let Some(e) = DomEvent::decode(payload) else { return 0 };
        match e.listener {
            BUTTON => {
                let on = !has(ui, self.zoom.menu, "visible");
                self.open(ui, core, on);
                return ret::STOP_PROPAGATION;
            }
            SLIDE_CHANGE => self.end_slide(ui, core),
            SLIDE_INPUT if !self.locked(ui, core) => {
                self.zoom.dragging = true;
                let p = value(ui, self.zoom.slider).filter(|v| *v != 0.0).unwrap_or(100.0);
                ui.doc.set_text(self.zoom.value, &format!("{}%", js(p)));
                self.apply(ui, core, p / 100.0, false);
            }
            VALUE => {
                if self.locked(ui, core) {
                    self.fit(ui, core);
                } else {
                    self.apply(ui, core, 1.0, false);
                }
            }
            TOGGLE => {
                self.zoom.lock = e.flags & ev::CHECKED != 0;
                core.ls(LsOp::Set, "ihn_a4_lock", Some(if self.zoom.lock { "1" } else { "0" }));
                self.zoom.was_a4 = self.locked(ui, core);
                self.sync(ui, core);
                if self.zoom.was_a4 {
                    self.fit(ui, core);
                    if has(ui, self.zoom.menu, "visible") {
                        self.place(ui, core);
                    }
                }
            }
            LESS => self.calibrate(ui, core, -0.03),
            MORE => self.calibrate(ui, core, 0.03),
            WHEEL if e.flags & (ev::CTRL | ev::META) != 0 && self.locked(ui, core) => return ret::PREVENT_DEFAULT | ret::STOP_IMMEDIATE,
            _ => {}
        }
        0
    }

    fn end_slide(&mut self, ui: &mut Ui, core: &Core) {
        if std::mem::take(&mut self.zoom.dragging) {
            self.sync(ui, core);
        }
    }

    fn pointer(&mut self, ui: &mut Ui, core: &mut Core, e: &PointerBatch) -> u32 {
        let (x, y) = (e.raw.x, e.raw.y);
        match e.listener {
            OUTSIDE if self.zoom.on && has(ui, self.zoom.menu, "visible") => {
                let (button, menu) = (ui.rect_of(self.zoom.button), ui.rect_of(self.zoom.menu));
                if !inside(button, x, y) && !inside(menu, x, y) {
                    self.open(ui, core, false);
                }
            }
            SLIDE_START => self.zoom.dragging = true,
            RELEASE | CANCELLED => {
                self.end_slide(ui, core);
                self.zoom.touches.remove(&e.pointer_id);
                self.scrub = false;
            }
            PAGE_DOWN | PAGE_MOVE if e.ptype == ptr::TOUCH => {
                if e.listener == PAGE_DOWN {
                    self.zoom.touches.insert(e.pointer_id);
                }
                // Two fingers cannot change a locked zoom.
                if self.zoom.touches.len() >= 2 && self.locked(ui, core) {
                    return ret::PREVENT_DEFAULT | ret::STOP_IMMEDIATE;
                }
            }
            NAV_DOWN => self.scrub |= e.ptype != ptr::MOUSE,
            NAV_MOVE if self.scrub => {
                let mut tab = ui.doc.query(self.nav.root, ".home-nav-tab");
                while some(tab) {
                    if has(ui, tab, "home-nav-tab") && inside(ui.rect_of(tab), x, y) {
                        if !has(ui, tab, "is-active") {
                            click(ui, tab);
                        }
                        break;
                    }
                    tab = ui.doc.tree[tab].next;
                }
            }
            _ => {}
        }
        0
    }
}

/// A frame in `ms`.
fn wake(core: &mut Core, ms: f64) { core.after(ms, |c| c.shell.due = true); }

#[cfg(test)]
mod tests {
    use super::Spring;

    #[test]
    fn the_spring_arrives_and_stops() {
        let mut s = Spring::default();
        assert!(s.set(10.0, 40.0, false, 0.0));
        assert!(!s.set(200.0, 60.0, false, 0.0));
        let mut frames = 0;
        while s.moving {
            frames += 1;
            s.step(frames as f64 * 16.7);
            assert!(s.b - s.a >= 16.0 && frames < 200);
        }
        assert_eq!((s.a, s.b, s.bulge), (200.0, 260.0, 1.0));
    }
}
