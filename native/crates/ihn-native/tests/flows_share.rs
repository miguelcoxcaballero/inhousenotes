//! Sharing on the real app (tests/driver/): the dialog, a reader, public links without an account.
//! Web tests: tests/v6/e2e 07-share (docs/native/FLOWS.md).
#![cfg(all(feature = "ui", feature = "testapi"))]

mod driver;

use driver::user::*;
use driver::*;
use ihn_native::engine::Options;
use ihn_native::platform::op;
use serde_json::json;

const OVERLAY: &str = "#share-modal-overlay";
const ROWS: &str = "#share-access-list .share-person-row";
fn says(p: &mut Phone, text: &str) { p.until(text, |p| p.attr("#save-indicator", "aria-label").contains(text)); }
fn public(net: &Net, dir: &Dir, id: &str, more: &str) -> Phone {
    Phone::start_with(net, dir, Options { url: format!("https://inhousenotes.com/?drive={id}&public=1&{more}"), ..landscape() }, "")
}
/// No request carries a key of Google.
fn no_key(net: &Net) { assert_eq!(net.eval("return mock.calls.filter(c => /[?&]key=/.test(c.url)).length"), 0); }

#[test]
fn the_owner_shares_with_a_person_and_with_a_link() {
    let (net, a) = (Net::with(""), Dir::new("owner"));
    let mut p = Phone::tablet(&net, &a);
    net.fixture(&mut p, "");
    drop(p);
    let mut p = Phone::link(&net, &a, ANA, "v6-doc");
    p.click("#btn-drive-share");
    p.has(&format!("{OVERLAY}.visible:not(.loading)"));
    p.until("the owner", |p| p.count(ROWS) == 1);
    p.reads(".share-person-primary", "Ana Owner");
    p.reads(".share-person-role", "Owner");
    assert_eq!(p.value("#share-link-access-select"), "restricted");
    assert!(p.visible("#share-invite-form") && !p.visible("#share-link-role-select"));
    let has = |net: &Net, perm: &str| net.eval(&format!("return lib.perms(mock, 'v6-doc').some(p => p.startsWith({perm:?}))")) == true;
    // A person.
    p.fill("#share-email-input", BEN);
    p.choose("#share-role-select", "writer");
    p.click("#btn-send-share");
    p.until("two people", |p| p.count(ROWS) == 2);
    assert!(has(&net, &format!("user:writer:{BEN}")));
    assert_eq!(net.eval("return mock.calls.filter(c => c.method === 'POST' && /\\/permissions\\?sendNotificationEmail=true$/.test(c.url)).length"), 1);
    assert_eq!(p.value("#share-email-input"), "");
    says(&mut p, "Invitation sent");
    let role = "select.share-person-role-select";
    assert_eq!((p.attr(role, "aria-label"), p.value(role)), ("Role for Ben Writer".into(), "writer".into()));
    p.choose(role, "reader");
    p.until("a reader", |_| has(&net, &format!("user:reader:{BEN}")));
    p.until("shown as a reader", |p| p.value(role) == "reader");
    p.click(".share-person-remove");
    p.until("removed", |p| p.count(ROWS) == 1);
    assert!(!has(&net, "user:reader"));
    // The link.
    p.choose("#share-link-access-select", "anyone");
    p.until("anyone reads", |_| has(&net, "anyone:reader:"));
    p.sees("#share-link-role-select");
    p.choose("#share-link-role-select", "writer");
    p.until("anyone writes", |_| has(&net, "anyone:writer:"));
    p.until("shown", |p| p.value("#share-link-role-select") == "writer");
    let copied = |p: &Phone| p.asked(op::CLIPBOARD_WRITE).last().map(|b| String::from_utf8_lossy(&b[4..]).to_string()).unwrap_or_default();
    p.click("#btn-copy-share-link");
    p.until("copied", |p| copied(p).ends_with("/?drive=v6-doc&public=1&role=writer&name=Fixture.pdf&mode=edit"));
    assert!(copied(&p).starts_with("https://inhousenotes.com/"), "{}", copied(&p));
    says(&mut p, "Editor link copied. Recipients sign in to save changes to Drive.");
    p.choose("#share-link-role-select", "reader");
    p.until("anyone reads", |_| has(&net, "anyone:reader:"));
    p.click("#btn-copy-share-link");
    p.until("copied", |p| copied(p).ends_with("/?drive=v6-doc&public=1&role=reader&name=Fixture.pdf"));
    p.choose("#share-link-access-select", "restricted");
    p.until("no link", |_| !has(&net, "anyone"));
    p.click("#btn-close-share-modal");
    p.has(&format!("{OVERLAY}:not(.visible)"));
    no_key(&net);
    p.no_errors();
}

