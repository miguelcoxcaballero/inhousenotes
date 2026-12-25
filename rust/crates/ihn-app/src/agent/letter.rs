//! Writing with their own letters: it gathers lines of their ink from the notebooks on this device, has the model that
//! they connected read them, cuts them into letters (`hand::own`) and has the model look for the letters that came out
//! wrong. Nothing of it is guessed: what is not clearly a letter of theirs stays out, and the drawn alphabet fills in.

use super::talk::{self, Provider};
use super::{show_state, T_STUDY};
use crate::abi::{ev, Io};
use crate::doc::session;
use crate::editor::{input, pages};
use crate::host::LsOp;
use crate::shell::fx::{self, fetch_flag, Fetch, Response, Src};
use crate::shell::{self, json::Json};
use crate::store::{self, Reply, Tx as StoreTx};
use crate::testapi::json_str;
use crate::{App, Host, Mod, Prop, Ui};
use ihn_core::doc::Doc;
use ihn_core::hand::{self, own};
use ihn_core::op::{Body, Tool};
use ihn_core::render::cmd::{Cap, Surf};

/// `{on, at: ms, hand: text of `Hand`}`
const LS: &str = "inhouse_agent_hand";
/// The first pressure of what the companion writes in a notebook: it does not learn from its own writing.
pub const NOT_THEIRS: f32 = 0.437_219;
const ROWS: usize = 14;
const SHEETS: usize = 6;
/// Lines from one notebook, and notebooks.
const FROM_ONE: usize = 28;
const NOTEBOOKS: usize = 30;
const COLUMNS: usize = 14;
/// Without most of these it does not look like their hand.
const COMMON: &str = "aeioursntldcmp";
const ENOUGH: usize = 10;

/// What it is doing to learn.
pub struct Study {
    docs: Vec<String>,
    lines: Vec<own::Line>,
    read: Vec<(own::Line, String)>,
    sheets: usize,
    sheet: usize,
    learner: Option<own::Learner>,
    hand: Option<own::Hand>,
    cells: Vec<(char, usize)>,
    req: u32,
    surf: Option<Surf>,
    /// It asked the model, and not the store or for a picture.
    asked: bool,
    /// The notebooks of this device are in `docs`.
    listed: bool,
}

#[derive(Default)]
pub struct State {
    pub study: Option<Box<Study>>,
    pub on: bool,
    /// What is stored was looked at.
    known: bool,
}

fn stored(host: &mut dyn Host) -> Option<(bool, f64, own::Hand)> {
    let j = host.ls(LsOp::Get, LS, None).and_then(|s| Json::parse(&s))?;
    Some((j.get("on").is_some_and(Json::truthy), j.get("at").and_then(Json::as_f64).unwrap_or(0.0), own::Hand::parse(j.text("hand"))?))
}

fn keep(host: &mut dyn Host, on: bool, at: f64, hand: &own::Hand) {
    host.ls(LsOp::Set, LS, Some(&format!("{{\"on\":{on},\"at\":{at:.0},\"hand\":{}}}", json_str(&hand.text()))));
}

/// Takes up their letters, if they want them, before anything is written.
#[inline(never)]
pub fn wear(app: &mut App, host: &mut dyn Host) {
    if std::mem::replace(&mut app.st.agent.letter.known, true) {
        return;
    }
    let hand = stored(host).filter(|s| s.0).map(|s| s.2);
    app.st.agent.letter.on = hand.is_some();
    hand::wear(hand);
}

pub fn show(app: &App, host: &mut dyn Host) {
    let l = &app.st.agent.letter;
    host.out().prop(Ui::AGENT_HAND_TOGGLE, "checked", Prop::Bool(l.on || l.study.is_some()));
}

