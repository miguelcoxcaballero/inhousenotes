//! A folder that opens and closes like a folder, looked at in every frame, and directories with many files.
//! Web test: tests/v6/e2e 02-home (docs/native/FLOWS.md).
#![cfg(all(feature = "ui", feature = "testapi"))]

mod driver;

use driver::user::*;
use driver::*;
use ihn_native::engine::Options;
use ihn_native::ui::Viewport;

const SCENE: &str = ".drive-folder-transition";
const GHOST: &str = ".drive-folder-transition .drive-folder-ghost";
const LID: &str = ".drive-folder-ghost > .drive-folder-cover";
const PAPER: &str = ".drive-folder-ghost > .drive-folder-sheets";
const SURFACE: &str = ".drive-folder-ghost > .drive-folder-contents";

fn files(net: &Net, dir: &Dir, w: f32, h: f32) -> Phone {
    let mut p = Phone::of(net, dir, Options { viewport: Viewport { w, h, dpr: 1.0, safe: [0.0; 4] }, ..Options::default() }, ANA);
    tab(&mut p, "files");
    p
}
fn style(p: &mut Phone, sel: &str, name: &str) -> String {
    let n = p.all(sel)[0];
    p.e.page().computed_style(n, name)
}
fn number(p: &mut Phone, sel: &str, name: &str) -> f64 { style(p, sel, name).parse().unwrap() }
fn moving(p: &mut Phone) -> bool { p.state("home")["animating"] == true }

/// Watches the scene from the first frame to the last: `back`: the folder closes.
fn watch(p: &mut Phone, back: bool) {
    let content = format!("{SURFACE} > .drive-folder-view");
    p.has(&content);
    assert_eq!(p.count(&content), 1);
    let layer = p.all(SCENE)[0];
    let bounds = p.e.page().rect_of(layer);
    let mut end = bounds;
    let (mut boxes, mut turned, mut early, mut readable) = (vec![], false, false, false);
    while p.is(GHOST) {
        let g = p.all(GHOST)[0];
        let r = p.e.page().rect_of(g);
        boxes.push([r.x, r.y, r.w]);
        let inner = p.all(&content)[0];
        end = p.e.page().rect_of(inner);
        turned |= style(p, LID, "transform").starts_with("matrix3d");
        let (surface, paper) = (number(p, SURFACE, "opacity"), number(p, PAPER, "opacity"));
        // While the lid turns its contents are there, and no loose sheet over them.
        early |= surface > 0.0 && paper == 0.0;
        if surface == 1.0 {
            let (lid, inside) = (p.all(LID)[0], p.all(&content)[0]);
            readable |= p.e.page().rect_of(lid).x + p.e.page().rect_of(lid).w <= p.e.page().rect_of(inside).x + 1.0;
        }
        p.turn();
    }
    assert!(boxes.len() > 8 && turned && early && readable, "{} frames, turned {turned}, contents {early}, lid away {readable}", boxes.len());
    let (first, last) = (boxes[0], boxes[boxes.len() - 1]);
    for k in 0..3 {
        let way = (last[k] - first[k]).signum();
        assert!(boxes.windows(2).all(|w| (w[1][k] - w[0][k]) * way >= -0.02), "{k} turns around: {boxes:?}");
    }
    // The last frame is where the folder stays: its contents are the screen, within a few pixels of the last step.
    if !back {
        let off = [end.x - bounds.x, end.y - bounds.y, end.w - bounds.w, end.h - bounds.h];
        assert!(off.iter().all(|d| d.abs() < 12.0), "{end:?} is not {bounds:?}");
    }
    assert!(if back { last[2] < first[2] } else { last[2] > first[2] });
}

fn opens_and_closes(w: f32, h: f32) {
    let (net, a) = (Net::library(), Dir::new("timeline"));
    let mut p = files(&net, &a, w, h);
    p.click(&card("#drive-folders", "lib-folder-school"));
    watch(&mut p, false);
    p.sees("#drive-folder-view");
    let [x, y, ..] = p.e.rect("#drive-folder-view").unwrap();
    let screen = p.e.page().viewport();
    let r = p.e.rect("#drive-folder-view").unwrap();
    assert!(x + r[2] >= screen.w as f64 - 1.0 && y + r[3] >= screen.h as f64 - 1.0, "it does not fill the screen: {r:?}");
    p.run(300);
    p.click(&card("#drive-view-folders", "lib-folder-maths"));
    p.has(GHOST);
    p.until("the parent stays behind it", |p| p.texts(&format!("{SCENE} .drive-folder-transition-backdrop h2")) == ["School"]);
    watch(&mut p, false);
    p.run(300);
    assert!(p.e.back());
    watch(&mut p, true);
    stack(&mut p, &["My Drive", "School"]);
    p.run(300);
    p.click("#btn-folder-view-back");
    watch(&mut p, true);
    stack(&mut p, &["My Drive"]);
}
#[test]
fn a_folder_opens_and_closes_without_a_jump_on_a_phone() { opens_and_closes(390.0, 824.0) }
#[test]
fn a_folder_opens_and_closes_without_a_jump_on_a_tablet() { opens_and_closes(1060.0, 670.0) }

