//! What they ask for with words and the app does: a part of the page is selected and shown, moved, made larger,
//! coloured or erased, the pages go by. Plain orders come from `words` and need no model; what has to be found on the
//! page, or understood, comes as an answer of the model. Every change is a step of the history.

use super::draft::{self, Wait};
use super::talk::Reply;
use super::words::{Deed, Deeds, COLORS};
use super::{beside, Asking};
use crate::doc::session;
use crate::editor::selection::{self, Act};
use crate::editor::{history, input, pages, view, viewport};
use crate::host::Metric;
use crate::{shell, App, Host, Mod, Prop, Ui};
use ihn_core::doc::Doc;
use ihn_core::id::Id;
use ihn_core::op::{Body, Color};

/// How long the view takes to get to its new place, in milliseconds.
const GLIDE: f64 = 260.0;
/// "Once more" is about something done less than this ago.
const LATELY: f64 = 60_000.0;

/// The view on its way: that of the file beside the notebook or that of the notebook.
struct Glide {
    file: bool,
    from: (f64, f64),
    to: (f64, f64),
    since: f64,
}

#[derive(Default)]
pub struct State {
    glide: Option<Glide>,
    /// The last order and when, for "once more", and whether it was about the file.
    last: Option<(Deed, f64)>,
    file: bool,
    /// What was selected last: undoing a change leaves it selected.
    held: Option<(Id, Vec<Id>)>,
    /// To select as soon as its page is there, and how many times that was tried.
    due: Option<(Id, Vec<Id>, u32)>,
}

// ---- what is on the page ----------------------------------------------------------------------------------------

/// The box of a stroke or a picture, and the thing.
type Thing = (Id, [f64; 4]);

fn things(doc: &Doc, page: Id) -> Vec<Thing> { doc.draw_list(page).iter().filter(|r| doc.live(r.id).is_some_and(|i| !matches!(i.body.v, Body::Dropped))).map(|r| (r.id, r.bounds)).collect() }

fn join(a: [f64; 4], b: [f64; 4]) -> [f64; 4] { [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])] }

/// Puts together what is beside each other with less than `gap` between: words, or whole lines. The places in `all`.
fn together(all: &[Thing], gap: f64) -> Vec<(Vec<usize>, [f64; 4])> {
    let mut out: Vec<(Vec<usize>, [f64; 4])> = Vec::new();
    for (i, (_, b)) in all.iter().enumerate() {
        let (mut own, mut area) = (vec![i], *b);
        // It may join groups that were apart until now.
        loop {
            let at = out.iter().position(|(_, o)| {
                let both = (area[3].min(o[3]) - area[1].max(o[1])).max(0.0);
                let low = (area[3] - area[1]).min(o[3] - o[1]).max(1.0);
                let apart = (area[0].max(o[0]) - area[2].min(o[2])).max(0.0);
                let high = (area[1].max(o[1]) - area[3].min(o[3])).max(0.0);
                // A dot or an accent stands over its letter.
                apart <= gap && both >= low * 0.45 || apart <= 1.0 && high <= gap.min(5.0) && low < 6.0
            });
            let Some(at) = at else { break };
            let (more, o) = out.swap_remove(at);
            own.extend(more);
            area = join(area, o);
        }
        out.push((own, area));
    }
    out
}

/// The lines of what is on the page, from the top, for the model: it takes a place from here rather than guess it.
pub fn lines(doc: &Doc, page: Id, size: f64) -> Vec<[f64; 4]> {
    let mut all: Vec<[f64; 4]> = together(&things(doc, page), size * 3.5).into_iter().map(|g| g.1).collect();
    ihn_core::sort::by(&mut all, |a, b| a[1].total_cmp(&b[1]));
    all.truncate(70);
    all
}

