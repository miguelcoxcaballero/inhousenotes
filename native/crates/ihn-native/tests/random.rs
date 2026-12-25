//! Random fingers, pens and keys on the real app and UI, like Android's monkey but without a screen: nothing may panic
//! and no single input or frame may hold the UI thread for long. `IHN_SEED`, `IHN_EVENTS`; one line for each slow step.
#![cfg(all(feature = "ui", feature = "testapi"))]

mod driver;

use driver::user::*;
use driver::*;
use ihn_native::engine::Options;
use ihn_native::ui::Viewport;
use std::time::{Duration, Instant};

struct Dice(u64);
impl Dice {
    fn next(&mut self) -> u64 { self.0 ^= self.0 << 13; self.0 ^= self.0 >> 7; self.0 ^= self.0 << 17; self.0 }
    fn upto(&mut self, n: u64) -> u64 { self.next() % n }
    fn in_(&mut self, a: f64, b: f64) -> f64 { a + (b - a) * (self.upto(10_000) as f64 / 10_000.0) }
}
const PEN: u8 = 2;
const KEYS: [&str; 24] = ["ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight", "Enter", "Enter", "Tab", " ", "Escape", "Backspace", "Delete", "PageUp", "PageDown", "Home", "End", "a", "e", "1", "7", "+", "-", "/", "z", "F5"];

fn steps(p: &mut Phone, d: &mut Dice, n: u64, slow: f64) -> f64 {
    let (mut worst, mut size) = (0.0f64, (412.0, 915.0));
    let mut timed = |p: &mut Phone, what: &str, k: u64, f: &mut dyn FnMut(&mut Phone)| {
        let t = Instant::now();
        f(p);
        let input = t.elapsed().as_secs_f64() * 1e3;
        let t = Instant::now();
        p.e.frame(-1.0);
        p.e.frame(ihn_native::clock::monotonic_ms());
        p.images();
        let frame = t.elapsed().as_secs_f64() * 1e3;
        worst = worst.max(input).max(frame);
        if input.max(frame) > slow { println!("#{k} {what}: input {input:.0} ms, frame {frame:.0} ms"); }
    };
    for k in 0..n {
        let (x, y) = (d.in_(0.0, size.0), d.in_(0.0, size.1));
        match d.upto(100) {
            0..=29 => {
                let kind = if d.upto(4) == 0 { PEN } else { TOUCH };
                timed(p, &format!("down {x:.0},{y:.0}"), k, &mut |p| p.send(DOWN, kind, 7, 0, 1, &[(x, y, 0.5)]));
                timed(p, "up", k, &mut |p| p.send(UP, kind, 7, 0, 0, &[(x, y, 0.0)]));
            }
            30..=54 => {
                let kind = if d.upto(2) == 0 { PEN } else { TOUCH };
                let (mut x, mut y) = (x, y);
                timed(p, "down", k, &mut |p| p.send(DOWN, kind, 7, 0, 1, &[(x, y, 0.5)]));
                for _ in 0..3 + d.upto(20) {
                    x += d.in_(-60.0, 60.0); y += d.in_(-60.0, 60.0);
                    timed(p, &format!("move {x:.0},{y:.0}"), k, &mut |p| p.send(MOVE, kind, 7, -1, 1, &[(x, y, 0.6)]));
                }
                timed(p, "lift", k, &mut |p| p.send(UP, kind, 7, 0, 0, &[(x, y, 0.0)]));
            }
            55..=62 => {
                let mut at = [(x, y), (d.in_(0.0, size.0), d.in_(0.0, size.1))];
                for i in 0..2 { timed(p, "pinch down", k, &mut |p| p.send(DOWN, TOUCH, 7 + i as i32, 0, 1, &[(at[i].0, at[i].1, 0.5)])); }
                for _ in 0..3 + d.upto(12) { for i in 0..2 {
                    at[i].0 += d.in_(-50.0, 50.0); at[i].1 += d.in_(-50.0, 50.0);
                    timed(p, "pinch", k, &mut |p| p.send(MOVE, TOUCH, 7 + i as i32, -1, 1, &[(at[i].0, at[i].1, 0.5)]));
                } }
                for i in 0..2 { timed(p, "pinch up", k, &mut |p| p.send(UP, TOUCH, 7 + i as i32, 0, 0, &[(at[i].0, at[i].1, 0.0)])); }
            }
            63..=92 => {
                let key = KEYS[d.upto(KEYS.len() as u64) as usize];
                timed(p, &format!("key {key}"), k, &mut |p| { p.e.key(true, key, key, 0); p.e.key(false, key, key, 0); });
            }
            93..=95 => timed(p, "back", k, &mut |p| { p.e.back(); }),
            96 => {
                size = (size.1, size.0);
                timed(p, "rotation", k, &mut |p| p.e.viewport(Viewport { w: size.0 as f32, h: size.1 as f32, dpr: 2.625, safe: [0.0; 4] }));
            }
            _ => { let ms = d.upto(400); for _ in 0..ms / 16 { timed(p, "rest", k, &mut |_| std::thread::sleep(Duration::from_millis(12))); } }
        }
    }
    worst
}

#[test]
fn random_input_never_holds_the_app() {
    let of = |name: &str, or: u64| std::env::var(name).ok().and_then(|n| n.parse().ok()).unwrap_or(or);
    let (seed, events) = (of("IHN_SEED", 25122026), of("IHN_EVENTS", 1500));
    let (net, a) = (Net::library(), Dir::new(&format!("random-{seed}")));
    net.eval("lib.addScene(mock, 'dense-20')");
    let mut p = Phone::of(&net, &a, Options { viewport: Viewport { w: 412.0, h: 915.0, dpr: 2.625, safe: [0.0; 4] }, ..Options::default() }, ANA);
    let mut d = Dice(seed | 1);
    let worst = steps(&mut p, &mut d, events, of("IHN_SLOW", 100) as f64);
    println!("{}", p.state("shell"));
    println!("strokes in Drive's files: {}", net.eval("return mock.calls.filter(c => c.method !== 'GET').length"));
    println!("seed {seed}: worst {worst:.0} ms");
    assert!(worst < 3000.0, "one step held the app for {worst:.0} ms");
    assert!(p.e.is_ready());
}
