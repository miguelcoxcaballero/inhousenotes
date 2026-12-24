//! The version history on the real app (tests/driver/): captures while writing, the panel, restore, a second device.
//! Web tests: tests/v6/e2e 16-timeline (docs/native/FLOWS.md).
#![cfg(all(feature = "ui", feature = "testapi"))]

mod driver;

use driver::user::*;
use driver::*;
use ihn_app::abi::ev;
use serde_json::{json, Value};

fn entries(p: &mut Phone) -> Vec<Value> { p.state("doc.versions")["entries"].as_array().unwrap().clone() }
fn capture(p: &mut Phone, args: Value) -> Value { p.cmd("doc.versions.capture", args) }
fn timeline(p: &mut Phone) {
    if !p.is("#pages-panel.visible") {
        p.click("#btn-edit-pages");
        p.has("#pages-panel.visible");
    }
    p.click("#btn-open-timeline");
    p.has("#timeline-panel.visible");
    p.until("loaded", |p| p.state("panels.timeline")["loading"] == false);
}
fn entry(id: &Value) -> String { format!(r#".timeline-entry[data-version-id="{}"]"#, id.as_str().unwrap()) }
fn strokes(p: &mut Phone) -> usize { p.cmd("doc.v5open.doc", json!([]))["pages"].as_array().unwrap().iter().map(|g| g["strokes"].as_array().unwrap().len()).sum() }

#[test]
fn versions_come_by_themselves_and_join_within_five_minutes() {
    let (net, a) = (Net::with(""), Dir::new("versions"));
    let mut p = Phone::scene(&net, &a, "template");
    let n = entries(&mut p).len();
    assert_eq!(n, 1);
    p.ink(200.0);
    p.until("the first version", |p| entries(p).len() == n + 1);
    let first = entries(&mut p).last().unwrap().clone();
    assert_eq!([&first["kind"], &first["summary"], &first["email"], &first["stored"]], [&json!("autosave"), &json!("+1 stroke"), &json!(ANA), &json!(true)]);
    let ts = first["ts"].as_f64().unwrap();
    p.ink(300.0);
    p.run(600);
    assert_eq!(entries(&mut p).len(), n + 1);
    assert_eq!(p.state("doc.versions")["dirty"], true);
    assert_eq!(capture(&mut p, json!({ "ts": ts + 60_000.0 }))["id"], first["id"]);
    assert_eq!(entries(&mut p).len(), n + 1);
    p.ink(400.0);
    p.run(400);
    let id = capture(&mut p, json!({ "ts": ts + 7.0 * 60_000.0 }))["id"].clone();
    let l = entries(&mut p);
    assert_eq!((l.len(), &l[n + 1]["id"], &l[n + 1]["delta"]), (n + 2, &id, &json!(true)));
    assert!(capture(&mut p, json!({}))["id"].is_null(), "nothing changed");
    // A milestone always is one, and ends the five minutes.
    assert!(!capture(&mut p, json!({ "ts": ts + 9.0 * 60_000.0, "milestone": true, "kind": "manual", "summary": "Checkpoint" }))["id"].is_null());
    // The app goes away: what is not in a version becomes one.
    p.ink(450.0);
    p.run(300);
    assert_eq!(p.state("doc.versions")["dirty"], true);
    p.e.lifecycle(1, 1.0, 0.0, 0.0, "");
    p.e.lifecycle(2, 0.0, 0.0, 0.0, "");
    p.until("a last version", |p| entries(p).len() == n + 4);
}

#[test]
fn an_old_version_is_shown_with_its_changes_and_restored() {
    let (net, a) = (Net::with(""), Dir::new("restore"));
    let mut p = Phone::scene(&net, &a, "versions-30");
    p.until("the history of the old app", |p| entries(p).len() == 31);
    let list = entries(&mut p);
    timeline(&mut p);
    p.until("all entries", |p| p.count(".timeline-entry") == 32);
    p.has(".timeline-entry:last-child.is-original, .timeline-entry.is-original");
    p.has(".timeline-entry.is-current.is-selected");
    p.reads(".timeline-entry.is-current .timeline-entry-current-tag", "Current");
    p.reads(".timeline-group-count", "31 edits");
    p.has("#btn-revert-to-version[disabled]");
    p.until("the preview", |p| p.count(".timeline-preview-page") == 1);
    let target = entry(&list[10]["id"]);
    p.click(&target);
    p.has(&format!("{target}.is-selected"));
    p.has("#btn-revert-to-version:not([disabled])");
    let r = p.e.rect("#timeline-preview-wrap").unwrap();
    let middle = (r[0] + r[2] / 2.0, r[1] + r[3] / 2.0);
    p.wheel(middle, 0.0, -100.0, ev::CTRL);
    p.until("zoomed", |p| p.state("panels.timeline")["zoom"].as_f64() > Some(2.0));
    // Restore.
    p.click("#btn-revert-to-version");
    p.reads("#confirm-slider-title", "Restore this version?");
    slide(&mut p, "#confirm-slider-handle", "#confirm-slider");
    p.has("#timeline-panel:not(.visible)");
    p.until("it says so", |p| p.attr("#save-indicator", "aria-label") == "Document restored.");
    let after = entries(&mut p);
    let kinds: Vec<_> = after[31..].iter().map(|e| e["kind"].clone()).collect();
    assert_eq!(kinds, ["pre-restore", "restore"]);
    assert_eq!(strokes(&mut p), 11);
    // The first state of the document.
    timeline(&mut p);
    p.reads(".timeline-entry.is-current .timeline-entry-milestone-tag", "Restored");
    p.until("the list", |p| p.count(".timeline-entry") > 32);
    p.click(".timeline-entry.is-original");
    p.click("#btn-revert-to-version");
    p.reads("#confirm-slider-title", "Revert to the original document?");
    slide(&mut p, "#confirm-slider-handle", "#confirm-slider");
    p.has("#timeline-panel:not(.visible)");
    p.until("empty", |p| strokes(p) == 0);
    assert_eq!(entries(&mut p).last().unwrap()["kind"], "revert-original");
    p.saved();
}

#[test]
fn another_device_has_the_same_versions() {
    let (net, a, b) = (Net::with(""), Dir::new("one"), Dir::new("two"));
    let mut p = Phone::scene(&net, &a, "template");
    p.ink(200.0);
    p.until("a version", |p| entries(p).len() == 2);
    p.saved();
    let key = |l: Vec<Value>| l.iter().map(|e| json!([e["id"], e["ts"], e["summary"], e["email"]])).collect::<Vec<_>>();
    let mine = key(entries(&mut p));
    let mut q = Phone::link(&net, &b, ANA, "scene-template");
    q.with(&mut p, "the same versions", |q, _| key(entries(q)) == mine);
    timeline(&mut q);
    q.has(&format!("{}.is-current", entry(&mine[1][0])));
}

#[test]
fn a_version_waits_for_a_pause_and_long_histories_are_read_once() {
    let (net, a) = (Net::with(""), Dir::new("pause"));
    let mut p = Phone::scene(&net, &a, "versions-30");
    p.until("the history", |p| entries(p).len() == 31);
    let scans = p.state("doc.versions")["scans"].as_u64().unwrap();
    for i in 0..4 {
        p.ink(200.0 + 60.0 * i as f64);
        p.until("on the disk", |p| p.state("doc.session")["uncommitted"] == 0);
        let v = p.state("doc.versions");
        assert_eq!((&v["dirty"], &v["captures"], &v["scans"]), (&json!(true), &json!(0), &json!(scans)));
    }
    p.until("one version", |p| p.state("doc.versions")["captures"] == 1);
    assert_eq!(p.state("doc.versions")["scans"], scans + 1);
    assert_eq!(entries(&mut p).last().unwrap()["summary"], "+4 strokes");
}

#[test]
fn a_dense_document_keeps_its_history_and_a_milestone_starts_a_new_one() {
    let (net, a) = (Net::with(""), Dir::new("dense"));
    let mut p = Phone::scene(&net, &a, "dense-page");
    p.until("drawn", |p| p.state("editor.pages")["rows"][0]["drawn"] == true);
    // A new line while the version is being made, and the app goes away in the middle of the next.
    p.ink(200.0);
    p.run(1550);
    p.ink(300.0);
    p.until("one version", |p| p.state("doc.versions")["captures"].as_u64() >= Some(1) && p.state("doc.versions")["dirty"] == false);
    let last = entries(&mut p).last().unwrap().clone();
    assert_eq!([&last["stored"], &last["cached"]], [&json!(true), &json!(true)]);
    p.ink(400.0);
    p.run(2000);
    capture(&mut p, json!({ "kind": "manual", "milestone": true, "summary": "Checkpoint" }));
    let n = p.state("doc.versions")["captures"].as_u64().unwrap();
    p.ink(450.0);
    p.until("its own version", |p| p.state("doc.versions")["captures"].as_u64() == Some(n + 1));
    assert_eq!(entries(&mut p).last().unwrap()["summary"], "+1 stroke");
    p.saved();
}

/// A new line, or the app going away, at any moment while the version of a long document is being made.
#[test]
fn a_version_interrupted_at_any_moment_has_each_line_once() {
    let (net, a) = (Net::with(""), Dir::new("moment"));
    let mut p = Phone::scene(&net, &a, "dense-page");
    p.until("drawn", |p| p.state("editor.pages")["rows"][0]["drawn"] == true);
    let base = strokes(&mut p);
    let mut lines = 0;
    for (i, wait) in [1400, 1480, 1500, 1510, 1520, 1530, 1540, 1550, 1560, 1600, 1700].into_iter().enumerate() {
        let hide = i % 3 == 2;
        let before = p.state("doc.versions")["captures"].as_u64().unwrap();
        // Each round begins an entry of its own.
        p.ink(150.0 + 16.0 * i as f64);
        p.run(wait);
        if hide {
            p.e.lifecycle(2, 0.0, 0.0, 0.0, "");
            assert!(p.state("doc.versions")["captures"].as_u64() > Some(before), "it goes away without a version");
        } else {
            let made = p.state("doc.versions")["captures"].as_u64() > Some(before);
            p.ink(158.0 + 16.0 * i as f64);
            // It was ready before this line: the next one waits for a minute, or until the app goes away.
            if made {
                p.e.lifecycle(2, 0.0, 0.0, 0.0, "");
            }
        }
        lines += if hide { 1 } else { 2 };
        p.until("a version of all", |p| {
            let v = p.state("doc.versions");
            v["dirty"] == false && v["captures"].as_u64() > Some(before)
        });
        let last = entries(&mut p).last().unwrap().clone();
        assert_eq!([&last["stored"], &last["cached"]], [&json!(true), &json!(true)]);
        assert_eq!(strokes(&mut p), base + lines);
        capture(&mut p, json!({ "kind": "manual", "milestone": true, "summary": format!("Round {i}") }));
    }
}

/// Hours of writing: the versions of one five-minute window become one, and the next one is stored as a difference.
#[test]
fn a_long_session_stores_differences() {
    let (net, a) = (Net::with(""), Dir::new("hours"));
    let mut p = Phone::scene(&net, &a, "dense-page");
    p.until("drawn", |p| p.state("editor.pages")["rows"][0]["drawn"] == true);
    let base = net.eval("return Date.now()").as_f64().unwrap() - 600_000.0;
    for i in 0..4 {
        p.ink(200.0 + 30.0 * i as f64);
        capture(&mut p, json!({ "ts": base + i as f64 * 45_000.0 }));
    }
    assert_eq!(p.state("doc.versions")["captures"], 4);
    let old = entries(&mut p).len();
    p.ink(420.0);
    p.until("its version", |p| p.state("doc.versions")["captures"] == 5);
    let all = entries(&mut p);
    let last = all.last().unwrap();
    assert_eq!((all.len(), &last["stored"], &last["cached"], &last["delta"], &last["summary"]), (old + 1, &json!(true), &json!(true), &json!(true), &json!("+1 stroke")));
}

/// The thread that compares a long document with its last version does not answer. The version is made once all the same
/// and has every line.
fn hanging(name: &str, lines: u32, meanwhile: impl FnOnce(&mut Phone, &dyn Fn(&Phone), u64)) {
    let (net, a) = (Net::with(""), Dir::new(name));
    let mut p = Phone::scene(&net, &a, "dense-page");
    p.until("drawn", |p| p.state("editor.pages")["rows"][0]["drawn"] == true);
    // A version as always, which starts the thread, and an entry of its own for the next one.
    p.ink(160.0);
    p.until("a version", |p| p.state("doc.versions")["captures"] == 1);
    capture(&mut p, json!({ "kind": "manual", "milestone": true, "summary": "Before" }));
    p.run(300);
    p.ink(200.0);
    // The thread takes the page as it was written to the disk: that is done after 1.2 s, or later in a debug build.
    p.cmd("doc.session.compact", Value::Null);
    p.run(100);
    // A page of paper for the PDF, which waits for the device, and the thread with it.
    *p.device.paper.lock().unwrap() = Some(vec![]);
    p.cmd("shell.fx", json!({ "op": 0x71, "fields": [["u", 0], ["x", "\u{1}\u{9}\u{7f}\u{7f}\u{7f}\u{7f}\u{1}\0\0\0a\0\0\0d\0\0\0"]] }));
    p.until("the thread hangs", |p| p.device.paper.lock().unwrap().as_ref().is_some_and(|l| !l.is_empty()));
    p.run(2000);
    let v = p.state("doc.versions");
    assert_eq!((&v["dirty"], &v["captures"]), (&json!(true), &json!(2)), "a version without the thread");
    let free = |p: &Phone| {
        for req in p.device.paper.lock().unwrap().take().unwrap_or_default() {
            p.device.answer(req, 0, include_bytes!("white.jpg").to_vec());
        }
    };
    meanwhile(&mut p, &free, 3);
    p.until("its version", |p| p.state("doc.versions")["captures"] == 3);
    free(&p);
    p.run(500);
    let v = p.state("doc.versions");
    let last = entries(&mut p).last().unwrap().clone();
    assert_eq!((&v["dirty"], &v["captures"]), (&json!(false), &json!(3)));
    assert_eq!([&last["stored"], &last["cached"], &last["summary"]], [&json!(true), &json!(true), &json!(if lines == 1 { "+1 stroke".into() } else { format!("+{lines} strokes") })]);
}

#[test]
fn a_new_line_while_the_thread_of_the_versions_answers_late() {
    hanging("late", 2, |p, free, _| {
        p.ink(240.0);
        free(p);
    });
}

#[test]
fn the_app_goes_away_while_the_thread_of_the_versions_hangs() {
    hanging("away", 1, |p, _, n| {
        p.e.lifecycle(2, 0.0, 0.0, 0.0, "");
        assert_eq!(p.state("doc.versions")["captures"], n);
    });
}

#[test]
fn the_thread_of_the_versions_never_answers() { hanging("never", 1, |_, _, _| {}) }

#[test]
fn a_new_line_while_the_thread_of_the_versions_hangs_for_good() { hanging("good", 2, |p, _, _| p.ink(240.0)) }