/// The part of `b` inside `r`.
fn part(b: [f64; 4], r: [f64; 4]) -> f64 {
    let b = [b[0] - 1.0, b[1] - 1.0, b[2] + 1.0, b[3] + 1.0];
    let side = |lo: f64, hi: f64, from: f64, to: f64| ((hi.min(to) - lo.max(from)).max(0.0)) / (hi - lo);
    side(b[0], b[2], r[0], r[2]) * side(b[1], b[3], r[1], r[3])
}

/// What the model means with `rects`: whole words, never half a letter; of a drawing the strokes that are inside. When
/// it missed, the nearest thing.
pub fn inside(doc: &Doc, page: Id, rects: &[[f64; 4]], size: f64) -> Vec<Id> {
    let all = things(doc, page);
    let words = together(&all, size * 0.75);
    let of = |b: [f64; 4]| rects.iter().map(|r| part(b, *r)).fold(0.0, f64::max);
    let mut out: Vec<usize> = Vec::new();
    for (own, area) in &words {
        if of(*area) >= 0.5 {
            out.extend(own);
        } else if area[3] - area[1] > size * 4.5 {
            out.extend(own.iter().filter(|&&i| of(all[i].1) >= 0.6));
        }
    }
    if out.is_empty() {
        let middle = |b: &[f64; 4]| ((b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0);
        for r in rects {
            let c = middle(r);
            let far = |b: &[f64; 4]| ihn_core::jsmath::hypot((b[0] - c.0).max(c.0 - b[2]).max(0.0), (b[1] - c.1).max(c.1 - b[3]).max(0.0));
            if let Some((own, _)) = words.iter().filter(|w| far(&w.1) < size * 4.0).min_by(|a, b| far(&a.1).total_cmp(&far(&b.1))) {
                out.extend(own);
            }
        }
    }
    let mut ids: Vec<Id> = Vec::new();
    for i in out {
        if !ids.contains(&all[i].0) {
            ids.push(all[i].0);
        }
    }
    ids
}

// ---- the selection ----------------------------------------------------------------------------------------------

/// Shows `items` as selected, and the place where they are.
fn select(app: &mut App, host: &mut dyn Host, page: Id, items: Vec<Id>, tries: u32) {
    if pages::active(app, page).is_none() {
        if tries < 25 {
            app.st.agent.deeds.due = Some((page, items, tries + 1));
            app.sched.timer(host.out(), super::T_DUE, 120.0);
        }
        return;
    }
    selection::call(app, host, page, &items);
    app.st.agent.deeds.held = Some((page, items));
    reveal(app, host);
}

pub fn due(app: &mut App, host: &mut dyn Host) {
    if let Some((page, items, tries)) = app.st.agent.deeds.due.take() {
        select(app, host, page, items, tries);
    }
}

/// Brings the selection into view when it is not.
fn reveal(app: &mut App, host: &mut dyn Host) {
    let Some((page, b)) = selection::shown(app) else { return };
    let Some((w, h)) = app.st.editor_pages.rows.iter().find(|r| r.id == page).map(|r| (r.w, r.h)) else { return };
    let Some(r) = pages::page_rect(app, host, page).filter(|r| r.w > 0.0) else { return };
    let v = viewport::rect(app, host);
    let (x, y) = (|p: f64| r.x + p / w * r.w, |p: f64| r.y + p / h * r.h);
    let off = |lo: f64, hi: f64, from: f64, to: f64| if hi - lo > to - from || lo < from { lo - from } else if hi > to { hi - to } else { 0.0 };
    let (dx, dy) = (off(x(b[0]) - 12.0, x(b[2]) + 12.0, v.x, v.right()), off(y(b[1]) - 60.0, y(b[3]) + 30.0, v.y, v.bottom()));
    if dx != 0.0 || dy != 0.0 {
        let to = viewport::step(app, host, dx, dy);
        glide(app, host, false, to);
    }
}

/// Does `acts` to the selection. Whether there was one.
fn act(app: &mut App, host: &mut dyn Host, acts: &[Act]) -> bool {
    let done = selection::act(app, host, acts);
    if done && !acts.contains(&Act::Delete) {
        app.st.agent.deeds.held = Some((app.st.editor_selection.page, selection::selected(app)));
        reveal(app, host);
    }
    done
}

/// There is something selected that words are about.
pub fn selected(app: &App) -> bool { selection::shown(app).is_some() }

/// One step back or forward; what it changed stays selected if it is still there.
fn undo(app: &mut App, host: &mut dyn Host, back: bool) {
    let held = selected(app).then(|| (app.st.editor_selection.page, selection::selected(app))).or(app.st.agent.deeds.held.clone());
    if back { history::undo(app, host) } else { history::redo(app, host) }
    let Some((page, ids)) = held else { return };
    let live: Vec<Id> = session::get(app).map_or(Vec::new(), |s| ids.iter().copied().filter(|&i| s.doc.live(i).is_some_and(|x| x.page.v == page)).collect());
    if !live.is_empty() && pages::active(app, page).is_some() {
        selection::call(app, host, page, &live);
    }
}

// ---- the view ---------------------------------------------------------------------------------------------------

fn glide(app: &mut App, host: &mut dyn Host, file: bool, to: (f64, f64)) {
    let from = if file { beside::place(host) } else { (app.st.editor_viewport.pan_x, app.st.editor_viewport.pan_y) };
    app.st.agent.deeds.glide = Some(Glide { file, from, to, since: f64::NAN });
    app.sched.frame(host.out(), Mod::Agent);
}

/// A hand on the page or on the file: it goes where the hand says.
pub fn stop(app: &mut App) { app.st.agent.deeds.glide = None; }

pub fn frame(app: &mut App, host: &mut dyn Host, t: f64) {
    let Some(g) = app.st.agent.deeds.glide.as_mut() else { return };
    if g.since.is_nan() {
        g.since = t;
    }
    let k = ((t - g.since) / GLIDE).clamp(0.0, 1.0);
    let k = 1.0 - (1.0 - k) * (1.0 - k) * (1.0 - k);
    let at = (g.from.0 + (g.to.0 - g.from.0) * k, g.from.1 + (g.to.1 - g.from.1) * k);
    let (file, ends) = (g.file, k >= 1.0);
    if ends {
        app.st.agent.deeds.glide = None;
    }
    if file {
        host.out().prop(Ui::BESIDE_PAGES, "scrollLeft", Prop::Num(at.0));
        host.out().prop(Ui::BESIDE_PAGES, "scrollTop", Prop::Num(at.1));
        if ends {
            beside::show(app, host);
        }
    } else {
        viewport::pan_to(app, host, at.0, at.1);
    }
    if !ends {
        app.sched.frame(host.out(), Mod::Agent);
    }
}

fn scroll(app: &mut App, host: &mut dyn Host, file: bool, x: f64, y: f64) {
    // From where it is going, when it is on its way.
    let ahead = app.st.agent.deeds.glide.take().filter(|g| g.file == file).map(|g| g.to);
    if file {
        let at = ahead.unwrap_or_else(|| beside::place(host));
        let size = (host.metric(Ui::BESIDE_PAGES, Metric::ClientWidth), host.metric(Ui::BESIDE_PAGES, Metric::ClientHeight));
        let most = ((host.metric(Ui::BESIDE_PAGES, Metric::ScrollWidth) - size.0).max(0.0), (host.metric(Ui::BESIDE_PAGES, Metric::ScrollHeight) - size.1).max(0.0));
        return glide(app, host, true, ((at.0 + x * size.0).clamp(0.0, most.0), (at.1 + y * size.1).clamp(0.0, most.1)));
    }
    let r = viewport::rect(app, host);
    let vp = &app.st.editor_viewport;
    let more = ahead.map_or((0.0, 0.0), |a| (vp.pan_x - a.0, vp.pan_y - a.1));
    let to = viewport::step(app, host, more.0 + x * r.w, more.1 + y * r.h);
    glide(app, host, false, to);
}

/// The page `n` from the first, 0 being the last one, or `by` pages from the one that they see.
fn turn(app: &mut App, host: &mut dyn Host, file: bool, n: Option<u32>, by: i32) {
    let (now, count) = if file { (beside::current(app, host) as i32, beside::count(app) as i32) } else { (pages::active_index(app).unwrap_or(0) as i32 + 1, app.st.editor_pages.rows.len() as i32) };
    if count == 0 {
        return;
    }
    let to = n.map_or(now + by, |n| if n == 0 { count } else { n as i32 }).clamp(1, count) as usize - 1;
    let to = if file { beside::top(app, host, to) } else { viewport::page_view(app, host, to) };
    glide(app, host, file, to);
}

// ---- orders -----------------------------------------------------------------------------------------------------

/// Does what `words::deeds` understood. `false`: there is nothing here to do it to, so the model hears it.
#[inline(never)]
pub fn obey(app: &mut App, host: &mut dyn Host, d: Deeds) -> bool {
    let now = host.now();
    let open = beside::count(app) > 0;
    if d.file == Some(true) && !open {
        return false;
    }
    let last = app.st.agent.deeds.last.filter(|l| now - l.1 < LATELY);
    if let Some(f) = d.file {
        app.st.agent.deeds.file = f;
    } else if last.is_none() {
        app.st.agent.deeds.file = false;
    }
    let file = app.st.agent.deeds.file && open;
    let mut acts = Vec::new();
    for mut one in d.list {
        if one == Deed::Again {
            let Some((l, _)) = last else { return false };
            one = l;
        }
        let on = selected(app);
        let kept = one;
        match one {
            Deed::Move(..) | Deed::Scale(_) | Deed::Turn(_) | Deed::Color(_) | Deed::Copy | Deed::Delete | Deed::Release if !on => return false,
            Deed::Move(x, y) => acts.push(Act::Move(x, y)),
            Deed::Scale(k) => acts.push(Act::Scale(k)),
            Deed::Turn(a) => acts.push(Act::Turn(a)),
            Deed::Color(c) => acts.push(Act::Color(Color::parse(c))),
            Deed::Copy => acts.push(Act::Copy),
            Deed::Thick(k) if on => acts.push(Act::Thick(k)),
            Deed::Thick(k) => {
                let w = (app.st.editor_input.width * k).clamp(0.6, 40.0);
                input::set_tool(app, host, Some(app.st.editor_input.tool), None, Some(w));
            }
            Deed::Delete => {
                app.st.agent.deeds.held = Some((app.st.editor_selection.page, selection::selected(app)));
                selection::delete(app, host);
            }
            Deed::Release => selection::clear(app, host),
            Deed::Undo => undo(app, host, true),
            Deed::Redo => undo(app, host, false),
            Deed::Scroll(x, y) => scroll(app, host, file, x, y),
            Deed::Step(n) => turn(app, host, file, None, n),
            Deed::Page(n) => turn(app, host, file, Some(n), 0),
            Deed::Zoom(k) if file => beside::zoom_by(app, host, k),
            Deed::Zoom(k) => {
                let zoom = app.st.editor_viewport.zoom * k;
                viewport::refit(app, host, zoom, false);
            }
            Deed::Tool(t) => tool(app, host, t),
            Deed::Pen(c) => input::set_tool(app, host, Some(app.st.editor_input.tool), Some(c), None),
            Deed::Again => {}
        }
        app.st.agent.deeds.last = Some((kept, now));
    }
    if !acts.is_empty() {
        act(app, host, &acts);
    }
    if matches!(app.st.agent.wait, Some(Wait::Edit(_))) {
        draft::drop(app, host);
    }
    true
}

fn tool(app: &mut App, host: &mut dyn Host, name: &str) {
    let t = match name {
        "highlighter" => Some(input::Tool::Highlighter),
        "lasso" => Some(input::Tool::Lasso),
        "eraser" => None,
        _ => Some(input::Tool::Pen),
    };
    input::set_tool(app, host, t, None, None);
}

/// The colour of the pen nearest to `c`: the toolbar has its own.
fn pen_color(c: &Color) -> &'static str {
    let Color::Hex(c) = *c else { return COLORS[0].1 };
    let far = |h: &str| {
        let Color::Hex(o) = Color::parse(h) else { return u32::MAX };
        [16, 8, 0].iter().map(|s| (c >> s & 0xff).abs_diff(o >> s & 0xff).pow(2)).sum()
    };
    COLORS.iter().min_by_key(|k| far(k.1)).map_or(COLORS[0].1, |k| k.1)
}

