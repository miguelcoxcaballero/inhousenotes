//! Ways to lose a line or to say too early that all is saved: a start over a newer file in Drive, damaged and lost
//! records of this device, the retention, files with a password. Web tests: tests/v6/e2e 17-sync-audit, 17-open-pdf,
//! 12-open-v5, 03b-home-actions, 09b-offline-organise (docs/native/FLOWS.md).
#![cfg(all(feature = "ui", feature = "testapi"))]

mod driver;

use driver::live::*;
use driver::user::*;
use driver::*;
use serde_json::{json, Value};

const DOC: &str = "scene-template";
const REFUSE: &str = "mock.inject({ when: r => /^\\/upload\\/drive\\/v3\\/files/.test(r.url.pathname), times: Infinity, status: 503, reason: 'backendError' })";
fn green(p: &mut Phone) -> bool { p.is("#save-indicator.saved") }
fn stored(p: &mut Phone) { p.until("on the disk", |p| p.state("doc.session")["uncommitted"] == 0) }
/// What Drive's PDF alone has, for a device that never saw the document: lines, missing images, images.
fn in_drive(net: &Net, id: &str) -> [Value; 3] {
    net.eval(&format!("mock.copies = (mock.copies || 0) + 1; mock.drive.addFile({{ id: 'copy-' + mock.copies, name: 'copy.pdf', owner: lib.ANA, data: mock.drive.content('{id}') }})"));
    let copy = format!("copy-{}", net.eval("return mock.copies"));
    let c = Dir::new("alone");
    let mut q = Phone::link(net, &c, ANA, &copy);
    q.run(500);
    let s = q.state("doc.session");
    [s["live"].clone(), s["imagesMissing"].clone(), json!(q.cmd("editor.images.list", json!([])).as_array().map_or(0, |l| l.len()))]
}

#[test]
fn lines_written_offline_over_a_newer_pdf_are_not_called_saved() {
    let (net, a, b) = (Net::with(""), Dir::new("mine"), Dir::new("theirs"));
    let mut p = Phone::scene(&net, &a, "template");
    p.ink(200.0);
    p.until("green", green);
    p.online(&net, false);
    p.ink(300.0);
    p.ink(400.0);
    stored(&mut p);
    let mine = p.live();
    drop(p);
    net.eval("mock.offline = false");
    let mut q = Phone::link(&net, &b, ANA, DOC);
    q.edit_mode();
    q.ink(450.0);
    let before = net.revisions(DOC);
    q.leave();
    q.until("a newer PDF", |_| net.revisions(DOC) > before);
    drop(q);
    net.eval(REFUSE);
    let mut p = Phone::link(&net, &a, ANA, DOC);
    p.until("everything", |p| p.live() == mine + 1);
    for _ in 0..40 {
        assert!(!green(&mut p), "green although the lines are not in Drive");
        p.run(100);
    }
    net.eval("mock.clearInjections()");
    // As a user does who sees that it failed.
    p.click(".mode-toggle-status");
    p.has(".save-debug-backdrop.visible");
    // "Save now" is there while nothing goes up by itself.
    let at = std::time::Instant::now();
    while !green(&mut p) && at.elapsed().as_secs() < 100 {
        if p.visible(".save-debug-action") {
            let [x, y, w, h] = p.e.rect(".save-debug-action").unwrap();
            p.tap_at((x + w / 2.0, y + h / 2.0));
        }
        p.run(500);
    }
    p.click(".save-debug-close");
    p.until("green", green);
    assert_eq!(in_drive(&net, DOC)[0], mine + 1);
}

