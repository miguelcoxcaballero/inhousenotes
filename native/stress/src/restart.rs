//! Interrupt a real multi-transaction upgrade. Parent and child use separate processes.
use crate::evidence::Sandbox;
use crate::generate::{self, ACCOUNT, DOC, TITLE};
use crate::{journal, kill};
use ihn_app::abi::Io;
use ihn_app::store::{DocRecord, Reply, Tx, Value, DB_NAME, DB_VERSION, STORES};
use ihn_core::codec::Writer;
use ihn_core::doc::{Author, Doc, Tx as Edit};
use ihn_core::id::{ActorId, IdGen};
use ihn_core::op::{Body, Color, Tool};
use ihn_core::snapshot;
use ihn_legacy::{Database, KeyPath, Profile, Record, Store, APP, SHELL};
use ihn_native::store::{import::Outcome, Shared};
use rusqlite::{Connection, OpenFlags};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const COUNT: usize = 6_000;

fn edit(actor: u64) -> Doc {
    let mut doc = generate::document(3, 15);
    let mut author = Author::new(IdGen::new(ActorId(actor << 8), 0), 0);
    let page = doc.order()[1];
    let mut t = Edit::new(&doc, &mut author, 1_700_000_100_000 + actor);
    t.add_stroke(
        page,
        Body::Stroke {
            tool: Tool::Pen,
            color: Color::parse("#112233"),
            width: 1.75,
            xy: vec![10., 40., 15., actor as f64, 60., 80.],
            p: None,
        },
    );
    doc.apply_owned(t.commit());
    doc
}

pub(super) fn database(origin: &str, doc: &Doc, rows: usize) -> Database {
    let mut vv = Writer::default();
    doc.vv.encode(&mut vv);
    let meta = DocRecord {
        account: ACCOUNT.into(),
        name: TITLE.into(),
        vv: vv.buf,
        ..Default::default()
    };
    let stores = STORES
        .iter()
        .map(|name| {
            let records = match *name {
                "kv" => (0..rows)
                    .map(|i| Record {
                        key: Value::Arr(vec![ACCOUNT.into(), format!("key-{i:08}").into()]),
                        value: Value::from(format!("original-{i}")),
                    })
                    .collect(),
                "docs" => vec![Record {
                    key: DOC.into(),
                    value: meta.to_value(),
                }],
                "chunks" => {
                    let mut chunks = vec![snapshot::encode_header(doc)];
                    chunks.extend(
                        doc.chunk_pages()
                            .into_iter()
                            .map(|p| snapshot::encode_chunk(doc, p)),
                    );
                    chunks
                        .into_iter()
                        .enumerate()
                        .map(|(i, bytes)| Record {
                            key: Value::Arr(vec![DOC.into(), Value::Num(i as f64)]),
                            value: Value::Bytes(bytes),
                        })
                        .collect()
                }
                _ => vec![],
            };
            Store {
                name: (*name).into(),
                key_path: KeyPath::None,
                auto_increment: false,
                next_key: 1,
                records,
            }
        })
        .collect();
    Database {
        origin: origin.into(),
        name: DB_NAME.into(),
        version: DB_VERSION.into(),
        last_sequence: 100,
        stores,
    }
}

fn source() -> Profile {
    // The second origin and the new native install each edited the same base independently.
    Profile {
        databases: vec![
            database(SHELL, &edit(12), 0),
            database(APP, &edit(13), COUNT),
        ],
        ..Profile::default()
    }
}

fn settings(dir: &Path) -> BTreeMap<String, String> {
    let s = journal::open(dir);
    let mut t = Tx::new();
    t.kv_scan(ACCOUNT);
    let reply = journal::submit(&s, journal::job(t, vec![]));
    let io = Io {
        req: 0,
        status: 0,
        obj: 0,
        data: &reply.data,
    };
    let mut r = Reply::new(&io);
    let rows = r.rows();
    assert!(r.reader().is_empty());
    rows.into_iter()
        .map(|(k, v)| {
            (
                k.items()[1].as_str().unwrap().to_string(),
                v.as_str().unwrap().to_string(),
            )
        })
        .collect()
}

