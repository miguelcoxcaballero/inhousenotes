//! Ink that is seen while somebody else writes it: windows of the app on one store and the frames between them
//! (tests/driver/live.rs). The same frames travel between two devices over the direct connection (flows_peer.rs).
//! Web tests: tests/v6/e2e 11-two-devices (docs/native/FLOWS.md).
#![cfg(all(feature = "ui", feature = "testapi"))]

mod driver;

use driver::live::*;
use driver::user::*;
use driver::*;
use ihn_app::abi::ev;
use serde_json::{json, Value};
use std::time::{SystemTime, UNIX_EPOCH};

const DOC: &str = "v6-doc";

fn desk(net: &Net, dir: &Dir) -> Phone {
    let mut p = Phone::tablet(net, dir);
    net.fixture(&mut p, "");
    window(net, dir, DOC, true, Some(p))
}
/// A window with the document.
fn window(net: &Net, dir: &Dir, id: &str, edit: bool, home: Option<Phone>) -> Phone {
    drop(home);
    let mut p = Phone::link(net, dir, ANA, id);
    p.until("it is shared", |p| p.state("collab")["active"] == true);
    if edit {
        p.edit_mode();
    }
    p
}
fn live(p: &mut Phone) -> Vec<Value> { p.cmd("collab.live", json!([])).as_array().unwrap().clone() }
/// How many points the lines have that others are writing now.
fn lines(p: &mut Phone) -> Vec<u64> {
    let mut n: Vec<u64> = live(p).iter().filter(|l| l["ended"] == false).map(|l| l["points"].as_u64().unwrap()).collect();
    n.sort();
    n
}
fn snapshot(p: &mut Phone) -> Value { p.state("doc.session")["snapshot"].clone() }
/// The pen at `x`, 250 of page 0.
fn tip(p: &mut Phone, action: u8, x: f64) { pen_at(p, action, x, 250.0) }
fn pen_at(p: &mut Phone, action: u8, x: f64, y: f64) {
    let (x, y) = p.at(0, x, y);
    p.send(action, PEN, 2, if action == MOVE { -1 } else { 0 }, (action != UP) as u32, &[(x, y, if action == UP { 0.0 } else { 0.6 })]);
}
fn kinds(frames: &[Vec<u8>], of: &[u8]) -> Vec<u8> { frames.iter().map(|f| f[0]).filter(|k| of.contains(k)).collect() }

#[test]
fn a_line_is_seen_from_its_first_point_by_whoever_comes() {
    let (net, a) = (Net::new(), Dir::new("first"));
    let mut p = desk(&net, &a);
    let wire = Wire::new(&a, ANA, DOC);
    let base = p.live();
    tip(&mut p, DOWN, 100.0);
    for x in (104..=180).step_by(4) {
        tip(&mut p, MOVE, x as f64);
        p.turn();
    }
    p.run(100);
    assert_eq!(kinds(&wire.heard(), &[INK_BEGIN, INK_POINTS]), [0u8; 0], "nobody is there to see it");
    let mut q = window(&net, &a, DOC, false, None);
    together(&mut [&mut p, &mut q], "21 points", |w| lines(w[1]) == [21]);
    tip(&mut p, MOVE, 184.0);
    together(&mut [&mut p, &mut q], "22 points", |w| lines(w[1]) == [22]);
    assert_eq!(q.live(), base);
    // A third comes while the pen stands still.
    let mut r = window(&net, &a, DOC, false, None);
    together(&mut [&mut p, &mut q, &mut r], "22 points", |w| lines(w[2]) == [22] && lines(w[1]) == [22]);
    tip(&mut p, MOVE, 188.0);
    together(&mut [&mut p, &mut q, &mut r], "23 points", |w| lines(w[1]) == [23] && lines(w[2]) == [23]);
    tip(&mut p, UP, 188.0);
    together(&mut [&mut p, &mut q, &mut r], "the stroke", |w| w[1].live() == base + 1 && w[2].live() == base + 1 && live(w[1]).is_empty() && live(w[2]).is_empty());
    let want = snapshot(&mut p);
    together(&mut [&mut p, &mut q, &mut r], "the same document", |w| snapshot(w[1]) == want && snapshot(w[2]) == want);
}

