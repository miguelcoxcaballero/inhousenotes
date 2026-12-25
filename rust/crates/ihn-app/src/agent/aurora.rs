//! The light behind the panel's two buttons while they speak: a golden aurora that rises with their voice, from the
//! microphone to the lamp. It is there only while there is something to hear.

use crate::editor::pages;
use crate::abi::mode;
use crate::host::Metric;
use crate::shell;
use crate::ui_ids::Ui;
use crate::{App, Host, Mod};
use ihn_core::render::cmd::Surf;

/// The curtains, from the microphone on.
const GOLD: [&str; 7] = ["255,206,70", "255,146,40", "255,226,130", "246,160,0", "255,136,62", "255,196,50", "255,166,72"];
/// How a light fades towards its edge.
const FADE: [(f64, f64); 5] = [(0.0, 1.0), (0.3, 0.72), (0.58, 0.3), (0.82, 0.07), (1.0, 0.0)];

#[derive(Default)]
pub struct State {
    surf: Option<Surf>,
    size: (f64, f64),
    px: (u32, u32),
    /// The panel shows a question: it has another width.
    asks: bool,
    /// The last frame; none: it is dark.
    then: Option<f64>,
    /// Its own time, in seconds, which runs faster when they are louder.
    time: f64,
    /// How much of it there is, and how loud they are.
    glow: f64,
    level: f64,
}

/// Up and down between -1 and 1, softly, once for each unit of `x`.
fn wave(x: f64) -> f64 {
    let t = (2.0 * (x - x.floor()) - 1.0).abs();
    t * t * (3.0 - 2.0 * t) * 2.0 - 1.0
}

fn measure(app: &mut App, host: &mut dyn Host) {
    let size = (host.metric(Ui::AGENT_AURORA, Metric::OffsetWidth), host.metric(Ui::AGENT_AURORA, Metric::OffsetHeight));
    let dpr = app.cfg.dpr.clamp(1.0, 3.0);
    let px = ((size.0 * dpr).ceil() as u32, (size.1 * dpr).ceil() as u32);
    app.st.agent.aurora.asks = app.st.agent.wait.is_some();
    app.st.agent.aurora.size = size;
    if px.0 == 0 || px.1 == 0 || app.st.agent.aurora.px == px {
        return;
    }
    app.st.agent.aurora.px = px;
    let old = app.st.agent.aurora.surf;
    app.st.agent.aurora.surf = pages::with_gfx(app, |_, g| {
        let s = old.unwrap_or_else(|| g.cmds.bind(Ui::AGENT_AURORA.0));
        g.cmds.size(s, px.0, px.1);
        g.cmds.ctx(s, false);
        Some(s)
    });
}

/// They begin to speak.
pub fn wake(app: &mut App, host: &mut dyn Host) {
    let st = &app.st.agent;
    if !st.talking || !st.panel || st.aurora.then.is_some() {
        return;
    }
    measure(app, host);
    app.st.agent.aurora.then = Some(f64::NAN);
    app.sched.frame(host.out(), Mod::Agent);
}

/// The notebook was closed.
pub fn close(app: &mut App, host: &mut dyn Host) {
    let old = std::mem::take(&mut app.st.agent.aurora);
    if let Some(s) = old.surf {
        pages::with_gfx(app, |_, g| g.cmds.drop_surf(s));
        pages::flush(app, host);
    }
}

pub fn frame(app: &mut App, host: &mut dyn Host, t: f64) {
    let st = &app.st.agent;
    let Some(then) = st.aurora.then else { return };
    if st.aurora.asks != st.wait.is_some() {
        measure(app, host);
    }
    let still = app.cfg.has(mode::REDUCED_MOTION);
    let st = &mut app.st.agent;
    let (talking, a) = (st.talking && st.panel, &mut st.aurora);
    let ms = if then.is_nan() { 8.0 } else { (t - then).clamp(0.0, 60.0) };
    // A recogniser says that they speak but not how loud.
    let loud = if !talking { 0.0 } else { st.sound.level.unwrap_or(0.45 + 0.2 * wave(a.time * 1.7) + 0.15 * wave(a.time * 2.9)) };
    let near = |from: f64, to: f64, slow: f64| from + (to - from) * (ms / (ms + slow));
    a.level = near(a.level, loud, if loud > a.level { 55.0 } else { 230.0 });
    a.glow = near(a.glow, talking as u32 as f64, if talking { 110.0 } else { 260.0 });
    if !still {
        a.time += ms / 1000.0 * (0.8 + 1.5 * a.level);
    }
    let on = talking || a.glow > 0.012;
    if !on {
        (a.glow, a.level) = (0.0, 0.0);
    }
    a.then = on.then_some(t);
    draw(app, host);
    if on {
        app.sched.frame(host.out(), Mod::Agent);
    }
}

