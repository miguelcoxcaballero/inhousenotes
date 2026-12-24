//! `?offline-worker` headless runs (ARCHITECTURE §12) and the same work in the foreground while Home is shown.
//! Owned by W5.4.
//!
//! The runner lists the account's documents with `relay_pending`, `export_pending` or not created, and for each one
//! loads a quiet session (the engine starts on `sig::OPENED` and takes `ihn6-net`), lets the relay flush, creates the
//! Drive file when needed (`export::upload`) and forces an export (SYNC §14.1 (b)). Headless (Android WorkManager,
//! `?inhouse_app=1&offline-worker=1`): then `InhouseBackground.complete({busy, pending, errors})`. Foreground: when
//! the connection comes back while Home is shown, documents left pending by earlier sessions are finished the same
//! way (an open from Home replaces the runner's session and stops it).

use crate::abi::{life, mode, Event};
use crate::app::Mod;
use crate::doc::session::{self, LOADED_EMPTY};
use crate::shell::fx::{self, Background};
use crate::shell::View;
use crate::store::schema::DocRecord;
use crate::store::{self, Reply, Tx as StoreTx};
use crate::testapi::json_str;
use crate::{auth, collab, shell, tag, App, Host};
use ihn_core::doc::{ExportPhase, SyncEngine, SyncStatus};
use ihn_sync::export::DRIVE_FULL;

const T_POLL: u32 = tag(Mod::ExportHeadless, 1);
const T_START: u32 = tag(Mod::ExportHeadless, 2);
const T_WHO: u32 = tag(Mod::ExportHeadless, 3);
/// Drive has this long to say whose token this is.
const WHO_LIMIT_MS: f64 = 30_000.0;
// Safety net for changes outside the engine, e.g. a delayed write lease.
const WATCHDOG_MS: f64 = 5_000.0;
/// One document may take this long before the runner gives up on it.
const DOC_LIMIT_MS: f64 = 90_000.0;
/// A document whose upload Drive refuses lets the others go first after this long.
const YIELD_MS: f64 = 8_000.0;
/// The next attempt while Drive is full.
const FULL_WAIT_MS: f64 = 1_800_000.0;
/// Coalesce the reconnect and auth notifications without delaying the
/// first upload for three seconds. Navigation cancels this timer.
const FOREGROUND_DELAY_MS: f64 = 200.0;

struct Current {
    doc: String,
    started: f64,
    load_req: u32,
    loaded: bool,
    forced: bool,
    queued: bool,
}

/// This module's state, stored in `App::st`.
#[derive(Default)]
pub struct State {
    running: bool,
    resume_on_home: bool,
    /// Foreground runs in a row that left something pending.
    unfinished: u32,
    /// A document was left with something pending while the runner worked on others: look again afterwards.
    left: bool,
    /// Drive had no room for a document of this run.
    full: bool,
    /// A single handoff per background transition (visibilitychange + pagehide).
    handed_off: bool,
    account: String,
    scan_req: u32,
    /// Replies may still own JS blob handles when navigation wins a race.
    discarded_scans: Vec<u32>,
    queue: Vec<String>,
    /// Documents that let the others go first already.
    late: Vec<String>,
    cur: Option<Current>,
    /// Since when the run waits to know whose token it has.
    who_since: Option<f64>,
    errors: Vec<String>,
    pending: u32,
    /// Test: documents finished, in order.
    log: Vec<String>,
    report: Option<String>,
    /// Number of outbox checks, for the headless test API.
    checks: u32,
    /// Test: runs started.
    runs: u32,
}

fn headless(app: &App) -> bool { app.cfg.has(mode::HEADLESS) }

/// The runner is working on a document (it owns the session meanwhile).
pub fn running(app: &App) -> bool { app.st.export_headless.running }

/// Starts the foreground runner now (the 5.x migration, once its documents are written).
pub fn run(app: &mut App, host: &mut dyn Host) { start(app, host) }

/// Lists the documents that still need work and starts on them.
fn start(app: &mut App, host: &mut dyn Host) {
    let account = auth::known_account(host);
    // The migration holds the session while it writes a document; it starts the runner when it is done.
    if app.st.export_headless.running || account.is_empty() || crate::migrate::busy(app) {
        if headless(app) && account.is_empty() {
            report(app, host);
        }
        return;
    }
    let st = &mut app.st.export_headless;
    (st.running, st.account, st.errors, st.pending, st.who_since) = (true, account, Vec::new(), 0, None);
    st.runs += 1;
    st.late.clear();
    (st.left, st.full) = (false, false);
    let mut t = StoreTx::new();
    t.docs_status_scan();
    let req = app.req(Mod::ExportHeadless);
    app.st.export_headless.scan_req = req;
    store::tx(app, host, req, t);
}

