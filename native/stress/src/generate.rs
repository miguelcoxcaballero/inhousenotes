//! Deterministic, editable dense documents, using real CRDT operations, snapshots and store ABI.
use crate::evidence::Sandbox;
use crate::journal::{job, open, submit};
use ihn_app::abi::Io;
use ihn_app::store::{DocRecord, Reply, Tx};
use ihn_core::codec::Writer;
use ihn_core::doc::{Author, Doc, Tx as Edit};
use ihn_core::id::{fnv1a128, ActorId, IdGen};
use ihn_core::op::{Background, Body, Color, Template, Tool};
use ihn_core::snapshot::{self, Loader};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

pub const ACCOUNT: &str = "offline@example.test";
pub const DOC: &str = "native-stress-test";
pub const TITLE: &str = "Synthetic notes.pdf";
const ACTOR: u64 = 0x24_1200;

/// Rows of short curved strokes, 24 points each, with alternating widths and inks.
fn ink(i: usize, page: usize) -> Body {
    let x = 25. + (i % 20) as f64 * 37.;
    let y = 28. + ((i / 20) % 40) as f64 * 26.;
    let phase = (i.wrapping_mul(17) + page * 7) as f64;
    let xy = (0..24)
        .flat_map(|k| {
            let u = k as f64;
            [x + u * 1.25, y + 5. * (phase + u * 0.49).sin() + 0.12 * u]
        })
        .collect();
    Body::Stroke {
        tool: Tool::Pen,
        color: Color::Hex([0x222222, 0x2437aa, 0xb72014, 0x176449][i % 4]),
        width: [1.5, 2., 2.5][i % 3],
        xy,
        p: None,
    }
}

pub fn document(pages: usize, strokes: usize) -> Doc {
    assert!((1..=300).contains(&pages) && strokes <= pages * 800);
    let mut doc = Doc::default();
    let mut a = Author::new(IdGen::new(ActorId(ACTOR), 0), 0);
    for p in 0..pages {
        let after = doc.order().last().copied();
        let mut t = Edit::new(&doc, &mut a, 1_700_000_000_000 + p as u64);
        if p == 0 {
            t.set_name(TITLE);
        }
        let id = t.page_new(after, Template::Default, (794, 1123), Background::Template);
        for i in 0..strokes / pages + usize::from(p < strokes % pages) {
            t.add_stroke(id, ink(i, p));
        }
        doc.apply_owned(t.commit());
    }
    assert_eq!(doc.order().len(), pages);
    assert_eq!(doc.items.len(), strokes);
    doc
}

pub fn fingerprint(doc: &Doc) -> String {
    format!("{:032x}", fnv1a128(&snapshot::encode(doc).0))
}

pub fn seed(dir: &Path, doc: &Doc) {
    let s = open(dir);
    s.ls.set("drive-hint-email", ACCOUNT).unwrap();
    s.ls.set(
        "drive-profile-v1",
        r#"{"email":"offline@example.test","name":"Stress test"}"#,
    )
    .unwrap();
    s.ls.set("drive-remember-v1", "1").unwrap();
    s.ls_changed();
    let mut vv = Writer::default();
    doc.vv.encode(&mut vv);
    let d = DocRecord {
        account: ACCOUNT.into(),
        name: TITLE.into(),
        vv: vv.buf,
        seq: [(ACTOR, doc.order().len() as u32)].into(),
        ..Default::default()
    };
    let mut t = Tx::new();
    t.strict = true;
    t.doc_put(DOC, &d);
    t.chunk_put(DOC, 0, &snapshot::encode_header(doc));
    for (i, p) in doc.chunk_pages().into_iter().enumerate() {
        t.chunk_put(DOC, (i + 1) as u32, &snapshot::encode_chunk(doc, p));
    }
    submit(&s, job(t, vec![]));
    assert!(s.flush(Duration::from_secs(30)));
}

pub fn read(dir: &Path) -> Doc {
    let (meta, doc) = read_with_record(dir, DOC);
    assert_eq!(meta.account, ACCOUNT);
    doc
}

/// The copy of `account`, which waits under a key of its own while another account uses the file.
pub fn read_owned(dir: &Path, id: &str, account: &str) -> (DocRecord, Doc) {
    let parked = Tx::parked_key(id, account);
    let mut t = Tx::new();
    t.doc_get(&parked);
    let data = submit(&open(dir), job(t, vec![]));
    let io = Io {
        req: 0,
        status: 0,
        obj: 0,
        data: &data.data,
    };
    let waits = Reply::new(&io).doc().is_some();
    read_with_record(dir, if waits { &parked } else { id })
}

pub fn read_with_record(dir: &Path, id: &str) -> (DocRecord, Doc) {
    let s = open(dir);
    let mut t = Tx::new();
    t.doc_get(id);
    t.chunk_scan(id);
    t.ops_scan(id);
    let data = submit(&s, job(t, vec![]));
    let io = Io {
        req: 0,
        status: 0,
        obj: 0,
        data: &data.data,
    };
    let mut r = Reply::new(&io);
    let record = r.doc().unwrap();
    let mut loader = Loader::default();
    for (id, chunk) in r.chunks() {
        if id == 0 {
            loader.header(chunk).unwrap();
        } else {
            loader.chunk(chunk).unwrap();
        }
    }
    let mut doc = loader.finish();
    for (_, _, bytes) in r.ops() {
        doc.apply_owned(snapshot::decode_batch(bytes).unwrap());
    }
    assert!(r.reader().is_empty());
    (record, doc)
}

const ROOT: &str = "generated";
pub fn child(pages: usize, strokes: usize) {
    let dir = Path::new(ROOT);
    std::fs::create_dir(dir).unwrap();
    let doc = document(pages, strokes);
    let expected = fingerprint(&doc);
    seed(dir, &doc);
    drop(doc);
    assert_eq!(fingerprint(&read(dir)), expected);
    println!("{expected}");
}

pub struct Fixture {
    _sandbox: Sandbox,
    pub root: PathBuf,
    pub expected: String,
    pub pages: usize,
    pub strokes: usize,
}

impl Fixture {
    /// Keep generator allocations and caches out of the editor process's PSS.
    pub fn new(pages: usize, strokes: usize) -> Self {
        let dir = Sandbox::new();
        let child = Command::new(std::env::current_exe().unwrap())
            .current_dir(&dir.0)
            .args(["__seed", &pages.to_string(), &strokes.to_string()])
            .output()
            .unwrap();
        assert!(
            child.status.success(),
            "{}",
            String::from_utf8_lossy(&child.stderr)
        );
        let expected = String::from_utf8(child.stdout).unwrap().trim().to_owned();
        assert_eq!(expected.len(), 32);
        Self {
            root: dir.0.join(ROOT),
            _sandbox: dir,
            expected,
            pages,
            strokes,
        }
    }
}
#[test]
fn round_trip() {
    let dir = Sandbox::new();
    let d = document(3, 101);
    seed(&dir.0, &d);
    assert_eq!(fingerprint(&d), fingerprint(&read(&dir.0)));
}