fn draw(app: &mut App, host: &mut dyn Host) {
    let dark = shell::dark(app);
    pages::with_gfx(app, |app, g| {
        let a = &app.st.agent.aurora;
        let Some(s) = a.surf else { return };
        let c = &mut g.cmds;
        c.select(s);
        c.set_transform(1.0, 0.0, 0.0, 1.0, 0.0, 0.0);
        c.clear_rect(0.0, 0.0, a.px.0 as f64, a.px.1 as f64);
        let ((w, h), t, level) = (a.size, a.time, a.level);
        let glow = a.glow * if dark { 0.72 } else { 1.0 };
        if glow <= 0.0 {
            return;
        }
        let k = a.px.0 as f64 / w;
        // A light in the shape of an ellipse that leans, cut to the button.
        let mut light = |color: &str, alpha: f64, (x, y): (f64, f64), (rx, ry): (f64, f64), lean: f64| {
            if alpha < 0.01 {
                return;
            }
            let stops = FADE.map(|(at, v)| (at, format!("rgba({color},{:.3})", (alpha * v).min(1.0))));
            c.set_transform(k, 0.0, 0.0, k, 0.0, 0.0);
            c.begin_path();
            c.round_rect(0.0, 0.0, w, h, h / 2.0);
            c.set_transform(k * rx, 0.0, k * lean * ry, k * ry, k * x, k * y);
            c.radial_fill([0.0, 0.0, 0.0, 0.0, 0.0, 1.0], &stops.each_ref().map(|s| (s.0, s.1.as_str())));
            c.fill();
        };
        let mic = w - 25.0;
        // It comes out of the microphone and gets as far as their voice carries it.
        let reach = w * (0.62 + 0.9 * level);
        light("255,190,50", 0.62 * glow, (mic, h * 0.55), (reach, reach * 0.8), 0.0);
        for (i, color) in GOLD.iter().enumerate() {
            let n = i as f64;
            let x = w - 8.0 - (w - 12.0) * n / 6.0 + 10.0 * wave(t * 0.21 + n * 0.37);
            let far = ((mic - x).abs() / reach).min(1.0);
            let y = h * (0.62 - 0.22 * level + 0.3 * wave(t * 0.33 + n * 0.29));
            let tall = h * (0.62 + 0.55 * level + 0.16 * wave(t * 0.43 + n * 0.17));
            light(color, glow * (0.55 + 0.4 * level) * (1.0 - far * far), (x, y), (21.0 + 6.0 * wave(t * 0.29 + n * 0.61), tall), 0.45 * wave(t * 0.17 + n * 0.43));
        }
        // Two thin bright folds that cross the others.
        for n in [0.0, 1.0] {
            let x = mic - (w - 45.0) * (0.5 + 0.5 * wave(t * 0.13 + n * 0.55)) * (0.45 + 0.55 * level);
            light("255,244,196", glow * (0.2 + 0.45 * level), (x, h * (0.45 + 0.2 * wave(t * 0.37 + n * 0.4))), (11.0, h * (0.5 + 0.4 * level)), 0.5 * wave(t * 0.23 + n * 0.3));
        }
        c.set_transform(1.0, 0.0, 0.0, 1.0, 0.0, 0.0);
    });
    pages::flush(app, host);
}

/// For the tests: whether there is light, how much and how loud.
pub fn told(app: &App) -> String {
    let a = &app.st.agent.aurora;
    format!("{{\"on\":{},\"glow\":{:.2},\"level\":{:.2},\"width\":{:.0}}}", a.then.is_some(), a.glow, a.level, a.size.0)
}

#[cfg(test)]
mod tests {
    #[test]
    fn its_waves_are_soft_and_come_back() {
        let all: Vec<f64> = (0..=200).map(|i| super::wave(i as f64 / 100.0)).collect();
        assert!(all.iter().all(|v| (-1.0..=1.0).contains(v)) && all[0] == all[100] && all[50] == -1.0);
        assert!(all.windows(2).all(|p| (p[0] - p[1]).abs() < 0.07));
    }
}
