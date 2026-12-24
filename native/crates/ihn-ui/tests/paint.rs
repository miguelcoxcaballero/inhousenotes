//! What `paint` writes for the recorded app states.
//!
//! `IHN_STREAMS=<dir> cargo test -p ihn-ui --test paint every_state` also writes each state's stream to `<dir>/<state>.<viewport>.bin`
//! and what it needs first, the requests for its images and the pixels of its canvases, to `….images.bin` and `….canvases.bin`.
//! The pixels are the files that `native/tools/record-boxes.mjs` left in `IHN_SHOTS` (default test-results/ihn-ui-shots).
mod common;
use common::*;
use ihn_ui::tree::Id;

/// A record with canvas commands (`ihn-core::render::cmd::op`), as the app sends them.
fn commands(out: &mut Vec<u8>, c: Vec<u8>) { if !c.is_empty() { out.extend([2, 1]); out.extend((c.len() as u32).to_le_bytes()); out.extend(c) } }

/// Requests for the images of the page, and drawings that put Chromium's pixels on its canvases.
fn pictures(p: &Page) -> (Vec<u8>, Vec<u8>) {
    let shots = shots();
    let file = |k: usize| Some(shots.join(format!("{}.{k}.png", p.name))).filter(|f| f.is_file()).map(|f| format!("file://{}", f.display()));
    let index: std::collections::HashMap<Id, usize> = p.els.iter().enumerate().map(|(k, id)| (*id, k)).collect();
    let mut large = std::collections::HashMap::new();
    for (id, k) in &index { if let (Some(f), "img") = (file(*k), p.doc.tree.tag(*id)) { large.insert(p.doc.tree.element(*id).unwrap().image, f); } }
    let (mut first, mut load, mut draw) = (vec![], vec![], vec![]);
    for (i, url) in p.images() { ihn_ui::render::image_req(&mut first, i, large.get(&i).unwrap_or(&url)) }
    let int = |o: &mut Vec<u8>, v: u32| o.extend(v.to_le_bytes());
    for (k, id) in p.els.iter().enumerate() {
        let (Some(f), "canvas") = (file(k), p.doc.tree.tag(*id)) else { continue };
        let (n, size) = (k as u32 + 1, &p.fx["els"][k]["n"]);
        load.push(47); int(&mut load, n); int(&mut load, n); int(&mut load, f.len() as u32); load.extend(f.as_bytes());
        draw.push(2); int(&mut draw, n); int(&mut draw, ihn_ui::paint::canvas_key(&p.doc.tree, *id));
        for (op, side) in [(4, 0), (5, 1)] { draw.push(op); int(&mut draw, n); int(&mut draw, size[side].as_u64().unwrap() as u32) }
        draw.push(6); int(&mut draw, n); draw.push(1);
        draw.extend([36, 1]); int(&mut draw, n); draw.push(2); draw.extend([0; 16]);
    }
    commands(&mut first, load);
    let mut out = vec![];
    commands(&mut out, draw);
    (first, out)
}

#[test]
fn every_state_paints_once() {
    let css = css();
    for name in names() {
        let mut p = Page::load(&name, &css);
        // The app has an update sheet of its own, not the web's.
        if name.starts_with("updater-") { let d = p.find("inhouse-services-update"); assert!(d != Id::NONE); p.doc.inline(d, "display", Some("none")); p.settle(); }
        let mut out = p.first_paint();
        if let Ok(d) = std::env::var("IHN_STREAMS") {
            std::fs::create_dir_all(&d).unwrap();
            let (images, canvases) = pictures(&p);
            std::fs::write(format!("{d}/{name}.images.bin"), images).unwrap();
            std::fs::write(format!("{d}/{name}.canvases.bin"), canvases).unwrap();
            std::fs::write(format!("{d}/{name}.bin"), &out).unwrap();
        }
        let s = p.layout.paint_stats();
        println!("{name}: {} bytes, {s:?}", out.len());
        assert!(!out.is_empty());
        // Nothing changed: nothing is sent.
        out.clear();
        p.layout.update(&mut p.doc.tree, &p.vp);
        p.layout.paint(&mut p.doc.tree, &p.vp, &mut out);
        assert!(out.is_empty(), "{name}: {:?}", p.layout.paint_stats());
    }
}