fn needs_work(r: &DocRecord) -> bool { r.upload_pending() }

fn scanned(app: &mut App, host: &mut dyn Host, io: &crate::abi::Io) {
    let mut reply = Reply::new(io);
    let account = app.st.export_headless.account.clone();
    if !reply.ok() {
        // A failed IndexedDB read is not proof that the outbox is empty.
        app.st.export_headless.errors.push("Unable to read the upload queue".into());
        return stop(app, host);
    }
    let rows = reply.rows();
    let mut queue = Vec::new();
    for (key, value) in &rows {
        let mut handles = Vec::new();
        value.handles(&mut handles);
        handles.iter().for_each(|h| host.out().obj_release(*h));
        let r = DocRecord::from_value(value);
        if r.account == account && needs_work(&r) {
            queue.push(StoreTx::doc_of(&key.text()).to_string());
        }
    }
    // Pop in original key order without shifting every remaining entry.
    queue.reverse();
    app.st.export_headless.queue = queue;
    next(app, host);
}

fn next(app: &mut App, host: &mut dyn Host) {
    app.sched.clear(host.out(), T_POLL);
    let st = &mut app.st.export_headless;
    st.cur = None;
    if !headless(app) && (shell::view(app) != View::Home || shell::offline(app)) {
        return stop(app, host);
    }
    if !app.st.export_headless.queue.is_empty() && !identified(app, host) {
        return;
    }
    let st = &mut app.st.export_headless;
    let Some(doc) = st.queue.pop() else { return stop(app, host) };
    let account = st.account.clone();
    let now = host.now();
    let req = app.req(Mod::ExportHeadless);
    app.st.export_headless.cur = Some(Current { doc: doc.clone(), started: now, load_req: req, loaded: false, forced: false, queued: false });
    session::load(app, host, &account, &doc, req);
}

/// The remembered address says whose documents these are; only Drive says whose token this is. Nothing is sent before
/// both are the same account.
fn identified(app: &mut App, host: &mut dyn Host) -> bool {
    let account = app.st.export_headless.account.clone();
    if auth::confirmed(app, &account) {
        app.st.export_headless.who_since = None;
        return true;
    }
    let now = host.now();
    let since = *app.st.export_headless.who_since.get_or_insert(now);
    let other = auth::known_account(host) != account;
    if other || now - since >= WHO_LIMIT_MS {
        app.st.export_headless.errors.push("The signed-in account could not be confirmed".into());
        app.st.export_headless.who_since = None;
        stop(app, host);
        if other { back_online(app, host); }
        return false;
    }
    auth::load_profile(app, host);
    app.sched.timer(host.out(), T_WHO, 1_000.0);
    false
}

fn stop(app: &mut App, host: &mut dyn Host) {
    let st = &mut app.st.export_headless;
    st.running = false;
    st.cur = None;
    st.pending += st.queue.len() as u32;
    st.queue.clear();
    app.sched.clear(host.out(), T_POLL);
    if headless(app) {
        report(app, host);
    } else if shell::view(app) == View::Home {
        // The cards' badges follow the flags the runner cleared.
        crate::home::refresh(app, host);
        if app.st.export_headless.pending > 0 || app.st.export_headless.left {
            again(app, host);
        } else {
            app.st.export_headless.unfinished = 0;
        }
    }
}

/// `InhouseBackground.complete({busy, pending, errors})`: WorkManager succeeds iff nothing is pending.
fn report(app: &mut App, host: &mut dyn Host) {
    let st = &app.st.export_headless;
    let errors: Vec<String> = st.errors.iter().map(|e| json_str(e)).collect();
    let json = format!("{{\"busy\":false,\"pending\":{},\"errors\":[{}]}}", st.pending, errors.join(","));
    app.st.export_headless.report = Some(json.clone());
    let req = app.req(Mod::ExportHeadless);
    fx::background(host.out(), req, Background::Complete, &json);
}

