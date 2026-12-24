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
        let mut out = vec![];
        p.layout.show_edited(true);
        p.layout.paint(&mut p.doc.tree, &p.vp, &mut out);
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
