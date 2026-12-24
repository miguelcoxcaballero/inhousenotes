//! The notebook companion: when the person stops writing, the model they connected looks at the part of the page on
//! their screen and, if there is something to answer, writes back by hand beside their work.
//!
//! Its ink ([`ink::Ghost`]) is in a lighter tone of the pen and only exists in this module: it is drawn on a canvas
//! of its own over the page and never becomes an item, so it cannot reach the document, the history, Drive, the
//! PDF, a thumbnail or another device. A new answer replaces it, the eraser rubs it out, closing the notebook
//! drops it.
//!
//! The key and the model are kept in this browser only and sent to nobody but the provider.

mod ink;
mod talk;

use crate::abi::{ev, mode};
use crate::doc::session;
use crate::editor::{input, pages, toolbar, view, viewport};
use crate::home::cards::esc;
use crate::host::LsOp;
use crate::shell::fx::{self, fetch_flag, Fetch, Response, Src};
use crate::shell::json::Json;
use crate::shell::{self, sig};
use crate::testapi::json_str;
use crate::{tag, App, Event, Host, Mod, Node, Prop, Ui};
use ihn_core::geom::{self, Sweep};
use ihn_core::hand;
use ihn_core::id::Id;
use ihn_core::jsfmt::num;
use ihn_core::op::{Body, Color, Tool};
use ihn_core::render::cmd::{Src as Pic, Surf};
use ihn_core::render::{overlay, StrokeRef};
use ink::Ghost;
use talk::{Ask, Item, Model, Provider};

const L_BUTTON: u32 = tag(Mod::Agent, 1);
const L_OUTSIDE: u32 = tag(Mod::Agent, 2);
const L_AUTO: u32 = tag(Mod::Agent, 3);
const L_NOW: u32 = tag(Mod::Agent, 4);
const L_CLEAR: u32 = tag(Mod::Agent, 5);
const L_MODEL: u32 = tag(Mod::Agent, 6);
const L_CLOSE: u32 = tag(Mod::Agent, 7);
const L_OVERLAY: u32 = tag(Mod::Agent, 8);
const L_OPENROUTER: u32 = tag(Mod::Agent, 9);
const L_CLAUDE: u32 = tag(Mod::Agent, 10);
const L_KEY: u32 = tag(Mod::Agent, 11);
const L_KEY_ENTER: u32 = tag(Mod::Agent, 12);
const L_CONNECT: u32 = tag(Mod::Agent, 13);
const L_SEARCH: u32 = tag(Mod::Agent, 14);
const L_LIST: u32 = tag(Mod::Agent, 15);
const L_DISCONNECT: u32 = tag(Mod::Agent, 16);
const T_PAUSE: u32 = tag(Mod::Agent, 1);

/// `localStorage` key of the connection.
const LS: &str = "inhouse_agent";
/// How long the pen rests before the companion looks at the page.
const PAUSE: f64 = 2200.0;
/// Longest side of the picture the model gets.
const PICTURE: f64 = 1400.0;
/// Units of ink per second, and the longest an answer takes to be written.
const SPEED: f64 = 900.0;
const LONGEST: f64 = 4.0;

#[derive(Clone, Debug, Default, PartialEq)]
struct Link {
    provider: Provider,
    key: String,
    model: Model,
    auto: bool,
}

/// A canvas over a page with the companion's writing; `x0, y0` is its corner in page units.
struct Sheet {
    node: Node,
    surf: Surf,
    px: (u32, u32),
    scale: f64,
}

/// The question on its way: the picture is being made, then the model is thinking.
struct Asking {
    page: Id,
    req: u32,
    picture: Option<Surf>,
    /// Corner of the picture on the page and its pixels per unit.
    x: f64,
    y: f64,
    scale: f64,
    ask: Ask,
}

#[derive(Default)]
pub struct State {
    link: Option<Link>,
    // ---- when to look
    /// New writing since the last look: its page and box, and how much ink.
    fresh: Option<(Id, [f64; 4], f64)>,
    last: f64,
    armed: bool,
    /// "Answer now" was tapped and has no answer yet.
    tapped: bool,
    asking: Option<Asking>,
    /// The provider refused the key, the credit or the model: no more automatic questions until something changes.
    halted: bool,
    told: String,
    memory: Vec<(String, String)>,
    // ---- its writing
    page: Id,
    origin: (f64, f64),
    ghosts: Vec<Ghost>,
    color: Option<Color>,
    sheet: Option<Sheet>,
    /// Clock of the writing in progress and units per second.
    writing: Option<(f64, f64)>,
    pen: Option<(Color, f64)>,
    answers: u32,
    // ---- its settings
    menu_open: bool,
    draft: Provider,
    key: String,
    /// Checking a key, then listing the models.
    check_req: u32,
    list_req: u32,
    models: Vec<Model>,
    query: String,
    rows: Vec<(Node, usize)>,
}

// ---- the connection ---------------------------------------------------------------------------------------------

fn load(app: &mut App, host: &mut dyn Host) {
    let Some(j) = host.ls(LsOp::Get, LS, None).and_then(|s| Json::parse(&s)) else { return };
    let key = talk::clean_key(j.text("key"));
    if key.is_empty() || j.text("model").is_empty() {
        return;
    }
    let model = Model { id: j.text("model").into(), name: j.text("name").into(), price: String::new(), effort: j.get("effort").is_some_and(Json::truthy) };
    app.st.agent.link = Some(Link { provider: Provider::parse(j.text("provider")), key, model, auto: j.get("auto").is_none_or(Json::truthy) });
}

