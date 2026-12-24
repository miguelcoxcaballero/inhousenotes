//! Boxes that change their part in the layout keep one consistent box tree.
mod app;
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