#[test]
fn two_writers_of_one_millisecond_keep_their_lines_apart() {
    let (net, a) = (Net::new(), Dir::new("ms"));
    let mut p = desk(&net, &a);
    let mut q = window(&net, &a, DOC, true, None);
    let mut r = window(&net, &a, DOC, false, None);
    all_run(&mut [&mut p, &mut q, &mut r], 600);
    let ms = || SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis();
    let mut met = false;
    for _ in 0..60 {
        let base = r.live();
        let (x, y) = (p.at(0, 90.0, 250.0), q.at(0, 510.0, 250.0));
        while (SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_micros() % 1000) > 60 {}
        let start = ms();
        p.send(DOWN, PEN, 2, 0, 1, &[(x.0, x.1, 0.6)]);
        q.send(DOWN, PEN, 2, 0, 1, &[(y.0, y.1, 0.6)]);
        met = start == ms();
        together(&mut [&mut p, &mut q, &mut r], "two dots", |w| lines(w[2]) == [1, 1]);
        if met {
            tip(&mut p, MOVE, 105.0);
            together(&mut [&mut p, &mut q, &mut r], "one grows", |w| lines(w[2]) == [1, 2]);
            for x in [520.0, 530.0] {
                tip(&mut q, MOVE, x);
                all_run(&mut [&mut p, &mut q, &mut r], 40);
            }
            together(&mut [&mut p, &mut q, &mut r], "both grow", |w| lines(w[2]) == [2, 3]);
        }
        tip(&mut q, UP, 530.0);
        together(&mut [&mut p, &mut q, &mut r], "one ends", |w| lines(w[2]).len() == 1);
        tip(&mut p, UP, 120.0);
        together(&mut [&mut p, &mut q, &mut r], "both are strokes", |w| live(w[2]).is_empty() && w[2].live() == base + 2 && w[0].live() == base + 2);
        if met {
            break;
        }
    }
    assert!(met, "never two contacts in one millisecond");
    together(&mut [&mut p, &mut q, &mut r], "the same document", |w| snapshot(w[0]) == snapshot(w[1]));
}

/// The frames of one line, seen from outside, come to another device in another order.
#[test]
fn the_end_comes_late_and_the_begin_comes_twice() {
    let (net, a, b) = (Net::new(), Dir::new("record"), Dir::new("replay"));
    let mut p = desk(&net, &a);
    let mut q = window(&net, &a, DOC, false, None);
    all_run(&mut [&mut p, &mut q], 600);
    // What it writes stays off Drive.
    p.device.offline.store(true, std::sync::atomic::Ordering::Relaxed);
    q.device.offline.store(true, std::sync::atomic::Ordering::Relaxed);
    let wire = Wire::new(&a, ANA, DOC);
    let base = p.live();
    tip(&mut p, DOWN, 90.0);
    all_run(&mut [&mut p, &mut q], 60);
    tip(&mut p, MOVE, 105.0);
    all_run(&mut [&mut p, &mut q], 60);
    tip(&mut p, MOVE, 120.0);
    all_run(&mut [&mut p, &mut q], 60);
    tip(&mut p, UP, 120.0);
    together(&mut [&mut p, &mut q], "the stroke", |w| w[1].live() == base + 1 && w[0].state("doc.session")["uncommitted"] == 0);
    all_run(&mut [&mut p, &mut q], 200);
    let heard = wire.heard();
    let of = |k: u8| heard.iter().filter(|f| f[0] == k).cloned().collect::<Vec<_>>();
    let (begin, points, end, batch) = (of(INK_BEGIN), of(INK_POINTS), of(INK_END), of(BATCH));
    assert_eq!((begin.len(), end.len()), (1, 1));
    assert!(points.len() == 3 && !batch.is_empty(), "{:?}", kinds(&heard, &[0x10, 0x11, 0x12, 3]));
    drop((p, q));

    let mut r = Phone::link(&net, &b, ANA, DOC);
    r.until("it is shared", |p| p.state("collab")["active"] == true);
    assert_eq!(r.live(), base);
    let wire = Wire::new(&b, ANA, DOC);
    wire.say(&begin[0]);
    wire.say(&points[0]);
    wire.say(&points[1]);
    r.until("two points", |r| lines(r) == [2]);
    wire.say(&begin[0]);
    r.run(100);
    assert_eq!(lines(&mut r), [2], "the second begin took the line away");
    wire.say(&points[2]);
    r.until("three points", |r| lines(r) == [3]);
    for b in &batch {
        wire.say(b);
    }
    r.until("the stroke", |r| r.live() == base + 1);
    assert_eq!(live(&mut r).len(), 1);
    wire.say(&end[0]);
    let start = std::time::Instant::now();
    r.until("the line over the page is gone", |r| live(r).is_empty());
    assert!(start.elapsed().as_millis() < 2000);
}

