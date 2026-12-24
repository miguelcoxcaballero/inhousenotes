//! The executor against a small Drive that answers its HTTP requests: faults, restarts and a second tab.

use super::*;
use crate::abi::{fam, life};
use crate::host::FakeHost;
use crate::shell::fx;
use crate::shell::testkit;
use crate::store::fake::MemDb;
use ihn_core::codec::Reader;
use std::collections::{BTreeMap, HashMap, VecDeque};

const ANA: &str = "ana@example.com";

#[derive(Clone, Debug, Default, PartialEq)]
struct File {
    name: String,
    parent: String,
    starred: bool,
    color: String,
    trashed: bool,
    folder: bool,
    mark: String,
}

#[derive(Clone, Copy, PartialEq)]
enum Fault {
    /// Applied, but the answer never arrives.
    Lost,
    /// Never arrives.
    Cut,
    Status(i32),
}

struct Drive {
    files: BTreeMap<String, File>,
    online: bool,
    user: &'static str,
    /// One per write, before it runs.
    faults: VecDeque<Option<Fault>>,
    writes: Vec<String>,
    ids: u32,
    sessions: HashMap<String, (String, File)>,
}

fn plain(url: &str) -> String {
    let b = url.as_bytes();
    let (mut out, mut i) = (Vec::new(), 0);
    while i < b.len() {
        if b[i] == b'%' {
            out.push(u8::from_str_radix(&url[i + 1..i + 3], 16).unwrap());
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap()
}

impl Drive {
    fn new() -> Drive { Drive { files: BTreeMap::new(), online: true, user: ANA, faults: VecDeque::new(), writes: Vec::new(), ids: 0, sessions: HashMap::new() } }
    fn json(&self, id: &str) -> String {
        let f = &self.files[id];
        format!(
            "{{\"id\":\"{id}\",\"name\":\"{}\",\"mimeType\":\"{}\",\"parents\":[\"{}\"],\"starred\":{},\"trashed\":{},\"folderColorRgb\":\"{}\",\"ownedByMe\":true,\"modifiedTime\":\"2026-12-01T00:00:00.000Z\"}}",
            f.name, if f.folder { manage::FOLDER } else { "application/pdf" }, f.parent, f.starred, f.trashed, f.color
        )
    }
    fn make(&mut self, body: &str) -> Result<(String, File), i32> {
        let b = Json::parse(body).unwrap();
        let parent = b.get("parents").and_then(|p| p.items().first()?.as_str().map(String::from)).unwrap_or("root".into());
        if parent != "root" && !self.files.contains_key(&parent) {
            return Err(404);
        }
        let mut id = b.text("id").to_string();
        if self.files.contains_key(&id) {
            return Err(409);
        }
        if id.is_empty() {
            self.ids += 1;
            id = format!("drive-{}", self.ids);
        }
        let mark = b.get("appProperties").map(|p| p.text("ihn6Op").to_string()).unwrap_or_default();
        Ok((id, File { name: b.text("name").into(), parent, folder: b.text("mimeType") == manage::FOLDER, color: b.text("folderColorRgb").into(), mark, ..File::default() }))
    }
    /// `(status, headers, body)`.
    fn answer(&mut self, method: &str, url: &str, body: &str) -> (i32, String, String) {
        let ok = |body: String| (200, String::new(), body);
        let url = plain(url);
        if url.contains("/about?fields=kind") {
            return (401, String::new(), "{}".into());
        }
        if url.contains("/about?") {
            return ok(format!("{{\"user\":{{\"displayName\":\"U\",\"emailAddress\":\"{}\"}}}}", self.user));
        }
        if url.contains("/generateIds") {
            let ids: Vec<String> = (0..50).map(|_| { self.ids += 1; format!("\"r-{}\"", self.ids) }).collect();
            return ok(format!("{{\"ids\":[{}]}}", ids.join(",")));
        }
        let path = url.split('?').next().unwrap();
        let id = path.split("/files/").nth(1).unwrap_or("").to_string();
        let refuse = |s: i32| (s, String::new(), "{}".to_string());
        match method {
            "GET" if url.contains("appProperties has") => {
                let found: Vec<String> = self.files.iter().filter(|(_, f)| !f.mark.is_empty() && url.contains(&f.mark)).map(|(id, _)| self.json(id)).collect();
                ok(format!("{{\"files\":[{}]}}", found.join(",")))
            }
            "GET" if id.is_empty() => {
                let found: Vec<String> = self.files.iter().filter(|(_, f)| {
                    f.trashed == url.contains("trashed=true") && (!url.contains("' in parents") || url.contains(&format!("'{}' in parents", f.parent)))
                        && (url.contains("(mimeType") || url.contains(&format!("mimeType='{}'", if f.folder { manage::FOLDER } else { "application/pdf" }))) && (!url.contains("starred=true") || f.starred) && !url.contains("sharedWithMe")
                }).map(|(id, _)| self.json(id)).collect();
                ok(format!("{{\"files\":[{}]}}", found.join(",")))
            }
            "GET" => if self.files.contains_key(&id) { ok(self.json(&id)) } else { refuse(404) },
            "POST" => match self.make(body) {
                Err(s) => refuse(s),
                Ok((id, f)) if url.contains("uploadType=resumable") => {
                    self.ids += 1;
                    let session = format!("https://www.googleapis.com/session/{}", self.ids);
                    self.sessions.insert(session.clone(), (id, f));
                    (200, format!("location: {session}\n"), String::new())
                }
                Ok((id, f)) => {
                    self.files.insert(id.clone(), f);
                    ok(self.json(&id))
                }
            },
            "PUT" => {
                let (id, f) = self.sessions[&url].clone();
                if self.files.contains_key(&id) {
                    return refuse(409);
                }
                self.files.insert(id.clone(), f);
                ok(self.json(&id))
            }
            "PATCH" => {
                let to = url.split("addParents=").nth(1).map(|t| t.split('&').next().unwrap().to_string());
                if !self.files.contains_key(&id) || to.as_ref().is_some_and(|t| t != "root" && !self.files.contains_key(t)) {
                    return refuse(404);
                }
                let f = self.files.get_mut(&id).unwrap();
                if let Some(to) = to {
                    f.parent = to;
                }
                let b = Json::parse(body).unwrap_or(Json::Null);
                if b.get("name").is_some() { f.name = b.text("name").into(); }
                if let Some(v) = b.get("starred") { f.starred = v.truthy(); }
                if let Some(v) = b.get("trashed") { f.trashed = v.truthy(); }
                if b.get("folderColorRgb").is_some() { f.color = b.text("folderColorRgb").into(); }
                ok(self.json(&id))
            }
            _ => panic!("{method} {url}"),
        }
    }
}

struct Tab {
    app: App,
    host: FakeHost,
    timers: BTreeMap<u32, f64>,
}

fn boot(db: &mut MemDb, drive: &mut Drive, time: f64) -> Tab {
    let (app, host) = testkit::boot(fx::BOOT_SIGNED_IN, |h| {
        h.time = time;
        h.local.insert("drive-token-v1".into(), format!("{{\"token\":\"tok\",\"expiry\":{},\"grantedScopes\":\"{}\"}}", time + 3_600_000.0, auth::DRIVE_SCOPE));
        h.local.insert("drive-hint-email".into(), ANA.into());
    });
    let mut t = Tab { app, host, timers: BTreeMap::new() };
    t.run(db, drive);
    t
}

impl Tab {
    fn run(&mut self, db: &mut MemDb, drive: &mut Drive) {
        for _ in 0..2000 {
            db.pump_io(&mut self.app, &mut self.host);
            let buf = std::mem::take(&mut self.host.out.w.buf);
            let mut r = Reader::new(&buf);
            let mut answers = Vec::new();
            while !r.is_empty() {
                let (family, op, payload) = (r.u8().unwrap(), r.u8().unwrap(), r.bytes().unwrap());
                let mut p = Reader::new(payload);
                match (family, op) {
                    (fam::FX, crate::abi::fx::TIMER_SET) => { self.timers.insert(p.u32().unwrap(), p.f64().unwrap()); }
                    (fam::FX, crate::abi::fx::TIMER_CLEAR) => { self.timers.remove(&p.u32().unwrap()); }
                    (fam::FX, fx::op::FETCH) => {
                        let (req, method, url) = (p.u32().unwrap(), p.str().unwrap(), p.str().unwrap());
                        p.str();
                        (p.u32(), p.f64(), p.f64());
                        let body = if p.u8() == Some(1) { p.str().unwrap_or("") } else { "" };
                        answers.push(self.fetch(drive, req, method, url, body));
                    }
                    _ => {}
                }
            }
            if answers.is_empty() {
                return;
            }
            for (req, status, data) in answers {
                testkit::io(&mut self.app, &mut self.host, req, status, &data);
            }
        }
        panic!("requests never end");
    }
    fn fetch(&mut self, drive: &mut Drive, req: u32, method: &str, url: &str, body: &str) -> (u32, i32, Vec<u8>) {
        let failed = (req, fx::status::FAILED, b"Failed to fetch".to_vec());
        if !drive.online {
            return failed;
        }
        let write = method != "GET";
        let fault = if write { drive.faults.pop_front().flatten() } else { None };
        if write {
            drive.writes.push(format!("{method} {}", url.split("/v3/files").nth(1).unwrap_or("session").split("fields").next().unwrap()));
        }
        match fault {
            Some(Fault::Cut) => return failed,
            Some(Fault::Status(s)) => return (req, s, testkit::response("", "{\"error\":\"rateLimitExceeded\"}")),
            _ => {}
        }
        let (status, headers, body) = drive.answer(method, url, body);
        if fault == Some(Fault::Lost) {
            return failed;
        }
        (req, status, testkit::response(&headers, &body))
    }
    fn online(&mut self, db: &mut MemDb, drive: &mut Drive, on: bool) {
        drive.online = on;
        testkit::life(&mut self.app, &mut self.host, if on { life::ONLINE } else { life::OFFLINE }, 0.0);
        self.run(db, drive);
        assert_eq!(shell::offline(&self.app), !on);
    }
    /// The queue's retry timer fires, if it is armed; returns its delay.
    fn retry(&mut self, db: &mut MemDb, drive: &mut Drive) -> Option<f64> {
        let ms = self.timers.remove(&T_RETRY)?;
        self.host.advance(ms);
        testkit::timer(&mut self.app, &mut self.host, T_RETRY);
        self.run(db, drive);
        Some(ms)
    }
    fn settle(&mut self, db: &mut MemDb, drive: &mut Drive) {
        for _ in 0..40 {
            if self.retry(db, drive).is_none() {
                return;
            }
        }
        panic!("never settles: {:?}", self.app.st.drive_queue.rows);
    }
    fn folder(&mut self, db: &mut MemDb, drive: &mut Drive, parent: &str, name: &str) -> String {
        create_folder(&mut self.app, &mut self.host, parent, name);
        self.run(db, drive);
        self.id(name)
    }
    fn id(&self, name: &str) -> String { home::catalog(&self.app).folder("root", None, &mut |a: &str, b: &str| a.cmp(b)).iter().chain(&home::catalog(&self.app).home().recents).find(|e| e.name == name).map(|e| e.id.clone()).unwrap_or_else(|| panic!("{name} is not shown")) }
    fn push(&mut self, db: &mut MemDb, drive: &mut Drive, id: &str, op: Op) {
        push(&mut self.app, &mut self.host, id, op);
        self.run(db, drive);
    }
    fn pool(&mut self, db: &mut MemDb, drive: &mut Drive) {
        self.timers.remove(&T_IDS);
        testkit::timer(&mut self.app, &mut self.host, T_IDS);
        self.run(db, drive);
    }
    fn rows(&self) -> usize { self.app.st.drive_queue.rows.len() }
}

/// The page is gone: its locks are free and its requests unanswered.
fn close(db: &mut MemDb, tab: Tab) -> f64 {
    db.held.clear();
    tab.host.time + 1000.0
}

const T0: f64 = 1_800_000_000_000.0;

fn all_at_once(tab: &mut Tab, db: &mut MemDb, drive: &mut Drive) -> String {
    let id = tab.folder(db, drive, "root", "Trip");
    tab.push(db, drive, &id, Op::Name("Trip 2".into()));
    tab.push(db, drive, &id, Op::Name("Trip 3".into()));
    tab.push(db, drive, &id, Op::Star(true));
    tab.push(db, drive, &id, Op::Color("#ff0000".into()));
    let inner = {
        create_folder(&mut tab.app, &mut tab.host, &id, "Inner");
        tab.run(db, drive);
        home::catalog(&tab.app).folder(&id, None, &mut |a: &str, b: &str| a.cmp(b))[0].id.clone()
    };
    tab.push(db, drive, &inner, Op::Bin);
    id
}

#[test]
fn offline_changes_are_shown_survive_a_restart_and_reach_drive_once() {
    let (mut db, mut drive) = (MemDb::default(), Drive::new());
    let mut tab = boot(&mut db, &mut drive, T0);
    tab.pool(&mut db, &mut drive);
    tab.online(&mut db, &mut drive, false);
    let id = all_at_once(&mut tab, &mut db, &mut drive);
    assert!(id.starts_with("r-"), "a reserved Drive id: {id}");
    assert!(drive.writes.is_empty() && drive.files.is_empty());
    let time = close(&mut db, tab);

    let mut tab = boot(&mut db, &mut drive, time);
    assert!(shell::offline(&tab.app) && tab.rows() > 0);
    let e = home::catalog(&tab.app).entry(&id).cloned().expect("still shown after a restart");
    assert_eq!((e.name.as_str(), e.starred, e.folder_color.as_str()), ("Trip 3", true, "#ff0000"));
    tab.online(&mut db, &mut drive, true);
    assert_eq!(drive.files.len(), 1, "a folder that was never sent and is in the bin is not made: {:?}", drive.files);
    assert_eq!(drive.files[&id], File { name: "Trip 3".into(), parent: "root".into(), starred: true, color: "#ff0000".into(), folder: true, ..File::default() });
    assert_eq!(drive.writes.iter().filter(|w| w.starts_with("POST")).count(), 1, "{:?}", drive.writes);
    assert_eq!(tab.rows(), 0);
    // The stored library has it all: the next start needs nothing from the queue.
    drive.online = false;
    let time = close(&mut db, tab);
    let tab = boot(&mut db, &mut drive, time);
    let e = home::catalog(&tab.app).entry(&id).expect("stored");
    assert_eq!((e.name.as_str(), e.starred, tab.rows()), ("Trip 3", true, 0));
}

#[test]
fn a_restart_after_every_request_and_lost_answers_make_nothing_twice() {
    for reserved in [true, false] {
        for fault in [Fault::Lost, Fault::Cut, Fault::Status(429), Fault::Status(503)] {
            for at in 0..6 {
                let (mut db, mut drive) = (MemDb::default(), Drive::new());
                let mut tab = boot(&mut db, &mut drive, T0);
                if reserved {
                    tab.pool(&mut db, &mut drive);
                }
                tab.online(&mut db, &mut drive, false);
                all_at_once(&mut tab, &mut db, &mut drive);
                drive.faults = std::iter::repeat_n(None, at).chain(std::iter::repeat_n(Some(fault), 1 + at % 3)).collect();
                tab.online(&mut db, &mut drive, true);
                let time = close(&mut db, tab);
                let mut tab = boot(&mut db, &mut drive, time);
                tab.settle(&mut db, &mut drive);
                let made: Vec<&File> = drive.files.values().filter(|f| !f.trashed).collect();
                assert_eq!(made.len(), 1, "{:?} {:?}", drive.files, drive.writes);
                assert_eq!((made[0].name.as_str(), made[0].starred, made[0].color.as_str()), ("Trip 3", true, "#ff0000"));
                assert!(tab.app.st.drive_queue.rows.is_empty(), "{:?}", tab.app.st.drive_queue.rows);
                assert!(home::catalog(&tab.app).entry(drive.files.iter().find(|f| !f.1.trashed).unwrap().0).is_some());
            }
        }
    }
}

#[test]
fn failures_back_off_without_a_request_storm() {
    let (mut db, mut drive) = (MemDb::default(), Drive::new());
    let mut tab = boot(&mut db, &mut drive, T0);
    tab.pool(&mut db, &mut drive);
    drive.faults.extend(std::iter::repeat_n(Some(Fault::Status(503)), 20));
    tab.folder(&mut db, &mut drive, "root", "A");
    let mut delays = Vec::new();
    for n in 1..=10 {
        assert_eq!(drive.writes.len(), n, "one request per attempt");
        // More changes do not send more.
        tab.push(&mut db, &mut drive, "x", Op::Star(true));
        assert_eq!(drive.writes.len(), n);
        delays.push(tab.retry(&mut db, &mut drive).expect("armed"));
    }
    assert_eq!(delays, [2e3, 4e3, 8e3, 16e3, 32e3, 64e3, 128e3, 256e3, 256e3, 256e3]);
    assert!(db.held.keys().all(|k| !k.starts_with("ihn6-queue")), "another tab may try meanwhile");
}

#[test]
fn nothing_is_sent_with_another_account() {
    let (mut db, mut drive) = (MemDb::default(), Drive::new());
    let mut tab = boot(&mut db, &mut drive, T0);
    tab.pool(&mut db, &mut drive);
    tab.online(&mut db, &mut drive, false);
    tab.folder(&mut db, &mut drive, "root", "Ana's");
    let time = close(&mut db, tab);
    // The session of this device belongs to Ben now, although the hint still says Ana.
    drive.user = "ben@example.com";
    drive.online = true;
    let mut tab = boot(&mut db, &mut drive, time);
    tab.settle(&mut db, &mut drive);
    assert!(drive.files.is_empty() && drive.writes.is_empty(), "{:?}", drive.writes);
    let time = close(&mut db, tab);
    drive.user = ANA;
    let mut tab = boot(&mut db, &mut drive, time);
    tab.settle(&mut db, &mut drive);
    assert_eq!(drive.files.len(), 1, "it waited for its account");
}

#[test]
fn two_tabs_send_everything_once() {
    let (mut db, mut drive) = (MemDb::default(), Drive::new());
    let mut a = boot(&mut db, &mut drive, T0);
    a.pool(&mut db, &mut drive);
    let mut b = boot(&mut db, &mut drive, T0 + 5.0);
    a.online(&mut db, &mut drive, false);
    testkit::life(&mut b.app, &mut b.host, life::OFFLINE, 0.0);
    b.run(&mut db, &mut drive);
    let x = a.folder(&mut db, &mut drive, "root", "From A");
    let y = b.folder(&mut db, &mut drive, "root", "From B");
    assert_ne!(x, y, "an id is only given once");
    a.push(&mut db, &mut drive, &x, Op::Star(true));
    a.online(&mut db, &mut drive, true);
    b.online(&mut db, &mut drive, true);
    a.run(&mut db, &mut drive);
    b.run(&mut db, &mut drive);
    assert_eq!(drive.writes.iter().filter(|w| w.starts_with("POST")).count(), 2, "{:?}", drive.writes);
    assert_eq!(drive.files.len(), 2);
    assert_eq!((a.rows(), b.rows()), (0, 0));
}

#[test]
fn an_uploaded_file_keeps_its_bytes_until_drive_has_them() {
    let (mut db, mut drive) = (MemDb::default(), Drive::new());
    let mut tab = boot(&mut db, &mut drive, T0);
    tab.pool(&mut db, &mut drive);
    tab.online(&mut db, &mut drive, false);
    let folder = tab.folder(&mut db, &mut drive, "root", "New");
    upload(&mut tab.app, &mut tab.host, &folder, "scan.pdf", "application/pdf", 1234.0, 77);
    tab.run(&mut db, &mut drive);
    let bytes = |db: &MemDb| format!("{:?}", db.dbs).matches("upload:").count();
    assert_eq!(bytes(&db), 1);
    tab.online(&mut db, &mut drive, true);
    let file = drive.files.values().find(|f| f.name == "scan.pdf").expect("uploaded");
    assert_eq!(file.parent, folder);
    assert_eq!((bytes(&db), tab.rows(), drive.files.len()), (0, 0, 2));
}

#[test]
fn a_change_of_something_drive_lost_is_dropped_with_a_message() {
    let (mut db, mut drive) = (MemDb::default(), Drive::new());
    for (id, folder) in [("f", true), ("d", false)] {
        drive.files.insert(id.into(), File { name: id.into(), parent: "root".into(), folder, ..File::default() });
    }
    let mut tab = boot(&mut db, &mut drive, T0);
    tab.pool(&mut db, &mut drive);
    tab.online(&mut db, &mut drive, false);
    tab.push(&mut db, &mut drive, "d", Op::Parent("f".into()));
    let made = {
        create_folder(&mut tab.app, &mut tab.host, "f", "Mine");
        tab.run(&mut db, &mut drive);
        home::catalog(&tab.app).folder("f", None, &mut |a: &str, b: &str| a.cmp(b)).iter().find(|e| e.name == "Mine").unwrap().id.clone()
    };
    drive.files.remove("f");
    tab.online(&mut db, &mut drive, true);
    assert_eq!(drive.files["d"].parent, "root");
    assert_eq!((drive.files[&made].parent.as_str(), tab.rows()), ("root", 0), "what was made here stays reachable");
    assert!(home::catalog(&tab.app).folder("root", None, &mut |a: &str, b: &str| a.cmp(b)).iter().any(|e| e.id == made));
}

#[test]
fn a_document_of_6_2_that_drive_never_had_is_listed_and_its_move_waits_for_it() {
    let (mut db, mut drive) = (MemDb::default(), Drive::new());
    drive.files.insert("f".into(), File { name: "f".into(), parent: "root".into(), folder: true, ..File::default() });
    let mut tab = boot(&mut db, &mut drive, T0);
    // 6.2 wrote the document and no library entry.
    let mut tx = Tx::new();
    let mut record = DocRecord { account: ANA.into(), name: "Old.pdf".into(), last_opened_at: T0, ..DocRecord::default() };
    record.flags.created = false;
    tx.doc_put("old", &record);
    let req = tab.app.req(Mod::DriveQueue);
    store::tx(&mut tab.app, &mut tab.host, req, tx);
    tab.run(&mut db, &mut drive);
    let time = close(&mut db, tab);
    let mut tab = boot(&mut db, &mut drive, time);
    let e = home::catalog(&tab.app).entry("old").cloned().expect("listed");
    assert!(e.pending && e.name == "Old.pdf", "{e:?} {:?}", drive.writes);
    tab.push(&mut db, &mut drive, "old", Op::Parent("f".into()));
    tab.push(&mut db, &mut drive, "f", Op::Star(true));
    assert_eq!((tab.rows(), drive.files["f"].starred, drive.writes.len()), (1, true, 1), "only what concerns the document waits");
    assert!(tab.app.st.drive_queue.parked && !tab.timers.contains_key(&T_RETRY), "and nothing polls");
    // The export unit creates it.
    drive.files.insert("old".into(), File { name: "Old.pdf".into(), parent: "root".into(), ..File::default() });
    let mut tx = Tx::new();
    tx.doc_patch("old", &[(&["flags", "created"], Value::Bool(true))]);
    store::tx(&mut tab.app, &mut tab.host, req, tx);
    tab.run(&mut db, &mut drive);
    home::doc_changed(&mut tab.app, &mut tab.host, "old", Some(ihn_core::catalog::DocInfo { available: true, ..Default::default() }));
    tab.run(&mut db, &mut drive);
    assert_eq!((drive.files["old"].parent.as_str(), tab.rows()), ("f", 0));
    drive.online = false;
    let time = close(&mut db, tab);
    let tab = boot(&mut db, &mut drive, time);
    let e = home::catalog(&tab.app).entry("old").unwrap();
    assert!(!e.pending && e.parents == Some(vec!["f".to_string()]));
}

#[test]
fn a_folder_goes_to_the_bin_after_what_was_moved_out_of_it() {
    for gone in [true, false] {
        let (mut db, mut drive) = (MemDb::default(), Drive::new());
        for (id, parent, folder) in [("F", "root", true), ("S", "F", true), ("G", "root", true), ("D", "S", false)] {
            drive.files.insert(id.into(), File { name: id.into(), parent: parent.into(), folder, ..File::default() });
        }
        let mut tab = boot(&mut db, &mut drive, T0);
        tab.online(&mut db, &mut drive, false);
        tab.push(&mut db, &mut drive, "D", Op::Parent("root".into()));
        tab.push(&mut db, &mut drive, "F", Op::Bin);
        tab.push(&mut db, &mut drive, "D", Op::Parent("G".into()));
        if gone {
            drive.files.remove("G"); // on another device
        }
        // The move fails for a while: the folder waits with it.
        drive.faults.extend([Some(Fault::Status(503)), Some(Fault::Cut)]);
        tab.online(&mut db, &mut drive, true);
        for _ in 0..2 {
            assert!(!drive.files["F"].trashed, "{:?}", drive.writes);
            tab.retry(&mut db, &mut drive).expect("armed");
        }
        assert_eq!((drive.files["D"].parent.as_str(), drive.files["F"].trashed, tab.rows()), (if gone { "root" } else { "G" }, true, 0), "{:?}", drive.writes);
        assert!(drive.writes.last().unwrap().starts_with("PATCH /F"), "{:?}", drive.writes);
        let shown = home::catalog(&tab.app).entry("D").expect("shown").parents.clone();
        assert_eq!(shown, Some(vec![if gone { "root".to_string() } else { "G".into() }]));
        assert_eq!(tab.app.st.home.notice_text(), gone.then_some("D was moved to My Drive: its folder is not available."));
    }
}

#[test]
fn a_refused_upload_does_not_hold_back_the_rest() {
    let (mut db, mut drive) = (MemDb::default(), Drive::new());
    drive.files.insert("D".into(), File { name: "Big.pdf".into(), parent: "root".into(), ..File::default() });
    let mut tab = boot(&mut db, &mut drive, T0);
    tab.pool(&mut db, &mut drive);
    tab.online(&mut db, &mut drive, false);
    upload(&mut tab.app, &mut tab.host, "root", "scan.pdf", "application/pdf", 1234.0, 77);
    tab.run(&mut db, &mut drive);
    assert_eq!(tab.app.st.home.notice_text(), Some("Saved on this device: scan.pdf"));
    tab.push(&mut db, &mut drive, "D", Op::Bin);
    drive.faults.extend([Some(Fault::Status(403)), None, Some(Fault::Status(400))]);
    tab.online(&mut db, &mut drive, true);
    assert!(drive.files["D"].trashed, "{:?}", drive.writes);
    assert_eq!((drive.writes.len(), tab.rows()), (2, 1));
    let id = tab.id("scan.pdf");
    assert!(failing(&tab.app, &id) && !failing(&tab.app, "D"));
    // It is tried again on its own, later each time; other changes do not send it.
    tab.push(&mut db, &mut drive, "D", Op::Star(true));
    assert_eq!(drive.writes.len(), 3);
    drive.faults.clear();
    drive.faults.push_back(Some(Fault::Status(400)));
    for (wait, writes) in [(60_001.0, 4), (120_001.0, 6)] {
        assert_eq!(tab.timers.remove(&T_REFUSED), Some(wait));
        tab.host.advance(wait);
        testkit::timer(&mut tab.app, &mut tab.host, T_REFUSED);
        tab.run(&mut db, &mut drive);
        assert_eq!(drive.writes.len(), writes, "{:?}", drive.writes);
    }
    assert!(drive.files.values().any(|f| f.name == "scan.pdf") && tab.rows() == 0);
}

#[test]
fn iso_dates() {
    assert_eq!(iso(0.0), "1970-01-01T00:00:00.000Z");
    assert_eq!(iso(951_782_400_000.0), "2000-02-29T00:00:00.000Z");
    assert_eq!(iso(1_798_761_599_999.0), "2026-12-31T23:59:59.999Z");
}
