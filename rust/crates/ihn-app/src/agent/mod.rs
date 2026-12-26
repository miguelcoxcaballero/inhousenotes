//! The notebook companion: when the person stops writing, the model they connected looks at the part of the page on
//! their screen and, if there is something to answer, writes back by hand beside their work.
//!
//! Its ink ([`ink::Ghost`]) is in a lighter tone of the pen and only exists in this module: it is drawn on a canvas
//! of its own over the page and never becomes an item, so it cannot reach the document, the history, Drive, the
//! PDF, a thumbnail or another device. A new answer replaces it, the eraser rubs it out, closing the notebook
//! drops it.
//!
//! Its button opens a small panel at the top right, where the person can also talk or type to it; what they say is
//! turned into text by the system and goes to the model with the picture. The answer is always written on the page.
//!
//! Only one thing leads from here to the document: what they asked it to write there, shown first as a draft and
//! accepted by them ([`draft`]).
//!
//! With their permission it also reads their Google Drive ([`files`]): lists files and looks at pages, never changes
//! anything.
//!
//! The key and the model are kept in this browser only and sent to nobody but the provider.

mod beside;
mod deeds;
mod desk;
mod dots;
mod aurora;
mod draft;
mod ear;
mod files;
mod ink;
mod leaves;
mod letter;
mod past;
mod pencil;
mod live;
mod rules;
mod ruling;
mod talk;
mod vault;
mod words;

use crate::abi::{chan, ev, life, mode};
use crate::doc::session;
use crate::editor::{input, pages, selection, toolbar, view, viewport};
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
use ihn_core::op::{Background, Body, Color, Template, Tool};
use ihn_core::render::cmd::{Src as Pic, Surf};
use ihn_core::render::{overlay, StrokeRef};
use ink::Ghost;
use live::{Hit, Kind, Piece};
use talk::{Ask, Item, Model, Provider};

const L_BUTTON: u32 = tag(Mod::Agent, 1);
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
const L_SAY: u32 = tag(Mod::Agent, 17);
const L_SAY_KEY: u32 = tag(Mod::Agent, 18);
const L_MIC: u32 = tag(Mod::Agent, 19);
const L_MORE: u32 = tag(Mod::Agent, 20);
const L_YES: u32 = tag(Mod::Agent, 29);
const L_NO: u32 = tag(Mod::Agent, 30);
const L_SEND: u32 = tag(Mod::Agent, 2);
const T_PAUSE: u32 = tag(Mod::Agent, 1);
const T_REST: u32 = tag(Mod::Agent, 48);
const T_EAR: u32 = tag(Mod::Agent, 40);
const T_LEARN: u32 = tag(Mod::Agent, 47);
const T_DUE: u32 = tag(Mod::Agent, 45);
const T_DOTS: u32 = tag(Mod::Agent, 46);
const T_LEAF: u32 = tag(Mod::Agent, 41);
const T_STUCK: u32 = tag(Mod::Agent, 42);
pub(super) const T_STUDY: u32 = tag(Mod::Agent, 43);
/// How long the model may take over one reply, and everything else over one step, in milliseconds.
const REPLY: f64 = 60_000.0;
const STEP: f64 = 12_000.0;
/// How long it may pause in the middle of an answer, and how long a whole answer may take.
const SILENCE: f64 = 25_000.0;
const ANSWER: f64 = 180_000.0;
/// Words of a recogniser that change no more for this long are the whole sentence, whether it says so or not.
const REST: f64 = 1300.0;
/// Words that follow this soon belong to the same question, for as long as `ADDED`.
const SAME: f64 = 2500.0;
const ADDED: f64 = 8000.0;

/// `localStorage` key of the connection.
const LS: &str = "inhouse_agent";
/// How long the pen rests before the companion looks at the page.
const PAUSE: f64 = 1500.0;
/// The least ink it looks at, in units: a 1 is the whole number of an exercise, a dot is nothing.
const LEAST: f64 = 5.0;
/// Ink of a few letters: who writes more than that while a statement is looked up does not wait for it.
const MORE: f64 = 90.0;
/// Longest side of the picture the model gets.
const PICTURE: f64 = 1400.0;
/// Units of ink per second, and the longest an answer takes to be written.
const SPEED: f64 = 2400.0;
const LONGEST: f64 = 1.4;
/// How long a drawing goes on moving before it waits for a touch, in milliseconds.
const BY_ITSELF: f64 = 20_000.0;

#[derive(Clone, Debug, Default, PartialEq)]
struct Link {
    provider: Provider,
    key: String,
    model: Model,
    auto: bool,
    /// The microphone stays closed when the panel opens.
    mute: bool,
    /// The language they speak, as in `es-ES`; empty: the device's.
    voice: String,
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
    /// When the picture was taken.
    at: f64,
    ask: Ask,
    /// The picture, once it is made, the one of the whole page if the first does not show it, and what was looked up since.
    image: String,
    whole: String,
    cut: bool,
    leaves: Option<leaves::Leaves>,
    files: files::Files,
    /// It has said that it answers, or that it does not.
    will: Option<bool>,
    /// The page of the file beside goes with the question: the statement of what they begin is most often there.
    sheet: Option<(String, u32)>,
    /// Ink that they had written when it was asked.
    ink: f64,
    again: talk::Again,
    /// When it last got anywhere: a question that does not get on is given up.
    moved: f64,
    /// It is looking at its writing, which they see already.
    check: Option<Check>,
    /// The answer as it arrives, and how many of its items are on the page already.
    heard: talk::Heard,
    shown: usize,
}

/// What becomes of a draft once the model has seen it on the page.
#[derive(Clone)]
struct Check {
    how: How,
    /// Drafts that it has seen.
    seen: u8,
    question: String,
    every: bool,
    /// They said yes before: it goes into the document when it is as it should be.
    sure: bool,
    /// They did not ask for it.
    offer: bool,
}

/// How an answer is written: the same in the picture for the model and on the page.
#[derive(Clone, Copy, Default, PartialEq)]
struct How { seed: u64, draft: bool, exact: bool, size: f64 }

/// Drafts that the model looks at.
const CHECKS: u8 = 2;

/// What they write further away than this from the last answer is about something else.
const NEAR: f64 = 260.0;

/// The same failure of questions that nobody asked with words is not told more often.
const TOLD: f64 = 60_000.0;

/// A pointer on a part of the answer.
struct Held {
    pointer: i32,
    canvas: Node,
    piece: usize,
    /// `None`: a cover.
    hit: Option<Hit>,
    from: (f64, f64),
    away: bool,
    /// The corner of the page in the window and its units per pixel, when it came down.
    view: (f64, f64, f64, f64),
}

#[derive(Default)]
pub struct State {
    link: Option<Link>,
    // ---- when to look
    /// New writing since the last look: its page and box, and how much ink.
    fresh: Option<(Id, [f64; 4], f64)>,
    /// The part of it that came after the picture of the question that is being answered.
    newer: Option<(Id, [f64; 4], f64)>,
    /// They said it while the question before was being answered.
    after: bool,
    /// The part of the page that they saw when it was asked.
    screen: Option<(Id, [f64; 4])>,
    last: f64,
    armed: bool,
    /// Questions in a row about new writing that had no answer: they are taking notes.
    notes: u8,
    /// Where the last answer was when it was asked again, and how far the new one is moved to stand there.
    old: Option<(Id, [f64; 4])>,
    by: (f64, f64),
    /// The parts of the last answer that stay with the next one, and the number of the first part of the present one.
    keep: Option<Vec<usize>>,
    base: usize,
    /// What each part on the page is, for the model.
    parts: Vec<(usize, String)>,
    /// The answer on the page is only text that may stand anywhere.
    loose: bool,
    /// When a failure was last told.
    told_at: f64,
    /// They asked for an answer, with words or with "Answer now", and have none yet.
    tapped: bool,
    /// Their words.
    said: Option<String>,
    /// What they said while the question before it was being answered, and since when they add to that one.
    later: Option<String>,
    /// The same as recordings, for models that hear.
    clips: Vec<String>,
    later_clips: Vec<String>,
    /// Recordings that are being turned into words, for the others.
    unread: Vec<String>,
    read_req: u32,
    begun: f64,
    asking: Option<Asking>,
    /// The provider refused the key, the credit or the model: no more automatic questions until something changes.
    halted: bool,
    told: String,
    // ---- its writing
    page: Id,
    origin: (f64, f64),
    ghosts: Vec<Ghost>,
    /// How it is written, and its number of items.
    how: How,
    items: usize,
    /// The parts that react to touch, and the one a pointer holds.
    pieces: Vec<Piece>,
    held: Option<Held>,
    /// A part whose value was moved since it was drawn.
    stale: Option<usize>,
    /// Clock of the parts that move by themselves; `NaN`: they start with the next frame.
    clock: Option<f64>,
    /// Size of the canvas in page units, from `origin`.
    extent: (f64, f64),
    color: Option<Color>,
    sheet: Option<Sheet>,
    /// Clock of the writing in progress and units per second.
    writing: Option<(f64, f64)>,
    pen: Option<(Color, f64)>,
    answers: u32,
    /// Of the answer that is arriving.
    seed: u64,
    beside: Option<beside::Beside>,
    // ---- what it asks, and what they always want
    wait: Option<draft::Wait>,
    /// They have said yes before the model answers.
    granted: bool,
    /// New pages get what goes on every page.
    stamping: bool,
    /// This notebook was looked at for something to ask.
    greeted: bool,
    // ---- its panel
    panel: bool,
    more: bool,
    /// The microphone is on: it opens again after every sentence, silence and answer, until they turn it off.
    on: bool,
    /// The recogniser that listens now, since when, and what it has understood of this sentence.
    ear: Option<u32>,
    since: f64,
    heard: String,
    /// Words of this sentence that were answered already.
    taken: usize,
    sound: ear::Ear,
    aurora: aurora::State,
    /// They are speaking.
    talking: bool,
    /// This device cannot record: its own recogniser listens.
    plain: bool,
    /// The microphone is really open.
    hearing: bool,
    /// It has been open since they turned it on.
    opened: bool,
    /// Times in a row that it closed at once.
    tries: u32,
    settings: bool,
    typed: String,
    /// The question on its way was spoken.
    spoken: bool,
    /// The draft on the page is one that they did not ask for.
    offered: bool,
    letter: letter::State,
    deeds: deeds::State,
    ruling: ruling::State,
    dots: dots::State,
    vault: vault::State,
    /// This device cannot turn speech into text.
    deaf: bool,
    credit_req: u32,
    credit_step: usize,
    credit: talk::Credit,
    // ---- its settings
    draft: Provider,
    key: String,
    /// Checking a key, then listing the models.
    check_req: u32,
    list_req: u32,
    models: Vec<Model>,
    query: String,
    rows: Vec<(Node, usize)>,
}

impl State {
    /// A file is open beside the notebook.
    pub fn beside_open(&self) -> bool { self.beside.is_some() }
}

// ---- the connection ---------------------------------------------------------------------------------------------

fn load(app: &mut App, host: &mut dyn Host) {
    if let Some(text) = host.ls(LsOp::Get, LS, None) { read_link(app, &text) }
}
fn read_link(app: &mut App, text: &str) {
    let Some(j) = Json::parse(text) else { return };
    let key = talk::clean_key(j.text("key"));
    if key.is_empty() || j.text("model").is_empty() {
        return;
    }
    let of = |k: &str, id: &str, name: &str| Model { id: id.into(), name: name.into(), price: String::new(), effort: j.get(&format!("{k}effort")).is_some_and(Json::truthy), room: j.get(&format!("{k}room")).and_then(Json::as_f64).map_or(0, |v| v as u32), hears: j.get(&format!("{k}hears")).is_some_and(Json::truthy) };
    let provider = Provider::parse(j.text("provider"));
    let mut model = of("", j.text("model"), j.text("name"));
    // Connected before it mattered: these all hear.
    model.hears |= j.get("hears").is_none() && provider == Provider::OpenRouter && model.id.trim_start_matches("~").starts_with("google/gemini-");
    app.st.agent.link = Some(Link { provider, key, model, auto: !j.get("quiet").is_some_and(Json::truthy), mute: j.get("mute").is_some_and(Json::truthy), voice: j.text("voice").into() });
}

fn link_text(l: &Link) -> String {
    format!(
        "{{\"provider\":\"{}\",\"key\":{},\"model\":{},\"name\":{},\"effort\":{},\"auto\":true{}{}{}{}{}}}",
        l.provider.name(), json_str(&l.key), json_str(&l.model.id), json_str(&l.model.name), l.model.effort, if l.auto { "" } else { ",\"quiet\":true" },
        if l.model.room > 0 { format!(",\"room\":{}", l.model.room) } else { String::new() },
        if l.mute { ",\"mute\":true" } else { "" },
        if l.model.hears { ",\"hears\":true" } else { "" },
        if l.voice.is_empty() { String::new() } else { format!(",\"voice\":{}", json_str(&l.voice)) }
    )
}

fn save(app: &App, host: &mut dyn Host) {
    match &app.st.agent.link {
        Some(l) => host.ls(LsOp::Set, LS, Some(&link_text(l))),
        None => host.ls(LsOp::Remove, LS, None),
    };
}

/// Their account had a connection and this device none.
fn restore(app: &mut App, host: &mut dyn Host, text: &str) {
    read_link(app, text);
    if app.st.agent.link.is_none() {
        return;
    }
    save(app, host);
    show_link(app, host);
    // They were about to paste it again.
    if app.st.agent.settings && app.st.agent.key.is_empty() {
        close_settings(app, host);
        open_panel(app, host);
    }
}

fn show_link(app: &App, host: &mut dyn Host) {
    let link = app.st.agent.link.as_ref();
    let out = host.out();
    out.text(Ui::AGENT_MODEL_NAME, link.map_or("", |l| &l.model.name));
}

// ---- when to look -----------------------------------------------------------------------------------------------

