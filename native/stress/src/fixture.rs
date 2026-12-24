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
