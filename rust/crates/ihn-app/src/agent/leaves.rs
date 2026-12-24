//! Pictures of whole pages of the notebook for the model, also of pages that are not on the screen: the page they
//! are on goes with every question, any other when the model asks for it.

use super::ink::Ghost;
use super::talk::{self, Turn};
use super::{files, stroke, think, T_LEAF};
use crate::doc::{backgrounds, session};
use crate::editor::{input, pages};
use crate::{App, Host, Io, Mod};
use ihn_core::id::Id;
use ihn_core::op::{Background, Color};
use ihn_core::render::cmd::{Cmds, Src as Pic, Surf};
use ihn_core::render::page::{self, Bg};
use ihn_core::render::pen;

/// Longest side of the picture of a page, and pages shown at once.
pub const SIDE: f64 = 1200.0;
/// The rulers above and on the left of a picture, inside its size.
pub const RULER: f64 = 30.0;
/// Pixels per unit at most when a part is enlarged: the whole page is drawn for it.
const NEAR: f64 = 3.6;
const CONTEXT: f64 = 900.0;
const PAGES: usize = 4;
/// How long a page waits for its images and its PDF, in milliseconds.
const WAIT: f64 = 5000.0;
const SOON: f64 = 1500.0;

#[derive(Default)]
pub struct Leaves {
    /// What the model sent to see them. Empty: the page they are on, for the question.
    asked: String,
    /// The pages and their numbers.
    pages: Vec<(Id, usize)>,
    pictures: Vec<String>,
    surf: Option<Surf>,
    req: u32,
    since: f64,
    trial: Option<Trial>,
    near: Option<Near>,
}

/// A part of a page to enlarge.
#[derive(Clone, Copy)]
pub struct Near {
    /// Its box in page units.
    pub at: [f64; 4],
    /// The corner of the picture whose pixels the rulers show, and its pixels per unit.
    pub corner: (f64, f64),
    pub scale: f64,
}

/// Draws rulers around a picture of `w` × `h` pixels in all: at a pixel `p` they show `from + (p - RULER) * per`.
#[inline(never)]
pub fn rulers(c: &mut Cmds, (w, h): (f64, f64), from: (f64, f64), per: f64, lines: bool) {
    let step = [1.0, 2.0, 5.0, 10.0, 20.0, 50.0, 100.0, 200.0].into_iter().find(|s| s / per >= 46.0).unwrap_or(500.0);
    c.fill_style("#eceef4");
    c.fill_rect(0.0, 0.0, w, RULER);
    c.fill_rect(0.0, 0.0, RULER, h);
    c.font("11px sans-serif");
    c.text_baseline("middle");
    c.text_align("center");
    for (all, from, down) in [(w, from.0, false), (h, from.1, true)] {
        let mut n = (from / step * 5.0).ceil();
        loop {
            let v = n * step / 5.0;
            let p = RULER + (v - from) / per;
            if p > all - 1.0 {
                break;
            }
            let main = n.rem_euclid(5.0) < 0.5;
            let (at, long) = (ihn_core::jsmath::round(p) - 0.5, if main { 7.0 } else { 3.0 });
            c.fill_style("#39415c");
            if down { c.fill_rect(RULER - long, at, long, 1.0) } else { c.fill_rect(at, RULER - long, 1.0, long) }
            if main {
                let text = ihn_core::jsfmt::num(ihn_core::jsmath::round(v));
                if down { c.fill_text(&text, 12.0, p.max(RULER + 6.0)) } else { c.fill_text(&text, p.max(RULER + 10.0), 11.0) }
                if lines {
                    c.fill_style("rgba(0,150,255,0.28)");
                    if down { c.fill_rect(RULER, at, all.max(w), 1.0) } else { c.fill_rect(at, RULER, 1.0, h) }
                }
            }
            n += 1.0;
        }
    }
}

/// An answer that nobody has seen yet, as it would be on its page.
pub struct Trial {
    pub ghosts: Vec<Ghost>,
    pub color: Color,
    /// The part of the page in the picture: its top, its pixels per unit and its size in pixels.
    pub y: f64,
    pub scale: f64,
    pub w: f64,
    pub h: f64,
    /// Where its texts are, for the model.
    pub places: String,
}

