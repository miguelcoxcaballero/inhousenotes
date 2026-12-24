//! Several devices with one document open, that meet through Drive alone (tests/driver/).
//! Web tests: tests/v6/e2e 11-two-devices, 17-sync-audit (docs/native/FLOWS.md).
#![cfg(all(feature = "ui", feature = "testapi"))]

mod driver;

use driver::live::together;
use driver::user::*;
use driver::*;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

const DOC: &str = "v6-doc";
const FOR_BEN: &str = "permissions: [{ type: 'user', role: 'writer', emailAddress: 'ben@example.test' }]";

fn green(p: &mut Phone) -> bool { p.is("#save-indicator.saved") }
fn snapshot(p: &mut Phone) -> Value { p.state("doc.session")["snapshot"].clone() }
fn put(net: &Net, dir: &Dir, more: &str) {
    let mut p = Phone::tablet(net, dir);
    net.fixture(&mut p, more);
}
fn editor(net: &Net, dir: &Dir, account: &str) -> Phone {
    let mut p = Phone::link(net, dir, account, DOC);
    p.edit_mode();
    p
}
fn alone(list: &mut [&mut Phone]) { together(list, "everybody listens", |w| w.iter_mut().all(|p| p.state("collab")["mode"] == "Alone")); }
fn same(list: &mut [&mut Phone], live: u64) {
    together(list, &format!("all have {live}"), |w| {
        let want = snapshot(w[0]);
        w.iter_mut().all(|p| p.live() == live && snapshot(p) == want)
    });
}

#[test]
fn two_open_editors_find_each_other_on_their_first_save() {
    let (net, a, b) = (Net::with(""), Dir::new("one"), Dir::new("two"));
    put(&net, &a, "");
    let (mut p, mut q) = (editor(&net, &a, ANA), editor(&net, &b, ANA));
    alone(&mut [&mut p, &mut q]);
    let base = p.live();
    p.ink(310.0);
    driver::live::all_run(&mut [&mut p, &mut q], 700);
    let start = Instant::now();
    q.ink(450.0);
    same(&mut [&mut p, &mut q], base + 2);
    assert!(start.elapsed() < Duration::from_secs(9), "{:?}", start.elapsed());
}

#[test]
fn both_editors_turn_green_and_the_pdf_alone_has_everything() {
    let (net, a, b) = (Net::with(""), Dir::new("one"), Dir::new("two"));
    put(&net, &a, "");
    let (mut p, mut q) = (editor(&net, &a, ANA), editor(&net, &b, ANA));
    alone(&mut [&mut p, &mut q]);
    let base = p.live();
    for round in 0..2 {
        let before = net.revisions(DOC);
        let y = 200.0 + round as f64 * 200.0;
        p.ink(y);
        assert!(!green(&mut p));
        q.ink(y + 60.0);
        assert!(!green(&mut q));
        same(&mut [&mut p, &mut q], base + 2 * (round + 1));
        together(&mut [&mut p, &mut q], "both are green", |w| green(w[0]) && green(w[1]));
        assert!(net.revisions(DOC) > before);
    }
    let want = snapshot(&mut p);
    net.eval(&format!("mock.inject({{ times: Infinity, when: r => r.method === 'GET' && r.url.searchParams.get('alt') === 'media' && !r.url.pathname.includes('{DOC}'), status: 404 }})"));
    let c = Dir::new("reader");
    let mut r = Phone::link(&net, &c, ANA, DOC);
    r.until("the PDF alone has everything", |r| snapshot(r) == want);
}

#[test]
fn who_only_looks_sees_the_first_line_soon() {
    let (net, a, b) = (Net::with(""), Dir::new("ana"), Dir::new("ben"));
    put(&net, &a, FOR_BEN);
    let (mut p, mut q) = (editor(&net, &a, ANA), Phone::link(&net, &b, BEN, DOC));
    alone(&mut [&mut p, &mut q]);
    let base = q.live();
    driver::live::all_run(&mut [&mut p, &mut q], 3000);
    p.ink(310.0);
    let start = Instant::now();
    together(&mut [&mut p, &mut q], "the line", |w| w[1].live() == base + 1);
    assert!(start.elapsed() < Duration::from_secs(8), "{:?}", start.elapsed());
    same(&mut [&mut p, &mut q], base + 1);
}