/// A pen, eraser or lasso touched the page: whatever the companion was about to say by itself is out of date. What
/// it was asked for still comes.
pub fn contact_began(app: &mut App, host: &mut dyn Host) {
    deeds::stop(app);
    if matches!(app.st.agent.wait, Some(draft::Wait::Edit(_))) {
        draft::drop(app, host);
    }
    // They write on: they do not want what it offered.
    if app.st.agent.offered && draft::drafting(app) {
        draft::drop(app, host);
    }
    // What it is looking up in a file or on other pages goes on: begun anew at each stroke it would never end.
    let looks_up = app.st.agent.asking.as_ref().is_some_and(|a| a.check.is_none() && a.files.turns.len() > a.sheet.is_some() as usize);
    if app.st.agent.asking.is_some() && !app.st.agent.tapped && !arrives(app) && !looks_up {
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
        rub(app, host, &crossed, 1.5, false);
    }
    if app.st.agent.link.is_none() {
        return;
    }
    let now = host.now();
    let st = &mut app.st.agent;
    st.last = now;
    let with = |old: Option<(Id, [f64; 4], f64)>| Some(match old {
        Some((p, o, n)) if p == page => (page, [o[0].min(b[0]), o[1].min(b[1]), o[2].max(b[2]), o[3].max(b[3])], n + ink),
        _ => (page, b, ink),
    });
    st.fresh = with(st.fresh);
    st.newer = with(st.newer);
    if auto(app) {
        arm(app, host, PAUSE);
    }
}

/// It speaks by itself only while its panel is open, and not over a draft that waits for them.
fn auto(app: &App) -> bool {
    let st = &app.st.agent;
    st.panel && !st.halted && !draft::drafting(app) && st.link.as_ref().is_some_and(|l| l.auto)
}

pub use draft::page_added;

fn arm(app: &mut App, host: &mut dyn Host, ms: f64) {
    if !std::mem::replace(&mut app.st.agent.armed, true) {
        app.sched.timer(host.out(), T_PAUSE, ms);
    }
}

/// The timer: looks at the page once the pen has rested long enough.
fn rested(app: &mut App, host: &mut dyn Host) {
    app.st.agent.armed = false;
    let st = &app.st.agent;
    if st.asking.is_some() || !(st.tapped || (st.fresh.is_some_and(|f| f.2 > LEAST) && auto(app))) || view::read_only(app) || session::get(app).is_none() {
        return;
    }
    let left = match (input::contact(app).is_some(), app.st.agent.tapped) {
        (true, tapped) => if tapped { 300.0 } else { PAUSE },
        (false, true) => 0.0,
        (false, false) => PAUSE - (host.now() - app.st.agent.last),
    };
    if left > 1.0 {
        return arm(app, host, left);
    }
    look(app, host);
}

/// They asked and wait for the answer. What it does by itself is not shown: a look at new writing, which may well
/// end in nothing, or at what it has written.
fn thinks(app: &App) -> bool { answers(app) && !arrives(app) }

/// The answer to what they asked is not complete.
fn answers(app: &App) -> bool { app.st.agent.tapped && app.st.agent.asking.as_ref().is_some_and(|a| a.check.is_none()) }

/// The first items of an answer are on the page and the rest is on its way.
fn arrives(app: &App) -> bool { app.st.agent.asking.as_ref().is_some_and(|a| a.check.is_none() && a.shown > 0) }

/// Every step of a question ends or is ended: a picture that never comes, a page that cannot be drawn, a silent model.
#[inline(never)]
fn stuck(app: &mut App, host: &mut dyn Host) {
    let Some(a) = &app.st.agent.asking else { return };
    let model = a.picture.is_none() && a.leaves.is_none();
    let begun = model && !a.heard.text.is_empty();
    let limit = if begun { SILENCE } else if files::doing(&a.files).is_some() { 130_000.0 } else if model { REPLY + 5000.0 } else { STEP };
    if host.now() - a.moved < limit {
        return app.sched.timer(host.out(), T_STUCK, 2000.0);
    }
    if begun {
        // It broke off: what came counts.
        fx::fetch_abort(host.out(), a.req);
        return answered(app, host, -5, &[]);
    }
    let checks = a.check.is_some();
    let sure = a.check.as_ref().is_some_and(|c| c.sure);
    let later = app.st.agent.later.take();
    stop_asking(app, host);
    if checks {
        if sure {
            draft::yes(app, host);
        }
    } else if std::mem::take(&mut app.st.agent.tapped) {
        shell::toast(app, host, "That took too long. Try again.");
        give_back(app, host);
        go_on_with(app, host, later);
    }
    show_state(app, host);
}

/// The question gets on.
fn moves(app: &mut App, host: &mut dyn Host) {
    let now = host.now();
    if let Some(a) = app.st.agent.asking.as_mut() {
        a.moved = now;
    }
    app.sched.timer(host.out(), T_STUCK, 2000.0);
}

/// "Answer now".

fn answer_now(app: &mut App, host: &mut dyn Host) {
    if view::read_only(app) || answers(app) {
        return;
    }
    stop_asking(app, host);
    app.st.agent.tapped = true;
    app.st.agent.halted = false;
    look(app, host);
}

/// They asked something with words.
#[inline(never)]
fn ask(app: &mut App, host: &mut dyn Host, words: String, spoken: bool) {
    let words = words.trim();
    if view::read_only(app) || app.st.agent.link.is_none() {
        return;
    }
    if !spoken {
        app.st.agent.typed.clear();
    }
    host.out().prop(Ui::AGENT_SAY, "value", Prop::Str(&app.st.agent.typed));
    app.st.agent.spoken = spoken;
    if words.is_empty() {
        return answer_now(app, host);
    }
    let doing = |app: &mut App, host: &mut dyn Host| words::deeds(words, deeds::selected(app)).is_some_and(|d| deeds::obey(app, host, d));
    // What is selected comes before its own writing, but not before a draft that waits for them.
    let first = deeds::selected(app) && !draft::drafting(app);
    if first && doing(app, host) {
        return;
    }
    if let Some(order) = words::order(words, app.st.agent.wait.is_some()) {
        return draft::obey(app, host, order);
    }
    if !first && doing(app, host) {
        return;
    }
    // The microphone is open all the time: a cough or half a syllable is no question.
    if spoken && words.chars().filter(|c| c.is_alphanumeric()).count() < 3 && !words.chars().any(|c| c.is_ascii_digit()) {
        return;
    }
    let now = host.now();
    let begun = arrives(app);
    if spoken && answers(app) && app.st.agent.said.is_some() {
        let st = &mut app.st.agent;
        let sent = st.asking.as_ref().map_or(now, |a| a.at);
        // Whatever is said around them must not start the question again and again: it gets its answer first.
        if begun || now - sent > SAME || now - st.begun > ADDED {
            let before = st.later.take().map_or(String::new(), |s| s + " ");
            st.later = Some((before + words).chars().take(2000).collect());
            return;
        }
    } else {
        app.st.agent.begun = now;
    }
    app.st.agent.granted = false;
    let later = app.st.agent.later.take();
    stop_asking(app, host);
    app.st.agent.later = later;
    let st = &mut app.st.agent;
    st.clips.clear();
    // What they add at once goes with the question.
    let before = st.said.take().filter(|_| spoken).map_or(String::new(), |s| s + " ");
    st.said = Some((before + words).chars().take(2000).collect());
    (st.tapped, st.halted) = (true, false);
    if input::contact(app).is_some() { arm(app, host, 300.0) } else { look(app, host) }
}

/// Everything they say goes to the model itself, if it can hear.
fn direct(app: &App) -> bool { app.st.agent.link.as_ref().is_some_and(|l| l.model.hears) }

/// They have said something: here is the recording.
#[inline(never)]
fn ask_clip(app: &mut App, host: &mut dyn Host, clip: String) {
    if view::read_only(app) || app.st.agent.link.is_none() || !app.st.agent.panel {
        return;
    }
    if !direct(app) {
        app.st.agent.unread.push(clip);
        return dictate(app, host);
    }
    let now = host.now();
    let begun = arrives(app);
    if answers(app) && spoke(app) {
        let st = &mut app.st.agent;
        let sent = st.asking.as_ref().map_or(now, |a| a.at);
        if begun || now - sent > SAME || now - st.begun > ADDED {
            st.later_clips.push(clip);
            return;
        }
    } else {
        let st = &mut app.st.agent;
        st.begun = now;
        st.clips.clear();
        st.said = None;
    }
    stop_asking(app, host);
    let st = &mut app.st.agent;
    st.clips.push(clip);
    (st.spoken, st.tapped, st.halted, st.granted) = (true, true, false, false);
    if input::contact(app).is_some() { arm(app, host, 300.0) } else { look(app, host) }
}

/// They said something, in words or as a recording.
fn spoke(app: &App) -> bool { app.st.agent.said.is_some() || !app.st.agent.clips.is_empty() }

fn post(app: &mut App, host: &mut dyn Host, url: &str, body: &str, deadline_ms: f64) -> u32 {
    let req = app.req(Mod::Agent);
    let Some(l) = &app.st.agent.link else { return 0 };
    let headers = l.provider.headers(&l.key);
    fx::fetch(host.out(), req, &Fetch { method: "POST", url, headers: &headers, flags: fetch_flag::OMIT_CREDENTIALS | fetch_flag::NO_STORE, deadline_ms, body: Src::Bytes(body.as_bytes()), ..Fetch::default() });
    req
}

/// Recordings become words first, for a model that cannot hear.
#[inline(never)]
fn dictate(app: &mut App, host: &mut dyn Host) {
    let st = &mut app.st.agent;
    if st.read_req != 0 || st.unread.is_empty() {
        return;
    }
    let body = talk::dictation(&std::mem::take(&mut st.unread));
    app.st.agent.read_req = post(app, host, Provider::OpenRouter.chat_url(), &body, 20_000.0);
    show_state(app, host);
}

fn dictated(app: &mut App, host: &mut dyn Host, status: i32, data: &[u8]) {
    let json = if status > 0 { Json::parse(Response::parse(data).text()) } else { None }.unwrap_or(Json::Null);
    if (200..300).contains(&status) && json.get("error").is_none() {
        if let Some(words) = talk::sheet_answer(Provider::OpenRouter, &json).map(|j| j.text("heard").to_string()).filter(|w| !w.trim().is_empty()) {
            ask(app, host, words, true);
        }
    } else {
        shell::toast(app, host, &talk::failure(status, &json));
    }
    dictate(app, host);
    show_state(app, host);
}

fn stop_asking(app: &mut App, host: &mut dyn Host) {
    app.st.agent.later = None;
    let Some(a) = app.st.agent.asking.take() else { return };
    match (a.picture, a.leaves) {
        (Some(s), _) => {
            pages::with_gfx(app, |_, g| g.cmds.drop_surf(s));
            pages::flush(app, host);
        }
        (None, Some(l)) => leaves::close(app, host, l),
        (None, None) => fx::fetch_abort(host.out(), a.req),
    }
    files::close(app, host, a.files);
    show_state(app, host);
}

// ---- the picture ------------------------------------------------------------------------------------------------