#[test]
fn a_lift_sends_the_last_points_before_the_end() {
    let (net, a) = (Net::new(), Dir::new("lift"));
    let mut p = desk(&net, &a);
    let mut q = window(&net, &a, DOC, false, None);
    all_run(&mut [&mut p, &mut q], 600);
    let wire = Wire::new(&a, ANA, DOC);
    let base = p.live();
    tip(&mut p, DOWN, 90.0);
    together(&mut [&mut p, &mut q], "one point", |w| lines(w[1]) == [1]);
    tip(&mut p, MOVE, 105.0);
    together(&mut [&mut p, &mut q], "two points", |w| lines(w[1]) == [2]);
    // No frame between these.
    tip(&mut p, MOVE, 120.0);
    tip(&mut p, MOVE, 135.0);
    tip(&mut p, UP, 150.0);
    together(&mut [&mut p, &mut q], "the stroke", |w| w[1].live() == base + 1);
    // Offset and count of each packet of points.
    let order: Vec<(u8, u8)> = wire.heard().iter().filter(|f| f[0] == INK_POINTS || f[0] == INK_END).map(|f| if f[0] == INK_END { (0, 0) } else { (f[9], f[10]) }).collect();
    assert_eq!(order.last(), Some(&(0, 0)), "{order:?}");
    let mut next = 0;
    for (from, n) in &order[..order.len() - 1] {
        assert_eq!(*from, next, "{order:?}");
        next += n;
    }
    assert_eq!(next, 5, "{order:?}");
    together(&mut [&mut p, &mut q], "the same document", |w| snapshot(w[0]) == snapshot(w[1]));
}

#[test]
fn whoever_comes_late_gets_4097_points_and_the_writer_paints_nothing() {
    let (net, a) = (Net::new(), Dir::new("late"));
    let mut p = desk(&net, &a);
    let wire = Wire::new(&a, ANA, DOC);
    let base = p.live();
    let at = |n: u32| (120.0 + n as f64 / 8.0, 356.0 + (n as f64 / 12.0).sin() * 11.0);
    pen_at(&mut p, DOWN, 120.0, 356.0);
    for i in (1..=4096).step_by(32) {
        let list: Vec<_> = (0..32).map(|k| at(i + k)).collect();
        let list: Vec<_> = p.on_page(0, &list).into_iter().map(|(x, y)| (x, y, 0.5 + 0.3 * (i as f32 / 23.0).sin())).collect();
        p.batch(MOVE, PEN, 2, -1, 1, &list, 0.5);
        p.turn();
    }
    let mut readers: Vec<Phone> = vec![];
    let mut frames = Value::Null;
    for i in 0..2 {
        readers.push(window(&net, &a, DOC, false, None));
        let mut all: Vec<&mut Phone> = std::iter::once(&mut p).chain(readers.iter_mut()).collect();
        together(&mut all, "4097 points", |w| w[1..].iter_mut().all(|q| lines(q) == [4097]));
        let now = p.state("editor.pen")["frames"].clone();
        if i > 0 {
            assert_eq!(now, frames, "the writer painted");
        }
        frames = now;
    }
    let sizes: Vec<usize> = wire.heard().iter().filter(|f| f[0] == INK_POINTS).map(|f| f.len()).collect();
    assert!(sizes.len() == 4 && sizes.iter().all(|n| *n <= 60 << 10), "{sizes:?}");
    pen_at(&mut p, UP, at(4096).0, at(4096).1);
    let mut all: Vec<&mut Phone> = std::iter::once(&mut p).chain(readers.iter_mut()).collect();
    together(&mut all, "the stroke", |w| w[1..].iter_mut().all(|q| q.live() == base + 1 && live(q).is_empty()));
    together(&mut all, "the same document", |w| snapshot(w[0]) == snapshot(w[1]) && snapshot(w[0]) == snapshot(w[2]));
}