/// Someone writes without a pause: the other sees lines before it ends.
fn without_a_pause(reader: &str) {
    let (net, a, b) = (Net::with(""), Dir::new("ana"), Dir::new("other"));
    put(&net, &a, if reader == ANA { "" } else { FOR_BEN });
    if reader == ANA {
        // The document was written before, on this device only.
        let mut p = editor(&net, &a, ANA);
        p.ink(180.0);
        p.until("green", green);
        p.leave();
        p.until("gone from the document", |_| net.eval(&format!("return Object.entries(mock.drive.file('{DOC}').properties || {{}}).some(([k, v]) => k.startsWith('ihn6_') && v.split('|').at(-1).includes('l'))")) == true);
        drop(p);
    }
    let (mut p, mut q) = (editor(&net, &a, ANA), Phone::link(&net, &b, reader, DOC));
    alone(&mut [&mut p, &mut q]);
    let base = p.live();
    same(&mut [&mut p, &mut q], base);
    let start = Instant::now();
    let (mut lines, mut seen) = (0, None);
    while start.elapsed() < Duration::from_millis(7500) {
        let (x, y) = (120.0 + 50.0 * (lines % 10) as f64, 280.0 + 22.0 * (lines / 10) as f64);
        p.pen(0, &[(x, y), (x + 20.0, y + 4.0), (x + 40.0, y)]);
        lines += 1;
        driver::live::all_run(&mut [&mut p, &mut q], 70);
        if seen.is_none() && q.live() > base {
            seen = Some(start.elapsed());
        }
    }
    assert!(lines > 10 && seen.is_some(), "{lines} lines, nothing seen meanwhile");
    same(&mut [&mut p, &mut q], base + lines);
}
#[test]
fn who_looks_sees_ink_while_the_other_never_pauses() { without_a_pause(BEN) }
#[test]
fn the_second_device_of_the_owner_sees_ink_while_the_first_never_pauses() { without_a_pause(ANA) }

/// An image takes the same way as the ink, and the PDF has it whoever writes the PDF.
#[test]
fn an_image_pasted_here_is_there_and_in_the_pdf() {
    let (net, a, b) = (Net::with(""), Dir::new("one"), Dir::new("two"));
    put(&net, &a, "");
    let (mut p, mut q) = (editor(&net, &a, ANA), editor(&net, &b, ANA));
    alone(&mut [&mut p, &mut q]);
    let images = |p: &mut Phone| p.cmd("editor.images.list", json!([])).as_array().map_or(0, |l| l.len());
    p.ink(200.0);
    let before = images(&mut p);
    p.deliver(0, (600.0, 400.0), &[("x.png", "image/png", include_bytes!("../../../../icons/inhouse-notes-32.png"))]);
    p.until("an image", |p| images(p) == before + 1);
    for i in 0..4 {
        q.ink(300.0 + 40.0 * i as f64);
        driver::live::all_run(&mut [&mut p, &mut q], 700);
    }
    together(&mut [&mut p, &mut q], "the image is on both", |w| images(w[1]) == before + 1 && w[1].state("doc.session")["imagesMissing"] == 0);
    q.ink(500.0);
    let live = q.live();
    same(&mut [&mut p, &mut q], live);
    together(&mut [&mut p, &mut q], "both are green", |w| green(w[0]) && green(w[1]));
    drop((p, q));
    // Drive's PDF as another file, without any sync file.
    net.eval(&format!("mock.drive.addFile({{ id: 'copy', name: 'copy.pdf', owner: lib.ANA, data: mock.drive.content('{DOC}') }})"));
    let c = Dir::new("copy");
    let mut r = Phone::link(&net, &c, ANA, "copy");
    r.until("all of it", |r| r.live() == live && images(r) == before + 1 && r.state("doc.session")["imagesMissing"] == 0);
}
