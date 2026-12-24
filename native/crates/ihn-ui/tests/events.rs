//! Event order of input, focus, forms, dialogs and scrolling, as recorded from Chromium 143.
mod app;
use ihn_app::abi::{ety, listen, ptr as pk, Node, OutBuf};
use ihn_app::host::Ask;
use ihn_ui::event::POINTER;
use ihn_ui::tree::Id;
use ihn_ui::ui::{Media, Request, Sink, Ui, Viewport};
use ihn_ui::{Action, Fonts, PointerInput, Sample};

/// Prevents the default of the listed event types.
#[derive(Default)]
struct S { prevent: Vec<u8>, calls: Vec<(u32, u8)>, ops: Option<(u8, OutBuf)> }
impl Sink for S {
    fn event(&mut self, ui: &mut Ui, _: u32, p: &[u8]) -> u32 {
        let id = u32::from_le_bytes(p[..4].try_into().unwrap());
        let ty = (id & 255) as u8;
        self.calls.push((id, ty));
        if let Some((t, mut o)) = self.ops.take() { if t == ty { run(ui, &mut o) } else { self.ops = Some((t, o)) } }
        self.prevent.contains(&ty) as u32
    }
}
fn run(ui: &mut Ui, o: &mut OutBuf) {
    let b = std::mem::take(&mut o.w.buf);
    let mut i = 0;
    while i < b.len() { let n = u32::from_le_bytes(b[i + 2..i + 6].try_into().unwrap()) as usize; ui.apply(b[i + 1], &b[i + 6..i + 6 + n]); i += 6 + n }
}
struct T { ui: Ui, s: S, t: f64, o: OutBuf }
const P: [&str; 12] = ["down", "move", "up", "cancel", "over", "out", "enter", "leave", "gotcapture", "lostcapture", "rawupdate", "?"];
fn name(ty: u8) -> String {
    if ty & POINTER != 0 {
        let k = ty & 127;
        let i = [pk::DOWN, pk::MOVE, pk::UP, pk::CANCEL, pk::OVER, pk::OUT, pk::ENTER, pk::LEAVE, pk::GOT_CAPTURE, pk::LOST_CAPTURE, pk::RAW_UPDATE].iter().position(|x| *x == k).unwrap_or(11);
        return format!("p{}", P[i]);
    }
    ety::LISTED.split(' ').nth(ty as usize - 1).unwrap().into()
}
impl T {
    fn new(body: &str) -> T { T::with(body, Media::default()) }
    fn with(body: &str, m: Media) -> T {
        let mut ui = Ui::new(&format!("<html><head><style>body{{margin:0}} *{{box-sizing:border-box}} div,button,input,label{{display:block}}</style></head><body>{body}</body></html>"), &[], Fonts::bundled(), Viewport { w: 400.0, h: 600.0, dpr: 1.0, safe: [0.0; 4] }, m);
        ui.trace = Some(vec![]);
        let mut t = T { ui, s: S::default(), t: 1000.0, o: OutBuf::default() };
        t.frame();
        t.log();
        t
    }
    fn id(&self, s: &str) -> Id { self.ui.doc.by_id(s) }
    fn node(&mut self, s: &str) -> Node { let n = self.o.bind(s); self.apply(); n }
    fn apply(&mut self) { run(&mut self.ui, &mut self.o); self.ui.pump(&mut self.s) }
    fn listen(&mut self, s: &str, ty: &str, code: u8, bits: u8) { let n = self.node(s); self.o.listen(n, ty, n.0 << 8 | code as u32, bits); self.apply() }
    fn at(&mut self, a: Action, ptype: u8, id: i32, x: f32, y: f32, button: i32, buttons: u32) -> bool {
        let s = Sample { x, y, t: self.t, pressure: 0.5, tilt_x: 0.0, tilt_y: 0.0, buttons };
        self.ui.pointer(&mut self.s, PointerInput { action: a, ptype, id, button, mods: 0, samples: vec![s] })
    }
    fn touch(&mut self, a: Action, x: f32, y: f32) -> bool { self.at(a, pk::TOUCH, 7, x, y, 0, (a != Action::Up) as u32) }
    fn tap(&mut self, x: f32, y: f32) { self.touch(Action::Down, x, y); self.t += 20.0; self.touch(Action::Up, x, y); }
    fn mouse(&mut self, a: Action, x: f32, y: f32) -> bool { let b = matches!(a, Action::Down | Action::Move) as u32; self.at(a, pk::MOUSE, 1, x, y, 0, b) }
    fn click(&mut self, x: f32, y: f32) { self.mouse(Action::Hover, x, y); self.log(); self.mouse(Action::Down, x, y); self.t += 20.0; self.mouse(Action::Up, x, y); }
    fn key(&mut self, k: &str) -> bool { let a = self.ui.key(&mut self.s, true, k, k, 0, false, self.t); self.ui.key(&mut self.s, false, k, k, 0, false, self.t); a }
    fn frame(&mut self) {
        self.t += 16.0;
        self.ui.frame(&mut self.s, self.t);
        assert!(self.ui.next_deadline().is_none_or(|d| d > self.t), "deadline in the past");
        self.ui.settle(&mut self.s);
        self.ui.paint(&mut vec![]);
    }
    fn frames(&mut self, n: usize) { for _ in 0..n { self.frame() } }
    /// `type#id` of the events since the last call.
    fn log(&mut self) -> String {
        let v = std::mem::take(self.ui.trace.as_mut().unwrap());
        v.iter().map(|e| {
            let id = if let ihn_ui::dom::Obj::Node(n) = e.target { self.ui.doc.tree.element(n).map_or("?".into(), |x| x.id.map_or(x.tag.as_str().to_string(), |i| i.as_str().to_string())) } else { "-".into() };
            format!("{}#{id}", name(e.ty))
        }).collect::<Vec<_>>().join(" ")
    }
    /// Without the boundary events of ancestors.
    fn log_of(&mut self, ids: &[&str]) -> String { self.log().split(' ').filter(|e| ids.contains(&e.split('#').nth(1).unwrap_or(""))).collect::<Vec<_>>().join(" ") }
    fn active(&mut self) -> String { let f = self.ui.doc.tree.focus; if f.is_none() { "body".into() } else { self.ui.doc.tree.element(f).unwrap().id.unwrap().as_str().into() } }
    fn visible(&self) -> bool { let f = self.ui.doc.tree.focus; f.some() && self.ui.doc.tree[f].state & ihn_ui::css::selector::state::FOCUS_VISIBLE != 0 }
    fn scroll(&self, s: &str) -> f32 { self.ui.doc.tree[self.id(s)].scroll.1 }
}
const TWO: &str = "<div id=p><button id=a style='height:50px;width:100px'>A</button><button id=b style='height:50px;width:100px'>B</button></div>";

