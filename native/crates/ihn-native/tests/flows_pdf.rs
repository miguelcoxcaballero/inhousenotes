//! The PDF that is made while somebody writes, and a file of Drive that changes in that moment.
//! Web test: tests/v6/e2e 08-save-reopen (docs/native/FLOWS.md).
#![cfg(all(feature = "ui", feature = "testapi"))]

mod driver;

use driver::user::*;
use driver::*;
use serde_json::{json, Value};

fn put(id: &str) -> String { format!("method: 'PATCH', path: '/upload/drive/v3/files/{id}', query: /uploadType=multipart/") }
fn uploads(net: &Net, id: &str) -> Value { net.eval(&format!("return mock.calls.filter(c => c.method === 'PATCH' && c.path.includes('/upload/drive/v3/files/{id}') && /uploadType=multipart/.test(c.url)).length")) }
fn green(p: &mut Phone) -> bool { p.is("#save-indicator.saved") }
fn snapshot(p: &mut Phone) -> Value { p.state("doc.session")["snapshot"].clone() }
#[track_caller]
fn whole(net: &Net, id: &str, want: &Value) {
    net.eval(&format!("mock.inject({{ times: Infinity, when: r => r.method === 'GET' && r.url.searchParams.get('alt') === 'media' && !r.url.pathname.includes('{id}'), status: 404 }})"));
    let c = Dir::new("reader");
    let mut q = Phone::link(net, &c, ANA, id);
    q.until("the PDF alone has everything", |q| snapshot(q) == *want);
}

/// The paper of the first PDF is still being encoded when the pen lands again.
#[test]
fn a_new_line_drops_the_pdf_whose_paper_is_on_its_way() {
    let (net, a) = (Net::with(""), Dir::new("paper"));
    let mut p = Phone::scene(&net, &a, "template");
    *p.device.paper.lock().unwrap() = Some(vec![]);
    p.ink(240.0);
    p.until("the paper is being encoded", |p| p.device.paper.lock().unwrap().as_ref().is_some_and(|l| !l.is_empty()));
    assert_eq!(p.state("export.pdf")["busy"], true);
    p.ink(420.0);
    assert_eq!(p.state("export.pdf")["busy"], false, "the old PDF goes on under the pen");
    let late = p.device.paper.lock().unwrap().take().unwrap();
    for req in late {
        p.device.answer(req, 0, include_bytes!("white.jpg").to_vec());
    }
    p.run(100);
    assert_eq!((p.state("export.pdf")["log"].clone(), uploads(&net, "scene-template")), (json!([]), json!(0)));
    p.until("green", green);
    assert_eq!(uploads(&net, "scene-template"), 1);
    let mine = snapshot(&mut p);
    drop(p);
    whole(&net, "scene-template", &mine);
}

/// The PDF of a long document is being put together, on a thread that nobody can stop, when the pen lands again.
#[test]
fn a_new_line_drops_the_pdf_that_is_being_put_together() {
    let (net, a) = (Net::with(""), Dir::new("assembly"));
    let mut p = Phone::tablet(&net, &a);
    net.fixture_of(&mut p, "dense-fixture", "");
    drop(p);
    let mut p = Phone::link(&net, &a, ANA, "v6-doc");
    p.edit_mode();
    let mut caught = 0;
    for y in [203.0, 293.0, 383.0] {
        p.ink(y);
        p.until("a PDF is being made", |p| p.state("export.pdf")["busy"] == true || uploads(&net, "v6-doc") != 0);
        if p.state("export.pdf")["busy"] == true {
            let line = p.on_page(0, &[(120.0, y + 36.0), (300.0, y + 36.0)]);
            p.press_at(PEN, line[0]);
            assert_eq!(p.state("export.pdf")["busy"], false, "the old PDF goes on under the pen");
            // Its thread ends while the pen writes: nothing of it is sent.
            p.move_over(PEN, &line, 30);
            p.run(300);
            assert_eq!(uploads(&net, "v6-doc"), 0);
            p.lift(PEN, line[1]);
            caught += 1;
        }
    }
    assert!(caught > 0, "no PDF was caught while it was made");
    p.until("green", green);
    let mine = snapshot(&mut p);
    drop(p);
    whole(&net, "v6-doc", &mine);
}