/// Draws the page with the answer `asked` on it, for the model to look at.
pub fn check(app: &mut App, host: &mut dyn Host, asked: &str, page: Id, trial: Trial) {
    begin(app, host, asked.into(), vec![(page, 0)], Some(trial), None);
}

fn state(app: &mut App) -> Option<&mut Leaves> { app.st.agent.asking.as_mut()?.leaves.as_mut() }

pub fn doing(l: &Leaves) -> Option<String> { l.pages.get(l.pictures.len()).filter(|_| !l.asked.is_empty()).map(|p| format!("Reading page {}…", p.1)) }

/// The numbers of the pages that have something on them, as in `1-3, 7`.
#[inline(never)]
pub fn written(app: &App) -> String {
    let Some(s) = session::get(app) else { return String::new() };
    let has = |id: &Id| s.doc.draw_list(*id).iter().next().is_some() || s.doc.pages.get(id).is_some_and(|p| !matches!(p.background.v, Background::Template));
    ranges(pages::order(app).iter().enumerate().filter(|p| has(p.1)).map(|p| p.0 + 1))
}

fn ranges(numbers: impl Iterator<Item = usize>) -> String {
    let mut runs: Vec<(usize, usize)> = Vec::new();
    for n in numbers {
        match runs.last_mut() {
            Some(r) if r.1 + 1 == n => r.1 = n,
            _ => runs.push((n, n)),
        }
    }
    runs.iter().map(|&(a, b)| if a == b { a.to_string() } else { format!("{a}-{b}") }).collect::<Vec<_>>().join(", ")
}

/// Draws the page they are on, whole, for the question.
pub fn whole(app: &mut App, host: &mut dyn Host, id: Id) {
    begin(app, host, String::new(), vec![(id, 0)], None, None);
}

/// Draws the pages that the model asked for with `asked`.
pub fn look(app: &mut App, host: &mut dyn Host, asked: &str, numbers: &[u32]) {
    let order = pages::order(app);
    let mut list: Vec<(Id, usize)> = Vec::new();
    for &n in numbers {
        let Some(id) = (n as usize).checked_sub(1).and_then(|i| order.get(i)) else { continue };
        if list.len() < PAGES && !list.iter().any(|p| p.0 == *id) {
            list.push((*id, n as usize));
        }
    }
    begin(app, host, asked.trim().chars().take(2000).collect(), list, None, None);
}

/// Enlarges a part of page `number` for the model, which asked for it with `asked`.
pub fn near(app: &mut App, host: &mut dyn Host, asked: &str, page: (Id, usize), near: Near) {
    begin(app, host, asked.trim().chars().take(2000).collect(), vec![page], None, Some(near));
}

fn begin(app: &mut App, host: &mut dyn Host, asked: String, list: Vec<(Id, usize)>, trial: Option<Trial>, near: Option<Near>) {
    let since = host.now();
    let ids: Vec<Id> = list.iter().map(|p| p.0).collect();
    let Some(a) = app.st.agent.asking.as_mut() else { return };
    a.leaves = Some(Leaves { asked, pages: list, since, trial, near, ..Leaves::default() });
    backgrounds::want(app, host, &ids);
    step(app, host);
}