pub fn doing(app: &App) -> Option<String> {
    let s = app.st.agent.letter.study.as_ref()?;
    // Reading takes most of the time, then cutting the lines.
    let part = match (&s.hand, &s.learner) {
        (Some(_), _) => 0.95,
        (_, Some(l)) => 0.65 + 0.3 * l.part(),
        _ if s.sheets > 0 => 0.65 * s.sheet as f64 / s.sheets as f64,
        _ => 0.0,
    };
    Some(format!("Learning your handwriting… {:.0} %", part * 100.0))
}

/// They want it to write as they do, or not any more.
#[inline(never)]
pub fn want(app: &mut App, host: &mut dyn Host, on: bool) {
    wear(app, host);
    if !on {
        stop(app, host);
        if let Some((true, at, hand)) = stored(host) {
            keep(host, false, at, &hand);
        }
        app.st.agent.letter.on = false;
        hand::wear(None);
        show(app, host);
        return show_state(app, host);
    }
    if app.st.agent.letter.on || app.st.agent.letter.study.is_some() || app.st.agent.link.is_none() {
        return;
    }
    // Learnt lately: the same.
    let now = host.time();
    if let Some((_, at, hand)) = stored(host).filter(|s| now - s.1 < 7.0 * 86_400_000.0) {
        keep(host, true, at, &hand);
        hand::wear(Some(hand));
        app.st.agent.letter.on = true;
        show(app, host);
        return;
    }
    let mut study = Study { docs: Vec::new(), lines: Vec::new(), read: Vec::new(), sheets: 0, sheet: 0, learner: None, hand: None, cells: Vec::new(), req: 0, surf: None, asked: false, listed: false };
    // The notebook that is open has the last word.
    if let Some(s) = session::get(app) {
        gather(&s.doc, &mut study.lines);
    }
    let mut t = StoreTx::new();
    t.docs_status_scan();
    study.req = app.req(Mod::Agent);
    store::tx(app, host, study.req, t);
    app.st.agent.letter.study = Some(Box::new(study));
    show(app, host);
    show_state(app, host);
}

/// The lines of text of a notebook, the last pages first.
fn gather(doc: &Doc, to: &mut Vec<own::Line>) {
    let from = to.len();
    for page in doc.order().iter().rev() {
        let ids = doc.page_items(*page);
        let strokes: Vec<&[f64]> = ids.iter().filter_map(|id| match &doc.items.get(id)?.body.v {
            Body::Stroke { tool: Tool::Pen, xy, p, .. } if xy.len() >= 2 && p.as_ref().and_then(|p| p.first()) != Some(&NOT_THEIRS) => Some(&xy[..]),
            _ => None,
        }).collect();
        // A word or two tell little; a sum is not text.
        to.extend(own::lines(&strokes).into_iter().filter(|l| { let b = l.bounds(); l.strokes.len() >= 5 || b[2] - b[0] > 5.0 * (b[3] - b[1]) }));
        if to.len() - from >= FROM_ONE {
            return to.truncate(from + FROM_ONE);
        }
    }
}

fn study(app: &mut App) -> Option<&mut Study> { app.st.agent.letter.study.as_deref_mut() }

/// The next step.
fn go(app: &mut App, host: &mut dyn Host) {
    let account = crate::auth::known_account(host);
    let req = app.req(Mod::Agent);
    let Some(s) = study(app) else { return };
    (s.req, s.asked) = (req, false);
    if s.learner.is_none() && s.hand.is_none() && s.sheets == 0 {
        // All the notebooks that this device has, until there is enough.
        if let Some(doc) = s.docs.pop().filter(|_| s.lines.len() < SHEETS * ROWS && !account.is_empty()) {
            let mut t = StoreTx::new();
            session::peek(&mut t, &doc);
            return store::tx(app, host, req, t);
        }
        s.lines.truncate(SHEETS * ROWS);
        s.sheets = s.lines.len().div_ceil(ROWS);
        if s.lines.len() < 4 {
            return fail(app, host, "Write a few more lines by hand first, so that there is something to learn from.");
        }
    }
    if s.learner.is_none() && s.hand.is_none() && s.sheet >= s.sheets {
        if s.read.len() < 4 {
            return fail(app, host, "Your handwriting could not be read well enough to learn it.");
        }
        s.learner = Some(own::Learner::new(std::mem::take(&mut s.read)));
    }
    if s.learner.is_some() {
        return app.sched.timer(host.out(), T_STUDY, 0.0);
    }
    draw(app, host);
    show_state(app, host);
}