fn save(app: &App, host: &mut dyn Host) {
    match &app.st.agent.link {
        Some(l) => {
            let text = format!(
                "{{\"provider\":\"{}\",\"key\":{},\"model\":{},\"name\":{},\"effort\":{},\"auto\":{}}}",
                l.provider.name(), json_str(&l.key), json_str(&l.model.id), json_str(&l.model.name), l.model.effort, l.auto
            );
            host.ls(LsOp::Set, LS, Some(&text));
        }
        None => {
            host.ls(LsOp::Remove, LS, None);
        }
    }
}

fn show_link(app: &App, host: &mut dyn Host) {
    let link = app.st.agent.link.as_ref();
    let out = host.out();
    out.prop(Ui::AGENT_AUTO_TOGGLE, "checked", Prop::Bool(link.is_some_and(|l| l.auto)));
    out.text(Ui::AGENT_MODEL_NAME, link.map_or("", |l| &l.model.name));
}

// ---- when to look -----------------------------------------------------------------------------------------------

/// A pen, eraser or lasso touched the page: whatever the companion was about to say is out of date.
pub fn contact_began(app: &mut App, host: &mut dyn Host) {
    if app.st.agent.asking.is_some() {
        stop_asking(app, host);
        app.st.agent.last = host.now();
        arm(app, host, PAUSE);
    }
}

/// A stroke of the pen or the highlighter was committed.
pub fn stroke_done(app: &mut App, host: &mut dyn Host, page: Id, item: Id) {
    let Some(Body::Stroke { tool, color, width, xy, .. }) = session::get(app).and_then(|s| s.doc.live(item)).map(|i| &i.body.v) else { return };
    let (pen, b) = (*tool == Tool::Pen, geom::bounds(xy));
    let ink: f64 = xy.windows(4).step_by(2).map(|q| ihn_core::jsmath::hypot(q[2] - q[0], q[3] - q[1])).sum();
    let style = (color.clone(), *width);
    let crossed = if app.st.agent.ghosts.is_empty() || app.st.agent.page != page { Vec::new() } else { xy.clone() };
    let st = &mut app.st.agent;
    if pen {
        st.pen = Some(style);
    }
    if !crossed.is_empty() {
        rub(app, host, &crossed, 1.5);
    }
    if app.st.agent.link.is_none() {
        return;
    }
    let now = host.now();
    let st = &mut app.st.agent;
    st.last = now;
    st.fresh = Some(match st.fresh {
        Some((p, o, n)) if p == page => (page, [o[0].min(b[0]), o[1].min(b[1]), o[2].max(b[2]), o[3].max(b[3])], n + ink),
        _ => (page, b, ink),
    });
    if auto(app) {
        arm(app, host, PAUSE);
    }
}

fn auto(app: &App) -> bool { !app.st.agent.halted && app.st.agent.link.as_ref().is_some_and(|l| l.auto) }

fn arm(app: &mut App, host: &mut dyn Host, ms: f64) {
    if !std::mem::replace(&mut app.st.agent.armed, true) {
        app.sched.timer(host.out(), T_PAUSE, ms);
    }
}

/// The timer: looks at the page once the pen has rested long enough.
fn rested(app: &mut App, host: &mut dyn Host) {
    app.st.agent.armed = false;
    let st = &app.st.agent;
    if st.asking.is_some() || !(st.tapped || (st.fresh.is_some_and(|f| f.2 > 12.0) && auto(app))) || view::read_only(app) || session::get(app).is_none() {
        return;
    }
    let left = if input::contact(app).is_some() { PAUSE } else { PAUSE - (host.now() - app.st.agent.last) };
    if left > 1.0 {
        return arm(app, host, left);
    }
    look(app, host);
}

/// "Answer now".
fn answer_now(app: &mut App, host: &mut dyn Host) {
    if view::read_only(app) || app.st.agent.asking.is_some() {
        return;
    }
    app.st.agent.tapped = true;
    app.st.agent.halted = false;
    look(app, host);
}

fn thinking(host: &mut dyn Host, on: bool) {
    let out = host.out();
    out.class(Ui::BTN_AGENT, "thinking", on);
    out.attr(Ui::BTN_AGENT, "aria-busy", on.then_some("true"));
}

fn stop_asking(app: &mut App, host: &mut dyn Host) {
    let Some(a) = app.st.agent.asking.take() else { return };
    match a.picture {
        Some(s) => {
            pages::with_gfx(app, |_, g| g.cmds.drop_surf(s));
            pages::flush(app, host);
        }
        None => fx::fetch_abort(host.out(), a.req),
    }
    thinking(host, false);
}

// ---- the picture ------------------------------------------------------------------------------------------------