/// Draws the next page once the pen rests and everything on the page is there.
pub fn step(app: &mut App, host: &mut dyn Host) {
    let now = host.now();
    let writing = input::contact(app).is_some();
    let Some(l) = state(app).filter(|l| l.surf.is_none()) else { return };
    let Some(&(id, _)) = l.pages.get(l.pictures.len()) else { return finish(app, host) };
    let late = now - l.since > if l.asked.is_empty() { SOON } else { WAIT };
    let first = l.asked.is_empty();
    let req = app.req(Mod::Agent);
    let st = &app.st.agent;
    let trial = st.asking.as_ref().and_then(|a| a.leaves.as_ref()).and_then(|l| l.trial.as_ref()).map(|t| (t.ghosts.clone(), t.color.clone(), t.y, t.scale, t.w, t.h));
    // What it wrote before goes when it writes again.
    let sheet = st.sheet.as_ref().filter(|_| st.page == id && trial.is_none()).map(|s| (s.surf, s.px, s.scale, st.origin));
    let near = st.asking.as_ref().and_then(|a| a.leaves.as_ref()).and_then(|l| l.near);
    let made = if writing && !late { Some(None) } else {
        pages::with_view(app, id, |g, view| {
            let ready = !matches!(view.bg, Bg::PdfPending | Bg::Image(None)) && view.items.images.iter().all(|i| i.img.is_some());
            if !ready && !late {
                return None;
            }
            // The one that goes with every question only gives the context.
            let side = if first { CONTEXT } else { SIDE };
            let scale = match (&trial, near) {
                (Some(t), _) => t.3,
                (_, Some(n)) => (SIDE / (n.at[2] - n.at[0]).max(n.at[3] - n.at[1])).min(NEAR).min(4600.0 / view.w.max(view.h)),
                _ => side / view.w.max(view.h),
            };
            let (pw, ph) = ((view.w * scale).floor().max(1.0), (view.h * scale).floor().max(1.0));
            let px = (pw as u32, ph as u32);
            let (c, paths) = (&mut g.cmds, &mut g.paths);
            let ink = c.processing(px.0, px.1);
            page::repaint(c, &mut g.tpl, paths, ink, px, view, scale);
            // The one for the context is only read: it has no rulers.
            let m = if first { 0.0 } else { RULER };
            let (top, (sw, sh)) = trial.as_ref().map_or((0.0, (pw + m, ph + m)), |t| ((t.2 * scale).min(ph - 1.0), (t.4, t.5)));
            if let Some((ghosts, color, ..)) = &trial {
                c.ctx(ink, false);
                c.set_transform(scale, 0.0, 0.0, scale, 0.0, 0.0);
                for g in ghosts.iter().filter(|g| g.p.len() > 1) {
                    pen::draw(c, paths, &stroke(g, color, g.p.len()));
                }
            }
            if let (Some((surf, (gw, gh), k, at)), Some(_)) = (sheet, near) {
                let (gw, gh) = (gw as f64, gh as f64);
                c.ctx(ink, false);
                c.set_transform(1.0, 0.0, 0.0, 1.0, 0.0, 0.0);
                c.draw_image(Pic::Surf(surf), &[0.0, 0.0, gw, gh, at.0 * scale, at.1 * scale, gw / k * scale, gh / k * scale]);
            }
            // An element's canvas: the other kind cannot be read as a data URL. White: a JPEG has no transparency.
            let s = c.canvas();
            if let Some(n) = near {
                let [l, t, r, b] = [n.at[0] * scale, n.at[1] * scale, (n.at[2] * scale).min(pw), (n.at[3] * scale).min(ph)];
                let (w, h) = ((r - l).max(1.0), (b - t).max(1.0));
                let k = (SIDE / w.max(h)).min(6.0);
                let (sw, sh) = ((w * k).floor() + RULER, (h * k).floor() + RULER);
                c.size(s, sw as u32, sh as u32);
                c.ctx(s, false);
                c.fill_style("#ffffff");
                c.fill_rect(0.0, 0.0, sw, sh);
                c.draw_image(Pic::Surf(ink), &[l, t, w, h, RULER, RULER, sw - RULER, sh - RULER]);
                rulers(c, (sw, sh), ((n.at[0] - n.corner.0) * n.scale, (n.at[1] - n.corner.1) * n.scale), n.scale / (scale * k), true);
                c.drop_surf(ink);
                c.async_data_url(s, req, "image/jpeg", 0.85);
                return Some(s);
            }
            c.size(s, sw as u32, sh as u32);
            c.ctx(s, false);
            c.fill_style("#ffffff");
            c.fill_rect(0.0, 0.0, sw, sh);
            let seen = (sh - m).min(ph - top);
            c.draw_image(Pic::Surf(ink), &[0.0, top, pw, seen, m, m, pw, seen]);
            if let Some((surf, (gw, gh), k, at)) = sheet {
                let (gw, gh) = (gw as f64, gh as f64);
                c.draw_image(Pic::Surf(surf), &[0.0, 0.0, gw, gh, m + at.0 * scale, m + at.1 * scale, gw / k * scale, gh / k * scale]);
            }
            if !first {
                rulers(c, (sw, sh), (RULER, RULER), 1.0, false);
            }
            c.drop_surf(ink);
            c.async_data_url(s, req, "image/jpeg", 0.82);
            Some(s)
        })
    };
    pages::flush(app, host);
    let Some(l) = state(app) else { return };
    match made {
        Some(Some(s)) => (l.surf, l.req) = (Some(s), req),
        Some(None) => app.sched.timer(host.out(), T_LEAF, 100.0),
        None => skip(app, host), // the page is gone
    }
}