/// Takes the picture: the page as it is on the screen, at least its full width and about half its height, with the
/// new writing inside.
#[inline(never)]
fn look(app: &mut App, host: &mut dyn Host) {
    letter::wear(app, host);
    let fresh = app.st.agent.fresh;
    let page = match fresh {
        Some(f) if !spoke(app) && pages::active(app, f.0).is_some() => f.0,
        _ if app.st.agent.tapped => pages::active_index(app).and_then(|i| pages::order(app).get(i).copied()).unwrap_or(Id::NONE),
        _ => return,
    };
    let Some((index, w, h)) = app.st.editor_pages.rows.iter().position(|r| r.id == page).map(|i| (i, app.st.editor_pages.rows[i].w, app.st.editor_pages.rows[i].h)) else { return };
    let Some((surf, px)) = pages::active(app, page).filter(|a| a.drawn).map(|a| (a.surf, a.px)) else { return arm(app, host, 400.0) };
    if shell::offline(app) {
        if std::mem::take(&mut app.st.agent.tapped) {
            shell::toast(app, host, "No connection to the model.");
            give_back(app, host);
        }
        return;
    }
    ruling::see(app, host, page);
    let fresh = fresh.filter(|f| f.0 == page).map(|f| f.1);
    app.st.agent.old = None;
    let (mut y0, mut y1) = (0.0, h);
    let mut seen = [0.0, 0.0, w, h];
    if let Some(r) = pages::page_rect(app, host, page).filter(|r| r.w > 0.0 && r.h > 0.0) {
        let screen = viewport::rect(app, host);
        y0 = pages::to_page(r, w, h, 0.0, screen.y).1.clamp(0.0, h);
        y1 = pages::to_page(r, w, h, 0.0, screen.bottom()).1.clamp(0.0, h);
        seen = [pages::to_page(r, w, h, screen.x, 0.0).0.clamp(0.0, w), y0, pages::to_page(r, w, h, screen.right(), 0.0).0.clamp(0.0, w), y1];
    }
    if let Some(f) = fresh {
        (y0, y1) = (if y1 > y0 { y0.min(f[1] - 40.0) } else { f[1] - 40.0 }, y1.max(f[3] + 90.0));
    }
    let short = (h * 0.5 - (y1 - y0)).max(0.0);
    (y0, y1) = ((y0 - short / 2.0).max(0.0), (y1 + short / 2.0).min(h));
    if y1 - y0 < h * 0.5 {
        (y0, y1) = if y0 <= 0.0 { (0.0, h * 0.5) } else { (h * 0.5, h) };
    }
    app.st.agent.old = place(app, page, fresh, seen).map(|b| (page, b));
    app.st.agent.screen = Some((page, seen));
    let rh = y1 - y0;
    let k = px.0 as f64 / w;
    let scale = (PICTURE / w.max(rh)).min(k);
    let (pw, ph) = ((w * scale).floor().max(1.0), (rh * scale).floor().max(1.0));
    // The rulers are part of the picture: the page starts after them.
    let edge = leaves::RULER;
    let (to_x, to_y) = (move |v: f64| edge + v * scale, move |v: f64| edge + (v - y0) * scale);
    let boxed = |b: [f64; 4]| [to_x(b[0]), to_y(b[1]), to_x(b[2]), to_y(b[3])];
    let req = app.req(Mod::Agent);
    let picture = pages::with_gfx(app, |app, g| {
        let (st, c) = (&app.st.agent, &mut g.cmds);
        // An element's canvas: the other kind cannot be read as a data URL.
        let s = c.canvas();
        c.size(s, (pw + edge) as u32, (ph + edge) as u32);
        c.ctx(s, false);
        c.fill_style("#ffffff");
        c.fill_rect(0.0, 0.0, pw + edge, ph + edge);
        c.draw_image(Pic::Surf(surf), &[0.0, y0 * k, px.0 as f64, (rh * k).min(px.1 as f64 - y0 * k), edge, edge, pw, ph]);
        if let Some(sheet) = st.sheet.as_ref().filter(|_| st.page == page) {
            let (gw, gh) = (sheet.px.0 as f64, sheet.px.1 as f64);
            c.draw_image(Pic::Surf(sheet.surf), &[0.0, 0.0, gw, gh, to_x(st.origin.0), to_y(st.origin.1), gw / sheet.scale * scale, gh / sheet.scale * scale]);
        }
        leaves::rulers(c, (pw + edge, ph + edge), (edge, edge), 1.0, false);
        c.async_data_url(s, req, "image/jpeg", 0.85);
        s
    });
    pages::flush(app, host);
    let seen_page = beside::current(app, host);
    let beside = app.st.agent.beside.as_ref();
    let desk = desk::of(host, session::doc_id(app));
    let other = desk::elsewhere(host, session::doc_id(app));
    let before = desk.files.iter().chain(&other).map(|u| u.file.clone()).collect();
    let files = files::Files::with(beside.map(|b| (&b.file, b.pdf())), before);
    let open = beside.map(|b| (b.file.name.clone(), b.file.id.clone(), seen_page, b.pdf().map_or(1, |p| p.1)));
    let begins = match &app.st.agent.said {
        Some(s) => s.chars().any(|c| c.is_ascii_digit()),
        // A recording: it may well be the number of an exercise.
        None if !app.st.agent.clips.is_empty() => true,
        None => fresh.is_some_and(|f| f[3] - f[1] < 2.5 * hand::LINE * session::get(app).map_or(9.0, |s| ink::letter(&s.doc, page))),
    };
    let sheet = open.as_ref().filter(|_| begins && beside.is_some_and(|b| b.pdf().is_some())).map(|o| (o.1.clone(), o.2));
    let ink = app.st.agent.fresh.map_or(0.0, |f| f.2);
    app.st.agent.newer = None;
    let after = std::mem::take(&mut app.st.agent.after);
    let past = past::of(host, session::doc_id(app));
    let number = |id: &str| app.st.editor_pages.rows.iter().position(|r| r.id.hex() == id).map_or(0, |i| i + 1);
    let here = page.hex();
    let memory = past.relevant(&here).map(|t| (number(&t.page), t.read.clone(), t.said.clone())).collect();
    let last = if past.last.0 == here { past.last.1.clone() } else { String::new() };
    let (rules, every) = draft::known(app, host);
    let (y, m, d) = draft::today(host);
    let now = host.time();
    let today = format!("{y}-{m:02}-{d:02}, {}", crate::panels::timeline::date(host, now, "date", r#"{"weekday":"long"}"#));
    let s = session::get(app);
    let size = s.map_or(9.0, |s| ink::letter(&s.doc, page));
    let next = s.map_or(Vec::new(), |s| ink::next(&s.doc, page, w, size));
    // For a part of the page to select, and to put a correction exactly on it.
    let lines = s.map_or(Vec::new(), |s| deeds::lines(&s.doc, page, size));
    let ask = Ask {
        title: s.map_or(String::new(), |s| s.doc.name.v.chars().take(120).collect()),
        page: index + 1,
        pages: app.st.editor_pages.rows.len(),
        written: leaves::written(app),
        whole: false,
        w: (pw + edge) as u32,
        h: (ph + edge) as u32,
        fresh: fresh.map(boxed),
        seen: boxed(seen),
        next: next.iter().map(|b| boxed(*b)).collect(),
        paper: printed(app, page, (w, h), to_x, to_y),
        empty: s.map_or(Vec::new(), |s| {
            let how = ink::Paper { doc: Some((&s.doc, page)), w, h, size, pen: 1.0, seed: 0, draft: false, exact: false, from: 0, base: 0, kept: Default::default(), seen: None, map: map(app, page) };
            ink::empty(&how, seen)
        }).iter().map(|b| boxed(*b)).collect(),
        line: map(app, page).and_then(|m| ink::lined(m, size, (seen[0], (seen[1] + seen[3]) / 2.0), w)).map_or(hand::LINE * size, |r| r.2) * scale,
        letter: 0.97 * size * scale,
        tapped: app.st.agent.tapped,
        after,
        said: app.st.agent.said.clone(),
        clips: app.st.agent.clips.clone(),
        beside: open,
        marks: beside.map_or(Vec::new(), |b| b.marks(seen_page)),
        memory,
        last,
        shown: (!app.st.agent.ghosts.is_empty() && app.st.agent.page == page, app.st.agent.beside.as_ref().is_some_and(beside::Beside::noted)),
        parts: if app.st.agent.page == page { parts(app).into_iter().map(|p| p.1).collect() } else { Vec::new() },
        old: app.st.agent.old.map(|o| boxed(o.1)),
        draft: draft::drafting(app),
        today,
        rules,
        every,
        desk: desk::told(&desk, &other),
        lines: lines.iter().map(|b| boxed(*b)).collect(),
        selected: selection::shown(app).filter(|s| s.0 == page).map(|s| boxed(s.1)),
        unsure: app.st.agent.on && app.st.agent.plain && app.st.agent.link.as_ref().is_some_and(|l| l.voice.is_empty()),
    };
    app.st.agent.asking = Some(Asking { page, req, picture: Some(picture), x: -edge / scale, y: y0 - edge / scale, scale, at: host.now(), moved: host.now(), ask, image: String::new(), whole: String::new(), cut: rh < h * 0.97, leaves: None, files, will: None, sheet, ink, again: talk::Again::default(), check: None, heard: talk::Heard::default(), shown: 0 });
    moves(app, host);
    show_state(app, host);
}

/// Where the last answer stands, if the next one can go there: on the screen, not a drawing over their work, and near
/// what they have written since.
fn place(app: &App, page: Id, fresh: Option<[f64; 4]>, seen: [f64; 4]) -> Option<[f64; 4]> {
    let st = &app.st.agent;
    if !st.loose || st.ghosts.is_empty() || st.page != page || draft::drafting(app) {
        return None;
    }
    let mut b = ink::bounds(&st.ghosts);
    (b[0], b[1], b[2], b[3]) = (b[0] + st.origin.0, b[1] + st.origin.1, b[2] + st.origin.0, b[3] + st.origin.1);
    let apart = |a0: f64, a1: f64, b0: f64, b1: f64| (b0 - a1).max(a0 - b1).max(0.0);
    let near = spoke(app) || fresh.is_none_or(|f| apart(b[1], b[3], f[1], f[3]) < NEAR);
    (near && b[0] < seen[2] && b[2] > seen[0] && b[1] < seen[3] - 20.0 && b[1] > seen[1] - 10.0).then_some(b)
}

/// How far a new answer goes to stand where the last one was: its first text decides, near enough stays.
fn back(old: [f64; 4], items: &[Item]) -> (f64, f64) {
    let Some((x, y)) = items.iter().find_map(|i| match i { Item::Text { x, y, fit: None, .. } | Item::Cover { x, y, .. } => Some((*x, *y)), _ => None }) else { return (0.0, 0.0) };
    let by = (old[0] - x, old[1] - y);
    if by.0.abs() < 12.0 && by.1.abs() < 12.0 { (0.0, 0.0) } else { by }
}

/// Text that stands where there is room, not something about a certain place of the page.
fn loose(items: &[Item]) -> bool { items.iter().all(|i| matches!(i, Item::Text { fit: None, .. } | Item::Cover { .. })) }

/// The print of the paper and its measures, for the model: it need not guess from a picture what the app knows.
#[inline(never)]
fn printed(app: &App, page: Id, (w, h): (f64, f64), x: impl Fn(f64) -> f64, y: impl Fn(f64) -> f64) -> String {
    let mm = (x(w) - x(0.0)) / 210.0;
    // Sheets with the shape of A4 have its size.
    let mut t = if (h / w - 297.0 / 210.0).abs() < 0.02 { format!(" The paper is A4: 1 mm is {mm:.2} pixels.") } else { String::new() };
    let of = session::get(app).and_then(|s| s.doc.pages.get(&page)).map(|p| (&p.background.v, p.template.v));
    if let Some((Background::Template, Template::Default)) = of {
        let (cx, cy) = (|v: f64| x(v * w / 21.0), |v: f64| y(v * w / 21.0));
        t += &format!(" It is printed with small dots every 5 mm: columns at x = {:.1} + {:.2}·n (n = 0 to 34), rows at y = {:.1} + {:.2}·n (n = 0 to 50).", cx(2.0), mm * 5.0, cy(1.93), mm * 5.0);
        t += &format!(" Along its foot, y {:.1} to {:.1}, there are two strips of 16 equal boxes each, 5 mm wide: one from x {:.1} to {:.1}, the other from x {:.1} to {:.1}.", cy(27.43), cy(27.93), cx(2.0), cx(10.0), cx(11.0), cx(19.0));
    }
    t
}

/// The picture is ready: asks the model.
fn send(app: &mut App, host: &mut dyn Host, image: &str) {
    let Some(a) = app.st.agent.asking.as_mut() else { return };
    a.image = image.into();
    let (cut, page) = (a.cut, a.page);
    if let Some(s) = a.picture.take() {
        pages::with_gfx(app, |_, g| g.cmds.drop_surf(s));
        pages::flush(app, host);
    }
    if cut { leaves::whole(app, host, page) } else { think(app, host) }
}

/// Asks the model, with everything it looked up so far.
fn think(app: &mut App, host: &mut dyn Host) {
    if let Some((id, page)) = app.st.agent.asking.as_ref().filter(|a| a.files.turns.is_empty() && a.check.is_none()).and_then(|a| a.sheet.clone()) {
        return files::start(app, host, &format!("{{\"open\":{},\"pages\":[{page}]}}", json_str(&id)), talk::Errand::Open(id, vec![page]));
    }
    let req = app.req(Mod::Agent);
    let st = &mut app.st.agent;
    let (Some(a), Some(l)) = (st.asking.as_mut(), st.link.as_ref()) else { return };
    a.req = req;
    a.heard = talk::Heard::default();
    let parts = a.check.is_none();
    let body = talk::body(l.provider, &l.model, a.again, &a.ask, &a.image, &a.whole, &a.files.turns, parts);
    let headers = l.provider.headers(&l.key);
    let url = l.provider.chat_url();
    fx::fetch(host.out(), req, &Fetch { method: "POST", url, headers: &headers, flags: fetch_flag::OMIT_CREDENTIALS | fetch_flag::NO_STORE | if parts { fetch_flag::PARTS } else { 0 }, deadline_ms: if parts { ANSWER } else { REPLY }, idle_ms: 0.0, body: Src::Bytes(body.as_bytes()) });
    moves(app, host);
    show_state(app, host);
}

// ---- the answer -------------------------------------------------------------------------------------------------

/// More of the answer: every item that is complete is written at once, while the rest is still on its way.
#[inline(never)]
fn arrived(app: &mut App, host: &mut dyn Host, data: &[u8]) {
    let st = &mut app.st.agent;
    let (Some(a), Some(l)) = (st.asking.as_mut(), st.link.as_ref()) else { return };
    let from = a.heard.text.len();
    if a.check.is_some() || !a.heard.feed(l.provider, data) {
        return;
    }
    if a.will.is_none() {
        a.will = says(&a.heard.text);
        dots::refresh(app, host);
    }
    arrived_items(app, host, from);
}

/// It begins its answer with whether there is one.
fn says(text: &str) -> Option<bool> {
    let t = text[text.find("\"answer\"")? + 8..].trim_start().strip_prefix(':')?.trim_start();
    if t.starts_with("true") { Some(true) } else { t.starts_with("false").then_some(false) }
}

fn arrived_items(app: &mut App, host: &mut dyn Host, from: usize) {
    let Some(a) = app.st.agent.asking.as_mut() else { return };
    let ends = a.heard.text[from..].contains(['}', ']']);
    let reply = if ends { talk::whole(&a.heard.text).and_then(|t| talk::reply(&t)) } else { None };
    moves(app, host);
    let Some(r) = reply else { return };
    let gone = rubbed(app);
    let Some(a) = app.st.agent.asking.as_mut() else { return };
    // A draft and what goes with a file wait for the end: they are shown together with their question.
    if gone || r.items.len() <= a.shown || r.write.is_some() || r.show.is_some() || r.erase != (false, false) {
        return;
    }
    if a.shown == 0 {
        let mut seed = [0u8; 8];
        host.random(&mut seed);
        app.st.agent.seed = u64::from_le_bytes(seed);
    }
    let how = How { seed: app.st.agent.seed, draft: false, exact: false, size: r.size };
    if app.st.agent.asking.as_ref().is_some_and(|a| a.shown == 0) {
        app.st.agent.keep = kept(app, &r.keep);
    }
    let Some(a) = app.st.agent.asking.as_mut() else { return };
    a.shown = r.items.len();
    let (page, at, scale) = (a.page, (a.x, a.y), a.scale);
    let items: Vec<Item> = r.items.into_iter().map(|i| i.moved(at, scale)).collect();
    write(app, host, page, &items, how);
}

/// They rubbed out what was there of the answer that is arriving: the rest is not wanted either.
fn rubbed(app: &App) -> bool {
    let st = &app.st.agent;
    st.asking.as_ref().is_some_and(|a| a.shown > 0 && (st.page != a.page || st.ghosts.is_empty()))
}

fn answered(app: &mut App, host: &mut dyn Host, status: i32, data: &[u8]) {
    if app.st.agent.asking.is_none() {
        return;
    }
    let provider = app.st.agent.link.as_ref().map_or(Provider::OpenRouter, |l| l.provider);
    let heard = app.st.agent.asking.as_mut().map(|a| std::mem::take(&mut a.heard)).unwrap_or_default();
    let (status, json) = if status > 0 {
        let answer = Response::parse(data);
        let text = answer.text();
        let parts = (200..300).contains(&status) && !text.trim_start().starts_with('{');
        (status, if parts {
            let mut all = talk::Heard::default();
            all.feed(provider, text.as_bytes());
            all.feed(provider, b"\n");
            Json::parse(&all.body(provider))
        } else {
            Json::parse(text)
        })
    } else if talk::whole(&heard.text).is_some() {
        // The connection broke in the middle: what came counts, and nothing more is asked over it.
        if let Some(a) = app.st.agent.asking.as_mut() {
            a.again.brief = true;
        }
        (200, Json::parse(&heard.body(provider)))
    } else {
        (status, None)
    };
    let empty = Json::parse("{}").unwrap_or(Json::Null);
    let json = json.as_ref().unwrap_or(&empty);
    let answer = (200..300).contains(&status) && json.get("error").is_none();
    if app.st.agent.asking.as_ref().is_some_and(|a| a.check.is_some()) {
        let text = if answer { talk::completion(provider, json).ok() } else { None };
        return looked(app, host, text.as_deref());
    }
    // Cut off, empty or longer than the credit allows: it is asked once more before anybody hears of it.
    let again = app.st.agent.asking.as_ref().map(|a| a.again).unwrap_or_default();
    let next = if answer {
        let nothing = match talk::completion(provider, json) {
            Err(e) => e == talk::SHORT || e == talk::EMPTY,
            // Something that begins as an answer and cannot be read.
            Ok(t) => t.contains('{') && talk::reply(&t).is_none() && talk::errand(&t).is_none(),
        };
        (nothing && !again.brief && !rubbed(app)).then_some(talk::Again { brief: true, ..again })
    } else {
        talk::afford(json).filter(|_| again.afford.is_none()).map(|n| talk::Again { afford: Some(n), ..again })
    };
    if let (Some(next), Some(a)) = (next, app.st.agent.asking.as_mut()) {
        // What came stays until the next one has something.
        (a.again, a.shown) = (next, 0);
        return think(app, host);
    }
    let text = if answer {
        talk::completion(provider, json).map_err(String::from).or_else(|e| talk::mend(provider, json).ok_or(e))
    } else {
        app.st.agent.halted = matches!(status, 401 | 402 | 404);
        Err(talk::failure(status, json))
    };
    if let Ok(t) = &text {
        let more = app.st.agent.asking.as_ref().is_some_and(|a| a.files.turns.len() < files::STEPS);
        let errand = talk::errand(t).filter(|_| more);
        if let (Some(_), Some(a)) = (&errand, app.st.agent.asking.as_mut()) {
            a.again.brief = false;
        }
        match errand {
            Some(talk::Errand::Look(numbers)) => {
                leaves::look(app, host, t, &numbers);
                moves(app, host);
                return show_state(app, host);
            }
            Some(talk::Errand::Near(number, at)) => {
                if let Some((page, near)) = part(app, number, at) {
                    leaves::near(app, host, t, page, near);
                } else {
                    leaves::look(app, host, t, &[]);
                }
                moves(app, host);
                return show_state(app, host);
            }
            Some(e) => {
                // It does not look for a file to say nothing.
                if let Some(a) = app.st.agent.asking.as_mut() {
                    a.will = Some(true);
                }
                files::start(app, host, t, e);
                return show_state(app, host);
            }
            None => {}
        }
    }
    done(app, host, text);
}

/// The part of a page that it wants to see from near, a little larger, from the pixels of the picture it saw it in.
#[inline(never)]
fn part(app: &App, number: Option<u32>, at: [f64; 4]) -> Option<((Id, usize), leaves::Near)> {
    let a = app.st.agent.asking.as_ref()?;
    let (page, _, corner, scale) = target(app, a, number);
    let (i, r) = app.st.editor_pages.rows.iter().enumerate().find(|r| r.1.id == page)?;
    let to = |v: f64, from: f64, all: f64| (from + v / scale).clamp(0.0, all);
    let (l, t, r1, b) = (to(at[0], corner.0, r.w), to(at[1], corner.1, r.h), to(at[2], corner.0, r.w), to(at[3], corner.1, r.h));
    let pad = |a: f64, b: f64, all: f64| { let more = ((b - a) * 0.06).max((40.0 - (b - a)) / 2.0).max(3.0); ((a - more).max(0.0), (b + more).min(all)) };
    let ((l, r1), (t, b)) = (pad(l, r1, r.w), pad(t, b, r.h));
    Some(((page, i + 1), leaves::Near { at: [l, t, r1, b], corner, scale }))
}

/// The page that an answer is for, its place among the pages, the corner of its picture there and the pixels per unit.
fn target(app: &App, a: &Asking, page: Option<u32>) -> (Id, Option<usize>, (f64, f64), f64) {
    // On another page the places are those of the picture that it looked at.
    let other = page.and_then(|n| (n as usize).checked_sub(1)).and_then(|i| app.st.editor_pages.rows.get(i).map(|r| (i, r.id, leaves::SIDE / r.w.max(r.h)))).filter(|o| o.1 != a.page);
    other.map_or((a.page, None, (a.x, a.y), a.scale), |o| (o.1, Some(o.0), (-leaves::RULER / o.2, -leaves::RULER / o.2), o.2))
}

/// Shows the model the draft that is on the page. They see it already and can say yes at any moment: nothing waits.
#[inline(never)]
fn check(app: &mut App, host: &mut dyn Host, mut a: Asking, text: &str, page: Id, scale: f64, items: &[Item], next: Check) {
    let Some((w, h)) = app.st.editor_pages.rows.iter().find(|r| r.id == page).map(|r| (r.w, r.h)) else { return };
    let same = page == a.page;
    let m = leaves::RULER;
    let corner = if same { (a.x, a.y) } else { (-m / scale, -m / scale) };
    let st = &app.st.agent;
    let mut ghosts = st.ghosts.clone();
    ghosts.iter_mut().for_each(|g| shift(g, (-st.origin.0, -st.origin.1)));
    let mut places = String::new();
    for (i, item) in items.iter().enumerate() {
        let of: Vec<Ghost> = ghosts.iter().filter(|g| g.group == st.base + i).cloned().collect();
        if let (Item::Text { text, .. }, false) = (item, of.is_empty()) {
            let b = ink::bounds(&of);
            places += &format!(" {} takes x {:.0} to {:.0}, y {:.0} to {:.0}.", json_str(&text.chars().take(40).collect::<String>()), (b[0] - corner.0) * scale, (b[2] - corner.0) * scale, (b[1] - corner.1) * scale, (b[3] - corner.1) * scale);
        }
    }
    let (pw, ph) = if same { (a.ask.w as f64, a.ask.h as f64) } else { ((w * scale).floor() + m, (h * scale).floor() + m) };
    let color = st.color.clone().unwrap_or(Color::Hex(0x8c97b8));
    // Corrections come in the pixels of this picture.
    (a.page, a.x, a.y, a.scale, a.leaves, a.picture) = (page, corner.0, corner.1, scale, None, None);
    (a.ask.w, a.ask.h, a.check, a.again) = (pw as u32, ph as u32, Some(next), talk::Again::default());
    app.st.agent.asking = Some(a);
    moves(app, host);
    leaves::check(app, host, text, page, leaves::Trial { ghosts, color, y: corner.1 + m / scale, scale, w: pw, h: ph, places });
}

/// It has looked at its draft: `None`, or anything but a corrected draft, leaves it as it is.
fn looked(app: &mut App, host: &mut dyn Host, text: Option<&str>) {
    let Some(mut a) = app.st.agent.asking.take() else { return };
    let files = std::mem::take(&mut a.files);
    let turns = files.turns.clone();
    files::close(app, host, files);
    a.files.turns = turns;
    let Some(c) = a.check.take().filter(|c| if c.how.draft { draft::drafting(app) } else { app.st.agent.page == a.page && !app.st.agent.ghosts.is_empty() }) else { return };
    match text.and_then(|t| Some((t, talk::reply(t).filter(|r| !r.items.is_empty())?))) {
        Some((t, r)) => {
            let items: Vec<Item> = r.items.into_iter().map(|i| i.moved((a.x, a.y), a.scale)).collect();
            let c = Check { how: How { exact: true, size: r.size, ..c.how }, every: c.every || r.every, ..c };
            if !c.how.draft {
                // Other words would be a second answer to the same question.
                let names = |i: &mut dyn Iterator<Item = String>| { let mut v: Vec<String> = i.collect(); v.sort_unstable(); v };
                let st = &app.st.agent;
                if names(&mut items.iter().map(part_name)) != names(&mut st.parts.iter().filter(|p| p.0 >= st.base).map(|p| p.1.clone())) {
                    return;
                }
                write(app, host, a.page, &items, c.how);
                return;
            }
            offer(app, host, a, t, items, c);
        }
        None if c.sure => draft::yes(app, host),
        None => {}
    }
}

/// Shows a draft with its question, and then to the model.
fn offer(app: &mut App, host: &mut dyn Host, a: Asking, text: &str, items: Vec<Item>, c: Check) {
    let (page, scale) = (a.page, a.scale);
    let Some(shown) = draft::propose(app, host, page, items, &c.question, c.every, c.how) else { return };
    app.st.agent.offered = c.offer;
    // A statement on the lines of the page needs no second look.
    if c.seen < CHECKS && !(c.offer && loose(&shown)) {
        check(app, host, a, text, page, scale, &shown, Check { seen: c.seen + 1, ..c });
    } else if c.sure {
        draft::yes(app, host);
    }
}

/// What is printed on the page, or on one with the same template.
fn map(app: &App, page: Id) -> Option<&ruling::Map> {
    let st = &app.st.agent.ruling;
    st.of(page).or_else(|| {
        let doc = &session::get(app)?.doc;
        let look = |p: Id| doc.pages.get(&p).map(|p| (p.template.v, p.size.v, p.background.v));
        let own = look(page).filter(|l| l.2 == Background::Template)?;
        app.st.editor_pages.rows.iter().filter(|r| look(r.id) == Some(own)).find_map(|r| st.of(r.id))
    })
}

type Composed = (Vec<Ghost>, Vec<live::Piece>, Vec<(f64, f64)>, bool);
fn composed(app: &App, page: Id, (w, h): (f64, f64), items: &[Item], how: How, from: usize, kept: &[Ghost]) -> Composed {
    let Some(s) = session::get(app) else { return Composed::default() };
    let size = ink::letter(&s.doc, page) * if how.size > 0.0 { how.size } else { 1.0 };
    let st = &app.st.agent;
    // The words that stay of an answer before are whole boxes too: nothing goes between their lines.
    let of = |g: usize| ink::bounds(&kept.iter().filter(|k| k.group == g).cloned().collect::<Vec<_>>());
    let old = st.parts.iter().filter(|p| p.0 < st.base && p.1.starts_with('"') && kept.iter().any(|k| k.group == p.0)).map(|p| of(p.0));
    let areas = st.pieces.iter().filter(|_| !kept.is_empty()).map(|p| p.area).chain(old).collect();
    ink::compose_at(&ink::Paper { doc: Some((&s.doc, page)), w, h, size, pen: pen(app).1, seed: how.seed, draft: how.draft, exact: how.exact, from, base: app.st.agent.base, kept: (kept, areas), seen: st.screen.filter(|s| s.0 == page && !how.draft && !how.exact).map(|s| s.1), map: map(app, page) }, items)
}

/// What they said while something else was being answered.
fn go_on_with(app: &mut App, host: &mut dyn Host, words: Option<String>) {
    if app.st.agent.halted {
        app.st.agent.later_clips.clear();
        return;
    }
    app.st.agent.after = true;
    if let Some(w) = words {
        ask(app, host, w, true);
    }
    for clip in std::mem::take(&mut app.st.agent.later_clips) {
        ask_clip(app, host, clip);
    }
    app.st.agent.after &= spoke(app) && app.st.agent.asking.is_none();
}

/// The answer; then what they said meanwhile gets its turn.
fn done(app: &mut App, host: &mut dyn Host, text: Result<String, String>) {
    let later = app.st.agent.later.take();
    let failed = text.is_err();
    finish(app, host, text);
    app.sched.timer(host.out(), T_LEARN, 9000.0);
    let spoken = app.st.agent.spoken;
    if failed && !spoken {
        if let Some(words) = later {
            let typed = std::mem::take(&mut app.st.agent.typed);
            app.st.agent.said = Some(if typed.is_empty() { words } else { typed + " " + &words });
            give_back(app, host);
            return;
        }
    }
    go_on_with(app, host, later);
}

#[inline(never)]
fn finish(app: &mut App, host: &mut dyn Host, text: Result<String, String>) {
    let gone = rubbed(app);
    let Some(mut a) = app.st.agent.asking.take() else { return };
    let reply = text.as_deref().ok().and_then(talk::reply);
    // Before what it looked up is let go: the pane keeps the open PDF.
    let show = reply.as_ref().and_then(|r| r.show.as_ref()).and_then(|(id, page)| Some((a.files.take(id)?, *page)));
    let turns = a.files.turns.clone();
    files::close(app, host, std::mem::take(&mut a.files));
    show_state(app, host);
    let tapped = std::mem::take(&mut app.st.agent.tapped);
    let text = match text {
        Ok(t) => t,
        Err(why) => {
            // An automatic question that fails says so once.
            let now = host.now();
            if tapped || app.st.agent.told != why || now - app.st.agent.told_at > TOLD {
                shell::toast(app, host, &why);
                app.st.agent.told_at = now;
            }
            app.st.agent.told = why;
            give_back(app, host);
            return;
        }
    };
    app.st.agent.told.clear();
    let st = &mut app.st.agent;
    // They went on by themselves while it was looked up.
    let late = reply.as_ref().is_some_and(|r| r.offer) && st.last > a.at && st.fresh.is_some_and(|f| f.0 != a.page || f.2 - a.ink > MORE);
    if st.last <= a.at {
        st.fresh = None;
    } else if reply.as_ref().is_some_and(|r| !r.items.is_empty() || !r.notes.is_empty()) {
        // What it has answered is not asked again with what they wrote meanwhile.
        st.fresh = st.newer.take();
    }
    if app.st.agent.fresh.is_some() && auto(app) {
        arm(app, host, PAUSE); // they went on writing while it was thinking
    }
    if late {
        return;
    }
    let mut said = app.st.agent.said.take();
    if !a.ask.clips.is_empty() {
        app.st.agent.clips.clear();
        let heard = reply.as_ref().map_or(String::new(), |r| r.heard.trim().to_string());
        let idle = reply.as_ref().is_some_and(|r| r.items.is_empty() && r.acts.is_empty() && r.select.is_empty() && r.go.is_none() && r.erase == (false, false) && r.show.is_none());
        // A yes, a no or "a little higher" is for the draft that waits; the rest of the orders only if the model did nothing.
        if let Some(order) = words::order(&heard, app.st.agent.wait.is_some()).filter(|_| idle || app.st.agent.wait.is_some()) {
            credits(app, host);
            return draft::obey(app, host, order);
        }
        if idle && words::deeds(&heard, deeds::selected(app)).is_some_and(|d| deeds::obey(app, host, d)) {
            return credits(app, host);
        }
        said = Some(said.map_or(String::new(), |s| s + " ") + if heard.is_empty() { "(something that you did not write down)" } else { &heard });
    }
    let granted = std::mem::take(&mut app.st.agent.granted);
    credits(app, host);
    let reply = reply.unwrap_or_else(|| {
        // Plain words instead of the asked form: below the writing they answer.
        let at = a.ask.fresh.map_or((a.ask.w as f64 * 0.1, a.ask.h as f64 * 0.4), |f| (f[0], f[3] + a.ask.line * 0.4));
        let plain: String = text.trim().chars().take(400).collect();
        let items = if text.contains('{') { Vec::new() } else { vec![Item::Text { text: plain, x: at.0, y: at.1, fit: None, tint: None }] };
        talk::Reply { items, ..talk::Reply::default() }
    });
    let mut answer = told(&reply.items);
    if let Some(((file, _), page)) = &show {
        answer += &format!(" (opened \"{}\" at page {page})", file.name);
    }
    if !reply.notes.is_empty() {
        answer += " (notes on the file)";
    }
    // Into the document only what they asked for with words, and never by itself.
    let write_it = reply.write.clone().filter(|_| (said.is_some() || reply.offer) && !reply.items.is_empty());
    if write_it.is_some() {
        answer += if reply.offer { " (offered to write this in their notebook)" } else { " (a draft for their notebook)" };
    }
    if reply.erase != (false, false) {
        answer += " (rubbed out your writing)";
    }
    let said_so = said.is_some();
    let did = if said_so { deeds::follow(app, host, &a, &reply) } else { String::new() };
    answer += &did;
    let read = said.map_or(reply.read, |s| format!("(said) {}", s.chars().take(600).collect::<String>()));
    let doc = session::doc_id(app).to_string();
    for note in &reply.note {
        desk::note(host, &doc, note);
    }
    if !read.is_empty() || !answer.is_empty() {
        past::add(host, &doc, past::Turn { page: a.page.hex(), read, said: answer }, &text);
    }
    if reply.erase.0 {
        draft::drop(app, host);
        clear(app, host);
    }
    if reply.erase.1 {
        beside::wipe(app, host, false);
    }
    if let Some(language) = reply.language.filter(|_| app.st.agent.link.as_ref().is_some_and(|l| l.voice.is_empty())) {
        speak(app, host, language);
    }
    if let Some(on) = reply.mine.filter(|_| said_so) {
        letter::want(app, host, on);
    }
    let quiet = !did.is_empty() || reply.erase != (false, false) || reply.mine.is_some() || reply.remember.is_some() || !reply.forget.is_empty() || !reply.note.is_empty();
    draft::learn(app, host, a.page, reply.remember, &reply.forget);
    let there = show.is_some() || app.st.agent.beside.is_some() && !reply.notes.is_empty();
    if there {
        let ink = pen(app);
        let page = show.as_ref().map(|s| s.1).or(reply.notes.first().map(|n| n.0)).unwrap_or(1);
        let ink = (ink::tone(&ink.0), ink.1);
        // What it wrote there is in the picture of a page whose longest side is `files::SIDE`.
        match show {
            Some(((file, pdf), _)) => beside::open(app, host, file, page, reply.notes, ink, pdf),
            None => beside::annotate(app, host, page, reply.notes, ink),
        }
        beside::aim(app, host, reply.zoom);
    }
    if gone && reply.write.is_none() {
        return;
    }
    if !tapped {
        let none = reply.items.is_empty() && !there && !quiet;
        app.st.agent.notes = if none { app.st.agent.notes.saturating_add(1) } else { 0 };
    } else {
        app.st.agent.notes = 0;
    }
    if reply.items.is_empty() {
        // The microphone also hears what is not for it.
        if tapped && !there && !quiet && !app.st.agent.spoken {
            shell::toast(app, host, "Nothing to add here.");
        }
        return;
    }
    let mut seed = [0u8; 8];
    host.random(&mut seed);
    let seed = if a.shown > 0 { app.st.agent.seed } else { u64::from_le_bytes(seed) };
    let how = How { seed, draft: write_it.is_some(), exact: false, size: reply.size };
    app.st.agent.keep = if a.shown == 0 { kept(app, &reply.keep) } else { None };
    let Some(question) = write_it else {
        let items: Vec<Item> = reply.items.into_iter().map(|i| i.moved((a.x, a.y), a.scale)).collect();
        write(app, host, a.page, &items, how);
        // Words in a box or a gap get a second look, which nobody waits for. It costs as much as the question: marks
        // are fitted to the ink by the app, and notes find their own place.
        if items.iter().any(|i| matches!(i, Item::Text { fit: Some(_), .. })) && !app.st.agent.ghosts.is_empty() {
            let (page, scale) = (a.page, a.scale);
            a.files.turns = turns;
            check(app, host, a, &text, page, scale, &items, Check { how, seen: CHECKS, question: String::new(), every: false, sure: false, offer: false });
        }
        return;
    };
    let (page, other, at, scale) = target(app, &a, reply.page);
    if let Some(i) = other {
        viewport::go_to_page(app, host, i);
    }
    let items = reply.items.into_iter().map(|i| i.moved(at, scale)).collect();
    (a.page, a.x, a.y, a.scale) = (page, at.0, at.1, scale);
    a.files.turns = turns;
    if other.is_some() {
        (a.ask.w, a.ask.h) = app.st.editor_pages.rows.iter().find(|r| r.id == page).map_or((0, 0), |r| ((r.w * scale + leaves::RULER) as u32, (r.h * scale + leaves::RULER) as u32));
    }
    offer(app, host, a, &text, items, Check { how, seen: 0, question, every: reply.every, sure: granted && !reply.offer, offer: reply.offer });
}

/// An answer in words, whole, for the conversation: what it asked them must not be lost when it leaves the page.
#[inline(never)]
fn told(items: &[Item]) -> String {
    let mut all: Vec<String> = items.iter().map(|i| match i {
        Item::Text { text, .. } => text.clone(),
        Item::Cover { label, text, .. } => format!("(under the cover \"{label}\": {text})"),
        Item::Live(_) => "(a drawing to move)".into(),
        _ => "(a drawing)".into(),
    }).collect();
    all.dedup();
    all.join(" / ").chars().take(2500).collect()
}

/// The pen they wrote with last: its colour and width.
fn pen(app: &App) -> (Color, f64) {
    let (color, width) = app.st.agent.pen.clone().unwrap_or_else(|| {
        let i = &app.st.editor_input;
        if i.tool == input::Tool::Pen { (Color::parse(i.color), i.width) } else { (Color::Hex(0x002fd9), 2.0) }
    });
    (color, width.clamp(1.0, 3.0))
}

/// Writes an answer on `page` in place of the one before; returns the corners of its texts. `draft`: for the document.
fn write(app: &mut App, host: &mut dyn Host, page: Id, items: &[Item], how: How) -> Vec<(f64, f64)> {
    letter::wear(app, host);
    // The same answer with more items goes on where it was.
    let st = &app.st.agent;
    let from = if !how.draft && st.page == page && st.how == how && !st.ghosts.is_empty() { st.items } else { 0 };
    let keeps = from == 0 && stays(app, page, how);
    let on = from > 0 || keeps;
    if keeps {
        // The canvas is drawn anew without what goes.
        drop_sheet(app, host);
        let st = &mut app.st.agent;
        if !how.exact {
            st.base = st.ghosts.iter().map(|g| g.group + 1).max().unwrap_or(0).max(st.base);
        }
        (st.old, st.by, st.held) = (None, (0.0, 0.0), None);
    } else if from == 0 {
        clear(app, host);
        app.st.agent.base = 0;
        let old = app.st.agent.old.take().filter(|o| o.0 == page && !how.draft && !how.exact);
        app.st.agent.by = old.filter(|_| loose(items)).map_or((0.0, 0.0), |o| back(o.1, items));
    }
    let by = if how.exact || how.draft { (0.0, 0.0) } else { app.st.agent.by };
    let moved: Vec<Item>;
    let items = if by == (0.0, 0.0) { items } else {
        let about = |n: usize| matches!(items.get(n + 1), Some(Item::Link(..)));
        moved = items.iter().cloned().enumerate().map(|(n, i)| if loose(std::slice::from_ref(&i)) && !about(n) { i.moved(by, 1.0) } else { i }).collect();
        &moved
    };
    let st = &mut app.st.agent;
    st.loose = !how.draft && loose(items) && (from == 0 && !keeps || st.loose);
    let there: Vec<usize> = st.ghosts.iter().map(|g| g.group).collect();
    st.parts.retain(|p| p.0 < st.base + from && there.contains(&p.0));
    st.parts.extend(items.iter().enumerate().skip(from).map(|(i, item)| (st.base + i, part_name(item))));
    let Some(paper) = app.st.editor_pages.rows.iter().find(|r| r.id == page).map(|r| (r.w, r.h)) else { return Vec::new() };
    let color = pen(app).0;
    let old = app.st.agent.origin;
    let mut kept = if on { std::mem::take(&mut app.st.agent.ghosts) } else { Vec::new() };
    kept.iter_mut().for_each(|g| shift(g, (-old.0, -old.1)));
    let (mut ghosts, mut pieces, mut spots, crowded) = composed(app, page, paper, items, how, from, &kept);
    let anew = crowded && from > 0;
    if anew {
        // It arrives bit by bit, and what came now has no room after the rest: all of it takes a better place.
        let base = app.st.agent.base;
        kept.retain(|g| g.group < base);
        app.st.agent.pieces.retain(|p| p.group < base);
        (ghosts, pieces, spots, _) = composed(app, page, paper, items, how, 0, &kept);
        ghosts.iter_mut().filter(|g| g.group < base + from).for_each(|g| g.shown = g.xy.len() / 2);
        drop_sheet(app, host);
    }
    if on {
        let fresh = !ghosts.is_empty();
        kept.append(&mut ghosts);
        ghosts = kept;
        let mut parts = std::mem::take(&mut app.st.agent.pieces);
        for g in parts.iter_mut().filter_map(|p| if let Kind::Cover(under) = &mut p.kind { Some(under) } else { None }).flatten() {
            shift(g, (-old.0, -old.1));
        }
        parts.append(&mut pieces);
        pieces = parts;
        if !fresh {
            // Nothing more to write.
            ghosts.iter_mut().for_each(|g| shift(g, old));
            for g in pieces.iter_mut().filter_map(|p| if let Kind::Cover(under) = &mut p.kind { Some(under) } else { None }).flatten() {
                shift(g, old);
            }
            (app.st.agent.ghosts, app.st.agent.pieces, app.st.agent.items) = (ghosts, pieces, items.len());
            if keeps {
                page_shown(app, host, page);
            }
            show_state(app, host);
            return spots;
        }
    }
    if ghosts.is_empty() {
        return Vec::new();
    }
    if how.draft {
        pieces.clear(); // as it will stay on paper
    }
    let mut b = inner(&ghosts, &pieces);
    let was = app.st.agent.extent;
    let fits = from > 0 && !anew && b[0] >= old.0 && b[1] >= old.1 && b[2] <= old.0 + was.0 && b[3] <= old.1 + was.1;
    // More may come: with some room around it the canvas need not grow with every word.
    if app.st.agent.asking.is_some() {
        b = [(b[0] - ROOM).max(0.0).min(b[0]), (b[1] - ROOM).max(0.0).min(b[1]), (b[2] + ROOM).min(paper.0).max(b[2]), (b[3] + ROOM).min(paper.1).max(b[3])];
    }
    if fits {
        b = [old.0, old.1, old.0 + was.0, old.1 + was.1];
    }
    let mut length = 0.0;
    for g in pieces.iter_mut().filter_map(|p| if let Kind::Cover(under) = &mut p.kind { Some(under) } else { None }).flatten() {
        shift(g, (b[0], b[1]));
    }
    for g in &mut ghosts {
        shift(g, (b[0], b[1]));
        if g.shown < g.p.len() {
            length += g.xy.windows(4).step_by(2).map(|q| ihn_core::jsmath::hypot(q[2] - q[0], q[3] - q[1])).sum::<f64>();
        }
    }
    let still = app.cfg.has(mode::REDUCED_MOTION);
    let st = &mut app.st.agent;
    if from == 0 {
        st.answers += 1;
        st.color = Some(ink::tone(&color));
    }
    (st.page, st.origin, st.ghosts, st.how, st.items) = (page, (b[0], b[1]), ghosts, how, items.len());
    st.extent = (b[2] - b[0], b[3] - b[1]);
    if !still {
        let first = st.base + from;
        for p in pieces.iter_mut().filter(|p| p.group >= first) {
            p.left = if matches!(&p.kind, Kind::Live(l) if l.run.is_some()) { BY_ITSELF } else { 0.0 };
        }
    }
    st.clock = pieces.iter().any(|p| p.left > 0.0).then_some(f64::NAN);
    st.pieces = pieces;
    if still {
        st.ghosts.iter_mut().for_each(|g| g.shown = g.p.len());
    } else {
        // The pen that is writing goes on without a stop.
        st.writing = Some((st.writing.map_or(f64::NAN, |w| w.0), SPEED.max(length / LONGEST)));
        app.sched.frame(host.out(), Mod::Agent);
    }
    if !fits || app.st.agent.sheet.is_none() || still {
        page_shown(app, host, page);
    }
    show_state(app, host);
    spots
}

/// Whether parts of what is on `page` stay with the answer that is about to be written; what does not goes.
fn stays(app: &mut App, page: Id, how: How) -> bool {
    let st = &mut app.st.agent;
    let keep = st.keep.take();
    if how.draft || st.page != page || st.ghosts.is_empty() || matches!(st.wait, Some(draft::Wait::Draft { .. })) {
        return false;
    }
    let base = st.base;
    let ok = |g: usize| if how.exact { g < base } else { keep.as_ref().is_some_and(|k| k.contains(&g)) };
    if !st.ghosts.iter().any(|g| ok(g.group)) {
        return false;
    }
    st.ghosts.retain(|g| ok(g.group));
    st.pieces.retain(|p| ok(p.group));
    st.ghosts.iter_mut().for_each(|g| g.shown = g.p.len());
    true
}

/// The parts on the page as the model was told them, each with its group.
fn parts(app: &App) -> Vec<(usize, String)> {
    let st = &app.st.agent;
    st.parts.iter().filter(|p| st.ghosts.iter().any(|g| g.group == p.0)).cloned().collect()
}

/// The parts that it wants to keep, by the numbers that it was told.
fn kept(app: &App, keep: &Option<Vec<usize>>) -> Option<Vec<usize>> {
    let all = parts(app);
    keep.as_ref().map(|k| if k.is_empty() { all.iter().map(|p| p.0).collect() } else { k.iter().filter_map(|n| Some(all.get(n.checked_sub(1)?)?.0)).collect() })
}

fn part_name(i: &Item) -> String {
    let words = |t: &str| json_str(&t.chars().take(50).collect::<String>());
    match i {
        Item::Text { text, .. } => words(text),
        Item::Cover { label, .. } => format!("the cover {}", words(label)),
        Item::Live(_) => "a drawing to move".into(),
        Item::Circle(..) | Item::Around(..) => "a circle".into(),
        Item::Under(..) => "a line under something".into(),
        Item::Path { head: true, .. } | Item::Link(..) => "an arrow".into(),
        Item::Path { .. } => "a line".into(),
    }
}

/// Room around an answer that is arriving, in units of the page.
const ROOM: f64 = 90.0;

/// The box of all its ink, what is under a cover too.
fn inner(ghosts: &[Ghost], pieces: &[Piece]) -> [f64; 4] {
    let mut b = ink::bounds(ghosts);
    for p in pieces {
        let mut more = vec![[p.area[0] - 12.0, p.area[1] - 12.0, p.area[2] + 12.0, p.area[3] + 12.0]];
        if let Kind::Cover(under) = &p.kind {
            more.push(ink::bounds(under));
        }
        for o in more {
            b = [b[0].min(o[0]), b[1].min(o[1]), b[2].max(o[2]), b[3].max(o[3])];
        }
    }
    b
}

fn shift(g: &mut Ghost, by: (f64, f64)) {
    for q in g.xy.chunks_exact_mut(2) {
        q[0] -= by.0;
        q[1] -= by.1;
    }
}

// ---- its parts that react to touch ------------------------------------------------------------------------------

/// Draws a part again after one of its values changed.
fn refresh(app: &mut App, i: usize) {
    let st = &mut app.st.agent;
    let Some(p) = st.pieces.get(i) else { return };
    let mut fresh = p.strokes();
    for g in &mut fresh {
        shift(g, st.origin);
        g.shown = g.p.len();
    }
    st.ghosts.retain(|g| g.group != p.group);
    st.ghosts.append(&mut fresh);
}

/// A pointer came down on `page`. Whether it took hold of a part of the answer: then it does not write or scroll.
pub fn grab(app: &mut App, host: &mut dyn Host, page: Id, canvas: Node, pointer: i32, at: (f64, f64), size: (f64, f64)) -> bool {
    let st = &mut app.st.agent;
    if st.pieces.is_empty() || st.page != page || st.held.is_some() {
        return false;
    }
    let r = host.rect(canvas);
    let view = (r.x, r.y, size.0 / r.w.max(1.0), size.1 / r.h.max(1.0));
    let (x, y) = ((at.0 - view.0) * view.2, (at.1 - view.1) * view.3);
    let over = |a: &[f64; 4]| x >= a[0] - 4.0 && x <= a[2] + 4.0 && y >= a[1] - 4.0 && y <= a[3] + 4.0;
    let Some((piece, hit)) = st.pieces.iter().enumerate().find_map(|(i, p)| match &p.kind {
        Kind::Live(l) => l.hit(x, y).map(|h| (i, Some(h))),
        Kind::Cover(_) => over(&p.area).then_some((i, None)),
    }) else { return false };
    st.held = Some(Held { pointer, canvas, piece, hit, from: (x, y), away: false, view });
    host.out().pointer_capture(canvas, pointer, true);
    drag(app, host, at.0, at.1);
    true
}

pub fn holds(app: &App, pointer: i32) -> bool { app.st.agent.held.as_ref().is_some_and(|h| h.pointer == pointer) }

/// The tip that holds a part is at `(x, y)` of the window.
pub fn drag(app: &mut App, host: &mut dyn Host, x: f64, y: f64) {
    let st = &mut app.st.agent;
    let Some(h) = st.held.as_mut() else { return };
    let (x, y) = ((x - h.view.0) * h.view.2, (y - h.view.1) * h.view.3);
    h.away |= ihn_core::jsmath::hypot(x - h.from.0, y - h.from.1) > 12.0;
    let (i, Some(Hit::Value(v))) = (h.piece, h.hit) else { return };
    let Some(p) = st.pieces.get_mut(i) else { return };
    let Kind::Live(l) = &mut p.kind else { return };
    let ran = l.run == Some(v) && std::mem::take(&mut p.left) > 0.0;
    if l.slide(v, x) || ran {
        // Drawn once for all the moves of a frame.
        st.stale = Some(i);
        app.sched.frame(host.out(), Mod::Agent);
    }
}

/// The pointer left. `tap`: it went up by itself; otherwise the contact was cancelled.
pub fn let_go(app: &mut App, host: &mut dyn Host, tap: bool) {
    let Some(h) = app.st.agent.held.take() else { return };
    host.out().pointer_capture(h.canvas, h.pointer, false);
    if !tap || h.away {
        return;
    }
    let st = &mut app.st.agent;
    match h.hit {
        Some(Hit::Play) => {
            if let Some(p) = st.pieces.get_mut(h.piece) {
                p.left = if p.left > 0.0 { 0.0 } else { BY_ITSELF };
                st.stale = Some(h.piece);
                st.clock = Some(f64::NAN);
            }
        }
        None if h.piece < st.pieces.len() => {
            let p = st.pieces.remove(h.piece);
            st.ghosts.retain(|g| g.group != p.group);
            if let Kind::Cover(mut under) = p.kind {
                let still = app.cfg.has(mode::REDUCED_MOTION);
                under.iter_mut().for_each(|g| g.shown = if still { g.p.len() } else { 0 });
                st.ghosts.append(&mut under);
                if !still {
                    st.writing = Some((f64::NAN, SPEED));
                }
            }
            redraw(app, host);
        }
        _ => return,
    }
    app.sched.frame(host.out(), Mod::Agent);
}

/// A frame of the parts: what was moved, and what moves by itself.
fn play(app: &mut App, host: &mut dyn Host, t: f64) {
    let writes = input::contact(app).is_some();
    let st = &mut app.st.agent;
    let mut changed: Vec<usize> = st.stale.take().into_iter().collect();
    if let (Some(then), None, true) = (st.clock, st.writing, st.sheet.is_some()) {
        // The pen comes first: while it writes they wait.
        let ms = if then.is_nan() || writes { 0.0 } else { (t - then).clamp(0.0, 60.0) };
        for (i, p) in st.pieces.iter_mut().enumerate().filter(|(_, p)| p.left > 0.0) {
            if let (Kind::Live(l), true) = (&mut p.kind, ms > 0.0) {
                l.advance(ms);
                p.left = (p.left - ms).max(0.0);
                if !changed.contains(&i) {
                    changed.push(i);
                }
            }
        }
        st.clock = st.pieces.iter().any(|p| p.left > 0.0).then_some(t);
    }
    let on = st.clock.is_some() && st.writing.is_none() && st.sheet.is_some();
    if !changed.is_empty() {
        changed.into_iter().for_each(|i| refresh(app, i));
        redraw(app, host);
    }
    if on {
        app.sched.frame(host.out(), Mod::Agent);
    }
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
    let (w, h) = (app.st.agent.extent.0.max(1.0), app.st.agent.extent.1.max(1.0));
    let px = ((w * scale).ceil() as u32, (h * scale).ceil() as u32);
    let node = host.out().insert_html(
        wrapper,
        Node::NONE,
        &format!("<canvas class=\"agent-ink\" aria-hidden=\"true\" width=\"{}\" height=\"{}\" style=\"left: {}px; top: {}px; width: {}px; height: {}px;\"></canvas>", px.0, px.1, num(x), num(y), num(px.0 as f64 / scale), num(px.1 as f64 / scale)),
    );
    let surf = pages::with_gfx(app, |_, g| g.cmds.bind(node.0));
    app.st.agent.sheet = Some(Sheet { node, surf, px, scale });
    redraw(app, host);
    if app.st.agent.pieces.iter().any(|p| p.left > 0.0) {
        app.st.agent.clock = Some(f64::NAN);
        app.sched.frame(host.out(), Mod::Agent);
    }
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
    StrokeRef { tool: Tool::Pen, color: g.color.as_ref().map_or(color, |c| &c.1), width: g.width, xy: &g.xy[..2 * points], p: Some(&g.p[..points]), bounds: [0.0; 4], key: None }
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
        if app.st.agent.clock.is_some() {
            app.sched.frame(host.out(), Mod::Agent);
        }
    }
}

/// Removes the companion's writing.
fn clear(app: &mut App, host: &mut dyn Host) {
    drop_sheet(app, host);
    let st = &mut app.st.agent;
    st.ghosts.clear();
    st.pieces.clear();
    (st.held, st.clock, st.stale) = (None, None, None);
    st.writing = None;
    st.page = Id::NONE;
    if draft::drafting(app) {
        app.st.agent.wait = None;
    }
    show_state(app, host);
}

/// The eraser swept through `xy` (from its last position) with radius `r`: the words or drawings it touches go.
pub fn erase(app: &mut App, host: &mut dyn Host, page: Id, from: (f64, f64), xy: &[f64], r: f64) {
    if app.st.agent.ghosts.is_empty() || app.st.agent.page != page || xy.is_empty() {
        return;
    }
    let mut path = Vec::with_capacity(xy.len() + 2);
    path.extend_from_slice(&[from.0, from.1]);
    path.extend_from_slice(xy);
    rub(app, host, &path, r, true);
}

/// `all`: also its drawings with values and covers; the pen can write over those.
fn rub(app: &mut App, host: &mut dyn Host, path: &[f64], r: f64, all: bool) {
    let (ox, oy) = app.st.agent.origin;
    let mut hit: Vec<usize> = Vec::new();
    let b = geom::bounds(path);
    for g in app.st.agent.ghosts.iter().filter(|g| g.shown > 0) {
        let s = geom::bounds(&g.xy);
        if hit.contains(&g.group) || !all && app.st.agent.pieces.iter().any(|p| p.group == g.group) || s[0] + ox > b[2] + r || s[2] + ox < b[0] - r || s[1] + oy > b[3] + r || s[3] + oy < b[1] - r {
            continue;
        }
        if path.windows(4).step_by(2).any(|q| geom::polyline_hit(&g.xy, &Sweep { x0: q[0] - ox, y0: q[1] - oy, x1: q[2] - ox, y1: q[3] - oy }, r)) {
            hit.push(g.group);
        }
    }
    if hit.is_empty() {
        return;
    }
    let st = &mut app.st.agent;
    st.ghosts.retain(|g| !hit.contains(&g.group));
    st.pieces.retain(|p| !hit.contains(&p.group));
    (st.held, st.stale) = (None, None);
    if app.st.agent.ghosts.is_empty() {
        clear(app, host);
    } else {
        redraw(app, host);
    }
}

/// The notebook was closed.
fn reset(app: &mut App, host: &mut dyn Host) {
    aurora::close(app, host);
    stop_asking(app, host);
    clear(app, host);
    beside::close(app, host);
    close_panel(app, host);
    let st = &mut app.st.agent;
    st.fresh = None;
    st.tapped = false;
    st.said = None;
    st.clips.clear();
    st.pen = None;
    (st.granted, st.stamping, st.greeted) = (false, false, false);
    if std::mem::take(&mut st.armed) {
        app.sched.clear(host.out(), T_PAUSE);
    }
}

// ---- the panel --------------------------------------------------------------------------------------------------

fn button(app: &mut App, host: &mut dyn Host) {
    if app.st.agent.link.is_none() {
        open_settings(app, host);
    } else if app.st.agent.panel {
        close_panel(app, host);
    } else {
        open_panel(app, host);
    }
}

fn open_panel(app: &mut App, host: &mut dyn Host) {
    if view::read_only(app) {
        return;
    }
    show_link(app, host);
    let top = toolbar::top_offset(app, host) + 12.0;
    let out = host.out();
    out.style(Ui::AGENT_PANEL, "top", Some(&format!("{}px", num(top))));
    out.class(Ui::AGENT_PANEL, "visible", true);
    out.attr(Ui::AGENT_PANEL, "aria-hidden", Some("false"));
    app.st.agent.panel = true;
    // What stopped it may be solved by now.
    (app.st.agent.halted, app.st.agent.notes) = (false, 0);
    if !app.st.agent.link.as_ref().is_some_and(|l| l.mute) {
        turn_on(app, host);
    }
    show_state(app, host);
    credits(app, host);
    if let Some(page) = pages::active_index(app).and_then(|i| pages::order(app).get(i).copied()) {
        ruling::see(app, host, page);
    }
    app.sched.timer(host.out(), T_LEARN, 6000.0);
}

fn close_panel(app: &mut App, host: &mut dyn Host) {
    if !std::mem::take(&mut app.st.agent.panel) {
        return;
    }
    app.st.agent.on = false;
    hush(app, host);
    app.st.agent.unread.clear();
    app.st.agent.later_clips.clear();
    app.st.agent.clips.clear();
    let read = std::mem::take(&mut app.st.agent.read_req);
    if read != 0 {
        fx::fetch_abort(host.out(), read);
    }
    // Closed, it writes nothing more; what is there stays, unless it is a draft.
    stop_asking(app, host);
    (app.st.agent.tapped, app.st.agent.said) = (false, None);
    draft::drop(app, host);
    show_more(app, host, false);
    let out = host.out();
    out.blur(Ui::AGENT_SAY);
    out.class(Ui::AGENT_PANEL, "visible", false);
    out.attr(Ui::AGENT_PANEL, "aria-hidden", Some("true"));
}

fn show_more(app: &mut App, host: &mut dyn Host, on: bool) {
    app.st.agent.more = on;
    let out = host.out();
    out.class(Ui::AGENT_PANEL, "more", on);
    out.attr(Ui::AGENT_MORE, "aria-expanded", Some(if on { "true" } else { "false" }));
    if on {
        letter::wear(app, host);
    }
}

/// Shows what it is doing.
fn show_state(app: &mut App, host: &mut dyn Host) {
    dots::refresh(app, host);
    let st = &app.st.agent;
    let (thinking, listening) = (thinks(app) || st.read_req != 0, st.on && st.hearing);
    let out = host.out();
    out.class(Ui::BTN_AGENT, "thinking", thinking);
    out.attr(Ui::BTN_AGENT, "aria-busy", thinking.then_some("true"));
    if !st.panel {
        return;
    }
    out.class(Ui::AGENT_PANEL, "asks", st.wait.is_some());
    out.class(Ui::AGENT_PANEL, "thinking", thinking);
    out.class(Ui::AGENT_PANEL, "listening", listening);
    out.class(Ui::AGENT_PANEL, "talking", listening && st.talking);
    out.class(Ui::AGENT_PANEL, "words", matches!(st.wait, Some(draft::Wait::Greet(_))));
    out.attr(Ui::AGENT_MIC, "aria-pressed", Some(if st.on { "true" } else { "false" }));
    out.class(Ui::AGENT_MIC, "hidden", st.deaf);
    let doing = st.asking.as_ref().filter(|_| thinking).and_then(|a| files::doing(&a.files).or(a.leaves.as_ref().and_then(leaves::doing)));
    let learns = letter::doing(app).filter(|_| !thinking);
    out.attr(Ui::AGENT_SAY, "placeholder", Some(doing.as_ref().or(learns.as_ref()).map_or("Ask anything", |d| d)));
    aurora::wake(app, host);
}

fn turn_on(app: &mut App, host: &mut dyn Host) {
    let st = &mut app.st.agent;
    (st.on, st.opened, st.tries) = (!st.deaf, false, 0);
    listen(app, host);
}

/// Opens the microphone, if it is on and nothing is in the way.
fn listen(app: &mut App, host: &mut dyn Host) {
    let st = &app.st.agent;
    let Some(l) = &st.link else { return };
    if !st.on || !st.panel || st.settings || st.ear.is_some() || app.cfg.has(mode::HIDDEN) {
        return;
    }
    // "*": the sound itself, in any language; Claude alone cannot hear and has nobody who writes it down.
    let voice = if l.provider == Provider::OpenRouter && !st.plain { "*".into() } else { l.voice.clone() };
    let req = app.req(Mod::Agent);
    fx::listen(host.out(), req, &voice);
    app.st.agent.ear = Some(req);
    app.st.agent.since = host.now();
    app.st.agent.heard.clear();
    app.st.agent.taken = 0;
    app.st.agent.sound = ear::Ear::default();
    show_state(app, host);
}

/// The language that the microphone expects.
fn speak(app: &mut App, host: &mut dyn Host, language: &str) {
    let Some(l) = app.st.agent.link.as_mut() else { return };
    l.voice = language.into();
    save(app, host);
    if app.st.agent.ear.is_some() {
        hush(app, host);
        listen(app, host);
    }
}

/// The recogniser has stopped, as they all do sooner or later: another one goes on, not too soon when that does not go well.
fn go_on(app: &mut App, host: &mut dyn Host, well: bool) {
    let st = &mut app.st.agent;
    if well {
        st.tries = 0;
        listen(app, host);
    } else {
        st.tries += 1;
        // It is on all the time for them: a recogniser that starts again is not shown.
        st.hearing &= st.tries < 3;
        let wait = (250u32 << st.tries.min(5)) as f64;
        app.sched.timer(host.out(), T_EAR, wait);
    }
    show_state(app, host);
}

/// Closes the microphone, also for a while.
fn hush(app: &mut App, host: &mut dyn Host) {
    let st = &mut app.st.agent;
    (st.hearing, st.talking) = (false, false);
    st.heard.clear();
    if st.ear.take().is_some() {
        fx::hush(host.out());
    }
    show_state(app, host);
}

/// The same, and what they have said until now is answered: they wait for it.
fn hear_out(app: &mut App, host: &mut dyn Host) {
    let clip = app.st.agent.ear.and_then(|_| app.st.agent.sound.end());
    let words = std::mem::take(&mut app.st.agent.heard);
    hush(app, host);
    if let Some(c) = clip {
        ask_clip(app, host, ear::wav(&c));
    } else if !words.trim().is_empty() {
        ask(app, host, words, true);
    }
}

/// The recogniser has not changed its words for a while: that was the sentence.
fn rested_words(app: &mut App, host: &mut dyn Host) {
    let words = std::mem::take(&mut app.st.agent.heard);
    if words.trim().is_empty() {
        return;
    }
    app.st.agent.taken += words.split_whitespace().count();
    app.st.agent.talking = false;
    ask(app, host, words, true);
    show_state(app, host);
}

/// Sound from the microphone.
fn sound(app: &mut App, host: &mut dyn Host, samples: impl Iterator<Item = i16>) {
    for h in app.st.agent.sound.feed(samples) {
        app.st.agent.talking = h == ear::Heard::Begins;
        show_state(app, host);
        if let ear::Heard::Ends(Some(clip)) = h {
            ask_clip(app, host, ear::wav(&clip));
        }
    }
}

/// A message of the recogniser.
fn heard(app: &mut App, host: &mut dyn Host, data: &[u8]) {
    let [a, b, c, d, what, text @ ..] = data else { return };
    if app.st.agent.ear != Some(u32::from_le_bytes([*a, *b, *c, *d])) {
        return;
    }
    let pair = |a: u8, b: u8| i16::from_le_bytes([a, b]);
    if *what == 4 {
        return sound(app, host, text.chunks_exact(2).map(|p| pair(p[0], p[1])));
    }
    let text = std::str::from_utf8(text).unwrap_or("");
    if *what == 5 {
        // A byte in each character: the way from Android is for text only.
        let b: Vec<u8> = text.chars().map(|c| c as u8).collect();
        return sound(app, host, b.chunks_exact(2).map(|p| pair(p[0], p[1])));
    }
    if *what < 2 {
        app.st.agent.opened = true;
        if !std::mem::replace(&mut app.st.agent.hearing, true) {
            show_state(app, host);
        }
    }
    if *what == 0 {
        return;
    }
    if *what == 1 {
        // What was answered already comes again with the rest of the sentence.
        let st = &mut app.st.agent;
        let words = text.split_whitespace().skip(st.taken).collect::<Vec<_>>().join(" ");
        if words == st.heard {
            return;
        }
        st.heard = words;
        let talks = !std::mem::replace(&mut st.talking, true);
        app.sched.timer(host.out(), T_REST, REST);
        if talks {
            show_state(app, host);
        }
        return;
    }
    (app.st.agent.taken, app.st.agent.talking) = (0, false);
    let words = std::mem::take(&mut app.st.agent.heard);
    let some = !words.trim().is_empty();
    if some {
        ask(app, host, words, true);
    }
    if *what == 3 {
        return show_state(app, host); // The end of a sentence, not of the listening.
    }
    // It closed in the middle of a sentence.
    if let Some(c) = app.st.agent.sound.end() {
        ask_clip(app, host, ear::wav(&c));
    }
    let st = &mut app.st.agent;
    st.ear = None;
    if text == "no-recording" {
        st.plain = true;
        return listen(app, host);
    }
    let well = some || st.hearing && host.now() - st.since > 1500.0;
    match text {
        "silent" if st.opened => return go_on(app, host, false),
        "network" => {
            if st.tries == 0 {
                shell::toast(app, host, "Voice needs a connection.");
            }
            return go_on(app, host, false);
        }
        "unsupported" | "outdated" | "silent" | "not-allowed" | "service-not-allowed" | "audio-capture" | "language-not-supported" => (st.on, st.hearing) = (false, false),
        _ => return go_on(app, host, well),
    }
    match text {
        "unsupported" => {
            app.st.agent.deaf = true;
            shell::toast(app, host, "Voice does not work here. Use your keyboard's microphone.");
        }
        "outdated" => shell::toast(app, host, "Update the app to talk."),
        "silent" => shell::toast(app, host, "The microphone did not open. Try your keyboard's."),
        "not-allowed" | "service-not-allowed" => shell::toast(app, host, "Allow the microphone to talk."),
        "audio-capture" => shell::toast(app, host, "No microphone was found."),
        _ => shell::toast(app, host, "This language cannot be spoken here."),
    }
    show_state(app, host);
}

/// The microphone's button turns it on or off, also for the next time. What they were saying is answered.
fn mic(app: &mut App, host: &mut dyn Host) {
    let on = app.st.agent.on;
    if let Some(l) = app.st.agent.link.as_mut().filter(|l| l.mute != on) {
        l.mute = on;
        save(app, host);
    }
    if !on {
        return turn_on(app, host);
    }
    hear_out(app, host);
    app.st.agent.on = false;
    show_state(app, host);
}

/// A question that failed goes back to where it was typed, to be sent again. What they said aloud is not shown.
fn give_back(app: &mut App, host: &mut dyn Host) {
    let Some(words) = app.st.agent.said.take().filter(|_| !app.st.agent.spoken) else { return };
    host.out().prop(Ui::AGENT_SAY, "value", Prop::Str(&words));
    app.st.agent.typed = words;
    if app.st.agent.panel {
        show_more(app, host, true);
    }
}

// ---- the credit -------------------------------------------------------------------------------------------------

/// Asks the provider what is left on the account, while someone is looking.
fn credits(app: &mut App, host: &mut dyn Host) {
    let Some(l) = app.st.agent.link.as_ref().filter(|_| app.st.agent.panel) else { return };
    host.out().attr(Ui::AGENT_CREDIT, "href", Some(l.provider.credits_url()));
    app.st.agent.credit = talk::Credit::Unknown;
    credit_step(app, host, 0);
}

/// OpenRouter tells the balance of the account to some keys and the limit of the key to all.
fn credit_step(app: &mut App, host: &mut dyn Host, step: usize) {
    let Some(l) = &app.st.agent.link else { return };
    let Some(url) = l.provider.balance_urls().get(step) else { return show_credit(app, host) };
    let headers = l.provider.headers(&l.key);
    let req = app.req(Mod::Agent);
    fx::fetch(host.out(), req, &Fetch { url, headers: &headers, flags: fetch_flag::OMIT_CREDENTIALS | fetch_flag::NO_STORE, deadline_ms: 15_000.0, ..Fetch::default() });
    app.st.agent.credit_req = req;
    app.st.agent.credit_step = step;
}

fn credit_came(app: &mut App, host: &mut dyn Host, status: i32, data: &[u8]) {
    if (200..300).contains(&status) {
        if let Some(c) = Json::parse(Response::parse(data).text()).as_ref().and_then(talk::credit) {
            app.st.agent.credit = c;
        }
    }
    if matches!(app.st.agent.credit, talk::Credit::Left(_)) { show_credit(app, host) } else { credit_step(app, host, app.st.agent.credit_step + 1) }
}

fn show_credit(app: &mut App, host: &mut dyn Host) {
    let row = match app.st.agent.credit {
        talk::Credit::Left(v) => talk::cents(v),
        talk::Credit::Used(v) => format!("{} used", talk::cents(v)),
        talk::Credit::Unknown => "View".into(),
    };
    host.out().text(Ui::AGENT_CREDIT_TEXT, &row);
}

// ---- settings ---------------------------------------------------------------------------------------------------

fn open_settings(app: &mut App, host: &mut dyn Host) {
    app.st.agent.settings = true;
    if app.st.agent.link.is_none() { vault::look(app, host) }
    hear_out(app, host);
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
    app.st.agent.settings = false;
    listen(app, host);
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
    let title = if on { "Model" } else { "Connect AI" };
    let out = host.out();
    out.text(Ui::AGENT_TITLE, title);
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
        let note = if current == Some(i) { "✓" } else if m.price == "free" { "Free" } else if m.hears { "Hears you" } else { "" };
        let html = format!("<button type=\"button\" class=\"agent-model{}\"><span>{}</span><small>{}</small></button>", if current == Some(i) { " active" } else { "" }, esc(&m.name), esc(note));
        st.rows.push((out.insert_html(Ui::AGENT_MODELS, Node::NONE, &html), i));
    }
}

