//! What `paint` writes for the recorded app states.
//!
//! `IHN_STREAMS=<dir> cargo test -p ihn-ui --test paint every_state` also writes each state's stream to `<dir>/<state>.<viewport>.bin`.
mod common;
use common::*;

#[test]
fn every_state_paints_once() {
    let css = css();
    for name in names() {
        let mut p = Page::load(&name, &css);
        let mut out = p.first_paint();
        if let Ok(d) = std::env::var("IHN_STREAMS") {
            let mut f = vec![];
            for i in 1..5000 { if let Some(m) = p.doc.tree.images.get(i) { ihn_ui::render::image_req(&mut f, i, &m.url) } }
            f.extend_from_slice(&out);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(format!("{d}/{name}.bin"), f).unwrap();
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
