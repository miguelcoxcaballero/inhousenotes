//! What a user does with files at Home on the real app (tests/driver/): new, name, star, colour, move, bin, restore,
//! upload, copy, new folder, dialogs. Web tests: tests/v6/e2e 03-docs, 03b-home-actions (docs/native/FLOWS.md).
#![cfg(all(feature = "ui", feature = "testapi"))]

mod driver;

use driver::user::*;
use driver::*;
use ihn_native::platform::op;
use serde_json::json;

fn pdf(net: &Net) -> Vec<u8> { net.bytes("lib.blankPdf()") }

#[test]
fn a_new_document_goes_into_the_open_folder_and_takes_a_new_name() {
    let (net, a) = (Net::library(), Dir::new("new"));
    let mut p = Phone::tablet(&net, &a);
    tab(&mut p, "files");
    p.click(&card("#drive-folders", "lib-folder-school"));
    p.until("the folder", |p| p.state("home")["animating"] == false && p.state("home")["viewOpen"] == true);
    p.click("#btn-folder-view-new-pdf");
    p.has("#modal-folder-picker.visible");
    p.reads("#folder-picker-title", "New PDF");
    assert_eq!(p.value("#folder-picker-name"), "cuaderno");
    assert_eq!(p.texts("#folder-picker-breadcrumbs .folder-picker-breadcrumb"), ["My Drive", "School"]);
    p.fill("#folder-picker-name", "");
    p.has("#folder-picker-confirm[disabled]");
    p.fill("#folder-picker-name", "Lecture");
    p.click("#folder-picker-confirm");
    p.has("#modal-folder-picker:not(.visible)");
    p.until("the editor", |p| p.state("doc.session")["name"] == "Lecture");
    let id = p.state("doc.session")["docId"].as_str().unwrap().to_string();
    p.until("the file in Drive", |_| net.file(&id, "parents") == json!(["lib-folder-school"]));
    assert_eq!(net.file(&id, "name"), "Lecture.pdf");
    // A new name, as the keyboard of the phone writes it.
    p.click("#doc-title");
    p.has("#doc-title.editing");
    p.edit("Lecture one", 1);
    p.has("#doc-title:not(.editing)");
    p.reads("#doc-title", "Lecture one");
    p.until("the name in Drive", |_| net.file(&id, "name") == "Lecture one.pdf");
    p.leave();
    // Home shows it under its new name, and it opens.
    tab(&mut p, "home");
    p.until("the card", |p| p.items("#drive-recents").contains(&id));
    assert_eq!(p.attr(&format!("{} .drive-card-title", card("#drive-recents", &id)), "title"), "Lecture one.pdf");
    p.click(&card("#drive-recents", &id));
    p.opened(&id);
    p.reads("#doc-title", "Lecture one");
    p.no_errors();
}

