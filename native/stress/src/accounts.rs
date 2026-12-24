//! Profile import boundary. Synthetic accounts and an offline platform
//! (even a successful login cannot send anything outside this process).
use crate::{display::Display, evidence::Sandbox, journal};
use ihn_app::abi::mode;
use ihn_core::codec::Reader;
use ihn_legacy::{Profile, APP, SHELL};
use ihn_native::clock::{monotonic_ms, wall_ms};
use ihn_native::engine::{Engine, Options};
use ihn_native::platform::{op, Platform};
use ihn_native::store::import::Outcome;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

type Settings = BTreeMap<String, String>;
const SIGNED_OUT: &str = "inhouse-notes-oauth-v1:signed-out";
const GRANT: &str = "inhouse-notes-oauth-v1";
const SESSION: &str = "drive-token-v1";
const HINT: &str = "drive-hint-email";
const PROFILE: &str = "drive-profile-v1";
const REMEMBER: &str = "drive-remember-v1";
const FIRST: &str = "first@example.test";
const OTHER: &str = "other@example.test";

fn account(email: &str, active: bool) -> Settings {
    let mut keys = Settings::from([
        (HINT.into(), email.into()),
        (
            PROFILE.into(),
            json!({"email":email,"name":"Fixture"}).to_string(),
        ),
    ]);
    if active {
        let marker = if email == FIRST {
            "local-fixture-a"
        } else {
            "local-fixture-b"
        };
        let expiry = wall_ms() + 3_600_000.;
        let scope = "https://www.googleapis.com/auth/drive";
        keys.insert(REMEMBER.into(), "1".into());
        keys.insert(
            SESSION.into(),
            json!({"token":marker,"expiry":expiry,"grantedScopes":scope}).to_string(),
        );
        keys.insert(
            GRANT.into(),
            json!({"email":email,"access_token":marker,"expiresAt":expiry,"scope":scope,"client_id":"mock","updatedAt":wall_ms()})
                .to_string(),
        );
    }
    keys
}

fn source(primary: Settings, secondary: Settings) -> Profile {
    let mut p = Profile::default();
    p.local_storage.insert(APP.into(), primary);
    p.local_storage.insert(SHELL.into(), secondary);
    p
}

fn tree(root: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut result = vec![];
    if !root.is_dir() {
        return result;
    }
    for entry in fs::read_dir(root).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            result.extend(tree(&path));
        } else {
            result.push((path.clone(), fs::read(path).unwrap()));
        }
    }
    result.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    result
}

fn start(dir: &Sandbox, p: Profile, expected: Option<&str>) {
    if std::env::var("IHN_ACCOUNT_BROWSER").as_deref() == Ok("1") {
        let legacy = dir.0.join("app_webview");
        let mut writer = Command::new("node")
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("account-profile.mjs"))
            .arg(&legacy)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        writer
            .stdin
            .take()
            .unwrap()
            .write_all(&serde_json::to_vec(&p.local_storage).unwrap())
            .unwrap();
        assert!(writer.wait().unwrap().success());
        let before = tree(&legacy);
        assert!(!before.is_empty());
        let read = ihn_legacy::read_profile(&legacy).unwrap();
        assert!(read.issues.is_empty() && read.unread_local.is_empty());
        for (origin, values) in p.local_storage {
            assert!(read.local_storage.get(&origin).cloned().unwrap_or_default() == values);
        }
        assert!(tree(&legacy) == before);
        // No pre-populated destination. Engine::pump executes the actual Android import.
        check(dir, expected);
    } else {
        install(dir, p);
        check(dir, expected);
    }
}

fn install(dir: &Sandbox, p: Profile) {
    let store = journal::open(&dir.0);
    assert!(matches!(store.import(p).unwrap(), Outcome::Complete(_)));
    assert!(store.flush(Duration::from_secs(5)));
}

