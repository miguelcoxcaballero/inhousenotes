//! Every element and text line of the recorded app states against Chromium: within half a pixel.
//!
//! `cargo test -p ihn-ui --release --test boxes -- --nocapture` prints the share per state and viewport.
//! `IHN_ONLY=home,share` selects states, `IHN_LIST=40` prints that many mismatches per state,
//! `IHN_REPORT=<file>` writes the counts and every mismatch as JSON (tests/scorers/parity.mjs).
mod common;
use common::*;
use std::collections::BTreeMap;

struct Miss { path: String, what: &'static str, chrome: String, ours: String }
fn off(a: &[f64; 4], b: &[f64; 4]) -> f64 { (0..4).map(|i| (a[i] - b[i]).abs()).fold(0.0, f64::max) }
fn show(r: Option<&[f64; 4]>) -> String { r.map_or("none".into(), |r| format!("{:.2} {:.2} {:.2}x{:.2}", r[0], r[1], r[2], r[3])) }

fn compare(p: &Page) -> (usize, Vec<Miss>, usize, usize) {
    let (mut n, mut miss) = (0, vec![]);
    let (mut metrics, mut metric_miss) = (0, 0);
    let mut s = p.space();
    let rec = p.fx["els"].as_array().unwrap();
    for (id, e) in p.els.iter().zip(rec) {
        if !e["svg"].is_null() { continue }
        let want = rect(&e["r"]);
        let got = p.layout.geom(*id).and_then(|_| s.rect(*id));
        n += 1;
        let bad = match (&want, &got) { (None, None) => { n -= 1; false } (Some(a), Some(b)) => off(a, b) > 0.5, _ => true };
        if bad { miss.push(Miss { path: p.path(*id), what: "box", chrome: show(want.as_ref()), ours: show(got.as_ref()) }) }
        // client, offset and scroll sizes.
        let Some(g) = p.layout.geom(*id) else { continue };
        // Chromium reports the inner editor of text controls and nothing for `<br>`.
        if matches!(p.doc.tree.tag(*id), "input" | "br") { continue }
        let c = p.doc.tree.style(*id);
        if let Some(m) = e["c"].as_array() {
            let inline = c.display == ihn_ui::computed::Display::Inline && !matches!(p.doc.tree.tag(*id), "img" | "canvas" | "svg" | "input" | "select" | "textarea" | "button");
            let (cw, ch) = ihn_ui::hit::client(g);
            let ours = [cw, ch, g.w, g.h];
            for k in 0..4 { if let (Some(v), false) = (m[k].as_f64(), inline && k < 2) { metrics += 1; if (v - ours[k].round() as f64).abs() > 1.0 { metric_miss += 1; if !bad { miss.push(Miss { path: p.path(*id), what: ["clientWidth", "clientHeight", "offsetWidth", "offsetHeight"][k], chrome: v.to_string(), ours: ours[k].to_string() }) } } } }
        }
        if let (Some(m), false) = (e["s"].as_array(), p.doc.tree.tag(*id) == "svg") {
            for (k, ours) in [g.scroll_w, g.scroll_h].into_iter().enumerate() { metrics += 1; let v = m[k].as_f64().unwrap(); if (v - ours.round() as f64).abs() > 1.0 { metric_miss += 1; miss.push(Miss { path: p.path(*id), what: ["scrollWidth", "scrollHeight"][k], chrome: v.to_string(), ours: ours.to_string() }) } }
        }
    }
    for t in p.fx["texts"].as_array().unwrap() {
        let el = p.els[t[0].as_u64().unwrap() as usize];
        let want: Vec<[f64; 4]> = t[2].as_array().unwrap().iter().filter_map(rect).fold(vec![], |mut v: Vec<[f64; 4]>, r| { if !v.iter().any(|o| o[0] == r[0] && o[1] == r[1]) { v.push(r) } v }); // text cut by an ellipsis is reported twice
        if p.doc.tree.tag(el) == "option" || p.doc.tree.tag(el) == "textarea" { continue }
        let texts = p.texts(el);
        let Some(&id) = texts.get(t[1].as_u64().unwrap() as usize) else { miss.push(Miss { path: p.path(el), what: "text", chrome: format!("{want:?}"), ours: "no such text".into() }); n += 1; continue };
        let mut got = vec![];
        if let Some(g) = p.layout.geom(id) {
            let sc = p.doc.tree[g.container].scroll;
            got = p.layout.fragments(id).iter().filter_map(|f| s.area(g.container, f.x - sc.0, f.y - sc.1, f.w, f.h)).collect();
        }
        n += want.len().max(got.len());
        for i in 0..want.len().max(got.len()) {
            let (a, b) = (want.get(i), got.get(i));
            if match (a, b) { (Some(a), Some(b)) => off(a, b) > 0.5, _ => true } {
                let s = p.doc.tree[id].text().unwrap().trim().chars().take(24).collect::<String>();
                miss.push(Miss { path: format!("{} {s:?} line {i}", p.path(el)), what: "text", chrome: show(a), ours: show(b) });
            }
        }
    }
    (n, miss, metrics, metric_miss)
}

#[test]
fn boxes_match_chromium() {
    let css = css();
    let list: usize = std::env::var("IHN_LIST").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
    let mut table: BTreeMap<String, BTreeMap<String, (usize, usize)>> = BTreeMap::new();
    let (mut total, mut wrong, mut mt, mut mw) = (0, 0, 0, 0);
    let mut worst = vec![];
    let mut report = vec![];
    for name in names() {
        let p = Page::load(&name, &css);
        let (n, miss, m, w) = compare(&p);
        let boxes = miss.iter().filter(|m| m.what == "box" || m.what == "text").count();
        let (state, view) = name.split_once('.').unwrap();
        table.entry(state.into()).or_default().insert(view.into(), (n, boxes));
        (total, wrong, mt, mw) = (total + n, wrong + boxes, mt + m, mw + w);
        report.push(serde_json::json!({ "state": name, "boxes": n, "off": boxes, "misses": miss.iter().map(|m| [m.what, &m.path, &m.chrome, &m.ours]).collect::<Vec<_>>() }));
        for m in miss.iter().take(list) { println!("{name}: {} {}\n    chrome {}\n    ours   {}", m.what, m.path, m.chrome, m.ours) }
        let share = 100.0 * (n - boxes) as f64 / n.max(1) as f64;
        if share < 99.0 { worst.push(format!("{name} {share:.2}%")) }
    }
    println!("{:<44}{:>16}{:>16}{:>16}{:>16}", "state", "phone-360", "phone-412", "tablet-820", "desktop-1280");
    for (s, v) in &table {
        let cell = |k: &str| v.get(k).map_or("-".into(), |(n, w)| format!("{:.2}% ({})", 100.0 * (n - w) as f64 / (*n).max(1) as f64, w));
        println!("{s:<44}{:>16}{:>16}{:>16}{:>16}", cell("phone-360"), cell("phone-412"), cell("tablet-820"), cell("desktop-1280"));
    }
    println!("boxes and text lines: {}/{total} within 0.5 px ({:.3}%); client/offset/scroll sizes: {}/{mt} within 1 px", total - wrong, 100.0 * (total - wrong) as f64 / total as f64, mt - mw);
    if let Ok(f) = std::env::var("IHN_REPORT") { std::fs::write(f, serde_json::json!({ "boxes": total, "off": wrong, "sizes": mt, "sizesOff": mw, "states": report }).to_string()).unwrap() }
    assert!(worst.is_empty(), "below 99%: {worst:#?}");
}
