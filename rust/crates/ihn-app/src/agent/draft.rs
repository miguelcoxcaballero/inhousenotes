//! The only way of the companion into the document: a draft in its light ink, a question in the panel, and pen strokes
//! after their "yes". Also what it asks when a notebook opens and what goes on every new page, both from what they
//! told it to remember ([`super::rules`]).

use super::ink::{self, Ghost};
use super::rules::{self, Rule, Stamp};
use super::talk::{Fit, Item};
use super::words::Order;
use super::{beside, clear, look, How, open_panel, page_shown, past, pen, shift, show_state, stop_asking, write};
use crate::abi::mode;
use crate::doc::session;
use crate::editor::{history, pages, view};
use crate::home::cards::esc;
use crate::panels::timeline;
use crate::{shell, App, Host, Node, Ui};
use ihn_core::id::Id;
use ihn_core::op::{Background, Body, Color, Tool};

/// What the panel asks.
pub enum Wait {
    /// Whether the draft goes into the document. `every`: also on every new page, with these texts at their places.
    Draft { every: bool, size: f64, texts: Vec<(String, f64, f64, Option<Fit>)> },
    /// Whether to do what they always want.
    Greet(String),
    /// Whether to do this to what is selected.
    Edit(Vec<crate::editor::selection::Act>),
}

fn account(app: &App) -> String { session::get(app).map_or(String::new(), |s| s.account.clone()) }

pub fn today(host: &mut dyn Host) -> (i64, i64, i64) {
    let now = host.time();
    timeline::ymd(host, now)
}

/// The paper of a page: its template, or the PDF or the picture behind it.
fn paper(app: &App, page: Id) -> String {
    let Some(p) = session::get(app).and_then(|s| s.doc.pages.get(&page)) else { return String::new() };
    match &p.background.v {
        Background::Template => format!("{:?}", p.template.v),
        Background::Pdf { asset, .. } | Background::Custom { asset } => asset.iter().take(16).map(|b| format!("{b:02x}")).collect(),
    }
}

// ---- the question -----------------------------------------------------------------------------------------------

fn wait(app: &mut App, host: &mut dyn Host, question: &str, wait: Wait) {
    app.st.agent.wait = Some(wait);
    app.st.agent.offered = false;
    host.out().text(Ui::AGENT_ASK_TEXT, question);
    show_state(app, host);
}

pub fn ask(app: &mut App, host: &mut dyn Host, question: &str, about: Wait) { wait(app, host, question, about) }

pub fn drafting(app: &App) -> bool { matches!(app.st.agent.wait, Some(Wait::Draft { .. })) }

/// They have decided: what the model still thinks of its draft does not matter.
fn stop_check(app: &mut App, host: &mut dyn Host) {
    if app.st.agent.asking.as_ref().is_some_and(|a| a.check.is_some()) {
        stop_asking(app, host);
    }
}

/// Nothing is asked any more; a draft goes with its question.
pub fn drop(app: &mut App, host: &mut dyn Host) {
    stop_check(app, host);
    let draft = drafting(app);
    app.st.agent.wait = None;
    if draft { clear(app, host) } else { show_state(app, host) }
}

/// Nothing in a document reacts to touch.
pub fn plain(items: Vec<Item>) -> Vec<Item> {
    items.into_iter().map(|i| match i {
        Item::Cover { text, x, y, .. } => Item::Text { text, x, y, fit: None },
        i => i,
    }).collect()
}

/// With today's date in the texts for every page.
pub fn filled(host: &mut dyn Host, items: &[Item], every: bool) -> Vec<Item> {
    let date = today(host);
    items.iter().map(|i| match i {
        Item::Text { text, x, y, fit } if every => Item::Text { text: rules::dated(text, date), x: *x, y: *y, fit: *fit },
        i => i.clone(),
    }).collect()
}