#[derive(Default)]
struct Sink(Mutex<Vec<(u32, Option<&'static str>)>>);
impl Platform for Sink {
    fn wake(&self) {}
    fn request(&self, id: u32, op: u8, data: &[u8]) {
        if id == 0 {
            return;
        }
        let subject = if op == op::HTTP {
            let mut r = Reader::new(data);
            let _method = r.str().unwrap();
            let _url = r.str().unwrap();
            let h = r.str().unwrap();
            if h.contains("Bearer local-fixture-a") {
                Some(FIRST)
            } else if h.contains("Bearer local-fixture-b") {
                Some(OTHER)
            } else {
                None
            }
        } else {
            None
        };
        self.0.lock().unwrap().push((id, subject));
    }
    fn intl(&self, _: u32, s: &str) -> String {
        s.to_owned()
    }
    fn log(&self, _: u32, _: &str) {}
}

fn check(dir: &Sandbox, expected: Option<&str>) {
    let legacy = dir.0.join("app_webview");
    let before = tree(&legacy);
    let sink = Arc::new(Sink::default());
    let mut engine = Engine::create(
        Options {
            legacy: legacy.clone(),
            language: "en".into(),
            platform: "Android".into(),
            region: "US".into(),
            flags: mode::APP | mode::E2E | mode::ONLINE,
            touch_points: 10,
            time_zone: "UTC".into(),
            url: "https://inhousenotes.com/?e2e=1".into(),
            ..Default::default()
        },
        &dir.0.join("files"),
        &dir.0.join("cache"),
        sink.clone(),
    )
    .unwrap();
    let mut display = Display::default();
    let start = Instant::now();
    let mut ready = None;
    let mut subjects = Vec::new();
    let mut signed_in = false;
    while start.elapsed() < Duration::from_secs(12) {
        engine.pump();
        engine.frame(monotonic_ms());
        let reply = engine.remote();
        display
            .consume(engine.stream(), |id| reply.complete(id, 1, vec![]))
            .unwrap();
        for (request, actor) in std::mem::take(&mut *sink.0.lock().unwrap()) {
            if let Some(actor) = actor {
                subjects.push(actor);
            }
            reply.complete(request, -1, vec![]);
        }
        if engine.is_ready() {
            let auth: Value = serde_json::from_str(&engine.test("auth.state", "[]")).unwrap();
            signed_in |= auth["signedIn"] == true;
            if ready.get_or_insert_with(Instant::now).elapsed() > Duration::from_millis(650) {
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(engine.is_ready());
    assert!(engine.flush(Duration::from_secs(5)));
    drop(engine);
    assert!(tree(&legacy) == before, "legacy input changed");
    if !before.is_empty() {
        let store = journal::open(&dir.0);
        assert!(!store.import_pending());
        eprintln!("Chromium import complete, source unchanged");
    }
    eprintln!(
        "synthetic startup signed_in={signed_in}, authenticated calls={}, unexpected identity={}",
        subjects.len(),
        subjects.iter().any(|a| Some(*a) != expected)
    );
    assert!(
        subjects.iter().all(|actor| Some(*actor) == expected),
        "request dispatched with another origin's identity"
    );
    assert_eq!(
        signed_in,
        expected.is_some(),
        "unexpected restored login state"
    );
    if expected.is_some() {
        assert!(!subjects.is_empty(), "positive control never tried Drive");
    }
}

#[test]
fn active_app_precedes_other_shell_user() {
    let dir = Sandbox::new();
    start(
        &dir,
        source(account(FIRST, true), account(OTHER, true)),
        Some(FIRST),
    );
}

#[test]
fn shell_only_is_retained() {
    let dir = Sandbox::new();
    start(
        &dir,
        source(Settings::new(), account(OTHER, true)),
        Some(OTHER),
    );
}

#[test]
#[ignore = "A4 regression: explicit opt-out and an older shell session"]
fn app_signout_overrides_old_shell() {
    let dir = Sandbox::new();
    start(
        &dir,
        source(
            Settings::from([(SIGNED_OUT.into(), "1".into())]),
            account(OTHER, true),
        ),
        None,
    );
}

#[test]
#[ignore = "A4 regression: no combining a local library and another account's login"]
fn no_fallback_to_different_profile() {
    let dir = Sandbox::new();
    start(
        &dir,
        source(account(FIRST, false), account(OTHER, true)),
        None,
    );
}

#[test]
fn native_signout_during_partial_import() {
    let dir = Sandbox::new();
    {
        let store = journal::open(&dir.0);
        let mut partial = source(account(FIRST, false), Settings::new());
        for key in [SESSION, GRANT, REMEMBER] {
            partial.unread_local.push((APP.into(), Some(key.into())));
        }
        assert!(matches!(
            store.import(partial).unwrap(),
            Outcome::Incomplete(..)
        ));
        for key in [SESSION, GRANT, HINT, PROFILE, REMEMBER] {
            store.ls.remove(key);
        }
        store.ls.set(SIGNED_OUT, "1").unwrap();
        store.ls_changed();
        assert!(store.flush(Duration::from_secs(5)));
    }
    install(&dir, source(account(FIRST, true), account(OTHER, true)));
    check(&dir, None);
}

#[test]
fn signed_out_without_other_profile_stays_out() {
    let dir = Sandbox::new();
    start(
        &dir,
        source(
            Settings::from([(SIGNED_OUT.into(), "1".into())]),
            Settings::from([("unrelated-theme".into(), "blue".into())]),
        ),
        None,
    );
    assert_eq!(
        journal::open(&dir.0).ls.get("unrelated-theme").as_deref(),
        Some("blue")
    );
}

#[test]
#[ignore = "A4 regression: a signed-out marker must dominate an older token even on the same origin"]
fn interrupted_logout_with_old_session() {
    let dir = Sandbox::new();
    let mut stale = account(FIRST, true);
    stale.insert(SIGNED_OUT.into(), "1".into());
    start(&dir, source(stale, Settings::new()), None);
}

#[test]
#[ignore = "A4 regression: a damaged primary key allowed the fallback to shadow repaired auth"]
fn repaired_primary_is_not_shadowed_by_fallback() {
    let dir = Sandbox::new();
    {
        let store = journal::open(&dir.0);
        let mut partial = source(Settings::new(), account(OTHER, true));
        partial.unread_local.push((APP.into(), None));
        assert!(matches!(
            store.import(partial).unwrap(),
            Outcome::Incomplete(..)
        ));
        assert!(store.flush(Duration::from_secs(5)));
    }
    install(&dir, source(account(FIRST, true), account(OTHER, true)));
    check(&dir, Some(FIRST));
}