/// The platform finds a canvas by the key that its `BIND` command carried.
#[test]
fn canvas_items_carry_the_key_of_the_binding() {
    let mut p = Page::html(r#"<canvas id="a" width="4" height="4"></canvas><canvas id="b" data-live-ink width="4" height="4"></canvas>"#, "", 100.0, 100.0, 1.0);
    let mut s = raster::Scene::default();
    s.apply(&p.first_paint());
    let keys: Vec<u32> = s.layers.values().flat_map(|l| &l.ops).filter_map(|o| if let raster::Op::Canvas(k, ..) = o { Some(*k) } else { None }).collect();
    let (a, b) = (p.find("a"), p.find("b"));
    assert_eq!(keys, [a.0, b.0 | 1 << 31]);
    assert_eq!(keys, [a, b].map(|n| ihn_ui::paint::canvas_key(&p.doc.tree, n)));
    assert_eq!(ihn_ui::paint::canvas_node(keys[1]), b);
}

/// Scrolling, fading and moving send properties; a new text sends the one layer that shows it.
#[test]
fn motion_sends_properties_only() {
    let mut p = Page::load("home-long-list-top.phone-360", &css());
    let mut s = raster::Scene::default();
    s.apply(&p.first_paint());
    let mut step = |p: &mut Page, what: &str, max: [usize; 4]| {
        p.settle();
        let mut out = vec![];
        p.layout.paint(&mut p.doc.tree, &p.vp, &mut out);
        s.apply(&out);
        println!("{what}: {:?} (layers, properties, freed, others), {} bytes", s.counts, out.len());
        assert!(s.counts.iter().zip(max).all(|(n, m)| *n <= m) && s.counts[0] + s.counts[1] > 0, "{what}: {:?}", s.counts);
    };
    let home = p.find("drive-main-scroll");
    for y in [40.0, 41.5, 900.0] { p.scroll(home, y); step(&mut p, "scroll", [0, 1, 0, 0]) }
    let class = |p: &Page, e: Id, c: &str| p.doc.tree.element(e).is_some_and(|n| n.classes.iter().any(|x| x.as_str() == c));
    let card_of = |p: &Page, e: Id| p.doc.tree.ancestors(e).find(|a| class(p, *a, "drive-card"));
    let title = p.els.iter().copied().find(|e| class(&p, *e, "drive-card-title") && p.layout.geom(*e).is_some() && card_of(&p, *e).is_some()).unwrap();
    let card = card_of(&p, title).unwrap();
    // The first step makes the card a layer of its own.
    p.doc.inline(card, "transform", Some("scale(.99)")); p.doc.inline(card, "opacity", Some(".9")); step(&mut p, "a card becomes a layer", [3, 9, 9, 0]);
    for (k, v) in [("transform", "scale(.97)"), ("transform", "translate(3px, 4px) rotate(2deg)"), ("opacity", ".5")] { p.doc.inline(card, k, Some(v)); step(&mut p, v, [0, 1, 0, 0]) }
    p.doc.set_html(title, "Another name");
    step(&mut p, "a new name", [1, 0, 0, 0]);
}

/// `position: fixed` in a scroller that is a stacking context stands still, in front of what scrolls.
#[test]
fn fixed_boxes_in_a_scrolling_context_are_painted() {
    let css = "body{margin:0} #a{position:fixed;inset:0;overflow-y:auto;z-index:3} #b{height:500px;background:#00f} #c{position:fixed;left:0;bottom:0;width:100px;height:40px;background:#f00;z-index:1}";
    let mut p = Page::html(r#"<div id="a"><div id="b"></div><div id="c"></div></div>"#, css, 100.0, 100.0, 1.0);
    let (mut fonts, sys) = (fonts(), System::load());
    let mut s = raster::Scene::default();
    s.apply(&p.first_paint());
    let (a, c) = (p.find("a"), p.find("c"));
    // It may also come later, as a sheet does.
    for show in ["none", "block"] {
        p.doc.inline(c, "display", Some(show));
        p.settle();
        let mut out = vec![];
        p.layout.paint(&mut p.doc.tree, &p.vp, &mut out);
        s.apply(&out);
        let red = raster::draw(&mut s, &mut fonts, &sys, 100, 100, 1.0).px.pixel(50, 80).unwrap().red();
        assert_eq!(red, if show == "none" { 0 } else { 255 }, "display: {show}");
    }
    for y in [0.0, 200.0] {
        p.scroll(a, y);
        let mut out = vec![];
        p.layout.paint(&mut p.doc.tree, &p.vp, &mut out);
        s.apply(&out);
        let px = raster::draw(&mut s, &mut fonts, &sys, 100, 100, 1.0).px;
        let at = |x, y| { let c = px.pixel(x, y).unwrap(); (c.red(), c.green(), c.blue()) };
        assert_eq!((at(50, 80), at(50, 30)), ((255, 0, 0), (0, 0, 255)), "scrolled by {y}");
    }
}