/// Shows on `page` what would go into the document. The items as they are drawn.
#[inline(never)]
pub fn propose(app: &mut App, host: &mut dyn Host, page: Id, items: Vec<Item>, question: &str, every: bool, how: How) -> Option<Vec<Item>> {
    let raw = plain(items);
    let shown = filled(host, &raw, every);
    let spots = write(app, host, page, &shown, how);
    if app.st.agent.ghosts.is_empty() {
        return None;
    }
    let texts = raw.into_iter().filter_map(|i| if let Item::Text { text, fit, .. } = i { Some((text, fit)) } else { None }).zip(spots).map(|(t, at)| (t.0, at.0, at.1, t.1)).collect();
    let question = if question.trim().is_empty() { "Write it?" } else { question.trim() };
    wait(app, host, question, Wait::Draft { every, size: how.size, texts });
    Some(shown)
}

pub fn yes(app: &mut App, host: &mut dyn Host) {
    stop_check(app, host);
    match app.st.agent.wait.take() {
        Some(Wait::Draft { every, size: factor, texts }) => {
            let st = &mut app.st.agent;
            let (page, origin) = (st.page, st.origin);
            let mut ghosts = std::mem::take(&mut st.ghosts);
            ghosts.iter_mut().for_each(|g| shift(g, (-origin.0, -origin.1)));
            clear(app, host);
            // A date that is there already is not written twice.
            if !(every && taken(app, page, &ghosts)) {
                commit(app, host, page, &ghosts);
            }
            let doc = session::doc_id(app).to_string();
            if every {
                let size = session::get(app).map_or(9.0, |s| ink::letter(&s.doc, page)) * factor;
                rules::set_every(host, &doc, Some(Stamp { size, texts }));
                app.st.agent.stamping = true;
            }
            past::add(host, &doc, past::Turn { page: page.hex(), read: "(said) yes".into(), said: "(now it is written in their notebook)".into() }, "");
        }
        Some(Wait::Edit(acts)) => super::deeds::confirmed(app, host, &acts),
        Some(Wait::Greet(text)) => {
            app.st.agent.stamping = true;
            let doc = session::doc_id(app).to_string();
            if rules::every(host, &doc).is_some() {
                if let Some(page) = pages::active_index(app).and_then(|i| pages::order(app).get(i).copied()) {
                    let blank = session::get(app).is_some_and(|s| s.doc.draw_list(page).iter().next().is_none());
                    if blank {
                        stamp(app, host, page);
                    }
                }
            } else {
                stop_asking(app, host);
                let st = &mut app.st.agent;
                st.said = Some(format!("Yes, do now what I always want: {text}"));
                (st.tapped, st.halted, st.granted) = (true, false, true);
                look(app, host);
            }
        }
        None => {}
    }
    show_state(app, host);
}

/// Does what they said in a word or two.
pub fn obey(app: &mut App, host: &mut dyn Host, order: Order) {
    match order {
        Order::Yes => yes(app, host),
        Order::No => drop(app, host),
        Order::Move(x, y) => nudge(app, host, x, y),
        Order::Clear { page, file } => {
            stop_asking(app, host);
            (app.st.agent.tapped, app.st.agent.said) = (false, None);
            if page {
                drop(app, host);
                clear(app, host);
            }
            if file {
                beside::wipe(app, host, page);
            }
        }
    }
}

/// Moves the draft, inside its page.
fn nudge(app: &mut App, host: &mut dyn Host, dx: f64, dy: f64) {
    stop_check(app, host);
    let page = app.st.agent.page;
    let Some((w, h)) = app.st.editor_pages.rows.iter().find(|r| r.id == page).map(|r| (r.w, r.h)) else { return };
    let st = &mut app.st.agent;
    let Some(Wait::Draft { texts, .. }) = &mut st.wait else { return };
    let to = |at: f64, by: f64, size: f64, all: f64| (at + by).min(all - size - 4.0).max(4.0) - at;
    let (dx, dy) = (to(st.origin.0, dx, st.extent.0, w), to(st.origin.1, dy, st.extent.1, h));
    st.origin = (st.origin.0 + dx, st.origin.1 + dy);
    texts.iter_mut().for_each(|t| (t.1, t.2) = (t.1 + dx, t.2 + dy));
    page_shown(app, host, page);
}