#[test]
fn a_reader_sees_the_owner_and_no_controls() {
    let (net, a) = (Net::with(""), Dir::new("reader"));
    let mut p = Phone::of(&net, &a, landscape(), BEN);
    net.fixture(&mut p, "permissions: [{ type: 'user', role: 'reader', emailAddress: lib.BEN }]");
    drop(p);
    let mut p = Phone::link(&net, &a, BEN, "v6-doc");
    p.click("#btn-drive-share");
    p.has(&format!("{OVERLAY}.visible:not(.loading)"));
    p.until("the owner", |p| p.count(ROWS) == 1);
    p.reads(".share-person-primary", "Ana Owner");
    assert!(!p.visible("#share-invite-form") && !p.visible("#btn-copy-share-link"));
    p.click("#share-modal-title");
    p.run(200);
    assert!(p.is(&format!("{OVERLAY}.visible")));
    p.tap_at((5.0, 5.0));
    p.has(&format!("{OVERLAY}:not(.visible)"));
}

#[test]
fn a_public_link_opens_without_an_account_and_follows_the_owner() {
    let (net, a, b) = (Net::with(""), Dir::new("made"), Dir::new("public"));
    let mut p = Phone::start_with(&net, &a, landscape(), "");
    p.until("it starts", |p| p.e.is_ready());
    net.fixture(&mut p, "permissions: [{ type: 'anyone', role: 'reader' }]");
    drop(p);
    let mut p = public(&net, &b, "v6-doc", "role=reader&name=Fixture.pdf");
    p.opened("v6-doc");
    p.has("#editor-view:not(.hidden)");
    let s = p.state("doc.session");
    assert_eq!([&s["canEdit"], &s["writable"], &s["persistent"], &s["pages"]], [&json!(false), &json!(false), &json!(false), &json!(3)]);
    p.has("#readonly-banner.hidden");
    p.reads("#mode-toggle-label", "Read only");
    says(&mut p, "Shared PDF loaded (View Only)");
    p.until("it polls", |p| p.state("doc.public")["polling"] == true);
    let before = p.state("doc.public")["fingerprint"].clone();
    net.eval("mock.drive.handle({ method: 'PATCH', url: 'https://www.googleapis.com/upload/drive/v3/files/v6-doc?uploadType=media', headers: { authorization: `Bearer ${mock.drive.accounts.get(lib.ANA).token}`, 'content-type': 'application/pdf' }, body: Buffer.concat([mock.drive.content('v6-doc'), Buffer.from('\\n% again\\n')]) })");
    let t = std::time::Instant::now();
    p.until("the new version", |p| p.state("doc.public")["updates"] == 1);
    assert!(t.elapsed().as_millis() < 5000);
    assert_ne!(p.state("doc.public")["fingerprint"], before);
    says(&mut p, "Public document updated.");
    no_key(&net);
}

#[test]
fn an_editor_link_asks_to_sign_in_and_a_bad_file_says_so() {
    let (net, a, b, c) = (Net::with(""), Dir::new("made"), Dir::new("gate"), Dir::new("bad"));
    let mut p = Phone::start_with(&net, &a, landscape(), "");
    p.until("it starts", |p| p.e.is_ready());
    net.fixture(&mut p, "permissions: [{ type: 'anyone', role: 'writer' }]");
    drop(p);
    let mut p = public(&net, &b, "v6-doc", "role=writer&name=Fixture.pdf&mode=edit");
    p.opened("v6-doc");
    p.sees("#readonly-banner");
    assert_eq!(p.attr("#readonly-banner", "data-shared-editor-gate"), "true");
    p.reads("#btn-ask-edit", "Sign in");
    assert!(!p.visible("#btn-make-copy"));
    says(&mut p, "Shared PDF loaded. Sign in to edit and save.");
    // The button signs in, and then the document can be written.
    p.click("#btn-ask-edit");
    p.until("signed in", |p| p.state("auth")["session"]["email"] == ANA || p.state("doc.session")["canEdit"] == true);
    p.until("it can be written", |p| p.state("doc.session")["canEdit"] == true);
    drop(p);
    net.eval("mock.drive.addFile({ id: 'not-pdf', name: 'x.pdf', owner: lib.ANA, data: Buffer.from('hello'), permissions: [{ type: 'anyone', role: 'reader' }] })");
    let mut p = public(&net, &c, "not-pdf", "role=reader");
    p.until("the preview", |p| p.state("doc.public")["preview"] == true);
    p.reads("#drive-status", "Opening public view — no sign-in required.");
}
