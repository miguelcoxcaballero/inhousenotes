//! Changes to the library (new folder, device upload, rename, move, star, colour, bin, restore) with or without a
//! connection: a durable queue, shown at once and sent in order. The rules are `ihn_core::outbox`; this module stores
//! the rows, reserves Drive ids and is the one executor. The content of documents made on this device is not queued
//! here: `docs` holds it and `export::upload` creates the file; rows about such a document wait for that.
//!
//! Storage (`kv`, additive): one row per change `q:<ms13><n>`, never rewritten; `fid:<id>` reserved Drive ids (0 =
//! free, more = taken). The bytes of a queued device file are the catalogue row `upload:<id>` (no `id` field, so no
//! version lists it). A row is written in one transaction and deleted together with the update of the catalogue entry,
//! so a restart at any point repeats at most one request, and every request can be repeated.
//!
//! One tab per account sends (Web Lock `ihn6-queue:<account>`); the tab that queued something waits for the lock, so
//! nothing is left behind when the holder closes. Failures back off 2 s … 5 min; without a connection, a session or
//! the confirmed account nothing is sent.

use crate::abi::Io;
use crate::app::Mod;
use crate::drive::client::{self, err, Req};
use crate::drive::manage;
use crate::shell::fx::Response;
use crate::shell::json::Json;
use crate::shell::{self, View};
use crate::store::sv::Value;
use crate::store::tx::{Key, Range};
use crate::store::{self, locks, schema, DocRecord, Reply, Store, Tx};
use crate::testapi::json_str;
use crate::{auth, home, tag, App, Event, Host};
use ihn_core::outbox::{self, Act, Answer, Edit, Known, Note, Op, Row, Step, LOCAL};

const T_RETRY: u32 = tag(Mod::DriveQueue, 1);
const T_SETTLED: u32 = tag(Mod::DriveQueue, 2);
const T_IDS: u32 = tag(Mod::DriveQueue, 3);
const T_REFUSED: u32 = tag(Mod::DriveQueue, 4);
const ROWS: &str = schema::kv::QUEUE;
const IDS: &str = schema::kv::QUEUE_IDS;
const BYTES: &str = "upload:";
/// Drive's lists can lag behind a change: this long an older answer does not undo it on screen.
const SETTLE_MS: f64 = 10_000.0;
/// Ids are fetched once things are quiet, when fewer than this are left.
const IDS_DELAY_MS: f64 = 8_000.0;
const IDS_LOW: usize = 25;
const IDS_COUNT: usize = 50;
/// A refused creation is tried again after 1, 2, 4 … 64 minutes: an upload sends the whole file every time.
const REFUSED_MS: f64 = 60_000.0;

