use super::*;
use crate::{read_profile, Value, SHELL};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Fixture(PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
impl Fixture {
    fn file(&self) -> PathBuf {
        self.0.join("IndexedDB/https_localhost_0/0")
    }
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let suffix = NEXT.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("ihn-?mode=rwc#%&-{}-{suffix}", std::process::id()));
        fs::create_dir(&path).unwrap();
        let f = Self(path);
        fs::create_dir_all(f.file().parent().unwrap()).unwrap();
        let db = Connection::open(f.file()).unwrap();
        db.execute_batch(
            "CREATE TABLE meta(key TEXT UNIQUE,value TEXT);
             INSERT INTO meta VALUES('version','2'),('last_compatible_version','2'),
              ('idb_name',X''),('idb_version','9');
             CREATE TABLE object_stores(id INTEGER PRIMARY KEY,name BLOB,key_path BLOB,
              auto_increment INTEGER,key_generator_current_number INTEGER);
             INSERT INTO object_stores VALUES(1,X'7300',NULL,0,1);
             CREATE TABLE records(row_id INTEGER PRIMARY KEY,object_store_id INTEGER,
              compression_type INTEGER,key BLOB,value BLOB);
             CREATE TABLE blobs(row_id INTEGER PRIMARY KEY,object_type INTEGER,mime_type TEXT,
              size_bytes INTEGER,bytes BLOB);
             CREATE TABLE blob_references(record_row_id INTEGER,blob_row_id INTEGER);
             CREATE TABLE overflow_blob_chunks(blob_row_id INTEGER,chunk_index INTEGER,bytes BLOB);
             INSERT INTO records VALUES (2,1,0,X'306300',X'FF14FF105C6900');
             INSERT INTO blobs VALUES (10,0,'image/png',6,X'0102');
             INSERT INTO blob_references VALUES(2,10);
             INSERT INTO overflow_blob_chunks VALUES(10,2,X'0506'),(10,1,X'0304');",
        )
        .unwrap();
        // Android Chromium uses Snappy for record values, even when the
        // desktop version used to generate a reference uses Zstandard.
        let encoded = snap::raw::Encoder::new()
            .compress_vec(b"\xff\x14\xff\x10I\x54")
            .unwrap();
        db.execute("INSERT INTO records VALUES(1,1,2,X'306200',?1)", [encoded])
            .unwrap();
        f
    }
    fn change(&self, sql: &str) {
        Connection::open(self.file())
            .unwrap()
            .execute_batch(sql)
            .unwrap();
    }
}

#[test]
fn snappy_v2_chunked_blobs_and_read_only_uri() {
    let f = Fixture::new();
    let before = fs::read(f.file()).unwrap();
    let (db, _) = open(&f.file()).unwrap();
    assert!(db.is_readonly("main").unwrap());
    assert!(db.execute("DELETE FROM records", []).is_err());
    drop(db);
    let p = read_profile(&f.0).unwrap();
    assert!(p.is_complete(), "{:?}", p.issues);
    assert_eq!(p.databases[0].name, "");
    assert_eq!(p.databases[0].version, 9);
    let rows = &p.databases[0].stores[0].records;
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].value, Value::Num(42.0));
    assert_eq!(
        rows[1].value,
        Value::Blob {
            obj: 0,
            mime: "image/png".into(),
            size: 6.
        }
    );
    assert_eq!(p.inline_blobs[&0], vec![1, 2, 3, 4, 5, 6]);
    assert_eq!(before, fs::read(f.file()).unwrap());
    assert_eq!(f.file().parent().unwrap().read_dir().unwrap().count(), 1);
}

#[test]
fn missing_or_duplicate_chunk_blocks_only_its_record() {
    for fault in [
        "DELETE FROM overflow_blob_chunks WHERE chunk_index=1",
        "INSERT INTO overflow_blob_chunks VALUES(10,2,X'01')",
        "UPDATE blobs SET size_bytes=1234567890123",
        "DELETE FROM blobs",
        "UPDATE blobs SET object_type=2",
        "UPDATE records SET compression_type=9 WHERE row_id=2",
    ] {
        let f = Fixture::new();
        f.change(fault);
        let p = read_profile(&f.0).unwrap();
        assert!(!p.is_complete());
        assert_eq!(p.unread.len(), 1);
        assert!(p.issues.is_empty());
        assert_eq!(p.unread[0].origin, SHELL);
        assert_eq!(p.unread[0].store.as_deref(), Some("s"));
        assert_eq!(p.unread[0].key, Some(Value::Str("b".into())));
        assert!(p.blobs.is_empty() && p.inline_blobs.is_empty());
        assert_eq!(p.databases[0].stores[0].records[0].value, Value::Num(42.));
    }
}

#[test]
fn migrated_external_media_stays_in_place() {
    let f = Fixture::new();
    f.change("UPDATE blobs SET bytes=NULL; DELETE FROM overflow_blob_chunks;");
    let dir = f.file().with_file_name("0_");
    fs::create_dir(&dir).unwrap();
    let file = dir.join("a");
    fs::write(&file, b"123456").unwrap();
    let p = read_profile(&f.0).unwrap();
    assert!(p.is_complete());
    assert_eq!(p.blobs[0].path.as_ref(), Some(&file));
    assert_eq!(fs::read(file).unwrap(), b"123456");
}

