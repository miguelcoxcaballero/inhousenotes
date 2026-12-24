//! Writing on the paper of the real app (tests/driver/): pen, highlighter, erasers, lasso, undo, the toolbar, the zoom.
//! Web tests: tests/v6/e2e 04-ink, 04b-erase, 04c-select, 04d-pen-pressure, internal-editor-view (docs/native/FLOWS.md).
#![cfg(all(feature = "ui", feature = "testapi"))]

mod driver;

use driver::user::*;
use driver::*;
use ihn_app::abi::ev;
use serde_json::{json, Value};

const LASSO: &str = r#"#toolbar .tool-btn[data-tool="lasso"]"#;
const MARKER: &str = r#"#toolbar .tool-btn[data-tool="highlighter"]"#;
const BLUE: &str = r#"#toolbar .tool-btn[title="Blue Pen"]"#;

/// The document of the web tests (three pages, two strokes, an image), open for writing.
fn paper(net: &Net, dir: &Dir) -> (Phone, u64) {
    let mut p = Phone::tablet(net, dir);
    net.fixture(&mut p, "");
    assert_eq!(p.cmd("doc.open.open", json!({"id": "v6-doc", "name": "Fixture.pdf"})), true);
    p.opened("v6-doc");
    p.edit_mode();
    let base = p.live();
    (p, base)
}
fn history(p: &mut Phone) -> (u64, u64) {
    let s = p.state("editor.history");
    (s["steps"].as_u64().unwrap(), s["done"].as_u64().unwrap())
}
fn selection(p: &mut Phone) -> Value { p.state("editor.selection") }
fn is_live(p: &mut Phone, n: u64) { p.until(&format!("{n} items"), |p| p.live() == n); }
fn finger_draws(p: &mut Phone) {
    p.click("#btn-drive-profile-editor");
    p.click(r#"label[for="touch-draw-toggle"]"#);
}

#[test]
fn pen_and_highlighter_write_and_a_new_process_has_them() {
    let (net, a) = (Net::new(), Dir::new("ink"));
    let mut p = Phone::tablet(&net, &a);
    net.fixture(&mut p, "");
    p.cmd("doc.open.open", json!({"id": "v6-doc", "name": "Fixture.pdf"}));
    p.opened("v6-doc");
    let base = p.live();
    // Reading: the pen writes nothing.
    p.pen(0, &[(300.0, 200.0), (400.0, 260.0)]);
    p.run(200);
    assert_eq!(p.live(), base);
    p.edit_mode();
    assert!(p.is("#btn-undo[disabled]"));
    let drawn = p.painted;
    p.pen(0, &[(300.0, 400.0), (340.0, 420.0), (380.0, 430.0), (420.0, 470.0), (460.0, 520.0)]);
    is_live(&mut p, base + 1);
    assert!(p.painted > drawn, "nothing was drawn");
    assert_eq!(history(&mut p), (1, 1));
    assert!(p.is("#btn-undo:not([disabled])") && p.is("#btn-redo[disabled]"));
    p.click(MARKER);
    p.has(&format!("{MARKER}.active"));
    assert!(p.is(&format!("{BLUE}:not(.active)")));
    p.pen(0, &[(200.0, 600.0), (300.0, 605.0), (400.0, 610.0), (500.0, 600.0)]);
    is_live(&mut p, base + 2);
    p.click("#btn-undo");
    is_live(&mut p, base + 1);
    p.key("z", ev::CTRL);
    is_live(&mut p, base);
    assert!(p.is("#btn-undo[disabled]"));
    p.key("y", ev::CTRL);
    is_live(&mut p, base + 1);
    p.click("#btn-redo");
    is_live(&mut p, base + 2);
    assert!(p.is("#btn-redo[disabled]"));
    let want = p.state("doc.session")["snapshot"].clone();
    p.until("on the disk", |p| p.state("doc.session")["uncommitted"] == 0);
    drop(p);
    let mut p = Phone::link(&net, &a, ANA, "v6-doc");
    assert_eq!((p.live(), &p.state("doc.session")["snapshot"]), (base + 2, &want));
    assert_eq!(history(&mut p), (0, 0));
    p.no_errors();
}

#[test]
fn a_finger_writes_only_when_the_user_allows_it_and_else_moves_the_page() {
    let (net, a) = (Net::new(), Dir::new("finger"));
    let (mut p, base) = paper(&net, &a);
    let before = p.at(0, 0.0, 0.0);
    let line = p.on_page(0, &[(300.0, 500.0), (300.0, 300.0)]);
    p.drag(TOUCH, &line, 8);
    p.run(400);
    assert_eq!(p.live(), base);
    assert!(p.at(0, 0.0, 0.0).1 < before.1 - 50.0, "the page did not move");
    finger_draws(&mut p);
    p.until("a finger draws", |p| p.state("editor.input")["touchDraw"] == true);
    p.key("Escape", 0);
    p.gone("#drive-profile-menu-editor");
    p.drag(TOUCH, &[(600.0, 400.0), (700.0, 420.0), (750.0, 380.0)], 5);
    is_live(&mut p, base + 1);
    // Another process remembers it.
    p.until("on the disk", |p| p.state("doc.session")["uncommitted"] == 0);
    drop(p);
    let mut p = Phone::link(&net, &a, ANA, "v6-doc");
    assert_eq!(p.state("editor.input")["touchDraw"], true);
}

#[test]
fn the_stroke_eraser_takes_whole_lines_and_undo_brings_them_back() {
    let (net, a) = (Net::new(), Dir::new("erase"));
    let (mut p, base) = paper(&net, &a);
    p.pen(0, &[(500.0, 300.0), (700.0, 300.0)]);
    p.pen(0, &[(500.0, 450.0), (700.0, 450.0)]);
    is_live(&mut p, base + 2);
    p.click("#btn-eraser");
    p.until("the eraser", |p| p.state("editor.input")["tool"] == "eraser-stroke");
    // One sample from above the line to below it.
    let points = p.on_page(0, &[(550.0, 240.0), (550.0, 360.0)]);
    p.press_at(PEN, points[0]);
    p.move_over(PEN, &points, 1);
    p.until("the line is cut", |p| p.state("editor.eraser")["cut"] == 1);
    assert_eq!(p.live(), base + 2, "the document changes at the lift");
    p.lift(PEN, points[1]);
    is_live(&mut p, base + 1);
    p.click("#btn-undo");
    is_live(&mut p, base + 2);
    p.click("#btn-redo");
    is_live(&mut p, base + 1);
}

#[test]
fn the_area_eraser_cuts_a_line_in_two() {
    let (net, a) = (Net::new(), Dir::new("area"));
    let (mut p, base) = paper(&net, &a);
    p.pen(0, &[(500.0, 450.0), (700.0, 450.0)]);
    is_live(&mut p, base + 1);
    // The menu of the eraser: a second tap opens it.
    p.click("#btn-eraser");
    p.click("#btn-eraser");
    p.has("#eraser-menu.visible");
    p.click(r#"label[for="eraser-stroke-toggle"]"#);
    p.click(r#"#eraser-menu [data-eraser-size="22"]"#);
    assert_eq!(p.state("editor.toolbar")["eraserWidth"], 22);
    p.until("the area eraser", |p| p.state("editor.input")["tool"] == "eraser-area");
    p.pen(0, &[(600.0, 420.0), (600.0, 480.0)]);
    is_live(&mut p, base + 2);
    // The menu stays while it erases; a tap somewhere else closes it.
    assert!(p.is("#eraser-menu.visible"));
    p.tap_at((640.0, 25.0));
    p.has("#eraser-menu:not(.visible)");
    p.click("#btn-undo");
    is_live(&mut p, base + 1);
}

#[test]
fn the_lasso_selects_moves_scales_turns_colours_copies_and_deletes() {
    let (net, a) = (Net::new(), Dir::new("lasso"));
    let (mut p, base) = paper(&net, &a);
    let sel = r#".selection-box[data-page="0"]"#;
    p.click(LASSO);
    p.pen(0, &[(80.0, 80.0), (320.0, 80.0), (320.0, 280.0), (80.0, 280.0), (80.0, 85.0)]);
    p.until("the line is selected", |p| selection(p)["strokes"] == 1);
    let s = selection(&mut p);
    assert_eq!((&s["page"], &s["images"], &s["bounds"]), (&json!(0), &json!(0), &json!([100, 100, 300, 260])));
    p.has(&format!("{sel}.has-selection:not(.hidden)"));
    let (b, corner) = (p.e.rect(sel).unwrap(), p.at(0, 100.0, 100.0));
    assert!((b[0] - corner.0).abs() < 3.0 && (b[1] - corner.1).abs() < 3.0, "the box is at {b:?}, the line at {corner:?}");
    // Move, down: the colours open above the box.
    let way = p.on_page(0, &[(200.0, 180.0), (250.0, 380.0)]);
    p.press_at(PEN, way[0]);
    p.move_over(PEN, &way, 4);
    let s = selection(&mut p);
    assert_eq!((&s["transforming"], &s["commits"]), (&json!(true), &json!(0)));
    p.lift(PEN, way[1]);
    p.until("moved", |p| selection(p)["commits"] == 1);
    let b: Vec<f64> = selection(&mut p)["bounds"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect();
    assert!(b.iter().zip([150.0, 300.0, 350.0, 460.0]).all(|(a, b)| (a - b).abs() < 0.5), "{b:?}");
    // Scale from the corner, with a finger.
    let se = p.aim(&format!("{sel} .handle-se"));
    p.drag(TOUCH, &[se, (se.0 + 40.0, se.1 + 32.0)], 5);
    p.until("scaled", |p| selection(p)["commits"] == 2);
    let big = selection(&mut p)["bounds"].clone();
    assert!(big[2].as_f64().unwrap() - big[0].as_f64().unwrap() > 205.0, "{big}");
    // Turn.
    let from = p.aim(&format!("{sel} .rotate-handle"));
    let to = p.at(0, (big[0].as_f64().unwrap() + big[2].as_f64().unwrap()) / 2.0 + 200.0, (big[1].as_f64().unwrap() + big[3].as_f64().unwrap()) / 2.0);
    p.drag(TOUCH, &[from, to], 6);
    p.until("turned", |p| selection(p)["commits"] == 3);
    assert_ne!(selection(&mut p)["bounds"], big);
    // Colour.
    p.click(&format!("{sel} .selection-color-btn"));
    p.has(&format!("{sel} .selection-color-menu.open"));
    p.click(&format!(r##"{sel} .selection-color-swatch[data-swatch-color="#E81010"]"##));
    p.until("coloured", |p| selection(p)["commits"] == 4);
    p.has(&format!("{sel} .selection-color-menu:not(.open)"));
    // A copy, and away with it.
    p.click(&format!("{sel} .selection-duplicate"));
    is_live(&mut p, base + 1);
    p.click(&format!("{sel} .selection-trash"));
    is_live(&mut p, base);
    p.until("nothing is selected", |p| selection(p)["page"] == -1);
    p.has(&format!("{sel}.hidden"));
    assert_eq!(history(&mut p), (6, 6));
    // The image.
    p.pen(0, &[(280.0, 520.0), (520.0, 520.0), (520.0, 680.0), (280.0, 680.0), (280.0, 525.0)]);
    p.until("the image is selected", |p| selection(p)["images"] == 1);
    p.has(&format!("{sel}.has-image"));
}

#[test]
fn a_selection_goes_to_another_page_and_back_with_undo() {
    let (net, a) = (Net::new(), Dir::new("cross"));
    let (mut p, base) = paper(&net, &a);
    let middle = (640.0, 400.0);
    for _ in 0..12 {
        p.wheel(middle, 0.0, 100.0, ev::CTRL);
    }
    p.until("50 %", |p| p.state("editor.viewport")["zoom"] == 0.5);
    for _ in 0..8 {
        if p.at(1, 0.0, 0.0).1 < 560.0 {
            break;
        }
        p.wheel(middle, 0.0, 100.0, 0);
    }
    p.run(400);
    p.until("two pages", |p| p.state("editor.pages")["rows"].as_array().unwrap().iter().filter(|r| r["active"] == true).count() > 1);
    p.pen(0, &[(150.0, 1060.0), (350.0, 1060.0), (550.0, 1060.0)]);
    is_live(&mut p, base + 1);
    p.click(LASSO);
    p.pen(0, &[(120.0, 1030.0), (600.0, 1030.0), (600.0, 1100.0), (120.0, 1100.0), (120.0, 1035.0)]);
    p.until("selected", |p| selection(p)["strokes"] == 1);
    let done = history(&mut p).1;
    let way = p.on_page(0, &[(350.0, 1060.0), (350.0, 1260.0)]);
    p.drag(PEN, &way, 8);
    p.until("on page 2", |p| selection(p)["page"] == 1);
    let top = selection(&mut p)["bounds"][1].as_f64().unwrap();
    assert!(top > 0.0 && top < 300.0, "{top}");
    assert_eq!(p.live(), base + 1);
    p.has(r#".selection-box[data-page="1"]:not(.hidden)"#);
    p.has(r#".selection-box[data-page="0"].hidden"#);
    while history(&mut p).1 > done {
        p.click("#btn-undo");
    }
    assert_eq!(p.live(), base + 1);
}

/// `04d-pen-pressure`: the S Pen's button.
#[test]
fn the_button_of_the_pen_erases_while_it_is_held() {
    let (net, a) = (Net::new(), Dir::new("button"));
    let (mut p, base) = paper(&net, &a);
    p.pen(0, &[(100.0, 260.0), (420.0, 260.0)]);
    is_live(&mut p, base + 1);
    let tool = p.state("editor.input")["tool"].clone();
    let way = p.on_page(0, &[(260.0, 230.0), (260.0, 290.0)]);
    // Android: hover with the button, contact with tip and button (2 | 1), lift.
    p.send(HOVER, PEN, 2, -1, 2, &[(way[0].0, way[0].1, 0.0)]);
    p.send(DOWN, PEN, 2, 0, 3, &[(way[0].0, way[0].1, 0.5)]);
    p.run(8);
    assert_eq!(p.state("editor.input")["contact"], true);
    for i in 1..=6 {
        p.send(MOVE, PEN, 2, -1, 3, &[(way[0].0, way[0].1 + (way[1].1 - way[0].1) * i as f64 / 6.0, 0.5)]);
        p.run(8);
    }
    p.send(UP, PEN, 2, 0, 0, &[(way[1].0, way[1].1, 0.0)]);
    p.until("the line is erased or cut", |p| p.live() != base + 1);
    let s = p.state("editor.input");
    assert_eq!((&s["tool"], &s["contact"]), (&tool, &json!(false)));
    // Without the button it writes.
    let n = p.live();
    p.pen(0, &[(480.0, 300.0), (700.0, 300.0)]);
    is_live(&mut p, n + 1);
}

/// `04d-pen-pressure`: every sample of a batch is ink, once.
#[test]
fn a_long_line_keeps_every_sample_of_the_pen() {
    let (net, a) = (Net::new(), Dir::new("samples"));
    let (mut p, base) = paper(&net, &a);
    let bytes = |p: &mut Phone| p.state("doc.session")["journal"].clone();
    let _ = bytes(&mut p);
    let at = p.on_page(0, &[(100.0, 200.0), (700.0, 1000.0)]);
    p.press_at(PEN, at[0]);
    for k in 0..64 {
        // 64 samples per event, on a wavy line, each with its own pressure.
        let batch: Vec<_> = (0..64)
            .map(|i| {
                let t = (k * 64 + i + 1) as f64 / 4096.0;
                (at[0].0 + (at[1].0 - at[0].0) * t, at[0].1 + (t * 60.0).sin() * 40.0, 0.3 + 0.4 * t as f32)
            })
            .collect();
        p.send(MOVE, PEN, 2, -1, 1, &batch);
        p.turn();
    }
    p.lift(PEN, (at[1].0, at[0].1));
    is_live(&mut p, base + 1);
    p.until("on the disk", |p| p.state("doc.session")["uncommitted"] == 0);
    // The next contact starts a line of its own.
    p.pen(0, &[(100.0, 450.0), (200.0, 450.0)]);
    is_live(&mut p, base + 2);
    let want = p.state("doc.session")["snapshot"].clone();
    drop(p);
    let mut p = Phone::link(&net, &a, ANA, "v6-doc");
    assert_eq!(p.state("doc.session")["snapshot"], want);
}

/// The hand on the glass while the pen writes, and a second finger.
#[test]
fn the_palm_neither_writes_nor_moves_the_page_under_the_pen() {
    let (net, a) = (Net::new(), Dir::new("palm"));
    let (mut p, base) = paper(&net, &a);
    let line = p.on_page(0, &[(200.0, 300.0), (400.0, 320.0)]);
    p.press_at(PEN, line[0]);
    let before = p.at(0, 0.0, 0.0);
    p.send(DOWN, TOUCH, 9, 0, 1, &[(line[0].0 + 80.0, line[0].1 + 200.0, 0.5)]);
    for i in 1..=8 {
        p.send(MOVE, PEN, 2, -1, 1, &[(line[0].0 + i as f64 * 10.0, line[0].1, 0.5)]);
        p.send(MOVE, TOUCH, 9, -1, 1, &[(line[0].0 + 80.0, line[0].1 + 200.0 + i as f64 * 12.0, 0.5)]);
        p.run(8);
    }
    assert_eq!(p.at(0, 0.0, 0.0), before, "the palm moved the page");
    p.send(UP, PEN, 2, 0, 0, &[(line[0].0 + 80.0, line[0].1, 0.0)]);
    p.send(UP, TOUCH, 9, 0, 0, &[(line[0].0 + 80.0, line[0].1 + 296.0, 0.0)]);
    is_live(&mut p, base + 1);
    p.run(200);
    assert_eq!(p.live(), base + 1);
}

/// `10-exit-upload`: Android takes the window away in the middle of a line.
#[test]
fn a_line_that_android_interrupts_is_kept() {
    let (net, a) = (Net::new(), Dir::new("cancel"));
    let (mut p, base) = paper(&net, &a);
    let line = p.on_page(0, &[(200.0, 300.0), (400.0, 320.0)]);
    p.press_at(PEN, line[0]);
    p.move_over(PEN, &line, 6);
    p.send(CANCEL, PEN, 2, 0, 0, &[(line[1].0, line[1].1, 0.0)]);
    p.e.lifecycle(1, 1.0, 0.0, 0.0, "");
    p.e.lifecycle(65, 0.0, 0.0, 0.0, "");
    drop(p);
    let mut p = Phone::link(&net, &a, ANA, "v6-doc");
    assert_eq!(p.live(), base + 1, "the line is lost");
    p.no_errors();
}

#[test]
fn two_fingers_zoom_and_the_ink_stays_where_it_is() {
    let (net, a) = (Net::new(), Dir::new("pinch"));
    let (mut p, base) = paper(&net, &a);
    let zoom = |p: &mut Phone| p.state("editor.viewport")["zoom"].as_f64().unwrap();
    let was = zoom(&mut p);
    let mid = (640.0, 420.0);
    p.send(DOWN, TOUCH, 1, 0, 1, &[(mid.0 - 60.0, mid.1, 0.5)]);
    p.send(DOWN, TOUCH, 2, 0, 1, &[(mid.0 + 60.0, mid.1, 0.5)]);
    for i in 1..=10 {
        let d = 60.0 + i as f64 * 6.0;
        p.send(MOVE, TOUCH, 1, -1, 1, &[(mid.0 - d, mid.1, 0.5)]);
        p.send(MOVE, TOUCH, 2, -1, 1, &[(mid.0 + d, mid.1, 0.5)]);
        p.run(12);
    }
    p.send(UP, TOUCH, 1, 0, 0, &[(mid.0 - 120.0, mid.1, 0.0)]);
    p.send(UP, TOUCH, 2, 0, 0, &[(mid.0 + 120.0, mid.1, 0.0)]);
    p.run(500);
    let now = zoom(&mut p);
    assert!((now / was - 2.0).abs() < 0.15, "{was} → {now}");
    assert_eq!(p.live(), base);
    p.pen(0, &[(300.0, 400.0), (380.0, 420.0)]);
    is_live(&mut p, base + 1);
    p.click(LASSO);
    p.pen(0, &[(280.0, 380.0), (400.0, 380.0), (400.0, 440.0), (280.0, 440.0), (280.0, 385.0)]);
    p.until("the line is where the pen was", |p| selection(p)["strokes"] == 1);
}

/// host/entry.js, `initLiquidPills` and the drag of the toolbar.
#[test]
fn the_toolbar_goes_where_it_is_dragged_and_its_pill_follows_the_tool() {
    let (net, a) = (Net::new(), Dir::new("toolbar"));
    let (mut p, _) = paper(&net, &a);
    let under = |p: &mut Phone| {
        let (g, t) = (p.e.rect(".toolbar-liquid-pill").unwrap(), p.e.rect("#toolbar .tool-btn.active").unwrap());
        (0..4).all(|i| (g[i] - t[i]).abs() < 1.0)
    };
    p.until("the pill is under the pen", under);
    for tool in [LASSO, "#btn-eraser", MARKER, r#"#toolbar .tool-btn[title="Red Pen"]"#] {
        p.click(tool);
        p.until("the pill arrives", |p| p.is(&format!("{tool}.active")) && under(p));
    }
    let from = p.aim("#toolbar-handle");
    let was = p.e.rect("#toolbar").unwrap();
    p.drag(TOUCH, &[from, (900.0, from.1 + 5.0), (1255.0, from.1 + 10.0)], 12);
    p.run(700);
    let side = p.e.rect("#toolbar").unwrap();
    assert!(side[0] > 1100.0, "{was:?} → {side:?}");
    p.until("the pill moved along", under);
    // To the bottom edge: it lies down.
    let from = p.aim("#toolbar-handle");
    p.drag(TOUCH, &[from, (900.0, 600.0), (640.0, 790.0)], 12);
    p.run(700);
    assert_eq!(p.state("editor.toolbar")["horizontal"], true);
    let flat = p.e.rect("#toolbar").unwrap();
    assert!(flat[2] > flat[3] && flat[1] > 600.0, "{flat:?}");
    p.until("the pill lies down too", under);
}

/// host/entry.js, `initZoomAndA4Lock`.
#[test]
fn the_zoom_menu_and_the_a4_lock() {
    let (net, a) = (Net::new(), Dir::new("zoom"));
    let (mut p, base) = paper(&net, &a);
    let zoom = |p: &mut Phone| p.state("editor.viewport")["zoom"].as_f64().unwrap();
    p.click(r#"[data-ih-zoom="btn"]"#);
    p.has(r#"[data-ih-zoom="menu"].visible"#);
    // The slider, to its right end: 250 %.
    let s = p.e.rect(r#"[data-ih-zoom="slider"]"#).unwrap();
    p.drag(TOUCH, &[(s[0] + s[2] * 0.3, s[1] + s[3] / 2.0), (s[0] + s[2] + 20.0, s[1] + s[3] / 2.0)], 8);
    p.until("250 %", |p| (zoom(p) - 2.5).abs() < 0.01);
    p.reads(r#"[data-ih-zoom="value"]"#, "250%");
    p.click(r#"[data-ih-zoom="value"]"#);
    p.until("100 %", |p| (zoom(p) - 1.0).abs() < 0.01);
    p.reads(r#"[data-ih-zoom="value"]"#, "100%");
    // The lock.
    p.click(r#"label:has([data-ih-zoom="a4-toggle"]), [data-ih-zoom="a4-toggle"]"#);
    p.reads(r#"[data-ih-zoom="value"]"#, "A4");
    p.run(400);
    let locked = zoom(&mut p);
    assert!((locked - 0.79 * 1280.0 / 794.0).abs() < 0.02, "{locked}");
    // Two fingers cannot change it.
    p.click(r#"[data-ih-zoom="btn"]"#);
    p.has(r#"[data-ih-zoom="menu"]:not(.visible)"#);
    for (action, d) in [(DOWN, 60.0), (MOVE, 90.0), (MOVE, 150.0), (UP, 150.0)] {
        for (id, x) in [(1, 640.0 - d), (2, 640.0 + d)] {
            p.send(action, TOUCH, id, 0, (action != UP) as u32, &[(x, 420.0, 0.5)]);
        }
        p.run(16);
    }
    p.run(400);
    assert!((zoom(&mut p) - locked).abs() < 0.001);
    p.pen(0, &[(300.0, 400.0), (380.0, 420.0)]);
    is_live(&mut p, base + 1);
    // A new process keeps it.
    p.until("on the disk", |p| p.state("doc.session")["uncommitted"] == 0);
    drop(p);
    let mut p = Phone::link(&net, &a, ANA, "v6-doc");
    p.until("the lock again", |p| (zoom(p) - locked).abs() < 0.02);
    p.until("its button", |p| p.is(r#"[data-ih-zoom="btn"].is-a4-locked"#));
}