/// The model says what to select, what to do to it, or where to go. Only when they asked with words. What it did, for
/// the conversation.
#[inline(never)]
pub fn follow(app: &mut App, host: &mut dyn Host, a: &Asking, r: &Reply) -> String {
    let mut told = String::new();
    if view::read_only(app) || r.select.is_empty() && r.acts.is_empty() && r.go.is_none() && r.pen.is_none() {
        return told;
    }
    let (page, other, corner, scale) = super::target(app, a, r.page);
    let to = |x: f64, y: f64| (corner.0 + x / scale, corner.1 + y / scale);
    if !r.select.is_empty() {
        let rects: Vec<[f64; 4]> = r.select.iter().map(|b| { let (p, q) = (to(b[0], b[1]), to(b[2], b[3])); [p.0, p.1, q.0, q.1] }).collect();
        let items = session::get(app).map_or(Vec::new(), |s| inside(&s.doc, page, &rects, super::ink::letter(&s.doc, page)));
        if items.is_empty() {
            shell::toast(app, host, "I could not find that on the page.");
            return " (looked for a part to select and found nothing there)".into();
        }
        if let Some(i) = other {
            viewport::go_to_page(app, host, i);
        }
        select(app, host, page, items, 0);
        told += &format!(" (selected {} on page {})", r.select.iter().map(|b| format!("[{:.0}, {:.0}, {:.0}, {:.0}]", b[0], b[1], b[2], b[3])).collect::<Vec<_>>().join(" "), other.map_or(a.ask.page, |i| i + 1));
    }
    let mut acts: Vec<Act> = r.acts.iter().map(|act| match act.clone() {
        Act::Move(x, y) => Act::Move(x / scale, y / scale),
        Act::To(x, y) => { let p = to(x, y); Act::To(p.0, p.1) }
        other => other,
    }).collect();
    if let Some(id) = r.onto.and_then(|n| app.st.editor_pages.rows.get((n as usize).wrapping_sub(1))).map(|p| p.id) {
        acts.push(Act::Page(id));
    }
    if !acts.is_empty() {
        if acts.contains(&Act::Delete) && !r.select.is_empty() {
            // They have not seen yet what it took for that: they decide.
            let question = if r.confirm.is_empty() { "Delete it?" } else { &r.confirm };
            draft::ask(app, host, question, Wait::Edit(acts));
            told += " (asked whether to delete it)";
        } else if app.st.agent.deeds.due.is_none() && act(app, host, &acts) {
            told += " (did it)";
        }
    }
    if let Some(n) = r.go {
        turn(app, host, false, Some(n), 0);
        told += &format!(" (went to page {n})");
    }
    if let Some((t, c)) = &r.pen {
        if !t.is_empty() {
            tool(app, host, t);
        }
        if let Some(c) = c {
            let t = app.st.editor_input.tool;
            let t = if matches!(t, input::Tool::Highlighter) { t } else { input::Tool::Pen };
            input::set_tool(app, host, Some(t), Some(pen_color(c)), None);
        }
        told += " (changed the pen)";
    }
    told
}