/// Takes the picture: the page as it is on the screen, at least its full width and about half its height, with the
/// new writing inside.
fn look(app: &mut App, host: &mut dyn Host) {
    let fresh = app.st.agent.fresh;
    let page = match fresh {
        Some(f) if pages::active(app, f.0).is_some() => f.0,
        _ if app.st.agent.tapped => pages::active_index(app).and_then(|i| pages::order(app).get(i).copied()).unwrap_or(Id::NONE),
        _ => return,
    };
    let Some((index, w, h)) = app.st.editor_pages.rows.iter().position(|r| r.id == page).map(|i| (i, app.st.editor_pages.rows[i].w, app.st.editor_pages.rows[i].h)) else { return };
    let Some((surf, px)) = pages::active(app, page).filter(|a| a.drawn).map(|a| (a.surf, a.px)) else { return arm(app, host, 400.0) };
    if shell::offline(app) {
        if std::mem::take(&mut app.st.agent.tapped) {
            shell::toast(app, host, "No connection to the model.");
        }
        return;
    }
    let fresh = fresh.filter(|f| f.0 == page).map(|f| f.1);
    let (mut y0, mut y1) = (0.0, h);
    if let Some(r) = pages::page_rect(app, host, page).filter(|r| r.w > 0.0 && r.h > 0.0) {
        let screen = viewport::rect(app, host);
        y0 = pages::to_page(r, w, h, 0.0, screen.y).1.clamp(0.0, h);
        y1 = pages::to_page(r, w, h, 0.0, screen.bottom()).1.clamp(0.0, h);
    }
    if let Some(f) = fresh {
        (y0, y1) = (if y1 > y0 { y0.min(f[1] - 40.0) } else { f[1] - 40.0 }, y1.max(f[3] + 90.0));
    }
    let short = (h * 0.5 - (y1 - y0)).max(0.0);
    (y0, y1) = ((y0 - short / 2.0).max(0.0), (y1 + short / 2.0).min(h));
    if y1 - y0 < h * 0.5 {
        (y0, y1) = if y0 <= 0.0 { (0.0, h * 0.5) } else { (h * 0.5, h) };
    }
    let rh = y1 - y0;
    let k = px.0 as f64 / w;
    let scale = (PICTURE / w.max(rh)).min(k);
    let (pw, ph) = ((w * scale).floor().max(1.0), (rh * scale).floor().max(1.0));
    let req = app.req(Mod::Agent);
    let picture = pages::with_gfx(app, |app, g| {
        let (st, c) = (&app.st.agent, &mut g.cmds);
        // An element's canvas: the other kind cannot be read as a data URL.
        let s = c.canvas();
        c.size(s, pw as u32, ph as u32);
        c.ctx(s, false);
        c.fill_style("#ffffff");
        c.fill_rect(0.0, 0.0, pw, ph);
        c.draw_image(Pic::Surf(surf), &[0.0, y0 * k, px.0 as f64, (rh * k).min(px.1 as f64 - y0 * k), 0.0, 0.0, pw, ph]);
        if let Some(sheet) = st.sheet.as_ref().filter(|_| st.page == page) {
            let (gw, gh) = (sheet.px.0 as f64, sheet.px.1 as f64);
            c.draw_image(Pic::Surf(sheet.surf), &[0.0, 0.0, gw, gh, st.origin.0 * scale, (st.origin.1 - y0) * scale, gw / sheet.scale * scale, gh / sheet.scale * scale]);
        }
        c.async_data_url(s, req, "image/jpeg", 0.85);
        s
    });
    pages::flush(app, host);
    let s = session::get(app);
    let size = s.map_or(9.0, |s| ink::letter(&s.doc, page));
    let ask = Ask {
        title: s.map_or(String::new(), |s| s.doc.name.v.chars().take(120).collect()),
        page: index + 1,
        pages: app.st.editor_pages.rows.len(),
        w: pw as u32,
        h: ph as u32,
        fresh: fresh.map(|f| [f[0] * scale, (f[1] - y0) * scale, f[2] * scale, (f[3] - y0) * scale]),
        line: hand::LINE * size * scale,
        letter: 0.97 * size * scale,
        tapped: app.st.agent.tapped,
        memory: app.st.agent.memory.clone(),
    };
    app.st.agent.asking = Some(Asking { page, req, picture: Some(picture), x: 0.0, y: y0, scale, ask });
    thinking(host, true);
}

/// The picture is ready: asks the model.
fn send(app: &mut App, host: &mut dyn Host, image: &str) {
    let req = app.req(Mod::Agent);
    let st = &mut app.st.agent;
    let (Some(a), Some(l)) = (st.asking.as_mut(), st.link.as_ref()) else { return };
    let picture = a.picture.take();
    a.req = req;
    let body = talk::body(l.provider, &l.model.id, l.model.effort, &a.ask, image);
    let headers = l.provider.headers(&l.key);
    let url = l.provider.chat_url();
    fx::fetch(host.out(), req, &Fetch { method: "POST", url, headers: &headers, flags: fetch_flag::OMIT_CREDENTIALS | fetch_flag::NO_STORE, deadline_ms: 120_000.0, idle_ms: 0.0, body: Src::Bytes(body.as_bytes()) });
    if let Some(s) = picture {
        pages::with_gfx(app, |_, g| g.cmds.drop_surf(s));
        pages::flush(app, host);
    }
}

// ---- the answer -------------------------------------------------------------------------------------------------