/// A part of the learning, while the pen rests.
#[inline(never)]
pub fn step(app: &mut App, host: &mut dyn Host) {
    if input::contact(app).is_some() {
        return app.sched.timer(host.out(), T_STUDY, 300.0);
    }
    let Some(s) = study(app) else { return };
    let Some(l) = s.learner.as_mut() else { return };
    let (part, from) = ((l.part() * 30.0) as u32, host.now());
    let mut more = true;
    while more && host.now() - from < 9.0 {
        more = l.step();
    }
    if more {
        let on = (l.part() * 30.0) as u32 != part;
        app.sched.timer(host.out(), T_STUDY, 8.0);
        return if on { show_state(app, host) };
    }
    let hand = s.learner.take().map(|l| l.done().0);
    s.hand = hand;
    go(app, host);
}

/// The next picture for the model: lines to read, or letters to judge.
fn draw(app: &mut App, host: &mut dyn Host) {
    let Some(mut s) = app.st.agent.letter.study.take() else { return };
    let req = s.req;
    let surf = pages::with_gfx(app, |_, g| {
        let c = &mut g.cmds;
        let k = c.canvas();
        let mut begin = |w: f64, h: f64| {
            c.size(k, w as u32, h as u32);
            c.ctx(k, false);
            c.fill_style("#ffffff");
            c.fill_rect(0.0, 0.0, w, h);
            c.fill_style("#4a5a8a");
            c.stroke_style("#101018");
            c.line_cap(Cap::Round);
            c.text_baseline("middle");
        };
        const W: f64 = 1400.0;
        let ink = |c: &mut ihn_core::render::cmd::Cmds, s: &mut dyn Iterator<Item = (f64, f64)>| {
            c.begin_path();
            for (i, (x, y)) in s.enumerate() {
                if i == 0 { c.move_to(x, y); c.line_to(x + 0.01, y) } else { c.line_to(x, y) }
            }
            c.stroke();
        };
        if let Some(hand) = &s.hand {
            s.cells = hand.letters().flat_map(|(c, n)| (0..n).map(move |i| (c, i))).collect();
            let (w, h) = (W / COLUMNS as f64, 92.0);
            begin(W, s.cells.len().div_ceil(COLUMNS) as f64 * h);
            c.line_width(2.2);
            for (i, &(letter, form)) in s.cells.iter().enumerate() {
                let (x, y) = ((i % COLUMNS) as f64 * w, (i / COLUMNS) as f64 * h);
                c.font("13px sans-serif");
                c.fill_text(&(i + 1).to_string(), x + 4.0, y + 10.0);
                c.font("26px sans-serif");
                c.fill_text(&letter.to_string(), x + 8.0, y + 50.0);
                for s in hand.ink(letter, form) {
                    ink(c, &mut s.iter().map(|p| (x + 40.0 + p.0 * 25.0, y + 60.0 - p.1 * 25.0)));
                }
                c.fill_rect(x + w - 1.0, y, 1.0, h);
                c.fill_rect(x, y + h - 1.0, w, 1.0);
            }
        } else {
            let rows = &s.lines[s.sheet * ROWS..((s.sheet + 1) * ROWS).min(s.lines.len())];
            let h = 84.0;
            begin(W, rows.len() as f64 * h);
            c.line_width(2.2);
            for (i, l) in rows.iter().enumerate() {
                let (b, y) = (l.bounds(), i as f64 * h);
                let k = (66.0 / (b[3] - b[1]).max(1.0)).min((W - 70.0) / (b[2] - b[0]).max(1.0)).min(4.0);
                c.font("18px sans-serif");
                c.fill_text(&(i + 1).to_string(), 8.0, y + h / 2.0);
                for s in &l.strokes {
                    ink(c, &mut s.chunks_exact(2).map(|p| (54.0 + (p[0] - b[0]) * k, y + 8.0 + (p[1] - b[1]) * k)));
                }
                c.fill_rect(0.0, y + h - 1.0, W, 1.0);
            }
        }
        c.async_data_url(k, req, "image/jpeg", 0.85);
        k
    });
    s.surf = Some(surf);
    app.st.agent.letter.study = Some(s);
    pages::flush(app, host);
}

