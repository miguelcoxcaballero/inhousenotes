//! Three dots of ink after their last words while an answer is on its way: one, two, three, and again. While they take
//! notes, which need no answer, they come only once it is sure that something will be written.

use super::{ink, T_DOTS};
use crate::doc::session;
use crate::{App, Host, Node};
use ihn_core::id::Id;
use ihn_core::jsfmt::num;

const STEP: f64 = 330.0;

#[derive(Default)]
pub struct State {
    nodes: Vec<Node>,
    page: Id,
    /// Steps since they began: a dot each, one with all of them, one with none.
    step: u32,
    seed: u32,
}

/// Questions about new writing without an answer after which it is taken for notes.
const NOTES: u8 = 2;

/// Whether an answer is on its way, as far as one can tell: the model has said so, or they wrote and wait.
fn due(app: &App) -> Option<Id> {
    let st = &app.st.agent;
    let a = st.asking.as_ref().filter(|a| a.check.is_none() && a.shown == 0)?;
    a.will.unwrap_or(if a.ask.tapped { !st.spoken } else { st.notes < NOTES }).then_some(a.page)
}

/// Somewhere between -1 and 1, another for each `i`.
fn some(seed: u32, i: u32) -> f64 {
    let mut x = seed.wrapping_add(i.wrapping_mul(0x9e37_79b9)) | 1;
    for (a, b) in [(16, 0x85eb_ca6bu32), (13, 0xc2b2_ae35), (16, 1)] {
        x = (x ^ (x >> a)).wrapping_mul(b);
    }
    (x % 2001) as f64 / 1000.0 - 1.0
}

/// Puts them there or takes them away.
pub fn refresh(app: &mut App, host: &mut dyn Host) {
    let due = due(app);
    let there = !app.st.agent.dots.nodes.is_empty();
    if due.is_some() == there && (!there || due == Some(app.st.agent.dots.page)) {
        return;
    }
    let out = host.out();
    for n in app.st.agent.dots.nodes.drain(..) {
        out.remove(n);
        out.release(n);
    }
    let Some(page) = due else { return };
    let Some((w, wrapper)) = app.st.editor_pages.rows.iter().find(|r| r.id == page && r.active.is_some()).map(|r| (r.w, r.wrapper)) else { return };
    let Some(s) = session::get(app) else { return };
    let size = ink::letter(&s.doc, page);
    let next = ink::next(&s.doc, page, w, size);
    let (rest, below) = match (&next[..], app.st.agent.fresh) {
        ([rest, below], _) => (*rest, *below),
        // Too tall for a line of writing: beside all that is new.
        (_, Some((p, b, _))) if p == page => ([b[2], b[1], w, b[3]], [b[0], b[3], w, b[3] + 60.0]),
        _ => return,
    };
    // After the last word, or at the beginning of the next line when there is no room.
    let (x, y) = if rest[0] + size * 4.5 < w { (rest[0] + size * 0.9, rest[3] - 3.0) } else { (below[0] + 12.0, below[1] + size * 1.8) };
    let (color, width) = super::pen(app);
    let (color, large) = (ink::tone(&color).css(), (width * 1.35).clamp(2.2, 4.2));
    let mut seed = [0u8; 4];
    host.random(&mut seed);
    app.st.agent.dots = State { nodes: Vec::new(), page, step: 0, seed: u32::from_le_bytes(seed) };
    let mut at = x;
    for i in 0..3 {
        let r = |k: u32| some(u32::from_le_bytes(seed), i * 7 + k);
        let (dw, dh) = (large * (1.0 + 0.16 * r(1)), large * (1.0 + 0.16 * r(2)));
        let html = format!(
            "<i class=\"agent-dot\" aria-hidden=\"true\" style=\"left: {}px; top: {}px; width: {}px; height: {}px; background: {color};\"></i>",
            num(at), num(y - dh + size * 0.16 * r(3)), num(dw), num(dh)
        );
        let n = host.out().insert_html(wrapper, Node::NONE, &html);
        app.st.agent.dots.nodes.push(n);
        at += size * (0.72 + 0.17 * r(4));
    }
    step(app, host);
}

pub fn step(app: &mut App, host: &mut dyn Host) {
    let d = &mut app.st.agent.dots;
    if d.nodes.is_empty() {
        return;
    }
    let n = d.step % 5;
    d.step += 1;
    let seed = d.seed.wrapping_add(d.step / 5 * 131);
    let out = host.out();
    for (i, node) in d.nodes.iter().enumerate() {
        out.class(*node, "on", n < 4 && i as u32 <= n);
        if n == 4 {
            // Written anew, none stands where it stood.
            out.style(*node, "margin-top", Some(&format!("{}px", num(some(seed, i as u32) * 0.9))));
            out.style(*node, "margin-left", Some(&format!("{}px", num(some(seed, i as u32 + 9) * 0.9))));
        }
    }
    // A hand does not keep time either.
    let wait = STEP * (1.0 + 0.18 * some(seed, d.step));
    app.sched.timer(host.out(), T_DOTS, wait);
}

pub fn count(app: &App) -> usize { app.st.agent.dots.nodes.len() }
