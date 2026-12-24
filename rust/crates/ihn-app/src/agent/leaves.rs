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
use ihn_core::render::cmd::{Src as Pic, Surf};
use ihn_core::render::page::{self, Bg};
use ihn_core::render::pen;

/// Longest side of the picture of a page, and pages shown at once.
pub const SIDE: f64 = 1200.0;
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
    begin(app, host, asked.into(), vec![(page, 0)], Some(trial));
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
    begin(app, host, String::new(), vec![(id, 0)], None);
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
    begin(app, host, asked.trim().chars().take(2000).collect(), list, None);
}

fn begin(app: &mut App, host: &mut dyn Host, asked: String, list: Vec<(Id, usize)>, trial: Option<Trial>) {
    let since = host.now();
    let ids: Vec<Id> = list.iter().map(|p| p.0).collect();
    let Some(a) = app.st.agent.asking.as_mut() else { return };
    a.leaves = Some(Leaves { asked, pages: list, since, trial, ..Leaves::default() });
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
    let made = if writing && !late { Some(None) } else {
        pages::with_view(app, id, |g, view| {
            let ready = !matches!(view.bg, Bg::PdfPending | Bg::Image(None)) && view.items.images.iter().all(|i| i.img.is_some());
            if !ready && !late {
                return None;
            }
            // The one that goes with every question only gives the context.
            let side = if first { CONTEXT } else { SIDE };
            let scale = trial.as_ref().map_or(side / view.w.max(view.h), |t| t.3);
            let (pw, ph) = ((view.w * scale).floor().max(1.0), (view.h * scale).floor().max(1.0));
            let px = (pw as u32, ph as u32);
            let (c, paths) = (&mut g.cmds, &mut g.paths);
            let ink = c.processing(px.0, px.1);
            page::repaint(c, &mut g.tpl, paths, ink, px, view, scale);
            let (top, (sw, sh)) = trial.as_ref().map_or((0.0, (pw, ph)), |t| ((t.2 * scale).min(ph - 1.0), (t.4, t.5)));
            if let Some((ghosts, color, ..)) = &trial {
                c.ctx(ink, false);
                c.set_transform(scale, 0.0, 0.0, scale, 0.0, 0.0);
                for g in ghosts.iter().filter(|g| g.p.len() > 1) {
                    pen::draw(c, paths, &stroke(g, color, g.p.len()));
                }
            }
            // An element's canvas: the other kind cannot be read as a data URL. White: a JPEG has no transparency.
            let s = c.canvas();
            c.size(s, sw as u32, sh as u32);
            c.ctx(s, false);
            c.fill_style("#ffffff");
            c.fill_rect(0.0, 0.0, sw, sh);
            let seen = sh.min(ph - top);
            c.draw_image(Pic::Surf(ink), &[0.0, top, pw, seen, 0.0, 0.0, pw, seen]);
            if let Some((surf, (gw, gh), k, at)) = sheet {
                let (gw, gh) = (gw as f64, gh as f64);
                c.draw_image(Pic::Surf(surf), &[0.0, 0.0, gw, gh, at.0 * scale, at.1 * scale, gw / k * scale, gh / k * scale]);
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
