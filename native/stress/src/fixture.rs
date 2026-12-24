//! Open only the synthetic upgrade fixture in a fresh sandbox. Never give the
//! engine a path into the Chromium profile or the captured Android store.
use ihn_native::store::{import::Outcome, Shared};
use std::fs;
use std::path::Path;

pub fn import_fixture(dst: &Path, fixture: &Path) {
    let source = fixture.join("app_webview");
    let start = std::time::Instant::now();
    let profile = ihn_legacy::read_profile(&source).unwrap();
    let decoded = start.elapsed();
    assert!(profile.is_complete());
    let store = Shared::open(&dst.join("files"), &dst.join("cache")).unwrap();
    if std::env::var_os("IHN_STRESS_DEBUG").is_some() {
        eprintln!(
            "Source decoded, {} blob handles including {} inline",
            profile.blobs.len(),
            profile.inline_blobs.len()
        );
    }
    match store.import(profile).unwrap() {
        Outcome::Complete(_) => (),
        Outcome::Already => panic!("a new store was already marked as migrated"),
        Outcome::Incomplete(_, kept, report) => panic!(
            "source decoded, destination incomplete ({kept} held, {} records imported)",
            report.records
        ),
    }
    if std::env::var_os("IHN_STRESS_DEBUG").is_some() {
        eprintln!(
            "Chromium decode {decoded:?}, store import {:?}",
            start.elapsed() - decoded
        );
    }
}

pub fn copy_native_store(dst: &Path, source: &Path) {
    assert!(source.symlink_metadata().unwrap().is_dir());
    assert!(source.join("blobs").symlink_metadata().unwrap().is_dir());
    let dst = dst.join("files/ihn");
    fs::create_dir_all(dst.join("blobs")).unwrap();
    for name in ["store.db", "store.db-wal"] {
        let src = source.join(name);
        if name == "store.db" || src.try_exists().unwrap() {
            assert!(src.symlink_metadata().unwrap().is_file());
            fs::copy(src, dst.join(name)).unwrap();
        }
    }
    for e in fs::read_dir(source.join("blobs")).unwrap() {
        let e = e.unwrap();
        assert!(e.file_type().unwrap().is_file());
        fs::copy(e.path(), dst.join("blobs").join(e.file_name())).unwrap();
    }
}

// The web side already created a synthetic account sync folder before it
// went offline. Recreate that remote fixture with the same id in the new mock.
pub fn sync_folder(dir: &Path) -> String {
    use crate::journal;
    use ihn_app::abi::Io;
    use ihn_app::store::{schema::kv, Reply, Tx};
    let store = journal::open(dir);
    let mut tx = Tx::new();
    tx.kv_get("ana@example.test", kv::RELAY_FOLDER);
    let result = journal::submit(&store, journal::job(tx, vec![]));
    let io = Io {
        req: 0,
        status: 0,
        obj: 0,
        data: &result.data,
    };
    let folder = Reply::new(&io).value().as_str().unwrap_or("").to_string();
    assert!(folder.is_empty() || folder.starts_with("1Mock"));
    folder
}

/// The blobs that records of the `assets` store hold: the pictures of documents, without Home's page pictures.
pub fn asset_blobs(db: &rusqlite::Connection) -> Vec<i64> {
    let table: i64 = db
        .query_row(
            "SELECT s.id FROM stores s JOIN dbs d ON d.id = s.db WHERE d.name = ?1 AND s.name = 'assets'",
            [ihn_app::store::DB_NAME],
            |r| r.get(0),
        )
        .unwrap();
    let mut stmt = db
        .prepare(&format!("SELECT v FROM s{table} WHERE b = 1"))
        .unwrap();
    let mut rows = stmt.query([]).unwrap();
    let mut ids = Vec::new();
    while let Some(row) = rows.next().unwrap() {
        let value = row.get_ref(0).unwrap().as_blob().unwrap();
        ihn_native::store::value::walk_blobs(value, &mut |o| {
            ids.push(u32::from_le_bytes(value[o..o + 4].try_into().unwrap()).into())
        });
    }
    ids
}

/// Inject a same-size mismatch or loss of one asset or blob record in the new
/// per-run sandbox only. No mode takes a path to the upgrade source.
pub fn damage_image(private: &crate::evidence::Sandbox, mode: &str) {
    use ihn_core::v5::sha256::sha256;
    use rusqlite::{params, Connection, OpenFlags};
    let path = private.0.join("files/ihn/store.db");
    assert!(path.symlink_metadata().unwrap().is_file());
    assert!(path
        .canonicalize()
        .unwrap()
        .starts_with(private.0.canonicalize().unwrap()));
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE).unwrap();
    let mut images: Vec<(i64, Vec<u8>)> = Vec::new();
    for id in asset_blobs(&db) {
        images.extend(
            db.prepare("SELECT id, data FROM blobs WHERE id = ?1 AND mime = 'image/png' AND refs > 0 AND length(data) = size")
                .unwrap()
                .query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))
                .unwrap()
                .map(Result::unwrap),
        );
    }
    images.sort_by_key(|(_, data)| data.len());
    assert_eq!(images.len(), 2);
    let (id, original) = images.pop().unwrap();
    let (_, mut other) = images.pop().unwrap();
    assert!(original.starts_with(b"\x89PNG\r\n\x1a\n") && other.starts_with(b"\x89PNG\r\n\x1a\n"));
    assert!(original.len() > other.len());
    if mode == "--orphan-image" {
        use crate::journal;
        use ihn_app::store::{sv, Key, Range, Store, Tx};
        drop(db);
        let store = journal::open(&private.0);
        let hash = sha256(&original);
        let mut tx = Tx::new();
        tx.strict = true;
        tx.asset_get(&hash);
        tx.del(Store::Assets, Range::Only(Key::Str(&sv::hex(&hash))));
        tx.asset_get(&hash);
        let result = journal::submit(&store, journal::job(tx, vec![]));
        assert_eq!(result.blobs.len(), 1);
        assert_eq!(result.blobs[0].1.read().unwrap(), original);
        let mut verify = Tx::new();
        verify.asset_get(&hash);
        assert!(journal::submit(&store, journal::job(verify, vec![]))
            .blobs
            .is_empty());
        return;
    }
    let affected = match mode {
        "--missing-image" => db.execute("DELETE FROM blobs WHERE id = ?1", [id]),
        "--corrupt-image" => {
            // Another valid image under the old hash. Leave size, MIME,
            // references and SQLite integrity intact.
            other.resize(original.len(), 0);
            assert_ne!(sha256(&other), sha256(&original));
            db.execute(
                "UPDATE blobs SET data = ?2 WHERE id = ?1",
                params![id, other],
            )
        }
        _ => panic!("unknown damage mode"),
    };
    assert_eq!(affected.unwrap(), 1);
    let ok: String = db
        .query_row("PRAGMA quick_check", [], |r| r.get(0))
        .unwrap();
    assert_eq!(ok, "ok");
}