fn loaded(app: &mut App, host: &mut dyn Host, status: i32) {
    let Some(cur) = app.st.export_headless.cur.as_mut() else { return };
    cur.loaded = true;
    let doc = cur.doc.clone();
    // (Only edits without their pages: restored copies of a document whose rows are gone. Drive has the pages.)
    if status == LOADED_EMPTY && !session::get(app).is_some_and(|s| s.unsealed_local() > 0 || s.record.flags.export_pending) || session::doc_id(app) != doc {
        app.st.export_headless.errors.push(format!("{doc}: not stored on this device"));
        return next(app, host);
    }
    // The engine starts on this signal (collab), the create on it too (export::upload).
    app.sched.timer(host.out(), T_POLL, WATCHDOG_MS);
    shell::signal(app, host, session::sig::OPENED, &doc);
}

fn settled(st: &SyncStatus) -> bool {
    st.unsealed_local == 0 && !st.not_created && !st.export_pending
        && !st.relay_writing && matches!(st.export, ExportPhase::Idle)
}

/// Wake only when the runner can make progress. Recheck ownership and
/// durability in the next task, outside the sync engine's call stack.
pub fn progress(app: &mut App, host: &mut dyn Host, st: &SyncStatus, polled: bool, force: bool) {
    let Some(cur) = app.st.export_headless.cur.as_ref() else { return };
    if !cur.loaded || cur.queued { return; }
    let ready = if cur.forced { !force && settled(st) } else { polled };
    if ready && session::get(app).is_some_and(|s| s.record.flags.created && (cur.forced || s.writable())) {
        app.st.export_headless.cur.as_mut().unwrap().queued = true;
        app.sched.timer(host.out(), T_POLL, 0.0);
    }
}

/// Waits for the document's engine to settle: everything sealed, the Drive file created and an export done.
fn poll(app: &mut App, host: &mut dyn Host) {
    let Some(cur) = app.st.export_headless.cur.as_mut().filter(|c| c.loaded) else { return };
    cur.queued = false;
    app.st.export_headless.checks += 1;
    let (doc, started, forced) = (cur.doc.clone(), cur.started, cur.forced);
    if session::doc_id(app) != doc {
        // Something else opened a document (a tap on a card): the runner stops.
        app.st.export_headless.pending += 1;
        return stop(app, host);
    }
    let remaining = DOC_LIMIT_MS - (host.now() - started);
    let created = session::get(app).is_some_and(|s| s.record.flags.created);
    let state = collab::with_sync(app, |s| {
        let st = s.status();
        let full = matches!(&st.export, ExportPhase::Failed { detail, .. } if detail == DRIVE_FULL);
        (s.core.export.force, settled(&st), s.core.polled, matches!(st.export, ExportPhase::Failed { .. }), full)
    });
    if state.is_some_and(|s| s.4) {
        // One attempt: the next one would send the whole file again.
        let st = &mut app.st.export_headless;
        (st.full, st.pending) = (true, st.pending + 1);
        st.errors.push(format!("{doc}: no room in Drive"));
        session::close(app, host);
        return next(app, host);
    }
    let refused = state.is_some_and(|s| s.3);
    if refused && DOC_LIMIT_MS - remaining >= YIELD_MS && yield_to_others(&mut app.st.export_headless, &doc) {
        session::close(app, host);
        return next(app, host);
    }
    if let (Some((force, settled, polled, ..)), true) = (state, created) {
        if remaining > 0.0 && !forced && polled && session::get(app).is_some_and(|s| s.writable()) {
            collab::with_sync(app, |s| s.core.export.force = true);
            if let Some(c) = app.st.export_headless.cur.as_mut() {
                c.forced = true;
            }
            // kick can immediately confirm an already current PDF and enqueue completion.
            app.sched.timer(host.out(), T_POLL, remaining.min(WATCHDOG_MS));
            return collab::kick(app, host);
        } else if forced && !force && settled {
            app.st.export_headless.log.push(doc);
            super::lifecycle::note_home(app, host);
            // What Drive had more than this device is stored too: the next opening needs no connection for it.
            session::compact(app, host, false);
            session::close(app, host);
            return next(app, host);
        }
    }
    if remaining <= 0.0 {
        let st = &mut app.st.export_headless;
        st.pending += 1;
        st.errors.push(format!("{doc}: timed out"));
        session::close(app, host);
        return next(app, host);
    }
    app.sched.timer(host.out(), T_POLL, remaining.min(WATCHDOG_MS));
}

