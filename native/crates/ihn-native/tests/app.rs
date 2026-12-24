//! The engine with the real app and UI (tests/driver/).
//!
//! `cargo test -p ihn-native --features ui,testapi --test app`

mod driver;

use driver::*;
use ihn_app::abi::mode;
use ihn_native::engine::{Engine, Options};
use serde_json::json;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[test]
fn a_document_goes_from_one_device_to_another_and_back() {
    let (net, a, b) = (Net::new(), Dir::new("a"), Dir::new("b"));
    let (mut p, id) = document(&net, &a);
    assert!(net.revisions(&id) >= 1);
    let want = p.state("doc.session")["snapshot"].clone();
    // A device that has nothing.
    let mut q = Phone::signed_in(&net, &b);
    q.until("the preview on the card", |q| q.files > 0);
    q.open(&id);
    q.until("the same content", |q| q.state("doc.session")["snapshot"] == want);
    q.stroke();
    p.with(&mut q, "the stroke of the other device", |p, _| p.live() == 4);
    p.stroke();
    p.with(&mut q, "the stroke of the first device", |_, q| q.live() == 5);
    p.with(&mut q, "both saved", |p, q| p.is_saved() && q.is_saved());
    // A new process: everything is there at once.
    let want = p.state("doc.session")["snapshot"].clone();
    drop((p, q));
    let mut p = Phone::signed_in(&net, &a);
    p.open(&id);
    assert_eq!(p.state("doc.session")["snapshot"], want);
}

/// The largest chunk of `doc` in the database.
fn chunk(dir: &Dir, doc: &str) -> Option<Vec<u8>> {
    let c = rusqlite::Connection::open(dir.0.join("files/ihn/store.db")).unwrap();
    let store: i64 = c.query_row("SELECT s.id FROM stores s JOIN dbs d ON d.id = s.db WHERE d.name = 'inhouse-notes-v6' AND s.name = 'chunks'", [], |r| r.get(0)).ok()?;
    // The key encoding adds one to the characters of a text.
    let key: Vec<u8> = doc.bytes().map(|b| b + 1).collect();
    c.query_row(&format!("SELECT v FROM s{store} WHERE instr(k, ?1) ORDER BY length(v) DESC LIMIT 1"), [key], |r| r.get(0)).ok()
}

/// Damages the page of the database that holds that chunk; the next start salvages. Of the journal only the last
/// entry is left, as when the others are some days old: compaction removes those.
fn damage(dir: &Dir, doc: &str) {
    let file = dir.0.join("files/ihn/store.db");
    let row = chunk(dir, doc).unwrap();
    let c = rusqlite::Connection::open(&file).unwrap();
    let ops: i64 = c.query_row("SELECT id FROM stores WHERE name = 'ops'", [], |r| r.get(0)).unwrap();
    assert!(c.execute(&format!("DELETE FROM s{ops} WHERE rowid < (SELECT max(rowid) FROM s{ops})"), []).unwrap() > 0);
    c.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(())).unwrap();
    drop(c);
    let mut bytes = std::fs::read(&file).unwrap();
    let part = &row[..row.len().min(200)];
    let at = bytes.windows(part.len()).position(|w| w == part).unwrap() / 4096 * 4096;
    bytes[at..at + 100].fill(0x5a);
    std::fs::write(&file, bytes).unwrap();
    std::fs::write(dir.0.join("files/ihn/store.db.damaged"), b"").unwrap();
}

