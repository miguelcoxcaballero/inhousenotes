//! Verify an APK migration on a private copy of the native data. The on-device
//! and Chromium sources are never opened by the native database in this test.
use crate::{driver::Driver, evidence::Sandbox, journal};
use ihn_app::abi::Io;
use ihn_app::store::{sv, Reply, Tx};
use ihn_core::v5::sha256::sha256;
use rusqlite::{Connection, OpenFlags};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

fn check(dir: &Path, spec: &Value) {
    // Check the Android transaction marker before a host engine can touch this
    // database. It may still be in the WAL if the app was force-stopped.
    let db = Connection::open_with_flags(
        dir.join("files/ihn/store.db"),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let marker: String = db
        .query_row("SELECT v FROM meta WHERE k='legacy_import'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(marker, "done", "no successful migration");
    let integrity: String = db
        .query_row("PRAGMA quick_check", [], |r| r.get(0))
        .unwrap();
    assert_eq!(integrity, "ok");
    drop(db);
    let s = journal::open(dir);
    assert!(!s.import_pending() && s.salvaged.is_none());
    for (key, value) in spec["settings"].as_object().unwrap() {
        assert_eq!(
            s.ls.get(key).as_deref(),
            value.as_str(),
            "missing local setting"
        );
    }
    let documents = spec["documents"].as_array().unwrap();
    assert_eq!(documents.len(), 2);
    let account = documents[0]["account"].as_str().unwrap();
    let images = spec["assets"].as_array().unwrap();
    assert!(images.len() >= 2);
    let mut t = Tx::new();
    t.kv_scan(account);
    for document in documents {
        assert_eq!(document["added"], 4);
        t.doc_get(document["docId"].as_str().unwrap());
    }
    for image in images {
        let hash = sv::unhex(image["key"].as_str().unwrap()).unwrap();
        t.asset_get(&hash.try_into().unwrap());
    }
    let data = journal::submit(&s, journal::job(t, vec![]));
    let io = Io {
        req: 0,
        status: 0,
        obj: 0,
        data: &data.data,
    };
    let mut r = Reply::new(&io);
    let mut prefs = false;
    let n = spec["padding"].as_u64().unwrap() as usize;
    let mut seen = vec![false; n];
    for (key, value) in r.rows() {
        let name = key.items()[1].as_str().unwrap();
        if let Some(idx) = name.strip_prefix("ihn-upgrade-") {
            let i = idx.parse::<usize>().unwrap();
            assert!(!std::mem::replace(&mut seen[i], true));
            assert_eq!(value.as_str(), Some(format!("fixture-{i}").as_str()));
        } else if name == "preferences" {
            assert_eq!(value.get("retentionDays").as_f64(), Some(37.));
            prefs = true;
        }
    }
    assert!(
        prefs && seen.iter().all(|v| *v),
        "a preference or migration batch was lost"
    );
    for d in documents {
        let record = r.doc().expect("document missing");
        assert_eq!(record.account, d["account"]);
        assert!(
            record.upload_pending(),
            "offline changes lost their upload obligation"
        );
    }
    assert_eq!(data.blobs.len(), images.len());
    // Reply::blobs is ordered by the offsets of the handles in the ABI reply.
    for (image, (_, blob)) in images.iter().zip(&data.blobs) {
        let record = r.value();
        let sv::Value::Blob { size, mime, .. } = record.get("blob") else {
            panic!("missing image")
        };
        let bytes = blob.read().unwrap();
        assert_eq!(*size, bytes.len() as f64);
        assert_eq!(image["size"], bytes.len() as u64);
        assert_eq!(image["mime"], mime.as_str());
        assert_eq!(sv::hex(&sha256(&bytes)), image["sha256"]);
    }
    assert!(r.reader().is_empty());
    drop(s);

    // Reopen the pulled store with no legacy directory at all. Verify the
    // canonical document including geometry, images, history and version vector.
    let mut d = Driver::start(dir, PathBuf::new(), None);
    for doc in documents {
        d.open_file(
            doc["docId"].as_str().unwrap(),
            doc["name"].as_str().unwrap(),
        );
        let state = d.state("doc.session");
        for key in [
            "docId", "account", "name", "live", "snapshot", "vv", "missing", "pages",
        ] {
            assert_eq!(state[key], doc[key], "cold reopen mismatch in {key}");
        }
        assert_eq!(state["persistent"], true);
        assert_eq!(state["failed"], false);
        d.close();
    }
    eprintln!("Verified {} exact offline revisions, {} distinct image byte streams, local settings, retention, {n} batch keys and both pending uploads",documents.len(),images.len());
}

fn fixture() -> (PathBuf, Value) {
    let dir =
        PathBuf::from(std::env::var_os("IHN_DEVICE_FIXTURE").expect("set IHN_DEVICE_FIXTURE"));
    let expected = serde_json::from_slice(&fs::read(dir.join("expected.json")).unwrap()).unwrap();
    (dir, expected)
}

#[test]
#[ignore = "generate an isolated Chromium profile with upgrade-profile.mjs first"]
fn fixture_import() {
    let (dir, expected) = fixture();
    let root = Sandbox::new();
    crate::fixture::import_fixture(&root.0, &dir);
    check(&root.0, &expected);
}

/// Isolate the consumer's handling of embedded SQLite media. The unchanged
/// fixture_import test is the actual pass/fail criterion. This control uses
/// separate temporary files to feed the same bytes via the LevelDB path.
#[test]
#[ignore = "requires an upgrade-profile.mjs fixture built with --sqlite"]
fn sqlite_media_control() {
    use ihn_native::store::{import::Outcome, Shared};
    let (dir, expected) = fixture();
    let mut profile = ihn_legacy::read_profile(&dir.join("app_webview")).unwrap();
    assert!(profile.is_complete());
    assert!(!profile.inline_blobs.is_empty());
    let root = Sandbox::new();
    let media = Sandbox::new();
    for (id, bytes) in std::mem::take(&mut profile.inline_blobs) {
        let handle = &mut profile.blobs[id];
        assert!(handle.path.is_none() && !bytes.is_empty());
        assert_eq!(handle.size, bytes.len() as u64);
        let path = media.0.join(format!("asset-{id}"));
        fs::write(&path, bytes).unwrap();
        handle.path = Some(path);
    }
    let store = Shared::open(&root.0.join("files"), &root.0.join("cache")).unwrap();
    assert!(matches!(
        store.import(profile).unwrap(),
        Outcome::Complete(_)
    ));
    drop(store);
    drop(media);
    check(&root.0, &expected);
}

#[test]
#[ignore = "only with a database pulled from the disposable upgrade emulator"]
fn installed_apk() {
    let (_, expected) = fixture();
    let source = PathBuf::from(std::env::var_os("IHN_DEVICE_COPY").expect("set IHN_DEVICE_COPY"));
    let root = Sandbox::new();
    crate::fixture::copy_native_store(&root.0, &source);
    check(&root.0, &expected);
}

/// A truncated blob was already detected. A same-length replacement under
/// the previous content address used to survive migration and reach Drive.
/// Only create and alter copies inside Sandbox. Repair from the intact source.
#[test]
#[ignore = "requires a synthetic LevelDB fixture from upgrade-profile.mjs"]
fn same_size_image_damage() {
    use ihn_legacy::{read_profile, APP};
    use ihn_native::store::import::Outcome;

    fn copy(src: &Path, dst: &Path) {
        assert!(src.symlink_metadata().unwrap().is_dir());
        fs::create_dir(dst).unwrap();
        for entry in fs::read_dir(src).unwrap() {
            let entry = entry.unwrap();
            let next = dst.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                copy(&entry.path(), &next);
            } else {
                assert!(entry.file_type().unwrap().is_file());
                fs::copy(entry.path(), next).unwrap();
            }
        }
    }

    let (dir, spec) = fixture();
    let source = dir.join("app_webview");
    let media = Sandbox::new();
    let clone = media.0.join("profile");
    copy(&source, &clone);
    let imported = read_profile(&clone).unwrap();
    assert!(imported.is_complete());
    let key = spec["assets"][0]["sha256"].as_str().unwrap();
    let image = imported
        .databases
        .iter()
        .find(|db| db.name == ihn_app::store::DB_NAME && db.origin == APP)
        .unwrap()
        .stores
        .iter()
        .find(|store| store.name == "assets")
        .unwrap()
        .records
        .iter()
        .find(|r| r.key.as_str() == Some(key))
        .unwrap();
    let sv::Value::Blob { obj, .. } = image.value.get("blob") else {
        panic!("missing image")
    };
    let path = imported.blobs[*obj as usize].path.as_ref().unwrap();
    assert!(path
        .canonicalize()
        .unwrap()
        .starts_with(clone.canonicalize().unwrap()));
    let mut broken = fs::read(path).unwrap();
    assert_eq!(sv::hex(&sha256(&broken)), key);
    let mid = broken.len() / 2;
    broken[mid] ^= 0x40;
    fs::write(path, &broken).unwrap();
    let partial = read_profile(&clone).unwrap();
    assert_eq!(
        partial.unread.len(),
        1,
        "same-size content mismatch must be isolated"
    );
    assert!(partial.issues.is_empty());
    let u = &partial.unread[0];
    assert_eq!(u.origin, APP);
    assert_eq!(u.database, ihn_app::store::DB_NAME);
    assert_eq!(u.store.as_deref(), Some("assets"));
    assert_eq!(u.key.as_ref().and_then(sv::Value::as_str), Some(key));

    let root = Sandbox::new();
    let store = journal::open(&root.0);
    assert!(matches!(
        store.import(partial).unwrap(),
        Outcome::Incomplete(..)
    ));
    assert!(store.import_pending());
    let mut t = Tx::new();
    t.doc_get("scene-template");
    t.doc_get("scene-inline-images");
    t.asset_get(&sv::unhex(key).unwrap().try_into().unwrap());
    let result = journal::submit(&store, journal::job(t, vec![]));
    let io = Io {
        req: 0,
        status: 0,
        obj: 0,
        data: &result.data,
    };
    let mut got = Reply::new(&io);
    assert!(got
        .doc()
        .expect("unrelated note was held back")
        .upload_pending());
    assert!(
        got.doc().is_none(),
        "damaged note released to the Home queue"
    );
    assert!(got.value().is_undef() && result.blobs.is_empty());
    assert!(got.reader().is_empty());
    drop(store);
    assert_eq!(fs::read(path).unwrap(), broken);
    drop(media);
    crate::fixture::import_fixture(&root.0, &dir);
    check(&root.0, &spec);
}