#[test]
fn a_whole_copy_is_sent_once_after_the_lift() {
    let (net, a) = (Net::new(), Dir::new("copy"));
    let mut p = desk(&net, &a);
    let wire = Wire::new(&a, ANA, DOC);
    let base = p.live();
    tip(&mut p, DOWN, 100.0);
    // Somebody who has nothing asks three times for everything.
    for _ in 0..3 {
        wire.say(&[2, 0]);
    }
    p.run(100);
    tip(&mut p, MOVE, 180.0);
    let mut heard = vec![];
    p.until("live points", |_| {
        heard.extend(wire.heard());
        !kinds(&heard, &[INK_POINTS]).is_empty()
    });
    p.run(200);
    heard.extend(wire.heard());
    assert_eq!(kinds(&heard, &[SNAPSHOT]), [0u8; 0], "a whole document under the pen");
    tip(&mut p, UP, 180.0);
    p.until("the copy", |_| {
        heard.extend(wire.heard());
        !kinds(&heard, &[SNAPSHOT]).is_empty()
    });
    let copy = heard.iter().find(|f| f[0] == SNAPSHOT).unwrap().clone();
    let body = &copy[1 + copy[1..].iter().position(|b| b & 128 == 0).unwrap() + 1..];
    let hash = body.iter().fold(0x6c62272e07bb014262b821756295c58d_u128, |h, b| (h ^ *b as u128).wrapping_mul(0x1000000000000000000013b));
    assert_eq!((p.live(), snapshot(&mut p)), (base + 1, json!(format!("{hash:032x}"))));
    p.run(500);
    heard.extend(wire.heard());
    assert_eq!(kinds(&heard, &[SNAPSHOT]).len(), 1);
}

#[test]
fn alone_the_journal_is_sent_and_a_second_window_goes_on() {
    let (net, a) = (Net::new(), Dir::new("alone"));
    let mut p = desk(&net, &a);
    let wire = Wire::new(&a, ANA, DOC);
    let base = p.live();
    p.ink(200.0);
    let mut heard = vec![];
    p.until("the stroke is told", |_| {
        heard.extend(wire.heard());
        !kinds(&heard, &[BATCH]).is_empty()
    });
    assert_eq!(kinds(&heard, &[PRESENCE]), [0u8; 0]);
    let mut q = window(&net, &a, DOC, true, None);
    assert_eq!(q.live(), base + 1);
    p.ink(300.0);
    together(&mut [&mut p, &mut q], "the second stroke", |w| w[1].live() == base + 2);
    p.until("who is there", |_| {
        heard.extend(wire.heard());
        !kinds(&heard, &[PRESENCE]).is_empty()
    });
    // One of them talks to Drive; when it goes the other one takes over.
    assert_eq!((p.state("collab")["leader"].clone(), q.state("collab")["leader"].clone()), (json!(true), json!(false)));
    drop(p);
    q.until("the other leads", |q| q.state("collab")["leader"] == true);
    q.ink(400.0);
    q.until("sent", |q| q.state("collab")["unsealed"] == 0 && q.state("doc.session")["uncommitted"] == 0);
    let c = Dir::new("fresh");
    let mut r = Phone::link(&net, &c, ANA, DOC);
    r.until("all three", |r| r.live() == base + 3);
}

