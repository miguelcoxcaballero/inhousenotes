//! Work limits on the real page: how much is computed again, and (release builds) how long it takes.
mod app;
use app::{page, vp, World, CSS, HTML, PHONE};
use ihn_app::abi::mode;
use ihn_ui::ui::Media;
use std::time::Instant;

/// The best of `n` runs: what the work takes, not what else the machine does.
fn ms<T>(n: usize, mut f: impl FnMut() -> T) -> f64 {
    let mut v: Vec<f64> = (0..n).map(|_| { let t = Instant::now(); let out = std::hint::black_box(f()); let e = t.elapsed().as_secs_f64() * 1e3; drop(out); e }).collect();
    v.sort_by(f64::total_cmp);
    v[0]
}
#[test]
fn timings() {
    let media = Media { dark: true, ..Media::default() };
    let parse = ms(std::env::var("IHN_RUNS").ok().and_then(|v| v.parse().ok()).unwrap_or(60), || page(vp(PHONE), media));
    let sheets = ms(std::env::var("IHN_RUNS").ok().and_then(|v| v.parse().ok()).unwrap_or(60), || ihn_ui::css::sheet::Sheets::new(&[CSS[0], CSS[2], HTML.split("<style>").nth(1).unwrap().split("</style>").next().unwrap()]));
    let first = { let mut v = vec![]; for _ in 0..9 { let mut ui = page(vp(PHONE), media); let t = Instant::now(); ui.doc.style.flush(&mut ui.doc.tree, &mut ui.doc.anims); v.push(t.elapsed().as_secs_f64() * 1e3) } v.sort_by(f64::total_cmp); v[0] };
    println!("page parse {parse:.2} ms (stylesheets {sheets:.2}), first style flush {first:.2} ms");
    if !cfg!(debug_assertions) { assert!(parse < 10.0, "parsing takes {parse} ms") }
}
#[test]
fn small_changes_stay_small() {
    let mut ui = page(vp(PHONE), Media { dark: true, ..Media::default() });
    let mut w = World::boot(&mut ui, mode::DARK_SCHEME, &[]);
    w.frames(&mut ui, 80);
    let all = ui.doc.tree.len();
    let welcome = ui.doc.by_id("welcome-view");
    // A class that no selector mentions, and one on a leaf.
    ui.doc.style.computed = 0;
    ui.doc.class(welcome, "nobody-selects-this", true);
    ui.doc.style.flush(&mut ui.doc.tree, &mut ui.doc.anims);
    assert_eq!(ui.doc.style.computed, 0);
    let b = ui.doc.query(welcome, "button");
    let t = Instant::now();
    ui.doc.class(b, "hidden", true);
    ui.doc.style.flush(&mut ui.doc.tree, &mut ui.doc.anims);
    assert!(ui.doc.style.computed > 0);
    println!("class toggle: {} of {all} nodes computed, {:.3} ms", ui.doc.style.computed, t.elapsed().as_secs_f64() * 1e3);
    assert!(ui.doc.style.computed < 20, "{}", ui.doc.style.computed);
    // Theme switch: the whole page, still quick.
    let html = ihn_ui::tree::Id::HTML;
    let other = if ui.doc.tree.attr(html, "data-theme") == Some("dark") { "light" } else { "dark" };
    let t = Instant::now();
    ui.doc.attr(html, "data-theme", Some(other));
    ui.doc.style.computed = 0;
    ui.doc.style.flush(&mut ui.doc.tree, &mut ui.doc.anims);
    println!("theme switch: {} computed, {:.3} ms", ui.doc.style.computed, t.elapsed().as_secs_f64() * 1e3);
    w.frames(&mut ui, 80);
    // Hovering and pressing do not restyle the page.
    ui.doc.style.computed = 0;
    let chain = ui.doc.chain(b);
    ui.doc.set_state(ihn_ui::css::selector::state::HOVER, &[], &chain);
    ui.doc.style.flush(&mut ui.doc.tree, &mut ui.doc.anims);
    assert!(ui.doc.style.computed < 60, "hover computed {}", ui.doc.style.computed);
}
