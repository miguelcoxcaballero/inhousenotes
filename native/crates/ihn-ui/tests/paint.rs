//! What `paint` writes for the recorded app states.
mod common;
use common::*;

#[test]
fn every_state_paints_once() {
    let css = css();
    for name in names() {
        let mut p = Page::load(&name, &css);
        let mut out = vec![];
        p.layout.paint(&mut p.doc.tree, &p.vp, &mut out);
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