fn answered(app: &mut App, host: &mut dyn Host, status: i32, data: &[u8]) {
    let Some(a) = app.st.agent.asking.take() else { return };
    thinking(host, false);
    let tapped = std::mem::take(&mut app.st.agent.tapped);
    let provider = app.st.agent.link.as_ref().map_or(Provider::OpenRouter, |l| l.provider);
    let json = if status > 0 { Json::parse(Response::parse(data).text()) } else { None };
    let empty = Json::parse("{}").unwrap_or(Json::Null);
    let json = json.as_ref().unwrap_or(&empty);
    let text = if (200..300).contains(&status) && json.get("error").is_none() {
        talk::completion(provider, json).map_err(String::from)
    } else {
        app.st.agent.halted = matches!(status, 401..=404);
        Err(talk::failure(status, json))
    };
    let text = match text {
        Ok(t) => t,
        Err(why) => {
            // An automatic question that fails says so once.
            if tapped || app.st.agent.told != why {
                shell::toast(app, host, &why);
            }
            app.st.agent.told = why;
            return;
        }
    };
    app.st.agent.told.clear();
    app.st.agent.fresh = None;
    let reply = talk::reply(&text).unwrap_or_else(|| {
        // Plain words instead of the asked form: below the writing they answer.
        let at = a.ask.fresh.map_or((a.ask.w as f64 * 0.1, a.ask.h as f64 * 0.4), |f| (f[0], f[3] + a.ask.line * 0.4));
        let plain: String = text.trim().chars().take(400).collect();
        let items = if text.contains('{') { Vec::new() } else { vec![Item::Text { text: plain, x: at.0, y: at.1 }] };
        talk::Reply { read: String::new(), items }
    });
    let said: Vec<&str> = reply.items.iter().map(|i| if let Item::Text { text, .. } = i { text.as_str() } else { "(a drawing)" }).collect();
    let said: String = said.join(" / ").chars().take(300).collect();
    let st = &mut app.st.agent;
    if !reply.read.is_empty() || !said.is_empty() {
        st.memory.push((reply.read, said));
        if st.memory.len() > 4 {
            st.memory.remove(0);
        }
    }
    if reply.items.is_empty() {
        if tapped {
            shell::toast(app, host, "Nothing to add here.");
        }
        return;
    }
    let point = |x: f64, y: f64| (a.x + x / a.scale, a.y + y / a.scale);
    let items: Vec<Item> = reply.items.into_iter().map(|i| match i {
        Item::Text { text, x, y } => {
            let (x, y) = point(x, y);
            Item::Text { text, x, y }
        }
        Item::Path { points, smooth, head } => Item::Path { points: points.into_iter().map(|p| point(p.0, p.1)).collect(), smooth, head },
        Item::Circle([x, y, rx, ry]) => {
            let (x, y) = point(x, y);
            Item::Circle([x, y, rx / a.scale, ry / a.scale])
        }
    }).collect();
    write(app, host, a.page, &items);
}

/// Writes an answer on `page` in place of the one before.
fn write(app: &mut App, host: &mut dyn Host, page: Id, items: &[Item]) {
    clear(app, host);
    let Some((w, h)) = app.st.editor_pages.rows.iter().find(|r| r.id == page).map(|r| (r.w, r.h)) else { return };
    let mut seed = [0u8; 8];
    host.random(&mut seed);
    let Some(s) = session::get(app) else { return };
    let (color, pen) = app.st.agent.pen.clone().unwrap_or_else(|| {
        let i = &app.st.editor_input;
        if i.tool == input::Tool::Pen { (Color::parse(i.color), i.width) } else { (Color::Hex(0x002fd9), 2.0) }
    });
    let size = ink::letter(&s.doc, page);
    let mut ghosts = ink::compose(&ink::Paper { doc: &s.doc, page, w, h, size, pen: pen.clamp(1.0, 3.0), seed: u64::from_le_bytes(seed) }, items);
    if ghosts.is_empty() {
        return;
    }
    let b = ink::bounds(&ghosts);
    let mut length = 0.0;
    for g in &mut ghosts {
        for q in g.xy.chunks_exact_mut(2) {
            q[0] -= b[0];
            q[1] -= b[1];
        }
        length += g.xy.windows(4).step_by(2).map(|q| ihn_core::jsmath::hypot(q[2] - q[0], q[3] - q[1])).sum::<f64>();
    }
    let still = app.cfg.has(mode::REDUCED_MOTION);
    let st = &mut app.st.agent;
    st.answers += 1;
    (st.page, st.origin, st.ghosts, st.color) = (page, (b[0], b[1]), ghosts, Some(ink::tone(&color)));
    if still {
        st.ghosts.iter_mut().for_each(|g| g.shown = g.p.len());
    } else {
        st.writing = Some((f64::NAN, SPEED.max(length / LONGEST)));
        app.sched.frame(host.out(), Mod::Agent);
    }
    page_shown(app, host, page);
}

// ---- its ink ----------------------------------------------------------------------------------------------------

