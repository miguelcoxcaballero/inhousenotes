//! Adversarial fixtures only. Mutations are confined to newly-created synthetic stores.
//! Ignored reproducers assert the intended invariant. Enable with --include-ignored.
use crate::{evidence::Sandbox, generate};
use ihn_app::store::{sv::Value, v5, DB_NAME};
use ihn_legacy::{Database, KeyPath, Profile, Record, Store, APP};
use ihn_native::store::{import::Outcome, Shared};
use rusqlite::Connection;
use std::fs;
use std::path::Path;

fn bare(dir: &Path) -> std::sync::Arc<Shared> {
    Shared::open(&dir.join("files"), &dir.join("cache")).expect("open store")
}

fn sqlite(dir: &Path) -> Connection {
    let path = dir.join("files/ihn/store.db");
    assert!(path.is_file());
    Connection::open(path).unwrap()
}

fn mark(dir: &Path) {
    fs::write(dir.join("files/ihn/store.db.damaged"), []).unwrap();
}

fn offline() -> Database {
    Database {
        origin: APP.into(),
        name: v5::OFFLINE_DB.into(),
        version: 1,
        last_sequence: 4,
        stores: vec![Store {
            name: "documents".into(),
            key_path: KeyPath::None,
            auto_increment: false,
            next_key: 1,
            records: vec![Record {
                key: Value::Arr(vec![generate::ACCOUNT.into(), "old-id".into()]),
                value: Value::obj([("updatedAt", Value::Num(1234.))]),
            }],
        }],
    }
}

fn save_and_read(dir: &Path) {
    let doc = generate::document(2, 20);
    generate::seed(dir, &doc);
    assert_eq!(
        generate::fingerprint(&generate::read(dir)),
        generate::fingerprint(&doc)
    );
}

#[test]
fn first_save_after_fresh_install() {
    let dir = Sandbox::new();
    save_and_read(&dir.0);
}

#[test]
fn first_save_after_v5_only_upgrade() {
    let dir = Sandbox::new();
    let store = bare(&dir.0);
    let p = Profile {
        databases: vec![offline()],
        ..Profile::default()
    };
    assert!(matches!(store.import(p).unwrap(), Outcome::Complete(_)));
    drop(store);
    // Cold start, then OPEN with exactly the stores and version used in production.
    save_and_read(&dir.0);
}

#[test]
fn salvaged_missing_store() {
    let dir = Sandbox::new();
    save_and_read(&dir.0);
    // Simulate one unrecoverable entry in the store catalogue. Its table still exists.
    let conn = sqlite(&dir.0);
    let n = conn
        .execute(
            "DELETE FROM stores WHERE db=(SELECT id FROM dbs WHERE name=?) AND name='ops'",
            [DB_NAME],
        )
        .unwrap();
    assert_eq!(n, 1);
    drop(conn);
    mark(&dir.0);
    assert!(bare(&dir.0).salvaged.is_some());
    save_and_read(&dir.0);
}

#[test]
fn cold_start_invalid_text() {
    check_invalid_text(false);
}

#[test]
fn salvage_invalid_text() {
    check_invalid_text(true);
}

fn check_invalid_text(salvage: bool) {
    let dir = Sandbox::new();
    save_and_read(&dir.0);
    // SQLite permits invalid UTF-8 bytes under TEXT. One unrelated damaged field.
    sqlite(&dir.0)
        .execute(
            "INSERT INTO ls(k,v) VALUES ('bad-setting', CAST(X'ff' AS TEXT))",
            [],
        )
        .unwrap();
    if salvage {
        mark(&dir.0);
    }
    let s = bare(&dir.0);
    if salvage {
        assert!(s.salvaged.is_some());
    }
    assert_eq!(
        s.ls.get("drive-hint-email").as_deref(),
        Some(generate::ACCOUNT)
    );
    drop(s);
    assert_eq!(generate::read(&dir.0).items.len(), 20);
}