fn damaged(cut: bool) {
    let (net, a) = (Net::with(""), Dir::new("chunk"));
    let mut p = Phone::scene(&net, &a, "template");
    for y in [200.0, 260.0, 320.0] {
        p.ink(y);
    }
    p.until("green", green);
    p.cmd("doc.session.compact", json!([]));
    p.run(500);
    p.online(&net, false);
    // Only the journal has this one.
    p.ink(420.0);
    stored(&mut p);
    let all = p.live();
    drop(p);
    assert!(records(&a, "ops", |_, v| Some(v)) == 0);
    let hit = records(&a, "chunks", move |k, v| {
        let page = k.items()[1].as_f64() != Some(0.0);
        if !page {
            Some(v)
        } else if cut {
            Some(Value0::Bytes(vec![1, 2, 3]).encode())
        } else {
            None
        }
    });
    assert!(hit > 0, "there were no pages in the local copy");
    net.eval("mock.offline = false");
    let mut p = Phone::link(&net, &a, ANA, DOC);
    p.until("every line", |p| p.live() == all);
    p.until("green", green);
    assert_eq!(in_drive(&net, DOC)[0], all);
    drop(p);
    // The repaired copy is whole without a connection.
    net.eval("mock.offline = true");
    let mut p = Phone::start_with(&net, &a, ihn_native::engine::Options { url: format!("https://inhousenotes.com/?drive={DOC}"), ..landscape() }, "");
    p.opened(DOC);
    p.until("every line", |p| p.live() == all);
}
#[test]
fn a_page_that_is_cut_on_this_device_costs_no_line() { damaged(true) }
#[test]
fn a_page_that_is_missing_on_this_device_costs_no_line() { damaged(false) }