/// The canvases of `page` were made or changed size: the writing gets a canvas as sharp as theirs.
pub fn page_shown(app: &mut App, host: &mut dyn Host, page: Id) {
    if app.st.agent.ghosts.is_empty() || app.st.agent.page != page {
        return;
    }
    drop_sheet(app, host);
    let Some((wrapper, scale)) = app.st.editor_pages.rows.iter().find(|r| r.id == page).and_then(|r| r.active.as_ref().map(|a| (r.wrapper, a.target_px.0 as f64 / r.w.max(1.0)))) else { return };
    let (x, y) = app.st.agent.origin;
    let b = ink::bounds(&app.st.agent.ghosts);
    let (w, h) = (b[2].max(1.0), b[3].max(1.0));
    let px = ((w * scale).ceil() as u32, (h * scale).ceil() as u32);
    let node = host.out().insert_html(
        wrapper,
        Node::NONE,
        &format!("<canvas class=\"agent-ink\" aria-hidden=\"true\" width=\"{}\" height=\"{}\" style=\"left: {}px; top: {}px; width: {}px; height: {}px;\"></canvas>", px.0, px.1, num(x), num(y), num(px.0 as f64 / scale), num(px.1 as f64 / scale)),
    );
    let surf = pages::with_gfx(app, |_, g| g.cmds.bind(node.0));
    app.st.agent.sheet = Some(Sheet { node, surf, px, scale });
    redraw(app, host);
}

/// The canvases of `page` are gone.
pub fn page_hidden(app: &mut App, host: &mut dyn Host, page: Id) {
    if app.st.agent.page == page {
        drop_sheet(app, host);
    }
}

fn drop_sheet(app: &mut App, host: &mut dyn Host) {
    let Some(s) = app.st.agent.sheet.take() else { return };
    pages::with_gfx(app, |_, g| g.cmds.drop_surf(s.surf));
    pages::flush(app, host);
    let out = host.out();
    out.remove(s.node);
    out.release(s.node);
}

fn stroke<'a>(g: &'a Ghost, color: &'a Color, points: usize) -> StrokeRef<'a> {
    StrokeRef { tool: Tool::Pen, color, width: g.width, xy: &g.xy[..2 * points], p: Some(&g.p[..points]), bounds: [0.0; 4], key: None }
}

fn redraw(app: &mut App, host: &mut dyn Host) {
    pages::with_gfx(app, |app, g| {
        let st = &app.st.agent;
        let (Some(s), Some(color)) = (&st.sheet, &st.color) else { return };
        let refs: Vec<StrokeRef> = st.ghosts.iter().filter(|g| g.shown > 0).map(|g| stroke(g, color, g.shown)).collect();
        overlay::remote_redraw(&mut g.cmds, &mut g.paths, s.surf, s.px, s.scale, &refs);
    });
    pages::flush(app, host);
}

/// The next stretch of the writing in progress.
fn frame(app: &mut App, host: &mut dyn Host, t: f64) {
    let Some((then, speed)) = app.st.agent.writing else { return };
    // A late frame does not make the pen jump.
    let mut left = if then.is_nan() { 8.0 } else { (t - then).clamp(0.0, 50.0) } / 1000.0 * speed;
    let more = pages::with_gfx(app, |app, g| {
        let st = &mut app.st.agent;
        for ghost in st.ghosts.iter_mut().filter(|g| g.shown < g.p.len()) {
            let from = ghost.shown;
            while ghost.shown < ghost.p.len() && left > 0.0 {
                if ghost.shown > 0 {
                    let q = &ghost.xy[2 * ghost.shown - 2..2 * ghost.shown + 2];
                    left -= ihn_core::jsmath::hypot(q[2] - q[0], q[3] - q[1]);
                }
                ghost.shown += 1;
            }
            if let (Some(s), Some(color), true) = (&st.sheet, &st.color, ghost.shown > from) {
                let mut done = from;
                overlay::remote_append(&mut g.cmds, s.surf, s.scale, &stroke(ghost, color, ghost.shown), &mut done);
            }
            if left <= 0.0 {
                break;
            }
            left -= 5.0; // the pen travels to the next stroke
        }
        st.ghosts.iter().any(|g| g.shown < g.p.len())
    });
    pages::flush(app, host);
    app.st.agent.writing = more.then_some((t, speed));
    if more {
        app.sched.frame(host.out(), Mod::Agent);
    } else {
        // Joined as one stroke each, like the page's own ink.
        redraw(app, host);
    }
}

/// Removes the companion's writing.
fn clear(app: &mut App, host: &mut dyn Host) {
    drop_sheet(app, host);
    let st = &mut app.st.agent;
    st.ghosts.clear();
    st.writing = None;
    st.page = Id::NONE;
}

/// The eraser swept through `xy` (from its last position) with radius `r`: the words or drawings it touches go.
pub fn erase(app: &mut App, host: &mut dyn Host, page: Id, from: (f64, f64), xy: &[f64], r: f64) {
    if app.st.agent.ghosts.is_empty() || app.st.agent.page != page || xy.is_empty() {
        return;
    }
    let mut path = Vec::with_capacity(xy.len() + 2);
    path.extend_from_slice(&[from.0, from.1]);
    path.extend_from_slice(xy);
    rub(app, host, &path, r);
}

fn rub(app: &mut App, host: &mut dyn Host, path: &[f64], r: f64) {
    let (ox, oy) = app.st.agent.origin;
    let mut hit: Vec<usize> = Vec::new();
    let b = geom::bounds(path);
    for g in app.st.agent.ghosts.iter().filter(|g| g.shown > 0) {
        let s = geom::bounds(&g.xy);
        if hit.contains(&g.group) || s[0] + ox > b[2] + r || s[2] + ox < b[0] - r || s[1] + oy > b[3] + r || s[3] + oy < b[1] - r {
            continue;
        }
        if path.windows(4).step_by(2).any(|q| geom::polyline_hit(&g.xy, &Sweep { x0: q[0] - ox, y0: q[1] - oy, x1: q[2] - ox, y1: q[3] - oy }, r)) {
            hit.push(g.group);
        }
    }
    if hit.is_empty() {
        return;
    }
    app.st.agent.ghosts.retain(|g| !hit.contains(&g.group));
    if app.st.agent.ghosts.is_empty() {
        clear(app, host);
    } else {
        redraw(app, host);
    }
}