fn choose(app: &mut App, host: &mut dyn Host, i: usize) {
    let st = &mut app.st.agent;
    let Some(model) = st.models.get(i).cloned() else { return };
    let old = st.link.take();
    let first = old.is_none();
    let old = old.filter(|l| l.provider == st.draft).unwrap_or_default();
    st.link = Some(Link { provider: st.draft, key: st.key.clone(), model, auto: true, ..old });
    st.halted = false;
    st.told.clear();
    save(app, host);
    vault::changed(app, host);
    show_link(app, host);
    close_settings(app, host);
    if first {
        open_panel(app, host);
    } else {
        credits(app, host);
    }
}

fn disconnect(app: &mut App, host: &mut dyn Host) {
    close_panel(app, host);
    stop_asking(app, host);
    clear(app, host);
    beside::close(app, host);
    past::forget(host);
    desk::forget(host);
    letter::forget(app, host);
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
        (Ui::AGENT_SAY, "input", L_SAY),
        (Ui::AGENT_SAY, "keydown", L_SAY_KEY),
        (Ui::AGENT_MIC, "click", L_MIC),
        (Ui::AGENT_MORE, "click", L_MORE),
        (Ui::AGENT_SEND, "click", L_SEND),
        (Ui::AGENT_MODEL, "click", L_MODEL),
        (Ui::AGENT_YES, "click", L_YES),
        (Ui::AGENT_NO, "click", L_NO),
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
        (Ui::BESIDE_CLOSE, "click", beside::L_CLOSE),
        (Ui::BESIDE_SIDE, "click", beside::L_SIDE),
        (Ui::BESIDE_SIZE, "keydown", beside::L_SIZE_KEY),
        (Ui::BESIDE_SIZE, "pointerdown", beside::L_SIZE),
        (Ui::BESIDE_SIZE, "pointermove", beside::L_SIZE),
        (Ui::BESIDE_SIZE, "pointerup", beside::L_SIZE),
        (Ui::BESIDE_SIZE, "pointercancel", beside::L_SIZE),
    ] {
        out.listen(node, event, l, 0);
    }
    for event in ["pointerdown", "pointermove", "pointerup", "pointercancel", "contextmenu"] {
        out.listen(Ui::BESIDE_PAGES, event, beside::L_PENCIL, 0);
    }
    out.listen(Ui::BESIDE_PAGES, "scroll", beside::L_SCROLL, crate::abi::listen::PASSIVE);
    for (event, l, flags) in [("wheel", beside::L_WHEEL, crate::abi::listen::ACTIVE), ("touchstart", beside::L_TOUCH, crate::abi::listen::ACTIVE), ("touchmove", beside::L_TOUCH_MOVE, crate::abi::listen::ACTIVE), ("touchend", beside::L_TOUCH_END, 0), ("touchcancel", beside::L_TOUCH_END, 0), ("dblclick", beside::L_DOUBLE, 0)] {
        out.listen(Ui::BESIDE_PAGES, event, l, flags);
    }
}

