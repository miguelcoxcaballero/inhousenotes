//! The ink under the pen of the real app, looked at on the canvases (tests/driver/raster.rs).
//! Web tests: tests/v6/e2e 04d-pen-pressure, 05-pages, internal-editor-view (docs/native/FLOWS.md).
#![cfg(all(feature = "ui", feature = "testapi"))]

mod driver;

use driver::user::*;
use driver::*;
use ihn_app::abi::ev;
use ihn_native::engine::Options;
use ihn_native::ui::Viewport;
use serde_json::{json, Value};

const TILE: &str = r#".page-wrapper[data-page="0"] canvas.pen-tile"#;
const CURSOR: &str = r#".page-wrapper[data-page="0"] canvas.cursor-overlay"#;

fn screen(dpr: f32, h: f32) -> Options { Options { viewport: Viewport { w: 1280.0, h, dpr, safe: [0.0; 4] }, ..Options::default() } }

/// The document of the web tests on a screen of `dpr`, with its canvases drawn.
fn open(net: &Net, dir: &Dir, dpr: f32, h: f32, kind: &str) -> Phone {
    watched();
    let mut p = Phone::of(net, dir, screen(dpr, h), ANA);
    net.fixture_of(&mut p, kind, "");
    assert_eq!(p.cmd("doc.open.open", json!({"id": "v6-doc", "name": "Fixture.pdf"})), true);
    p.opened("v6-doc");
    p
}
fn paper(net: &Net, dir: &Dir) -> (Phone, u64) {
    let mut p = open(net, dir, 1.0, 800.0, "fixture");
    p.edit_mode();
    p.has(r#"canvas.page-canvas[data-page="0"][data-has-page-draw="1"]"#);
    let base = p.live();
    (p, base)
}
fn is_live(p: &mut Phone, n: u64) { p.until(&format!("{n} items"), |p| p.live() == n); }
fn pen(p: &mut Phone) -> Value { p.state("editor.pen") }
fn points(p: &mut Phone) -> u64 { pen(p)["points"].as_u64().unwrap() }
fn rows(p: &mut Phone) -> Vec<Value> { p.state("editor.pages")["rows"].as_array().unwrap().clone() }
/// One event of the pen whose samples have the places `list` of page 0; `step` ms between them.
fn event(p: &mut Phone, action: u8, list: &[(f64, f64)], pressure: f32, step: f64) {
    let at: Vec<_> = p.on_page(0, list).into_iter().map(|(x, y)| (x, y, if action == UP { 0.0 } else { pressure })).collect();
    p.batch(action, PEN, 2, if action == MOVE { -1 } else { 0 }, (action != UP) as u32, &at, step);
}
/// A new process on the same files shows the same document.
fn again(net: &Net, dir: &Dir, mut p: Phone) -> Phone {
    p.until("its version", |p| p.state("doc.versions")["captures"].as_u64() > Some(0));
    p.until("on the disk", |p| p.state("doc.session")["uncommitted"] == 0);
    let want = p.state("doc.session")["snapshot"].clone();
    drop(p);
    let mut p = Phone::link(net, dir, ANA, "v6-doc");
    assert_eq!(p.state("doc.session")["snapshot"], want);
    p.until("drawn", |p| rows(p)[0]["drawn"] == true);
    p.run(100);
    p
}

#[test]
fn the_width_follows_the_pressure_a_little() {
    let (net, a) = (Net::new(), Dir::new("width"));
    let (mut p, base) = paper(&net, &a);
    for (y, f) in [(260.0, 0.12), (340.0, 0.9)] {
        event(&mut p, DOWN, &[(120.0, y)], f, 1.0);
        for i in 1..29 {
            event(&mut p, MOVE, &[(120.0 + i as f64 * 10.0, y)], f + 0.05 * (i as f32).sin(), 1.0);
            p.run(4);
        }
        event(&mut p, UP, &[(400.0, y)], 0.0, 1.0);
    }
    is_live(&mut p, base + 2);
    p.run(100);
    let (light, heavy) = (p.height(0, 260.0, 250.0, 270.0), p.height(0, 260.0, 330.0, 350.0));
    assert!(light > 0.0 && heavy >= light && heavy - light < 1.5, "{light} {heavy}");
}

#[test]
fn the_history_of_an_event_is_drawn_in_one_frame_with_its_bend() {
    let (net, a) = (Net::new(), Dir::new("bend"));
    let (mut p, base) = paper(&net, &a);
    event(&mut p, DOWN, &[(180.0, 400.0)], 0.5, 1.0);
    p.run(50);
    let before = pen(&mut p)["frames"].as_u64().unwrap();
    event(&mut p, MOVE, &[(220.0, 320.0), (250.0, 320.0), (280.0, 320.0), (310.0, 320.0), (340.0, 320.0), (380.0, 400.0)], 0.5, 1.0);
    p.turn();
    let after = pen(&mut p);
    assert_eq!((after["frames"].as_u64().unwrap() - before, after["points"].as_u64()), (1, Some(7)));
    // It is on the screen before the pen is lifted.
    assert!(p.inked(0, 280.0, 320.0));
    event(&mut p, UP, &[(380.0, 400.0)], 0.0, 1.0);
    is_live(&mut p, base + 1);
    p.run(100);
    assert!(p.height(0, 280.0, 310.0, 330.0) > 0.0);
    assert_eq!(p.height(0, 280.0, 390.0, 410.0), 0.0);
}

#[test]
fn live_ink_stays_under_the_pen_and_becomes_part_of_the_page() {
    let (net, a) = (Net::new(), Dir::new("live"));
    let (mut p, base) = paper(&net, &a);
    let y = 340.0;
    // The surface exists before the first contact.
    p.has(TILE);
    assert!(!p.visible(TILE));
    event(&mut p, DOWN, &[(120.0, y)], 0.5, 1.0);
    p.until("the first dot", |p| p.ink_on(TILE, 0, 120.0, y));
    let go = |p: &mut Phone, from: u32, to: u32| {
        for x in (from..=to).step_by(4) {
            event(p, MOVE, &[(x as f64, y)], 0.5 + 0.35 * (x as f32 / 6.0).sin(), 1.0);
            p.run(4);
        }
    };
    go(&mut p, 124, 172);
    p.until("under the pen", |p| p.ink_on(TILE, 0, 156.0, y));
    assert_eq!(p.height(0, 156.0, 335.0, 345.0), 0.0, "still in the preview only");
    go(&mut p, 176, 260);
    p.until("under the pen", |p| p.ink_on(TILE, 0, 252.0, y));
    assert!(p.height(0, 156.0, 335.0, 345.0) > 0.0, "the old part is on the page");
    // One jump longer than the small surface: the big one takes over, for this frame only.
    go(&mut p, 540, 540);
    p.until("the big surface", |p| p.visible(CURSOR) && !p.visible(TILE));
    assert!(p.inked(0, 400.0, y));
    go(&mut p, 544, 544);
    p.until("the small surface", |p| p.visible(TILE) && !p.visible(CURSOR));
    p.until("under the pen", |p| p.ink_on(TILE, 0, 543.0, y));
    assert!(p.height(0, 470.0, 335.0, 345.0) > 0.0);
    event(&mut p, UP, &[(548.0, y)], 0.0, 1.0);
    is_live(&mut p, base + 1);
    p.run(60);
    for x in [128.0, 156.0, 196.0, 212.0, 252.0, 310.0, 470.0, 540.0] {
        assert!(p.height(0, x, 335.0, 345.0) > 0.0, "{x}");
    }
    event(&mut p, DOWN, &[(580.0, y)], 0.5, 1.0);
    p.until("a dot", |p| p.ink_on(TILE, 0, 580.0, y));
    event(&mut p, UP, &[(580.0, y)], 0.0, 1.0);
    p.until("the surface rests", |p| !p.visible(TILE));
    assert!(p.height(0, 580.0, 335.0, 345.0) > 0.0);
    is_live(&mut p, base + 2);
    // The next contact comes before the frame that would clear the last one.
    event(&mut p, DOWN, &[(600.0, y)], 0.6, 1.0);
    event(&mut p, UP, &[(600.0, y)], 0.0, 1.0);
    event(&mut p, DOWN, &[(630.0, y)], 0.6, 1.0);
    p.run(80);
    assert!(p.ink_on(TILE, 0, 630.0, y));
    event(&mut p, UP, &[(630.0, y)], 0.0, 1.0);
    is_live(&mut p, base + 4);
    for x in [600.0, 630.0] {
        assert!(p.height(0, x, 335.0, 345.0) > 0.0, "{x}");
    }
}

#[test]
fn a_contact_of_4097_samples_keeps_them_all_and_the_next_starts_anew() {
    let (net, a) = (Net::new(), Dir::new("long"));
    let (mut p, base) = paper(&net, &a);
    let at = |n: u32| (120.0 + n as f64 / 8.0, 356.0 + (n as f64 / 12.0).sin() * 11.0);
    let before = pen(&mut p)["frames"].as_u64().unwrap();
    event(&mut p, DOWN, &[at(0)], 0.5, 1.0);
    p.turn();
    for i in (1..=4096).step_by(32) {
        let list: Vec<_> = (0..32).map(|k| at(i + k)).collect();
        event(&mut p, MOVE, &list, if i < 128 { 0.5 } else { 0.5 + 0.35 * (i as f32 / 23.0).sin() }, 0.5);
        p.run(17);
    }
    let held = pen(&mut p);
    assert_eq!((&held["active"], &held["points"]), (&json!(true), &json!(4097)));
    assert!(held["frames"].as_u64().unwrap() - before > 100);
    for x in [140.0, 320.0, 570.0] {
        assert!(p.height(0, x, 330.0, 380.0) > 0.0, "{x}");
    }
    event(&mut p, UP, &[at(4096)], 0.0, 1.0);
    p.pen(0, &[(200.0, 425.0), (280.0, 425.0)]);
    is_live(&mut p, base + 2);
    p.run(50);
    assert!(p.height(0, 630.0, 330.0, 380.0) > 0.0 && p.height(0, 240.0, 415.0, 435.0) > 0.0);
}

#[test]
fn a_release_beside_the_page_and_one_that_never_came() {
    let (net, a) = (Net::new(), Dir::new("release"));
    let (mut p, base) = paper(&net, &a);
    let at = p.on_page(0, &[(120.0, 340.0), (220.0, 340.0), (260.0, 340.0)]);
    // Lifted over the toolbar's empty side: the line ends there.
    p.press_at(PEN, at[0]);
    p.move_over(PEN, &at[..2], 3);
    p.lift(PEN, (20.0, 400.0));
    is_live(&mut p, base + 1);
    assert_eq!(p.state("editor.input")["contact"], false);
    // Hovering and panning take no samples.
    let frames = |p: &mut Phone| (pen(p)["frames"].clone(), p.state("editor.input")["events"].clone());
    let idle = frames(&mut p);
    for i in 0..60 {
        p.send(HOVER, PEN, 2, -1, 0, &[(at[0].0 + i as f64, at[0].1, 0.0)]);
        p.turn();
    }
    assert_eq!(pen(&mut p)["frames"], idle.0);
    // The pen is gone without a release: the first hover ends the line, once.
    let at2 = p.on_page(0, &[(140.0, 400.0), (220.0, 400.0), (260.0, 400.0)]);
    p.press_at(PEN, at2[0]);
    p.move_over(PEN, &at2[..2], 3);
    for i in 0..20 {
        p.send(HOVER, PEN, 2, -1, 0, &[(at2[2].0 + i as f64, at2[2].1, 0.0)]);
        p.turn();
    }
    is_live(&mut p, base + 2);
    p.run(300);
    assert_eq!(p.live(), base + 2);
    assert!(p.height(0, 180.0, 395.0, 405.0) > 0.0);
    // And the pen still writes.
    p.pen(0, &[(300.0, 500.0), (400.0, 500.0)]);
    is_live(&mut p, base + 3);
}

#[test]
fn every_sample_is_in_the_line_once() {
    let (net, a) = (Net::new(), Dir::new("once"));
    let (mut p, base) = paper(&net, &a);
    event(&mut p, DOWN, &[(100.0, 345.0)], 0.6, 1.0);
    let n = points(&mut p);
    for k in 0..25 {
        let list: Vec<_> = (1..=4).map(|i| (100.0 + (k * 4 + i) as f64 * 2.0, 345.0 + (i % 2) as f64 * 3.0)).collect();
        event(&mut p, MOVE, &list, 0.6, 0.0);
    }
    assert_eq!(points(&mut p), n + 100);
    event(&mut p, UP, &[(300.0, 345.0)], 0.0, 1.0);
    // The end is where the pen was already, but on the way it was somewhere else.
    event(&mut p, DOWN, &[(320.0, 420.0)], 0.6, 1.0);
    event(&mut p, MOVE, &[(350.0, 420.0)], 0.6, 0.0);
    event(&mut p, MOVE, &[(350.0, 380.0), (350.0, 420.0)], 0.6, 0.0);
    event(&mut p, MOVE, &[(390.0, 420.0)], 0.6, 0.0);
    event(&mut p, UP, &[(390.0, 420.0)], 0.0, 1.0);
    // Curves whose samples all have one time: no chord from their end to their begin (which is between two rows of the
    // dots of the paper).
    let arc = [(4.0, 0.0), (12.0, -24.0), (20.0, -32.0), (28.0, -24.0), (36.0, 0.0)];
    for (i, cut) in [5, 1, 2, 3].into_iter().enumerate() {
        let at = |(x, y): (f64, f64)| (130.0 + i as f64 * 110.0 + x, 592.0 + y);
        let list: Vec<_> = arc.into_iter().map(at).collect();
        event(&mut p, DOWN, &[at((0.0, 0.0))], 0.6, 1.0);
        for part in list.chunks(cut) {
            event(&mut p, MOVE, part, 0.6, 0.0);
            p.turn();
        }
        event(&mut p, MOVE, &[at((40.0, 0.0))], 0.6, 0.0);
        p.run(30);
        assert_eq!(points(&mut p), 7, "in events of {cut}");
        let (x, y) = at((20.0, -32.0));
        assert!((0..12).any(|d| p.inked(0, x, y + d as f64)), "no curve, in events of {cut}");
        assert!((28..37).all(|d| !p.inked(0, x, y + d as f64)), "a chord, in events of {cut}");
        event(&mut p, UP, &[at((40.0, 0.0))], 0.0, 1.0);
    }
    is_live(&mut p, base + 6);
    let check = |p: &mut Phone| {
        p.run(50);
        assert!(p.height(0, 180.0, 335.0, 355.0) > 0.0);
        assert!(p.height(0, 350.0, 375.0, 405.0) > 0.0 && p.height(0, 375.0, 405.0, 435.0) > 0.0);
        for i in 0..4 {
            let x = 150.0 + i as f64 * 110.0;
            assert!(p.height(0, x - 1.0, 555.0, 575.0) > 0.0, "curve {i}");
            assert_eq!(p.height(0, x, 588.0, 597.0), 0.0, "curve {i}");
        }
    };
    check(&mut p);
    let mut p = again(&net, &a, p);
    check(&mut p);
}

#[test]
fn a_new_contact_never_shows_the_last_line_at_its_tip() {
    let (net, a) = (Net::new(), Dir::new("tip"));
    let (mut p, base) = paper(&net, &a);
    event(&mut p, DOWN, &[(130.0, 270.0)], 0.6, 1.0);
    event(&mut p, MOVE, &[(180.0, 270.0)], 0.6, 1.0);
    p.run(60);
    assert!(p.ink_on(TILE, 0, 150.0, 270.0));
    event(&mut p, UP, &[(180.0, 270.0)], 0.0, 1.0);
    event(&mut p, DOWN, &[(460.0, 340.0)], 0.6, 1.0);
    // Not one frame may show a line beside the new dot.
    let near = |p: &mut Phone, y: f64| (18..45).step_by(3).any(|d| p.ink_on(TILE, 0, 460.0 + d as f64, y) || p.ink_on(TILE, 0, 460.0 - d as f64, y));
    for _ in 0..6 {
        p.turn();
        assert!(!near(&mut p, 340.0));
    }
    assert!(p.ink_on(TILE, 0, 460.0, 340.0));
    for y in (350..=560).step_by(10) {
        let y = y as f64;
        event(&mut p, MOVE, &[(460.0, y)], 0.6, 1.0);
        p.turn();
        assert!(!near(&mut p, y), "{y}");
        // Nor a copy of the line ahead of the tip, when the surface moves along.
        assert!((12..60).step_by(4).all(|d| !p.ink_on(TILE, 0, 460.0, y + d as f64)), "{y}");
    }
    event(&mut p, UP, &[(460.0, 560.0)], 0.0, 1.0);
    is_live(&mut p, base + 2);
    p.run(50);
    assert!(p.height(0, 150.0, 265.0, 275.0) > 0.0);
    assert_eq!(p.height(0, 480.0, 335.0, 345.0), 0.0);
}

#[test]
fn the_live_surface_is_on_the_page_that_is_seen_before_the_pen_lands() {
    let (net, a) = (Net::new(), Dir::new("surface"));
    let (mut p, _) = paper(&net, &a);
    assert_eq!(p.count("canvas.pen-tile"), 1);
    let first = p.all("canvas.pen-tile");
    for page in [1, 0] {
        for _ in 0..12 {
            p.wheel((640.0, 400.0), 0.0, if page == 1 { 100.0 } else { -100.0 }, 0);
        }
        p.has(&format!(r#".page-wrapper[data-page="{page}"] .pen-tile"#));
        assert_eq!(p.all("canvas.pen-tile"), first, "one surface, always the same");
        assert!(!p.visible("canvas.pen-tile"));
        let n = p.live();
        p.press_at(PEN, (560.0, 350.0));
        p.move_over(PEN, &[(560.0, 350.0), (610.0, 350.0)], 1);
        let sel = format!(r#"canvas.page-canvas[data-page="{page}"]"#);
        let [l, t, w, h] = p.e.rect(&sel).unwrap();
        p.until("live ink", |p| p.ink_on("canvas.pen-tile", page, (585.0 - l) * 794.0 / w, (350.0 - t) * 1123.0 / h));
        p.lift(PEN, (610.0, 350.0));
        is_live(&mut p, n + 1);
    }
}

#[test]
fn canvases_beside_the_screen_rest_and_are_back_before_they_are_seen() {
    let (net, a) = (Net::new(), Dir::new("rest"));
    let (mut p, _) = paper(&net, &a);
    let next = r#".page-canvas[data-page="1"][data-has-page-draw="1"]"#;
    p.has(next);
    let hidden = |p: &mut Phone, sel: &str| p.all(sel).first().copied().is_some_and(|n| p.e.page().computed_style(n, "visibility") == "hidden");
    p.until("it rests", |p| hidden(p, next));
    let canvas = p.all(next);
    let look = |p: &mut Phone, frames: &mut u32| {
        let [_, top, _, h] = p.e.rect("#canvas-viewport").unwrap();
        for n in p.all(".page-canvas") {
            let r = p.e.page().rect_of(n);
            if r.y < top + h && r.y + r.h > top {
                *frames += 1;
                assert_eq!(p.e.page().computed_style(n, "visibility"), "visible", "seen while it rests");
            }
        }
    };
    let mut frames = 0;
    for (dy, i) in [(120.0, 0), (-120.0, 1)] {
        for _ in 0..13 {
            p.wheel((640.0, 400.0), 0.0, dy, 0);
            look(&mut p, &mut frames);
        }
        for _ in 0..20 {
            p.run(10);
            look(&mut p, &mut frames);
        }
        assert_eq!(p.all(next), canvas);
        p.until("the other rests", |p| hidden(p, &format!(r#".page-canvas[data-page="{i}"]"#)) || i == 1 && hidden(p, next));
    }
    assert!(frames > 30);
    p.e.viewport(Viewport { w: 1280.0, h: 1450.0, dpr: 1.0, safe: [0.0; 4] });
    p.turn();
    for _ in 0..10 {
        p.run(10);
        look(&mut p, &mut frames);
    }
    p.sees(next);
}

#[test]
fn the_live_surface_grows_with_the_zoom() {
    let (net, a) = (Net::new(), Dir::new("edge"));
    let mut p = open(&net, &a, 2.0, 800.0, "fixture");
    p.edit_mode();
    p.has(TILE);
    let first = p.all(TILE);
    for (i, edge) in ["256", "384", "256"].into_iter().enumerate() {
        if i > 0 {
            for _ in 0..16 {
                p.wheel((640.0, 360.0), 0.0, if i == 1 { -100.0 } else { 100.0 }, ev::CTRL);
            }
        }
        p.until("its size", |p| p.attr(TILE, "width") == edge && p.attr(TILE, "height") == edge);
        assert_eq!(p.all(TILE), first);
        let (n, y) = (p.live(), 320.0 + i as f64 * 40.0);
        p.press_at(PEN, (610.0, y));
        p.move_over(PEN, &[(610.0, y), (650.0, y)], 1);
        let [l, t, w, h] = p.e.rect(r#"canvas.page-canvas[data-page="0"]"#).unwrap();
        p.until("live ink", |p| p.ink_on(TILE, 0, (630.0 - l) * 794.0 / w, (y - t) * 1123.0 / h));
        p.lift(PEN, (650.0, y));
        p.until("the surface rests", |p| !p.visible(TILE));
        is_live(&mut p, n + 1);
    }
}