/// The notebook was closed.
fn reset(app: &mut App, host: &mut dyn Host) {
    stop_asking(app, host);
    clear(app, host);
    close_menu(app, host);
    let st = &mut app.st.agent;
    st.fresh = None;
    st.tapped = false;
    st.memory.clear();
    st.pen = None;
    if std::mem::take(&mut st.armed) {
        app.sched.clear(host.out(), T_PAUSE);
    }
}

// ---- menu and settings ------------------------------------------------------------------------------------------

fn button(app: &mut App, host: &mut dyn Host) {
    if app.st.agent.link.is_none() {
        return open_settings(app, host);
    }
    if app.st.agent.menu_open {
        return close_menu(app, host);
    }
    show_link(app, host);
    let has = !app.st.agent.ghosts.is_empty();
    let out = host.out();
    out.prop(Ui::AGENT_CLEAR, "disabled", Prop::Bool(!has));
    out.class(Ui::AGENT_MENU, "visible", true);
    out.attr(Ui::AGENT_MENU, "aria-hidden", Some("false"));
    out.listen(Node::DOCUMENT, "pointerdown", L_OUTSIDE, 0);
    app.st.agent.menu_open = true;
    toolbar::position_popup(app, host, Ui::BTN_AGENT, Ui::AGENT_MENU);
}

fn close_menu(app: &mut App, host: &mut dyn Host) {
    if !std::mem::take(&mut app.st.agent.menu_open) {
        return;
    }
    let out = host.out();
    out.class(Ui::AGENT_MENU, "visible", false);
    out.attr(Ui::AGENT_MENU, "aria-hidden", Some("true"));
    out.unlisten(L_OUTSIDE);
}

fn open_settings(app: &mut App, host: &mut dyn Host) {
    close_menu(app, host);
    let st = &mut app.st.agent;
    let link = st.link.clone();
    (st.draft, st.key) = link.as_ref().map_or((Provider::OpenRouter, String::new()), |l| (l.provider, l.key.clone()));
    let key = st.key.clone();
    let out = host.out();
    out.prop(Ui::AGENT_KEY, "value", Prop::Str(&key));
    out.class(Ui::BTN_AGENT_DISCONNECT, "hidden", link.is_none());
    out.class(Ui::MODAL_AGENT, "visible", true);
    pick_provider(app, host, app.st.agent.draft);
    if link.is_some() {
        show_models(app, host, true);
        list_models(app, host);
    } else {
        host.out().focus(Ui::AGENT_KEY, true);
    }
}

fn close_settings(app: &mut App, host: &mut dyn Host) {
    let st = &mut app.st.agent;
    st.key.clear();
    (st.check_req, st.list_req) = (0, 0);
    st.models = Vec::new();
    show_models(app, host, false);
    let out = host.out();
    // The key does not stay in the page.
    out.prop(Ui::AGENT_KEY, "value", Prop::Str(""));
    out.blur(Ui::AGENT_KEY);
    out.class(Ui::MODAL_AGENT, "visible", false);
}

fn say(host: &mut dyn Host, text: &str, bad: bool) {
    let out = host.out();
    out.class(Ui::AGENT_STATUS, "bad", bad);
    out.text(Ui::AGENT_STATUS, text);
}

/// The first step: which provider, and its key.
fn pick_provider(app: &mut App, host: &mut dyn Host, p: Provider) {
    let st = &mut app.st.agent;
    st.draft = p;
    (st.check_req, st.list_req) = (0, 0);
    let out = host.out();
    for (node, of) in [(Ui::AGENT_PROVIDER_OPENROUTER, Provider::OpenRouter), (Ui::AGENT_PROVIDER_CLAUDE, Provider::Claude)] {
        out.class(node, "active", of == p);
        out.attr(node, "aria-pressed", Some(if of == p { "true" } else { "false" }));
    }
    out.attr(Ui::AGENT_KEY_LINK, "href", Some(p.keys_url()));
    show_models(app, host, false);
    say(host, "", false);
}

fn show_models(app: &mut App, host: &mut dyn Host, on: bool) {
    let out = host.out();
    out.text(Ui::AGENT_TITLE, if on { "Model" } else { "Connect AI" });
    out.class(Ui::AGENT_STEP_KEY, "hidden", on);
    out.class(Ui::AGENT_STEP_MODEL, "hidden", !on);
    out.class(Ui::BTN_AGENT_CONNECT, "hidden", on);
    if !on {
        for (n, _) in std::mem::take(&mut app.st.agent.rows) {
            out.remove(n);
            out.release(n);
        }
    }
}