#[test]
fn tap() {
    let mut t = T::new(TWO);
    t.tap(10.0, 10.0);
    assert_eq!(t.log_of(&["a"]), "pover#a penter#a pdown#a touchstart#a gotpointercapture#a pup#a lostpointercapture#a pout#a pleave#a touchend#a mouseenter#a mousemove#a mousedown#a focus#a focusin#a mouseup#a click#a".replace("gotpointercapture", "pgotcapture").replace("lostpointercapture", "plostcapture"));
    assert_eq!(t.active(), "a");
    // Tapping elsewhere takes focus away.
    t.t += 1000.0;
    t.tap(300.0, 500.0);
    assert_eq!(t.active(), "body");
}
#[test]
fn prevented_touchstart_has_no_mouse_events() {
    let mut t = T::new(TWO);
    t.listen("a", "touchstart", ety::TOUCHSTART, 0);
    t.s.prevent = vec![ety::TOUCHSTART];
    t.tap(10.0, 10.0);
    let l = t.log();
    assert!(!l.contains("mouse") && !l.contains("click"), "{l}");
    // A passive listener cannot prevent.
    let mut t = T::new(TWO);
    t.listen("a", "touchstart", ety::TOUCHSTART, listen::PASSIVE);
    t.s.prevent = vec![ety::TOUCHSTART];
    t.tap(10.0, 10.0);
    assert!(t.log().contains("click#a"));
}
#[test]
fn prevented_pointerdown_clicks_without_focus() {
    let mut t = T::new(TWO);
    t.listen("a", "pointerdown", 1, 0);
    t.s.prevent = vec![1];
    t.tap(10.0, 10.0);
    let l = t.log();
    assert!(l.contains("click#a") && !l.contains("mousedown") && !l.contains("focus"), "{l}");
    t.log();
    t.click(10.0, 10.0);
    let l = t.log();
    assert!(l.contains("click#a") && !l.contains("mousedown") && !l.contains("focus"), "{l}");
}
#[test]
fn mouse_click() {
    let mut t = T::new(TWO);
    t.mouse(Action::Hover, 10.0, 10.0);
    assert_eq!(t.log_of(&["a"]), "pover#a penter#a mouseenter#a pmove#a mousemove#a".replace("pmove", "prawupdate#a pmove"));
    t.mouse(Action::Down, 10.0, 10.0);
    t.mouse(Action::Up, 10.0, 10.0);
    assert_eq!(t.log_of(&["a"]), "pdown#a mousedown#a focus#a focusin#a pup#a mouseup#a click#a");
    assert!(!t.visible());
    // Down on one, up on the other: the click goes to what both are in.
    t.mouse(Action::Down, 10.0, 10.0);
    t.mouse(Action::Move, 10.0, 60.0);
    t.log();
    t.mouse(Action::Up, 10.0, 60.0);
    assert_eq!(t.log(), "pup#b mouseup#b click#p");
}
#[test]
fn hover_and_active_states() {
    let mut t = T::new("<style>#a{color:rgb(1,2,3)}#a:hover{color:rgb(4,5,6)}#a:active{color:rgb(7,8,9)}</style><button id=a style='height:50px;width:100px'>A</button>");
    // `<style>` in the body counts too.
    let a = t.id("a");
    assert_eq!(t.ui.computed_style(a, "color"), "rgb(1, 2, 3)");
    t.mouse(Action::Hover, 10.0, 10.0);
    assert_eq!(t.ui.computed_style(a, "color"), "rgb(4, 5, 6)");
    t.mouse(Action::Down, 10.0, 10.0);
    assert_eq!(t.ui.computed_style(a, "color"), "rgb(7, 8, 9)");
    t.mouse(Action::Up, 10.0, 10.0);
    t.mouse(Action::Hover, 300.0, 300.0);
    assert_eq!(t.ui.computed_style(a, "color"), "rgb(1, 2, 3)");
}
#[test]
fn disabled_buttons_get_pointer_events_only() {
    let mut t = T::new("<div id=p><button id=a disabled style='height:50px;width:100px'>A</button></div>");
    t.click(10.0, 10.0);
    assert_eq!(t.log(), "pdown#a pup#a");
}
#[test]
fn capture_keeps_the_target() {
    let mut t = T::new(TWO);
    let a = t.node("a");
    t.mouse(Action::Hover, 10.0, 10.0);
    t.mouse(Action::Down, 10.0, 10.0);
    t.o.pointer_capture(a, 1, true);
    t.apply();
    assert_eq!(t.ui.ask(Ask::Capture, &format!("{}\u{0}1", a.0)), "1");
    t.log();
    t.mouse(Action::Move, 10.0, 60.0);
    assert_eq!(t.log(), "pgotcapture#a prawupdate#a pmove#a mousemove#a");
    t.mouse(Action::Up, 10.0, 60.0);
    let l = t.log();
    assert!(l.starts_with("pup#a mouseup#a plostcapture#a click#a pout#a pleave#a"), "{l}");
    assert!(l.contains("pover#b"));
}
#[test]
fn focus_order_and_removal() {
    let mut t = T::new(TWO);
    let (a, b) = (t.node("a"), t.node("b"));
    t.o.focus(a, true);
    t.apply();
    t.log();
    t.o.focus(b, true);
    t.apply();
    assert_eq!(t.log(), "blur#a focusout#a focus#b focusin#b");
    t.o.remove(b);
    t.apply();
    assert_eq!(t.log(), "blur#b focusout#b");
    assert_eq!(t.active(), "body");
    // Hidden: at the next frame.
    t.o.focus(a, true);
    t.apply();
    t.o.style(a, "display", Some("none"));
    t.apply();
    t.log();
    t.frame();
    assert_eq!(t.log(), "blur#a focusout#a");
}
#[test]
fn labels_checkboxes_and_radios() {
    let mut t = T::new("<label id=l style='height:40px;padding-left:60px'>text<input type=checkbox id=c></label><input type=radio name=r id=r1 checked><input type=radio name=r id=r2>");
    t.click(10.0, 10.0);
    assert_eq!(t.log_of(&["l", "c"]).split(' ').filter(|e| !e.starts_with('p') && !e.starts_with("mouse")).collect::<Vec<_>>().join(" "), "click#l focus#c focusin#c click#c input#c change#c");
    let c = t.id("c");
    let on = |t: &T, i: Id| t.ui.doc.tree.element(i).unwrap().form.as_ref().unwrap().checked;
    assert!(on(&t, c));
    t.listen("c", "click", ety::CLICK, 0);
    t.s.prevent = vec![ety::CLICK];
    t.log();
    t.key(" ");
    assert_eq!(t.log(), "keydown#c keyup#c click#c");
    assert!(on(&t, c), "prevented: back to checked");
    t.s.prevent.clear();
    let n = t.node("r1");
    t.o.focus(n, true);
    t.apply();
    t.log();
    t.key("ArrowDown");
    assert_eq!(t.log(), "keydown#r1 blur#r1 focusout#r1 focus#r2 focusin#r2 click#r2 input#r2 change#r2 keyup#r2");
    let (r1, r2) = (t.id("r1"), t.id("r2"));
    assert!(!on(&t, r1) && on(&t, r2));
}
#[test]
fn keyboard_activation_and_tab() {
    let mut t = T::new("<form id=f><button id=a type=button>A</button><input id=i value=x><button id=s>Go</button></form>");
    t.key("Tab");
    assert_eq!(t.active(), "a");
    assert!(t.visible());
    t.log();
    t.key("Enter");
    assert_eq!(t.log(), "keydown#a click#a keyup#a");
    t.key(" ");
    assert_eq!(t.log(), "keydown#a keyup#a click#a");
    t.key("Tab");
    assert_eq!(t.active(), "i");
    assert_eq!(t.ui.doc.tree.element(t.id("i")).unwrap().form.as_ref().unwrap().sel, (0, 1));
    let key = t.id("i").0;
    t.ui.text_edit(&mut t.s, key, "xyz", (3, 3), 0);
    t.log();
    t.key("Enter");
    assert_eq!(t.log(), "keydown#i change#i click#s submit#f keyup#i");
    t.ui.key(&mut t.s, true, "Tab", "Tab", ihn_app::abi::ev::SHIFT, false, 0.0);
    assert_eq!(t.active(), "a");
}
#[test]
fn text_fields_fire_change_on_blur() {
    let mut t = T::new("<input id=i>");
    let n = t.node("i");
    t.o.focus(n, true);
    t.apply();
    let key = t.id("i").0;
    t.log();
    t.ui.text_edit(&mut t.s, key, "añ😀", (4, 4), 0);
    assert_eq!(t.log(), "input#i");
    assert_eq!(t.ui.doc.tree.element(t.id("i")).unwrap().form.as_ref().unwrap().sel, (7, 7), "UTF-16 to bytes");
    t.ui.text_edit(&mut t.s, key, "añ😀", (0, 0), 2);
    assert_eq!(t.log(), "change#i blur#i focusout#i");
}
#[test]
fn range_by_touch_mouse_and_keys() {
    let mut t = T::new("<input id=r type=range min=0 max=100 value=50 style='width:216px;height:20px;margin:0'>");
    let v = |t: &T| t.ui.doc.tree.element(t.id("r")).unwrap().form.as_ref().unwrap().value.clone();
    t.touch(Action::Down, 58.0, 10.0);
    assert_eq!(v(&t), "25");
    t.touch(Action::Move, 108.0, 10.0);
    t.touch(Action::Up, 108.0, 10.0);
    assert_eq!(v(&t), "50");
    let l = t.log_of(&["r"]);
    assert!(l.ends_with("change#r") || l.contains("touchend#r"), "{l}");
    assert!(!l.contains("click") && !l.contains("mouse") && !l.contains("change#r change"), "{l}");
    t.log();
    t.click(158.0, 10.0);
    assert_eq!(t.log(), "pdown#r mousedown#r input#r focus#r focusin#r pup#r mouseup#r change#r click#r");
    t.key("ArrowRight");
    assert_eq!(v(&t), "76");
    // On the thumb nothing moves.
    t.log();
    t.click(162.0, 10.0);
    assert!(!t.log().contains("input"));
}
const SCROLL: &str = "<div id=s style='height:200px;overflow-y:auto'><div id=c style='height:2000px'>x</div></div>";
#[test]
fn touch_scroll_fling_and_catch() {
    let mut t = T::new(SCROLL);
    t.touch(Action::Down, 50.0, 150.0);
    for i in 1..=8 { t.t += 10.0; t.touch(Action::Move, 50.0, 150.0 - 12.0 * i as f32); }
    let l = t.log();
    assert!(l.contains("pcancel#c plostcapture#c pout#c pleave#c"), "{l}");
    assert!(t.scroll("s") > 70.0, "{}", t.scroll("s"));
    assert!(!l.contains("plostcapture") || !l.split("pcancel").nth(1).unwrap().contains("pmove"));
    t.t += 5.0;
    let before = t.scroll("s");
    t.touch(Action::Up, 50.0, 54.0);
    assert!(!t.log().contains("click"));
    t.frames(5);
    assert!(t.scroll("s") > before + 30.0 && t.ui.wants_frame());
    assert!(t.log().contains("scroll#s"));
    // A finger stops it, and resting there neither taps, nor long-presses, nor asks for frames.
    t.touch(Action::Down, 50.0, 100.0);
    let at = t.scroll("s");
    t.log();
    t.frames(60);
    assert_eq!(t.scroll("s"), at);
    assert!(!t.ui.wants_frame());
    assert_eq!(t.ui.next_deadline(), None);
    t.touch(Action::Up, 50.0, 100.0);
    let l = t.log();
    assert!(!l.contains("click") && !l.contains("contextmenu"), "{l}");
    // A complete fling comes to rest and says so once.
    t.touch(Action::Down, 50.0, 150.0);
    for i in 1..=8 { t.t += 10.0; t.touch(Action::Move, 50.0, 150.0 - 12.0 * i as f32); }
    t.touch(Action::Up, 50.0, 54.0);
    t.frames(400);
    let l = t.log();
    assert_eq!(l.matches("scrollend#s").count(), 1);
    assert!(!t.ui.wants_frame());
}
#[test]
fn resting_mid_drag_wants_no_frames() {
    let mut t = T::new(SCROLL);
    t.touch(Action::Down, 50.0, 150.0);
    for i in 1..=8 { t.t += 10.0; t.touch(Action::Move, 50.0, 150.0 - 12.0 * i as f32); }
    t.frames(3);
    assert!(!t.ui.wants_frame());
    let s = t.node("s");
    t.o.remove(s);
    t.apply();
    t.frames(3);
    assert!(!t.ui.wants_frame() && t.ui.next_deadline().is_none());
    t.touch(Action::Up, 50.0, 54.0);
}
#[test]
fn touch_action_none_keeps_the_pointer() {
    let mut t = T::new("<div id=s style='height:200px;overflow-y:auto;touch-action:none'><div id=c style='height:2000px'>x</div></div>");
    t.touch(Action::Down, 50.0, 150.0);
    for i in 1..=8 { t.t += 10.0; t.touch(Action::Move, 50.0, 150.0 - 12.0 * i as f32); }
    t.touch(Action::Up, 50.0, 54.0);
    let l = t.log();
    assert!(!l.contains("pcancel") && l.contains("pup#c"), "{l}");
    assert_eq!(t.scroll("s"), 0.0);
}
#[test]
fn nested_scrollers_chain_and_contain() {
    let html = |x: &str| format!("<div id=o style='height:200px;overflow-y:auto'><div id=i style='height:100px;overflow-y:auto;{x}'><div style='height:300px'>x</div></div><div style='height:900px'></div></div>");
    let drag = |t: &mut T, d: f32| { t.t += 1000.0; t.touch(Action::Down, 50.0, 50.0); for i in 1..=5 { t.t += 60.0; t.touch(Action::Move, 50.0, 50.0 + d * i as f32); } t.t += 200.0; t.touch(Action::Up, 50.0, 50.0 + d * 5.0); t.frames(80) };
    let mut t = T::new(&html(""));
    drag(&mut t, -8.0);
    assert!(t.scroll("i") > 20.0 && t.scroll("o") == 0.0);
    drag(&mut t, -60.0);
    assert_eq!((t.scroll("i"), t.scroll("o")), (200.0, 0.0), "the gesture stays with the inner one");
    drag(&mut t, -8.0);
    assert!(t.scroll("o") > 20.0, "at its end the outer one scrolls");
    let mut t = T::new(&html("overscroll-behavior:contain"));
    drag(&mut t, -60.0);
    drag(&mut t, -8.0);
    assert_eq!(t.scroll("o"), 0.0);
}
#[test]
fn long_press() {
    let mut t = T::new(TWO);
    t.touch(Action::Down, 10.0, 10.0);
    t.frames(20);
    assert!(!t.log().contains("contextmenu"));
    assert!(t.ui.next_deadline().is_some());
    t.frames(15);
    assert!(t.log().contains("contextmenu#a"));
    t.touch(Action::Up, 10.0, 10.0);
    assert!(!t.log().contains("click"));
}
#[test]
fn wheel_and_programmatic_scroll() {
    let mut t = T::new(SCROLL);
    t.ui.wheel(&mut t.s, 50.0, 50.0, 0.0, 120.0, 0, t.t);
    assert_eq!(t.log(), "wheel#c");
    t.frames(20);
    assert_eq!(t.scroll("s"), 120.0);
    let l = t.log();
    assert!(l.starts_with("scroll#s") && l.ends_with("scrollend#s"), "{l}");
    let s = t.node("s");
    t.o.scroll_to(s, f64::NAN, 500.0, ihn_app::dom::Scroll::Instant);
    t.apply();
    assert_eq!(t.log(), "");
    t.frame();
    assert_eq!(t.log(), "scroll#s scrollend#s");
    assert_eq!(t.scroll("s"), 500.0);
    t.o.scroll_to(s, f64::NAN, 100.0, ihn_app::dom::Scroll::Smooth);
    t.apply();
    t.frames(3);
    assert!(t.scroll("s") < 500.0 && t.scroll("s") > 100.0);
    t.frames(60);
    assert_eq!(t.scroll("s"), 100.0);
}
#[test]
fn dialogs() {
    let mut t = T::new("<button id=a>A</button><dialog id=d><form method=dialog><button id=x type=button>X</button><button id=ok value=yes>OK</button></form></dialog>");
    let (a, d) = (t.node("a"), t.node("d"));
    t.o.focus(a, true);
    t.o.dialog(d, ihn_app::dom::Dialog::ShowModal);
    t.apply();
    assert_eq!(t.active(), "x");
    t.log();
    assert!(t.key("Escape"));
    let l = t.log();
    assert_eq!(l, "keydown#x cancel#d blur#x focusout#x focus#a focusin#a close#d keyup#a");
    t.o.dialog(d, ihn_app::dom::Dialog::ShowModal);
    t.apply();
    // Outside of a modal dialog everything is inert: the backdrop is the dialog.
    t.t += 1000.0;
    t.log();
    t.tap(5.0, 5.0);
    let l = t.log();
    assert!(l.contains("click#d") && !l.contains("#a"), "{l}");
    let r = t.ui.rect_of(t.id("ok"));
    t.t += 1000.0;
    t.tap((r.x + r.w / 2.0) as f32, (r.y + r.h / 2.0) as f32);
    let l = t.log();
    assert!(l.contains("click#ok submit#form") && l.contains("close#d"), "{l}");
    assert!(!t.ui.cancel_dialog(&mut t.s));
}
#[test]
fn files_selects_and_links_ask_the_platform() {
    let mut t = T::new("<input id=f type=file accept='application/pdf' multiple><select id=s style='height:30px;width:100px'><option value=a>A<option value=b selected>B</select><a id=l href='https://x.y/' target=_blank>go</a>");
    for i in ["f", "l"] { let n = t.node(i); t.o.click(n); t.apply(); }
    let q = t.ui.take_requests();
    assert_eq!(q.len(), 2);
    assert_eq!(q[0], Request::PickFiles { key: t.id("f").0, accept: "application/pdf".into(), multiple: true });
    let s = t.id("s");
    let r = t.ui.rect_of(s);
    t.tap(r.x as f32 + 5.0, r.y as f32 + 5.0);
    let q = t.ui.take_requests();
    assert!(matches!(&q[..], [Request::Select { key, options, selected: 1, .. }] if *key == s.0 && options.len() == 2 && options[0].0 == "A"), "{q:?}");
    t.log();
    t.ui.select_option(&mut t.s, s.0, 0);
    assert_eq!(t.log(), "input#s change#s");
    assert_eq!(t.ui.doc.tree.element(s).unwrap().form.as_ref().unwrap().value, "a");
}
#[test]
fn listeners_run_in_order_with_once_and_capture() {
    let mut t = T::new(TWO);
    t.listen("p", "click", ety::CLICK, 0);
    t.listen("a", "click", ety::CLICK, listen::ONCE);
    let p = t.node("p");
    t.o.listen(p, "click", 5 << 24 | ety::CLICK as u32, listen::CAPTURE);
    let a = t.node("a");
    t.o.click(a);
    t.apply();
    let n: Vec<u32> = t.s.calls.iter().map(|c| c.0 >> 24).collect();
    assert_eq!(n, [5, 0, 0]);
    t.s.calls.clear();
    t.o.click(a);
    t.apply();
    assert_eq!(t.s.calls.len(), 2, "once is gone");
    // Events of ops applied inside a listener come after it.
    let b = t.node("b");
    t.listen("b", "click", ety::CLICK, 0);
    let mut o = OutBuf::default();
    std::mem::swap(&mut o, &mut t.o);
    o.click(b);
    t.s.ops = Some((ety::CLICK, o));
    t.s.calls.clear();
    let r = t.ui.rect_of(t.id("a"));
    t.tap(r.x as f32 + 5.0, r.y as f32 + 5.0);
    assert_eq!(t.s.calls.iter().map(|c| c.0 >> 24).collect::<Vec<_>>(), [5, 5, 0, 0, 0], "{:?}", t.s.calls);
}
#[test]
fn mutation_and_resize_observers() {
    let mut t = T::new("<div id=a style='width:100px;height:10px'></div>");
    let a = t.node("a");
    t.o.observe(a, 77, ihn_app::abi::observe::ATTRIBUTES, "data-m");
    t.o.observe(a, 78, ihn_app::abi::observe::RESIZE, "");
    t.apply();
    t.frame();
    assert_eq!(t.s.calls, [(78, 78)], "a resize observer reports once at first");
    t.s.calls.clear();
    t.o.attr(a, "data-x", Some("1"));
    t.apply();
    assert!(t.s.calls.is_empty());
    t.o.attr(a, "data-m", Some("1"));
    t.o.attr(a, "data-m", Some("2"));
    t.apply();
    assert_eq!(t.s.calls, [(77, 77)]);
    t.s.calls.clear();
    t.o.style(a, "width", Some("50px"));
    t.apply();
    t.frame();
    assert_eq!(t.s.calls, [(78, 78)]);
}
#[test]
fn transitions_and_web_animations() {
    let mut t = T::new("<style>#a{opacity:1;transition:opacity 100ms linear}#a.x{opacity:0}</style><div id=a style='height:10px'></div>");
    let a = t.node("a");
    let id = t.id("a");
    assert_eq!(t.ui.computed_style(id, "opacity"), "1");
    t.o.class(a, "x", true);
    t.apply();
    t.frame();
    let layouts = t.ui.stats.layouts;
    t.frames(3);
    let v: f64 = t.ui.computed_style(id, "opacity").parse().unwrap();
    assert!(v > 0.2 && v < 0.8, "{v}");
    assert_eq!(t.ui.stats.layouts, layouts, "opacity must not lay out");
    t.frames(8);
    assert_eq!(t.ui.computed_style(id, "opacity"), "0");
    assert!(t.log().contains("transitionend#a"));
    assert!(!t.ui.wants_frame());
    let n = t.o.animate(a, "[{\"transform\":\"translateX(0px)\"},{\"transform\":\"translateX(100px)\"}]", "{\"duration\":100}");
    t.o.listen(n, "finish", 9 << 8 | ety::FINISH as u32, 0);
    t.apply();
    t.frame();
    let layouts = t.ui.stats.layouts;
    t.frames(3);
    assert_eq!(t.ui.stats.layouts, layouts, "transform must not lay out");
    let m = t.ui.computed_style(id, "transform");
    assert!(m.starts_with("matrix(1, 0, 0, 1, "), "{m}");
    t.frames(8);
    assert_eq!(t.ui.computed_style(id, "transform"), "none");
    assert_eq!(t.s.calls.iter().filter(|c| c.1 == ety::FINISH).count(), 1);
    assert!(!t.ui.wants_frame());
}

