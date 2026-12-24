//! Saving and the way to Drive on the real app (tests/driver/): the green point, conflicts, a lost folder, the PDF for
//! the user, two devices, two accounts. Web tests: tests/v6/e2e 08*, 10, 11 (docs/native/FLOWS.md).
#![cfg(all(feature = "ui", feature = "testapi"))]

mod driver;

use driver::user::*;
use driver::*;
use ihn_native::platform::op;
use serde_json::{json, Value};

const DOC: &str = "scene-inline-images";
const PUT: &str = "method: 'PATCH', path: '/upload/drive/v3/files/scene-inline-images', query: /uploadType=multipart/";
fn green(p: &mut Phone) -> bool { p.is("#save-indicator.saved") }
fn snapshot(p: &mut Phone) -> Value { p.state("doc.session")["snapshot"].clone() }
/// A device that never saw the document and gets nothing but the PDF has all of it.
#[track_caller]
fn pdf_is_whole(net: &Net, id: &str, want: &Value) {
    net.eval(&format!("mock.inject({{ times: Infinity, when: r => r.method === 'GET' && r.url.searchParams.get('alt') === 'media' && !r.url.pathname.includes('{id}'), status: 404 }})"));
    let c = Dir::new("reader");
    let mut q = Phone::link(net, &c, ANA, id);
    q.until("the PDF alone has everything", |q| snapshot(q) == *want);
    net.eval("mock.clearInjections()");
}
fn copies(net: &Net) -> u64 { net.eval("return [...mock.drive.files.values()].filter(f => f.name === 'inline-images (recovered Drive version).pdf').length").as_u64().unwrap() }
/// Another program replaces the file with a plain PDF.
const FOREIGN: &str = "mock.drive.handle({ method: 'PATCH', url: 'https://www.googleapis.com/upload/drive/v3/files/scene-inline-images?uploadType=media', headers: { authorization: `Bearer ${mock.drive.accounts.get(lib.ANA).token}`, 'content-type': 'application/pdf' }, body: DATA })";

#[test]
fn green_means_that_strokes_and_pdf_are_in_drive() {
    let (net, a) = (Net::with(""), Dir::new("green"));
    let mut p = Phone::scene(&net, &a, "inline-images");
    net.eval(&format!("mock.first = mock.inject({{ {PUT}, hold: true }})"));
    p.ink(200.0);
    p.click(".mode-toggle-status");
    p.has(".save-debug-backdrop.visible");
    p.reads(".save-debug-action", "Save now");
    p.click(".save-debug-action");
    p.click(".save-debug-close");
    p.until("the PDF is on its way", |_| net.eval("return mock.first.hits") == 1);
    p.until("the strokes are there", |p| p.state("collab")["unsealed"] == 0);
    assert!(!green(&mut p), "green while the PDF is not in Drive");
    p.ink(380.0);
    let before = net.revisions(DOC);
    net.eval("mock.release()");
    p.until("the first and the second PDF", |_| net.revisions(DOC) >= before + 2);
    p.until("green", green);
    let mine = snapshot(&mut p);
    // It writes on, with the editor open, and each line reaches Drive by itself.
    let before = net.revisions(DOC);
    p.ink(450.0);
    assert!(!green(&mut p));
    p.until("green again", green);
    assert!(net.revisions(DOC) > before);
    assert_ne!(snapshot(&mut p), mine);
    let mine = snapshot(&mut p);
    drop(p);
    pdf_is_whole(&net, DOC, &mine);
}

#[test]
fn a_conflict_in_drive_merges_and_keeps_the_other_file() {
    let (net, a) = (Net::with(""), Dir::new("conflict"));
    let mut p = Phone::scene(&net, &a, "inline-images");
    // The answer says that something changed, but the content is the same: sent again.
    net.eval(&format!("mock.once = mock.inject({{ {PUT}, status: 412, reason: 'conditionNotMet', times: 1 }})"));
    p.ink(200.0);
    p.leave();
    p.until("sent again", |_| net.eval("return mock.once.hits") == 1 && net.revisions(DOC) == 2);
    assert_eq!((net.file(DOC, "name"), copies(&net)), (json!("inline-images.pdf"), 0));
    // Another program wrote a plain PDF in between: kept as a file of its own.
    drop(p);
    let mut p = Phone::link(&net, &a, ANA, DOC);
    p.edit_mode();
    let foreign = FOREIGN.replace("DATA", "lib.blankPdf()");
    net.eval(&format!("mock.inject({{ {PUT}, times: 1, respond: () => {{ {foreign}; return {{ status: 412, headers: {{ 'Content-Type': 'application/json' }}, body: JSON.stringify({{ error: {{ code: 412, errors: [{{ reason: 'conditionNotMet' }}] }} }}) }}; }} }})"));
    p.ink(300.0);
    p.until("the copy", |_| copies(&net) == 1);
    p.until("green", green);
    assert_eq!(net.eval("return Buffer.compare([...mock.drive.files.values()].find(f => f.name.includes('recovered')).revisions.at(-1).data, lib.blankPdf())"), 0);
    let mine = snapshot(&mut p);
    drop(p);
    // The same while the app is closed: found when the document opens.
    net.eval(&FOREIGN.replace("DATA", "Buffer.from(lib.blankPdf().toString('latin1').replace('595.28', '612.00'), 'latin1')"));
    let mut p = Phone::link(&net, &a, ANA, DOC);
    assert_eq!(p.live(), {
        p.edit_mode();
        p.live()
    });
    p.ink(400.0);
    p.until("the second copy", |_| copies(&net) == 2);
    p.until("green", green);
    assert_ne!(snapshot(&mut p), mine);
    let mine = snapshot(&mut p);
    drop(p);
    pdf_is_whole(&net, DOC, &mine);
}

