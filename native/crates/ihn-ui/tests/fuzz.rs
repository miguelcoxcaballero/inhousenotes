//! Random input on the real page with `ihn-app` behind it, while the page changes under the fingers: nothing panics,
//! pointer events stay paired, and everything comes to rest.
mod app;
use app::{page, vp, World, PHONE};
use ihn_app::abi::{mode, ptr as pk};
use ihn_ui::event::POINTER;
use ihn_ui::tree::Id;
use ihn_ui::ui::{Media, Ui};
use ihn_ui::{Action, PointerInput, Sample};
use std::collections::HashMap;

struct Rng(u64);
impl Rng {
    fn n(&mut self, n: usize) -> usize { self.0 ^= self.0 << 13; self.0 ^= self.0 >> 7; self.0 ^= self.0 << 17; (self.0 >> 11) as usize % n }
    fn f(&mut self, a: f32, b: f32) -> f32 { a + (b - a) * self.n(10_000) as f32 / 10_000.0 }
}
/// Counts of down/over/enter against their ends, per pointer and target.
fn paired(ui: &mut Ui, open: &mut HashMap<(i32, u32, u8), i32>) {
    for e in std::mem::take(ui.trace.as_mut().unwrap()) {
        if e.ty & POINTER == 0 { continue }
        let ihn_ui::dom::Obj::Node(n) = e.target else { continue };
        let (k, d) = match e.ty & 127 { pk::ENTER => (0, 1), pk::LEAVE => (0, -1), pk::DOWN => (1, 1), pk::UP | pk::CANCEL => (1, -1), _ => continue };
        // Down and up may have different targets, but not different pointers.
        let c = open.entry((e.pointer, if k == 1 { 0 } else { n.0 }, k)).or_default();
        // An element removed under the pointer gets no `leave`; its slot may be used again.
        *c = if k == 0 { (*c + d).min(1) } else { *c + d };
        assert!(*c >= 0 && *c <= 1, "unpaired {:?} for pointer {} on {:?}", e.ty & 127, e.pointer, ui.doc.tree.element(n).map(|x| (x.tag.as_str(), x.id)));
    }
}

#[test]
fn random_input_never_breaks_anything() {
    let rounds: usize = std::env::var("IHN_ROUNDS").ok().and_then(|v| v.parse().ok()).unwrap_or(400);
    let seeds: u64 = std::env::var("IHN_SEEDS").ok().and_then(|v| v.parse().ok()).unwrap_or(2);
    for seed in 1..=seeds {
        let mut r = Rng(0x9e37_79b9_7f4a_7c15 ^ seed.wrapping_mul(0xdead_beef_cafe));
        let mut ui = page(vp(PHONE), Media { hover: seed % 2 == 0, ..Media::default() });
        ui.trace = Some(vec![]);
        let mut w = World::boot(&mut ui, mode::E2E, &[]);
        w.frames(&mut ui, 20);
        let views = ["welcome-view", "drive-home", "editor-view", "share-modal-overlay", "drive-profile-menu", "eraser-menu", "pages-panel", "drive-create-menu"];
        // Finger, second finger, mouse, pen: where they are while down.
        let mut down: [Option<(f32, f32)>; 4] = [None; 4];
        let mut open = HashMap::new();
        for _ in 0..rounds {
            let i = r.n(4);
            let (ptype, id) = [(pk::TOUCH, 11), (pk::TOUCH, 12), (pk::MOUSE, 1), (pk::PEN, 13)][i];
            let ends = r.n(4) == 0;
            let (action, at) = match down[i] {
                None if i < 2 || r.n(3) > 0 => (Action::Down, (r.f(0.0, 412.0), r.f(0.0, 915.0))),
                None => (Action::Hover, (r.f(-5.0, 420.0), r.f(-5.0, 920.0))),
                Some(p) if ends => (if r.n(8) == 0 { Action::Cancel } else { Action::Up }, p),
                Some(p) => (Action::Move, (p.0 + r.f(-40.0, 40.0), p.1 + r.f(-90.0, 90.0))),
            };
            down[i] = matches!(action, Action::Down | Action::Move).then_some(at);
            let buttons = down[i].is_some() as u32;
            let t = w.b.now + r.f(0.0, 8.0) as f64;
            ui.pointer(&mut w, PointerInput { action, ptype, id, button: if matches!(action, Action::Down | Action::Up) { 0 } else { -1 }, mods: 0, samples: vec![Sample { x: at.0, y: at.1, t, pressure: 0.5, tilt_x: 0.0, tilt_y: 0.0, buttons }] });
            match r.n(40) {
                0 => { let k = ["Tab", "Enter", " ", "Escape", "ArrowDown", "PageDown", "a", "End"][r.n(8)]; ui.key(&mut w, true, k, k, 0, false, t); ui.key(&mut w, false, k, k, 0, false, t); }
                1 => { ui.wheel(&mut w, at.0 as f64, at.1 as f64, 0.0, r.f(-300.0, 300.0) as f64, 0, t); }
                2 | 3 => { let v = ui.doc.by_id(views[r.n(views.len())]); if v.some() { ui.doc.class(v, "hidden", r.n(3) == 0); ui.doc.class(v, "visible", r.n(3) != 0); ui.doc.inline(v, "display", [None, Some("block"), Some("flex"), Some("none")][r.n(4)]); } }
                4 => { let all = ui.doc.tree.len(); let n = Id(4 + r.n(all - 4) as u32); if ui.doc.tree[n].live && ui.doc.tree[n].connected && ui.doc.tree.element(n).is_some() && ui.doc.tree[n].parent != Id::BODY && n != Id::BODY { ui.doc.remove(n) } }
                5 => { let v = [(412.0, 915.0, 2.625), (915.0, 412.0, 2.625), (820.0, 1180.0, 2.0)][r.n(3)]; ui.set_viewport(vp(v)); }
                6 => ui.focus_change(&mut w, r.n(2) == 0),
                7 => { ui.cancel_dialog(&mut w); }
                _ => {}
            }
            for q in ui.take_requests() { if let ihn_ui::ui::Request::Select { key, .. } = q { ui.select_option(&mut w, key, 1) } }
            if r.n(3) == 0 { w.frame(&mut ui, r.f(4.0, 34.0) as f64); }
            paired(&mut ui, &mut open);
        }
        // Everybody lifts; motion ends.
        for (i, (ptype, id)) in [(pk::TOUCH, 11), (pk::TOUCH, 12), (pk::MOUSE, 1), (pk::PEN, 13)].into_iter().enumerate() {
            if let Some(p) = down[i] { let t = w.b.now; ui.pointer(&mut w, PointerInput { action: Action::Up, ptype, id, button: 0, mods: 0, samples: vec![Sample { x: p.0, y: p.1, t, pressure: 0.0, tilt_x: 0.0, tilt_y: 0.0, buttons: 0 }] }); }
        }
        paired(&mut ui, &mut open);
        w.frames(&mut ui, 600);
        assert!(open.iter().all(|((_, _, k), n)| *k == 0 || *n == 0), "a pointer is still down");
        assert!(ui.next_deadline().is_none(), "something waits");
        // Endless animations of visible spinners aside, nothing asks for frames.
        assert!(!ui.wants_frame() || ui.doc.anims.count() > 0, "still busy (seed {seed})");
    }
}