// ---- into the document ------------------------------------------------------------------------------------------

/// There is ink or a picture of theirs where these strokes would go.
fn taken(app: &App, page: Id, ghosts: &[Ghost]) -> bool {
    let Some(s) = session::get(app) else { return true };
    let b = ink::bounds(ghosts);
    let there = s.doc.draw_list(page).iter().any(|i| i.bounds[0] < b[2] && i.bounds[2] > b[0] && i.bounds[1] < b[3] && i.bounds[3] > b[1]);
    there
}

/// Strokes of their pen, all in one step of the history.
fn commit(app: &mut App, host: &mut dyn Host, page: Id, ghosts: &[Ghost]) {
    if view::read_only(app) || ghosts.is_empty() {
        return;
    }
    let color: Color = pen(app).0;
    let Some(e) = session::edit(app, host, |tx| {
        for g in ghosts {
            let mut p = g.p.clone();
            if let Some(first) = p.first_mut() {
                *first = super::letter::NOT_THEIRS;
            }
            tx.add_stroke(page, Body::Stroke { tool: Tool::Pen, color: color.clone(), width: g.width, xy: g.xy.clone(), p: Some(p) });
        }
    }) else { return };
    history::record(app, host, page, e.inverse, ghosts.iter().map(|g| g.p.len()).sum());
    pages::touch(app, page);
    pages::request_repaint(app, host, page);
}

/// A page was added at the end.
pub fn page_added(app: &mut App, host: &mut dyn Host, page: Id) {
    if app.st.agent.stamping {
        stamp(app, host, page);
    }
}

#[inline(never)]
fn stamp(app: &mut App, host: &mut dyn Host, page: Id) {
    super::letter::wear(app, host);
    let doc = session::doc_id(app).to_string();
    let Some(s) = rules::every(host, &doc) else { return };
    let Some((w, h)) = app.st.editor_pages.rows.iter().find(|r| r.id == page).map(|r| (r.w, r.h)) else { return };
    let (date, width) = (today(host), pen(app).1);
    let mut seed = [0u8; 8];
    host.random(&mut seed);
    let mut ghosts: Vec<Ghost> = Vec::new();
    for (i, (text, x, y, fit)) in s.texts.iter().enumerate() {
        if let Some(f) = fit {
            let paper = ink::Paper { doc: None, w, h, size: s.size, pen: width, seed: 0, draft: true, exact: true, from: 0, kept: Default::default(), map: None };
            let (strokes, width) = ink::fitted(&rules::dated(text, date), (*x, *y), f, &paper, u64::from_le_bytes(seed) ^ i as u64);
            ghosts.extend(strokes.into_iter().map(|t| Ghost { group: i, xy: t.xy, p: t.p, width, shown: 0 }));
            continue;
        }
        let (x, y) = (x.min(w - 60.0).max(4.0), y.min(h - 20.0).max(4.0));
        let written = ihn_core::hand::write(&rules::dated(text, date), s.size, w - x - 4.0, u64::from_le_bytes(seed) ^ i as u64);
        for t in written.strokes.into_iter().filter(|t| t.xy.len() >= 4) {
            let mut g = Ghost { group: i, xy: t.xy, p: t.p, width, shown: 0 };
            shift(&mut g, (-x, -y));
            ghosts.push(g);
        }
    }
    if !ghosts.is_empty() && !taken(app, page, &ghosts) {
        commit(app, host, page, &ghosts);
    }
}

// ---- what they always want --------------------------------------------------------------------------------------