/// They said yes.
pub fn confirmed(app: &mut App, host: &mut dyn Host, acts: &[Act]) { act(app, host, acts); }

#[cfg(test)]
mod tests {
    use super::*;
    use ihn_core::doc::{Author, Tx};
    use ihn_core::id::{ActorId, IdGen};
    use ihn_core::op::Tool;

    fn page(strokes: &[&[f64]]) -> (Doc, Id, Vec<Id>) {
        let mut doc = Doc::default();
        let mut author = Author::new(IdGen::new(ActorId::tab(0x1000_0000, 0), 0), 0);
        let mut tx = Tx::new(&doc, &mut author, 1_793_354_400_000);
        let page = tx.page_new(None, ihn_core::op::Template::Default, (794, 1123), ihn_core::op::Background::Template);
        let ids = strokes.iter().map(|xy| tx.add_stroke(page, Body::Stroke { tool: Tool::Pen, color: Color::Hex(0), width: 2.0, xy: xy.to_vec(), p: None })).collect();
        let batch = tx.commit();
        doc.apply(&batch);
        (doc, page, ids)
    }

    #[test]
    fn a_circle_goes_round_the_ink_that_was_meant() {
        // A sign between two numbers, and a long line under them all.
        let (doc, page, _) = page(&[&[100.0, 100.0, 108.0, 116.0], &[120.0, 108.0, 130.0, 108.0], &[125.0, 103.0, 125.0, 113.0], &[142.0, 100.0, 150.0, 116.0], &[80.0, 124.0, 400.0, 124.0]]);
        let paper = |doc| super::super::ink::Paper { doc, w: 794.0, h: 1123.0, size: 9.0, pen: 2.0, seed: 5, draft: false, exact: false, from: 0, base: 0, kept: Default::default(), seen: None, map: None };
        let round = |r: [f64; 4]| {
            let g = super::super::ink::compose(&paper(Some((&doc, page))), &[super::super::talk::Item::Around(r, Some(0xe81010))]).0;
            assert_eq!(g[0].color.as_ref().map(|c| c.0.clone()), Some(Color::Hex(0xe81010)));
            ihn_core::geom::bounds(&g[0].xy)
        };
        // Also when the box is a little off.
        for r in [[119.0, 102.0, 131.0, 114.0], [122.0, 105.0, 136.0, 118.0], [133.0, 104.0, 139.0, 112.0]] {
            let b = round(r);
            assert!(b[0] > 108.0 && b[0] < 121.0 && b[2] > 129.0 && b[2] < 143.0 && b[1] < 105.0 && b[3] > 111.0 && b[3] < 124.0, "{r:?}: {b:?}");
        }
        // Where there is nothing it goes where it was told.
        let b = round([500.0, 500.0, 540.0, 520.0]);
        assert!(b[0] > 480.0 && b[2] < 560.0 && b[1] > 480.0 && b[3] < 540.0, "{b:?}");
    }