const READ: &str = "Each numbered row of the picture is one line of somebody's handwriting. Give the exact text of every row, character by character as it is written: their own capitals, accents, punctuation and mistakes, with a space between words. Give an empty string for a row with fractions, roots or other things that are not in one line, a drawing, crossed out words, or anything that you cannot read with certainty: a wrong text is worse than none. Answer only with JSON, with one string for each row in their order: {\"rows\":[\"…\",\"…\"]}";
const JUDGE: &str = "Every numbered cell of the picture has a printed character and, at its right, the same character cut out of somebody's handwriting. Find the cells where it was cut out badly: a part of it is missing, it has a piece of its neighbour, or a reader would take it for another character. A peculiar form that can be read is right. Answer only with JSON, with the numbers of the bad cells: {\"bad\":[3,17]}";

#[inline(never)]
pub fn io(app: &mut App, host: &mut dyn Host, io: &Io) -> bool {
    let account = crate::auth::known_account(host);
    let open = session::doc_id(app).to_string();
    let Some(s) = study(app).filter(|s| s.req == io.req) else { return false };
    if s.asked {
        answered(app, host, io);
        return true;
    }
    if let Some(surf) = s.surf.take() {
        let picture = std::str::from_utf8(io.data).ok().filter(|p| io.status == 0 && !p.is_empty()).map(String::from);
        pages::with_gfx(app, |_, g| g.cmds.drop_surf(surf));
        pages::flush(app, host);
        match picture {
            Some(p) => ask(app, host, &p),
            None => fail(app, host, "Your handwriting could not be read."),
        }
        return true;
    }
    let mut reply = Reply::new(io);
    if !reply.ok() {
        go(app, host);
        return true;
    }
    if !std::mem::replace(&mut s.listed, true) {
        let rows = reply.rows();
        let mut docs: Vec<(f64, String)> = Vec::new();
        for (key, value) in &rows {
            let mut handles = Vec::new();
            value.handles(&mut handles);
            handles.iter().for_each(|h| host.out().obj_release(*h));
            let doc = StoreTx::doc_of(&key.text()).to_string();
            if value.get("account").as_str() == Some(&account) && doc != open {
                let at = value.get("lastOpenedAt").as_f64().unwrap_or(0.0);
                let i = docs.iter().position(|d| d.0 > at).unwrap_or(docs.len());
                docs.insert(i, (at, doc));
            }
        }
        docs.drain(..docs.len().saturating_sub(NOTEBOOKS));
        if let Some(s) = study(app) {
            s.docs = docs.into_iter().map(|d| d.1).collect();
        }
        go(app, host);
        return true;
    }
    if let Some(doc) = session::peeked(&mut reply, &account) {
        gather(&doc, &mut s.lines);
    }
    go(app, host);
    true
}

fn ask(app: &mut App, host: &mut dyn Host, picture: &str) {
    let req = app.req(Mod::Agent);
    let Some(l) = &app.st.agent.link else { return stop(app, host) };
    let Some(s) = app.st.agent.letter.study.as_deref_mut() else { return };
    (s.req, s.asked) = (req, true);
    let body = talk::sheet(l.provider, &l.model, if s.hand.is_some() { JUDGE } else { READ }, picture);
    let headers = l.provider.headers(&l.key);
    fx::fetch(host.out(), req, &Fetch { method: "POST", url: l.provider.chat_url(), headers: &headers, flags: fetch_flag::OMIT_CREDENTIALS | fetch_flag::NO_STORE, deadline_ms: 120_000.0, idle_ms: 0.0, body: Src::Bytes(body.as_bytes()) });
}