/// They start to edit a notebook: asks once what they wanted to be asked.
#[inline(never)]
pub fn greet(app: &mut App, host: &mut dyn Host) {
    if app.st.agent.link.is_none() || std::mem::replace(&mut app.st.agent.greeted, true) || app.cfg.has(mode::HEADLESS) {
        return;
    }
    let account = account(app);
    let order = pages::order(app);
    let rule = rules::of(host, &account).into_iter().find(|r| !r.ask.is_empty() && (r.like.is_empty() || order.iter().any(|p| paper(app, *p) == r.like)));
    if let Some(r) = rule {
        open_panel(app, host);
        wait(app, host, &r.ask, Wait::Greet(r.text));
    }
}

/// What the model wants to keep or to forget, because they said so.
pub fn learn(app: &mut App, host: &mut dyn Host, page: Id, new: Option<(String, String, bool)>, gone: &[usize]) {
    if new.is_none() && gone.is_empty() {
        return;
    }
    let account = account(app);
    let mut all = rules::of(host, &account);
    let mut i = 0;
    all.retain(|_| { i += 1; !gone.contains(&i) });
    let said = if new.is_some() { "Remembered." } else { "Forgotten." };
    if let Some((text, ask, same)) = new {
        let like = if same { paper(app, page) } else { String::new() };
        all.retain(|r| r.text != text);
        all.push(Rule { text, ask, like });
    }
    rules::set(host, &account, all);
    shell::toast(app, host, said);
    list(app, host);
}

/// For the model: what they want, and what goes on every page of this notebook.
pub fn known(app: &App, host: &mut dyn Host) -> (Vec<String>, String) {
    let rules = rules::of(host, &account(app)).into_iter().map(|r| r.text).collect();
    let every = rules::every(host, session::doc_id(app)).map_or(String::new(), |s| s.texts.iter().map(|t| t.0.as_str()).collect::<Vec<_>>().join(" / "));
    (rules, every)
}

/// From this number on, a row is a note that the model took for itself.
const OWN: usize = 1000;

/// The rows of the menu with what it remembers, each with a button to forget it.
pub fn list(app: &mut App, host: &mut dyn Host) {
    if !app.st.agent.more {
        return;
    }
    let (rules, every) = known(app, host);
    let own = super::desk::of(host, session::doc_id(app)).notes;
    let out = host.out();
    for (row, button, _) in std::mem::take(&mut app.st.agent.notes) {
        out.release(button);
        out.remove(row);
        out.release(row);
    }
    let rows = rules.iter().enumerate().map(|(i, t)| (i + 1, t.clone())).chain((!every.is_empty()).then(|| (0, format!("Every page: {every}")))).chain(own.into_iter().enumerate().map(|(i, t)| (OWN + i, t)));
    for (i, text) in rows {
        let row = out.insert_html(Ui::AGENT_MEMORY, Node::NONE, &format!("<div class=\"agent-row agent-note\"><span>{}</span></div>", esc(&text)));
        let button = out.insert_html(row, Node::NONE, "<button type=\"button\" class=\"agent-icon\" title=\"Forget\"><svg viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.9\" stroke-linecap=\"round\"><path d=\"M7 7l10 10M17 7L7 17\" /></svg></button>");
        app.st.agent.notes.push((row, button, i));
    }
}

/// A click in that list.
pub fn forget(app: &mut App, host: &mut dyn Host, path: &crate::abi::Handles) {
    let Some(i) = app.st.agent.notes.iter().find(|n| path.contains(n.1)).map(|n| n.2) else { return };
    if i >= OWN {
        let doc = session::doc_id(app).to_string();
        super::desk::drop(host, &doc, i - OWN);
        return list(app, host);
    }
    if i > 0 {
        return learn(app, host, Id::NONE, None, &[i]);
    }
    let doc = session::doc_id(app).to_string();
    rules::set_every(host, &doc, None);
    app.st.agent.stamping = false;
    list(app, host);
}