fn get(app: &mut App, host: &mut dyn Host, url: &str) -> u32 {
    let req = app.req(Mod::Agent);
    let headers = app.st.agent.draft.headers(&app.st.agent.key);
    fx::fetch(host.out(), req, &Fetch { url, headers: &headers, flags: fetch_flag::OMIT_CREDENTIALS | fetch_flag::NO_STORE, deadline_ms: 30_000.0, ..Fetch::default() });
    req
}

/// "Connect": a key is only accepted once the provider does.
fn connect(app: &mut App, host: &mut dyn Host) {
    app.st.agent.key = talk::clean_key(&app.st.agent.key);
    let st = &app.st.agent;
    if st.check_req != 0 || st.list_req != 0 {
        return;
    }
    if st.key.is_empty() {
        say(host, "Paste your key first.", true);
        host.out().focus(Ui::AGENT_KEY, true);
        return;
    }
    if st.draft == Provider::Claude {
        return list_models(app, host); // its list needs the key
    }
    say(host, "Checking…", false);
    let url = st.draft.check_url();
    app.st.agent.check_req = get(app, host, url);
}

fn list_models(app: &mut App, host: &mut dyn Host) {
    say(host, "Loading…", false);
    let url = app.st.agent.draft.models_url();
    app.st.agent.list_req = get(app, host, url);
}

fn checked(app: &mut App, host: &mut dyn Host, status: i32, data: &[u8], list: bool) {
    let json = if status > 0 { Json::parse(Response::parse(data).text()) } else { None };
    let json = json.unwrap_or(Json::Null);
    if !(200..300).contains(&status) {
        show_models(app, host, false);
        return say(host, &talk::failure(status, &json), true);
    }
    if !list {
        return list_models(app, host);
    }
    let st = &mut app.st.agent;
    st.models = talk::models(st.draft, &json);
    st.query.clear();
    if st.models.is_empty() {
        show_models(app, host, false);
        return say(host, "No model here can see pictures.", true);
    }
    say(host, "", false);
    host.out().prop(Ui::AGENT_SEARCH, "value", Prop::Str(""));
    show_models(app, host, true);
    fill_models(app, host);
}

/// The rows of the list that match the search, the chosen or suggested model first.
fn fill_models(app: &mut App, host: &mut dyn Host) {
    let st = &mut app.st.agent;
    let out = host.out();
    for (n, _) in std::mem::take(&mut st.rows) {
        out.remove(n);
        out.release(n);
    }
    let current = st.link.as_ref().filter(|l| l.provider == st.draft).and_then(|l| st.models.iter().position(|m| m.id == l.model.id));
    let first = current.unwrap_or_else(|| talk::suggested(st.draft, &st.models));
    let words: Vec<String> = st.query.to_lowercase().split_whitespace().map(String::from).collect();
    let matches = |m: &Model| {
        let text = format!("{} {}", m.name, m.id).to_lowercase();
        words.iter().all(|w| text.contains(w))
    };
    let order = std::iter::once(first).chain((0..st.models.len()).filter(|&i| i != first));
    let shown: Vec<usize> = order.filter(|&i| st.models.get(i).is_some_and(matches)).take(60).collect();
    for i in shown {
        let m = &st.models[i];
        let note = if current == Some(i) { "✓" } else if m.price == "free" { "Free" } else { "" };
        let html = format!("<button type=\"button\" class=\"agent-model{}\"><span>{}</span><small>{}</small></button>", if current == Some(i) { " active" } else { "" }, esc(&m.name), esc(note));
        st.rows.push((out.insert_html(Ui::AGENT_MODELS, Node::NONE, &html), i));
    }
}

fn choose(app: &mut App, host: &mut dyn Host, i: usize) {
    let st = &mut app.st.agent;
    let Some(model) = st.models.get(i).cloned() else { return };
    let auto = st.link.as_ref().is_none_or(|l| l.auto);
    st.link = Some(Link { provider: st.draft, key: st.key.clone(), model, auto });
    st.halted = false;
    st.told.clear();
    save(app, host);
    show_link(app, host);
    close_settings(app, host);
    shell::toast(app, host, "Ready. Write something and pause.");
}

fn disconnect(app: &mut App, host: &mut dyn Host) {
    stop_asking(app, host);
    clear(app, host);
    app.st.agent.link = None;
    app.st.agent.fresh = None;
    save(app, host);
    show_link(app, host);
}

// ---- module contract --------------------------------------------------------------------------------------------

pub fn init(app: &mut App, host: &mut dyn Host) {
    if app.cfg.has(mode::HEADLESS) {
        return;
    }
    load(app, host);
    let out = host.out();
    for (node, event, l) in [
        (Ui::BTN_AGENT, "click", L_BUTTON),
        (Ui::AGENT_AUTO_TOGGLE, "change", L_AUTO),
        (Ui::AGENT_NOW, "click", L_NOW),
        (Ui::AGENT_CLEAR, "click", L_CLEAR),
        (Ui::AGENT_MODEL, "click", L_MODEL),
        (Ui::BTN_AGENT_CLOSE, "click", L_CLOSE),
        (Ui::MODAL_AGENT, "click", L_OVERLAY),
        (Ui::AGENT_PROVIDER_OPENROUTER, "click", L_OPENROUTER),
        (Ui::AGENT_PROVIDER_CLAUDE, "click", L_CLAUDE),
        (Ui::AGENT_KEY, "input", L_KEY),
        (Ui::AGENT_KEY, "keydown", L_KEY_ENTER),
        (Ui::BTN_AGENT_CONNECT, "click", L_CONNECT),
        (Ui::AGENT_SEARCH, "input", L_SEARCH),
        (Ui::AGENT_MODELS, "click", L_LIST),
        (Ui::BTN_AGENT_DISCONNECT, "click", L_DISCONNECT),
    ] {
        out.listen(node, event, l, 0);
    }
}