#[test]
fn cannot_silently_ignore_a_journal_or_an_orphan() {
    for suffix in ["-wal", "-journal"] {
        let f = Fixture::new();
        let file = f.file().with_file_name(format!("0{suffix}"));
        fs::write(&file, b"unfinished").unwrap();
        let p = read_profile(&f.0).unwrap();
        assert!(!p.is_complete() && p.databases.is_empty());
        assert_eq!(fs::read(&file).unwrap(), b"unfinished");
    }
    let f = Fixture::new();
    f.change("DELETE FROM object_stores");
    assert!(!read_profile(&f.0).unwrap().is_complete());
}

#[test]
fn future_schema_and_virtual_tables_are_never_accepted() {
    for fault in [
        "UPDATE meta SET value='3' WHERE key='version'",
        "UPDATE meta SET value='3' WHERE key='last_compatible_version'",
        "DROP TABLE records;CREATE VIEW records AS SELECT * FROM records",
        "UPDATE records SET value=X'11223344'",
    ] {
        let f = Fixture::new();
        f.change(fault);
        assert!(!read_profile(&f.0).unwrap().is_complete());
    }
}

#[cfg(unix)]
#[test]
fn symlinked_database_fails_closed() {
    let f = Fixture::new();
    let file = f.file();
    let real = f.0.join("elsewhere");
    fs::rename(&file, &real).unwrap();
    std::os::unix::fs::symlink(&real, &file).unwrap();
    let p = read_profile(&f.0).unwrap();
    assert!(!p.is_complete() && p.databases.is_empty());
}

// Produce genuine committed SQLite WAL frames. Only synthetic builders
// have write access. The reader receives a separate, closed snapshot with
// no -shm file and no SQLite connection pointing at it.
fn wal_fixture() -> (Fixture, usize) {
    let source = Fixture::new();
    let db = Connection::open(source.file()).unwrap();
    db.execute_batch(
        "PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;
        UPDATE records SET compression_type=0,value=X'FF14FF104956' WHERE row_id=1;",
    )
    .unwrap();
    let source_log = source.file().with_file_name("0-wal");
    let committed = fs::metadata(&source_log).unwrap().len() as usize;
    db.execute_batch(
        "BEGIN IMMEDIATE;
        UPDATE records SET value=X'FF14FF104958' WHERE row_id=1;
        UPDATE blobs SET bytes=X'0708';
        COMMIT;",
    )
    .unwrap();
    let f = Fixture::new();
    fs::copy(source.file(), f.file()).unwrap();
    fs::copy(source_log, f.file().with_file_name("0-wal")).unwrap();
    drop(db);
    (f, committed)
}

#[test]
fn restores_wal_without_touching_source_or_creating_shm() {
    let (f, _) = wal_fixture();
    let main = f.file();
    let wal = main.with_file_name("0-wal");
    let snapshot = || [fs::read(&main).unwrap(), fs::read(&wal).unwrap()];
    let before = snapshot();
    let p = read_profile(&f.0).unwrap();
    assert!(p.is_complete(), "{:?}", p.issues);
    assert_eq!(p.databases[0].stores[0].records[0].value, Value::Num(44.0));
    assert_eq!(p.inline_blobs[&0], vec![7, 8, 3, 4, 5, 6]);
    assert_eq!(before, snapshot());
    assert_eq!(main.parent().unwrap().read_dir().unwrap().count(), 2);
}

#[test]
fn torn_last_frame_does_not_expose_any_part_of_its_transaction() {
    let (f, committed) = wal_fixture();
    let wal = f.file().with_file_name("0-wal");
    let bytes = fs::read(&wal).unwrap();
    assert!(bytes.len() > committed + 4096 + 24);
    for size in [committed, committed + 23, bytes.len() - 1] {
        fs::write(&wal, &bytes[..size]).unwrap();
        let p = read_profile(&f.0).unwrap();
        assert!(p.is_complete(), "{:?}", p.issues);
        assert_eq!(p.databases[0].stores[0].records[0].value, Value::Num(43.0));
        assert_eq!(p.inline_blobs[&0], vec![1, 2, 3, 4, 5, 6]);
        assert_eq!(fs::read(&wal).unwrap(), &bytes[..size]);
    }
}

#[test]
fn damaged_complete_frame_does_not_promote_a_stale_snapshot() {
    let (f, committed) = wal_fixture();
    let wal = f.file().with_file_name("0-wal");
    let bytes = fs::read(&wal).unwrap();
    for at in [0, 4, 8, 21, 24, 32, committed + 16, bytes.len() - 1] {
        let mut bad = bytes.clone();
        bad[at] ^= 1;
        fs::write(&wal, &bad).unwrap();
        let p = read_profile(&f.0).unwrap();
        assert!(!p.is_complete() && p.databases.is_empty());
        assert_eq!(fs::read(&wal).unwrap(), bad);
    }
}
