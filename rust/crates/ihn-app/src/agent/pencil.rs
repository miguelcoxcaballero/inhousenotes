//! Their own pen on the file beside the notebook. What they write there is only on the screen: it is not part of the
//! file nor of the notebook, and it goes when the file is closed.
use super::beside;
use crate::abi::{ptr, ret, PointerBatch};
use crate::editor::input::{self, Tool as InputTool};
use crate::editor::view;
use crate::{App, Host, Ui};
use ihn_core::geom::{self, Sweep};
use ihn_core::op::{Color, Tool};
use ihn_core::render::StrokeRef;

pub struct Mark {
    tool: Tool,
    color: Color,
    width: f64,
    xy: Vec<f64>,
    p: Vec<f32>,
}

impl Mark {
    pub fn stroke(&self) -> StrokeRef<'_> { StrokeRef { tool: self.tool, color: &self.color, width: self.width, xy: &self.xy, p: Some(&self.p), bounds: [0.0; 4], key: None } }
    pub fn bounds(&self) -> [f64; 4] { geom::bounds(&self.xy) }
    pub fn points(&self) -> usize { self.p.len() }
}

/// The pen is down on the file.
#[derive(Clone, Copy)]
pub struct Contact {
    id: i32,
    page: usize,
    /// The eraser: how far it reaches, and whether it takes whole strokes.
    rub: Option<(f64, bool)>,
    last: (f64, f64),
    /// From the window to the page.
    x: f64,
    y: f64,
    k: f64,
}

impl Contact {
    /// It writes, and does not rub, on this page.
    pub fn writes(&self, page: usize) -> bool { self.rub.is_none() && self.page == page }
}

#[inline(never)]
pub fn event(app: &mut App, host: &mut dyn Host, p: &PointerBatch) -> u32 {
    let took = match p.kind {
        // The side button pressed in the air is a down of its own: the contact starts with a move, when the tip touches.
        ptr::DOWN if p.ptype == ptr::PEN && !touches(p) => app.st.agent.beside.as_mut().map(|b| b.drew = true).is_some(),
        ptr::DOWN => down(app, host, p),
        ptr::MOVE if p.ptype == ptr::PEN && p.raw.buttons & input::PEN_BARREL != 0 && touches(p) && contact(app, p).is_none() => down(app, host, p),
        ptr::MOVE => moved(app, host, p),
        ptr::UP | ptr::CANCEL | ptr::LOST_CAPTURE => up(app, host, p),
        _ => false,
    };
    if took { ret::PREVENT_DEFAULT | ret::STOP_PROPAGATION } else { 0 }
}

fn down(app: &mut App, host: &mut dyn Host, p: &PointerBatch) -> bool {
    if let Some(b) = app.st.agent.beside.as_mut() {
        b.drew = false;
    }
    // Fingers move the file. The mouse writes with the tool of the notebook, which Read mode puts away.
    let pen = p.ptype == ptr::PEN;
    if !pen && (p.ptype != ptr::MOUSE || p.button != 0 || view::read_only(app)) {
        return false;
    }
    let tool = input::contact_tool(&app.st.editor_input, p.ptype, p.raw.buttons);
    let i = &app.st.editor_input;
    let (width, color, rub) = (i.width, i.color, i.eraser_width / 2.0);
    let Some((page, r, w)) = beside::page_at(app, host, p.raw.x, p.raw.y) else { return false };
    let k = w / r.w.max(1.0);
    let c = Contact { id: p.pointer_id, page, rub: tool.is_eraser().then_some((rub, tool == InputTool::EraserStroke)), last: ((p.raw.x - r.x) * k, (p.raw.y - r.y) * k), x: r.x, y: r.y, k };
    let kind = match tool {
        InputTool::Pen => Tool::Pen,
        InputTool::Highlighter => Tool::Highlighter,
        _ if c.rub.is_some() => Tool::Pen,
        _ => return false,
    };
    let Some(b) = app.st.agent.beside.as_mut() else { return false };
    (b.contact, b.drew, b.inked) = (Some(c), true, 0);
    if c.rub.is_none() {
        b.pages[page].mine.push(Mark { tool: kind, color: Color::parse(color), width, xy: vec![c.last.0, c.last.1], p: vec![force(p.raw.pressure, 0.5)] });
    }
    host.out().pointer_capture(Ui::BESIDE_PAGES, p.pointer_id, true);
    if c.rub.is_some() { rubbed(app, host, c, c.last) } else { beside::ink(app, host, page) }
    super::show_state(app, host);
    true
}

