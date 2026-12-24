//! Computed styles of real app states against Chromium (`native/tools/record-computed.mjs`).
mod compare;
use compare::{close, show};
use flate2::read::GzDecoder;
use ihn_ui::css::props::Prop;
use ihn_ui::css::selector::state;
use ihn_ui::dom::Doc;
use ihn_ui::matrix;
use ihn_ui::style::{from_text, Styled};
use ihn_ui::tree::{Id, Media, Viewport};
use serde_json::Value;
use std::collections::BTreeMap;

fn dir() -> std::path::PathBuf { std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures") }
fn gunzip(p: &std::path::Path) -> String { let mut s = String::new(); std::io::Read::read_to_string(&mut GzDecoder::new(std::fs::File::open(p).unwrap()), &mut s).unwrap(); s }
const SKIP: [&str; 8] = ["script", "style", "link", "noscript", "iframe", "template", "meta", "title"];
/// Where the recorder's text says less, or something else, than the computed value kept here.
fn known(prop: &str, tag: &str, got: &str, want: &str, pseudo: bool, el: Option<&str>) -> bool {
    match prop {
        // `none` on everything that is no control.
        "appearance" => pseudo || !matches!(tag, "button" | "input" | "select" | "textarea") || el == Some("file"),
        // `auto` of boxes that are no flex items reads as 0.
        "min-width" | "min-height" => want.starts_with("0px") && !got.contains("min_"),
        // Shapes: read from the attributes by the SVG renderer.
        "width" | "height" => matches!(tag, "rect" | "svg" | "circle"),
        // Without a box the browser has no matrix to give.
        "transform" => pseudo && want.starts_with("none"),
        // The focus ring of shapes, which take no focus.
        "outline-width" => matches!(tag, "svg" | "path" | "rect" | "circle" | "line" | "polyline" | "polygon" | "g" | "ellipse"),
        // How Chromium names the box of `-webkit-line-clamp`.
        "display" => want.starts_with("flow-root") && got.starts_with("WebkitBox"),
        // The layout takes it from the canvas itself.
        "aspect-ratio" => tag == "canvas",
        // Under the native look of a check box nothing shows; the only plain range input is invisible (`opacity: 0`).
        "background-color" => matches!(el, Some("checkbox" | "range")) && want.starts_with("rgb(255, 255, 255)"),
        // The ring of desktop Chromium; here it is that of Android.
        "outline-color" => want.starts_with("rgb(16, 16, 16)"),
        "overflow-x" | "overflow-y" => tag == "select",
        _ => false,
    }
}
fn walk(d: &Doc, id: Id, out: &mut Vec<Id>) {
    if d.tree.element(id).is_none() || SKIP.contains(&d.tree.tag(id)) { return }
    out.push(id);
    for c in d.tree.children(id) { walk(d, c, out) }
}

#[test]
fn computed_styles_match_chromium() {
    let fx: Value = serde_json::from_str(&gunzip(&dir().join("computed.json.gz"))).unwrap();
    let texts: Vec<&str> = fx["values"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
    let names: Vec<&str> = fx["props"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
    let styles: Vec<Vec<usize>> = fx["styles"].as_array().unwrap().iter().map(|s| s.as_array().unwrap().iter().map(|v| v.as_u64().unwrap() as usize).collect()).collect();
    let css = gunzip(&dir().join("app.css.gz"));
    let only = std::env::var("IHN_ONLY").unwrap_or_default();
    let compare: Vec<Prop> = Prop::ALL.iter().copied().filter(|p| names.contains(&p.css()) || matches!(p, Prop::GridColumn | Prop::GridRow | Prop::OverscrollBehavior | Prop::ListMarker)).filter(|p| !matches!(p, Prop::ListMarker)).collect();
    let (mut checked, wrong, mut elements) = (0usize, std::cell::RefCell::new(BTreeMap::<String, (usize, String)>::new()), 0usize);
    let mut bad = vec![];
    let (mut stale, mut cases) = (vec![], 0);
    for case in fx["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        if !only.is_empty() && !name.contains(&only) { continue }
        let page: Value = serde_json::from_str(&gunzip(&dir().join(format!("{name}.json.gz")))).unwrap();
        // Recorded from another version of the page: record again with native/tools/record-computed.mjs.
        if case["page"].as_u64() != Some(page["html"].as_str().unwrap().encode_utf16().count() as u64) { stale.push(name.to_string()); continue }
        cases += 1;
        let n = |v: &Value| v.as_f64().unwrap() as f32;
        let vp = Viewport { w: n(&page["vp"][0]), h: n(&page["vp"][1]), /* emulated: borders snap to CSS px */ dpr: 1.0, safe: [0.0; 4] };
        let b = |k: &str| page["media"][k].as_bool().unwrap();
        let mut doc = Doc::new(&[&css], vp, Media { dark: b("dark"), reduced_motion: false, hover: b("hover"), fine_pointer: b("fine") });
        doc.style.everything = true;
        let mut root = page["root"].as_str().unwrap().to_string();
        if case["theme"] == "flip" { root = if root.contains("data-theme=\"dark\"") { root.replace("data-theme=\"dark\"", "data-theme=\"light\"") } else { root.replace("data-theme=\"light\"", "data-theme=\"dark\"") } }
        doc.load(&format!("<html{root}>{}</html>", page["html"].as_str().unwrap()));
        let mut els = vec![];
        walk(&doc, Id::BODY, &mut els);
        let force: Vec<&str> = case["force"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
        for f in &force {
            let bit = match *f { "hover" => state::HOVER, "active" => state::ACTIVE, "focus" => state::FOCUS, "focus-visible" => state::FOCUS_VISIBLE, "focus-within" => state::FOCUS_WITHIN, _ => panic!() };
            doc.set_state(bit, &[], &els[1..]);
        }
        doc.style.flush(&mut doc.tree, &mut doc.anims);
        let rec = case["els"].as_array().unwrap();
        assert_eq!(els.len(), rec.len(), "{name}");
        let mut cache: BTreeMap<usize, Styled> = BTreeMap::new();
        let mut seen = std::collections::HashSet::new();
        let mut check = |doc: &Doc, id: Id, host: Id, what: &str, k: usize| {
            elements += 1;
            let exp = cache.entry(k).or_insert_with(|| {
                let list: Vec<(&str, &str)> = names.iter().zip(&styles[k]).map(|(p, v)| (*p, texts[*v])).collect();
                from_text(&list, &vp, &mut bad)
            });
            // Animations run in some boxes of the browser and not in others: either value will do.
            let moving = doc.style.current(id).cloned();
            let Some(got) = doc.style.base(id) else { wrong.borrow_mut().entry(format!("(no style) {what} {} {:?}", doc.tree.tag(host), doc.tree.element(host).unwrap().classes)).or_insert((0, String::new())).0 += 1; return };
            // The same style object against the same record: seen already.
            if !seen.insert((std::rc::Rc::as_ptr(&got.c), std::rc::Rc::as_ptr(&got.x), k)) { checked += compare.len(); return }
            let tag = doc.tree.tag(host).to_string();
            let mut fail = |p: &str, g: String, e: String| {
                if known(p, &tag, &g, &e, !what.is_empty(), doc.tree.attr(host, "type")) { return }
                let el = doc.tree.element(host).unwrap();
                let mut all = wrong.borrow_mut();
                let w = all.entry(p.into()).or_insert((0, String::new()));
                w.0 += 1;
                if w.0 <= 4 { w.1 += &format!("\n      {name} {}{} {tag}#{}.{:?}{what}\n        got  {g}\n        want {e}", case["theme"].as_str().unwrap(), force.join("+"), el.id.map_or("", |a| a.as_str()), el.classes.iter().map(|c| c.as_str()).collect::<Vec<_>>()) }
            };
            for p in &compare {
                checked += 1;
                if doc.anims.has(id) && moving.as_ref().is_some_and(|m| close(*p, &m.c, &exp.c)) { continue }
                let text = names.iter().position(|n| *n == p.css()).map_or("", |i| texts[styles[k][i]]);
                if *p == Prop::Transform {
                    let (a, b) = (matrix::list(&got.c.transform, 0.0, 0.0), matrix::list(&exp.c.transform, 0.0, 0.0));
                    if got.c.transform.is_empty() != exp.c.transform.is_empty() || a.iter().zip(&b).any(|(x, y)| (x - y).abs() > 1e-3 * y.abs().max(1.0)) || (what.is_empty() && !close(*p, &got.c, &exp.c)) { fail(p.css(), format!("{:?}", got.c.transform), format!("{text}  {:?}", exp.c.transform)) }
                } else if !close(*p, &got.c, &exp.c) { fail(p.css(), show(*p, &got.c), format!("{text}  {}", show(*p, &exp.c))) }
            }
            // `animation-play-state` is not in the record.
            let play = |m: &Option<std::rc::Rc<ihn_ui::css::props::Motion>>| m.as_ref().map(|m| ihn_ui::css::props::Motion { paused: vec![false], ..(**m).clone() });
            if play(&got.x.motion) != play(&exp.x.motion) { fail("(motion)", format!("{:?}", got.x.motion), format!("{:?}", exp.x.motion)) }
        };
        for (id, k) in els.iter().zip(rec) { /* never laid out: the platform shows them */ if doc.tree.tag(*id) == "option" { continue } check(&doc, *id, *id, "", k.as_u64().unwrap() as usize) }
        for (key, what) in [("before", "::before"), ("after", "::after")] {
            let map = case[key].as_object().unwrap();
            for (i, id) in els.iter().enumerate() {
                let e = doc.tree.element(*id).unwrap();
                let p = if key == "before" { e.before } else { e.after };
                match map.get(&i.to_string()) {
                    Some(k) => check(&doc, p, *id, what, k.as_u64().unwrap() as usize),
                    None => if p.some() { wrong.borrow_mut().entry(format!("(extra {what})")).or_insert((0, String::new())).0 += 1 },
                }
            }
        }
    }
    let wrong = wrong.into_inner();
    bad.sort(); bad.dedup();
    for b in &bad { println!("unread value: {b}") }
    for (p, (n, s)) in &wrong { println!("{n:6} {p}{s}") }
    if !stale.is_empty() { println!("{} cases are of an older page, record them again: {stale:?}", stale.len()) }
    assert!(stale.len() <= cases, "most of the record is of an older page: run native/tools/record-computed.mjs");
    println!("{checked} values of {elements} boxes compared, {} wrong", wrong.values().map(|w| w.0).sum::<usize>());
    assert!(wrong.is_empty() && bad.is_empty());
}
