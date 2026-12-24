//! Accounts and the menu of the profile on the real app (tests/driver/): sign in, refuse, reconnect, theme, settings,
//! "Soon", sign out. Web tests: tests/v6/e2e 00-boot, 01-signin, 14-updater, 15-soon (docs/native/FLOWS.md).
#![cfg(all(feature = "ui", feature = "testapi"))]

mod driver;

use driver::user::*;
use driver::*;
use ihn_native::engine::Options;
use ihn_native::platform::op;
use serde_json::json;

fn profile(p: &mut Phone) {
    p.click("#btn-drive-profile");
    p.sees("#drive-profile-menu");
}
fn theme(p: &mut Phone) -> String { p.attr("html", "data-theme") }

#[test]
fn welcome_sign_in_home_again_and_sign_out() {
    let (net, a) = (Net::library(), Dir::new("account"));
    let mut p = Phone::start_with(&net, &a, landscape(), "");
    p.until("Welcome", |p| p.e.is_ready() && p.visible("#welcome-view"));
    assert!(!p.visible("#drive-home"));
    // The number of the version, wherever it is written.
    let version = format!("v{}", ihn_native::assets::version());
    let labels: Vec<String> = p.all("[data-app-version]").into_iter().map(|n| p.e.page().doc.tree.text_content(n)).collect();
    assert!(!labels.is_empty() && labels.iter().all(|l| *l == version), "{labels:?} is not {version}");
    // The first button explains; Escape and Back close the sheet.
    p.mouse("#btn-welcome-start");
    p.sees("#welcome-sheet");
    p.until("focus", |p| p.focused("#btn-welcome-login"));
    p.key("Escape", 0);
    p.gone("#welcome-sheet");
    p.click("#btn-welcome-start");
    p.sees("#welcome-sheet");
    p.click("#btn-welcome-login");
    p.sees("#drive-home");
    p.gone("#welcome-view");
    assert_eq!(p.asked(op::OAUTH).len(), 1);
    p.quiet();
    assert!(p.count("#drive-recents [data-drive-item-id]") > 0);
    profile(&mut p);
    p.reads("#drive-profile-name", "Ana Owner");
    p.reads("#drive-profile-email", ANA);
    let lists = net.eval("return lib.lists(mock).length").as_u64().unwrap();
    p.click("#btn-drive-menu-refresh");
    p.gone("#drive-profile-menu");
    p.until("Home is listed again", |_| net.eval("return lib.lists(mock).length").as_u64() > Some(lists));
    drop(p);
    // The next start needs no sign-in.
    let mut p = Phone::start_with(&net, &a, landscape(), "");
    p.until("Home at once", |p| p.e.is_ready() && p.visible("#drive-home"));
    assert!(!p.visible("#welcome-view"));
    p.until("signed in", |p| p.state("auth")["signedIn"] == true);
    assert_eq!(p.asked(op::OAUTH).len(), 0);
    p.quiet();
    // Sign out: nothing of the account is left, also after a restart.
    profile(&mut p);
    p.click("#btn-drive-menu-logout");
    p.sees("#welcome-view");
    p.gone("#drive-home");
    p.run(300);
    drop(p);
    let mut p = Phone::start_with(&net, &a, landscape(), "");
    p.until("it starts", |p| p.e.is_ready());
    p.run(800);
    assert!(p.visible("#welcome-view") && !p.visible("#drive-home"));
    assert_eq!(p.state("auth")["signedIn"], false);
}

#[test]
fn a_refused_consent_says_so_and_an_ended_session_asks_to_reconnect() {
    let (net, a) = (Net::library(), Dir::new("refused"));
    let mut p = Phone::start_with(&net, &a, landscape(), "deny");
    p.until("Welcome", |p| p.e.is_ready() && p.visible("#welcome-view"));
    p.click("#btn-welcome-start");
    p.click("#btn-welcome-login");
    p.reads("#drive-status", "Sign-in failed. Try again.");
    assert!(p.visible("#welcome-view"));
    drop(p);
    // The next start offers the sign-in again.
    let mut p = Phone::tablet(&net, &a);
    p.run(500);
    drop(p);
    // Google ends the session: neither the token nor its renewal is taken.
    net.eval("mock.inject({ host: 'oauth2.googleapis.com', status: 400, json: { error: 'invalid_grant' }, times: Infinity }); mock.drive.tokens.clear()");
    let mut p = Phone::start_with(&net, &a, landscape(), "");
    p.until("Home stays", |p| p.e.is_ready() && p.visible("#drive-home"));
    p.sees("#btn-drive-login");
    p.reads("#btn-drive-login", "Reconnect");
    p.reads("#drive-status", "Drive connection paused. Sign in again to continue syncing.");
    assert!(p.count("#drive-recents [data-drive-item-id]") > 0, "the library of this device stays");
    net.eval("mock.clearInjections()");
    p.click("#btn-drive-login");
    p.gone("#btn-drive-login");
    p.until("signed in", |p| p.state("auth")["signedIn"] == true);
}