#[test]
fn back_takes_the_lid_where_it_is() {
    let (net, a) = (Net::library(), Dir::new("where"));
    let mut p = files(&net, &a, 1060.0, 670.0);
    let folder = card("#drive-folders", "lib-folder-school");
    for wait in [0, 120, 280] {
        p.click(&folder);
        p.has(&format!("{SCENE} #drive-folder-view"));
        p.run(wait);
        let now = |p: &mut Phone| [style(p, GHOST, "transform"), style(p, LID, "transform")];
        let ghost = p.all(GHOST);
        let before = now(&mut p);
        assert!(p.e.back(), "Back leaves the app after {wait} ms: {}", p.state("home"));
        assert_eq!((now(&mut p), p.all(GHOST)), (before, ghost), "it jumps after {wait} ms");
        p.gone(SCENE);
        stack(&mut p, &["My Drive"]);
        p.sees(&folder);
        assert!(p.visible(&format!("{folder} .drive-folder-art")));
        p.run(200);
    }
}

#[test]
fn a_folder_with_many_folders_fills_the_screen_and_comes_back_to_the_child() {
    let net = Net::with("lib.fixtures.library(mock); for (let i = 0; i < 80; i++) mock.drive.addFile({ id: 'group-' + i, name: 'Group ' + String(i).padStart(2, '0'), owner: lib.ANA, mimeType: 'application/vnd.google-apps.folder', parents: ['lib-folder-school'] })");
    let a = Dir::new("many");
    let mut p = files(&net, &a, 1060.0, 900.0);
    let folder = card("#drive-folders", "lib-folder-school");
    p.click(&folder);
    p.until("all children", |p| p.items("#drive-view-folders").len() == 81 && !moving(p));
    p.click("#btn-folder-view-back");
    stack(&mut p, &["My Drive"]);
    p.until("closed", |p| !moving(p));
    // The second time the children are known: the first frames have those of the screen and no more.
    p.click(&folder);
    p.has(&format!("{SCENE} #drive-view-folders .drive-folder-art"));
    assert!(p.items("#drive-view-folders").len() < 82 && p.count("#drive-view-folders .drive-folder-art") < 40);
    p.run(250);
    let end = p.e.rect("#drive-folder-view-scroll").unwrap();
    let cards = p.all("#drive-view-folders .drive-folder-card");
    let (mut seen, mut bottom) = (0, 0.0_f64);
    for c in cards {
        let r = p.e.page().rect_of(c);
        if r.h > 0.0 && r.y < end[1] + end[3] {
            seen += 1;
            bottom = bottom.max(r.y + r.h);
        }
    }
    assert!(seen > 8 && bottom > end[1] + end[3] - 60.0, "{seen} cards down to {bottom} of {end:?}");
    p.until("open", |p| !moving(p) && p.items("#drive-view-folders").len() == 81);
    let child = card("#drive-view-folders", "group-63");
    for _ in 0..40 {
        let r = p.e.rect(&child).unwrap_or([0.0, 9999.0, 0.0, 0.0]);
        if r[1] + r[3] < 700.0 {
            break;
        }
        p.drag(TOUCH, &[(530.0, 700.0), (530.0, 400.0)], 6);
        p.run(300);
    }
    p.run(900);
    let place = p.e.rect(&child).unwrap();
    p.click(&child);
    p.until("the child", |p| !moving(p) && p.text("#drive-folder-view-title") == "Group 63");
    p.click("#btn-folder-view-back");
    p.until("back", |p| !moving(p) && p.text("#drive-folder-view-title") == "School");
    p.sees(&format!("{child} .drive-folder-art"));
    let now = p.e.rect(&child).unwrap();
    assert!((now[1] - place[1]).abs() < 2.0, "{place:?} -> {now:?}");
}