/// What they typed; without a word: the page as it is.
fn sent(app: &mut App, host: &mut dyn Host) {
    let words = app.st.agent.typed.clone();
    show_more(app, host, false);
    host.out().blur(Ui::AGENT_SAY);
    ask(app, host, words, false);
}

fn dom(app: &mut App, host: &mut dyn Host, d: &crate::DomEvent) {
    match d.listener {
        L_BUTTON => button(app, host),
        L_SAY => app.st.agent.typed = d.value.into(),
        L_SEND => sent(app, host),
        L_SAY_KEY if d.key == "Enter" => sent(app, host),
        L_SAY_KEY if d.key == "Escape" => show_more(app, host, false),
        L_MIC => mic(app, host),
        L_MORE => {
            let on = !app.st.agent.more;
            show_more(app, host, on);
        }
        L_YES => draft::yes(app, host),
        L_NO => draft::drop(app, host),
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
        beside::L_CLOSE => beside::close(app, host),
        beside::L_SCROLL => beside::show(app, host),
        beside::L_SIDE => beside::side(app, host),
        beside::L_SIZE_KEY => beside::size_key(app, host, d.key),
        beside::L_LOADED => beside::loaded(app, host),
        L_LIST => {
            if let Some(i) = app.st.agent.rows.iter().find(|r| d.path.contains(r.0)).map(|r| r.1) {
                choose(app, host, i);
            }
        }
        L_DISCONNECT => {
            disconnect(app, host);
            vault::changed(app, host);
            close_settings(app, host);
        }
        _ => {}
    }
}

