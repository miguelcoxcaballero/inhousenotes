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
#[ignore = "A4: v5 data before the first v6 open must not leave the store unusable"]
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
#[ignore = "A4: one damaged table entry must not break all document transactions"]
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
#[ignore = "A4: startup must handle one unreadable setting"]
fn cold_start_invalid_text() {
    check_invalid_text(false);
}

#[test]
#[ignore = "A4: one damaged setting must not panic during salvage"]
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
