//! What a user does at Home, on the real app and UI (tests/driver/): tabs, folders, search, refresh, offline.
//! The web tests of the same behaviours are in tests/v6/e2e (docs/native/FLOWS.md).
#![cfg(all(feature = "ui", feature = "testapi"))]

mod driver;

use driver::user::*;
use driver::*;
use ihn_native::engine::Options;
use serde_json::json;


#[test]
fn home_shows_recents_starred_and_shared_and_its_tabs() {
    let (net, a) = (Net::library(), Dir::new("home"));
    let mut p = Phone::tablet(&net, &a);
    assert_eq!(p.titles("#drive-recents"), ["Shared plan.pdf", "Syllabus.pdf", "Algebra notes.pdf", "Journal.pdf", "Ideas.pdf"]);
    p.until("the starred one", |p| p.items("#drive-starred") == ["lib-doc-journal"]);
    let mut shared = p.items("#drive-shared");
    shared.sort();
    assert_eq!(shared, ["lib-doc-shared", "lib-folder-shared"]);
    p.until("the thumbnails", |p| p.count("#drive-recents .drive-card-preview.is-loaded img") == 5);
    for name in ["starred", "shared", "files", "home"] {
        tab(&mut p, name);
        assert!(p.is(&format!(r#"#home-nav [data-home-tab="{name}"].is-active"#)));
        assert_eq!(p.count("#home-nav .home-nav-tab.is-active"), 1);
        // The glider goes under the tab.
        p.until("the glider arrives", |p| {
            let (g, t) = (p.e.rect(".home-nav-glider").unwrap(), p.e.rect(".home-nav-tab.is-active .home-nav-pill").unwrap());
            (g[0] - t[0]).abs() < 0.6 && (g[2] - t[2]).abs() < 0.6
        });
    }
    tab(&mut p, "files");
    assert_eq!(p.items("#drive-folders"), ["lib-folder-school", "lib-folder-travel"]);
    assert_eq!(p.items("#drive-folder-files"), ["lib-doc-journal", "lib-doc-ideas"]);
    assert!(p.items("#drive-home").iter().all(|i| !i.starts_with("sync-")), "a file of the sync shows");
    p.no_errors();
}

#[test]
fn folders_open_and_close_with_crumbs_escape_and_back() {
    let (net, a) = (Net::library(), Dir::new("folders"));
    let mut p = Phone::tablet(&net, &a);
    tab(&mut p, "files");
    p.click(&card("#drive-folders", "lib-folder-school"));
    stack(&mut p, &["My Drive", "School"]);
    p.sees("#drive-folder-view");
    p.until("its contents", |p| p.items("#drive-view-folders") == ["lib-folder-maths"] && p.items("#drive-view-files") == ["lib-doc-syllabus"]);
    p.click(&card("#drive-view-folders", "lib-folder-maths"));
    stack(&mut p, &["My Drive", "School", "Maths"]);
    p.until("its file", |p| p.items("#drive-view-files") == ["lib-doc-algebra"]);
    let crumbs = p.text("#drive-breadcrumbs");
    assert!(crumbs.contains("My Drive") && crumbs.contains("School") && crumbs.contains("Maths"), "{crumbs}");
    p.key("Escape", 0);
    stack(&mut p, &["My Drive", "School"]);
    p.until("the parent again", |p| p.items("#drive-view-files") == ["lib-doc-syllabus"]);
    p.click("#btn-folder-view-back");
    stack(&mut p, &["My Drive"]);
    p.gone("#drive-folder-view");
    // From two levels down the first crumb goes to My Drive.
    p.click(&card("#drive-folders", "lib-folder-school"));
    stack(&mut p, &["My Drive", "School"]);
    p.click(&card("#drive-view-folders", "lib-folder-maths"));
    stack(&mut p, &["My Drive", "School", "Maths"]);
    p.click("#drive-breadcrumbs button, #drive-breadcrumbs [data-crumb-index]");
    stack(&mut p, &["My Drive"]);
    p.gone("#drive-folder-view");
    p.no_errors();
}

/// `09-offline`: Android Back; host/platform.js.
#[test]
fn back_leaves_nested_folders_one_by_one_and_then_the_app() {
    let (net, a) = (Net::library(), Dir::new("back"));
    let mut p = Phone::tablet(&net, &a);
    assert!(!p.e.back(), "at Home, Back is for Android");
    tab(&mut p, "files");
    p.click(&card("#drive-folders", "lib-folder-school"));
    stack(&mut p, &["My Drive", "School"]);
    p.click(&card("#drive-view-folders", "lib-folder-maths"));
    stack(&mut p, &["My Drive", "School", "Maths"]);
    assert!(p.e.back());
    stack(&mut p, &["My Drive", "School"]);
    p.reads("#drive-folder-view-title", "School");
    assert!(p.e.back());
    stack(&mut p, &["My Drive"]);
    p.gone("#drive-folder-view");
    assert!(!p.e.back());
    // A menu and a dialog take it first.
    p.click("#btn-drive-new");
    p.sees("#drive-create-menu");
    assert!(p.e.back());
    p.gone("#drive-create-menu");
    p.click("#btn-drive-new");
    p.click("#drive-create-pdf");
    p.has("#modal-folder-picker.visible");
    assert!(p.e.back());
    p.has("#modal-folder-picker:not(.visible)");
}

#[test]
fn back_while_a_folder_opens_turns_around() {
    let (net, a) = (Net::library(), Dir::new("turn"));
    let mut p = Phone::tablet(&net, &a);
    tab(&mut p, "files");
    p.click(&card("#drive-folders", "lib-folder-school"));
    p.until("the lid moves", |p| p.state("home")["animating"] == true);
    p.run(60);
    assert!(p.e.back());
    stack(&mut p, &["My Drive"]);
    p.gone("#drive-folder-view");
    p.gone(".drive-folder-transition");
    // And it opens again.
    p.click(&card("#drive-folders", "lib-folder-school"));
    stack(&mut p, &["My Drive", "School"]);
    p.until("its contents", |p| p.items("#drive-view-files") == ["lib-doc-syllabus"]);
}

#[test]
fn a_folder_opened_for_the_first_time_shows_what_drive_answers_late() {
    let (net, a) = (Net::library(), Dir::new("cold"));
    let mut p = Phone::tablet(&net, &a);
    // Somebody adds a file; the list of that folder comes late.
    net.eval("mock.drive.addFile({ id: 'late', name: 'Late.pdf', owner: lib.ANA, parents: ['lib-folder-travel'], data: lib.blankPdf(), modifiedTime: '2026-10-28T08:00:00.000Z' });
        mock.inject({ path: '/drive/v3/files', query: /lib-folder-travel/, delay: 900, times: Infinity })");
    tab(&mut p, "files");
    p.click(&card("#drive-folders", "lib-folder-travel"));
    stack(&mut p, &["My Drive", "Travel"]);
    p.until("the late file", |p| p.items("#drive-view-files") == ["late"]);
    p.click("#btn-folder-view-back");
    stack(&mut p, &["My Drive"]);
    // Leaving before the answer: it changes nothing at Home.
    let files = p.items("#drive-folder-files");
    net.eval("mock.drive.addFile({ id: 'later', name: 'Later.pdf', owner: lib.ANA, parents: ['lib-folder-travel'], data: lib.blankPdf(), modifiedTime: '2026-10-28T09:00:00.000Z' })");
    p.click(&card("#drive-folders", "lib-folder-travel"));
    p.run(80);
    assert!(p.e.back());
    stack(&mut p, &["My Drive"]);
    p.run(1500);
    assert_eq!(p.items("#drive-folder-files"), files);
    p.gone("#drive-folder-view");
}

#[test]
fn search_waits_for_the_last_letter_and_never_finds_sync_files() {
    let (net, a) = (Net::library(), Dir::new("search"));
    let mut p = Phone::tablet(&net, &a);
    let lists = |net: &Net| net.eval("return lib.lists(mock)").as_array().unwrap().clone();
    let before = lists(&net).len();
    p.click("#drive-search");
    p.write("Idea");
    p.until("a search", |_| lists(&net).len() > before);
    p.quiet();
    let sent = lists(&net).split_off(before);
    let named: Vec<_> = sent.iter().filter(|q| q.as_str().unwrap().contains("name contains")).collect();
    assert!(!named.is_empty() && named.iter().all(|q| q.as_str().unwrap().contains("name contains 'Idea'")), "{sent:?}");
    assert_eq!(p.titles("#drive-recents"), ["Ideas.pdf"]);
    tab(&mut p, "files");
    assert_eq!(p.items("#drive-folder-files"), ["lib-doc-ideas"]);
    assert!(p.items("#drive-folders").is_empty());
    p.fill("#drive-search", "zzzz");
    p.until("no result", |p| p.items("#drive-folder-files").is_empty() && p.visible("#drive-folder-empty"));
    p.fill("#drive-search", "");
    p.until("everything again", |p| p.items("#drive-folder-files").len() == 2 && p.items("#drive-folders").len() == 2);
}

#[test]
fn pulling_home_down_refreshes_it_once() {
    let (net, a) = (Net::library(), Dir::new("pull"));
    let mut p = Phone::of(&net, &a, ihn_native::engine::Options { viewport: ihn_native::ui::Viewport { w: 360.0, h: 800.0, dpr: 3.0, safe: [0.0; 4] }, ..Default::default() }, ANA);
    let lists = |net: &Net| net.eval("return lib.lists(mock).length").as_u64().unwrap();
    let before = lists(&net);
    // A short pull springs back.
    p.press_at(TOUCH, (180.0, 300.0));
    p.move_over(TOUCH, &[(180.0, 300.0), (180.0, 312.0), (180.0, 330.0), (180.0, 350.0)], 1);
    p.has("#drive-home.home-is-pulling");
    assert_eq!(p.attr("#home-pull-refresh", "aria-label"), "Pull to refresh");
    p.lift(TOUCH, (180.0, 350.0));
    p.has("#drive-home:not(.home-is-pulling)");
    p.run(300);
    assert_eq!(lists(&net), before);
    net.eval("mock.drive.addFile({ id: 'fresh', name: 'Fresh.pdf', owner: lib.ANA, data: lib.blankPdf(), modifiedTime: '2026-10-30T08:00:00.000Z' })");
    p.press_at(TOUCH, (180.0, 300.0));
    p.move_over(TOUCH, &[(180.0, 300.0), (180.0, 312.0), (180.0, 340.0), (180.0, 380.0), (180.0, 420.0)], 1);
    assert_eq!(p.attr("#home-pull-refresh", "aria-label"), "Release to refresh");
    p.lift(TOUCH, (180.0, 420.0));
    p.until("a refresh", |_| lists(&net) > before);
    p.quiet();
    p.has("#drive-home:not(.home-is-refreshing)");
    assert_eq!(p.titles("#drive-recents")[0], "Fresh.pdf");
    let sent = net.eval("return lib.lists(mock)").as_array().unwrap().split_at(before as usize).1.to_vec();
    let mut once = sent.clone();
    once.sort_by_key(|q| q.to_string());
    once.dedup();
    assert_eq!(once.len(), sent.len(), "a list was asked for twice: {sent:?}");
}

#[test]
fn without_a_connection_home_stays_and_says_so() {
    let (net, a) = (Net::library(), Dir::new("offline"));
    let mut p = Phone::tablet(&net, &a);
    let shown = p.titles("#drive-recents");
    p.online(&net, false);
    p.reads("#drive-status", "Offline · changes stay on this device");
    assert_eq!(p.titles("#drive-recents"), shown);
    assert_eq!(p.attr(&card("#drive-recents", "lib-doc-syllabus"), "aria-disabled"), "true");
    // A folder that was never opened.
    tab(&mut p, "files");
    p.click(&card("#drive-folders", "lib-folder-school"));
    stack(&mut p, &["My Drive", "School"]);
    p.until("its contents", |p| p.items("#drive-view-files") == ["lib-doc-syllabus"]);
    p.key("Escape", 0);
    stack(&mut p, &["My Drive"]);
    // A new process without a connection.
    drop(p);
    let mut p = Phone::start_with(&net, &a, landscape(), "");
    p.until("Home from this device", |p| p.titles("#drive-recents") == shown);
    p.until("it knows", |p| p.state("shell")["offline"] == true);
    tab(&mut p, "files");
    assert_eq!(p.items("#drive-folders"), ["lib-folder-school", "lib-folder-travel"]);
    p.online(&net, true);
    p.until("back online", |p| p.state("shell")["offline"] == false);
    p.quiet();
}

#[test]
fn a_change_in_drive_moves_only_its_own_card() {
    let (net, a) = (Net::library(), Dir::new("remote"));
    let mut p = Phone::tablet(&net, &a);
    let neighbour = p.all(&card("#drive-recents", "lib-doc-journal"))[0];
    net.eval("const d = mock.drive; Object.assign(d.file('lib-doc-ideas'), { name: 'Better ideas.pdf', modifiedTime: '2026-10-30T10:00:00.000Z' });
        d.addFile({ id: 'new-doc', name: 'New.pdf', owner: lib.ANA, data: lib.blankPdf(), modifiedTime: '2026-10-29T10:00:00.000Z' }); d.file('lib-doc-syllabus').trashed = true");
    p.cmd("home.refresh", json!([]));
    p.until("the new list", |p| p.titles("#drive-recents").len() == 5 && p.titles("#drive-recents").contains(&"New.pdf".to_string()));
    p.quiet();
    let titles = p.titles("#drive-recents");
    assert!(titles.contains(&"Better ideas.pdf".into()) && !titles.contains(&"Syllabus.pdf".into()) && !titles.contains(&"Ideas.pdf".into()), "{titles:?}");
    assert_eq!(p.all(&card("#drive-recents", "lib-doc-journal"))[0], neighbour, "the card of another file was replaced");
    // A folder with a new name comes first, and the other one is still the same card.
    tab(&mut p, "files");
    assert_eq!(p.items("#drive-folders"), ["lib-folder-school", "lib-folder-travel"]);
    let school = p.all(&card("#drive-folders", "lib-folder-school"))[0];
    net.eval("Object.assign(mock.drive.file('lib-folder-travel'), { name: 'Art', modifiedTime: Date.now() })");
    p.cmd("home.refresh_quiet", json!([]));
    p.until("the folder moves", |p| p.items("#drive-folders") == ["lib-folder-travel", "lib-folder-school"]);
    assert_eq!(p.all(&card("#drive-folders", "lib-folder-school"))[0], school, "the other folder was replaced");
    p.click(&card("#drive-folders", "lib-folder-travel"));
    stack(&mut p, &["My Drive", "Art"]);
}

/// Who is signed in never sees Welcome: placeholders first, then the documents.
#[test]
fn a_start_shows_placeholders_and_not_welcome() {
    let (net, a) = (Net::library(), Dir::new("skeleton"));
    let mut p = Phone::tablet(&net, &a);
    p.run(500);
    drop(p);
    // Nothing of Home is on this device, and the answers of Drive come later.
    assert!(driver::live::records(&a, "catalog", |_, _| None) > 0);
    driver::live::records(&a, "kv", |_, _| None);
    net.eval("mock.inject({ path: '/drive/v3/files', delay: 900, times: Infinity })");
    let mut p = Phone::start_with(&net, &a, landscape(), "");
    let grids = [("#drive-recents", 6), ("#drive-starred", 6), ("#drive-shared", 6), ("#drive-folders", 4), ("#drive-folder-files", 8)];
    let mut most = [0; 5];
    p.until("the documents", |p| {
        assert!(!p.e.is_ready() || !p.visible("#welcome-view"), "Welcome shows");
        for (i, (g, _)) in grids.iter().enumerate() {
            most[i] = most[i].max(p.count(&format!("{g} .drive-card-skeleton, {g} .drive-folder-card-skeleton")));
        }
        p.items("#drive-recents").len() == 5
    });
    assert_eq!(most, grids.map(|g| g.1));
    p.quiet();
    assert_eq!(p.count("#drive-home .drive-card-skeleton"), 0);
}

/// The network comes back and Android says nothing: the app finds out by itself, half a minute later.
#[test]
fn a_connection_that_comes_back_in_silence_is_found() {
    let (net, a) = (Net::library(), Dir::new("silence"));
    let mut p = Phone::tablet(&net, &a);
    let probes = || net.eval("return mock.calls.filter(c => c.url === 'https://www.googleapis.com/drive/v3/about?fields=kind').length").as_u64().unwrap();
    p.online(&net, false);
    p.reads("#drive-status", "Offline · changes stay on this device");
    let (before, since) = (probes(), std::time::Instant::now());
    p.run(3000);
    net.eval("mock.offline = false");
    while p.state("shell")["offline"] == true {
        p.run(100);
        assert!(since.elapsed().as_secs() < 45, "it never asks again");
    }
    let after = since.elapsed().as_secs_f64();
    assert!((28.0..36.0).contains(&after) && probes() == before + 1, "after {after} s with {} probes", probes() - before);
    p.gone("#drive-status");
}

/// `02-home`: a long library scrolls, and a card of a later batch opens.
#[test]
fn a_long_library_scrolls_to_its_end_and_opens_there() {
    let (net, a) = (Net::with("lib.fixtures.long(mock, { count: 150, folders: 12 })"), Dir::new("long"));
    let mut p = Phone::tablet(&net, &a);
    tab(&mut p, "files");
    p.until("all cards", |p| p.items("#drive-folder-files").len() == 150 && p.items("#drive-folders").len() == 12);
    let last = p.items("#drive-folder-files").pop().unwrap();
    // Flings up, as a finger does.
    let sel = card("#drive-folder-files", &last);
    for _ in 0..60 {
        let r = p.e.rect(&sel).unwrap();
        if r[1] + r[3] < 760.0 {
            break;
        }
        p.drag(TOUCH, &[(640.0, 650.0), (640.0, 150.0)], 5);
        p.run(250);
    }
    p.run(600);
    let r = p.e.rect(&sel).unwrap();
    assert!(r[1] > 0.0 && r[1] + r[3] <= 800.0, "the last card is at {r:?}");
    p.click(&sel);
    p.until("it opens", |p| p.state("doc.open")["log"].as_array().is_some_and(|l| l.iter().any(|e| e[0] == *last)));
}

#[test]
fn a_finger_slides_over_the_tabs() {
    let (net, a) = (Net::library(), Dir::new("slide"));
    let mut p = Phone::tablet(&net, &a);
    let from = p.aim(r#"#home-nav [data-home-tab="home"]"#);
    let to = p.aim(r#"#home-nav [data-home-tab="files"]"#);
    p.press_at(TOUCH, from);
    p.move_over(TOUCH, &[from, to], 12);
    assert_eq!(p.attr("#drive-home", "data-home-tab"), "files", "the tab under the finger is not open before the lift");
    p.lift(TOUCH, to);
    p.run(50);
    assert_eq!(p.attr("#drive-home", "data-home-tab"), "files");
    assert!(p.is(r#"#home-nav [data-home-tab="files"].is-active"#));
}

/// The first sign-in: Drive's lists can come before the name of the account.
#[test]
fn the_library_stays_when_the_name_of_the_account_comes_late() {
    let (net, a) = (Net::library(), Dir::new("late"));
    net.eval("mock.late = mock.inject({ times: Infinity, when: r => (r.url.searchParams.get('fields') || '').includes('displayName') && r.url.pathname.endsWith('/about'), hold: true })");
    let mut p = Phone::start_with(&net, &a, landscape(), "");
    p.until("Welcome", |p| p.e.is_ready() && p.visible("#welcome-view"));
    p.click("#btn-welcome-start");
    p.click("#btn-welcome-login");
    p.sees(&card("#drive-recents", "lib-doc-ideas"));
    let before = p.items("#drive-recents");
    p.run(300);
    assert_eq!(p.state("home")["account"], "");
    net.eval("mock.release()");
    p.until("the account", |p| p.state("home")["account"] == ANA);
    for _ in 0..20 {
        p.run(50);
        assert_eq!(p.items("#drive-recents"), before, "Home lost its documents");
    }
}

/// Drive takes its time: what this device knows is on the screen meanwhile.
#[test]
fn the_cards_of_this_device_come_before_drive_answers() {
    let (net, a) = (Net::library(), Dir::new("early"));
    let mut p = Phone::tablet(&net, &a);
    let want = p.items("#drive-recents");
    p.quiet();
    drop(p);
    net.eval("mock.slow = mock.inject({ host: 'www.googleapis.com', hold: true, times: Infinity, at: Date.now() })");
    let mut p = Phone::start_with(&net, &a, landscape(), "");
    p.until("the documents", |p| p.e.is_ready() && p.items("#drive-recents") == want);
    assert_eq!(p.count("#drive-recents .drive-card-skeleton"), 0);
    assert_eq!(net.eval("return mock.calls.filter(c => c.host === 'www.googleapis.com' && c.status === 200 && c.at > mock.slow.at).length"), 0);
    net.eval("mock.clearInjections(); mock.release()");
    p.quiet();
    assert_eq!(p.items("#drive-recents"), want);
}

thread_local!(static CHECKED: std::cell::Cell<u32> = const { std::cell::Cell::new(0) });
/// Runs for a while and after every turn compares what is on the screen with a repaint of everything.
fn watch(p: &mut Phone, what: &str, ms: u64, found: &mut Vec<String>) {
    let end = std::time::Instant::now() + std::time::Duration::from_millis(ms);
    while std::time::Instant::now() < end {
        p.turn();
        let s = p.e.page().stale();
        CHECKED.with(|c| c.set(c.get() + p.e.page().checked() as u32));
        if !s.is_empty() && found.len() < 12 {
            let ui = p.e.page();
            let mut who = String::new();
            let mut at = 0;
            while at + 10 <= s.len() {
                let n = u32::from_le_bytes(s[at + 2..at + 6].try_into().unwrap()) as usize;
                let k = u32::from_le_bytes(s[at + 6..at + 10].try_into().unwrap());
                let id = ihn_ui::tree::Id(k / 4);
                let e = ui.doc.tree.element(id).map(|e| format!("{}.{:?}", e.tag.as_str(), e.classes.iter().map(|c| c.as_str()).collect::<Vec<_>>()));
                let f: Vec<f32> = s[at + 10..(at + 6 + n).min(at + 100)].chunks_exact(4).take(3).map(|b| f32::from_le_bytes(b.try_into().unwrap())).collect();
                who += &format!("[op {} part {} {} {f:?}] ", s[at + 1], k % 4, e.unwrap_or_default());
                at += 6 + n;
            }
            found.push(format!("{what}: {}", who.chars().take(900).collect::<String>()));
        }
    }
    placed(p, what, found);
}

/// The same for the places of the boxes.
fn placed(p: &mut Phone, what: &str, found: &mut Vec<String>) {
    p.until("nothing waits", |p| !p.e.page().doc.tree.has_dirty());
    for (id, a, b) in p.e.page().misplaced().into_iter().take(6) {
        let t = &p.e.page().doc.tree;
        let name = t.element(id).map(|e| format!("{}.{:?}", e.tag.as_str(), e.classes.iter().map(|c| c.as_str()).collect::<Vec<_>>()));
        found.push(format!("{what}: {id:?} {} is at {:?} in {:?}, not {:?} in {:?}", name.unwrap_or_default(), [a.x, a.y, a.w, a.h], a.container, [b.x, b.y, b.w, b.h], b.container));
    }
}

/// The cover of a folder is a layer of its own: whatever moves the folder has to move it too.
#[test]
fn folders_stay_in_one_piece() {
    let (net, a) = (Net::library(), Dir::new("pieces"));
    let mut found = vec![];
    for (w, h, dpr) in [(1280.0, 800.0, 2.0), (412.0, 915.0, 2.625)] {
        let like = Options { viewport: ihn_native::ui::Viewport { w, h, dpr, safe: [0.0; 4] }, ..Options::default() };
        let mut p = Phone::of(&net, &a, like, ANA);
        for tab_name in ["files", "shared", "home", "files"] { tab(&mut p, tab_name); watch(&mut p, tab_name, 500, &mut found); }
        p.click(&card("#drive-folders", "lib-folder-school"));
        watch(&mut p, "opens", 1500, &mut found);
        p.click(&card("#drive-view-folders", "lib-folder-maths"));
        watch(&mut p, "opens the second", 1500, &mut found);
        p.e.back();
        watch(&mut p, "back", 1500, &mut found);
        p.e.back();
        watch(&mut p, "back to the library", 1500, &mut found);
        for tab_name in ["home", "files"] { tab(&mut p, tab_name); watch(&mut p, tab_name, 500, &mut found); }
        // Turned while the folders are hidden, on both sides of a document, and slid over.
        p.click(&card("#drive-folders", "lib-folder-school"));
        watch(&mut p, "opens again", 700, &mut found);
        p.e.viewport(ihn_native::ui::Viewport { w: h, h: w, dpr, safe: [0.0; 4] });
        watch(&mut p, "turned", 500, &mut found);
        p.e.back();
        watch(&mut p, "back, turned", 1200, &mut found);
        tab(&mut p, "home");
        p.e.viewport(ihn_native::ui::Viewport { w, h, dpr, safe: [0.0; 4] });
        watch(&mut p, "turned back", 300, &mut found);
        p.open("lib-doc-ideas");
        watch(&mut p, "document", 800, &mut found);
        if !found.is_empty() { break }
        p.e.back();
        p.home();
        watch(&mut p, "home after the document", 1200, &mut found);
        let from = p.aim(r#"#home-nav [data-home-tab="home"]"#);
        let to = p.aim(r#"#home-nav [data-home-tab="files"]"#);
        p.press_at(TOUCH, from);
        p.move_over(TOUCH, &[from, to], 12);
        p.lift(TOUCH, to);
        watch(&mut p, "slid", 700, &mut found);
    }
    assert!(found.is_empty(), "{}", found.join("\n\n"));
    let n = CHECKED.with(|c| c.get());
    assert!(n > 300, "only {n} pictures were compared");
}

/// A library of real size: folders at the top, documents there and in the folder "School".
fn many(net: &Net, n: usize) {
    net.eval(&format!(r#"
        const FOLDER = 'application/vnd.google-apps.folder', modifiedTime = '2026-10-29T09:00:00.000Z';
        const like = mock.drive.file('lib-doc-ideas'), school = mock.drive.file('lib-folder-school');
        for (let i = 0; i < {n}; i++) {{
          if (i % 5 === 0) mock.drive.addFile({{ id: 'many-f' + i, name: 'Folder ' + i, mimeType: FOLDER, owner: school.owner ?? school.owners?.[0], parents: school.parents, modifiedTime }});
          mock.drive.addFile({{ id: 'many-d' + i, name: 'Document ' + i + '.pdf', owner: like.owner ?? like.owners?.[0], parents: i % 2 ? ['lib-folder-school'] : school.parents, data: like.data ?? mock.drive.content('lib-doc-ideas'), appProperties: like.appProperties, modifiedTime }});
        }}
        return 1;"#));
}

/// The art of the folder is hidden while it is open and shown when it closes. That is one card: the library around it
/// is not sent to the screen again (up to 2.0.6 it was, twice for each opening, and the animation stuttered).
#[test]
fn a_closing_folder_does_not_draw_the_library_again() {
    let (net, a) = (Net::library(), Dir::new("again"));
    many(&net, 100);
    let mut p = Phone::of(&net, &a, Options::default(), ANA);
    tab(&mut p, "files");
    p.run(800);
    let _ = p.e.stream();
    for _ in 0..2 {
        p.click(&card("#drive-folders", "lib-folder-school"));
        p.run(1200);
        let _ = p.e.stream();
        p.e.back();
        let (mut worst, end) = (0, std::time::Instant::now() + std::time::Duration::from_millis(1200));
        while std::time::Instant::now() < end {
            p.e.frame(-1.0);
            p.e.frame(ihn_native::clock::monotonic_ms());
            worst = worst.max(p.e.stream().len());
            std::thread::sleep(std::time::Duration::from_millis(8));
        }
        assert!(worst < 40_000, "one frame sent {worst} bytes");
    }
}

/// `cargo test --release … -- --ignored --nocapture the_cost`: what one frame of a folder's animation costs here.
#[test]
#[ignore = "a measurement"]
fn the_cost_of_a_folder_animation() {
    let (net, a) = (Net::library(), Dir::new("cost"));
    if let Ok(n) = std::env::var("IHN_MANY") { many(&net, n.parse().unwrap()) }
    let mut p = Phone::of(&net, &a, Options { viewport: ihn_native::ui::Viewport { w: 1280.0, h: 800.0, dpr: 2.0, safe: [0.0; 4] }, ..Options::default() }, ANA);
    tab(&mut p, "files");
    p.run(800);
    for round in 0..3 {
        for step in ["open", "close"] {
            let at = if step == "open" { p.aim(&card("#drive-folders", "lib-folder-school")) } else { (0.0, 0.0) };
            let t = std::time::Instant::now();
            if step == "open" {
                p.press_at(TOUCH, at);
                p.lift(TOUCH, at);
            } else {
                p.e.back();
            }
            println!("the {step} itself: {:.1} ms", t.elapsed().as_secs_f64() * 1e3);
            let (mut all, mut bytes) = (vec![], vec![]);
            let start = std::time::Instant::now();
            while start.elapsed().as_millis() < 900 {
                p.e.frame(-1.0);
                let _ = p.e.stream();
                let t = std::time::Instant::now();
                p.e.frame(ihn_native::clock::monotonic_ms());
                all.push(t.elapsed().as_secs_f64() * 1e3);
                bytes.push(p.e.stream().len());
                std::thread::sleep(std::time::Duration::from_secs_f64((8.33e-3 - t.elapsed().as_secs_f64()).max(0.0)));
            }
            let worst: Vec<String> = all.iter().enumerate().filter(|f| *f.1 > 3.0).map(|(i, v)| format!("#{i} {v:.1} ms {} B", bytes[i])).collect();
            all.sort_by(f64::total_cmp);
            println!("{round} {step}: {} frames, median {:.2} ms, p95 {:.2} ms, worst {:.2} ms; over 3 ms: {}", all.len(), all[all.len() / 2], all[all.len() * 95 / 100], all[all.len() - 1], worst.join(", "));
            p.run(700);
        }
    }
}

/// As above for the rest of the app: tabs, a scrolled list, a notebook that opens and closes.
#[test]
#[ignore = "a measurement"]
fn the_cost_of_moving_about() {
    let (net, a) = (Net::library(), Dir::new("about"));
    many(&net, std::env::var("IHN_MANY").ok().and_then(|n| n.parse().ok()).unwrap_or(200));
    let mut p = Phone::of(&net, &a, Options { viewport: ihn_native::ui::Viewport { w: 1280.0, h: 800.0, dpr: 2.0, safe: [0.0; 4] }, ..Options::default() }, ANA);
    tab(&mut p, "files");
    p.run(1500);
    for round in 0..2 {
        for what in ["home", "open", "close", "files", "wheel"] {
            let at = match what { "home" | "shared" | "files" => p.aim(&format!(r#"#home-nav [data-home-tab="{what}"]"#)), "open" => p.aim(&card("#drive-recents", "many-d0")), _ => (640.0, 400.0) };
            let _ = p.e.stream();
            match what {
                "wheel" => { p.e.wheel(640.0, 500.0, 0.0, 900.0, 0); }
                "close" => { p.e.back(); }
                _ => { p.send(DOWN, TOUCH, 7, 0, 1, &[(at.0, at.1, 0.5)]); p.send(UP, TOUCH, 7, 0, 0, &[(at.0, at.1, 0.0)]); }
            }
            let (mut all, mut bytes) = (vec![], vec![]);
            let start = std::time::Instant::now();
            while start.elapsed().as_millis() < 1500 {
                let t = std::time::Instant::now();
                p.e.frame(-1.0);
                p.e.frame(ihn_native::clock::monotonic_ms());
                all.push(t.elapsed().as_secs_f64() * 1e3);
                bytes.push(p.e.stream().len());
                std::thread::sleep(std::time::Duration::from_secs_f64((8.33e-3 - t.elapsed().as_secs_f64()).max(0.0)));
            }
            let worst: Vec<String> = all.iter().enumerate().filter(|f| *f.1 > 3.0 || bytes[f.0] > 60_000).map(|(i, v)| format!("#{i} {v:.1} ms {} kB", bytes[i] / 1000)).collect();
            all.sort_by(f64::total_cmp);
            println!("{round} {what}: {} frames, median {:.2} ms, p95 {:.2}, worst {:.2}; {}", all.len(), all[all.len() / 2], all[all.len() * 95 / 100], all[all.len() - 1], worst.join(", "));
            if what == "wheel" { p.e.wheel(640.0, 500.0, 0.0, -2000.0, 0); p.run(900); }
        }
    }
}

/// Folders among the starred ones: whatever was animated before, every layer ends where a repaint puts it.
#[test]
fn starred_folders_stay_in_their_place() {
    let (net, a) = (Net::library(), Dir::new("starred-folders"));
    net.eval("const a = mock.drive.accounts.get('ana@example.test'); for (const id of ['lib-folder-school', 'lib-folder-travel']) a.starred.add(id); return 1;");
    let mut p = Phone::of(&net, &a, Options { viewport: ihn_native::ui::Viewport { w: 411.0, h: 890.0, dpr: 2.625, safe: [0.0; 4] }, ..Options::default() }, ANA);
    let mut found = vec![];
    watch(&mut p, "start", 500, &mut found);
    for round in 0..3 {
        for name in ["starred", "home", "starred", "files", "starred", "shared", "starred"] {
            let at = p.aim(&format!(r#"#home-nav [data-home-tab="{name}"]"#));
            p.send(DOWN, TOUCH, 7, 0, 1, &[(at.0, at.1, 0.5)]);
            p.send(UP, TOUCH, 7, 0, 0, &[(at.0, at.1, 0.0)]);
            watch(&mut p, &format!("{round} {name}"), if round == 1 { 90 } else { 700 }, &mut found);
        }
        p.run(500);
        p.click(&card("#drive-starred", "lib-folder-school"));
        watch(&mut p, &format!("{round} open"), 900, &mut found);
        p.e.back();
        watch(&mut p, &format!("{round} back"), 900, &mut found);
    }
    println!("{} checks", CHECKED.with(std::cell::Cell::get));
    assert!(found.is_empty(), "{found:#?}");
}