pub fn event(app: &mut App, host: &mut dyn Host, event: &Event) -> u32 {
    // The messages of the boot reach every module: only what concerns this one leads to its code (fetched after boot).
    let ours = match event {
        Event::Msg(m) => m.chan == session::sig::CLOSED || m.chan == sig::SIGNED_OUT || m.chan == chan::SPEECH || m.chan == view::sig::MODE && (app.st.agent.link.is_some() || !app.st.agent.vault.known && m.data != b"read"),
        Event::Life(l) => app.st.agent.on && matches!(l.code, life::VISIBILITY | life::PAGEHIDE | life::PAGESHOW) || l.code == life::RESIZE && app.st.agent.beside.is_some(),
        Event::Dom(_) | Event::Frame(_) | Event::Timer(_) | Event::Io(_) => true,
        _ => false,
    };
    if let Event::Pointer(p) = event {
        return if p.listener == beside::L_PENCIL { pencil::event(app, host, p) } else { beside::size(app, host, p) };
    }
    if let Event::Dom(d) = event {
        if d.listener == beside::L_PENCIL {
            // The side button of the pen rubs: no menu for it.
            return if app.st.agent.beside.as_ref().is_some_and(|b| b.drew) { crate::abi::ret::PREVENT_DEFAULT } else { 0 };
        }
        if (beside::L_WHEEL..=beside::L_DOUBLE).contains(&d.listener) {
            return beside::zoom(app, host, d);
        }
    }
    if ours {
        act(app, host, event);
    }
    0
}