#[test]
fn images() {
    let mut t = T::new("<img id=i width=10 height=10><img id=j width=10 height=10>");
    let svg = "data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 60 30'%3E%3Cpath d='M0 0h9v9z'/%3E%3C/svg%3E";
    let (i, j) = (t.id("i"), t.id("j"));
    let asked = |t: &mut T| { t.t += 16.0; t.ui.frame(&mut t.s, t.t); t.ui.settle(&mut t.s); let mut out = vec![]; t.ui.paint(&mut out); app::requests(&out) };
    // Vector pictures are drawn here: loaded at once, and the platform is not asked.
    t.ui.doc.attr(i, "src", Some(svg));
    assert_eq!(asked(&mut t), []);
    assert_eq!(t.log(), "load#i");
    let k = t.ui.doc.tree.element(i).unwrap().image;
    assert_eq!(t.ui.doc.tree.images.size(k), Some((300, 150)));
    // One that fails, whose error handler sets the same source again.
    t.ui.doc.attr(j, "src", Some("/a.png"));
    let r = asked(&mut t);
    assert_eq!(r.len(), 1);
    t.ui.image_loaded(r[0], None);
    asked(&mut t);
    assert_eq!(t.log(), "error#j");
    for _ in 0..5 { t.ui.doc.attr(j, "src", Some("/a.png")); assert_eq!(asked(&mut t), []); assert_eq!(t.log(), "") }
    assert!(!t.ui.wants_frame());
    // Another element that shows it asks again: the network may be back.
    t.ui.doc.attr(i, "src", Some("/a.png"));
    assert_eq!(asked(&mut t), r);
    t.ui.image_loaded(r[0], Some((4, 2)));
    asked(&mut t);
    assert_eq!(t.log(), "load#i load#j");
    // A new source before the answer to the old one is told: no event for the old one.
    t.ui.doc.attr(i, "src", Some("/b.png"));
    let r = asked(&mut t);
    t.ui.image_loaded(r[0], None);
    t.ui.doc.attr(i, "src", Some("/c.png"));
    asked(&mut t);
    assert_eq!(t.log(), "");
    assert!(!t.ui.wants_frame());
}

#[test]
fn a_button_released_outside_the_window_is_released() {
    let mut t = T::with(TWO, Media { hover: true, fine_pointer: true, ..Media::default() });
    t.mouse(Action::Hover, 10.0, 10.0);
    t.mouse(Action::Down, 10.0, 10.0);
    t.log();
    t.mouse(Action::Move, -20.0, 10.0);
    t.mouse(Action::Up, -20.0, 10.0);
    let l = t.log();
    assert!(l.contains("pup#html") && l.contains("mouseup#html"), "{l}");
    assert!(!l.contains("click#a"), "{l}");
    // And without a button nothing is under it.
    t.mouse(Action::Hover, -30.0, 10.0);
    assert!(!t.log().contains("pmove"));
}
#[test]
fn a_tap_that_waited_in_the_queue_is_a_tap() {
    let mut t = T::new(TWO);
    let pressed = t.t;
    // The app was busy; a frame comes before the events of the tap.
    t.frames(40);
    t.log();
    t.t = pressed;
    t.tap(10.0, 10.0);
    let l = t.log();
    assert!(l.contains("click#a") && !l.contains("contextmenu"), "{l}");
}
