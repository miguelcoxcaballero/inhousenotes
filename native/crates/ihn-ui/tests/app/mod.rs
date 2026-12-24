//! The real page and `ihn-app` on `Ui`, with a host that keeps storage, timers and the clock in memory.
#![allow(dead_code)]
use ihn_app::abi::{fam, fx, kind, mode, Config, Node, OutBuf};
use ihn_app::{App, Ask, Host, IntlOp, LsOp, Metric, Rect};
use ihn_ui::ui::{Media, Sink, Ui, Viewport};
use ihn_ui::Fonts;
use std::collections::HashMap;

pub const HTML: &str = include_str!("../../../../../index.html");
pub const CSS: [&str; 3] = [include_str!("../../../../../offline-v5.css"), include_str!("../../../../../vendor/fonts/ui.css"), include_str!("../../../../../shared/inhouse-services-updater/updater.css")];

pub const PHONE: (f32, f32, f32) = (412.0, 915.0, 2.625);
pub fn vp(v: (f32, f32, f32)) -> Viewport { Viewport { w: v.0, h: v.1, dpr: v.2, safe: [0.0; 4] } }
pub fn page(v: Viewport, media: Media) -> Ui { Ui::new(HTML, &CSS, Fonts::bundled(), v, media) }

#[derive(Default)]
pub struct Base {
    pub out: OutBuf, pub local: HashMap<String, String>, pub session: HashMap<String, String>, pub now: f64, pub timers: Vec<(u32, f64, Option<f64>)>, pub raf: bool, pub idle: Vec<u32>, pub ready: bool, pub logs: Vec<String>, pub fx: Vec<(u8, u8, Vec<u8>)>, pub result: String, seed: u8,
}
pub struct World { pub app: App, pub b: Base, pub asked: usize }
/// The images a render stream asks for.
pub fn requests(out: &[u8]) -> Vec<u32> {
    let (mut v, mut i) = (vec![], 0);
    while i < out.len() { let n = u32::from_le_bytes(out[i + 2..i + 6].try_into().unwrap()) as usize; if out[i + 1] == ihn_ui::render::op::IMAGE_REQ { v.push(u32::from_le_bytes(out[i + 6..i + 10].try_into().unwrap())) } i += 6 + n }
    v
}
pub struct Ctx<'a> { pub ui: &'a mut Ui, pub b: &'a mut Base }