#[inline(never)]
fn act(app: &mut App, host: &mut dyn Host, event: &Event) {
    match event {
        Event::Dom(d) => dom(app, host, d),
        Event::Frame(t) => {
            frame(app, host, *t);
            aurora::frame(app, host, *t);
            play(app, host, *t);
            beside::frame(app, host, *t);
            deeds::frame(app, host, *t);
        }
        Event::Timer(T_PAUSE) => rested(app, host),
        Event::Timer(T_EAR) => listen(app, host),
        Event::Timer(T_REST) => rested_words(app, host),
        Event::Timer(T_LEARN) => letter::alone(app, host),
        Event::Timer(T_DUE) => deeds::due(app, host),
        Event::Timer(T_DOTS) => dots::step(app, host),
        Event::Timer(T_LEAF) => leaves::step(app, host),
        Event::Timer(T_STUCK) => stuck(app, host),
        Event::Timer(T_STUDY) => letter::step(app, host),
        Event::Io(io) => {
            if vault::io(app, host, io) || letter::io(app, host, io) || ruling::io(app, host, io) {
                return;
            }
            if leaves::io(app, host, io) || files::io(app, host, io) {
                if app.st.agent.asking.is_some() {
                    moves(app, host);
                }
                return show_state(app, host);
            }
            if beside::io(app, host, io) {
                return;
            }
            let st = &mut app.st.agent;
            if st.check_req == io.req {
                st.check_req = 0;
                checked(app, host, io.status, io.data, false);
            } else if st.list_req == io.req {
                st.list_req = 0;
                checked(app, host, io.status, io.data, true);
            } else if st.read_req == io.req {
                st.read_req = 0;
                dictated(app, host, io.status, io.data);
            } else if st.credit_req == io.req {
                st.credit_req = 0;
                credit_came(app, host, io.status, io.data);
            } else if let Some(a) = st.asking.as_ref().filter(|a| a.req == io.req) {
                if a.picture.is_none() && io.status == fx::PART {
                    arrived(app, host, io.data);
                } else if a.picture.is_none() {
                    answered(app, host, io.status, io.data);
                } else if let (0, Ok(image)) = (io.status, std::str::from_utf8(io.data)) {
                    send(app, host, image);
                } else {
                    stop_asking(app, host);
                    if std::mem::take(&mut app.st.agent.tapped) {
                        shell::toast(app, host, "The picture of the page could not be taken.");
                        give_back(app, host);
                    }
                }
            }
        }
        Event::Msg(m) if m.chan == session::sig::CLOSED => reset(app, host),
        Event::Msg(m) if m.chan == chan::SPEECH => heard(app, host, m.data),
        Event::Msg(m) if m.chan == view::sig::MODE => {
            if m.data != b"read" { vault::wake(app, host) }
            if app.st.agent.link.is_some() { if m.data == b"read" { close_panel(app, host) } else { draft::greet(app, host); app.sched.timer(host.out(), T_LEARN, 20_000.0) } }
        }
        Event::Life(l) if l.code == life::RESIZE => beside::show(app, host),
        Event::Life(l) if matches!(l.code, life::VISIBILITY | life::PAGEHIDE | life::PAGESHOW) => if app.cfg.has(mode::HIDDEN) { hear_out(app, host) } else { listen(app, host) },
        Event::Msg(m) if m.chan == sig::SIGNED_OUT => {
            vault::leave(app, host);
            disconnect(app, host);
        }
        _ => {}
    }
}

