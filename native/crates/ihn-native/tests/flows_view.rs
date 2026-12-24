//! What is on the paper while it is zoomed and scrolled: sizes of the canvases, dense pages, previews (tests/driver/).
//! Web test: tests/v6/e2e internal-editor-view (docs/native/FLOWS.md).
#![cfg(all(feature = "ui", feature = "testapi"))]

mod driver;

use driver::user::*;
use driver::*;
use ihn_app::abi::ev;
use ihn_native::engine::Options;
use ihn_native::ui::Viewport;
use serde_json::{json, Value};

const PAPER: &str = r#"canvas.page-canvas[data-page="0"]"#;
const THUMB: (u32, u32) = (199, 281);

fn open(net: &Net, dir: &Dir, dpr: f32, h: f32, kind: &str) -> Phone {
    watched();
    let mut p = Phone::of(net, dir, Options { viewport: Viewport { w: 1280.0, h, dpr, safe: [0.0; 4] }, ..Options::default() }, ANA);
    net.fixture_of(&mut p, kind, "");
    assert_eq!(p.cmd("doc.open.open", json!({"id": "v6-doc", "name": "Fixture.pdf"})), true);
    p.opened("v6-doc");
    p.has(r#"canvas.page-canvas[data-page="0"][data-has-page-draw="1"]"#);
    p
}
fn rows(p: &mut Phone) -> Vec<Value> { p.state("editor.pages")["rows"].as_array().unwrap().clone() }
fn zoom(p: &mut Phone) -> f64 { p.state("editor.viewport")["zoom"].as_f64().unwrap() }
fn active(p: &mut Phone) -> usize { rows(p).iter().filter(|r| r["active"] == true).count() }

#[test]
fn canvases_follow_the_zoom_and_the_end_pulls_a_page() {
    let (net, a) = (Net::new(), Dir::new("rows"));
    let mut p = open(&net, &a, 2.0, 800.0, "fixture");
    assert_eq!(p.count(".page-row"), 3);
    p.reads("#doc-title", "Fixture");
    p.reads("#mode-toggle-label", "Read");
    assert!(p.is("#editor-view.read-only") && active(&mut p) <= 3);
    let r = rows(&mut p)[0].clone();
    assert_eq!((&r["px"], &r["scale"], &r["lasso"], &r["cursor"]), (&json!([1588, 2246]), &json!(2), &json!([1072, 1516]), &json!([993, 1404])));
    let v = p.state("editor.viewport");
    assert_eq!((&v["zoom"], &v["panX"], &v["panY"]), (&json!(1), &json!(213), &json!(20)));
    for _ in 0..12 {
        p.wheel((640.0, 400.0), 0.0, -100.0, ev::CTRL);
    }
    p.until("the zoom", |p| zoom(p) > 1.9);
    p.until("sharp again", |p| rows(p).iter().find(|r| r["active"] == true).is_some_and(|r| r["scale"].as_f64() > Some(3.9)));
    for _ in 0..40 {
        p.wheel((640.0, 400.0), 0.0, 100.0, ev::CTRL);
    }
    p.until("half", |p| zoom(p) == 0.5);
    p.until("two pages", |p| active(p) == 2 && rows(p)[0]["scale"] == 1.5);
    p.click("#mode-toggle-btn");
    p.reads("#mode-toggle-label", "Edit");
    for _ in 0..40 {
        p.wheel((640.0, 400.0), 0.0, 120.0, 0);
        if p.state("editor.viewport")["pendingCreate"] == true {
            break;
        }
    }
    assert_eq!(p.state("editor.viewport")["pendingCreate"], true);
    let n = p.all("#add-page-indicator")[0];
    assert!(p.e.page().computed_style(n, "opacity") != "0");
    p.until("a fourth page", |p| p.count(".page-row") == 4);
    p.reads(r#".page-wrapper[data-page="3"] .page-number"#, "4");
    assert_eq!(p.state("doc.session")["pages"], 4);
}

#[test]
fn at_300_percent_a_pixel_of_the_canvas_is_a_pixel_of_the_screen() {
    let (net, a) = (Net::new(), Dir::new("300"));
    let mut p = open(&net, &a, 1.0, 800.0, "fixture");
    p.until("its size", |p| rows(p)[0]["px"] == json!([1191, 1685]));
    for _ in 0..30 {
        if zoom(&mut p) >= 3.0 {
            break;
        }
        p.wheel((640.0, 400.0), 0.0, -100.0, ev::CTRL);
    }
    p.until("sharp", |p| rows(p)[0]["px"] == json!([2382, 3369]));
    assert_eq!(zoom(&mut p), 3.0);
    let [_, _, w, h] = p.e.rect(PAPER).unwrap();
    assert_eq!((w.round(), h.round()), (2382.0, 3369.0));
    p.run(200);
    let key = p.canvas(PAPER);
    let raster = p.raster.as_ref().unwrap();
    let at = |x: f64, y: f64| raster.at(key, x / 21.0 + 1e-6, y / 21.0 * 2382.0 / 3369.0 + 1e-6);
    assert_eq!((at(1.0, 1.0), at(1.5, 10.0)), ([255; 4], [240, 219, 76, 255]));
    let palette = [0.0, 1.0, 2.0, 3.0].map(|i| at(10.125 + 0.25 * i, 27.68));
    assert_eq!(palette, [[255, 0, 0, 255], [0, 0, 0, 255], [0, 0, 255, 255], [110, 255, 18, 255]]);
}

#[test]
fn two_dense_pages_keep_their_ink_in_every_frame_of_a_zoom() {
    let (net, a) = (Net::new(), Dir::new("dense"));
    let mut p = open(&net, &a, 1.0, 1600.0, "dense-fixture");
    let done = |p: &mut Phone| {
        let s = p.state("editor.pages");
        s["staged"] == false && s["rows"].as_array().unwrap()[..2].iter().all(|r| r["active"] == true && r["drawn"] == true)
    };
    p.until("both pages", done);
    let dark = |p: &mut Phone, i: u32| {
        let key = p.canvas(&format!(r#"canvas.page-canvas[data-page="{i}"]"#));
        let c = p.raster.as_ref().unwrap().at(key, 50.0 / 794.0, 240.0 / 1123.0);
        c[3] == 255 && c[..3].iter().all(|v| *v < 80)
    };
    assert!(dark(&mut p, 0) && dark(&mut p, 1));
    let before = rows(&mut p)[0]["scale"].as_f64().unwrap();
    for _ in 0..6 {
        p.wheel((640.0, 1050.0), 0.0, -100.0, ev::CTRL);
        assert!(dark(&mut p, 0) && dark(&mut p, 1));
    }
    let mut frames = 0;
    p.until("both pages, larger", |p| {
        assert!(dark(p, 0) && dark(p, 1), "a page without its ink in frame {frames}");
        frames += 1;
        done(p) && rows(p)[..2].iter().all(|r| r["scale"].as_f64().unwrap() > before)
    });
    assert!(frames > 2);
    p.edit_mode();
    let n = p.live();
    p.pen(0, &[(360.0, 680.0), (400.0, 680.0), (440.0, 680.0)]);
    p.until("a new line", |p| p.live() == n + 1);
    p.run(100);
    assert!(p.height(0, 400.0, 676.0, 684.0) > 0.5);
    assert!(dark(&mut p, 0) && dark(&mut p, 1));
}

#[test]
fn previews_have_the_ink_of_a_dense_page_and_follow_the_pen_and_undo() {
    let (net, a) = (Net::new(), Dir::new("previews"));
    let mut p = open(&net, &a, 1.0, 1600.0, "dense-fixture");
    p.until("two previews", |p| rows(p)[..2].iter().all(|r| r["preview"] == true));
    // The first and the last of 800 lines.
    let encoded: Vec<_> = p.raster.as_ref().unwrap().encoded.iter().filter(|m| (m.width(), m.height()) == THUMB).collect();
    let dark = |y: u32| encoded.iter().filter(|m| m.pixel(14, y).is_some_and(|c| c.red().max(c.green()).max(c.blue()) < 110)).count();
    assert!(dark(10) >= 2 && dark(204) >= 2, "{} {} of {}", dark(10), dark(204), encoded.len());
    p.edit_mode();
    let count = |p: &Phone| p.raster.as_ref().unwrap().encoded.iter().filter(|m| (m.width(), m.height()) == THUMB).count();
    let last = |p: &Phone| p.raster.as_ref().unwrap().encoded.iter().rev().find(|m| (m.width(), m.height()) == THUMB).unwrap().data().to_vec();
    let shown = |p: &mut Phone| p.cmd("editor.pages.preview", json!(0));
    p.run(500);
    let (first, n) = (shown(&mut p), count(&p));
    hold_jpeg();
    p.pen(0, &[(420.0, 300.0), (480.0, 300.0), (540.0, 300.0)]);
    p.until("a new preview is made", |p| count(p) == n + 1 && jpeg_is_held());
    let one = last(&p);
    assert_eq!(shown(&mut p), first, "the old one stays until the new one is there");
    p.pen(0, &[(420.0, 380.0), (480.0, 380.0), (540.0, 380.0)]);
    p.until("the next one", |p| count(p) == n + 2 && shown(p) != first);
    let (two, second) = (last(&p), shown(&mut p));
    assert_ne!(one, two);
    p.finish_jpeg();
    assert_eq!(shown(&mut p), second, "an older preview replaced a newer one");
    p.click("#btn-undo");
    p.until("the one before", |p| count(p) == n + 3 && shown(p) != second);
    assert!(last(&p) == one, "undo gives the exact ink");
}

/// Left in the middle and larger, a notebook opens there: from Home and after the app was closed.
#[test]
fn a_notebook_opens_where_it_was_left() {
    let (net, a) = (Net::new(), Dir::new("last-view"));
    let mut p = open(&net, &a, 1.0, 800.0, "fixture");
    for _ in 0..4 {
        p.wheel((640.0, 400.0), 0.0, -100.0, ev::CTRL);
    }
    for _ in 0..12 {
        p.wheel((640.0, 400.0), 0.0, 100.0, 0);
    }
    let place = |p: &mut Phone| {
        let v = p.state("editor.viewport");
        [&v["zoom"], &v["panX"], &v["panY"]].map(|n| n.as_f64().unwrap())
    };
    let same = |p: &mut Phone, want: [f64; 3]| {
        p.run(600);
        let is = place(p);
        assert!(is.iter().zip(want).all(|(a, b)| (a - b).abs() < 1.5), "{is:?} instead of {want:?}");
    };
    p.run(600);
    let left = place(&mut p);
    assert!(left[0] > 1.1 && left[2] < -900.0, "{left:?}");
    p.leave();
    assert_eq!(p.cmd("doc.open.open", json!({"id": "v6-doc", "name": "Fixture.pdf"})), true);
    p.opened("v6-doc");
    same(&mut p, left);
    drop(p);
    let mut p = Phone::of(&net, &a, Options { viewport: Viewport { w: 1280.0, h: 800.0, dpr: 1.0, safe: [0.0; 4] }, ..Options::default() }, ANA);
    assert_eq!(p.cmd("doc.open.open", json!({"id": "v6-doc", "name": "Fixture.pdf"})), true);
    p.opened("v6-doc");
    same(&mut p, left);
    p.no_errors();
}