#[test]
fn the_profile_menu_night_mode_and_the_loading_screen() {
    let (net, a) = (Net::library(), Dir::new("theme"));
    let mut p = Phone::tablet(&net, &a);
    let day = theme(&mut p);
    profile(&mut p);
    p.click(r#"label[for="theme-toggle"]"#);
    p.until("night", |p| theme(p) == "dark" && day != "dark");
    assert!(p.visible("#drive-profile-menu"), "a tap in the menu keeps it");
    p.tap_at((5.0, 300.0));
    p.gone("#drive-profile-menu");
    p.click("#btn-drive-profile");
    p.sees("#drive-profile-menu");
    assert_eq!(p.attr("#btn-drive-profile", "aria-expanded"), "true");
    assert!(p.e.back(), "Back closes the menu");
    p.gone("#drive-profile-menu");
    assert_eq!(p.attr("#btn-drive-profile", "aria-expanded"), "false");
    // The buttons of a browser are not in the app.
    assert_eq!(p.count("#btn-drive-fullscreen, #btn-fullscreen"), 0);
    assert!(!p.visible("#btn-download-app"));
    p.run(200);
    drop(p);
    let mut p = Phone::start_with(&net, &a, landscape(), "");
    p.until("it starts", |p| p.e.is_ready());
    assert_eq!(theme(&mut p), "dark");
    p.cmd("shell.loading", json!({ "text": "Opening document..." }));
    p.has("#loading-overlay.visible");
    p.reads("#loading-text", "Opening document...");
    assert_eq!(p.attr("#loading-overlay", "aria-busy"), "true");
    p.cmd("shell.hide_loading", json!([]));
    p.until("gone", |p| p.attr("#loading-overlay", "class").is_empty());
}

/// A phone held upright.
fn phone() -> Options { Options { viewport: ihn_native::ui::Viewport { w: 390.0, h: 824.0, dpr: 2.0, safe: [0.0; 4] }, ..Options::default() } }

#[test]
fn diary_and_agenda_answer_soon() { soon("soon", landscape()) }
#[test]
fn diary_and_agenda_answer_soon_on_a_phone() { soon("soon-phone", phone()) }
fn soon(name: &str, like: Options) {
    let (net, a) = (Net::library(), Dir::new(name));
    let mut p = Phone::of(&net, &a, like, ANA);
    for (id, label) in [("#btn-drive-menu-diary", "Diary"), ("#btn-drive-menu-agenda", "Agenda")] {
        profile(&mut p);
        assert!(p.text(id).contains(label));
        assert_eq!(p.text(&format!("{id} .soon-badge")), "Soon");
        let right = |p: &mut Phone, s: &str| p.e.rect(s).map(|r| r[0] + r[2]).unwrap();
        assert!((right(&mut p, "#btn-drive-menu-agenda") - right(&mut p, "#btn-drive-menu-logout")).abs() < 1.0);
        let calls = net.eval("return mock.calls.length");
        p.click(id);
        let t = std::time::Instant::now();
        p.has("#soon-toast.visible");
        assert_eq!(p.text("#soon-toast"), "Soon");
        p.gone("#drive-profile-menu");
        p.run(1000);
        assert!(p.is("#soon-toast.visible"));
        p.has("#soon-toast:not(.visible)");
        let ms = t.elapsed().as_millis();
        assert!((1600..3500).contains(&ms), "{ms} ms");
        assert_eq!(net.eval("return mock.calls.length"), calls);
    }
    // A second tap starts the time again.
    profile(&mut p);
    p.click("#btn-drive-menu-diary");
    p.run(1200);
    profile(&mut p);
    p.click("#btn-drive-menu-agenda");
    p.run(900);
    assert!(p.is("#soon-toast.visible"));
    p.has("#soon-toast:not(.visible)");
    assert_eq!(p.count("#soon-toast"), 1);
}

#[test]
fn scan_answers_soon() { scan("scan", landscape()) }
#[test]
fn scan_answers_soon_on_a_phone() { scan("scan-phone", phone()) }
fn scan(name: &str, like: Options) {
    let (net, a) = (Net::with("lib.addScene(mock, 'template')"), Dir::new(name));
    let mut p = Phone::of(&net, &a, like, ANA);
    p.click(&card("#drive-recents", "scene-template"));
    p.opened("scene-template");
    p.click("#mode-toggle-label");
    p.has("#editor-view:not(.read-only)");
    p.click("#btn-edit-pages");
    p.has("#pages-panel.visible");
    p.click("#btn-scan-page");
    p.has("#soon-toast.visible");
    assert_eq!((p.text("#soon-toast"), p.asked(op::PICK_FILES).len()), ("Soon".into(), 0));
}

/// The sheet itself is Kotlin: the app only asks for it, once at the start and from both menus.
#[test]
fn both_menus_open_the_settings_of_the_updates() {
    let (net, a) = (Net::library(), Dir::new("updates"));
    let mut p = Phone::tablet(&net, &a);
    let asked = |p: &Phone, what: u8| p.asked(op::UPDATE_SETTINGS).iter().filter(|a| a[0] == what).count();
    assert_eq!((asked(&p, 0), asked(&p, 1)), (1, 0));
    assert_eq!(p.texts("[data-inhouse-update-settings]"), ["Updates · A/B", "Updates · A/B"]);
    profile(&mut p);
    p.click("#drive-profile-menu [data-inhouse-update-settings]");
    p.until("asked for", |p| asked(p, 1) == 1);
    p.click(&card("#drive-recents", "lib-doc-ideas"));
    p.opened("lib-doc-ideas");
    p.click("#btn-drive-profile-editor");
    p.sees("#drive-profile-menu-editor");
    p.click("#drive-profile-menu-editor [data-inhouse-update-settings]");
    p.until("asked for again", |p| asked(p, 1) == 2);
}

/// Animations are off when the phone says so, also when that changes.
#[test]
fn reduced_motion_is_respected() {
    let (net, a) = (Net::library(), Dir::new("motion"));
    let mut p = Phone::tablet(&net, &a);
    let reduced = |p: &mut Phone| p.state("app")["flags"].as_u64().unwrap() & ihn_app::abi::mode::REDUCED_MOTION as u64 != 0;
    assert!(!reduced(&mut p));
    p.e.media(ihn_native::engine::media(2));
    p.run(50);
    assert!(reduced(&mut p));
    tab(&mut p, "files");
    p.click(&card("#drive-folders", "lib-folder-school"));
    stack(&mut p, &["My Drive", "School"]);
}

/// Another Inhouse app of this phone has a grant, though its token has ended: Notes starts signed in. Who signs out of
/// Notes stays signed out, although that app keeps its grant.
#[test]
fn a_grant_of_another_inhouse_app_signs_in_and_signing_out_stays() {
    let (net, a) = (Net::library(), Dir::new("grant"));
    let grant = json!({ "email": ANA, "access_token": "old", "refresh_token": format!("refresh-{ANA}"), "client_id": "originating-client", "expiresAt": 1,
        "scope": "https://www.googleapis.com/auth/drive" }).to_string();
    let start = || {
        let p = Phone::start_with(&net, &a, landscape(), "");
        p.device.secrets.lock().unwrap().insert("google-session".into(), grant.clone());
        p
    };
    let renewed = || net.eval("return mock.calls.filter(c => c.host === 'oauth2.googleapis.com' && c.path === '/token').length");
    let mut p = start();
    p.until("signed in without a tap", |p| p.e.is_ready() && p.state("auth")["signedIn"] == true);
    p.sees("#drive-home");
    p.quiet();
    assert_eq!((p.asked(op::OAUTH).len(), renewed()), (0, json!(1)));
    profile(&mut p);
    p.reads("#drive-profile-name", "Ana Owner");
    p.click("#btn-drive-menu-logout");
    p.sees("#welcome-view");
    p.run(300);
    drop(p);
    let mut p = start();
    p.until("it starts", |p| p.e.is_ready());
    p.run(1500);
    assert!(p.visible("#welcome-view") && !p.visible("#drive-home"));
    assert_eq!((p.state("auth")["signedIn"].clone(), renewed()), (json!(false), json!(1)));
}