    #[test]
    fn whole_words_and_lines_are_taken() {
        // Two words on a line, one below; the second word has a dot over it.
        let (doc, p, ids) = page(&[&[100.0, 100.0, 108.0, 112.0], &[112.0, 101.0, 118.0, 112.0], &[140.0, 100.0, 150.0, 112.0], &[145.0, 95.0, 146.0, 96.0], &[100.0, 140.0, 130.0, 152.0]]);
        assert_eq!(lines(&doc, p, 9.0).len(), 2);
        // A box that is a little off still takes the word, whole.
        let mut first = inside(&doc, p, &[[98.0, 97.0, 115.0, 118.0]], 9.0);
        first.sort_unstable();
        assert_eq!(first, ids[..2]);
        let mut second = inside(&doc, p, &[[135.0, 96.0, 156.0, 116.0]], 9.0);
        second.sort_unstable();
        assert_eq!(second, ids[2..4]);
        assert_eq!(inside(&doc, p, &[[90.0, 90.0, 180.0, 160.0]], 9.0).len(), 5);
        // Beside it: the nearest one. Far from everything: nothing.
        assert_eq!(inside(&doc, p, &[[100.0, 156.0, 130.0, 166.0]], 9.0), [ids[4]]);
        assert!(inside(&doc, p, &[[500.0, 700.0, 600.0, 760.0]], 9.0).is_empty());
    }
}
