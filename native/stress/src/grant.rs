//! Native shared session discovery with a deterministic fake Android provider.
//! Each case uses a private store. No network calls, real grants or credentials.
use crate::{display::Display, evidence::Sandbox};
use ihn_app::abi::{life, mode};
use ihn_core::codec::Reader;
use ihn_native::clock::{monotonic_ms, wall_ms};
use ihn_native::engine::{Engine, Options};
use ihn_native::platform::{op, Platform};
use ihn_native::store::Shared;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Default)]
struct Bridge(Mutex<Vec<(u32, bool)>>);
impl Platform for Bridge {
    fn wake(&self) {}
    fn request(&self, id: u32, kind: u8, args: &[u8]) {
        if id == 0 {
            return;
        }
        let shared = if kind == op::SECRET {
            let mut r = Reader::new(args);
            r.u8().unwrap() == 0 && r.str().unwrap() == "google-session"
        } else {
            false
        };
        self.0.lock().unwrap().push((id, shared));
    }
    fn intl(&self, _: u32, s: &str) -> String {
        s.to_owned()
    }
    fn log(&self, _: u32, _: &str) {}
}

#[derive(Copy, Clone, PartialEq, Eq)]
enum Startup {
    Fresh,
    Unavailable,
    SignedOut,
    OtherAccount,
}

fn session(email: &str) -> String {
    json!({"access_token":"synthetic-only","scope":"https://www.googleapis.com/auth/drive",
        "expiresAt":wall_ms() + 3_600_000.0, "client_id":"mock","email":email,
        "updatedAt":wall_ms()})
    .to_string()
}

fn discover(lag: Duration, startup: Startup) {
    let dir = Sandbox::new();
    let system = Arc::new(Bridge::default());
    let other = "other@example.test";
    if matches!(startup, Startup::OtherAccount | Startup::SignedOut) {
        let store = Shared::open(&dir.0.join("files"), &dir.0.join("cache")).unwrap();
        if startup == Startup::SignedOut {
            store
                .ls
                .set("inhouse-notes-oauth-v1:signed-out", "1")
                .unwrap();
        } else {
            store
                .ls
                .set("inhouse-notes-oauth-v1", &session(other))
                .unwrap();
            store.ls.set("drive-hint-email", other).unwrap();
            store
                .ls
                .set(
                    "drive-profile-v1",
                    &json!({"email":other,"name":"Other"}).to_string(),
                )
                .unwrap();
        }
        store.ls_changed();
        assert!(store.flush(Duration::from_secs(5)));
    }
    let mut engine = Engine::create(
        Options {
            language: "en".into(),
            platform: "Android".into(),
            region: "US".into(),
            flags: mode::E2E | mode::ONLINE,
            touch_points: 10,
            time_zone: "UTC".into(),
            url: "https://inhousenotes.com/?e2e=1".into(),
            ..Default::default()
        },
        &dir.0.join("files"),
        &dir.0.join("cache"),
        system.clone(),
    )
    .unwrap();
    let mut display = Display::default();
    let grant = session("ana@example.test").into_bytes();
    let start = Instant::now();
    let mut asked = None;
    let mut delivered = None;
    let mut pending = Vec::new();
    let mut resumed = false;
    let mut reads = 0;
    let mut signed_in = false;
    let limit = Duration::from_secs(12) + lag;
    while start.elapsed() < limit {
        for (request, shared) in std::mem::take(&mut *system.0.lock().unwrap()) {
            if shared {
                reads += 1;
                asked.get_or_insert_with(Instant::now);
                pending.push(request);
            } else {
                // A network failure must not discard an otherwise valid shared session.
                engine.remote().complete(request, -2, vec![]);
            }
        }
        if asked.is_some_and(|t| t.elapsed() >= lag) {
            for request in pending.drain(..) {
                delivered.get_or_insert_with(Instant::now);
                if startup == Startup::Unavailable && reads == 1 {
                    engine.remote().complete(request, -1, vec![]);
                } else {
                    engine.remote().complete(request, 0, grant.clone());
                }
            }
        }
        engine.pump();
        engine.frame(monotonic_ms());
        let reply = engine.remote();
        display
            .consume(engine.stream(), |id| reply.complete(id, 1, vec![]))
            .unwrap();
        if let Some(sent) = delivered
            .or_else(|| (startup == Startup::SignedOut && engine.is_ready()).then_some(start))
        {
            if engine.is_ready() {
                let auth: Value = serde_json::from_str(&engine.test("auth.state", "[]")).unwrap();
                if auth["signedIn"] == true {
                    if startup == Startup::OtherAccount {
                        assert_eq!(
                            auth["email"], other,
                            "shared grant changed the local account"
                        );
                    }
                    signed_in = true;
                    break;
                }
            }
            if !resumed && sent.elapsed() > Duration::from_millis(450) {
                for (event, arg) in [
                    (life::VISIBILITY, 1.),
                    (life::OFFLINE, 0.),
                    (life::ONLINE, 0.),
                    (life::VISIBILITY, 0.),
                    (life::FOCUS, 0.),
                ] {
                    engine.lifecycle(event, arg, 0., 0., "");
                }
                resumed = true;
            }
            if sent.elapsed() > Duration::from_secs(3)
                || (startup == Startup::SignedOut
                    && resumed
                    && sent.elapsed() > Duration::from_secs(1))
            {
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    if startup == Startup::SignedOut {
        assert!(engine.is_ready() && resumed && !signed_in);
        assert_eq!(
            reads, 0,
            "requested a shared session after explicit sign-out"
        );
        return;
    }
    if startup == Startup::OtherAccount {
        assert!(engine.flush(Duration::from_secs(5)));
        drop(engine);
        let store = Shared::open(&dir.0.join("files"), &dir.0.join("cache")).unwrap();
        let data = store.ls.get("inhouse-notes-oauth-v1").unwrap();
        let account: Value = serde_json::from_str(&data).unwrap();
        assert_eq!(account["email"], other, "changed the persistent account");
    }
    let elapsed = delivered
        .expect("no shared provider callback")
        .duration_since(asked.unwrap());
    eprintln!("synthetic shared session {reads} provider reads, callback after {elapsed:?}, resumed={resumed}, signedIn={signed_in}");
    assert!(
        signed_in,
        "fresh shared session lost before or after resume"
    );
}

#[test]
fn immediate() {
    discover(Duration::ZERO, Startup::Fresh);
}

#[test]
fn explicit_sign_out() {
    discover(Duration::ZERO, Startup::SignedOut);
}

#[test]
fn do_not_switch_accounts() {
    discover(Duration::ZERO, Startup::OtherAccount);
}

#[test]
#[ignore = "A4 Android shared provider fault injection, run explicitly"]
fn retry_on_resume() {
    discover(Duration::ZERO, Startup::Unavailable);
}

#[test]
#[ignore = "A4 Android shared provider fault injection, run explicitly"]
fn late() {
    discover(Duration::from_millis(3300), Startup::Fresh);
}
