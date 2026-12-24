//! The real app without a connection, and when it comes back (tests/driver/): writing, organising, two engines, lost
//! answers. Web tests: tests/v6/e2e 09-offline, 09b-offline-organise, 10-exit-upload (docs/native/FLOWS.md).
#![cfg(all(feature = "ui", feature = "testapi"))]

mod driver;

use driver::user::*;
use driver::*;
use ihn_app::abi::mode;
use ihn_native::engine::{Engine, Options};
use ihn_native::platform::op;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

const WAITING: &str = "Saved offline";
fn badge(id: &str) -> String { format!(r#"#drive-home [data-drive-item-id="{id}"] .document-sync-status"#) }
fn offline(p: &mut Phone, net: &Net) {
    p.online(net, false);
    p.until("it knows that it is offline", |p| p.state("shell")["offline"] == true);
}
fn online(p: &mut Phone, net: &Net) {
    p.online(net, true);
    p.until("it knows that it is online", |p| p.state("shell")["offline"] == false);
}
fn drained(p: &mut Phone) { p.until("the queue is empty", |p| p.state("drive.queue")["rows"] == json!([]) && p.state("drive.queue")["running"] == false); }
/// Home with ids of Drive in reserve.
fn ready(net: &Net, dir: &Dir) -> Phone {
    let mut p = Phone::tablet(net, dir);
    p.cmd("drive.queue.ids", json!([]));
    p.until("ids in reserve", |_| net.eval("return mock.calls.some(c => /generateIds/.test(c.url) && c.status === 200)") == true);
    p.run(400);
    p
}
/// Android ends the process, and the user starts the app again without a connection.
fn restart(p: Phone, net: &Net, dir: &Dir) -> Phone {
    drop(p);
    net.eval("mock.offline = true");
    let mut p = Phone::start_with(net, dir, landscape(), "");
    p.until("Home from this device", |p| p.e.is_ready() && p.state("home")["library"] == true && p.state("home")["entries"].as_u64() > Some(0));
    p.until("it knows that it is offline", |p| p.state("shell")["offline"] == true);
    p
}
fn new_folder(p: &mut Phone, button: &str, name: &str) -> String {
    p.click(button);
    p.until("focus", |p| p.focused("#new-folder-name"));
    p.edit(name, 1);
    p.has("#modal-new-folder:not(.visible)");
    let mut id = String::new();
    p.until("its card", |p| {
        let cards = p.all(".drive-folder-card[data-drive-item-id]");
        let t = &p.e.page().doc.tree;
        let found = cards.into_iter().find(|n| t.text_content(*n).contains(name)).and_then(|n| t.attr(n, "data-drive-item-id"));
        id = found.unwrap_or("").into();
        !id.is_empty()
    });
    id
}
fn move_to(p: &mut Phone, grid: &str, id: &str, to: &[&str]) {
    menu(p, grid, id, "move");
    p.reads("#folder-picker-title", "Move file");
    p.until("where it is", |p| p.text("#folder-picker-file-path") != "Current: loading...");
    into(p, to);
    p.click("#folder-picker-confirm");
    p.has("#modal-folder-picker:not(.visible)");
}
fn bin(p: &mut Phone, grid: &str, id: &str) {
    menu(p, grid, id, "trash");
    p.has("#modal-trash-file.visible");
    slide(p, "#trash-slider-handle", "#trash-slider");
    p.has("#modal-trash-file:not(.visible)");
}
fn names(net: &Net, name: &str) -> Value { net.eval(&format!("return [...mock.drive.files.values()].filter(f => f.name === {name:?}).map(f => f.id)")) }
fn starred(net: &Net, id: &str) -> bool { net.eval(&format!("return mock.drive.accounts.get(lib.ANA).starred.has({id:?})")) == true }

/// The heart of it: a document and a new one written without a connection, the process killed, both reach Drive.
#[test]
fn what_is_written_offline_reaches_drive_later() {
    let (net, a, b) = (Net::library(), Dir::new("write"), Dir::new("fresh"));
    let mut p = ready(&net, &a);
    p.click(&card("#drive-recents", "lib-doc-ideas"));
    p.opened("lib-doc-ideas");
    p.edit_mode();
    p.ink(150.0);
    p.saved();
    offline(&mut p, &net);
    p.ink(300.0);
    p.ink(400.0);
    p.leave();
    p.reads(&badge("lib-doc-ideas"), WAITING);
    // A new document.
    p.click("#btn-drive-new");
    p.click("#drive-create-pdf");
    p.fill("#folder-picker-name", "Offline notes");
    p.click("#folder-picker-confirm");
    p.until("the editor", |p| p.state("doc.session")["name"] == "Offline notes");
    let fresh = p.state("doc.session")["docId"].as_str().unwrap().to_string();
    p.has("canvas.page-canvas[data-page='0']");
    p.edit_mode();
    p.ink(260.0);
    p.leave();
    assert_eq!(names(&net, "Offline notes.pdf"), json!([]));
    let mut p = restart(p, &net, &a);
    p.until("both cards", |p| p.items("#drive-recents").contains(&fresh) && p.items("#drive-recents").contains(&"lib-doc-ideas".into()));
    p.reads(&badge(&fresh), WAITING);
    online(&mut p, &net);
    p.until("the new one is in Drive", |_| names(&net, "Offline notes.pdf") == json!([fresh]));
    p.until("nothing waits", |p| p.count("#drive-home .document-sync-status") == 0);
    drop(p);
    // Another device has all of it.
    let mut q = Phone::tablet(&net, &b);
    q.click(&card("#drive-recents", "lib-doc-ideas"));
    q.opened("lib-doc-ideas");
    q.until("three lines", |q| q.live() == 3);
    q.leave();
    q.click(&card("#drive-recents", &fresh));
    q.opened(&fresh);
    q.until("one line", |q| q.live() == 1);
    q.no_errors();
}

#[test]
fn the_connection_comes_back_in_the_middle_of_a_line() {
    let (net, a) = (Net::library(), Dir::new("middle"));
    let mut p = ready(&net, &a);
    p.click(&card("#drive-recents", "lib-doc-ideas"));
    p.opened("lib-doc-ideas");
    p.edit_mode();
    offline(&mut p, &net);
    p.ink(150.0);
    let line = p.on_page(0, &[(200.0, 320.0), (300.0, 330.0), (400.0, 320.0)]);
    p.press_at(PEN, line[0]);
    p.move_over(PEN, &line[..2], 5);
    online(&mut p, &net);
    p.move_over(PEN, &line[1..], 5);
    assert_eq!(p.state("editor.input")["contact"], true, "the line was cut");
    p.lift(PEN, line[2]);
    p.until("two lines", |p| p.live() == 2);
    p.saved();
    p.leave();
    p.until("nothing waits", |p| p.count("#drive-home .document-sync-status") == 0);
}

#[test]
fn a_start_with_a_connection_sends_what_was_left_without_opening_it() {
    let (net, a) = (Net::library(), Dir::new("left"));
    let mut p = ready(&net, &a);
    p.click(&card("#drive-recents", "lib-doc-ideas"));
    p.opened("lib-doc-ideas");
    p.edit_mode();
    offline(&mut p, &net);
    p.ink(280.0);
    p.until("on the disk", |p| p.state("doc.session")["uncommitted"] == 0);
    drop(p);
    net.eval("mock.offline = false");
    let before = net.revisions("lib-doc-ideas");
    let mut p = Phone::tablet(&net, &a);
    p.until("a new revision", |_| net.revisions("lib-doc-ideas") > before);
    p.until("nothing waits", |p| p.count("#drive-home .document-sync-status") == 0);
    assert!(!p.is("#editor-view:not(.hidden)"));
}

/// No room in Drive: the PDF is tried once, not all the time, and goes up after there is room.
#[test]
fn a_full_drive_does_not_get_the_same_pdf_again_and_again() {
    let (net, a) = (Net::library(), Dir::new("full"));
    let mut p = ready(&net, &a);
    p.click(&card("#drive-recents", "lib-doc-ideas"));
    p.opened("lib-doc-ideas");
    p.edit_mode();
    offline(&mut p, &net);
    p.ink(280.0);
    p.until("on the disk", |p| p.state("doc.session")["uncommitted"] == 0);
    drop(p);
    net.eval("mock.offline = false; mock.full = mock.inject({ method: 'PATCH', path: /\\/upload\\/drive\\/v3\\/files\\/lib-doc-ideas$/, status: 403, reason: 'storageQuotaExceeded', times: Infinity })");
    let before = net.revisions("lib-doc-ideas");
    let hits = || net.eval("return mock.full.hits");
    let mut p = Phone::tablet(&net, &a);
    p.until("Drive refuses it", |_| hits() == 1);
    p.run(25_000);
    assert_eq!((hits(), net.revisions("lib-doc-ideas")), (json!(1), before));
    net.eval("mock.clearInjections()");
    offline(&mut p, &net);
    online(&mut p, &net);
    p.until("it goes up", |_| net.revisions("lib-doc-ideas") > before);
}

#[test]
fn a_document_opens_while_home_uploads_it() {
    let (net, a) = (Net::library(), Dir::new("take"));
    let mut p = ready(&net, &a);
    p.click(&card("#drive-recents", "lib-doc-ideas"));
    p.opened("lib-doc-ideas");
    p.edit_mode();
    offline(&mut p, &net);
    p.ink(280.0);
    p.until("on the disk", |p| p.state("doc.session")["uncommitted"] == 0);
    drop(p);
    net.eval("mock.offline = false; mock.inject({ method: 'PATCH', hold: true, times: Infinity })");
    let mut p = Phone::start_with(&net, &a, landscape(), "");
    p.until("Home uploads it", |p| p.e.is_ready() && p.state("export.headless")["running"] == true && p.state("doc.session")["docId"] == "lib-doc-ideas");
    p.click(&card("#drive-recents", "lib-doc-ideas"));
    p.opened("lib-doc-ideas");
    net.eval("mock.clearInjections(); mock.release()");
    p.saved();
    assert_eq!(p.live(), 1);
    p.edit_mode();
    p.ink(400.0);
    p.saved();
}

/// `10-exit-upload`: the app is closed right after a line; WorkManager's engine uploads it.
#[test]
fn the_background_engine_uploads_what_was_written_last() {
    let (net, a, b) = (Net::library(), Dir::new("exit"), Dir::new("other"));
    let mut p = ready(&net, &a);
    // Nothing waits: no work is asked for.
    p.e.lifecycle(1, 1.0, 0.0, 0.0, "");
    p.run(300);
    let scheduled = |p: &Phone| p.asked(op::BACKGROUND_SYNC).iter().filter(|a| a[0] == 0).count();
    assert_eq!(scheduled(&p), 0);
    p.e.lifecycle(1, 0.0, 0.0, 0.0, "");
    p.click(&card("#drive-recents", "lib-doc-ideas"));
    p.opened("lib-doc-ideas");
    p.edit_mode();
    offline(&mut p, &net);
    p.ink(280.0);
    p.e.lifecycle(1, 1.0, 0.0, 0.0, "");
    p.e.lifecycle(65, 0.0, 0.0, 0.0, "");
    p.until("work is asked for", |p| scheduled(p) > 0);
    let secrets = p.device.secrets.lock().unwrap().clone();
    drop(p);
    net.eval("mock.offline = false");
    let before = net.revisions("lib-doc-ideas");
    let device = Arc::new(Device { port: net.port, secrets: Mutex::new(secrets), ..Default::default() });
    let headless = Options { flags: mode::APP | mode::HEADLESS | mode::ONLINE | mode::E2E, url: "https://inhousenotes.com/?offline-worker=1".into(), ..Default::default() };
    let e = Engine::create(headless, &a.0.join("files"), &a.0.join("cache"), Arc::new(Shim(device.clone()))).unwrap();
    *device.remote.lock().unwrap() = Some(e.remote());
    let mut w = Phone { e, device, pumps: 0, frames: 0, files: 0, last: 0.0, status: 0, painted: 0, touched: 0.0, raster: None };
    w.until("it says that it is done", |w| w.asked(op::BACKGROUND_SYNC).iter().any(|a| a[0] == 2));
    let done = w.asked(op::BACKGROUND_SYNC).into_iter().find(|a| a[0] == 2).unwrap();
    let done = String::from_utf8_lossy(&done[5..]).to_string();
    assert!(done.contains(r#""pending":0"#) && done.contains(r#""errors":[]"#), "{done}");
    assert!(net.revisions("lib-doc-ideas") > before);
    drop(w);
    let mut q = Phone::link(&net, &b, ANA, "lib-doc-ideas");
    q.until("the line", |q| q.live() == 1);
}

#[test]
fn a_folder_a_document_in_it_its_name_place_and_star_without_a_connection() {
    let (net, a) = (Net::library(), Dir::new("organise"));
    let mut p = ready(&net, &a);
    let files = net.eval("return mock.drive.files.size");
    offline(&mut p, &net);
    tab(&mut p, "files");
    let folder = new_folder(&mut p, "#btn-drive-new-folder", "Offline trip");
    assert!(!folder.starts_with("local-"));
    p.reads(&badge(&folder), WAITING);
    p.click(&card("#drive-folders", &folder));
    stack(&mut p, &["My Drive", "Offline trip"]);
    p.click("#btn-folder-view-new-pdf");
    p.until("the crumbs", |p| p.texts("#folder-picker-breadcrumbs .folder-picker-breadcrumb") == ["My Drive", "Offline trip"]);
    p.fill("#folder-picker-name", "Plan");
    p.click("#folder-picker-confirm");
    p.until("the editor", |p| p.state("doc.session")["name"] == "Plan");
    let doc = p.state("doc.session")["docId"].as_str().unwrap().to_string();
    p.edit_mode();
    p.ink(150.0);
    p.click("#doc-title");
    p.has("#doc-title.editing");
    p.edit("Route", 1);
    p.leave();
    let inside = format!("{} .drive-card-title", card("#drive-view-files", &doc));
    p.until("its new name", |p| p.attrs(&inside, "title").iter().any(|t| t.contains("Route")));
    let mut p = restart(p, &net, &a);
    assert_eq!(net.eval("return mock.drive.files.size"), files);
    menu(&mut p, "#drive-recents", &doc, "star");
    p.until("starred", |p| p.items("#drive-starred").contains(&doc));
    tab(&mut p, "files");
    menu(&mut p, "#drive-folders", &folder, "star");
    tab(&mut p, "home");
    move_to(&mut p, "#drive-recents", &doc, &["Travel"]);
    let mut p = restart(p, &net, &a);
    p.until("still starred", |p| p.items("#drive-starred").contains(&doc));
    tab(&mut p, "files");
    p.click(&card("#drive-folders", "lib-folder-travel"));
    stack(&mut p, &["My Drive", "Travel"]);
    p.until("the document is in it", |p| p.items("#drive-view-files").contains(&doc));
    online(&mut p, &net);
    drained(&mut p);
    p.until("the file in Drive", |_| net.file(&doc, "name") == "Route.pdf");
    drained(&mut p);
    p.until("its place and star", |_| net.file(&doc, "parents") == json!(["lib-folder-travel"]) && starred(&net, &doc));
    assert_eq!(names(&net, "Offline trip"), json!([folder]));
    assert!(starred(&net, &folder));
    assert_eq!(net.eval("return [...mock.drive.files.values()].filter(f => /Plan|Route/.test(f.name)).length"), 1);
    p.until("nothing waits", |p| p.count("#drive-home .document-sync-status") == 0);
}

#[test]
fn colour_move_bin_restore_and_upload_without_a_connection() {
    let (net, a) = (Net::library(), Dir::new("more"));
    let mut p = ready(&net, &a);
    offline(&mut p, &net);
    tab(&mut p, "files");
    menu(&mut p, "#drive-folders", "lib-folder-travel", "color");
    p.click(r##"body > .drive-color-popup [data-color="#f83a22"]"##);
    move_to(&mut p, "#drive-folder-files", "lib-doc-ideas", &["School", "Maths"]);
    p.until("moved away", |p| !p.items("#drive-folder-files").contains(&"lib-doc-ideas".into()));
    tab(&mut p, "home");
    bin(&mut p, "#drive-recents", "lib-doc-journal");
    p.until("gone", |p| !p.items("#drive-recents").contains(&"lib-doc-journal".into()));
    p.click("#btn-drive-bin");
    let row = |p: &mut Phone| p.texts("#drive-bin-list .bin-item-name").iter().position(|t| t == "Journal.pdf").map(|i| format!("#drive-bin-list .bin-item:nth-child({})", i + 1));
    p.until("in the bin", |p| row(p).is_some());
    let r = row(&mut p).unwrap();
    p.click(&format!("{r} .bin-item-more"));
    p.click(&format!(r#"{r} button[data-action="restore"]"#));
    p.until("out of the bin", |p| row(p).is_none());
    p.click("#drive-bin-close");
    p.until("back", |p| p.items("#drive-recents").contains(&"lib-doc-journal".into()));
    bin(&mut p, "#drive-recents", "lib-doc-syllabus");
    p.pick("Scan.pdf", "application/pdf", net.bytes("lib.blankPdf()"));
    p.click("#btn-drive-new");
    p.click("#drive-upload-file");
    p.reads("#folder-picker-title", "Upload file");
    into(&mut p, &["Travel"]);
    p.click("#folder-picker-confirm");
    p.reads("#drive-status", "Saved on this device: Scan.pdf");
    let mut p = restart(p, &net, &a);
    online(&mut p, &net);
    drained(&mut p);
    assert_eq!(net.file("lib-folder-travel", "folderColorRgb"), "#f83a22");
    assert_eq!(net.file("lib-doc-ideas", "parents"), json!(["lib-folder-maths"]));
    assert_eq!((net.file("lib-doc-journal", "trashed"), net.file("lib-doc-syllabus", "trashed")), (json!(false), json!(true)));
    assert_eq!(net.eval("return [...mock.drive.files.values()].filter(f => f.name === 'Scan.pdf').map(f => [f.parents[0], Buffer.compare(f.revisions.at(-1).data, lib.blankPdf())])"), json!([["lib-folder-travel", 0]]));
}

#[test]
fn lost_answers_and_a_failing_drive_make_nothing_twice() {
    let (net, a) = (Net::library(), Dir::new("lost"));
    let mut p = ready(&net, &a);
    offline(&mut p, &net);
    tab(&mut p, "files");
    let id = new_folder(&mut p, "#btn-drive-new-folder", "Once");
    menu(&mut p, "#drive-folders", &id, "star");
    net.eval(&format!("mock.inject({{ method: 'POST', path: '/drive/v3/files', lost: true, times: 1 }}); mock.busy = mock.inject({{ method: 'PATCH', path: '/drive/v3/files/{id}', status: 503, times: 2 }})"));
    online(&mut p, &net);
    drained(&mut p);
    assert_eq!(names(&net, "Once"), json!([id]));
    assert_eq!(net.eval("return mock.busy.hits"), 2);
    assert!(starred(&net, &id));
}

#[test]
fn what_others_changed_meanwhile_loses_nothing() {
    let (net, a) = (Net::library(), Dir::new("others"));
    let mut p = ready(&net, &a);
    offline(&mut p, &net);
    tab(&mut p, "files");
    p.click(&card("#drive-folders", "lib-folder-travel"));
    stack(&mut p, &["My Drive", "Travel"]);
    new_folder(&mut p, "#btn-folder-view-new-folder", "Hotels");
    let mut p = restart(p, &net, &a);
    tab(&mut p, "files");
    move_to(&mut p, "#drive-folder-files", "lib-doc-ideas", &["Travel"]);
    tab(&mut p, "home");
    menu(&mut p, "#drive-recents", "lib-doc-journal", "star");
    net.eval("mock.drive.files.delete('lib-folder-travel'); mock.drive.files.delete('lib-doc-journal'); mock.drive.file('lib-doc-ideas').name = 'Ideas (other device).pdf'");
    online(&mut p, &net);
    drained(&mut p);
    assert_eq!(names(&net, "Hotels").as_array().unwrap().len(), 1);
    tab(&mut p, "files");
    p.until("the folder at the top", |p| p.titles("#drive-folders").contains(&"Hotels".into()));
    p.until("the document where it was, with its new name", |p| p.titles("#drive-folder-files").contains(&"Ideas (other device).pdf".into()));
    let said = p.text("#drive-status");
    assert!(["not moved", "saved in My Drive", "no longer in Drive"].iter().any(|t| said.contains(t)), "{said}");
    p.until("the deleted one is gone", |p| !p.items("#drive-home").contains(&"lib-doc-journal".into()));
}

/// `home.seed_docs` and `home.sync` stand for the states of the sync, as in the web test (`02-home`).
#[test]
fn the_badge_of_a_card_says_what_happens_to_it() {
    let (net, a) = (Net::library(), Dir::new("badges"));
    let mut p = Phone::tablet(&net, &a);
    p.cmd("home.seed_docs", json!([{ "id": "lib-doc-ideas", "created": true, "relayPending": true, "chunks": true, "lastOpenedAt": 2 }, { "id": "lib-doc-journal", "created": true, "chunks": true, "lastOpenedAt": 1 }]));
    let ideas = format!("{} .document-sync-status", card("#drive-recents", "lib-doc-ideas"));
    p.reads(&ideas, "Waiting to upload");
    assert_eq!(p.count(&format!("{} .document-sync-status", card("#drive-recents", "lib-doc-journal"))), 0);
    p.cmd("home.sync", json!({ "phase": "uploading", "id": "lib-doc-ideas" }));
    p.reads(&ideas, "Uploading…");
    p.cmd("home.sync", json!({ "phase": "idle", "id": "", "errors": [{ "id": "lib-doc-ideas", "code": "500", "message": "backend", "phase": "uploading" }] }));
    p.reads(&ideas, "Retry upload");
    p.cmd("home.sync", json!({ "errors": [] }));
    p.reads(&ideas, "Waiting to upload");
    offline(&mut p, &net);
    p.reads(&ideas, WAITING);
    assert_eq!(p.attr(&card("#drive-recents", "lib-doc-journal"), "data-offline-available"), "true");
    assert_eq!(p.attr(&card("#drive-recents", "lib-doc-syllabus"), "aria-disabled"), "true");
}

/// The app and a second engine of the same phone (the upload in the background) find the same queue.
#[test]
fn two_engines_of_one_phone_send_everything_once() {
    let (net, a) = (Net::library(), Dir::new("twice"));
    let mut p = ready(&net, &a);
    let mut q = Phone::start_with(&net, &a, landscape(), "");
    q.until("it starts", |q| q.e.is_ready() && q.state("home")["library"] == true);
    q.run(500);
    net.eval("mock.offline = true");
    for e in [&mut p, &mut q] {
        offline(e, &net);
    }
    menu(&mut p, "#drive-recents", "lib-doc-ideas", "star");
    tab(&mut p, "files");
    let folder = new_folder(&mut p, "#btn-drive-new-folder", "Once");
    p.run(500);
    let from = net.eval("return mock.calls.length").as_u64().unwrap();
    net.eval("mock.offline = false");
    p.e.lifecycle(4, 0.0, 0.0, 0.0, "");
    q.e.lifecycle(4, 0.0, 0.0, 0.0, "");
    p.with(&mut q, "both know that nothing waits", |p, q| [p, q].into_iter().all(|e| { let s = e.state("drive.queue"); s["rows"] == json!([]) && s["running"] == false }) && net.file(&folder, "name") == "Once");
    p.run(1500);
    q.run(1500);
    // Now and then the second engine sends the folder too, with the same id: Drive refuses it and nothing is made twice.
    let made = net.eval(&format!("return mock.calls.slice({from}).filter(c => c.method === 'POST' && /drive.v3.files($|[?])/.test(c.url)).map(c => c.status)"));
    assert_eq!(made.as_array().unwrap().iter().filter(|s| **s == 200).count(), 1, "{made}");
    assert!(made.as_array().unwrap().iter().all(|s| *s == 200 || *s == 409), "{made}");
    let stars = net.eval(&format!("return mock.calls.slice({from}).filter(c => c.method === 'PATCH' && /lib-doc-ideas/.test(c.url)).length"));
    assert_eq!(stars, 1);
    assert_eq!(net.eval("return [...mock.drive.files.values()].filter(f => f.name === 'Once').length"), 1);
}
