//! Boxes that change their part in the layout keep one consistent box tree.
mod app;
mod common;
use app::{page, vp, PHONE};
use ihn_ui::ui::Media;

/// A flex box that becomes a block while its children change too: the old box must not take the children back, or its
/// slot is freed under them and the next box that gets it closes a cycle of parents (`update` never returned).
#[test]
fn a_box_that_changes_its_display_keeps_its_children() {
    let mut ui = page(vp(PHONE), Media::default());
    ui.layout_now();
    let v = ui.doc.by_id("share-modal-overlay");
    for _ in 0..3 {
        ui.doc.class(v, "hidden", false);
        ui.doc.class(v, "visible", true);
        ui.doc.inline(v, "display", Some("flex"));
        ui.layout_now();
        ui.doc.class(v, "visible", false);
        ui.doc.inline(v, "display", Some("block"));
        ui.layout_now();
    }
    ui.set_viewport(vp((820.0, 1180.0, 2.0)));
    ui.layout_now();
}

/// A platform call per text run must not become a cost of every frame: the fonts of the device are asked for texts that
/// were not there before, and not at all while nothing but the scroll position or the bundled faces' texts change.
#[test]
fn the_device_measures_a_text_once_per_layout_of_it() {
    use common::{css, Page};
    use ihn_ui::text::{Fallback, FontKey, Fonts, Raw};
    use std::{cell::RefCell, rc::Rc};
    struct Count(Rc<RefCell<Vec<String>>>);
    impl Fallback for Count {
        fn advance(&mut self, k: &FontKey, t: &str, out: &mut Vec<f32>) { self.0.borrow_mut().push(t.into()); out.extend(t.chars().map(|_| k.size * 0.6)) }
        fn raw(&mut self, _: &FontKey) -> Raw { Raw { ascent: 0.93, descent: 0.24, gap: 0.0, x_height: 0.53, underline: 0.1, thickness: 0.05 } }
    }
    let asked = Rc::new(RefCell::new(vec![]));
    let mut p = Page::load("home-long-list-top.phone-360", &css());
    // Every card gets a badge in the system font and a name that Comfortaa cannot draw.
    let cards: Vec<_> = p.els.iter().copied().filter(|e| p.doc.tree.element(*e).unwrap().classes.iter().any(|c| c.as_str() == "drive-card-title")).collect();
    for (i, c) in cards.iter().enumerate() { p.doc.set_html(*c, &format!("Документ {i} 数学<span style=\"font:500 11px/1.3 sans-serif\">Waiting to upload</span>")); }
    let mut fonts = Fonts::bundled();
    fonts.set_fallback(Box::new(Count(asked.clone())));
    p.layout = ihn_ui::layout::Layout::new(fonts);
    p.settle();
    let first = asked.borrow().len();
    let texts: std::collections::HashSet<String> = asked.borrow().iter().cloned().collect();
    println!("{} cards: {first} questions, {} texts: {texts:?}", cards.len(), texts.len());
    assert!(cards.len() >= 120 && texts.len() < 12, "{} cards, {} texts", cards.len(), texts.len());
    // Scrolling, and a text of a bundled face.
    asked.borrow_mut().clear();
    let mut out = vec![];
    p.layout.paint(&mut p.doc.tree, &p.vp, &mut out);
    let home = p.find("drive-main-scroll");
    out.clear();
    p.scroll(home, 300.0);
    p.layout.paint(&mut p.doc.tree, &p.vp, &mut out);
    assert!(!out.is_empty());
    assert_eq!(asked.borrow().len(), 0, "{:?}", asked.borrow());
    p.doc.set_html(cards[0], "Another name");
    p.settle();
    assert_eq!(asked.borrow().len(), 0, "{:?}", asked.borrow());
}

/// How long a layout takes (limits hold for release builds).
#[test]
fn layout_timings() {
    use common::{css, fonts, Page};
    use std::time::Instant;
    let best = |v: Vec<f64>| v.into_iter().fold(f64::MAX, f64::min);
    let n = if cfg!(debug_assertions) { 2 } else { 60 };
    let mut p = Page::load("home-long-list-top.phone-360", &css());
    let class = |p: &Page, c: &str| p.els.iter().copied().filter(|e| p.doc.tree.element(*e).unwrap().classes.iter().any(|x| x.as_str() == c)).collect::<Vec<_>>();
    // The recorded library is larger: 60 cards stay.
    for c in class(&p, "drive-card").into_iter().skip(60) { p.doc.remove(c) }
    p.els.retain(|e| p.doc.tree[*e].connected);
    p.settle();
    let cards = class(&p, "drive-card").len();
    let full = best((0..n).map(|_| { p.layout = ihn_ui::layout::Layout::new(fonts()); let t = Instant::now(); p.layout.update(&mut p.doc.tree, &p.vp); t.elapsed().as_secs_f64() * 1e3 }).collect());
    let mut out = vec![];
    p.layout.paint(&mut p.doc.tree, &p.vp, &mut out);
    let title = class(&p, "drive-card-title")[7];
    let mut paint = vec![];
    let text = best((0..n).map(|i| {
        p.doc.set_html(title, &format!("Name number {i}"));
        p.doc.style.flush(&mut p.doc.tree, &mut p.doc.anims);
        let t = Instant::now();
        p.layout.update(&mut p.doc.tree, &p.vp);
        let e = t.elapsed().as_secs_f64() * 1e3;
        out.clear();
        let t = Instant::now();
        p.layout.paint(&mut p.doc.tree, &p.vp, &mut out);
        paint.push(t.elapsed().as_secs_f64() * 1e3);
        e
    }).collect());
    println!("{cards} cards: full layout {full:.2} ms, layout after a text change {text:.3} ms, its paint {:.3} ms", best(paint));
    assert_eq!(cards, 60);
    if !cfg!(debug_assertions) { assert!(full < 4.0 && text < 0.5) }
}
