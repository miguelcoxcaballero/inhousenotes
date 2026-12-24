//! Generate a new Chromium profile from the real application and compare
//! every byte with host/idb.js. No browser profile or user data is committed.
//! npm ci && npm run build
//! cargo test --manifest-path native/Cargo.toml -p ihn-legacy --test chromium -- --ignored --nocapture
use ihn_legacy::{read_profile, KeyPath, Profile, Value, APP, SHELL};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

struct Fixture(PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) {
        // Only the directory this test created, never a caller-provided profile.
        let _ = fs::remove_dir_all(&self.0);
    }
}
impl Fixture {
    fn create(sqlite: bool) -> Self {
        let path = std::env::temp_dir().join(format!(
            "ihn-legacy-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&path).unwrap();
        let f = Self(path);
        assert!(Command::new("node")
            .arg("tests/chromium.mjs")
            .arg(&f.0)
            .arg(if sqlite { "--sqlite" } else { "--leveldb" })
            .status()
            .unwrap()
            .success());
        f
    }
}

// Compare file names, lengths/bytes and modification times, including
// missing or newly created lock files. Do not follow symbolic links.
type Tree = BTreeMap<PathBuf, (std::time::SystemTime, Vec<u8>)>;
fn snapshot(path: &Path) -> Tree {
    let mut files = Tree::new();
    for entry in path.read_dir().unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        let kind = entry.file_type().unwrap();
        if kind.is_symlink() {
            continue;
        }
        let bytes = if kind.is_file() {
            fs::read(&path).unwrap()
        } else {
            if kind.is_dir() {
                files.extend(snapshot(&path));
            }
            vec![]
        };
        files.insert(path, (entry.metadata().unwrap().modified().unwrap(), bytes));
    }
    files
}

fn string(s: &str) -> Value {
    Value::Str(s.to_owned())
}
fn array(items: impl IntoIterator<Item = Value>) -> Value {
    Value::Arr(items.into_iter().collect())
}

fn relocate(v: &mut Value, files: &Profile, bodies: &mut Vec<Value>) {
    match v {
        Value::Blob { obj, size, mime } => {
            let blob = &files.blobs[*obj as usize];
            let bytes = blob
                .path
                .as_ref()
                .map(|p| fs::read(p).unwrap())
                .or_else(|| files.inline_blobs.get(&(*obj as usize)).cloned())
                .unwrap_or_default();
            assert_eq!(bytes.len() as u64, blob.size);
            assert_eq!(*size, blob.size as f64);
            assert_eq!(mime, &blob.mime);
            *obj = bodies.len() as u32;
            bodies.push(Value::Bytes(bytes));
        }
        Value::Map(pairs) => {
            for (k, v) in pairs {
                relocate(k, files, bodies);
                relocate(v, files, bodies);
            }
        }
        Value::Set(items) | Value::Arr(items) => {
            for item in items {
                relocate(item, files, bodies);
            }
        }
        Value::Obj(fields) => {
            for (_, field) in fields {
                relocate(field, files, bodies);
            }
        }
        _ => {}
    }
}

fn encode(p: &Profile, origin: &str) -> Vec<u8> {
    let mut keys: Vec<_> = p.local_storage[origin].keys().collect();
    keys.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    let local = array(
        keys.into_iter()
            .map(|k| array([string(k), string(&p.local_storage[origin][k])])),
    );
    let mut dbs: Vec<_> = p.databases.iter().filter(|d| d.origin == origin).collect();
    dbs.sort_by(|a, b| a.name.encode_utf16().cmp(b.name.encode_utf16()));
    let databases = array(dbs.into_iter().map(|db| {
        assert!(db.last_sequence > 0);
        let stores = array(db.stores.iter().map(|s| {
            let path = match &s.key_path {
                KeyPath::None => Value::Null,
                KeyPath::String(s) => string(s),
                KeyPath::Array(fields) => array(fields.iter().map(|k| string(k))),
            };
            if s.name == "generated" {
                assert_eq!(
                    s.next_key, 77,
                    "deleting a key must not rewind the generator"
                );
            }
            let records = array(
                s.records
                    .iter()
                    .map(|r| array([r.key.clone(), r.value.clone()])),
            );
            array([
                string(&s.name),
                path,
                Value::Bool(s.auto_increment),
                records,
            ])
        }));
        array([string(&db.name), Value::Num(db.version as f64), stores])
    }));
    let mut root = array([string(origin), local, databases]);
    let mut files = vec![];
    relocate(&mut root, p, &mut files);
    let mut bytes = root.encode();
    bytes.extend(array(files).encode());
    bytes
}

fn compare(dir: &Path, profile: &Path) {
    let before = snapshot(profile);
    let p = read_profile(profile).unwrap();
    assert!(
        p.is_complete(),
        "unexpected issues: {:?}, {} unread records",
        p.issues,
        p.unread.len()
    );
    let notes = p
        .databases
        .iter()
        .find(|d| d.name == "inhouse-notes-v6" && d.origin == SHELL)
        .unwrap();
    for name in ["docs", "ops", "assets", "chunks"] {
        assert!(
            notes
                .stores
                .iter()
                .any(|s| s.name == name && !s.records.is_empty()),
            "empty Notes {name}"
        );
    }
    for origin in [APP, SHELL] {
        let expected =
            fs::read(dir.join(format!("{}.bin", origin.trim_start_matches("https://")))).unwrap();
        let got = encode(&p, origin);
        if got != expected {
            let offset = got
                .iter()
                .zip(&expected)
                .position(|(a, b)| a != b)
                .unwrap_or(got.len().min(expected.len()));
            panic!(
                "different import at {origin}, offset {offset}, browser {} bytes, Rust {} bytes",
                expected.len(),
                got.len()
            );
        }
        println!("{origin} matched all {} bytes", got.len());
    }
    assert!(snapshot(profile) == before, "source profile changed");
}

// Copy only the test stores, never move the original profile. An empty
// nested profile must not cause the top-level databases to disappear.
fn compare_flat(fixture: &Path) {
    let source = fixture.join("profile/Default");
    let flat = fixture.join("flat");
    for name in ["Local Storage", "IndexedDB"] {
        fs::create_dir_all(flat.join("Default").join(name)).unwrap();
        for (path, (_, data)) in snapshot(&source.join(name)) {
            let dest = flat.join(path.strip_prefix(&source).unwrap());
            if path.is_file() {
                fs::create_dir_all(dest.parent().unwrap()).unwrap();
                fs::write(dest, data).unwrap();
            }
        }
    }
    // Android can create a directory tree before opening any database.
    // These are empty placeholders, not an initialized nested session.
    fs::create_dir_all(flat.join("Default/Local Storage/leveldb")).unwrap();
    fs::create_dir_all(flat.join("Default/IndexedDB/https_inhousenotes.com_0.indexeddb.leveldb"))
        .unwrap();
    fs::create_dir_all(flat.join("Default/IndexedDB/https_localhost_0")).unwrap();
    compare(fixture, &flat);
}

#[test]
#[ignore = "requires npm ci, npm run build and a Chromium supporting IdbSqliteBackingStore"]
fn sqlite_notes_match_web_host() {
    let fixture = Fixture::create(true);
    let profile = fixture.0.join("profile");
    assert!(profile.join("Default/IndexedDB/https_localhost_0").is_dir());
    compare(&fixture.0, &profile);
    compare_flat(&fixture.0);
    compare(&fixture.0, &fixture.0.join("pending"));
    let p = read_profile(&profile).unwrap();
    assert!(!p.inline_blobs.is_empty(), "fixture needs embedded media");
    assert!(p
        .inline_blobs
        .iter()
        .all(|(i, b)| p.blobs[*i].size == b.len() as u64 && p.blobs[*i].path.is_none()));
}

#[test]
#[ignore = "requires npm ci, npm run build and Playwright Chromium or IHN_CHROMIUM"]
fn offline_notes_match_web_host() {
    let fixture = Fixture::create(false);
    let dir = &fixture.0;
    let profile = dir.join("profile");
    let table_dir = profile.join("Default/IndexedDB/https_localhost_0.indexeddb.leveldb");
    assert!(
        table_dir.read_dir().unwrap().any(|e| e
            .unwrap()
            .path()
            .extension()
            .is_some_and(|ext| ext == "ldb" || ext == "sst")),
        "fixture never exercised LevelDB tables"
    );
    compare(dir, &profile);
    compare_flat(dir);
    compare(dir, &dir.join("pending"));
    compare(dir, &profile.join("Default"));
    // Damage an external file in the disposable test fixture. It must not
    // be silently substituted by an empty blob, or cost unrelated records.
    let p = read_profile(&profile).unwrap();
    let db = p
        .databases
        .iter()
        .find(|d| d.origin == APP && d.name == "Astra-ñ🌵")
        .unwrap();
    let store = db.stores.iter().find(|s| s.name == "compound").unwrap();
    let record = store
        .records
        .iter()
        .find(|r| matches!(r.value.get("blob"), Value::Blob { .. }))
        .unwrap();
    let Value::Blob { obj, .. } = record.value.get("blob") else {
        unreachable!()
    };
    let path = p.blobs[*obj as usize].path.as_ref().unwrap();
    fs::remove_file(path).unwrap();
    let before = snapshot(&profile);
    let partial = read_profile(&profile).unwrap();
    assert!(!partial.is_complete());
    assert!(partial.issues.is_empty());
    assert_eq!(partial.unread.len(), 1);
    let unread = &partial.unread[0];
    assert_eq!(unread.origin, db.origin);
    assert_eq!(unread.database, db.name);
    assert_eq!(unread.store.as_ref(), Some(&store.name));
    assert_eq!(unread.key.as_ref(), Some(&record.key));
    assert!(encode(&partial, SHELL) == encode(&p, SHELL));
    assert!(partial
        .databases
        .iter()
        .any(|d| d.stores.iter().any(|s| !s.records.is_empty())));
    assert!(snapshot(&profile) == before);
}