/// `agent.state` → `{ghosts, shown, points, color, asking, answers, page, box}`.
pub fn test_cmd(app: &mut App, host: &mut dyn Host, name: &str, args: &str) -> Option<String> {
    if name == "auto" {
        app.st.agent.link.as_mut()?.auto = true;
        return Some("true".into());
    }
    if name == "mic" {
        mic(app, host);
        return Some(app.st.agent.on.to_string());
    }
    if name == "hand" {
        letter::want(app, host, !args.contains("off"));
        return Some("true".into());
    }
    if name == "aurora" {
        return Some(aurora::told(app));
    }
    if name == "beside" {
        return Some(beside::test_state(app, host));
    }
    let st = &app.st.agent;
    (name == "state").then(|| {
        let b = if st.ghosts.is_empty() { [0.0; 4] } else { ink::bounds(&st.ghosts) };
        format!(
            "{{\"ghosts\":{},\"shown\":{},\"points\":{},\"color\":\"{}\",\"asking\":{},\"waits\":{},\"answers\":{},\"arrives\":{},\"box\":[{:.1},{:.1},{:.1},{:.1}],\"dots\":{},\"colors\":[{}],\"parts\":[{}],\"boxes\":[{}],\"selected\":{},\"pieces\":[{}]}}",
            st.ghosts.len(), st.ghosts.iter().map(|g| g.shown).sum::<usize>(), st.ghosts.iter().map(|g| g.p.len()).sum::<usize>(),
            st.color.as_ref().map_or(String::new(), Color::css), thinks(app), st.wait.is_some(), st.answers, arrives(app),
            b[0] + st.origin.0, b[1] + st.origin.1, b[2] + st.origin.0, b[3] + st.origin.1,
            dots::count(app), {
                let mut all: Vec<String> = Vec::new();
                for c in st.ghosts.iter().filter_map(|g| g.color.as_ref()).map(|c| json_str(&c.1.css())) {
                    if !all.contains(&c) { all.push(c); }
                }
                all.join(",")
            }, st.parts.iter().map(|p| json_str(&p.1)).collect::<Vec<_>>().join(","), st.parts.iter().map(|p| {
                let own: Vec<Ghost> = st.ghosts.iter().filter(|g| g.group == p.0).cloned().collect();
                let b = if own.is_empty() { [0.0; 4] } else { ink::bounds(&own) };
                format!("[{:.0},{:.0},{:.0},{:.0}]", b[0] + st.origin.0, b[1] + st.origin.1, b[2] + st.origin.0, b[3] + st.origin.1)
            }).collect::<Vec<_>>().join(","), selection::shown(app).map_or("null".into(), |s| format!("[{:.1},{:.1},{:.1},{:.1}]", s.1[0], s.1[1], s.1[2], s.1[3])),
            st.pieces.iter().map(|p| {
                let values: Vec<String> = match &p.kind { Kind::Live(l) => l.vars.iter().map(|v| num(v.value)).collect(), Kind::Cover(_) => Vec::new() };
                format!("{{\"area\":[{:.1},{:.1},{:.1},{:.1}],\"values\":[{}],\"moving\":{}}}", p.area[0], p.area[1], p.area[2], p.area[3], values.join(","), p.left > 0.0)
            }).collect::<Vec<_>>().join(",")
        )
    })
}