fn answered(app: &mut App, host: &mut dyn Host, io: &Io) {
    let provider = app.st.agent.link.as_ref().map_or(Provider::OpenRouter, |l| l.provider);
    let json = if io.status > 0 { Json::parse(Response::parse(io.data).text()) } else { None }.unwrap_or(Json::Null);
    let good = (200..300).contains(&io.status) && json.get("error").is_none();
    let said = if good { talk::sheet_answer(provider, &json) } else { None };
    let Some(s) = study(app) else { return };
    if let Some(mut hand) = s.hand.take() {
        // Without its judgement they are as good as the learning made them.
        let mut bad: Vec<usize> = said.as_ref().and_then(|j| j.get("bad")).map(Json::items).unwrap_or_default().iter().filter_map(Json::as_f64).map(|n| n as usize).collect();
        ihn_core::sort::ord(&mut bad);
        bad.dedup();
        // If most are said to be bad, it did not understand.
        if bad.len() * 2 < s.cells.len() {
            for (c, form) in bad.iter().rev().filter_map(|n| s.cells.get(n.checked_sub(1)?)) {
                hand.drop(*c, *form);
            }
        }
        return learnt(app, host, hand);
    }
    if !good && matches!(io.status, 401..=404) {
        let why = talk::failure(io.status, &json);
        return fail(app, host, &why);
    }
    if let Some(j) = &said {
        let from = s.sheet * ROWS;
        for (i, t) in j.get("rows").map(Json::items).unwrap_or_default().iter().enumerate().take(ROWS) {
            let text = t.as_str().unwrap_or("").trim();
            if let Some(l) = s.lines.get(from + i).filter(|_| text.chars().filter(|c| c.is_alphabetic()).count() >= 3 && !text.contains(['\\', '$', '\n'])) {
                s.read.push((l.clone(), text.chars().take(120).collect()));
            }
        }
    }
    s.sheet += 1;
    go(app, host);
}

fn learnt(app: &mut App, host: &mut dyn Host, hand: own::Hand) {
    app.st.agent.letter.study = None;
    if COMMON.chars().filter(|c| hand.has(*c)).count() < ENOUGH {
        return fail(app, host, "There is not enough of your handwriting yet to write like you. Write some more lines and try again.");
    }
    let now = host.time();
    keep(host, true, now, &hand);
    hand::wear(Some(hand));
    app.st.agent.letter.on = true;
    shell::toast(app, host, "From now on the AI writes like you.");
    show(app, host);
    show_state(app, host);
}

fn fail(app: &mut App, host: &mut dyn Host, why: &str) {
    stop(app, host);
    shell::toast(app, host, why);
    show(app, host);
    show_state(app, host);
}

/// Leaves off learning.
pub fn stop(app: &mut App, host: &mut dyn Host) {
    app.sched.clear(host.out(), T_STUDY);
    let Some(s) = app.st.agent.letter.study.take() else { return };
    if s.asked {
        fx::fetch_abort(host.out(), s.req);
    }
    if let Some(surf) = s.surf {
        pages::with_gfx(app, |_, g| g.cmds.drop_surf(surf));
        pages::flush(app, host);
    }
}

/// The connection to the model goes, and with it all that was learnt.
pub fn forget(app: &mut App, host: &mut dyn Host) {
    stop(app, host);
    host.ls(LsOp::Remove, LS, None);
    app.st.agent.letter = State::default();
    hand::wear(None);
}

/// The switch.
pub fn toggled(app: &mut App, host: &mut dyn Host, flags: u32) { want(app, host, flags & ev::CHECKED != 0) }