/// Puts `doc` behind the documents that had no turn yet. False when there are none.
fn yield_to_others(st: &mut State, doc: &str) -> bool {
    if st.late.iter().any(|d| d == doc) || st.queue.iter().all(|d| st.late.contains(d)) {
        return false;
    }
    st.late.push(doc.into());
    st.queue.insert(0, doc.into());
    true
}

/// The editor owns the session from the moment navigation starts. Comparing
/// only document IDs is unsafe: opening the same document replaces the session
/// just as opening a different document does. A pending scan, load callback or
/// export poll must never advance the queue or close the user's new session.
fn interrupt_foreground(app: &mut App, host: &mut dyn Host) {
    if headless(app) { return; }
    app.sched.clear(host.out(), T_START);
    let st = &mut app.st.export_headless;
    if st.running {
        if st.scan_req != 0 {
            st.discarded_scans.push(std::mem::take(&mut st.scan_req));
        }
        st.resume_on_home = true;
        st.running = false;
        st.cur = None;
        st.queue.clear();
        app.sched.clear(host.out(), T_POLL);
    }
}

/// The connection came back: documents left pending are finished from Home a little later.
fn back_online(app: &mut App, host: &mut dyn Host) {
    if headless(app) || app.st.export_headless.running { return; }
    // A reconnect can happen inside the editor, before token refresh, or
    // just before a card tap cancels the timer. Remember the request until
    // Home can actually start the scan. Never replace the editing session.
    app.st.export_headless.resume_on_home = true;
    if shell::view(app) == View::Home && auth::token(app).is_some() && !shell::offline(app) {
        app.sched.timer(host.out(), T_START, FOREGROUND_DELAY_MS);
    }
}

/// Something is still pending although nothing is running: try again without waiting for a reconnect (2 s, 8 s, 32 s … 10 min;
/// half an hour while Drive is full).
fn again(app: &mut App, host: &mut dyn Host) {
    if headless(app) || app.st.export_headless.running { return; }
    let st = &mut app.st.export_headless;
    st.resume_on_home = true;
    st.unfinished = (st.unfinished + 1).min(7);
    if shell::view(app) == View::Home {
        let st = &app.st.export_headless;
        let wait = if st.full { FULL_WAIT_MS } else { (2_000.0 * (1u32 << (2 * (st.unfinished - 1))) as f64).min(600_000.0) };
        app.sched.timer(host.out(), T_START, wait);
    }
}

/// The engine of a document that was left could not finish (an upload was refused, it took too long),
/// or the runner opened another document before it had finished.
pub fn left_pending(app: &mut App, host: &mut dyn Host) {
    app.st.export_headless.left = true;
    again(app, host)
}

/// The native queue persists through process death. Never start another
/// worker from the headless page itself or on each pen event.
fn hand_off(app: &mut App, host: &mut dyn Host) {
    if !app.cfg.has(mode::APP) || headless(app) || app.st.export_headless.handed_off {
        return;
    }
    let session = session::get(app).filter(|s| s.persistent);
    let pending = session.is_some_and(|s| s.record.upload_pending())
        || crate::home::pending_except(app, session.map_or("", |s| s.doc_id.as_str()));
    if pending {
        app.st.export_headless.handed_off = true;
        fx::background(host.out(), 0, Background::Schedule, "");
    }
}

/// Home already inspected this account's records. An online cold start has no reconnect event.
pub fn library_loaded(app: &mut App, host: &mut dyn Host, pending: bool) {
    if pending {
        back_online(app, host);
        if app.cfg.has(mode::HIDDEN) { hand_off(app, host); }
    }
}

/// Called once at boot, in `app::MODULES` order, after the `Ui` table is bound.
pub fn init(app: &mut App, host: &mut dyn Host) {
    if headless(app) {
        auth::init_drive_auth(app, host);
        app.sched.timer(host.out(), T_START, 0.0);
    }
}