#[test]
fn an_image_lost_on_this_device_does_not_hold_the_lines_back() {
    let (net, a) = (Net::with(""), Dir::new("lost"));
    net.eval(REFUSE);
    let mut p = Phone::scene(&net, &a, "template");
    let red = net.bytes("lib.png(200, 100, [255, 0, 0])");
    let here = p.at(0, 300.0, 300.0);
    p.deliver(0, here, &[("red.png", "image/png", &red)]);
    p.until("pasted", |p| p.state("editor.images")["added"] == 1);
    p.click(r#"#toolbar .tool-btn[data-tool="pen"]"#);
    p.ink(200.0);
    stored(&mut p);
    let live = p.live();
    p.run(500);
    drop(p);
    let hit = records(&a, "assets", |_, v| if String::from_utf8_lossy(&v).contains("image/png") { None } else { Some(v) });
    assert_eq!(hit, 1);
    let mut p = Phone::link(&net, &a, ANA, DOC);
    let s = p.state("doc.session");
    assert_eq!((&s["live"], &s["imagesMissing"]), (&json!(live), &json!(1)));
    net.eval("mock.clearInjections()");
    p.click(".mode-toggle-status");
    p.has(".save-debug-backdrop.visible");
    p.click(".save-debug-action");
    p.until("it says what is missing", |p| p.state("doc.save_state")["title"] == "Waiting for an image");
    assert!(!green(&mut p));
    assert_eq!(in_drive(&net, DOC)[0], live);
}

#[test]
fn what_was_opened_long_ago_goes_but_nothing_that_is_not_in_drive() {
    let (net, a) = (Net::library(), Dir::new("retention"));
    let mut p = Phone::tablet(&net, &a);
    // One document whose PDF is current, and one with a line that Drive does not have.
    for (id, sent) in [("lib-doc-journal", true), ("lib-doc-ideas", false)] {
        p.click(&card("#drive-recents", id));
        p.opened(id);
        p.edit_mode();
        p.ink(200.0);
        p.until("green", green);
        if !sent {
            p.online(&net, false);
            p.ink(300.0);
            stored(&mut p);
        }
        p.leave();
    }
    drop(p);
    let old = |k: &Value0, v: Vec<u8>| {
        let mut r = Value0::decode(&v).unwrap();
        assert!(k.as_str().is_some());
        r.set("lastOpenedAt", Value0::Num(1.0));
        Some(r.encode())
    };
    assert_eq!(records(&a, "docs", old), 2);
    let mut p = Phone::start_with(&net, &a, landscape(), "");
    p.until("Home", |p| p.items("#drive-recents").len() == 5);
    p.click("#btn-drive-profile");
    p.click("#drive-profile-menu [data-offline-settings]");
    p.sees("dialog#offline-settings");
    p.click("dialog#offline-settings button[value=save]");
    p.gone("dialog#offline-settings");
    p.run(500);
    drop(p);
    let left = std::sync::Arc::new(std::sync::Mutex::new([vec![], vec![], vec![]]));
    for (i, store) in ["docs", "ops", "chunks"].into_iter().enumerate() {
        let l = left.clone();
        records(&a, store, move |k, v| {
            let id = k.as_str().or_else(|| k.items().first()?.as_str()).unwrap().to_string();
            let mut l = l.lock().unwrap();
            if !l[i].contains(&id) {
                l[i].push(id);
            }
            Some(v)
        });
    }
    let left = left.lock().unwrap().clone();
    assert!(left.iter().all(|l| !l.contains(&"lib-doc-journal".to_string())), "{left:?}");
    assert!(left[0] == ["lib-doc-ideas"] && left[1] == ["lib-doc-ideas"], "{left:?}");
    // And its line reaches Drive.
    net.eval("mock.offline = false");
    let mut p = Phone::link(&net, &a, ANA, "lib-doc-ideas");
    assert_eq!(p.live(), 2);
    p.until("green", green);
}

#[test]
fn previews_seen_once_are_there_without_a_connection() {
    let (net, a) = (Net::library(), Dir::new("previews"));
    let mut p = Phone::tablet(&net, &a);
    let loaded = |p: &mut Phone| {
        let mut l: Vec<String> = p.items("#drive-recents").into_iter().filter(|id| p.is(&format!("{} .drive-card-preview.is-loaded img", card("#drive-recents", id)))).collect();
        l.sort();
        l
    };
    p.until("all previews", |p| loaded(p).len() == 5);
    let before = loaded(&mut p);
    p.run(500);
    drop(p);
    net.eval("mock.offline = true");
    let mut p = Phone::start_with(&net, &a, landscape(), "");
    p.until("the same previews", |p| loaded(p) == before);
}

/// AES files as `qpdf` writes them (tests/v6/e2e/17-open-pdf.spec.mjs): without a password for the reader, and with one.
#[test]
fn encrypted_and_damaged_files_open_or_say_why() {
    let (net, a) = (Net::with(""), Dir::new("cipher"));
    net.eval("const text = (await import('node:fs')).readFileSync(new URL('../../../../../tests/v6/e2e/17-open-pdf.spec.mjs', 'file://' + process.argv[1].replace(/[^/]*$/, 'driver/')), 'utf8');
        const pdf = name => Buffer.from(new RegExp(`const ${name} = '([^']+)'`).exec(text)[1], 'base64'), plain = lib.blankPdf();
        const add = (id, data) => mock.drive.addFile({ id, name: id + '.pdf', owner: lib.ANA, data, modifiedTime: '2026-10-29T09:00:00.000Z' });
        lib.addAccounts(mock); add('password', pdf('PASSWORD')); add('cipher', pdf('OPEN_CIPHER')); add('blank', plain);
        add('wrong-xref', Buffer.from(plain.toString('latin1').replace(/startxref\\n\\d+/, 'startxref\\n7'), 'latin1'))");
    let mut p = Phone::tablet(&net, &a);
    for id in ["cipher", "blank", "wrong-xref"] {
        p.click(&card("#drive-recents", id));
        p.opened(id);
        assert_eq!((p.count(".page-wrapper"), p.state("doc.session")["missing"].clone()), (1, json!(0)), "{id}");
        p.leave();
    }
    p.click(&card("#drive-recents", "password"));
    p.until("it gives up", |p| p.state("doc.open")["log"].as_array().unwrap().iter().any(|l| l[0] == "password" && l[1] == false));
    p.sees("#drive-home");
    p.reads("#drive-status", "Could not open this document. Try again.");
}