#[test]
fn a_deleted_sync_folder_is_made_again() {
    let (net, a, b) = (Net::with(""), Dir::new("folder"), Dir::new("fresh"));
    let mut p = Phone::scene(&net, &a, "inline-images");
    p.ink(200.0);
    let kind = |k: &str| net.eval(&format!("return [...mock.drive.files.values()].filter(f => f.appProperties.ihn6Kind === '{k}').map(f => f.id)"));
    p.until("a relay", |_| kind("relay") != json!([]));
    let first = kind("sync-folder");
    net.eval("for (const f of [...mock.drive.files.values()]) if (['relay', 'sync-folder'].includes(f.appProperties.ihn6Kind)) mock.drive.files.delete(f.id)");
    p.ink(400.0);
    p.until("a new relay", |_| kind("relay") != json!([]));
    assert_ne!(kind("sync-folder"), first);
    p.until("green", green);
    let mine = snapshot(&mut p);
    drop(p);
    let mut q = Phone::link(&net, &b, ANA, DOC);
    q.until("the same content", |q| snapshot(q) == mine);
}

#[test]
fn the_user_gets_the_pdf_that_is_in_drive() {
    let (net, a) = (Net::with(""), Dir::new("export"));
    let mut p = Phone::scene(&net, &a, "inline-images");
    let old = net.bytes("mock.drive.content('scene-inline-images')");
    p.ink(200.0);
    p.click("#btn-edit-pages");
    p.has("#pages-panel.visible");
    p.click("#btn-export-pdf");
    p.has("#modal-export-pdf.visible");
    let name = p.state("doc.session")["name"].as_str().unwrap().to_string();
    assert_eq!(p.value("#export-filename"), name);
    p.fill("#export-filename", "My/Notes: final.pdf");
    p.click("#modal-export-confirm");
    let saved = |p: &Phone| p.device.saved.lock().unwrap().clone();
    p.until("saved", |p| saved(p).len() == 1);
    let got = saved(&p).pop().unwrap();
    assert_eq!(got.0, "My_Notes_ final.pdf");
    assert!(got.1 == net.bytes("mock.drive.content('scene-inline-images')") && got.1 != old);
    p.has("#loading-overlay:not(.visible)");
    // The disk of the phone is full: it says so, and the app goes on.
    *p.device.full.lock().unwrap() = true;
    let export = |p: &mut Phone| {
        if !p.is("#pages-panel.visible") {
            p.click("#btn-edit-pages");
            p.has("#pages-panel.visible");
        }
        p.click("#btn-export-pdf");
        p.click("#modal-export-confirm");
    };
    export(&mut p);
    p.until("it says so", |p| p.state("export.user")["log"].to_string().contains("error:"));
    assert_eq!(saved(&p).len(), 1);
    p.has("#loading-overlay:not(.visible)");
    // Drive answers with the file cut short, once: asked again.
    net.eval("const all = mock.drive.content('scene-inline-images'); mock.cut = mock.inject({ times: 1, when: r => r.method === 'GET' && r.url.pathname.startsWith('/drive/v3/files/scene-inline-images') && r.url.searchParams.get('alt') === 'media', respond: () => ({ status: 200, headers: { 'Content-Type': 'application/pdf' }, body: all.subarray(0, 64) }) })");
    export(&mut p);
    p.until("saved again", |p| saved(p).len() == 2);
    assert!(saved(&p)[1].1 == net.bytes("mock.drive.content('scene-inline-images')"));
}