/// Events addressed to this module (ids made with `abi::tag`) and broadcasts (`Life`, `Msg`). Returns `abi::ret` bits.
pub fn event(app: &mut App, host: &mut dyn Host, event: &Event) -> u32 {
    match *event {
        Event::Timer(T_START) => {
            if headless(app) || shell::view(app) == View::Home && !shell::offline(app) && auth::token(app).is_some() && !crate::doc::open::busy(app) {
                app.st.export_headless.resume_on_home = false;
                start(app, host);
            }
        }
        Event::Timer(T_POLL) => poll(app, host),
        Event::Timer(T_WHO) if app.st.export_headless.running && app.st.export_headless.who_since.is_some() => next(app, host),
        Event::Msg(m) if m.chan == shell::sig::ACCOUNT && app.st.export_headless.running => {
            if app.st.export_headless.who_since.is_some() {
                next(app, host);
            } else if !auth::confirmed(app, &app.st.export_headless.account) && app.st.export_headless.cur.is_some() {
                // Another account signed in while a document was being sent.
                app.st.export_headless.pending += 1;
                session::close(app, host);
                stop(app, host);
                back_online(app, host);
            }
        }
        Event::Io(io) if app.st.export_headless.discarded_scans.contains(&io.req) => {
            app.st.export_headless.discarded_scans.retain(|req| *req != io.req);
            let mut reply = Reply::new(&io);
            if reply.ok() {
                let mut handles = Vec::new();
                for (_, value) in reply.rows() { value.handles(&mut handles); }
                for h in handles { host.out().obj_release(h); }
            }
        }
        Event::Io(io) if io.req != 0 && io.req == app.st.export_headless.scan_req => {
            app.st.export_headless.scan_req = 0;
            scanned(app, host, &io);
        }
        Event::Io(io) if app.st.export_headless.cur.as_ref().is_some_and(|c| c.load_req == io.req && !c.loaded) => loaded(app, host, io.status),
        Event::Msg(m) if m.chan == shell::sig::VIEW && m.data == b"editor" => interrupt_foreground(app, host),
        Event::Msg(m) if m.chan == shell::sig::NETWORK && m.data == b"1" => back_online(app, host),
        Event::Msg(m) if app.st.export_headless.resume_on_home
            && (m.chan == shell::sig::AUTH || m.chan == shell::sig::VIEW && m.data == b"home") => back_online(app, host),
        Event::Msg(m) if m.chan == shell::sig::SIGNED_OUT => {
            interrupt_foreground(app, host);
            app.st.export_headless.resume_on_home = false;
            app.st.export_headless.handed_off = false;
            if app.cfg.has(mode::APP) && !headless(app) {
                fx::background(host.out(), 0, Background::Cancel, "");
            }
            app.sched.clear(host.out(), T_START);
        }
        Event::Life(l) if l.code == life::ONLINE => back_online(app, host),
        Event::Life(l) if l.code == life::PAGEHIDE || l.code == life::VISIBILITY && l.a != 0.0 => hand_off(app, host),
        Event::Life(l) if l.code == life::PAGESHOW || l.code == life::VISIBILITY => {
            app.st.export_headless.handed_off = false;
        }
        Event::Msg(m) if m.chan == session::sig::COMMITTED && app.cfg.has(mode::HIDDEN) => hand_off(app, host),
        _ => {}
    }
    0
}

