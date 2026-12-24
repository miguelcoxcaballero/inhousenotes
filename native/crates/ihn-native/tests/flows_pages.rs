//! Pages, photos and images on the real app (tests/driver/): add, order, delete, photo page, import, paste, drop.
//! Web tests: tests/v6/e2e 05-pages, 06-images (docs/native/FLOWS.md).
#![cfg(all(feature = "ui", feature = "testapi"))]

mod driver;

use driver::user::*;
use driver::*;
use ihn_app::abi::ev;
use ihn_native::platform::op;
use serde_json::{json, Value};

fn panel(p: &mut Phone) -> Value { p.state("panels.pages_panel") }
fn order(p: &mut Phone) -> Vec<Value> { panel(p)["order"].as_array().unwrap().clone() }
fn pages(p: &mut Phone) -> Vec<Value> { p.cmd("doc.v5open.doc", json!([]))["pages"].as_array().unwrap().clone() }
fn open_panel(p: &mut Phone) {
    p.click("#btn-edit-pages");
    p.has("#pages-panel.visible");
    p.has("#panel-overlay.visible");
}
fn item(i: usize) -> String { format!(r#"#pages-list .page-item[data-page-index="{i}"]"#) }

#[test]
fn pull_for_a_page_order_delete_and_go_to_one() {
    let (net, a, b) = (Net::with(""), Dir::new("pages"), Dir::new("again"));
    let mut p = Phone::scene(&net, &a, "template");
    p.until("three pages", |p| p.count(".page-row") == 3);
    // Pull past the end with a finger: a fourth page.
    for _ in 0..12 {
        if p.count(".page-row") > 3 {
            break;
        }
        p.drag(TOUCH, &[(640.0, 700.0), (640.0, 160.0)], 12);
        p.run(500);
    }
    p.until("a fourth page", |p| p.count(".page-row") == 4);
    open_panel(&mut p);
    p.until("four items", |p| p.count("#pages-list .page-item") == 4);
    p.reads("#pages-default-size", "Default pageA4 · 210 × 297 mm");
    assert_eq!(p.count("#pages-list .page-item.is-current"), 1);
    assert!(p.attr(&format!("{} .page-item-main", item(0)), "title").starts_with("Page 1 · A4 · "));
    assert_eq!(p.attr("#thumb-0", "width"), "272");
    assert!(p.painted > 0);
    // Page 2 above page 1, with a finger on its handle.
    p.run(500);
    let before = order(&mut p);
    p.e.page();
    p.until("the first page", |p| p.visible(&item(0)) || {
        p.wheel((160.0, 400.0), 0.0, -2000.0, 0);
        false
    });
    let first = p.e.rect(&item(0)).unwrap();
    let from = p.aim(&format!("{} .page-drag-handle", item(1)));
    p.drag(TOUCH, &[from, (from.0, first[1] + first[3] / 2.0), (from.0, first[1] + 20.0)], 10);
    p.until("moved", |p| panel(p)["moved"] == 1);
    assert_eq!(order(&mut p), [before[1].clone(), before[0].clone(), before[2].clone(), before[3].clone()]);
    p.until("the preview of the move is gone", |p| p.count(".page-reorder-preview, .page-reorder-indicator") == 0);
    // Delete page 2: a short slide springs back, a full one deletes.
    p.click(&format!("{} .page-action-btn.delete", item(1)));
    p.has("#modal-confirm-slider.visible");
    p.reads("#confirm-slider-title", "Delete page?");
    p.reads("#confirm-slider-message", "This will delete page 2 and all its strokes. This cannot be undone.");
    let from = p.aim("#confirm-slider-handle");
    let track = p.e.rect("#confirm-slider").unwrap();
    p.drag(TOUCH, &[from, (track[0] + track[2] / 2.0, from.1)], 5);
    p.run(400);
    assert_eq!(panel(&mut p)["deleted"], 0);
    slide(&mut p, "#confirm-slider-handle", "#confirm-slider");
    p.has("#modal-confirm-slider:not(.visible)");
    p.until("deleted", |p| panel(p)["deleted"] == 1);
    let after = [before[1].clone(), before[2].clone(), before[3].clone()];
    assert_eq!(order(&mut p), after);
    p.until("three pages", |p| p.count(".page-row") == 3 && p.count("#pages-list .page-item") == 3);
    p.click(&format!("{} .page-action-btn.delete", item(0)));
    p.click("#confirm-slider-cancel");
    p.has("#modal-confirm-slider:not(.visible)");
    assert_eq!(panel(&mut p)["deleted"], 1);
    // A page is chosen: the panel closes and the page is there.
    p.click(&format!("{} .page-item-main", item(2)));
    p.has("#pages-panel:not(.visible)");
    p.until("page 3 is current", |p| panel(p)["current"] == 2);
    // Reading: nothing can be changed.
    p.click("#mode-toggle-btn");
    p.has("#editor-view.read-only");
    open_panel(&mut p);
    for b in ["#btn-set-cover[disabled]", "#btn-scan-page[disabled]", "#btn-import-pdf[disabled]"] {
        p.has(b);
    }
    assert_eq!((p.count(".page-drag-handle"), p.count(".page-action-btn.delete[disabled]")), (0, 3));
    p.run(400);
    p.tap_at((900.0, 400.0));
    p.has("#pages-panel:not(.visible)");
    p.saved();
    drop(p);
    let mut q = Phone::link(&net, &b, ANA, "scene-template");
    open_panel(&mut q);
    q.until("the same order elsewhere", |q| order(q) == after);
}

#[test]
fn a_photo_becomes_a_page_in_both_fits() {
    let (net, a) = (Net::with(""), Dir::new("photo"));
    let mut p = Phone::scene(&net, &a, "template");
    p.ink(300.0);
    p.has("#btn-undo:not([disabled])");
    let photo = net.bytes("lib.png(400, 300, [32, 80, 224])");
    open_panel(&mut p);
    p.click("#btn-set-cover");
    p.has("#modal-cover-image.visible");
    p.has("#cover-modal-confirm[disabled]");
    p.reads("#cover-modal-meta", "A4 · 210 × 297 mm · 1 : 1.414");
    p.has("#cover-preview-stage.is-empty");
    p.pick("beach.png", "image/png", photo.clone());
    p.click("#cover-upload-dropzone");
    p.reads("#cover-browse-label", "Replace photo");
    assert_eq!(p.asked(op::PICK_FILES).len(), 1);
    p.has("#cover-preview-stage:not(.is-empty)");
    p.has("#cover-modal-confirm:not([disabled])");
    p.click("label:has(#cover-layout-photo)");
    p.reads("#cover-modal-meta", "210 × 157.7 mm · 1.332 : 1");
    p.click("label:has(#cover-layout-fit)");
    p.reads("#cover-modal-meta", "A4 · 210 × 297 mm · 1 : 1.414");
    p.click("#cover-modal-confirm");
    p.has("#modal-cover-image:not(.visible)");
    p.until("four pages", |p| pages(p).len() == 4);
    assert!(pages(&mut p).iter().any(|g| g["bg"] == "custom" && g["w"] == 794 && g["h"] == 1123 && g["asset"] == true));
    p.has("#btn-undo[disabled]");
    p.click("#btn-set-cover");
    p.has("#modal-cover-image.visible");
    p.pick("beach.png", "image/png", photo);
    p.click("#cover-upload-dropzone");
    p.has("#cover-modal-confirm:not([disabled])");
    p.click("label:has(#cover-layout-photo)");
    p.click("#cover-modal-confirm");
    p.until("five pages", |p| pages(p).len() == 5);
    assert!(pages(&mut p).iter().any(|g| g["bg"] == "custom" && g["h"] == 596));
    // A file that is no image is refused; Back closes the dialog.
    p.click("#btn-set-cover");
    p.has("#modal-cover-image.visible");
    p.pick("notes.txt", "text/plain", b"hi".to_vec());
    p.click("#cover-upload-dropzone");
    p.run(300);
    assert_eq!((p.state("panels.photo_page")["open"].clone(), p.state("panels.photo_page")["selected"].clone()), (json!(true), json!(false)));
    p.key("Escape", 0);
    p.has("#modal-cover-image:not(.visible)");
    p.saved();
}

#[test]
fn a_pdf_replaces_the_pages() {
    let (net, a) = (Net::with(""), Dir::new("import"));
    let mut p = Phone::scene(&net, &a, "template");
    p.ink(300.0);
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../tests/v6/fixtures/v5/");
    let read = |name: &str| std::fs::read(format!("{dir}{name}")).unwrap();
    open_panel(&mut p);
    p.pick("plain.pdf", "application/pdf", read("plain.pdf"));
    p.click("#btn-import-pdf");
    p.until("imported", |p| p.state("doc.import")["log"][0] == "PDF imported: 2 pages (as background)");
    let got: Vec<Value> = pages(&mut p).iter().map(|g| json!([g["w"], g["h"], g["bg"], g["asset"]])).collect();
    assert_eq!(got, [json!([595, 842, "pdf:1", true]), json!([595, 420, "pdf:2", true])]);
    p.until("two rows", |p| p.count(".page-row") == 2);
    p.has("#btn-undo[disabled]");
    // A document of the old app: its pages and strokes.
    if !p.is("#pages-panel.visible") {
        open_panel(&mut p);
    }
    p.pick("r0.pdf", "application/pdf", read("r0.pdf"));
    p.click("#btn-import-pdf");
    let want: Value = serde_json::from_slice(&read("r0.expect.json")).unwrap();
    let strokes = |v: &[Value]| v.iter().map(|g| g["strokes"].as_array().unwrap().len()).sum::<usize>();
    let (n, s) = (want["pageCount"].as_u64().unwrap() as usize, strokes(want["pages"].as_array().unwrap()));
    p.until("imported", |p| p.state("doc.import")["log"][1] == format!("PDF imported: {n} pages, {s} strokes restored"));
    let got = pages(&mut p);
    assert_eq!((got.len(), strokes(&got)), (n, s));
    p.saved();
}

/// Every page of a long document takes the first line at once, also right after a fling.
#[test]
fn the_first_line_on_a_page_that_was_far_away_is_kept() {
    let (net, a) = (Net::with(""), Dir::new("far"));
    let mut p = Phone::scene(&net, &a, "dense-20");
    p.until("twenty pages", |p| p.count(".page-row") == 20);
    let mut lines: Vec<usize> = pages(&mut p).iter().map(|g| g["strokes"].as_array().unwrap().len()).collect();
    for _ in 0..3 {
        p.drag(TOUCH, &[(640.0, 700.0), (640.0, 200.0)], 4);
        // The pen lands while the pages still move or have just stopped: no waiting for canvases.
        p.run(700);
        let i = (0..20).find(|i| p.e.rect(&format!(r#".page-wrapper[data-page="{i}"]"#)).is_some_and(|r| r[1] < 420.0 && r[1] + r[3] > 420.0)).expect("a page in the middle");
        p.drag(PEN, &[(560.0, 400.0), (620.0, 410.0), (680.0, 400.0)], 3);
        lines[i] += 1;
        p.until("the line is on that page", |p| pages(p).iter().map(|g| g["strokes"].as_array().unwrap().len()).collect::<Vec<_>>() == lines);
    }
    assert!(p.state("editor.pages")["rows"].as_array().unwrap().iter().filter(|r| r["active"] == true).count() < 8, "canvases of pages far away are given back");
}

#[test]
fn images_are_pasted_dropped_undone_and_there_again() {
    let (net, a, b) = (Net::with(""), Dir::new("images"), Dir::new("images2"));
    let mut p = Phone::of(&net, &a, landscape(), ANA);
    net.fixture(&mut p, "");
    drop(p);
    let mut p = Phone::link(&net, &a, ANA, "v6-doc");
    let list = |p: &mut Phone| p.cmd("editor.images.list", json!([])).as_array().unwrap().clone();
    let before = list(&mut p).len();
    let red = net.bytes("lib.png(200, 100, [255, 0, 0])");
    let sha = net.eval("return (await import('node:crypto')).createHash('sha256').update(lib.png(200, 100, [255, 0, 0])).digest('hex')");
    p.has(r#"canvas.page-canvas[data-page="0"]"#);
    // Reading: not taken.
    let here = p.at(0, 300.0, 300.0);
    p.deliver(0, here, &[("red.png", "image/png", &red)]);
    p.run(300);
    assert_eq!(list(&mut p).len(), before);
    p.edit_mode();
    p.deliver(0, here, &[("red.png", "image/png", &red)]);
    p.until("pasted", |p| p.state("editor.images")["added"] == 1);
    let pasted = list(&mut p).last().unwrap().clone();
    assert_eq!((&pasted["page"], &pasted["asset"], &pasted["w"], &pasted["h"]), (&json!(0), &sha, &json!(200), &json!(100)));
    p.has(r#"#toolbar .tool-btn.active[data-tool="lasso"]"#);
    p.has("#btn-undo:not([disabled])");
    // Two files at once, dropped somewhere.
    let there = p.at(0, 500.0, 450.0);
    let jpg = include_bytes!("white.jpg");
    p.deliver(1, there, &[("again.png", "image/png", &red), ("photo.jpg", "image/jpeg", jpg)]);
    p.until("three images", |p| p.state("editor.images")["added"] == 3);
    let l = list(&mut p);
    let near = |v: &Value, want: f64| (v.as_f64().unwrap() - want).abs() < 1.0;
    assert!(near(&l[before + 1]["cx"], 500.0) && near(&l[before + 1]["cy"], 450.0) && near(&l[before + 2]["cx"], 518.0), "{l:#?}");
    assert_eq!(l[before + 1]["asset"], sha, "the same picture is kept once");
    // Moved with a finger: the last one is selected.
    p.until("selected", |p| !p.state("editor.selection")["bounds"].is_null());
    let from = p.at(0, 518.0, 500.0);
    p.drag(TOUCH, &[from, (from.0 - 100.0, from.1), (from.0 - 200.0, from.1)], 6);
    p.until("moved", |p| near(&list(p).last().unwrap()["cx"], 518.0 - 200.0 * 794.0 / p.e.rect("canvas.page-canvas[data-page='0']").unwrap()[2]));
    let moved = list(&mut p);
    p.click("#btn-undo");
    p.until("back", |p| near(&list(p).last().unwrap()["cx"], 518.0));
    p.key("z", ev::CTRL);
    p.until("gone again", |p| list(p).len() < before + 3);
    p.click("#btn-redo");
    p.click("#btn-redo");
    p.until("redone", |p| list(p) == moved);
    p.saved();
    drop(p);
    // Another device: the same images, and their files.
    let mut q = Phone::link(&net, &b, ANA, "v6-doc");
    assert_eq!(list(&mut q), moved);
    q.until("no file is missing", |q| q.state("doc.session")["missing"] == 0);
    q.no_errors();
}