/// The file changes in Drive just when this device sends its own, and the new one arrives while the pen writes.
fn under_the_pen(stage: &str) {
    let id = "scene-inline-images";
    let (net, a) = (Net::with(""), Dir::new("under"));
    let mut p = Phone::scene(&net, &a, "inline-images");
    let plain = stage == "plain";
    if !plain {
        p.ink(450.0);
        p.until("green", green);
    }
    let live = p.live();
    net.eval(&format!("mock.foreign = {}", if plain { "lib.blankPdf()" } else { "Buffer.from(mock.drive.content('scene-inline-images'))" }));
    net.eval(&format!("mock.inject({{ {}, times: 1, respond: () => {{
        mock.drive.handle({{ method: 'PATCH', url: 'https://www.googleapis.com/upload/drive/v3/files/{id}?uploadType=media', headers: {{ authorization: `Bearer ${{mock.drive.accounts.get(lib.ANA).token}}`, 'content-type': 'application/pdf' }}, body: mock.foreign }});
        return {{ status: 412, headers: {{ 'Content-Type': 'application/json' }}, body: JSON.stringify({{ error: {{ code: 412 }} }}) }}; }} }})", put(id)));
    let broken = if stage == "cut" { "lib.cutSnapshot(mock.foreign)" } else { "mock.foreign" };
    if stage == "cut" {
        assert_eq!(net.eval("const c = lib.cutSnapshot(mock.foreign); return [c.length - mock.foreign.length, c.equals(mock.foreign)]"), json!([0, false]));
    }
    net.eval(&format!("mock.wait = Promise.withResolvers(); mock.arrived = 0; mock.inject({{ method: 'GET', path: '/drive/v3/files/{id}', query: /alt=media/, times: 1, respond: async r => {{
        mock.arrived++; await mock.wait.promise; const a = await mock.drive.handle(r); return {{ ...a, body: {broken} }}; }} }})"));
    p.ink(240.0);
    p.until("the other file is asked for", |_| net.eval("return mock.arrived") == 1);
    let line = p.on_page(0, &[(110.0, 330.0), (175.0, 330.0), (240.0, 335.0)]);
    p.press_at(PEN, line[0]);
    net.eval("mock.wait.resolve()");
    p.until("it waits for the pen", |p| p.state("export.upload")["deferred"] == true);
    p.move_over(PEN, &line, 10);
    assert_eq!(p.state("editor.pen")["active"], true);
    assert!(!p.state("export.upload")["log"].to_string().contains("merge:"), "merged under the pen");
    assert!(!green(&mut p));
    p.lift(PEN, line[2]);
    p.until("both lines", |p| p.live() == live + 2);
    if stage == "cut" {
        // What cannot be read is neither taken for read nor written over.
        p.until("it says so", |p| p.state("doc.save_state")["phase"] == "error");
        assert_eq!(net.eval(&format!("return Buffer.compare(mock.drive.content('{id}'), mock.foreign)")), 0);
    }
    p.until("green", green);
    let log = p.state("export.upload")["log"].to_string();
    assert!(log.contains(if plain { "merge:Plain" } else { "merge:V6" }), "{log}");
    let copies = net.eval("return [...mock.drive.files.values()].filter(f => f.name.endsWith('(recovered Drive version).pdf')).map(f => Buffer.compare(f.revisions.at(-1).data, mock.foreign))");
    assert_eq!(copies, if plain { json!([0]) } else { json!([]) });
    let mine = snapshot(&mut p);
    drop(p);
    whole(&net, id, &mine);
}
#[test]
fn a_plain_pdf_that_arrives_under_the_pen_waits() { under_the_pen("plain") }
#[test]
fn another_version_that_arrives_under_the_pen_waits() { under_the_pen("v6") }
#[test]
fn a_damaged_version_that_arrives_under_the_pen_is_read_again() { under_the_pen("cut") }