/// REVIEW-native.md C1.
#[test]
fn a_salvaged_document_takes_the_file_in_drive_before_it_writes_one() {
    let (net, a, b) = (Net::new(), Dir::new("a"), Dir::new("b"));
    let (mut p, id) = document(&net, &a);
    p.cmd("doc.session.compact", json!([]));
    // A stroke that only this device has.
    net.eval("mock.offline = true");
    p.stroke();
    assert_eq!(p.live(), 4);
    drop(p);
    damage(&a, &id);
    net.eval("mock.offline = false");
    net.content_calls(&id);
    let before = net.revisions(&id);

    let mut p = Phone::signed_in(&net, &a);
    let log = p.device.log.lock().unwrap().join("\n");
    assert!(log.contains("has been rebuilt") && log.contains(&id), "{log}");
    p.open(&id);
    p.until("merged", |p| p.live() == 4);
    // The rebuilt store is a new installation. For the 90 s of `export::TAKEOVER_MS` the old one may still count as the
    // device that writes the PDF.
    let end = Instant::now() + Duration::from_secs(100);
    while !p.is_saved() && Instant::now() < end {
        p.turn();
    }
    p.saved();
    p.until("exported", |_| net.revisions(&id) > before);
    let calls = net.content_calls(&id);
    assert!(calls[0].starts_with("GET"), "the first thing is the download: {calls:?}");
    assert!(calls.iter().any(|c| c.contains("/upload/")), "{calls:?}");
    drop(p);
    // And Drive has everything.
    let mut q = Phone::signed_in(&net, &b);
    q.open(&id);
    q.until("four strokes from Drive", |q| q.live() == 4);
}

/// Another program replaced the picture in the PDF, under its name. The revision before still has it.
#[test]
fn a_picture_damaged_in_drive_is_taken_from_the_revision_before() {
    let (net, a) = (Net::new(), Dir::new("a"));
    let mut p = Phone::signed_in(&net, &a);
    let snapshot = p.cmd("doc.session.fixture", json!([]));
    net.eval(&format!("lib.container(mock, {snapshot}); lib.impostor(mock); return 1"));
    assert_eq!(net.eval("return lib.picture(mock)"), false);
    p.open("v6-doc");
    p.until("the picture", |p| p.state("doc.session")["missing"] == 0);
    p.stroke();
    p.saved();
    assert_eq!(net.eval("return lib.picture(mock)"), true, "the published PDF");
}

/// An engine with nothing to do sleeps (REVIEW-native.md C4).
#[test]
fn a_tap_costs_a_few_frames() {
    let (net, a) = (Net::new(), Dir::new("a"));
    let mut p = Phone::new(&net, &a);
    let run = |p: &mut Phone, ms: u64| {
        let (pumps, frames, end) = (p.pumps, p.frames, Instant::now() + Duration::from_millis(ms));
        while Instant::now() < end {
            p.turn();
        }
        (p.pumps - pumps, p.frames - frames)
    };
    run(&mut p, 2000);
    let idle = run(&mut p, 1000);
    assert!(idle.0 <= 5 && idle.1 <= 5, "idle: {idle:?} pumps and frames in a second");
    p.touch(1, 5.0, 5.0);
    p.touch(3, 5.0, 5.0);
    let after = run(&mut p, 2000);
    assert!(after.0 <= 20 && after.1 <= 130, "after a tap: {after:?} pumps and frames in two seconds");
}

/// Emulator run 51483119422: the main thread stood still for longer than the app waits for its database.
#[test]
fn a_slow_start_keeps_the_store() {
    let (net, a) = (Net::new(), Dir::new("a"));
    let (p, id) = document(&net, &a);
    // A background engine uses the store while the window is away and comes back.
    let headless = Options { flags: mode::APP | mode::HEADLESS | mode::ONLINE, url: "https://inhousenotes.com/".into(), ..Default::default() };
    let device = Arc::new(Device { port: net.port, secrets: Mutex::new(p.device.secrets.lock().unwrap().clone()), ..Default::default() });
    let mut worker = Engine::create(headless, &a.0.join("files"), &a.0.join("cache"), Arc::new(Shim(device.clone()))).unwrap();
    *device.remote.lock().unwrap() = Some(worker.remote());
    worker.frame(-1.0);
    drop(p);
    let mut p = Phone::start(&net, &a);
    let end = Instant::now() + Duration::from_secs(13);
    while Instant::now() < end {
        // Every turn of the main thread takes longer than any timeout of the store.
        p.turn();
        std::thread::sleep(Duration::from_millis(5500));
        worker.frame(-1.0);
    }
    p.home();
    p.open(&id);
    let s = p.state("doc.session");
    assert_eq!((&s["persistent"], &s["live"]), (&json!(true), &json!(3)), "{s}");
    p.stroke();
    let log = p.device.log.lock().unwrap().join("\n");
    assert!(!log.contains("degraded"), "{log}");
}