#[test]
fn a_directory_of_three_pages_is_listed_once_and_every_card_works() {
    let net = Net::with("lib.fixtures.library(mock); const data = mock.drive.content('lib-doc-syllabus'); for (let i = 0; i < 259; i++) mock.drive.addFile({ id: 'bulk-' + String(i).padStart(3, '0'), name: 'Lesson ' + i + '.pdf', owner: lib.ANA, data, parents: ['lib-folder-school'], modifiedTime: '2026-10-19T08:00:00.000Z' })");
    let a = Dir::new("bulk");
    let mut p = files(&net, &a, 390.0, 824.0);
    let folder = card("#drive-folders", "lib-folder-school");
    p.click(&folder);
    p.until("all files", |p| p.items("#drive-view-files").len() == 260 && !moving(p));
    p.quiet();
    p.click("#btn-folder-view-back");
    p.until("closed", |p| !moving(p));
    // A page that names itself as the next one neither spins nor takes the files away.
    net.eval("mock.broken = mock.inject({ query: /[&?]pageToken=page-100/, times: Infinity, status: 200, body: { files: [], nextPageToken: 'page-100' } })");
    p.click(&folder);
    p.until("open", |p| !moving(p) && p.text("#drive-folder-view-title") == "School");
    p.until("asked", |_| net.eval("return mock.broken.hits") == 1);
    p.quiet();
    p.run(300);
    assert_eq!(net.eval("return mock.broken.hits"), 1);
    let mut want: Vec<String> = vec!["lib-doc-syllabus".into()];
    want.extend((0..259).map(|i| format!("bulk-{i:03}")));
    assert_eq!(p.items("#drive-view-files"), want);
    let last = card("#drive-view-files", "bulk-258");
    let n = p.all(&last)[0];
    p.e.page().scroll_into_view(n);
    p.until("its line", |p| p.texts(&format!("{last} .drive-card-sub")).first().is_some_and(|t| t.contains("Edited")));
    assert_eq!(p.titles("#drive-view-files").last().map(String::as_str), Some("Lesson 258.pdf"));
    p.click(&format!("{last} .drive-card-more"));
    p.click("body > .drive-card-dropdown:not(.hidden) [data-action=star]");
    p.until("the star", |_| net.eval("return mock.drive.accounts.get(lib.ANA).starred.has('bulk-258')") == true);
    p.click(&last);
    p.opened("bulk-258");
}

/// Somebody else filled a folder since: its files are there while the lid still turns, for two requests.
#[test]
fn the_first_answer_of_drive_comes_under_the_moving_lid() {
    let (net, a) = (Net::library(), Dir::new("cold"));
    let mut p = files(&net, &a, 390.0, 824.0);
    net.eval("const data = mock.drive.content('lib-doc-syllabus'); for (let i = 0; i < 32; i++) mock.drive.addFile({ id: 'travel-' + i, name: 'Ticket ' + i + '.pdf', owner: lib.ANA, data, parents: ['lib-folder-travel'] })");
    let requests = || net.eval("return lib.lists(mock).filter(q => q.includes('lib-folder-travel')).length");
    p.click(&card("#drive-folders", "lib-folder-travel"));
    p.until("the first card", |p| p.count("#drive-view-files .drive-card-title") > 0);
    assert!(moving(&mut p), "the folder was open before its files came");
    assert!(p.titles("#drive-view-files")[0].starts_with("Ticket"));
    p.until("open", |p| !moving(p));
    p.until("all", |p| p.items("#drive-view-files").len() == 32);
    p.quiet();
    assert_eq!(requests(), 2);
}

/// What the UI thread spends on each frame while a folder opens and closes; asserts only in a release build
/// (`cargo test --release … the_work_of_each_frame -- --nocapture`). 120 Hz leaves 8.3 ms, drawing included.
#[test]
fn the_work_of_each_frame() {
    let (net, a) = (Net::library(), Dir::new("frame-work"));
    let mut p = files(&net, &a, 1060.0, 670.0);
    for round in 0..3 {
        for back in [false, true] {
            if back {
                assert!(p.e.back());
            } else {
                p.click(&card("#drive-folders", "lib-folder-school"));
            }
            let (mut each, from) = (vec![], std::time::Instant::now());
            while each.is_empty() || moving(&mut p) || from.elapsed().as_millis() < 100 {
                let t = std::time::Instant::now();
                let now = ihn_native::clock::monotonic_ms();
                p.e.frame(now);
                let _ = p.e.stream();
                each.push(t.elapsed().as_secs_f64() * 1e3);
                std::thread::sleep(std::time::Duration::from_micros(4000));
                assert!(from.elapsed().as_secs() < 20, "it never ends");
            }
            let slow: Vec<(usize, f64)> = each.iter().copied().enumerate().filter(|e| e.1 > 4.0).collect();
            each.sort_by(f64::total_cmp);
            let (p50, p95, max) = (each[each.len() / 2], each[each.len() * 95 / 100], each[each.len() - 1]);
            println!("round {round} back {back}: {} frames, p50 {p50:.2} p95 {p95:.2} max {max:.2} ms; over 4 ms: {slow:.1?}", each.len());
            if !cfg!(debug_assertions) && round > 0 {
                assert!(p95 < 4.0, "p95 {p95} ms");
            }
            p.run(400);
        }
    }
}
