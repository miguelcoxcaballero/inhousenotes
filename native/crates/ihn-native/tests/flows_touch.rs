//! No touch area of a control lies over another control, on the real screens (tests/driver/).
//! Web test: tests/v6/e2e 19-touch-areas (docs/native/FLOWS.md).
#![cfg(all(feature = "ui", feature = "testapi"))]

mod driver;

use driver::user::*;
use driver::*;
use ihn_native::engine::Options;
use ihn_native::ui::Viewport;
use ihn_ui::tree::Id;

const CONTROLS: &str = "button, a[href], input:not([type=hidden]), select, textarea, [role=button], [role=menuitem], [role=tab], [role=switch]";
const LAYERS: &str = "#drive-profile-menu, [role=menu], [role=dialog]";

/// Points of a control's own box where a tap reaches another control whose box does not contain that point.
fn stolen(p: &mut Phone, screen: &str, out: &mut Vec<String>) {
    p.run(500);
    let (controls, layers) = (p.all(CONTROLS), p.all(LAYERS));
    let ui = p.e.page();
    let mut looked = 0;
    for &n in &controls {
        let r = ui.rect_of(n);
        let off = ui.doc.tree.attr(n, "disabled").is_some() || ui.computed_style(n, "visibility") == "hidden" || ui.computed_style(n, "pointer-events") == "none";
        if off || r.w < 8.0 || r.h < 8.0 {
            continue;
        }
        for fx in [0.06, 0.25, 0.5, 0.75, 0.94] {
            for fy in [0.1, 0.5, 0.9] {
                let (x, y) = (r.x + r.w * fx, r.y + r.h * fy);
                let hit = ui.hit(x, y);
                let up = |list: &[Id], from: Id| if list.contains(&from) { Some(from) } else { ui.doc.tree.ancestors(from).find(|a| list.contains(a)) };
                let Some(other) = up(&controls, hit) else { continue };
                if other == n {
                    looked += 1;
                    continue;
                }
                let t = &ui.doc.tree;
                if t.contains(n, other) || t.contains(other, n) || up(&layers, other).is_some_and(|l| !t.contains(l, n)) {
                    continue;
                }
                let name = |n: Id| format!("{} {:?} {:?}", t.tag(n), t.attr(n, "id"), t.attr(n, "class"));
                let what = (name(n), name(other));
                let o = ui.rect_of(other);
                if x < o.x || x > o.x + o.w || y < o.y || y > o.y + o.h {
                    out.push(format!("{screen}: {} ({fx}, {fy}) -> {}", what.0, what.1));
                }
            }
        }
    }
    assert!(looked > 20, "{screen}: only {looked} points reach their own control");
}

fn no_area_covers_another_control(w: f32, h: f32, dpr: f32) {
    let (net, a) = (Net::library(), Dir::new(&format!("touch{w}")));
    net.eval("lib.addScene(mock, 'dense-page', { title: 'Physics notes.pdf' })");
    let like = |url: &str| Options { viewport: Viewport { w, h, dpr, safe: [0.0; 4] }, url: url.into(), ..Options::default() };
    let mut out = vec![];
    let mut p = Phone::of(&net, &a, like(""), ANA);
    p.sees("#drive-recents .drive-card");
    stolen(&mut p, "home", &mut out);
    p.click("#btn-drive-new");
    stolen(&mut p, "create", &mut out);
    p.key("Escape", 0);
    p.run(400);
    p.click("#btn-drive-profile");
    stolen(&mut p, "profile", &mut out);
    p.run(500);
    drop(p);
    let mut p = Phone::of(&net, &a, like("https://inhousenotes.com/?drive=scene-dense-page"), ANA);
    p.opened("scene-dense-page");
    stolen(&mut p, "read", &mut out);
    // A real tap on the left part of the Read/Edit button.
    let [x, y, w, h] = p.e.rect("#mode-toggle-btn").unwrap();
    p.tap_at((x + (w / 4.0).min(12.0), y + h / 2.0));
    p.has("#mode-toggle-btn.is-editing");
    stolen(&mut p, "edit", &mut out);
    p.click("#btn-edit-pages");
    stolen(&mut p, "pages", &mut out);
    assert!(out.is_empty(), "{out:#?}");
}

#[test]
fn on_a_tablet_lying_down() { no_area_covers_another_control(1280.0, 800.0, 2.0); }
#[test]
fn on_a_tablet_standing() { no_area_covers_another_control(800.0, 1280.0, 2.0); }
#[test]
fn on_a_big_phone() { no_area_covers_another_control(412.0, 915.0, 2.625); }
#[test]
fn on_a_small_phone() { no_area_covers_another_control(360.0, 800.0, 3.0); }