/// The tip or the eraser end of the pen is on the screen.
fn touches(p: &PointerBatch) -> bool { p.raw.buttons & (1 | input::PEN_ERASER_END) != 0 || p.raw.pressure > 0.0 }

fn force(p: f32, last: f32) -> f32 { if p > 0.0 { p } else { last } }

fn moved(app: &mut App, host: &mut dyn Host, p: &PointerBatch) -> bool {
    let Some(mut c) = contact(app, p) else { return false };
    if p.ptype == ptr::PEN && !touches(p) {
        return up(app, host, p);
    }
    for s in p.samples() {
        let to = ((s.x - c.x) * c.k, (s.y - c.y) * c.k);
        let Some(b) = app.st.agent.beside.as_mut() else { return true };
        if c.rub.is_some() {
            rubbed(app, host, c, to);
        } else if let Some(m) = b.pages[c.page].mine.last_mut() {
            let least = if m.tool == Tool::Highlighter { (m.width * 0.12).max(0.6) } else { 0.001 };
            if ihn_core::jsmath::hypot(to.0 - c.last.0, to.1 - c.last.1) < least {
                continue;
            }
            m.xy.extend([to.0, to.1]);
            m.p.push(force(s.pressure, m.p.last().copied().unwrap_or(0.5)));
        }
        c.last = to;
    }
    if let Some(b) = app.st.agent.beside.as_mut() {
        b.contact = Some(c);
    }
    if c.rub.is_none() {
        beside::ink(app, host, c.page);
    }
    true
}

fn up(app: &mut App, host: &mut dyn Host, p: &PointerBatch) -> bool {
    let Some(c) = contact(app, p) else { return false };
    if let Some(b) = app.st.agent.beside.as_mut() {
        b.contact = None;
    }
    host.out().pointer_capture(Ui::BESIDE_PAGES, p.pointer_id, false);
    beside::ink(app, host, c.page);
    true
}

fn contact(app: &App, p: &PointerBatch) -> Option<Contact> { app.st.agent.beside.as_ref()?.contact.filter(|c| c.id == p.pointer_id) }

/// The eraser moved: it takes their strokes, or the parts of them under it, and the writing of the companion.
fn rubbed(app: &mut App, host: &mut dyn Host, c: Contact, to: (f64, f64)) {
    let (Some((r, whole)), Some(b)) = (c.rub, app.st.agent.beside.as_mut()) else { return };
    let page = &mut b.pages[c.page];
    let sweep = Sweep { x0: c.last.0, y0: c.last.1, x1: to.0, y1: to.1 };
    let mut any = false;
    let mut parts = Vec::new();
    for m in std::mem::take(&mut page.mine) {
        let mut kept = Vec::new();
        if !sweep.may_touch(&geom::bounds(&m.xy), geom::eraser_pad(r, m.width)) || !geom::polyline_hit(&m.xy, &sweep, r) {
            parts.push(m);
            continue;
        }
        any = true;
        if !whole && geom::split_ranges(&m.xy, &sweep, r, &mut kept) {
            for (a, z) in kept {
                let (a, z) = (a as usize, z as usize);
                if z > a {
                    parts.push(Mark { tool: m.tool, color: m.color.clone(), width: m.width, xy: m.xy[2 * a..2 * z].to_vec(), p: m.p[a..z].to_vec() });
                }
            }
        }
    }
    page.mine = parts;
    let hit: Vec<usize> = page.ghosts.iter().filter(|g| geom::polyline_hit(&g.xy, &sweep, r)).map(|g| g.group).collect();
    page.ghosts.retain(|g| !hit.contains(&g.group));
    if any || !hit.is_empty() {
        beside::ink(app, host, c.page);
        super::show_state(app, host);
    }
}
