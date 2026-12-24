//! The native app and the last release of the web app at one document: every device updates at its own pace.
//! Web test: tests/v6/e2e 18-mixed-versions (docs/native/FLOWS.md). As that one it needs a checkout of the last
//! release with its build/: `IHN_OLD_ROOT=../release cargo test … --test flows_mixed -- --include-ignored`.
#![cfg(all(feature = "ui", feature = "testapi"))]

mod driver;

use driver::user::*;
use driver::*;
use serde_json::{json, Value};

const DOC: &str = "scene-template";
fn root() -> String { std::fs::canonicalize(std::env::var("IHN_OLD_ROOT").expect("IHN_OLD_ROOT is not set")).unwrap().to_string_lossy().into() }
fn green(p: &mut Phone) -> bool { p.is("#save-indicator.saved") }
fn web(net: &Net, code: &str) -> Value { net.eval(&format!("const web = await lib.web(); {code}")) }
fn open_web(net: &Net, name: &str, id: &str) -> Value { web(net, &format!("return web.open(mock, '{name}', {:?}, '{id}')", root())) }
/// What Drive's PDF alone has: for a new phone and for a new tab of the last release.
fn in_drive(net: &Net) -> [Value; 2] {
    net.eval(&format!("for (const c of ['copy-a', 'copy-b']) mock.drive.addFile({{ id: c, name: 'copy.pdf', owner: lib.ANA, data: mock.drive.content('{DOC}') }})"));
    let c = Dir::new("alone");
    let mut q = Phone::link(net, &c, ANA, "copy-a");
    q.run(300);
    open_web(net, "reader", "copy-b");
    [json!(q.live()), web(net, "return web.live('reader')")]
}

#[test]
#[ignore = "needs IHN_OLD_ROOT"]
fn the_phone_and_the_last_web_release_write_at_the_same_time() {
    let (net, a) = (Net::with(""), Dir::new("phone"));
    let mut p = Phone::scene(&net, &a, "template");
    let version = open_web(&net, "old", DOC);
    assert_ne!(version, ihn_native::assets::version());
    let base = p.live();
    for y in [200.0, 260.0, 320.0, 420.0] {
        web(&net, "return web.stroke('old')");
        p.ink(y);
    }
    p.until("all lines here", |p| p.live() == base + 8);
    p.until("all lines there", |p| {
        p.run(200);
        web(&net, "return web.live('old')") == base + 8
    });
    p.until("green there", |p| {
        p.run(200);
        web(&net, "return web.green('old')") == true
    });
    p.until("green here", green);
    assert_eq!(in_drive(&net), [json!(base + 8), json!(base + 8)]);
}

#[test]
#[ignore = "needs IHN_OLD_ROOT"]
fn lines_of_the_last_web_release_written_offline_join_the_pdf_of_the_phone() {
    let (net, a) = (Net::with(""), Dir::new("phone"));
    net.eval("lib.addScene(mock, 'template')");
    open_web(&net, "old", DOC);
    let base = web(&net, "const n = await web.live('old'); await web.stroke('old'); return n").as_u64().unwrap();
    net.eval("const web = await lib.web(); for (let i = 0; i < 300 && !await web.green('old'); i++) await new Promise(r => setTimeout(r, 200)); if (!await web.green('old')) throw Error('not green')");
    web(&net, "await web.offline('old', true); for (let i = 0; i < 3; i++) await web.stroke('old')");
    let mut p = Phone::link(&net, &a, ANA, DOC);
    p.edit_mode();
    let before = net.revisions(DOC);
    p.ink(320.0);
    // The tab without a connection may count as the one that writes the PDF: leaving takes the turn.
    p.leave();
    p.until("the PDF of the phone", |_| net.revisions(DOC) > before);
    web(&net, "await web.offline('old', false)");
    drop(p);
    let mut p = Phone::link(&net, &a, ANA, DOC);
    p.until("every line", |p| p.live() as u64 == base + 5);
    p.until("every line there", |p| {
        p.run(200);
        web(&net, "return web.live('old')") == base + 5
    });
    p.until("green there", |p| {
        p.run(200);
        web(&net, "return web.green('old')") == true
    });
    assert_eq!(in_drive(&net), [json!(base + 5), json!(base + 5)]);
}

#[test]
#[ignore = "needs IHN_OLD_ROOT"]
fn lines_of_the_phone_written_offline_join_the_pdf_of_the_last_web_release() {
    let (net, a) = (Net::with(""), Dir::new("phone"));
    let mut p = Phone::scene(&net, &a, "template");
    let base = p.live();
    p.ink(200.0);
    p.until("green", green);
    // Only this phone has no connection.
    p.device.offline.store(true, std::sync::atomic::Ordering::Relaxed);
    p.e.lifecycle(5, 0.0, 0.0, 0.0, "");
    for y in [260.0, 320.0, 420.0] {
        p.ink(y);
    }
    p.until("on the disk", |p| p.state("doc.session")["uncommitted"] == 0);
    p.leave();
    open_web(&net, "old", DOC);
    let before = net.revisions(DOC);
    web(&net, "return web.stroke('old')");
    p.until_in(150, "the PDF of the web", |_| net.revisions(DOC) > before);
    p.device.offline.store(false, std::sync::atomic::Ordering::Relaxed);
    p.e.lifecycle(4, 0.0, 0.0, 0.0, "");
    p.until("every line there", |p| {
        p.run(200);
        web(&net, "return web.live('old')") == base + 5
    });
    p.until("nothing waits", |p| p.count("#drive-home .document-sync-status") == 0);
    p.until("green there", |p| {
        p.run(200);
        web(&net, "return web.green('old')") == true
    });
    assert_eq!(in_drive(&net), [json!(base + 5), json!(base + 5)]);
}