fn interrupt(dir: &Path) {
    // No command or path from the environment. The child creates a new store under a private cwd.
    let mut child = Command::new(std::env::current_exe().unwrap())
        .current_dir(dir)
        .env("IHN_STRESS_IMPORT_CHILD", "yes")
        .args(["--exact", "restart::resume_after_sigkill", "--nocapture"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    loop {
        let mut line = String::new();
        assert_ne!(
            stdout.read_line(&mut line).unwrap(),
            0,
            "upgrade child exited"
        );
        if line.contains("IMPORT READY") {
            break;
        }
    }
    let file = dir.join("child/files/ihn/store.db");
    let shm = File::open(file.with_extension("db-shm")).unwrap();
    let db = Connection::open_with_flags(file, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    child.stdin.take().unwrap().write_all(b"!").unwrap();
    let until = Instant::now() + Duration::from_secs(30);
    let mut progress = false;
    while Instant::now() < until {
        if !progress {
            progress = db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM meta WHERE k LIKE 'imported:%')",
                    [],
                    |r| r.get::<_, bool>(0),
                )
                .unwrap();
        } else if kill::owns_lock(&shm, child.id() as i32) {
            break;
        }
        if child.try_wait().unwrap().is_some() {
            panic!("missed the interruption window");
        }
        std::thread::yield_now();
    }
    child.kill().unwrap();
    assert_eq!(child.wait().unwrap().signal(), Some(libc::SIGKILL));
    assert!(progress && Instant::now() < until);
}

#[test]
fn resume_after_sigkill() {
    if std::env::var("IHN_STRESS_IMPORT_CHILD").as_deref() == Ok("yes") {
        std::fs::create_dir("child").unwrap();
        let store = Shared::open(Path::new("child/files"), Path::new("child/cache")).unwrap();
        let profile = source();
        println!("IMPORT READY");
        std::io::stdout().flush().unwrap();
        let mut start = [0];
        std::io::stdin().read_exact(&mut start).unwrap();
        assert_eq!(start, [b'!']);
        store.import(profile).unwrap();
        return;
    }
    let sandbox = Sandbox::new();
    interrupt(&sandbox.0);
    let root = sandbox.0.join("child");
    let first = settings(&root);
    assert!(
        (2..COUNT).contains(&first.len()),
        "expected a partial import"
    );
    let mut keys = first.keys();
    let updated = keys.next().unwrap();
    let deleted = keys.next().unwrap();
    let mut mine = edit(11);
    generate::seed(&root, &mine);
    {
        let s = journal::open(&root);
        assert!(s.import_pending());
        let mut t = Tx::new();
        t.strict = true;
        t.kv_put(ACCOUNT, updated, &"newer".into());
        t.kv_del(ACCOUNT, deleted);
        journal::submit(&s, journal::job(t, vec![]));
        assert!(s.flush(Duration::from_secs(5)));
    }
    {
        let store = journal::open(&root);
        assert!(matches!(
            store.import(source()).unwrap(),
            Outcome::Complete(_)
        ));
        assert_eq!(store.import(source()).unwrap(), Outcome::Already);
    }
    let after = settings(&root);
    assert_eq!(after.len(), COUNT - 1);
    for i in 0..COUNT {
        let k = format!("key-{i:08}");
        if k == *deleted {
            assert!(!after.contains_key(&k));
        } else if k == *updated {
            assert_eq!(after[&k], "newer");
        } else {
            assert_eq!(after[&k], format!("original-{i}"));
        }
    }
    mine.merge(&edit(12));
    mine.merge(&edit(13));
    let actual = generate::read(&root);
    assert_eq!(actual.items.len(), 18);
    assert_eq!(generate::fingerprint(&actual), generate::fingerprint(&mine));
}

// The app stores the page chunk count in the docs row. Dropping just one
// record can leave an intact header that advertises operations now missing.
#[derive(Clone, Copy)]
enum PageState {
    Whole,
    Missing,
    Unread,
    Truncated,
}

fn merge_partial(state: PageState) {
    let dst = Sandbox::new();
    let mine = edit(11);
    let theirs = edit(12);
    generate::seed(&dst.0, &mine);
    let mut incoming = database(APP, &theirs, 0);
    let mut p = Profile::default();
    let page = theirs.order()[1];
    let expected = theirs.chunk_pages().len();
    for store in &mut incoming.stores {
        if store.name == "docs" {
            let r = &mut store.records[0];
            let mut item = DocRecord::from_value(&r.value);
            item.chunks = Some(expected as u32);
            item.flags.created = true;
            r.value = item.to_value();
        } else if store.name == "chunks" {
            let pos = store
                .records
                .iter()
                .enumerate()
                .skip(1)
                .find_map(|(i, r)| {
                    let b = r.value.as_bytes()?;
                    (b.get(1..17)? == page.0.to_le_bytes()).then_some(i)
                })
                .unwrap();
            assert_eq!(store.records.len(), expected + 1);
            match state {
                PageState::Whole => (),
                PageState::Missing => {
                    store.records.remove(pos);
                }
                PageState::Truncated => store.records[pos].value = Value::Bytes(vec![1]),
                PageState::Unread => {
                    let r = store.records.remove(pos);
                    p.unread.push(ihn_legacy::Unread {
                        origin: APP.into(),
                        database: DB_NAME.into(),
                        store: Some("chunks".into()),
                        key: Some(r.key),
                    });
                }
            }
        }
    }
    p.databases.push(incoming);
    let result = {
        let s = journal::open(&dst.0);
        s.import(p).unwrap()
    };
    let actual = generate::read(&dst.0);
    assert!(actual.vv.covers(&mine.vv));
    let mut union = mine.clone();
    union.merge(&theirs);
    if matches!(state, PageState::Whole) {
        assert!(matches!(result, Outcome::Complete(_)));
        assert_eq!(
            generate::fingerprint(&actual),
            generate::fingerprint(&union)
        );
    } else {
        // A quarantined copy is acceptable. A claim that these operations
        // are already present prevents peers from sending the lost stroke.
        assert!(!actual.vv.covers(&theirs.vv) || generate::fingerprint(&actual)==generate::fingerprint(&union),
            "merged revision claims all operations but contains {} of {} strokes, outcome {result:?}",
            actual.items.len(),union.items.len());
        assert_eq!(
            generate::fingerprint(&actual),
            generate::fingerprint(&mine),
            "a known partial side must be held separately"
        );
    }
}
#[test]
fn merge_whole() {
    merge_partial(PageState::Whole);
}
#[test]
fn merge_flagged_missing_page() {
    merge_partial(PageState::Unread);
}
#[test]
fn merge_truncated_page() {
    merge_partial(PageState::Truncated);
}
#[test]
fn merge_missing_page_with_known_count() {
    merge_partial(PageState::Missing);
}

// A Drive id identifies a shared file. It does not identify which
// account authorized a still-local edit or may flush that queue.
fn origin_owner(other: &str, repair: bool) {
    let dst = Sandbox::new();
    let first = edit(11);
    let second = edit(12);
    let make = || {
        let mut databases = vec![database(APP, &first, 0), database(SHELL, &second, 0)];
        for (db, account) in databases.iter_mut().zip([ACCOUNT, other]) {
            let docs = db.stores.iter_mut().find(|s| s.name == "docs").unwrap();
            let row = &mut docs.records[0];
            let mut r = DocRecord::from_value(&row.value);
            r.account = account.into();
            r.flags.created = true;
            r.flags.relay_pending = true;
            r.flags.export_pending = true;
            row.value = r.to_value();
        }
        Profile {
            databases,
            ..Profile::default()
        }
    };
    if repair {
        let mut partial = make();
        let db = &mut partial.databases[1];
        let store = db.stores.iter_mut().find(|s| s.name == "chunks").unwrap();
        let missing = store.records.pop().unwrap();
        partial.unread.push(ihn_legacy::Unread {
            origin: SHELL.into(),
            database: DB_NAME.into(),
            store: Some("chunks".into()),
            key: Some(missing.key),
        });
        let store = journal::open(&dst.0);
        let stage = store.import(partial).unwrap();
        assert!(matches!(stage, Outcome::Incomplete(..)));
        assert!(store.flush(Duration::from_secs(5)));
        drop(store);
        assert_eq!(
            generate::fingerprint(&generate::read(&dst.0)),
            generate::fingerprint(&first)
        );
    }
    let stage = {
        let db = journal::open(&dst.0);
        let report = db.import(make()).unwrap();
        assert!(db.flush(Duration::from_secs(5)));
        report
    };
    let (record, current) = generate::read_with_record(&dst.0, DOC);
    let mut union = first.clone();
    union.merge(&second);
    let joined = generate::fingerprint(&current) == generate::fingerprint(&union);
    let active = record.flags.export_pending || record.flags.relay_pending;
    eprintln!(
        "complete={} two_edits={} pending_pdf={} pending_ink={} first_account={} retry={}",
        matches!(stage, Outcome::Complete(_)),
        joined,
        record.flags.export_pending,
        record.flags.relay_pending,
        record.account == ACCOUNT,
        repair
    );
    if other == ACCOUNT {
        assert!(matches!(stage, Outcome::Complete(_)));
        assert!(joined && record.flags.export_pending && record.flags.relay_pending);
        assert_eq!(record.account, ACCOUNT);
    } else {
        assert!(
            !(joined && active),
            "queued another account's unsent operation"
        );
        // Holding this file for recovery is preferable to silently discarding
        // either local copy. Keep the first revision intact during that hold.
        if matches!(stage, Outcome::Incomplete(..)) {
            assert_eq!(record.account, ACCOUNT);
            assert_eq!(
                generate::fingerprint(&current),
                generate::fingerprint(&first)
            );
        } else {
            // The owner's copy waits beside this one, under the key that doc::session
            // looks for when that account opens the file.
            assert_eq!(record.account, ACCOUNT);
            assert_eq!(
                generate::fingerprint(&current),
                generate::fingerprint(&first)
            );
            let key = ihn_app::store::Tx::parked_key(DOC, other);
            let (waiting, copy) = generate::read_with_record(&dst.0, &key);
            assert!(waiting.account == other && waiting.upload_pending());
            assert_eq!(
                generate::fingerprint(&copy),
                generate::fingerprint(&second),
                "a completed import discarded a local edit"
            );
        }
    }
}

#[test]
fn same_owner_joins_replicas() {
    origin_owner(ACCOUNT, false);
    origin_owner(ACCOUNT, true);
}

#[test]
#[ignore = "A4 regression: shared file id, independent account queues"]
fn different_owner_keeps_queues_separate() {
    origin_owner("peer@example.test", false);
}

#[test]
#[ignore = "A4 regression: a retry cannot queue an edit under a different owner"]
fn different_owner_after_retry() {
    origin_owner("peer@example.test", true);
}
