//! Use the same installed profile on consecutive offline starts of the real native engine.
use crate::{driver::Driver, evidence::Sandbox, journal};
use ihn_app::abi::Io;
use ihn_app::store::{Reply, Tx};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};

// Keep bytes, modification time and hard-link count. Do not follow symlinks.
type Files = BTreeMap<PathBuf, (Vec<u8>, SystemTime, u64)>;
fn capture(dir: &Path) -> Files {
    let mut files = Files::new();
    for entry in dir.read_dir().unwrap() {
        let entry = entry.unwrap();
        let kind = entry.file_type().unwrap();
        if kind.is_symlink() {
            continue;
        }
        let path = entry.path();
        let bytes = if kind.is_dir() {
            files.extend(capture(&path));
            vec![]
        } else {
            assert!(kind.is_file());
            fs::read(&path).unwrap()
        };
        let m = entry.metadata().unwrap();
        files.insert(path, (bytes, m.modified().unwrap(), m.nlink()));
    }
    files
}

fn verify_store(dir: &Path, id: &str) {
    let store = journal::open(dir);
    assert!(!store.import_pending());
    let mut t = Tx::new();
    t.doc_get(id);
    let response = journal::submit(&store, journal::job(t, vec![]));
    let io = Io {
        req: 0,
        status: 0,
        obj: 0,
        data: &response.data,
    };
    let mut r = Reply::new(&io);
    let doc = r.doc().unwrap();
    assert!(
        doc.upload_pending(),
        "must still attempt to sync these edits"
    );
    assert!(r.reader().is_empty());
}

fn exercise(profile: PathBuf, expected: &Value) {
    let source = capture(&profile);
    let sandbox = Sandbox::new();
    let dir = &sandbox.0;
    let id = expected["docId"].as_str().unwrap();
    let title = expected["name"].as_str().unwrap();
    let mut want = expected.clone();
    for pass in 0..2 {
        let mut d = Driver::start(dir, profile.clone(), None);
        d.open_file(id, title);
        let state = d.state("doc.session");
        for key in [
            "docId", "account", "name", "pages", "live", "snapshot", "vv", "missing",
        ] {
            assert_eq!(state[key], want[key], "{key} on start {pass}");
        }
        assert_eq!(state["persistent"], true);
        assert_eq!(state["failed"], false);
        if pass == 0 {
            d.e.test("editor.view.edit", "[]");
            assert_eq!(d.e.test("doc.session.stroke", "[]"), "true");
            d.until("save native edit", |d| {
                d.state("doc.session")["uncommitted"] == 0
            });
            want = d.state("doc.session");
            assert_eq!(
                want["live"].as_u64(),
                expected["live"].as_u64().map(|n| n + 1)
            );
            assert_ne!(want["snapshot"], expected["snapshot"]);
        }
        d.close();
        d.until("flush history on close", |d| {
            d.state("doc.session")["uncommitted"] == 0
        });
        let closed = d.state("doc.session");
        assert_eq!(closed["live"], want["live"]);
        want = closed;
        assert!(d.e.flush(Duration::from_secs(10)));
        drop(d);
        verify_store(dir, id);
        assert!(source == capture(&profile), "legacy files changed");
    }
}

#[test]
#[ignore = "npm ci, npm run build and Chromium first"]
fn offline_upgrade_and_restart() {
    let tmp = Sandbox::new();
    let program =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../crates/ihn-legacy/tests/chromium.mjs");
    assert!(Command::new("node")
        .arg(program)
        .arg(&tmp.0)
        .status()
        .unwrap()
        .success());
    let expected = serde_json::from_slice(&fs::read(tmp.0.join("offline.json")).unwrap()).unwrap();
    for source in ["profile", "pending"] {
        exercise(tmp.0.join(source), &expected);
    }
}