fn skip(app: &mut App, host: &mut dyn Host) {
    let now = host.now();
    if let Some(l) = state(app) {
        l.pages.remove(l.pictures.len());
        l.since = now;
    }
    step(app, host);
}

/// Takes the pictures it asked for.
pub fn io(app: &mut App, host: &mut dyn Host, io: &Io) -> bool {
    let now = host.now();
    let Some(l) = state(app).filter(|l| l.surf.is_some() && l.req == io.req) else { return false };
    let surf = l.surf.take();
    let picture = std::str::from_utf8(io.data).ok().filter(|p| io.status == 0 && !p.is_empty());
    if let Some(p) = picture {
        l.pictures.push(p.into());
        l.since = now;
    }
    drop_surf(app, host, surf);
    if picture.is_some() { step(app, host) } else { skip(app, host) }
    true
}

fn drop_surf(app: &mut App, host: &mut dyn Host, surf: Option<Surf>) {
    if let Some(s) = surf {
        pages::with_gfx(app, |_, g| g.cmds.drop_surf(s));
        pages::flush(app, host);
    }
}

fn finish(app: &mut App, host: &mut dyn Host) {
    let Some(a) = app.st.agent.asking.as_mut() else { return };
    let Some(l) = a.leaves.take() else { return };
    if l.asked.is_empty() {
        a.whole = l.pictures.into_iter().next().unwrap_or_default();
        a.ask.whole = !a.whole.is_empty();
    } else if let Some(t) = l.trial {
        // Without a picture there is nothing to look at: it goes as it is.
        if l.pictures.is_empty() {
            backgrounds::want(app, host, &[]);
            return super::looked(app, host, None);
        }
        a.files.turns.push(Turn { asked: l.asked, text: talk::check(&t.places), pictures: l.pictures });
    } else {
        let mut text = match l.pages.is_empty() {
            true => "There are no such pages in the notebook.".to_string(),
            false if l.near.is_some() => "This is that part, enlarged. The numbers of its rulers, and the faint lines from them, are the coordinates to use in your answer: they are those of the picture that you chose it in, not the pixels of this one.".into(),
            false => format!("The pictures are these pages of the notebook, whole: {}.", l.pages.iter().map(|p| p.1.to_string()).collect::<Vec<_>>().join(", ")),
        };
        if a.files.turns.len() + 1 >= files::STEPS {
            text += "\nYou cannot look up anything else: answer now.";
        }
        a.files.turns.push(Turn { asked: l.asked, text, pictures: l.pictures });
    }
    backgrounds::want(app, host, &[]);
    think(app, host);
}

/// The question was called off.
pub fn close(app: &mut App, host: &mut dyn Host, l: Leaves) {
    app.sched.clear(host.out(), T_LEAF);
    drop_surf(app, host, l.surf);
    backgrounds::want(app, host, &[]);
}

#[cfg(test)]
mod tests {
    #[test]
    fn pages_are_told_as_ranges() {
        assert_eq!(super::ranges([1, 2, 3, 7, 9, 10].into_iter()), "1-3, 7, 9-10");
        assert_eq!(super::ranges(std::iter::empty()), "");
    }
}