/// `__IHN_TEST_API__.cmd('export.headless.<name>', args)`: `state` → `{running, queue, done, report}`; `run`
/// starts the foreground runner now.
pub fn test_cmd(app: &mut App, host: &mut dyn Host, name: &str, _args: &str) -> Option<String> {
    match name {
        "state" => {
            let st = &app.st.export_headless;
            let done: Vec<String> = st.log.iter().map(|d| json_str(d)).collect();
            let errors: Vec<String> = st.errors.iter().map(|d| json_str(d)).collect();
            Some(format!("{{\"running\":{},\"runs\":{},\"checks\":{},\"queue\":{},\"done\":[{}],\"errors\":[{}],\"report\":{}}}", st.running, st.runs, st.checks, st.queue.len(), done.join(","), errors.join(","), st.report.as_deref().unwrap_or("null")))
        }
        "run" => {
            start(app, host);
            Some("true".into())
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::testkit::{boot, io, timer};

    #[test]
    fn only_a_finished_pdf_and_a_sealed_journal_can_finish_a_document() {
        let done = SyncStatus { online: true, ..Default::default() };
        assert!(settled(&done));
        for pending in [
            SyncStatus { unsealed_local: 1, ..done.clone() },
            SyncStatus { relay_writing: true, ..done.clone() },
            SyncStatus { not_created: true, ..done.clone() },
            SyncStatus { export_pending: true, ..done.clone() },
        ] {
            assert!(!settled(&pending));
        }
        for export in [
            ExportPhase::Building, ExportPhase::Checking, ExportPhase::Merging,
            ExportPhase::Uploading, ExportPhase::Preserving,
            ExportPhase::Failed { code: "412".into(), detail: "revision changed".into() },
        ] {
            assert!(!settled(&SyncStatus { export, ..done.clone() }));
        }
    }

    #[test]
    fn a_refused_document_goes_behind_the_others_once() {
        let mut st = State { queue: vec!["c".into(), "b".into()], ..State::default() };
        assert!(yield_to_others(&mut st, "a"));
        assert_eq!(st.queue, ["a", "c", "b"]);
        assert_eq!(st.queue.pop().as_deref(), Some("b"));
        assert!(yield_to_others(&mut st, "b"));
        assert_eq!(st.queue.pop().as_deref(), Some("c"));
        // Only those that had their turn are left: this one keeps its full time, and so does each of them.
        assert!(!yield_to_others(&mut st, "c"));
        assert_eq!(st.queue.pop().as_deref(), Some("a"));
        assert!(!yield_to_others(&mut st, "a"));
    }

    #[test]
    fn reconnect_is_remembered_without_claiming_an_editor_session() {
        let (mut app, mut host) = boot(0, |_| {});
        shell::show_view(&mut app, &mut host, View::Editor);
        shell::signal(&mut app, &mut host, shell::sig::NETWORK, "1");
        timer(&mut app, &mut host, T_START);
        assert!(app.st.export_headless.resume_on_home);
        assert!(!running(&app));
        shell::signal(&mut app, &mut host, shell::sig::SIGNED_OUT, "");
        assert!(!app.st.export_headless.resume_on_home);
    }

    #[test]
    fn a_document_left_while_the_runner_works_is_looked_at_afterwards() {
        let (mut app, mut host) = boot(0, |_| {});
        shell::show_view(&mut app, &mut host, View::Home);
        app.st.export_headless.running = true;
        left_pending(&mut app, &mut host);
        assert!(!app.st.export_headless.resume_on_home, "the runner is still busy");
        stop(&mut app, &mut host);
        assert!(app.st.export_headless.resume_on_home, "it starts again by itself");
        // Nothing left: it stays quiet, and the next failure starts with the short wait.
        let st = &mut app.st.export_headless;
        (st.running, st.left, st.resume_on_home) = (true, false, false);
        stop(&mut app, &mut host);
        assert!(!app.st.export_headless.resume_on_home);
        assert_eq!(app.st.export_headless.unfinished, 0);
    }

    #[test]
    fn late_home_scan_cannot_finish_the_next_run() {
        let (mut app, mut host) = boot(0, |_| {});
        let stale = app.req(Mod::ExportHeadless);
        let fresh = app.req(Mod::ExportHeadless);
        let st = &mut app.st.export_headless;
        st.running = true;
        st.scan_req = stale;
        shell::show_view(&mut app, &mut host, View::Editor);
        assert!(!running(&app));
        assert!(app.st.export_headless.resume_on_home);
        assert_eq!(app.st.export_headless.discarded_scans, [stale]);

        let st = &mut app.st.export_headless;
        st.running = true;
        st.scan_req = fresh;
        io(&mut app, &mut host, stale, -1, &[]);
        assert!(app.st.export_headless.discarded_scans.is_empty());
        assert!(app.st.export_headless.errors.is_empty());
        assert!(running(&app));
        assert_eq!(app.st.export_headless.scan_req, fresh);
    }

    #[test]
    fn a_late_load_or_poll_cannot_resume_after_editor_navigation() {
        let (mut app, mut host) = boot(0, |_| {});
        let load_req = app.req(Mod::ExportHeadless);
        let st = &mut app.st.export_headless;
        st.running = true;
        st.cur = Some(Current { doc: "same".into(), started: 0.0, load_req, loaded: false, forced: false, queued: false });
        st.queue.push("next".into());
        shell::show_view(&mut app, &mut host, View::Editor);
        io(&mut app, &mut host, load_req, LOADED_EMPTY, &[]);
        timer(&mut app, &mut host, T_POLL);
        let st = &app.st.export_headless;
        assert!(st.cur.is_none() && st.queue.is_empty() && st.errors.is_empty());
        assert!(!st.running && st.resume_on_home);
        shell::signal(&mut app, &mut host, shell::sig::SIGNED_OUT, "");
        assert!(!app.st.export_headless.resume_on_home);
    }
}