#[test]
fn a_line_from_elsewhere_is_painted_alone_on_a_dense_page() {
    watched();
    let (net, a) = (Net::new(), Dir::new("dense"));
    net.eval("lib.addScene(mock, 'dense-page', { title: 'Dense.pdf' })");
    let id = "scene-dense-page";
    let mut p = Phone::link(&net, &a, ANA, id);
    p.edit_mode();
    let mut q = window(&net, &a, id, false, None);
    together(&mut [&mut p, &mut q], "both have it", |w| snapshot(w[0]) == snapshot(w[1]) && w[1].is(r#"canvas.page-canvas[data-page="0"][data-has-page-draw="1"]"#));
    all_run(&mut [&mut p, &mut q], 500);
    let base = q.live();
    assert!(base > 2000);
    let key = q.canvas(r#"canvas.page-canvas[data-page="0"]"#);
    let part = |q: &Phone| q.raster.as_ref().unwrap().part(key, [110, 240, 60, 20]);
    let before = (part(&q), q.raster.as_ref().unwrap().wipes(key));
    p.pen(0, &[(100.0, 250.0), (140.0, 250.0), (180.0, 250.0)]);
    together(&mut [&mut p, &mut q], "the line is there", |w| w[1].live() == base + 1 && part(w[1]) != before.0);
    assert_eq!(q.raster.as_ref().unwrap().wipes(key), before.1, "the whole page was painted");
    p.click("#btn-undo");
    together(&mut [&mut p, &mut q], "the old pixels", |w| w[1].live() == base && part(w[1]) == before.0);
    p.key("y", ev::CTRL);
    together(&mut [&mut p, &mut q], "the line again", |w| w[1].live() == base + 1 && part(w[1]) != before.0);
    // The eraser of the other is seen while it moves.
    let line = part(&q);
    p.click("#btn-eraser");
    let way = p.on_page(0, &[(125.0, 250.0), (160.0, 250.0)]);
    p.press_at(PEN, way[0]);
    p.move_over(PEN, &way, 2);
    together(&mut [&mut p, &mut q], "it erases", |w| w[1].state("collab")["erasing"] == 1 && part(w[1]) != line);
    assert_eq!(q.live(), base + 1);
    p.lift(PEN, way[1]);
    together(&mut [&mut p, &mut q], "erased", |w| w[1].live() < base + 1 && w[1].state("collab")["erasing"] == 0);
    p.click("#btn-undo");
    together(&mut [&mut p, &mut q], "undone", |w| part(w[1]) == line && snapshot(w[0]) == snapshot(w[1]));
}

#[test]
fn ink_that_arrives_under_the_pen_stays_when_the_pen_lifts() {
    watched();
    let (net, a) = (Net::new(), Dir::new("arrive"));
    let mut p = desk(&net, &a);
    let mut q = window(&net, &a, DOC, true, None);
    let base = p.live();
    p.has(r#"canvas.page-canvas[data-page="0"][data-has-page-draw="1"]"#);
    let ink = |p: &mut Phone| (p.height(0, 140.0, 243.0, 257.0), p.height(0, 415.0, 333.0, 347.0));
    let before = ink(&mut p);
    tip(&mut p, DOWN, 100.0);
    tip(&mut p, MOVE, 180.0);
    q.pen(0, &[(380.0, 340.0), (415.0, 340.0), (450.0, 340.0)]);
    together(&mut [&mut p, &mut q], "the other line", |w| w[0].live() == base + 1);
    tip(&mut p, UP, 180.0);
    together(&mut [&mut p, &mut q], "both lines", |w| w[0].live() == base + 2 && snapshot(w[0]) == snapshot(w[1]));
    together(&mut [&mut p, &mut q], "both are painted", |w| ink(w[0]).0 > before.0 + 1.0 && ink(w[0]).1 > before.1 + 1.0);
}

/// A lot arrives while the pen writes: it waits for a pause, and the line of this device is on its disk at once.
fn much_arrives(kind: u8, what: &str) {
    let (net, a) = (Net::new(), Dir::new(what));
    let mut p = Phone::tablet(&net, &a);
    let body = p.cmd(&format!("doc.session.{what}"), json!([]));
    let body = ihn_core::codec::b64_decode(body.as_str().unwrap().as_bytes()).unwrap();
    assert_eq!(p.cmd("doc.create.new", json!({"folder": "", "name": "Local"})), true);
    p.until("it is shared", |p| p.state("collab")["active"] == true);
    p.has(r#"canvas.page-canvas[data-page="0"]"#);
    p.edit_mode();
    let id = p.state("doc.session")["docId"].as_str().unwrap().to_string();
    let wire = Wire::new(&a, ANA, &id);
    let mut frame = if kind == BATCH { vec![kind, 1] } else { vec![kind] };
    let mut n = body.len();
    while n > 127 {
        frame.push(n as u8 & 127 | 128);
        n >>= 7;
    }
    frame.push(n as u8);
    frame.extend(body);
    tip(&mut p, DOWN, 100.0);
    tip(&mut p, MOVE, 130.0);
    for _ in 0..3 {
        wire.say(&frame);
    }
    p.run(400);
    tip(&mut p, MOVE, 180.0);
    assert_eq!(p.state("doc.session")["pages"], 1);
    p.run(300);
    tip(&mut p, UP, 180.0);
    p.run(70);
    let s = p.state("doc.session");
    assert_eq!((&s["pages"], &s["live"]), (&json!(1), &json!(1)), "it did not wait for a pause");
    p.until("everything", |p| p.live() == 1604);
    let s = p.state("doc.session");
    assert_eq!((&s["pages"], &s["uncommitted"]), (&json!(4), &json!(0)));
}
#[test]
fn a_whole_document_arrives_while_the_pen_writes() { much_arrives(SNAPSHOT, "dense-fixture") }
#[test]
fn a_large_batch_arrives_while_the_pen_writes() { much_arrives(BATCH, "dense-batch") }