#[test]
fn salvage_valid_text() {
    let dir = Sandbox::new();
    save_and_read(&dir.0);
    mark(&dir.0);
    let s = bare(&dir.0);
    assert!(s.salvaged.is_some());
    drop(s);
    let read = generate::read(&dir.0);
    assert_eq!(
        generate::fingerprint(&read),
        generate::fingerprint(&generate::document(2, 20))
    );
}

fn original_pair(chunk_sizes: [usize; 2]) {
    use ihn_legacy::{Blob, SHELL};
    use std::os::unix::fs::MetadataExt;
    use std::sync::mpsc;
    use std::time::Duration;

    let dir = Sandbox::new();
    let src = Sandbox::new();
    let mut profile = Profile::default();
    let mut expected = Vec::new();
    // Same per-record fields. The imported assets differ in their last byte.
    for (i, origin) in [APP, SHELL].into_iter().enumerate() {
        let path = src.0.join(format!("original-{i}"));
        let size = chunk_sizes[i];
        let mut bytes = vec![0x31; size];
        bytes[size - 1] += i as u8;
        std::fs::write(&path, &bytes).unwrap();
        expected.push((path.clone(), bytes));
        let mime = "application/pdf";
        profile.blobs.push(Blob {
            path: Some(path),
            size: size as u64,
            mime: mime.into(),
        });
        let value = Value::obj([
            ("fileId", generate::DOC.into()),
            (
                "blob",
                Value::Blob {
                    obj: i as u32,
                    size: size as f64,
                    mime: mime.into(),
                },
            ),
        ]);
        profile.databases.push(Database {
            origin: origin.into(),
            name: v5::ORIGINALS_DB.into(),
            version: 1,
            last_sequence: 7,
            stores: vec![Store {
                name: "originals".into(),
                key_path: KeyPath::String("fileId".into()),
                auto_increment: false,
                next_key: 1,
                records: vec![Record {
                    key: generate::DOC.into(),
                    value,
                }],
            }],
        });
    }
    let importer = bare(&dir.0);
    assert!(matches!(
        importer.import(profile).unwrap(),
        Outcome::Complete(_)
    ));
    drop(importer);
    let s = bare(&dir.0);
    let names = [
        v5::ORIGINALS_DB.into(),
        format!("kept:{SHELL}:{}", v5::ORIGINALS_DB),
    ];
    for (i, (path, bytes)) in expected.iter().enumerate() {
        assert!(fs::read(path).unwrap() == *bytes);
        assert_eq!(fs::metadata(path).unwrap().nlink(), 1);
        let (send, recv) = mpsc::channel();
        s.v5_read(
            &names[i],
            "originals",
            Value::Undef,
            5,
            1e6,
            Box::new(move |r| send.send(r).unwrap()),
        );
        let read = recv
            .recv_timeout(Duration::from_secs(3))
            .unwrap()
            .unwrap()
            .expect("missing distinct original after successful import");
        assert_eq!(read.blobs.len(), 1);
        assert!(
            read.blobs[0].1.read().unwrap() == *bytes,
            "wrong original bytes"
        );
    }
}

#[test]
fn different_size_originals_survive() {
    original_pair([200_000, 200_001]);
}

#[test]
#[ignore = "A4: equal size and MIME type do not imply identical blob contents"]
fn same_size_originals_survive() {
    original_pair([200_000, 200_000]);
}

