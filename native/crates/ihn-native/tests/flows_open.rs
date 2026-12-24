//! Opening files on the real app (tests/driver/): every file of the old app, plain, damaged and huge PDFs, a file that
//! others changed. Web tests: tests/v6/e2e 12-open-v5, 17-open-pdf, internal-doc (docs/native/FLOWS.md).
#![cfg(all(feature = "ui", feature = "testapi"))]

mod driver;

use driver::user::*;
use driver::*;
use serde_json::{json, Value};

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../tests/v6/fixtures/v5/");
fn expected(name: &str) -> Value { serde_json::from_slice(&std::fs::read(format!("{DIR}{name}.expect.json")).unwrap()).unwrap() }
fn list(v: &Value) -> &Vec<Value> { v.as_array().unwrap() }
/// The open document is the one that 5.18.0 read from the same file.
#[track_caller]
fn same(p: &mut Phone, want: &Value, exact: bool, label: &str) {
    p.until("read", |p| p.state("doc.v5open")["busy"] != true);
    let got = p.cmd("doc.v5open.doc", json!([]));
    assert_eq!(got["name"], want["exportName"], "{label}");
    assert_eq!(list(&got["pages"]).len() as u64, want["pageCount"].as_u64().unwrap(), "{label}");
    let mut images = 0;
    for (i, (g, w)) in list(&got["pages"]).iter().zip(list(&want["pages"])).enumerate() {
        let at = format!("{label}, page {i}");
        assert_eq!((g["w"].as_f64(), g["h"].as_f64()), (w["pageWidth"].as_f64(), w["pageHeight"].as_f64()), "{at}");
        let bg = if w["backgroundSource"] == "template" { json!("template") } else { json!(format!("pdf:{}", w["pdfPageIndex"])) };
        assert_eq!((&g["bg"], &g["asset"]), (&bg, &json!(true)), "{at}");
        assert_eq!(g["images"].as_u64().unwrap() as usize, list(&w["images"]).len(), "{at}");
        images += list(&w["images"]).len();
        if exact {
            let ids: Vec<Value> = list(&w["strokes"]).iter().map(|s| s[0].clone()).collect();
            let ids = if ids.is_empty() { json!([]) } else { p.cmd("doc.v5open.legacy", json!(ids)) };
            assert_eq!(g["strokes"], ids, "{at}");
        } else {
            assert_eq!(list(&g["strokes"]).len(), list(&w["strokes"]).len(), "{at}");
        }
    }
    assert_eq!(images as u64, want["imageCount"].as_u64().unwrap(), "{label}");
}
fn patch(net: &Net, id: &str, data: &str) {
    net.eval(&format!("mock.drive.handle({{ method: 'PATCH', url: 'https://www.googleapis.com/upload/drive/v3/files/{id}?uploadType=media', headers: {{ authorization: `Bearer ${{mock.drive.accounts.get(lib.ANA).token}}`, 'content-type': 'application/pdf' }}, body: {data} }})"));
}

#[test]
fn every_file_of_the_old_app_opens_with_all_it_has() {
    let (net, a) = (Net::with(""), Dir::new("v5"));
    let names: Vec<String> = serde_json::from_value(net.eval("return lib.v5Fixtures()")).unwrap();
    assert!(names.len() > 10);
    for name in &names {
        let want = expected(name);
        let title = if list(&want["keywordSections"]).contains(&json!("IH_FIELDS")) { json!({}) } else { json!({ "title": format!("{}.pdf", want["exportName"].as_str().unwrap()) }) };
        net.eval(&format!("lib.addScene(mock, {name:?}, {title})"));
    }
    let mut p = Phone::tablet(&net, &a);
    for name in &names {
        let id = format!("scene-{name}");
        p.cmd("doc.open.open", json!({ "id": id, "name": net.file(&id, "name") }));
        p.opened(&id);
        same(&mut p, &expected(name), !matches!(name.as_str(), "legacy-no-norm" | "plain"), name);
        assert_eq!(p.state("doc.session")["missing"], 0, "{name}");
    }
    p.no_errors();
}

#[test]
fn a_file_that_the_old_app_or_another_program_changed() {
    let (net, a) = (Net::with(""), Dir::new("later"));
    net.eval("lib.addScene(mock, 'r0', { title: 'Revisions.pdf' })");
    let mut p = Phone::link(&net, &a, ANA, "scene-r0");
    same(&mut p, &expected("r0"), true, "r0");
    drop(p);
    // The old app saved a later version: its changes and what it deleted.
    patch(&net, "scene-r0", "lib.v5Fixture('r1').pdf");
    let mut p = Phone::link(&net, &a, ANA, "scene-r0");
    p.until("the new version is read", |p| !list(&p.state("doc.v5open")["log"]).is_empty());
    same(&mut p, &expected("r1"), true, "r1");
    p.until("on the disk", |p| p.state("doc.session")["uncommitted"] == 0);
    p.run(300);
    drop(p);
    // Another program put a plain PDF there: the document stays, and the file is noted for a copy.
    patch(&net, "scene-r0", "lib.blankPdf()");
    let mut p = Phone::link(&net, &a, ANA, "scene-r0");
    p.until("noted", |p| list(&p.state("doc.v5open")["log"]).contains(&json!(["scene-r0", "recovery"])));
    same(&mut p, &expected("r1"), true, "after the plain PDF");
}