#[test]
fn without_a_connection_the_phone_writes_the_pdf_itself() {
    let (net, a, b) = (Net::with(""), Dir::new("self"), Dir::new("copy"));
    let mut p = Phone::scene(&net, &a, "inline-images");
    p.saved();
    p.online(&net, false);
    p.ink(200.0);
    p.click("#btn-edit-pages");
    p.has("#pages-panel.visible");
    p.click("#btn-export-pdf");
    p.click("#modal-export-confirm");
    p.until("saved", |p| p.device.saved.lock().unwrap().len() == 1);
    let live = p.live();
    let pdf = p.device.saved.lock().unwrap().pop().unwrap().1;
    net.eval(&format!("mock.offline = false; mock.drive.addFile({{ id: 'copy', name: 'copy.pdf', owner: lib.ANA, data: Buffer.from({}) }})", json!(pdf)));
    drop(p);
    let mut q = Phone::link(&net, &b, ANA, "copy");
    q.until("the same document", |q| q.live() == live);
}

#[test]
fn two_devices_write_apart_and_meet() {
    let (net, a, b) = (Net::with(""), Dir::new("one"), Dir::new("two"));
    let mut p = Phone::scene(&net, &a, "template");
    let mut q = Phone::link(&net, &b, ANA, "scene-template");
    q.edit_mode();
    let base = p.live();
    q.device.offline.store(true, std::sync::atomic::Ordering::Relaxed);
    q.e.lifecycle(5, 0.0, 0.0, 0.0, "");
    p.ink(200.0);
    q.ink(300.0);
    q.ink(400.0);
    for _ in 0..10 {
        p.run(100);
        q.run(100);
    }
    assert_eq!((p.live(), q.live()), (base + 1, base + 2));
    q.device.offline.store(false, std::sync::atomic::Ordering::Relaxed);
    q.e.lifecycle(4, 0.0, 0.0, 0.0, "");
    p.with(&mut q, "both have all three", |p, q| p.live() == base + 3 && q.live() == base + 3);
    p.with(&mut q, "both are green", |p, q| green(p) && green(q));
    assert_eq!(snapshot(&mut p), snapshot(&mut q));
    // One erases, the other sees it.
    q.click(r#"#toolbar .tool-btn[data-tool="eraser"]"#);
    q.until("the eraser", |q| q.state("editor.input")["tool"].as_str().is_some_and(|t| t.to_lowercase().contains("eras")));
    q.pen(0, &[(200.0, 180.0), (200.0, 212.0), (200.0, 240.0)]);
    p.with(&mut q, "erased on both", |p, q| p.live() == base + 2 && q.live() == base + 2);
}

#[test]
fn a_new_name_given_elsewhere_reaches_the_open_document() {
    let (net, a) = (Net::with(""), Dir::new("name"));
    let mut p = Phone::scene(&net, &a, "template");
    p.ink(200.0);
    p.saved();
    net.eval("mock.drive.handle({ method: 'PATCH', url: 'https://www.googleapis.com/drive/v3/files/scene-template?fields=id,name', headers: { authorization: `Bearer ${mock.drive.accounts.get(lib.ANA).token}`, 'content-type': 'application/json' }, body: Buffer.from('{\"name\":\"Renamed.pdf\"}') })");
    p.until("the new name", |p| p.state("doc.session")["name"] == "Renamed");
    p.reads("#doc-title", "Renamed");
    p.ink(300.0);
    p.saved();
    assert_eq!((net.file("scene-template", "name"), p.state("doc.session")["name"].clone()), (json!("Renamed.pdf"), json!("Renamed")));
}

/// A reader of another account sees who writes, and never writes a file.
#[test]
fn people_see_each_other_and_a_reader_writes_nothing() {
    let (net, a, b, c) = (Net::with(""), Dir::new("ana"), Dir::new("ben"), Dir::new("cho"));
    net.eval("lib.addScene(mock, 'template', { permissions: [{ type: 'user', role: 'writer', emailAddress: lib.BEN }, { type: 'user', role: 'reader', emailAddress: lib.CHO }] })");
    let id = "scene-template";
    let mut p = Phone::link(&net, &a, ANA, id);
    let mut q = Phone::link(&net, &b, BEN, id);
    let mut r = Phone::link(&net, &c, CHO, id);
    p.edit_mode();
    q.edit_mode();
    assert_eq!(r.state("doc.session")["writable"], false);
    r.reads("#readonly-banner-message", "View Only You don't have permission to edit this file.");
    assert!(!r.visible("#mode-toggle-btn"));
    p.ink(200.0);
    let base = p.live();
    let faces = "#presence-avatars .presence-avatar-wrapper";
    p.with(&mut q, "they see each other", |p, q| {
        r.run(5);
        p.count(faces) == 1 && q.count(faces) == 1 && q.live() == base
    });
    q.ink(300.0);
    p.with(&mut q, "his line", |p, _| {
        r.run(5);
        p.live() == base + 1
    });
    p.with(&mut q, "the reader has both", |_, _| {
        r.run(5);
        r.live() == base + 1 && r.count(faces) == 2
    });
    assert_eq!(net.eval("return mock.calls.filter(c => c.method !== 'GET' && c.auth === `Bearer ${mock.drive.accounts.get(lib.CHO).token}`).length"), 0);
}

/// A phone with two people: what one wrote without a connection never shows for the other, and is sent later.
#[test]
fn another_account_never_gets_what_the_owner_had_not_sent() { two_accounts("writer") }
#[test]
fn a_reader_never_gets_what_the_owner_had_not_sent() { two_accounts("reader") }
fn two_accounts(role: &str) {
    let (net, a, b) = (Net::with(""), Dir::new("shared"), Dir::new("clean"));
    net.eval(&format!("lib.addScene(mock, 'inline-images', {{ permissions: [{{ type: 'user', role: '{role}', emailAddress: lib.BEN }}] }})"));
    let mut p = Phone::link(&net, &a, ANA, DOC);
    p.edit_mode();
    let base = p.live();
    p.online(&net, false);
    p.ink(300.0);
    p.until("on the disk", |p| p.state("doc.session")["uncommitted"] == 0);
    p.leave();
    let mine = snapshot(&mut p);
    let before = net.revisions(DOC);
    let sign_out = |p: &mut Phone| {
        p.click("#btn-drive-profile");
        p.click("#btn-drive-menu-logout");
        p.sees("#welcome-view");
    };
    sign_out(&mut p);
    p.online(&net, true);
    let sign_in = |p: &mut Phone, who: &str| {
        *p.device.account.lock().unwrap() = who.into();
        p.click("#btn-welcome-start");
        p.click("#btn-welcome-login");
        p.sees("#drive-home");
        p.until("signed in", |p| p.state("auth")["email"] == who);
    };
    sign_in(&mut p, BEN);
    p.click(&card("#drive-shared", DOC));
    p.opened(DOC);
    assert_eq!(p.live(), base, "the line of the owner shows for somebody else");
    p.leave();
    assert_eq!(net.revisions(DOC), before);
    sign_out(&mut p);
    sign_in(&mut p, ANA);
    p.until("sent", |_| net.revisions(DOC) > before);
    p.until("nothing waits", |p| p.count("#drive-home .document-sync-status") == 0);
    drop(p);
    let mut q = Phone::link(&net, &b, ANA, DOC);
    q.until("the owner's line", |q| snapshot(q) == mine);
}

/// `10-exit-upload`: Android takes the app away while the pen is down.
#[test]
fn the_line_under_the_pen_is_kept_when_the_app_goes_away() {
    for code in [1, 2] {
        let (net, a) = (Net::with(""), Dir::new("hide"));
        let mut p = Phone::scene(&net, &a, "template");
        let live = p.live();
        p.online(&net, false);
        p.run(100);
        let line = p.on_page(0, &[(150.0, 250.0), (250.0, 260.0), (350.0, 250.0)]);
        p.press_at(PEN, line[0]);
        p.move_over(PEN, &line, 5);
        assert_eq!((p.state("editor.input")["contact"].clone(), p.live()), (json!(true), live));
        p.e.lifecycle(code, 1.0, 0.0, 0.0, "");
        assert_eq!((p.state("editor.input")["contact"].clone(), p.live()), (json!(false), live + 1));
        p.until("on the disk", |p| p.state("doc.session")["uncommitted"] == 0);
        p.until("work is asked for", |p| p.asked(op::BACKGROUND_SYNC).iter().any(|a| a[0] == 0));
        let mine = snapshot(&mut p);
        drop(p);
        let mut p = Phone::start_with(&net, &a, ihn_native::engine::Options { url: "https://inhousenotes.com/?drive=scene-template".into(), ..landscape() }, "");
        p.opened("scene-template");
        assert_eq!(snapshot(&mut p), mine);
    }
}

/// Lines in quick succession: all kept, and the indicator does not flicker between them.
#[test]
fn quick_lines_keep_the_indicator_still() {
    let (net, a) = (Net::with(""), Dir::new("quick"));
    let mut p = Phone::scene(&net, &a, "template");
    p.saved();
    let base = p.live();
    let mut seen: Vec<String> = Vec::new();
    for i in 0..12 {
        p.pen(0, &[(120.0, 150.0 + 25.0 * i as f64), (220.0, 156.0 + 25.0 * i as f64), (320.0, 150.0 + 25.0 * i as f64)]);
        let class = p.attr("#save-indicator", "class");
        if seen.last() != Some(&class) {
            seen.push(class);
        }
    }
    p.until("all of them", |p| p.live() == base + 12);
    assert!(seen.len() <= 2, "{seen:?}");
    p.until("green", green);
    let mine = snapshot(&mut p);
    drop(p);
    pdf_is_whole(&net, "scene-template", &mine);
}