#[test]
fn a_star_a_colour_and_another_folder() {
    let (net, a) = (Net::library(), Dir::new("menu"));
    let mut p = Phone::tablet(&net, &a);
    menu(&mut p, "#drive-recents", "lib-doc-ideas", "star");
    p.until("the star in Drive", |_| net.eval("return mock.drive.accounts.get(lib.ANA).starred.has('lib-doc-ideas')") == true);
    p.gone("body > .drive-card-dropdown:not(.hidden)");
    p.until("among the starred", |p| p.items("#drive-starred").contains(&"lib-doc-ideas".into()));
    tab(&mut p, "files");
    menu(&mut p, "#drive-folders", "lib-folder-travel", "color");
    p.until("the colours", |p| p.count("body > .drive-color-popup .drive-color-swatch") == 24);
    assert_eq!(p.attr("body > .drive-color-popup .drive-color-swatch.active", "data-color"), "#16a765");
    p.click(r##"body > .drive-color-popup [data-color="#f83a22"]"##);
    p.until("the colour in Drive", |_| net.file("lib-folder-travel", "folderColorRgb") == "#f83a22");
    p.gone("body > .drive-color-popup");
    // Move.
    menu(&mut p, "#drive-folder-files", "lib-doc-ideas", "move");
    p.reads("#folder-picker-title", "Move file");
    p.reads("#folder-picker-file-name", "Ideas.pdf");
    assert!(!p.visible("#folder-picker-name-row"));
    p.until("the folders, without the one of the sync", |p| {
        let mut f: Vec<String> = serde_json::from_value(p.state("home.dialogs")["picker"]["folders"].clone()).unwrap_or_default();
        f.sort();
        f == ["lib-folder-school", "lib-folder-travel"]
    });
    into(&mut p, &["Travel"]);
    p.reads("#folder-picker-breadcrumbs .folder-picker-breadcrumb.active", "Travel");
    p.click("#folder-picker-confirm");
    p.until("moved in Drive", |_| net.file("lib-doc-ideas", "parents") == json!(["lib-folder-travel"]));
    p.until("gone from here", |p| !p.items("#drive-folder-files").contains(&"lib-doc-ideas".into()));
}

#[test]
fn a_file_goes_to_the_bin_and_comes_back() {
    let (net, a) = (Net::library(), Dir::new("bin"));
    let mut p = Phone::tablet(&net, &a);
    menu(&mut p, "#drive-recents", "lib-doc-journal", "trash");
    p.has("#modal-trash-file.visible");
    p.reads("#trash-file-name", "Journal.pdf");
    // A short slide does nothing.
    let from = p.aim("#trash-slider-handle");
    p.drag(TOUCH, &[from, (from.0 + 40.0, from.1)], 4);
    p.run(400);
    assert_eq!(net.file("lib-doc-journal", "trashed"), false);
    assert!(p.is("#modal-trash-file.visible"));
    slide(&mut p, "#trash-slider-handle", "#trash-slider");
    p.until("in the bin of Drive", |_| net.file("lib-doc-journal", "trashed") == true);
    p.has("#modal-trash-file:not(.visible)");
    p.until("gone from Home", |p| !p.items("#drive-recents").contains(&"lib-doc-journal".into()));
    p.click("#btn-drive-bin");
    p.has("#modal-drive-bin.visible");
    p.until("two files", |p| p.texts("#drive-bin-list .bin-item-name") == ["Journal.pdf", "Old draft.pdf"]);
    assert!(p.text("#drive-bin-list .bin-item-meta").starts_with("Modified "));
    p.click("#drive-bin-list .bin-item:first-child .bin-item-more");
    p.sees("#drive-bin-list .bin-item:first-child .bin-item-dropdown:not(.hidden)");
    p.click(r#"#drive-bin-list .bin-item:first-child button[data-action="restore"]"#);
    p.until("back in Drive", |_| net.file("lib-doc-journal", "trashed") == false);
    p.until("one is left", |p| p.texts("#drive-bin-list .bin-item-name") == ["Old draft.pdf"]);
    p.click("#drive-bin-close");
    p.has("#modal-drive-bin:not(.visible)");
    p.until("at Home again", |p| p.items("#drive-recents").contains(&"lib-doc-journal".into()));
}

#[test]
fn a_file_of_the_device_is_uploaded_byte_by_byte() {
    let (net, a) = (Net::library(), Dir::new("upload"));
    let mut p = Phone::tablet(&net, &a);
    let bytes = pdf(&net);
    p.pick("Scan.pdf", "application/pdf", bytes);
    p.click("#btn-drive-new");
    p.click("#drive-upload-file");
    p.reads("#folder-picker-subtitle", "Choose where to upload Scan.pdf.");
    assert_eq!(p.asked(op::PICK_FILES).len(), 1);
    assert_eq!(p.value("#folder-picker-name"), "Scan.pdf");
    assert!(!p.visible("#folder-picker-name-row .file-ext"));
    p.click("#folder-picker-confirm");
    p.has("#modal-folder-picker:not(.visible)");
    let same = "const f = [...mock.drive.files.values()].find(f => f.name === 'Scan.pdf'); return !!f && f.parents[0] === mock.drive.accounts.get(lib.ANA).rootId && Buffer.compare(f.revisions.at(-1).data, lib.blankPdf()) === 0";
    p.until("the file in Drive", |_| net.eval(same) == true);
    p.until("its card", |p| p.titles("#drive-recents").contains(&"Scan.pdf".into()));
    // The user changes their mind in the dialog of the system.
    p.click("#btn-drive-new");
    p.click("#drive-upload-file");
    p.until("asked again", |p| p.asked(op::PICK_FILES).len() == 2);
    p.run(200);
    assert!(!p.is("#modal-folder-picker.visible"));
}

#[test]
fn a_copy_of_a_document_that_can_only_be_read() {
    let net = Net::library();
    net.eval("mock.drive.addFile({ id: 'lib-doc-readonly', name: 'Handout.pdf', owner: lib.BEN, data: lib.blankPdf(), permissions: [{ type: 'user', role: 'reader', emailAddress: lib.ANA }],
        properties: { ihn6_a: 'relay-1', ihn6_vv: 'abc', keep: 'yes' }, modifiedTime: '2026-10-25T08:00:00.000Z' })");
    let a = Dir::new("copy");
    let mut p = Phone::tablet(&net, &a);
    p.click(&card("#drive-recents", "lib-doc-readonly"));
    p.opened("lib-doc-readonly");
    p.sees("#btn-make-copy");
    p.click("#btn-make-copy");
    p.reads("#folder-picker-title", "Copy file");
    assert_eq!(p.value("#folder-picker-name"), "Copy of Handout.pdf");
    p.click("#folder-picker-confirm");
    let find = "[...mock.drive.files.values()].find(f => f.name === 'Copy of Handout.pdf')";
    p.until("the copy", |_| net.eval(&format!("return !!{find}")) == true);
    assert_eq!(net.eval(&format!("const f = {find}; return [f.owner, f.properties.ihn6_a ?? null, f.properties.ihn6_vv ?? null, f.properties.keep]")), json!([ANA, null, null, "yes"]));
    let id = net.eval(&format!("return {find}.id")).as_str().unwrap().to_string();
    p.opened(&id);
    p.edit_mode();
    p.ink(300.0);
}

#[test]
fn the_create_menu_and_the_folder_picker() {
    let (net, a) = (Net::library(), Dir::new("create"));
    let mut p = Phone::tablet(&net, &a);
    // With a mouse and a keyboard.
    p.mouse("#btn-drive-new");
    p.sees("#drive-create-menu");
    assert_eq!(p.attr("#btn-drive-new", "aria-expanded"), "true");
    p.until("focus", |p| p.focused("#drive-create-pdf"));
    p.key("ArrowDown", 0);
    p.until("the next one", |p| p.focused("#drive-upload-file"));
    p.key("ArrowUp", 0);
    p.until("the first one", |p| p.focused("#drive-create-pdf"));
    p.key("Escape", 0);
    p.gone("#drive-create-menu");
    p.until("focus on the button", |p| p.focused("#btn-drive-new"));
    p.click("#btn-drive-new");
    p.sees("#drive-create-menu");
    p.tap_at((500.0, 500.0));
    p.gone("#drive-create-menu");
    assert_eq!(p.attr("#btn-drive-new", "aria-expanded"), "false");
    // Folders in the picker.
    p.has("#drive-home:not(.hidden)");
    p.click("#btn-drive-new");
    p.click("#drive-create-pdf");
    p.has("#modal-folder-picker.visible");
    p.reads("#folder-picker-confirm", "Create");
    into(&mut p, &["School", "Maths"]);
    p.until("three crumbs", |p| p.texts("#folder-picker-breadcrumbs .folder-picker-breadcrumb") == ["My Drive", "School", "Maths"]);
    p.has("#folder-picker-empty:not(.hidden)");
    p.click("#folder-picker-breadcrumbs .folder-picker-breadcrumb");
    p.until("My Drive", |p| p.state("home.dialogs")["picker"]["stack"] == json!(["My Drive"]));
    p.key("Escape", 0);
    p.has("#modal-folder-picker:not(.visible)");
    assert!(p.state("home.dialogs")["picker"].is_null());
}

#[test]
fn a_new_folder() {
    let (net, a) = (Net::library(), Dir::new("folder"));
    let mut p = Phone::tablet(&net, &a);
    tab(&mut p, "files");
    p.click("#btn-drive-new-folder");
    p.has("#modal-new-folder.visible");
    p.until("focus", |p| p.focused("#new-folder-name"));
    p.key("Enter", 0);
    p.run(100);
    assert!(p.is("#modal-new-folder.visible"), "a folder without a name");
    p.write("Projects");
    p.edit("Projects", 1);
    p.has("#modal-new-folder:not(.visible)");
    p.until("the folder in Drive", |_| net.eval("return [...mock.drive.files.values()].filter(f => f.name === 'Projects' && f.mimeType === lib.FOLDER).length") == 1);
    p.until("its card", |p| p.titles("#drive-folders").contains(&"Projects".into()));
    p.click("#btn-drive-new-folder");
    p.until("focus", |p| p.focused("#new-folder-name"));
    p.key("Escape", 0);
    p.has("#modal-new-folder:not(.visible)");
}

/// The offline settings and the report of a failed upload. The states of the sync are the web test's own.
#[test]
fn offline_documents_and_the_report_of_an_upload_that_failed() {
    let (net, a) = (Net::library(), Dir::new("settings"));
    let mut p = Phone::tablet(&net, &a);
    p.cmd("home.seed_docs", json!([{ "id": "lib-doc-ideas", "created": true, "relayPending": true, "chunks": true, "lastOpenedAt": 1 }]));
    let badge = format!("{} .document-sync-status", card("#drive-recents", "lib-doc-ideas"));
    p.reads(&badge, "Waiting to upload");
    let settings = "dialog#offline-settings";
    p.click("#btn-drive-profile");
    p.click("#drive-profile-menu [data-offline-settings]");
    p.sees(settings);
    let days = format!(r#"{settings} input[name="days"]"#);
    assert_eq!(p.value(&days), "14");
    p.reads(&format!("{settings} .offline-queue-status"), "1 pending · Will sync automatically");
    p.fill(&days, "30");
    p.click(&format!(r#"{settings} button[value="save"]"#));
    p.gone(settings);
    p.click("#btn-drive-profile");
    p.click("#drive-profile-menu [data-offline-settings]");
    p.sees(settings);
    assert_eq!(p.value(&days), "30");
    // Android Back closes a dialog.
    assert!(p.e.back());
    p.gone(settings);
    p.key("Escape", 0);
    p.cmd("home.sync", json!({ "errors": [{ "id": "lib-doc-ideas", "code": "403", "message": "Drive API error 403: Bearer abc123 storage quota exceeded", "phase": "relay" }] }));
    p.reads(&badge, "Retry upload");
    p.click(&badge);
    let error = "dialog#offline-sync-error";
    p.sees(error);
    p.reads(&format!("{error} .sync-file-name"), "Ideas.pdf");
    p.reads(&format!("{error} .sync-error-summary"), "Google Drive storage is full. Your local copy is safe.");
    let detail = p.text(&format!("{error} .sync-error-detail"));
    assert!(detail.contains("Bearer [redacted] storage quota exceeded") && !detail.contains("abc123"), "{detail}");
    p.click(&format!("{error} .copy-sync-error"));
    p.reads(&format!("{error} .copy-sync-error"), "Copied");
    assert!(String::from_utf8_lossy(&p.asked(op::CLIPBOARD_WRITE)[0]).contains("[redacted]"));
    p.click(&format!(r#"{error} button[value="close"]"#));
    p.gone(error);
}

/// `03b`: Select all and typing over a name, with a keyboard.
#[test]
fn the_title_with_a_keyboard() {
    let (net, a) = (Net::library(), Dir::new("title"));
    let mut p = Phone::tablet(&net, &a);
    p.click(&card("#drive-recents", "lib-doc-ideas"));
    p.opened("lib-doc-ideas");
    p.click("#doc-title");
    p.has("#doc-title.editing");
    // The field of the phone takes the letters; Enter goes to the app first.
    p.edit("New", 0);
    p.key("Enter", 0);
    p.has("#doc-title:not(.editing)");
    p.reads("#doc-title", "New");
    p.until("the name in Drive", |_| net.file("lib-doc-ideas", "name") == "New.pdf");
    // Escape keeps the old one.
    p.click("#doc-title");
    p.has("#doc-title.editing");
    p.edit("Newx", 0);
    p.key("Escape", 0);
    p.has("#doc-title:not(.editing)");
    p.reads("#doc-title", "New");
}