// A real store, with the consumer thread intentionally busy past the open timeout.
// The writer can prove its success through an independent FIFO barrier.
fn check_open_after_ui_stall(stall: bool) {
    use crate::driver::Offline;
    use ihn_app::abi::mode;
    use ihn_app::store::{DB_VERSION, OPEN_TIMEOUT_MS};
    use ihn_native::engine::{Engine, Options};
    use std::sync::{mpsc, Arc};
    use std::time::{Duration, Instant};
    let d = Sandbox::new();
    let s = bare(&d.0);
    let mut e = Engine::create(
        Options {
            flags: mode::E2E,
            language: "en".into(),
            platform: "Android".into(),
            url: "https://inhousenotes.com/".into(),
            ..Default::default()
        },
        &d.0.join("files"),
        &d.0.join("cache"),
        Arc::new(Offline::default()),
    )
    .unwrap();
    // Nothing calls pump between issuing OPEN and proving it completed.
    e.pump();
    let then = Instant::now();
    assert_eq!(e.test("store.open", "[]"), "true");
    let health = |e: &mut Engine| {
        serde_json::from_str::<serde_json::Value>(&e.test("store.health", "[]")).unwrap()["health"]
            .as_str()
            .unwrap()
            .to_string()
    };
    assert_eq!(health(&mut e), "opening");
    let (tx, rx) = mpsc::channel();
    s.call(move |db| tx.send(db.version(DB_NAME).unwrap()).unwrap());
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(2)).unwrap(),
        Some(DB_VERSION)
    );
    let finished = then.elapsed();
    let timeout = Duration::from_secs_f64(OPEN_TIMEOUT_MS / 1000.);
    assert!(finished < timeout);
    if stall {
        // Simulate a long Android UI operation without blocking the SQLite writer.
        std::thread::sleep(timeout + Duration::from_millis(100));
    }
    let mut state;
    loop {
        e.pump();
        state = health(&mut e);
        if state != "opening" || then.elapsed() > timeout + Duration::from_secs(2) {
            break;
        }
    }
    assert_eq!(state, "ready", "store already opened in {finished:?}");
}

#[test]
fn prompt_open_completion() {
    check_open_after_ui_stall(false);
}

#[test]
fn queued_open_completion() {
    check_open_after_ui_stall(true);
}

// Local storage may hold the signed-in identity and user settings. Restoring one
// key cannot revive a different setting the user removed after the first try.
fn local_retry(damaged: bool, unknown_key: bool) {
    use std::time::Duration;
    let dir = Sandbox::new();
    let s = bare(&dir.0);
    let incoming = |first: bool| {
        let mut p = Profile::default();
        let m = p.local_storage.entry(APP.to_owned()).or_default();
        m.insert("existing".into(), "old".into());
        m.insert("removed".into(), "yes".into());
        if first && damaged {
            p.unread_local.push((
                APP.into(),
                (!unknown_key).then(|| "drive-hint-email".into()),
            ));
        } else {
            m.insert("drive-hint-email".into(), generate::ACCOUNT.into());
        }
        p
    };
    let result = s.import(incoming(true)).unwrap();
    if damaged {
        assert!(matches!(result, Outcome::Incomplete(..)));
    } else {
        assert!(matches!(result, Outcome::Complete(_)));
    }
    assert_eq!(s.ls.get("existing").as_deref(), Some("old"));
    s.ls.set("existing", "new").unwrap();
    assert!(s.ls.remove("removed"));
    s.ls_changed();
    assert!(s.flush(Duration::from_secs(10)));
    drop(s);
    if damaged {
        let s = bare(&dir.0);
        assert!(s.import_pending());
        assert!(matches!(
            s.import(incoming(false)).unwrap(),
            Outcome::Complete(_)
        ));
        assert!(!s.import_pending());
    }
    let s = bare(&dir.0);
    assert_eq!(s.ls.get("existing").as_deref(), Some("new"));
    assert_eq!(
        s.ls.get("removed"),
        None,
        "a deleted setting was resurrected"
    );
    assert_eq!(
        s.ls.get("drive-hint-email").as_deref(),
        Some(generate::ACCOUNT),
        "migration marked complete although an earlier missing setting was skipped"
    );
}

#[test]
fn complete_local() {
    local_retry(false, false);
}

#[test]
#[ignore = "A4: a later successful import must take a setting that was unreadable"]
fn recovered_local_key() {
    local_retry(true, false);
}

#[test]
#[ignore = "A4: local storage progress must track keys already taken, including deletes"]
fn recovered_local_unknown_key() {
    local_retry(true, true);
}
