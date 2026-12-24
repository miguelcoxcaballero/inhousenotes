//! Late recovery of a previously unreadable asset must keep its document atomic
//! without hiding an unaffected document or replacing later native work.
use crate::{evidence::Sandbox, generate, journal, restart};
use ihn_app::abi::Io;
use ihn_app::store::{sv, DocRecord, Reply, Tx, Value, DB_NAME};
use ihn_core::doc::{Author, Doc, Tx as Edit};
use ihn_core::id::{ActorId, IdGen};
use ihn_core::op::{Background, PageProp};
use ihn_legacy::{Blob, Profile, Record, Unread, APP};
use ihn_native::store::import::Outcome;
use std::path::Path;
use std::time::Duration;

const OTHER: &str = "healthy";
const CONTENT: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"1\" height=\"1\"><rect width=\"1\" height=\"1\"/></svg>\n";
const KEY: &str = "5773e4fc1ba216be1edbc6a0d78bba2d92445ef700ebcb1f3c285df9e031194f";
const MIME: &str = "image/svg+xml";

fn hash() -> [u8; 32] {
    sv::unhex(KEY).unwrap().try_into().unwrap()
}

fn note() -> Doc {
    let mut doc = generate::document(2, 10);
    let mut author = Author::new(IdGen::new(ActorId(0xaaaa00), 0), 0);
    let mut edit = Edit::new(&doc, &mut author, 1_700_000_100_000);
    edit.page_set(
        doc.order()[1],
        PageProp::Background(Background::Custom { asset: hash() }),
    );
    doc.apply_owned(edit.commit());
    doc
}

#[derive(Clone, Copy)]
enum Input {
    Complete,
    MissingAtRead(bool),
    MissingAtCommit,
}

fn profile(path: &Path, state: Input) -> Profile {
    let mut p = Profile::default();
    let mut db = restart::database(APP, &note(), 0);
    let other = restart::database(APP, &generate::document(1, 2), 0);
    for (store, incoming) in db.stores.iter_mut().zip(other.stores) {
        assert_eq!(store.name, incoming.name);
        for mut r in incoming.records {
            match &mut r.key {
                Value::Arr(a) => a[0] = OTHER.into(),
                k => *k = OTHER.into(),
            }
            store.records.push(r);
        }
        if store.name == "assets" {
            if let Input::MissingAtRead(known) = state {
                p.unread.push(Unread {
                    origin: APP.into(),
                    database: DB_NAME.into(),
                    store: Some("assets".into()),
                    key: known.then(|| KEY.into()),
                });
                continue;
            }
            p.blobs.push(Blob {
                path: Some(if matches!(state, Input::MissingAtCommit) {
                    path.with_extension("unavailable")
                } else {
                    path.to_owned()
                }),
                size: CONTENT.len() as u64,
                mime: MIME.into(),
            });
            let blob = Value::Blob {
                obj: 0,
                mime: MIME.into(),
                size: CONTENT.len() as f64,
            };
            store.records.push(Record {
                key: KEY.into(),
                value: Value::obj([
                    ("blob", blob),
                    ("mime", MIME.into()),
                    ("size", Value::Num(CONTENT.len() as f64)),
                    ("refs", 1.0.into()),
                ]),
            });
        }
    }
    p.databases.push(db);
    p
}

fn read(root: &Path, complete: bool) -> DocRecord {
    let s = journal::open(root);
    let mut t = Tx::new();
    t.doc_get(OTHER);
    t.doc_get(generate::DOC);
    t.chunk_scan(generate::DOC);
    t.asset_get(&hash());
    let data = journal::submit(&s, journal::job(t, vec![]));
    let io = Io {
        req: 0,
        status: 0,
        obj: 0,
        data: &data.data,
    };
    let mut r = Reply::new(&io);
    let other = r.doc().expect("unrelated note was hidden");
    assert_eq!(r.doc().is_some(), complete);
    assert_eq!(!r.chunks().is_empty(), complete);
    let asset = r.value();
    if complete {
        assert!(matches!(asset.get("blob"), Value::Blob { .. }));
        assert_eq!(data.blobs.len(), 1);
        assert!(data.blobs[0].1.read().unwrap() == CONTENT);
    } else {
        assert!(asset.is_undef());
        assert!(data.blobs.is_empty());
    }
    assert!(r.reader().is_empty());
    other
}

fn retry(first: Input) {
    let src = Sandbox::new();
    let path = src.0.join("asset.svg");
    std::fs::write(&path, CONTENT).unwrap();
    let dir = Sandbox::new();
    let s = journal::open(&dir.0);
    assert!(matches!(
        s.import(profile(&path, first)).unwrap(),
        Outcome::Incomplete(..)
    ));
    assert!(s.import_pending());
    drop(s);
    let mut healthy = read(&dir.0, false);
    healthy.name = "edited natively".into();
    let s = journal::open(&dir.0);
    let mut t = Tx::new();
    t.strict = true;
    t.doc_put(OTHER, &healthy);
    journal::submit(&s, journal::job(t, vec![]));
    assert!(s.flush(Duration::from_secs(10)));
    drop(s);
    let s = journal::open(&dir.0);
    assert!(matches!(
        s.import(profile(&path, Input::Complete)).unwrap(),
        Outcome::Complete(_)
    ));
    assert!(!s.import_pending());
    drop(s);
    assert_eq!(read(&dir.0, true).name, healthy.name);
    assert_eq!(
        generate::fingerprint(&generate::read(&dir.0)),
        generate::fingerprint(&note())
    );
    assert_eq!(std::fs::read(path).unwrap(), CONTENT);
}

#[test]
fn known_asset() {
    retry(Input::MissingAtRead(true));
}
#[test]
fn unidentified_asset() {
    retry(Input::MissingAtRead(false));
}
#[test]
fn file_unavailable_at_commit() {
    retry(Input::MissingAtCommit);
}