/// A creation that needs an id first.
enum Want {
    Folder { parent: String, name: String },
    Upload { parent: String, name: String, mime: String, size: f64, obj: u32 },
    /// Another module's: the answer is `status` 1 and the id, or -1.
    Id(u32),
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Ask {
    /// Reading the free ids, for a creation (`true`) or to fill the pool.
    Ids(bool),
    Take,
    Generate(bool),
}

enum Phase {
    Lock,
    Scan,
    /// The one request of a step (its answer decides).
    Send,
    /// The file's current parents, before a move.
    Parents,
    /// Has an earlier attempt made this item? (no reserved id)
    Search,
    Bytes,
    Session { obj: u32 },
    Put { obj: u32 },
}

struct Run {
    lock: u32,
    req: u32,
    phase: Phase,
    step: Option<Step>,
    sent: bool,
}

/// This module's state, stored in `App::st`.
#[derive(Default)]
pub struct State {
    account: String,
    rows: Vec<Row>,
    /// Rows whose write has not been confirmed (a scan may not have them).
    unsaved: Vec<(u32, String)>,
    settled: Vec<(String, Edit, f64)>,
    known: Known,
    last_key: f64,
    load_req: u32,
    run: Option<Run>,
    fails: u32,
    retry_armed: bool,
    /// Everything left waits for a document: only news about it starts another run.
    parked: bool,
    /// Creations Drive refused, `(id, attempts, not before)`: they wait on their own while the rest goes on.
    refused: Vec<(String, u32, f64)>,
    /// Device files whose rows are being written: said once they are safe.
    saving: Vec<(u32, String)>,
    wants: Vec<Want>,
    ask: Option<(u32, Ask)>,
    candidate: String,
    /// What was sent.
    #[cfg(any(test, feature = "testapi"))]
    log: Vec<String>,
}

fn st(app: &mut App) -> &mut State { &mut app.st.drive_queue }

// ---- what other units use ---------------------------------------------------------------------------------------

/// Queues a change of an item and shows it.
pub fn push(app: &mut App, host: &mut dyn Host, id: &str, op: Op) {
    if id.is_empty() {
        return;
    }
    let row = make(app, host, id, op);
    let account = app.st.drive_queue.account.clone();
    let mut tx = Tx::new();
    tx.kv_put(&account, &row.key, &value(&row));
    if let Op::Name(name) = &row.op {
        tx.doc_patch(id, &[(&["name"], Value::from(&name[..]))]); // its title when it is opened here
    }
    add(app, host, row, tx);
}

/// A new folder. It is listed as soon as it has an id (at once when one is reserved).
pub fn create_folder(app: &mut App, host: &mut dyn Host, parent: &str, name: &str) {
    st(app).wants.push(Want::Folder { parent: parent.into(), name: name.into() });
    ask(app, host);
}

/// A device file; takes over the blob handle `obj`.
pub fn upload(app: &mut App, host: &mut dyn Host, parent: &str, name: &str, mime: &str, size: f64, obj: u32) {
    st(app).wants.push(Want::Upload { parent: parent.into(), name: name.into(), mime: mime.into(), size, obj });
    ask(app, host);
}

/// A reserved Drive id for another module's creation: `Event::Io` at `req` with `status` 1 and the id, or -1.
pub fn take_id(app: &mut App, host: &mut dyn Host, req: u32) {
    st(app).wants.push(Want::Id(req));
    ask(app, host);
}

/// A document's state changed: rows may have waited for its creation.
pub fn doc_changed(app: &mut App, host: &mut dyn Host, id: &str) {
    if app.st.drive_queue.rows.iter().any(|r| r.id == id) {
        st(app).parked = false;
        kick(app, host);
    }
}

/// This item's changes cannot be sent although Drive is reachable (badges).
pub fn failing(app: &App, id: &str) -> bool { app.st.drive_queue.retry_armed || app.st.drive_queue.refused.iter().any(|r| r.0 == id) }

/// The library of `account` is being opened: its queue comes first.
pub(crate) fn load(app: &mut App, host: &mut dyn Host, account: &str) {
    // What was queued before the account of a first sign-in was known belongs to it.
    let first = app.st.drive_queue.account.is_empty();
    let (rows, wants) = if first { (std::mem::take(&mut st(app).rows), std::mem::take(&mut st(app).wants)) } else { Default::default() };
    reset(app, host);
    let s = st(app);
    (s.account, s.wants) = (account.into(), wants);
    reload(app, host);
    app.sched.timer(host.out(), T_IDS, IDS_DELAY_MS);
    for row in rows {
        let mut tx = Tx::new();
        tx.kv_put(account, &row.key, &value(&row));
        add(app, host, row, tx);
    }
    ask(app, host);
}

/// Reads the stored rows (also other tabs') and goes on.
fn reload(app: &mut App, host: &mut dyn Host) {
    let account = app.st.drive_queue.account.clone();
    if account.is_empty() || app.st.drive_queue.run.is_some() {
        return;
    }
    let req = app.req(Mod::DriveQueue);
    st(app).load_req = req;
    let mut tx = Tx::new();
    scan(&mut tx, &account, ROWS);
    store::tx(app, host, req, tx);
}

/// The account is left: its rows stay stored.
pub(crate) fn reset(app: &mut App, host: &mut dyn Host) {
    let old = std::mem::take(st(app));
    if let Some(run) = &old.run {
        drop_run(host, run);
    }
    for want in old.wants {
        if let Want::Upload { obj, .. } = want {
            host.out().obj_release(obj);
        }
    }
    let out = host.out();
    [T_RETRY, T_SETTLED, T_IDS, T_REFUSED].into_iter().for_each(|t| app.sched.clear(out, t));
}

// ---- rows -------------------------------------------------------------------------------------------------------

fn scan(tx: &mut Tx, account: &str, prefix: &str) {
    let end = format!("{}\u{ffff}", prefix);
    tx.scan(Store::Kv, Range::Bound(Key::Pair(account, prefix), Key::Pair(account, &end), false, false), 0, false);
}

fn make(app: &mut App, host: &mut dyn Host, id: &str, op: Op) -> Row {
    let offline = shell::offline(app);
    let now = host.time().max(0.0).floor();
    let mut random = [0u8; 2];
    host.random(&mut random);
    let s = st(app);
    s.last_key = now.max(s.last_key + 1.0);
    Row { key: format!("{ROWS}{:013}{:04x}", s.last_key as u64, u16::from_le_bytes(random)), id: id.into(), op, offline }
}

fn value(r: &Row) -> Value {
    let s = |v: &str| Value::Str(v.into());
    let (kind, v) = match &r.op {
        Op::Create { name, parent, mime, size, at } => ("create", Value::obj([("name", s(name)), ("parent", s(parent)), ("mime", s(mime)), ("size", Value::Num(*size)), ("at", s(at))])),
        Op::Name(v) => ("name", s(v)),
        Op::Parent(v) => ("parent", s(v)),
        Op::Star(v) => ("star", Value::Bool(*v)),
        Op::Color(v) => ("color", s(v)),
        Op::Bin => ("bin", Value::Null),
        Op::Restore(v) => ("restore", Value::Arr(v.iter().map(|p| s(p)).collect())),
        Op::Alias(v) => ("alias", s(v)),
    };
    Value::obj([("v", Value::Num(1.0)), ("id", s(&r.id)), ("op", s(kind)), ("value", v), ("offline", Value::Bool(r.offline))])
}

/// `None`: written by a newer version; it is left alone.
fn parse(key: &str, v: &Value) -> Option<Row> {
    let x = v.get("value");
    let op = match v.get("op").as_str()? {
        "create" => Op::Create { name: x.get("name").text(), parent: x.get("parent").text(), mime: x.get("mime").text(), size: x.get("size").as_f64().unwrap_or(0.0), at: x.get("at").text() },
        "name" => Op::Name(x.text()),
        "parent" => Op::Parent(x.text()),
        "star" => Op::Star(x.flag()),
        "color" => Op::Color(x.text()),
        "bin" => Op::Bin,
        "restore" => Op::Restore(x.items().iter().map(Value::text).collect()),
        "alias" => Op::Alias(x.text()),
        _ => return None,
    };
    (v.get("v").as_f64() == Some(1.0)).then(|| Row { key: key.into(), id: v.get("id").text(), op, offline: v.get("offline").flag() })
}

fn read_rows(rows: &[(Value, Value)]) -> Vec<Row> {
    rows.iter().filter_map(|(k, v)| parse(k.items().get(1)?.as_str()?, v)).collect()
}

/// Rows read from the store replace the ones in memory, except those still being written.
fn replace_rows(app: &mut App, stored: Vec<Row>) {
    let s = st(app);
    let kept: Vec<Row> = s.rows.iter().filter(|r| s.unsaved.iter().any(|u| u.1 == r.key) && !stored.iter().any(|x| x.key == r.key)).cloned().collect();
    s.rows = stored;
    s.rows.extend(kept);
    // Later changes sort behind everything stored, whatever the clock says.
    let last = s.rows.iter().filter_map(|r| r.key.get(ROWS.len()..ROWS.len() + 13)?.parse::<f64>().ok()).fold(0.0, f64::max);
    s.last_key = s.last_key.max(last);
}

fn add(app: &mut App, host: &mut dyn Host, row: Row, tx: Tx) {
    if !app.st.drive_queue.account.is_empty() {
        let req = app.req(Mod::DriveQueue);
        st(app).unsaved.push((req, row.key.clone()));
        store::tx(app, host, req, tx);
    }
    let s = st(app);
    s.rows.push(row);
    s.parked = false;
    show(app, host, true);
    kick(app, host);
}

/// The library follows the queue.
fn show(app: &mut App, host: &mut dyn Host, draw: bool) {
    let s = &app.st.drive_queue;
    let mut edits: Vec<(String, Edit)> = Vec::new();
    for (id, e) in s.settled.iter().map(|x| (x.0.clone(), x.1.clone())).chain(outbox::edits(&s.rows)) {
        match edits.iter_mut().find(|x| x.0 == id) {
            Some((_, old)) => {
                *old = Edit {
                    create: e.create.or(old.create.take()), name: e.name.or(old.name.take()), parent: e.parent.or(old.parent.take()),
                    starred: e.starred.or(old.starred), color: e.color.or(old.color.take()), trashed: e.trashed.or(old.trashed), settled: e.settled && old.settled,
                };
            }
            None => edits.push((id, e)),
        }
    }
    home::queue_changed(app, host, edits, draw);
}

// ---- reserved ids -----------------------------------------------------------------------------------------------

/// Serves the first creation that waits for an id.
fn ask(app: &mut App, host: &mut dyn Host) {
    let s = &app.st.drive_queue;
    if s.ask.is_none() && !s.wants.is_empty() && !s.account.is_empty() {
        read_ids(app, host, true);
    }
}

fn read_ids(app: &mut App, host: &mut dyn Host, take: bool) {
    let account = app.st.drive_queue.account.clone();
    let mut tx = Tx::new();
    scan(&mut tx, &account, IDS);
    let req = app.req(Mod::DriveQueue);
    st(app).ask = Some((req, Ask::Ids(take)));
    store::tx(app, host, req, tx);
}

fn generate(app: &mut App, host: &mut dyn Host, take: bool) {
    let url = format!("{}/generateIds?count={IDS_COUNT}&space=drive&type=files", manage::FILES);
    let req = client::request(app, host, Mod::DriveQueue, Req::get(&url));
    st(app).ask = Some((req, Ask::Generate(take)));
}

/// Two tabs may read the same free id: adding to it and reading the sum in one transaction tells who has it.
fn take(app: &mut App, host: &mut dyn Host, id: String) {
    let account = app.st.drive_queue.account.clone();
    let mut tx = Tx::new();
    tx.kv_add(&account, &format!("{IDS}{id}"), 1.0);
    let req = app.req(Mod::DriveQueue);
    let s = st(app);
    (s.ask, s.candidate) = (Some((req, Ask::Take)), id);
    store::tx(app, host, req, tx);
}

fn asked(app: &mut App, host: &mut dyn Host, what: Ask, io: &Io) {
    st(app).ask = None;
    let online = !shell::offline(app) && auth::token(app).is_some();
    match what {
        Ask::Ids(wanted) => {
            let mut reply = Reply::new(io);
            let rows = if reply.ok() { reply.rows() } else { Vec::new() };
            let ids: Vec<(String, bool)> = rows.iter().filter_map(|(k, v)| Some((k.items().get(1)?.as_str()?.strip_prefix(IDS)?.to_string(), v.as_f64() == Some(0.0)))).collect();
            let free: Vec<&String> = ids.iter().filter(|i| i.1).map(|i| &i.0).collect();
            if wanted {
                return match free.first() {
                    Some(id) => { let id = (*id).clone(); take(app, host, id) }
                    None if online => generate(app, host, true),
                    None => give(app, host, None),
                };
            }
            // Taken ids are forgotten once Drive has the item.
            let account = app.st.drive_queue.account.clone();
            let mut tx = Tx::new();
            for (id, _) in ids.iter().filter(|i| !i.1 && home::catalog(app).entry(&i.0).is_some_and(|e| !e.pending)) {
                tx.kv_del(&account, &format!("{IDS}{id}"));
            }
            let low = free.len() < IDS_LOW;
            if !tx.is_empty() {
                run_tx(app, host, tx);
            }
            if low && online {
                generate(app, host, false);
            }
        }
        Ask::Generate(wanted) => {
            let body = if io.status >= 0 { Response::parse(io.data).text() } else { "" };
            let mut ids: Vec<String> = Json::parse(body).as_ref().and_then(|j| j.get("ids")).map(|ids| ids.items().iter().filter_map(|i| i.as_str().map(String::from)).collect()).unwrap_or_default();
            let mine = if wanted && !ids.is_empty() { Some(ids.remove(0)) } else { None };
            let account = app.st.drive_queue.account.clone();
            if !ids.is_empty() && !account.is_empty() {
                let mut tx = Tx::new();
                ids.iter().for_each(|id| tx.kv_put(&account, &format!("{IDS}{id}"), &Value::Num(0.0)));
                run_tx(app, host, tx);
            }
            if wanted {
                give(app, host, mine);
            }
        }
        Ask::Take => {
            let mut reply = Reply::new(io);
            let id = std::mem::take(&mut st(app).candidate);
            if reply.ok() && reply.num() == Some(1.0) {
                give(app, host, Some(id));
            } else if io.status >= 0 {
                read_ids(app, host, true);
            } else {
                give(app, host, None);
            }
        }
    }
    ask(app, host);
}

/// The creation at the head of the line gets `id`, or a local one that is replaced when Drive has given its own.
fn give(app: &mut App, host: &mut dyn Host, id: Option<String>) {
    if app.st.drive_queue.wants.is_empty() {
        return;
    }
    let want = st(app).wants.remove(0);
    let id = id.unwrap_or_else(|| {
        let mut random = [0u8; 8];
        host.random(&mut random);
        format!("{LOCAL}{}", store::sv::hex(&random))
    });
    let at = iso(host.time());
    let account = app.st.drive_queue.account.clone();
    let mut tx = Tx::new();
    let op = match want {
        Want::Id(req) => {
            let ok = !id.starts_with(LOCAL);
            return shell::deliver(app, host, req, if ok { 1 } else { -1 }, 0, if ok { id.as_bytes() } else { b"" });
        }
        Want::Folder { parent, name } => Op::Create { name, parent, mime: manage::FOLDER.into(), size: 0.0, at },
        Want::Upload { parent, name, mime, size, obj } => {
            tx.catalog_put(&account, &format!("{BYTES}{id}"), &Value::obj([("blob", Value::Blob { obj, size, mime: mime.clone() })]));
            Op::Create { name, parent, mime, size, at }
        }
    };
    let file = match &op {
        Op::Create { name, mime, .. } if mime != manage::FOLDER => Some(name.clone()),
        _ => None,
    };
    let row = make(app, host, &id, op);
    tx.kv_put(&account, &row.key, &value(&row));
    add(app, host, row, tx);
    if let (Some(name), Some(req)) = (file, app.st.drive_queue.unsaved.last().map(|u| u.0)) {
        st(app).saving.push((req, name));
    }
}

/// `new Date(ms).toISOString()`.
pub fn iso(ms: f64) -> String {
    let ms = ms.max(0.0) as i64;
    let (days, day_ms) = (ms.div_euclid(86_400_000), ms.rem_euclid(86_400_000));
    // Civil calendar from days since 1970-01-01.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{:03}Z", day_ms / 3_600_000, day_ms / 60_000 % 60, day_ms / 1000 % 60, day_ms % 1000)
}

// ---- the executor -----------------------------------------------------------------------------------------------

/// Drive can be used, and the session is confirmed to be the queue's account.
fn ready(app: &App) -> bool {
    let account = &app.st.drive_queue.account;
    !account.is_empty() && !shell::offline(app) && auth::confirmed(app, account)
}

fn kick(app: &mut App, host: &mut dyn Host) {
    let s = &app.st.drive_queue;
    if s.run.is_some() || s.retry_armed || s.parked || s.rows.is_empty() || !ready(app) {
        return;
    }
    let name = locks::queue_name(&s.account);
    let lock = app.req(Mod::DriveQueue);
    st(app).run = Some(Run { lock, req: lock, phase: Phase::Lock, step: None, sent: false });
    locks::request(host, lock, &name, false);
}

fn drop_run(host: &mut dyn Host, run: &Run) {
    if let Phase::Session { obj } | Phase::Put { obj } = run.phase {
        host.out().obj_release(obj);
    }
    locks::release(host, run.lock);
}

/// The run ends; `delay`: something failed and is tried again.
fn finish(app: &mut App, host: &mut dyn Host, failed: bool) {
    let Some(run) = st(app).run.take() else { return };
    drop_run(host, &run);
    let s = st(app);
    s.known = Known::default();
    if failed {
        s.fails += 1;
        s.retry_armed = true;
        let delay = (2_000.0 * f64::from(1u32 << s.fails.clamp(1, 8) - 1)).min(300_000.0);
        app.sched.timer(host.out(), T_RETRY, delay);
        home::badges::refresh(app, host);
    }
    if run.sent && shell::view(app) == View::Home {
        home::refresh_quiet(app, host);
    }
}

fn wait(app: &mut App, req: u32, phase: Phase) {
    if let Some(run) = st(app).run.as_mut() {
        (run.req, run.phase) = (req, phase);
    }
}

fn read(app: &mut App, host: &mut dyn Host) {
    let account = app.st.drive_queue.account.clone();
    let mut tx = Tx::new();
    scan(&mut tx, &account, ROWS);
    tx.docs_status_scan();
    let req = app.req(Mod::DriveQueue);
    wait(app, req, Phase::Scan);
    store::tx(app, host, req, tx);
}

fn scanned(app: &mut App, host: &mut dyn Host, io: &Io) {
    let mut reply = Reply::new(io);
    if reply.ok() {
        let rows = read_rows(&reply.rows());
        let account = app.st.drive_queue.account.clone();
        let mut waiting = Vec::new();
        let mut handles = Vec::new();
        for (key, v) in &reply.rows() {
            v.handles(&mut handles);
            let r = DocRecord::from_value(v);
            if r.account == account && !r.flags.created {
                waiting.push(Tx::doc_of(&key.text()).to_string());
            }
        }
        handles.into_iter().for_each(|h| host.out().obj_release(h));
        let old = app.st.drive_queue.rows.clone();
        let changed = old != rows;
        replace_rows(app, rows);
        st(app).known.waiting = waiting;
        if changed {
            // Another tab queued something, or has sent what this one still showed as waiting.
            let gone: Vec<Row> = old.into_iter().filter(|r| !app.st.drive_queue.rows.iter().any(|x| x.key == r.key)).collect();
            for (id, edit) in outbox::edits(&gone) {
                if !id.starts_with(LOCAL) {
                    home::catalog_mut(app).commit(&id, &edit);
                    settled(app, host, id, &edit);
                }
                if let Some(run) = st(app).run.as_mut() {
                    run.sent = true;
                }
            }
            show(app, host, true);
        }
    }
    advance(app, host);
}

/// Drive has `edit`; older listings may still arrive.
fn settled(app: &mut App, host: &mut dyn Host, id: String, edit: &Edit) {
    let until = host.now() + SETTLE_MS;
    let edit = Edit { create: None, settled: true, ..edit.clone() };
    st(app).settled.push((id, edit, until));
    app.sched.timer(host.out(), T_SETTLED, SETTLE_MS + 1.0);
}

/// Sends the next request, or ends the run.
fn advance(app: &mut App, host: &mut dyn Host) {
    if !ready(app) {
        return finish(app, host, false);
    }
    if app.st.drive_queue.rows.iter().any(|r| matches!(r.op, Op::Bin | Op::Restore(_))) {
        st(app).known.tree = home::catalog(app).tree();
    }
    let now = host.now();
    let s = st(app);
    s.known.put_off = s.refused.iter().filter(|r| r.2 > now).map(|r| r.0.clone()).collect();
    let s = &app.st.drive_queue;
    let Some(step) = outbox::next(&s.rows, &s.known) else {
        let spent = outbox::spent_aliases(&s.rows);
        if !spent.is_empty() {
            delete(app, host, &spent, Tx::new());
        }
        let s = st(app);
        s.parked = !s.rows.is_empty();
        s.fails = 0;
        return finish(app, host, false);
    };
    if let Some(run) = st(app).run.as_mut() {
        run.step = Some(step.clone());
    }
    let own = Mod::DriveQueue;
    let (req, phase) = match &step.act {
        Act::Drop => return answer(app, host, Answer::Done, ""),
        Act::Look(folder) => (manage::get(app, host, own, folder, "id,trashed,capabilities(canAddChildren)"), Phase::Send),
        Act::Folder { id, name, parent, color } if !id.starts_with(LOCAL) => (manage::create_folder(app, host, own, id, parent, name, color), Phase::Send),
        Act::Folder { id, .. } => (manage::find_marked(app, host, own, id), Phase::Search),
        Act::Upload { id, .. } if id.starts_with(LOCAL) => (manage::find_marked(app, host, own, id), Phase::Search),
        Act::Upload { id, .. } => return read_bytes(app, host, &id.clone()),
        Act::Name { id, name } => (manage::rename(app, host, own, id, name), Phase::Send),
        Act::Parent { id, .. } => (manage::get(app, host, own, id, "parents"), Phase::Parents),
        Act::Star { id, on } => (manage::star(app, host, own, id, *on), Phase::Send),
        Act::Color { id, color } => (manage::color(app, host, own, id, color), Phase::Send),
        Act::Bin { id } => (manage::trash(app, host, own, id), Phase::Send),
        Act::Restore { id, parents } => (manage::restore(app, host, own, id, parents), Phase::Send),
    };
    wait(app, req, phase);
    note_log(app, &step);
}

#[cfg(any(test, feature = "testapi"))]
fn note_log(app: &mut App, step: &Step) {
    let text = format!("{:?}", step.act);
    st(app).log.push(text.split([' ', '(']).next().unwrap_or("").to_string());
}
#[cfg(not(any(test, feature = "testapi")))]
fn note_log(_: &mut App, _: &Step) {}

/// Sends `tx` to the store; the request it is answered at.
#[inline(never)]
fn run_tx(app: &mut App, host: &mut dyn Host, tx: Tx) -> u32 {
    let req = app.req(Mod::DriveQueue);
    store::tx(app, host, req, tx);
    req
}

fn read_bytes(app: &mut App, host: &mut dyn Host, id: &str) {
    let account = app.st.drive_queue.account.clone();
    let mut tx = Tx::new();
    tx.catalog_get(&account, &format!("{BYTES}{id}"));
    let req = app.req(Mod::DriveQueue);
    wait(app, req, Phase::Bytes);
    store::tx(app, host, req, tx);
}

/// What a failed (or accepted) response means for the queue.
fn meaning(io: &Io) -> Answer {
    let busy = || {
        let t = String::from_utf8_lossy(io.data).to_ascii_lowercase();
        t.contains("ratelimit") || t.contains("rate limit") || t.contains("quota")
    };
    match io.status {
        409 => Answer::Exists,
        s if s >= 0 => Answer::Done,
        -404 | -410 => Answer::Missing,
        -403 if !busy() => Answer::Denied,
        -400 | -422 => Answer::Denied,
        _ => Answer::Later,
    }
}

fn answered(app: &mut App, host: &mut dyn Host, io: &Io) {
    let Some(run) = st(app).run.as_mut() else { return };
    let phase = std::mem::replace(&mut run.phase, Phase::Send);
    run.req = 0;
    match phase {
        // Without Web Locks (or a store) the queue still runs: every request can be repeated.
        Phase::Lock => return read(app, host),
        Phase::Scan => return scanned(app, host, io),
        _ => {}
    }
    let Some(step) = run.step.clone() else { return };
    let body = || if io.status >= 0 { Json::parse(Response::parse(io.data).text()) } else { None };
    // Without a session nothing is wrong with the request: the next sign-in goes on.
    if !matches!(phase, Phase::Bytes) && matches!(io.status, err::AUTH | -401) {
        if let Phase::Session { obj } | Phase::Put { obj } = phase {
            host.out().obj_release(obj);
        }
        return finish(app, host, false);
    }
    let own = Mod::DriveQueue;
    match phase {
        Phase::Lock | Phase::Scan => {}
        Phase::Send => {
            let mut a = meaning(io);
            if let (Act::Look(_), Answer::Done) = (&step.act, a) {
                let b = body().unwrap_or(Json::Null);
                let closed = b.get("capabilities").and_then(|c| c.get("canAddChildren")).is_some_and(|c| !c.truthy());
                if b.get("trashed").is_some_and(Json::truthy) || closed {
                    a = Answer::Missing;
                }
            }
            if matches!(step.act, Act::Parent { .. }) && a == Answer::Missing {
                a = Answer::NoFolder; // the file was there a moment ago
            }
            let id = body().map(|b| b.text("id").to_string()).unwrap_or_default();
            answer(app, host, refusal(&step, a, io), &id);
        }
        Phase::Parents => {
            let Act::Parent { id, folder } = &step.act else { return };
            let a = meaning(io);
            if a != Answer::Done {
                return answer(app, host, a, "");
            }
            let parents: Vec<String> = body().and_then(|b| b.get("parents").map(|p| p.items().iter().filter_map(|i| i.as_str().map(String::from)).collect())).unwrap_or_default();
            let root = home::catalog(app).root_id();
            if parents.len() == 1 && (parents[0] == *folder || outbox::is_root(folder) && !root.is_empty() && parents[0] == root) {
                return answer(app, host, Answer::Done, "");
            }
            let parents: Vec<String> = parents.into_iter().filter(|p| p != folder).collect();
            let req = manage::move_to(app, host, own, id, folder, &parents);
            wait(app, req, Phase::Send);
        }
        Phase::Search => {
            let a = meaning(io);
            if a != Answer::Done {
                return answer(app, host, Answer::Later, "");
            }
            let found = body().and_then(|b| b.get("files").and_then(|f| f.items().first().map(|f| f.text("id").to_string()))).unwrap_or_default();
            if !found.is_empty() {
                return answer(app, host, Answer::Exists, &found);
            }
            match &step.act {
                Act::Folder { id, name, parent, color } => {
                    let req = manage::create_folder(app, host, own, id, parent, name, color);
                    wait(app, req, Phase::Send);
                }
                _ => read_bytes(app, host, &step.id),
            }
        }
        Phase::Bytes => {
            let mut reply = Reply::new(io);
            let row = if reply.ok() { reply.value() } else { Value::Undef };
            let (Act::Upload { id, name, parent, mime, size }, Value::Blob { obj, .. }) = (&step.act, row.get("blob")) else {
                // The browser lost the bytes (storage eviction): there is nothing left to send.
                return if io.status >= 0 { answer(app, host, Answer::Missing, "") } else { answer(app, host, Answer::Later, "") };
            };
            let req = manage::upload_start(app, host, own, id, name, mime, *size, parent);
            wait(app, req, Phase::Session { obj: *obj });
            note_log(app, &step);
        }
        Phase::Session { obj } => {
            let session = if io.status >= 0 { Response::parse(io.data).header("location").unwrap_or("").to_string() } else { String::new() };
            if session.is_empty() {
                host.out().obj_release(obj);
                let a = refusal(&step, meaning(io), io);
                full(app, host, io);
                return answer(app, host, if a == Answer::Done { Answer::Later } else { a }, "");
            }
            let Act::Upload { size, .. } = &step.act else { return };
            let req = manage::upload_put(app, host, own, &session, obj, *size);
            wait(app, req, Phase::Put { obj });
        }
        Phase::Put { obj } => {
            host.out().obj_release(obj);
            let id = body().map(|b| b.text("id").to_string()).unwrap_or_default();
            let a = meaning(io);
            full(app, host, io);
            // Whatever it was, sending the file again at once would not be better.
            answer(app, host, if a == Answer::Done || a == Answer::Exists { a } else { Answer::Refused }, &id);
        }
    }
}

/// Drive read this creation and does not want it (403 with a quota or rate, 4xx): not a reason to hold the rest back.
fn refusal(step: &Step, a: Answer, io: &Io) -> Answer {
    let creation = matches!(step.act, Act::Folder { .. } | Act::Upload { .. });
    if creation && a == Answer::Later && matches!(io.status, -499..=-400) && !matches!(io.status, -429 | -408) { Answer::Refused } else { a }
}

/// Says once that there is no room in Drive.
fn full(app: &mut App, host: &mut dyn Host, io: &Io) {
    let text = String::from_utf8_lossy(io.data);
    if io.status == -403 && (text.contains("storageQuota") || text.contains("storage quota")) && app.st.drive_queue.refused.is_empty() {
        home::notice(app, host, "Google Drive storage is full. Your local copy is safe.");
    }
}

/// Deletes finished rows in one transaction with what `tx` already writes.
fn delete(app: &mut App, host: &mut dyn Host, keys: &[String], mut tx: Tx) {
    let account = app.st.drive_queue.account.clone();
    for key in keys {
        tx.kv_del(&account, key);
    }
    st(app).rows.retain(|r| !keys.contains(&r.key));
    run_tx(app, host, tx);
}

/// Settles the step with Drive's answer (`real`: the id Drive gave a creation) and goes on.
fn answer(app: &mut App, host: &mut dyn Host, a: Answer, real: &str) {
    let Some(step) = st(app).run.as_mut().and_then(|r| r.step.take()) else { return };
    let creation = matches!(step.act, Act::Folder { .. } | Act::Upload { .. });
    // An item without a reserved id is only known once Drive says which one it is; the next attempt looks for it.
    let a = if creation && real.is_empty() && step.id.starts_with(LOCAL) && matches!(a, Answer::Done | Answer::Exists) { Answer::Later } else { a };
    let mut known = std::mem::take(&mut st(app).known);
    let lost_bytes = matches!(step.act, Act::Upload { .. }) && a == Answer::Missing;
    let out = if lost_bytes && matches!(&step.act, Act::Upload { parent, .. } if outbox::is_root(parent)) {
        outbox::Outcome { delete: step.done.clone(), note: Some(Note::Gone), ..Default::default() }
    } else {
        outbox::settle(&step, a, &mut known)
    };
    st(app).known = known;
    if out.retry {
        return finish(app, host, true);
    }
    if app.st.drive_queue.known.put_off.contains(&step.id) {
        let now = host.now();
        let s = st(app);
        let n = s.refused.iter().find(|r| r.0 == step.id).map_or(0, |r| r.1);
        s.refused.retain(|r| r.0 != step.id);
        let wait = REFUSED_MS * f64::from(1u32 << n.min(6));
        s.refused.push((step.id.clone(), n + 1, now + wait));
        let first = s.refused.iter().map(|r| r.2).filter(|t| *t > now).fold(now + wait, f64::min);
        app.sched.timer(host.out(), T_REFUSED, first - now + 1.0);
        home::badges::refresh(app, host);
        return advance(app, host);
    }
    st(app).refused.retain(|r| r.0 != step.id);
    st(app).fails = 0;
    if !out.delete.is_empty() {
        let account = app.st.drive_queue.account.clone();
        let mut tx = Tx::new();
        let local = step.id.starts_with(LOCAL) && !real.is_empty();
        let id = if local { real.to_string() } else { step.id.clone() };
        let name = home::catalog(app).entry(&step.id).map(|e| e.name.clone()).or(step.edit.name.clone());
        if local {
            let row = make(app, host, &step.id, Op::Alias(real.into()));
            tx.kv_put(&account, &row.key, &value(&row));
            st(app).rows.push(row);
            home::folder_renamed(app, &step.id, real);
        }
        if matches!(step.act, Act::Upload { .. }) {
            tx.catalog_del(&account, &format!("{BYTES}{}", step.id));
        }
        if out.commit {
            if let Some(entry) = home::catalog_mut(app).commit(&id, &step.edit) {
                home::entry_patch(&mut tx, &account, &entry);
            }
            settled(app, host, id.clone(), &step.edit);
            if let Act::Name { name, .. } = &step.act {
                named(app, host, &id, name);
            }
        }
        if let Some(run) = st(app).run.as_mut() {
            run.sent |= out.commit || out.note.is_some();
        }
        delete(app, host, &out.delete, tx);
        show(app, host, out.note.is_some() || local);
        if let Some(note) = out.note {
            tell(app, host, note, &step, name.as_deref().unwrap_or(""));
        }
    }
    advance(app, host);
}

/// The sync engine learns the name this device gave the open document, so that it is not taken for a rename made
/// elsewhere.
fn named(app: &mut App, host: &mut dyn Host, id: &str, name: &str) {
    use crate::doc::session;
    if session::doc_id(app) == id && session::get(app).is_some_and(|s| s.record.flags.created) {
        let actor = session::get(app).and_then(|s| s.author.as_ref()).map_or(ihn_core::id::ActorId(0), |a| a.actor);
        crate::export::upload::pushed_name(app, host, name.into(), actor);
        crate::editor::view::update_title(app, host);
    }
}

fn tell(app: &mut App, host: &mut dyn Host, note: Note, step: &Step, name: &str) {
    if shell::view(app) != View::Home {
        // The open document's title is what the user sees of it.
        if matches!(step.act, Act::Name { .. }) {
            shell::status(app, host, "Rename failed", shell::StatusOpts::from(shell::Status::Info).preserve());
        }
    }
    let name = if name.is_empty() { "This item" } else { name.strip_suffix(".pdf").unwrap_or(name) };
    let text = match note {
        Note::InMyDrive if matches!(step.act, Act::Parent { .. }) => format!("{name} was moved to My Drive: its folder is not available."),
        Note::InMyDrive => format!("{name} was saved in My Drive: its folder is not available."),
        Note::NotMoved => format!("{name} was not moved: the folder is not available."),
        Note::Gone if matches!(step.act, Act::Upload { .. }) => format!("{name} could not be uploaded. Choose the file again."),
        Note::Gone => format!("{name} is no longer in Drive."),
        Note::Denied => format!("{name} was not changed: Drive denied access."),
    };
    home::notice(app, host, &text);
}

// ---- events -----------------------------------------------------------------------------------------------------

/// Called once at boot, in `app::MODULES` order, after the `Ui` table is bound.
pub fn init(_app: &mut App, _host: &mut dyn Host) {}

/// Events addressed to this module (ids made with `abi::tag`) and broadcasts (`Life`, `Msg`). Returns `abi::ret` bits.
pub fn event(app: &mut App, host: &mut dyn Host, event: &Event) -> u32 {
    match *event {
        Event::Timer(T_RETRY) => {
            st(app).retry_armed = false;
            kick(app, host);
        }
        Event::Timer(T_REFUSED) => {
            let now = host.now();
            if let Some(next) = app.st.drive_queue.refused.iter().map(|r| r.2 - now).filter(|t| *t > 0.0).reduce(f64::min) {
                app.sched.timer(host.out(), T_REFUSED, next + 1.0);
            }
            st(app).parked = false;
            kick(app, host);
        }
        Event::Timer(T_SETTLED) => {
            let now = host.now();
            let s = st(app);
            s.settled.retain(|x| x.2 > now);
            if let Some(next) = s.settled.iter().map(|x| x.2 - now).reduce(f64::min) {
                app.sched.timer(host.out(), T_SETTLED, next + 1.0);
            }
            show(app, host, false);
        }
        Event::Timer(T_IDS) => {
            if ready(app) && shell::view(app) == View::Home && app.st.drive_queue.ask.is_none() {
                read_ids(app, host, false);
            }
        }
        Event::Io(io) if io.req == 0 => {}
        Event::Io(io) if io.req == app.st.drive_queue.load_req => {
            st(app).load_req = 0;
            let mut reply = Reply::new(&io);
            if reply.ok() && app.st.drive_queue.run.is_none() {
                let rows = read_rows(&reply.rows());
                let new = rows != app.st.drive_queue.rows;
                replace_rows(app, rows);
                show(app, host, new);
            }
            st(app).parked = false;
            kick(app, host);
        }
        Event::Io(io) if app.st.drive_queue.ask.is_some_and(|a| a.0 == io.req) => {
            let what = app.st.drive_queue.ask.unwrap().1;
            asked(app, host, what, &io);
        }
        Event::Io(io) if app.st.drive_queue.run.as_ref().is_some_and(|r| r.req == io.req) => answered(app, host, &io),
        Event::Io(io) => {
            if let Some(at) = app.st.drive_queue.saving.iter().position(|s| s.0 == io.req) {
                let name = st(app).saving.remove(at).1;
                let text = if io.status >= 0 { format!("Saved on this device: {name}") } else { format!("{name} could not be saved on this device.") };
                home::notice(app, host, &text);
            }
            // A row that could not be stored lives as long as this page.
            if io.status >= 0 {
                st(app).unsaved.retain(|u| u.0 != io.req);
            }
            if io.obj != 0 {
                host.out().obj_release(io.obj);
            }
        }
        Event::Msg(m) if m.chan == shell::sig::NETWORK && m.data == b"1" && !app.st.drive_queue.account.is_empty() => {
            let s = st(app);
            (s.fails, s.retry_armed) = (0, false);
            app.sched.clear(host.out(), T_RETRY);
            app.sched.timer(host.out(), T_IDS, IDS_DELAY_MS);
            reload(app, host);
        }
        // A tab that was closed may have left changes behind.
        Event::Life(l) if l.code == crate::abi::life::VISIBILITY && l.a == 0.0 => reload(app, host),
        // "Waiting to upload" was pressed.
        Event::Msg(m) if m.chan == home::sig::RETRY_SYNC => {
            let s = st(app);
            s.refused.iter_mut().for_each(|r| r.2 = 0.0);
            (s.retry_armed, s.parked) = (false, false);
            app.sched.clear(host.out(), T_RETRY);
            kick(app, host);
        }
        Event::Msg(m) if m.chan == shell::sig::ACCOUNT || m.chan == shell::sig::AUTH => kick(app, host),
        _ => {}
    }
    0
}

/// `__IHN_TEST_API__.cmd('drive.queue.state')` → `{rows, unsaved, running, failing, sent}`; `ids` fills the pool now.
pub fn test_cmd(app: &mut App, host: &mut dyn Host, name: &str, _args: &str) -> Option<String> {
    let s = &app.st.drive_queue;
    match name {
        "state" => {
            #[cfg(any(test, feature = "testapi"))]
            let log = s.log.clone();
            #[cfg(not(any(test, feature = "testapi")))]
            let log = Vec::new();
            let list = |v: Vec<String>| v.iter().map(|x| json_str(x)).collect::<Vec<_>>().join(",");
            let rows = list(s.rows.iter().map(|r| format!("{} {}", r.id, value(r).get("op").text())).collect());
            Some(format!("{{\"rows\":[{rows}],\"unsaved\":{},\"running\":{},\"failing\":{},\"sent\":[{}]}}", s.unsaved.len(), s.run.is_some(), s.retry_armed, list(log)))
        }
        "ids" => {
            if s.ask.is_none() {
                read_ids(app, host, false);
            }
            Some("true".into())
        }
        _ => None,
    }
}

#[cfg(test)]
#[path = "queue_tests.rs"]
mod tests;