impl Ctx<'_> {
    pub fn apply(&mut self) {
        let bytes = std::mem::take(&mut self.b.out.w.buf);
        let mut i = 0;
        while i < bytes.len() {
            let (f, op, n) = (bytes[i], bytes[i + 1], u32::from_le_bytes(bytes[i + 2..i + 6].try_into().unwrap()) as usize);
            let p = &bytes[i + 6..i + 6 + n];
            i += 6 + n;
            let id = || u32::from_le_bytes(p[..4].try_into().unwrap());
            let num = |a: usize| f64::from_le_bytes(p[a..a + 8].try_into().unwrap());
            match (f, op) {
                (fam::DOM, _) => self.ui.apply(op, p),
                (fam::FX, fx::TIMER_SET) => { let (id, ms) = (id(), num(4)); self.b.timers.retain(|t| t.0 != id); self.b.timers.push((id, self.b.now + ms, (p[12] != 0).then_some(ms))) }
                (fam::FX, fx::TIMER_CLEAR) => { let id = id(); self.b.timers.retain(|t| t.0 != id) }
                (fam::FX, fx::RAF_REQUEST) => self.b.raf = true, (fam::FX, fx::RAF_CANCEL) => self.b.raf = false,
                (fam::FX, fx::IDLE_REQUEST) => { let id = id(); self.b.idle.push(id) }
                (fam::FX, fx::IDLE_CANCEL) => { let id = id(); self.b.idle.retain(|x| *x != id) }
                (fam::FX, fx::READY) => self.b.ready = true,
                (fam::FX, fx::TEST_RESULT) => self.b.result = String::from_utf8_lossy(&p[4..]).into(),
                _ => self.b.fx.push((f, op, p.to_vec())),
            }
        }
    }
}
impl Host for Ctx<'_> {
    fn out(&mut self) -> &mut OutBuf { &mut self.b.out }
    fn flush(&mut self) { self.apply() }
    fn rect(&mut self, h: Node) -> Rect { self.apply(); self.ui.rect(h) }
    fn metric(&mut self, h: Node, m: Metric) -> f64 { self.apply(); self.ui.metric(h, m) }
    fn now(&self) -> f64 { self.b.now }
    fn time(&self) -> f64 { 1.8e12 + self.b.now }
    fn random(&mut self, buf: &mut [u8]) { for b in buf { self.b.seed = self.b.seed.wrapping_mul(37).wrapping_add(11); *b = self.b.seed } }
    fn ls(&mut self, op: LsOp, key: &str, val: Option<&str>) -> Option<String> {
        let m = if op as u32 >= 4 { &mut self.b.session } else { &mut self.b.local };
        match op as u32 & 3 { 0 => m.get(key).cloned(), 1 => { m.insert(key.into(), val.unwrap_or("").into()); Some(String::new()) } _ => { m.remove(key); Some(String::new()) } }
    }
    fn intl(&mut self, op: IntlOp, input: &str) -> String { match op { IntlOp::Lower => input.to_lowercase(), _ => input.split('\0').next().unwrap_or("").into() } }
    fn log(&mut self, level: u32, msg: &str) { self.b.logs.push(format!("{level}: {msg}")) }
    fn ask(&mut self, q: Ask, input: &str) -> String { self.apply(); self.ui.ask(q, input) }
}
impl Sink for World {
    fn event(&mut self, ui: &mut Ui, kind: u32, payload: &[u8]) -> u32 {
        let mut c = Ctx { ui, b: &mut self.b };
        let r = self.app.event(&mut c, kind, payload);
        c.apply();
        r
    }
}
impl World {
    pub fn boot(ui: &mut Ui, flags: u32, local: &[(&str, &str)]) -> World {
        let v = ui.viewport();
        let cfg = Config { version: "9.9.9".into(), url: "https://localhost/".into(), user_agent: "Android".into(), language: "en-US".into(), flags: mode::ONLINE | flags, viewport: (v.w as f64, v.h as f64), dpr: v.dpr as f64, max_touch_points: 5, platform: "Android".into(), time_zone: "Europe/Madrid".into(), region: "US".into() };
        let mut w = World { app: App::new(cfg), b: Base::default(), asked: 0 };
        w.b.local = local.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
        let mut c = Ctx { ui, b: &mut w.b };
        w.app.init(&mut c);
        c.apply();
        ui.pump(&mut w);
        w
    }
    /// One display frame.
    pub fn frame(&mut self, ui: &mut Ui, ms: f64) {
        self.b.now += ms;
        let now = self.b.now;
        let mut due: Vec<_> = self.b.timers.iter().filter(|t| t.1 <= now).cloned().collect();
        due.sort_by(|a, b| a.1.total_cmp(&b.1));
        for (id, _, every) in due {
            if !self.b.timers.iter().any(|t| t.0 == id) { continue }
            match every { Some(ms) => { let t = self.b.timers.iter_mut().find(|t| t.0 == id).unwrap(); t.1 = now + ms.max(1.0) } None => self.b.timers.retain(|t| t.0 != id) }
            self.event(ui, kind::TIMER, &id.to_le_bytes());
            ui.pump(self);
        }
        ui.frame(self, now);
        assert!(ui.next_deadline().is_none_or(|t| t > now), "a deadline in the past after a frame");
        if std::mem::take(&mut self.b.raf) { let mut c = Ctx { ui, b: &mut self.b }; self.app.frame(&mut c, now); c.apply(); }
        ui.pump(self);
        ui.settle(self);
        for id in std::mem::take(&mut self.b.idle) { let mut p = id.to_le_bytes().to_vec(); p.extend(10f64.to_le_bytes()); p.push(0); self.event(ui, kind::IDLE, &p); }
        ui.pump(self);
        let mut out = vec![];
        ui.paint(&mut out);
        // The platform's answer to every image it is asked for: it failed, as on a phone without network.
        for id in requests(&out) { self.asked += 1; ui.image_loaded(id, None) }
    }
    pub fn frames(&mut self, ui: &mut Ui, n: usize) { for _ in 0..n { self.frame(ui, 16.0) } }
    /// Calls an `ihn-app` test function by name.
    pub fn test(&mut self, ui: &mut Ui, name: &str, args: &str) -> String {
        let mut p = vec![];
        for s in [name, args] { p.extend((s.len() as u32).to_le_bytes()); p.extend(s.as_bytes()) }
        self.event(ui, kind::TEST, &p);
        std::mem::take(&mut self.b.result)
    }
}
