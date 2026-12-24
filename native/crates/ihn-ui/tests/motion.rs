//! Values in the middle of animations and transitions against Chromium (`native/tools/record-anim.mjs`), through frames.
mod app;
mod compare;
use app::{vp, World, CSS, HTML};
use compare::{numbers, whole};
use ihn_app::abi::mode;
use ihn_ui::css::props::Name;
use ihn_ui::style::from_text;
use ihn_ui::tree::Id;
use ihn_ui::ui::{Media, Ui};
use ihn_ui::Fonts;
use serde_json::Value;

/// `Rgba(0xAARRGGBB)` in debug text as its four channels.
fn channels(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find("Rgba(") {
        let e = i + rest[i..].find(')').unwrap();
        let v: u32 = rest[i + 5..e].parse().unwrap();
        out += &rest[..i];
        // Channels under a small alpha say little.
        let a = v >> 24;
        out += &format!("<{} {} {} {}>", a, (v >> 16 & 255) * a / 255, (v >> 8 & 255) * a / 255, (v & 255) * a / 255);
        rest = &rest[e + 1..];
    }
    out + rest
}
/// `0%` and `0px` are the same, `1e-07` is nothing.
fn read(s: &str) -> (String, Vec<f64>) {
    let mut s = channels(s).replace("Pct(0.0)", "Px(0.0)");
    while let Some(i) = s.find("e-0") { let a = s[..i].rfind(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-')).map_or(0, |a| a + 1); s.replace_range(a..i + 4, "0") }
    while let Some(i) = s.find("e-1") { let a = s[..i].rfind(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-')).map_or(0, |a| a + 1); s.replace_range(a..i + 4, "0") }
    numbers(&s)
}
fn same(prop: &str, got: &str, want: &str) -> bool {
    let tol = if prop.contains("color") || prop == "box-shadow" { 1.6 } else if prop == "left" { /* layout units */ 0.02 } else { 2e-3 };
    let (a, b) = (read(got), read(want));
    a.0 == b.0 && a.1.len() == b.1.len() && a.1.iter().zip(&b.1).all(|(x, y)| (x - y).abs() <= tol + 3e-4 * y.abs())
}

/// Where two texts part.
fn diff(a: &str, b: &str) -> String {
    let i = a.bytes().zip(b.bytes()).take_while(|(x, y)| x == y).count();
    let i = a[..i].rfind(|c: char| c == ',' || c == '{').unwrap_or(0);
    let cut = |s: &str| s[i.min(s.len())..].chars().take(160).collect::<String>();
    format!("{}\n     not  {}", cut(a), cut(b))
}

#[test]
fn animations_and_transitions_match_chromium() {
    let mut text = String::new();
    std::io::Read::read_to_string(&mut flate2::read::GzDecoder::new(&include_bytes!("motion/recorded.json.gz")[..]), &mut text).unwrap();
    let fx: Value = serde_json::from_str(&text).unwrap();
    let style = HTML.split("<style>").nth(1).unwrap().split("</style>").next().unwrap();
    let v = vp((412.0, 915.0, 1.0));
    let mut ui = Ui::new("<html><body><div id=\"host\" style=\"position:absolute;left:0;top:0;width:400px;height:300px\"></div></body></html>", &[CSS[0], style, CSS[2]], Fonts::bundled(), v, Media::default());
    // The app is only the receiver of the events here.
    let mut other = Ui::new(HTML, &CSS, Fonts::bundled(), v, Media::default());
    let mut w = World::boot(&mut other, mode::E2E, &[]);
    let mut frame = |ui: &mut Ui, t: f64| { ui.frame(&mut w, t); ui.settle(&mut w); ui.paint(&mut vec![]) };
    let host = ui.doc.by_id("host");
    let boxed = fx["box"].as_str().unwrap();
    let (mut wrong, mut n, mut now) = (vec![], 0, 1000.0);
    let mut check = |wrong: &mut Vec<String>, ui: &mut Ui, e: Id, what: &str, t: f64, want: &Value| {
        for (p, text) in want.as_object().unwrap() {
            let text = text.as_str().unwrap();
            // Printed without what the style has beside it.
            if p.starts_with("background-position") { continue }
            n += 1;
            let (got, want) = if p == "left" { (format!("{}px", ui.rect_of(e).x), text.to_string()) } else if matches!(p.as_str(), "transform" | "opacity" | "width" | "height") { (ui.computed_style(e, p), text.to_string()) } else {
                let Name::Long(prop) = ihn_ui::css::props::name(p) else { panic!("{p}") };
                let mut bad = vec![];
                let exp = from_text(&[("border-top-style", "solid"), (p, text)], &v, &mut bad);
                assert!(bad.is_empty(), "{bad:?}");
                (whole(prop, &ui.doc.style.current(e).unwrap().c), whole(prop, &exp.c))
            };
            if !same(p, &got, &want) { wrong.push(format!("{what} at {t}: {p}\n     want {text}\n     got  {}", diff(&got, &want))) }
        }
    };
    for c in fx["css"].as_array().unwrap() {
        let decl = c["decl"].as_str().unwrap();
        for at in c["at"].as_array().unwrap() {
            let t = at[0].as_f64().unwrap();
            ui.doc.set_html(host, &format!("<div style=\"{boxed}animation:{decl}\"></div>"));
            let e = ui.doc.tree[host].first;
            now += 5000.0;
            frame(&mut ui, now);
            if t > 0.0 { frame(&mut ui, now + t); }
            check(&mut wrong, &mut ui, e, decl, t, &at[1]);
            now += t;
        }
    }
    for c in fx["pairs"].as_array().unwrap() {
        let s = |k: &str| c[k].as_str().unwrap();
        ui.doc.set_html(host, &format!("<div style=\"{boxed}{}\"></div>", s("a")));
        let e = ui.doc.tree[host].first;
        now += 5000.0;
        frame(&mut ui, now);
        ui.doc.attr(e, "style", Some(&format!("{boxed}{};transition:{}", s("b"), s("transition"))));
        now += 16.0;
        frame(&mut ui, now);
        for at in c["at"].as_array().unwrap() {
            let t = at[0].as_f64().unwrap();
            // Recorded with the clock of the animation, which a negative delay does not move.
            frame(&mut ui, now + t);
            check(&mut wrong, &mut ui, e, &format!("{} → {} ({})", s("a"), s("b"), s("transition")), t, &at[1]);
        }
        now += 1101.0;
        frame(&mut ui, now + 200.0);
        if ui.wants_frame() { wrong.push(format!("{} still moves", s("b"))) }
    }
    for x in wrong.iter().take(40) { println!("{x}") }
    println!("{n} values compared, {} wrong", wrong.len());
    assert!(wrong.is_empty());
}