#[test]
fn files_that_cannot_be_opened_say_so() {
    let (net, a) = (Net::library(), Dir::new("bad"));
    net.eval("const add = (id, data) => mock.drive.addFile({ id, name: `${id}.pdf`, owner: lib.ANA, data, modifiedTime: '2026-10-30T09:00:00.000Z' });
        add('huge', lib.oversizedPdf()); add('text', Buffer.from('hello')); add('cut', lib.blankPdf().subarray(0, 60));
        add('broken', lib.containerPdf({ keywords: 'STROKES_Z:!;IHN6:AAAA' }))");
    let mut p = Phone::tablet(&net, &a);
    for id in ["huge", "text", "cut", "broken"] {
        p.click(&card("#drive-recents", id));
        p.until("it gives up", |p| list(&p.state("doc.open")["log"]).iter().any(|l| l[0] == id && l[1] == false));
        p.sees("#drive-home");
        p.reads("#drive-status", "Could not open this document. Try again.");
        assert_eq!(p.state("doc.session")["docId"], "");
        p.run(300);
    }
    // Home goes on.
    p.click(&card("#drive-recents", "lib-doc-ideas"));
    p.opened("lib-doc-ideas");
}

#[test]
fn a_plain_pdf_shows_its_pages_and_takes_ink() {
    let (net, a, b) = (Net::with(""), Dir::new("plain"), Dir::new("plain2"));
    let mut p = Phone::scene(&net, &a, "plain");
    assert_eq!(p.count(".page-wrapper"), 2);
    p.until("the paper is drawn", |p| p.files > 0);
    p.ink(200.0);
    p.saved();
    let mine = p.state("doc.session")["snapshot"].clone();
    drop(p);
    let mut q = Phone::link(&net, &b, ANA, "scene-plain");
    q.until("the same", |q| q.state("doc.session")["snapshot"] == mine);
    q.until("the paper is drawn out of the PDF", |q| q.files > 0 && q.state("doc.session")["missing"] == 0);
    let foreign = net.eval("return (mock.drive.content('scene-plain').toString('latin1').match(/\\/UF? \\(([^)]*)/g) || []).filter(n => !n.includes('IHN6-'))");
    assert_eq!(foreign, json!([]), "the source is in the PDF as a file");
    let doc = q.cmd("doc.v5open.doc", json!([]));
    assert_eq!((&doc["pages"][0]["bg"], &doc["pages"][1]["bg"]), (&json!("pdf:1"), &json!("pdf:2")));
}

/// The second start shows the document of this device without asking Drive for the file again.
#[test]
fn a_document_that_was_open_is_there_at_once() {
    let (net, a) = (Net::with(""), Dir::new("local"));
    let mut p = Phone::tablet(&net, &a);
    net.fixture(&mut p, "");
    drop(p);
    let media = || net.eval("return mock.calls.filter(c => c.method === 'GET' && c.path === '/drive/v3/files/v6-doc' && /alt=media/.test(c.url)).length");
    let mut p = Phone::link(&net, &a, ANA, "v6-doc");
    let s = p.state("doc.session");
    assert_eq!([&s["pages"], &s["items"], &s["name"], &s["canEdit"], &s["persistent"]], [&json!(3), &json!(3), &json!("Fixture"), &json!(true), &json!(true)]);
    p.has("#save-indicator.saved");
    p.has("#loading-overlay:not(.visible)");
    p.click("#btn-drive-profile-editor");
    p.sees("#drive-profile-menu-editor");
    assert!(p.text("#doc-stats").starts_with("3 pages · 2 strokes · "), "{}", p.text("#doc-stats"));
    p.until("the file came once", |_| media() == 1);
    p.run(300);
    drop(p);
    let mut p = Phone::link(&net, &a, ANA, "v6-doc");
    let t = p.state("doc.session");
    assert_eq!((&t["snapshot"], &t["items"]), (&s["snapshot"], &s["items"]));
    p.run(300);
    assert_eq!(media(), 1);
    // What is written is on the disk before Drive has it.
    net.eval("mock.offline = true");
    p.edit_mode();
    p.ink(200.0);
    p.until("on the disk", |p| p.state("doc.session")["uncommitted"] == 0);
    p.click(".mode-toggle-status");
    p.has(".save-debug-backdrop.visible");
    p.reads(".save-device-status-label", "Saved");
    let mine = p.state("doc.session")["snapshot"].clone();
    drop(p);
    let mut p = Phone::start_with(&net, &a, ihn_native::engine::Options { url: "https://inhousenotes.com/?drive=v6-doc".into(), ..landscape() }, "");
    p.opened("v6-doc");
    assert_eq!(p.state("doc.session")["snapshot"], mine);
}

/// The app is killed before Drive knows the new document.
#[test]
fn a_new_document_survives_before_drive_has_it() {
    let (net, a) = (Net::library(), Dir::new("new"));
    let mut p = Phone::tablet(&net, &a);
    net.eval("mock.inject({ method: 'POST', path: '/upload/drive/v3/files', times: Infinity, hold: true })");
    p.click("#btn-drive-new");
    p.click("#drive-create-pdf");
    p.fill("#folder-picker-name", "Plan de viaje");
    p.click("#folder-picker-confirm");
    p.until("the editor", |p| p.state("doc.session")["name"] == "Plan de viaje");
    let id = p.state("doc.session")["docId"].as_str().unwrap().to_string();
    p.edit_mode();
    p.ink(200.0);
    p.until("on the disk", |p| p.state("doc.session")["uncommitted"] == 0);
    let mine = p.state("doc.session")["snapshot"].clone();
    drop(p);
    assert_eq!(net.file(&id, "id"), Value::Null);
    net.eval("mock.clearInjections()");
    let mut p = Phone::tablet(&net, &a);
    p.click(&card("#drive-recents", &id));
    p.opened(&id);
    assert_eq!(p.state("doc.session")["snapshot"], mine);
    p.saved();
    assert_eq!(net.file(&id, "name"), "Plan de viaje.pdf");
    assert_eq!(net.eval("return [...mock.drive.files.values()].filter(f => f.name === 'Plan de viaje.pdf').length"), 1);
}
