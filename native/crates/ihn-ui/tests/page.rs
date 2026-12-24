//! The real page and stylesheets, and `ihn-app` running on them.
mod app;
use app::{page, vp, World, PHONE};
use ihn_app::abi::{ety, mode, ret};
use ihn_ui::dom::Obj;
use ihn_ui::event::Event;
use ihn_ui::tree::Id;
use ihn_ui::ui::Media;

#[test]
fn stylesheets_have_no_unexplained_diagnostics() {
    let ui = page(vp(PHONE), Media::default());
    for d in ui.diagnostics() { println!("{d:?}") }
    let bad: Vec<_> = ui.diagnostics().into_iter().filter(|d| d.reason.is_none()).collect();
    assert!(bad.is_empty(), "{} unexplained", bad.len());
}

#[test]
fn boots_to_welcome() {
    let mut ui = page(vp(PHONE), Media { dark: true, ..Media::default() });
    let mut w = World::boot(&mut ui, mode::DARK_SCHEME, &[]);
    w.frames(&mut ui, 60);
    for l in &w.b.logs { println!("log {l}") }
    assert!(w.b.ready, "not ready");
    let v = ui.doc.by_id("welcome-view");
    assert_ne!(ui.computed_style(v, "display"), "none");
    let r = ui.rect_of(v);
    assert_eq!((r.w, r.h), (412.0, 915.0));
    let home = ui.doc.by_id("drive-home");
    assert!(ui.computed_style(home, "display") == "none" || ui.rect_of(home).w == 0.0 || home == Id::NONE);
    let bad: Vec<_> = ui.diagnostics().into_iter().filter(|d| d.reason.is_none()).collect();
    assert!(bad.is_empty(), "{bad:#?}");
    // Nothing moves on the welcome screen once it is there.
    w.frames(&mut ui, 200);
    assert!(!ui.wants_frame(), "frames requested while idle");
}

/// `tests/v6/e2e/00-boot.spec.mjs`: every op of the ABI and every question, with the answers of the browser.
#[test]
fn abi_selftest() {
    let mut ui = page(vp((1280.0, 800.0, 1.0)), Media { hover: true, fine_pointer: true, ..Media::default() });
    let mut w = World::boot(&mut ui, mode::E2E, &[]);
    w.frames(&mut ui, 10);
    assert_eq!(w.test(&mut ui, "app.selftest", "[]"), "true");
    w.frames(&mut ui, 30);
    for ty in [ety::DRAGOVER, ety::DRAGLEAVE] {
        // The page sends these to the button itself; it is hidden, so not through a point.
        let b = ui.doc.query(Id::BODY, "#ihn-selftest button");
        let (span, r) = (ui.doc.query(Id::BODY, "#ihn-selftest span"), ty == ety::DRAGLEAVE);
        let bits = ui.send(&mut w, Event { related: if r { span } else { Id::NONE }, files: !r, cancelable: true, ..Event::new(ty, Obj::Node(b), 1.0) });
        if !r { assert_eq!(bits, ret::PREVENT_DEFAULT | ret::DROP_COPY) }
    }
    let r: serde_json::Value = serde_json::from_str(&w.test(&mut ui, "app.selftest_result", "[]")).unwrap();
    let want = serde_json::json!({
        "clicks": 1, "pathOk": true, "timer": true, "interval": 2, "frame": true, "idle": true, "finish": true, "work": true, "dragover": true, "dragleave": true, "resized": true, "mutated": true,
        "sync": { "connected": 1, "bodyWidth": 1280, "innerWidth": 1280, "lsSet": true, "lsGet": "ß1", "session": true, "lsMissing": true, "random": true, "lower": "àb", "now": true, "time": true,
            "color": "rgb(255, 0, 0)", "custom": "1", "media": true, "hit": true, "active": true, "capture": false },
    });
    let mut r = r;
    // Answers of the platform's ICU, not of the page.
    for k in ["compare", "number", "date"] { r["sync"].as_object_mut().unwrap().remove(k); }
    assert_eq!(r, want);
    assert!(ui.doc.by_id("ihn-selftest").is_none());
}