fn dom(app: &mut App, host: &mut dyn Host, d: &crate::DomEvent) {
    match d.listener {
        L_BUTTON => button(app, host),
        L_AUTO => {
            if let Some(l) = app.st.agent.link.as_mut() {
                l.auto = d.flags & ev::CHECKED != 0;
                app.st.agent.halted = false;
                save(app, host);
            }
        }
        L_NOW => {
            close_menu(app, host);
            answer_now(app, host);
        }
        L_CLEAR => {
            close_menu(app, host);
            clear(app, host);
        }
        L_MODEL => open_settings(app, host),
        L_CLOSE => close_settings(app, host),
        L_OVERLAY if d.flags & ev::EXACT != 0 && d.path.first() == Ui::MODAL_AGENT => close_settings(app, host),
        L_OPENROUTER | L_CLAUDE => {
            let p = if d.listener == L_CLAUDE { Provider::Claude } else { Provider::OpenRouter };
            if p != app.st.agent.draft {
                app.st.agent.key.clear();
                host.out().prop(Ui::AGENT_KEY, "value", Prop::Str(""));
                pick_provider(app, host, p);
            }
        }
        L_KEY => {
            app.st.agent.key = d.value.into();
            let p = app.st.agent.draft;
            pick_provider(app, host, p);
        }
        L_KEY_ENTER if d.key == "Enter" => connect(app, host),
        L_CONNECT => connect(app, host),
        L_SEARCH => {
            app.st.agent.query = d.value.into();
            fill_models(app, host);
        }
        L_LIST => {
            if let Some(i) = app.st.agent.rows.iter().find(|r| d.path.contains(r.0)).map(|r| r.1) {
                choose(app, host, i);
            }
        }
        L_DISCONNECT => {
            disconnect(app, host);
            close_settings(app, host);
        }
        _ => {}
    }
}

pub fn event(app: &mut App, host: &mut dyn Host, event: &Event) -> u32 {
    // The messages of the boot reach every module: only what concerns this one leads to its code (fetched after boot).
    let ours = match event {
        Event::Msg(m) => m.chan == session::sig::CLOSED || m.chan == sig::SIGNED_OUT,
        Event::Dom(_) | Event::Pointer(_) | Event::Frame(_) | Event::Timer(_) | Event::Io(_) => true,
        _ => false,
    };
    if ours {
        act(app, host, event);
    }
    0
}

#[inline(never)]
fn act(app: &mut App, host: &mut dyn Host, event: &Event) {
    match event {
        Event::Dom(d) => dom(app, host, d),
        Event::Pointer(p) if p.listener == L_OUTSIDE => {
            if !p.path.contains(Ui::AGENT_MENU) && !p.path.contains(Ui::BTN_AGENT) {
                close_menu(app, host);
            }
        }
        Event::Frame(t) => frame(app, host, *t),
        Event::Timer(T_PAUSE) => rested(app, host),
        Event::Io(io) => {
            let st = &mut app.st.agent;
            if st.check_req == io.req {
                st.check_req = 0;
                checked(app, host, io.status, io.data, false);
            } else if st.list_req == io.req {
                st.list_req = 0;
                checked(app, host, io.status, io.data, true);
            } else if let Some(a) = st.asking.as_ref().filter(|a| a.req == io.req) {
                if a.picture.is_none() {
                    answered(app, host, io.status, io.data);
                } else if let (0, Ok(image)) = (io.status, std::str::from_utf8(io.data)) {
                    send(app, host, image);
                } else {
                    stop_asking(app, host);
                    if std::mem::take(&mut app.st.agent.tapped) {
                        shell::toast(app, host, "The picture of the page could not be taken.");
                    }
                }
            }
        }
        Event::Msg(m) if m.chan == session::sig::CLOSED => reset(app, host),
        Event::Msg(m) if m.chan == sig::SIGNED_OUT => disconnect(app, host),
        _ => {}
    }
}

/// `agent.state` → `{ghosts, shown, points, color, asking, answers, page, box}`.
pub fn test_cmd(app: &mut App, _host: &mut dyn Host, name: &str, _args: &str) -> Option<String> {
    let st = &app.st.agent;
    (name == "state").then(|| {
        let b = if st.ghosts.is_empty() { [0.0; 4] } else { ink::bounds(&st.ghosts) };
        format!(
            "{{\"ghosts\":{},\"shown\":{},\"points\":{},\"color\":\"{}\",\"asking\":{},\"answers\":{},\"box\":[{:.1},{:.1},{:.1},{:.1}]}}",
            st.ghosts.len(), st.ghosts.iter().map(|g| g.shown).sum::<usize>(), st.ghosts.iter().map(|g| g.p.len()).sum::<usize>(),
            st.color.as_ref().map_or(String::new(), Color::css), st.asking.is_some(), st.answers,
            b[0] + st.origin.0, b[1] + st.origin.1, b[2] + st.origin.0, b[3] + st.origin.1
        )
    })
}
