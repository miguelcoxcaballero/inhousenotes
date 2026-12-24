use super::testing::encode;
use super::*;
use ihn_app::store::status;
use ihn_app::store::sv::R;
use ihn_app::store::{Key, Put, Range, Store, Tx, STORES};
use std::sync::mpsc;

pub struct Dir(pub PathBuf);
impl Dir {
    pub fn new(name: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("ihn-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Dir(d)
    }
    pub fn open(&self) -> Arc<Shared> { Shared::open(&self.0.join("files"), &self.0.join("cache")).unwrap() }
}
impl Drop for Dir {
    fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
}

fn stores() -> Vec<String> { STORES.map(String::from).to_vec() }

fn open(s: &Arc<Shared>, engine: u64, id: u32, name: &str, version: u32) -> Res<()> {
    let (tx, rx) = mpsc::channel();
    s.open_db(engine, id, name, version, stores(), Box::new(move |r| tx.send(r).unwrap()));
    rx.recv().unwrap()
}

fn job(t: Tx, blobs: &[Blob]) -> TxJob {
    let p = encode(t);
    let mut ops = p[13..].to_vec();
    let n = u32::from_le_bytes(p[9..13].try_into().unwrap());
    let mut at = Vec::new();
    value::walk_ops(&ops, n, &mut |o| at.push(o)).unwrap();
    // Handle k of the test is blobs[k - 1].
    for o in at {
        let k = u32::from_le_bytes(ops[o..o + 4].try_into().unwrap());
        ops[o..o + 4].copy_from_slice(&(db::NEW + k - 1).to_le_bytes());
    }
    TxJob { write: p[8] & 1 != 0, durable: p[8] & 2 != 0, ops, n, blobs: blobs.to_vec() }
}

fn run(s: &Shared, engine: u64, id: u32, t: Tx, blobs: &[Blob]) -> Res<(Vec<Value>, Vec<Blob>)> {
    let (tx, rx) = mpsc::channel();
    let job = job(t, blobs);
    let n = job.n;
    s.transact(engine, id, job, Box::new(move |r| tx.send(r).unwrap()));
    rx.recv().unwrap().map(|reply| {
        let mut r = R::new(&reply.data);
        let values = (0..n).map(|_| r.value().unwrap()).collect();
        assert!(r.is_empty());
        (values, reply.blobs.into_iter().map(|b| b.1).collect())
    })
}

fn get(s: &Shared, store: Store, key: &str) -> Value {
    let mut t = Tx::new();
    t.get(store, Key::Str(key));
    run(s, 1, 1, t, &[]).unwrap().0.remove(0)
}

#[test]
fn versions_connections_and_deletion() {
    let d = Dir::new("versions");
    let s = d.open();
    assert_eq!(open(&s, 1, 1, "a", 2), Ok(()));
    assert_eq!(open(&s, 2, 1, "a", 1).unwrap_err().0, status::ERROR);
    assert_eq!(open(&s, 2, 1, "a", 2), Ok(()));
    let mut t = Tx::new();
    t.put(Store::Kv, Put::Replace, Key::Str("k"), &1.0.into());
    run(&s, 2, 1, t, &[]).unwrap();
    // An upgrade closes the other connections, a deletion all of them.
    assert_eq!(open(&s, 3, 9, "a", 3), Ok(()));
    let mut t = Tx::new();
    t.get(Store::Kv, Key::Str("k"));
    assert_eq!(run(&s, 1, 1, t, &[]).unwrap_err().0, status::CLOSED);
    let (tx, rx) = mpsc::channel();
    s.delete_db("a", Box::new(move |r| tx.send(r).unwrap()));
    assert_eq!(rx.recv().unwrap(), Ok(()));
    assert_eq!(open(&s, 1, 1, "a", 1), Ok(()));
    assert_eq!(get(&s, Store::Kv, "k"), Value::Undef);
}

#[test]
fn a_transaction_is_all_or_nothing_and_survives_a_restart() {
    let d = Dir::new("atomic");
    let big: Vec<u8> = (0..300_000u32).map(|i| (i * 7) as u8).collect();
    {
        let s = d.open();
        open(&s, 1, 1, "a", 1).unwrap();
        let mut t = Tx::new();
        t.put(Store::Docs, Put::Replace, Key::Str("d"), &Value::obj([("n", 1.0.into())]));
        t.put(Store::Assets, Put::Replace, Key::Str("small"), &Value::Blob { obj: 1, size: 3.0, mime: "a/b".into() });
        t.put(Store::Assets, Put::Replace, Key::Str("big"), &Value::Blob { obj: 2, size: big.len() as f64, mime: "a/c".into() });
        run(&s, 1, 1, t, &[Blob::mem(vec![1, 2, 3], "a/b"), Blob::mem(big.clone(), "a/c")]).unwrap();
        // The second operation fails: the first and the new file go too.
        let mut t = Tx::new();
        t.put(Store::Docs, Put::Replace, Key::Str("e"), &1.0.into());
        t.put(Store::Assets, Put::Replace, Key::Str("more"), &Value::Blob { obj: 1, size: big.len() as f64, mime: String::new() });
        t.put(Store::Docs, Put::Add, Key::Str("d"), &2.0.into());
        assert_eq!(run(&s, 1, 1, t, &[Blob::mem(big.clone(), "")]).unwrap_err().0, status::CONSTRAINT);
        assert_eq!(get(&s, Store::Docs, "e"), Value::Undef);
        assert_eq!(std::fs::read_dir(d.0.join("files/ihn/blobs")).unwrap().count(), 1);
        s.ls.set("k", "v");
        s.ls_changed();
    }
    std::fs::write(d.0.join("files/ihn/blobs/77"), b"left behind").unwrap();
    let s = d.open();
    assert_eq!(s.ls.get("k").as_deref(), Some("v"));
    open(&s, 1, 1, "a", 1).unwrap();
    let mut t = Tx::new();
    t.scan(Store::Assets, Range::All, 0, false);
    let (values, blobs) = run(&s, 1, 1, t, &[]).unwrap();
    assert_eq!(values[0].items().len(), 4);
    assert_eq!((blobs[0].read().unwrap(), blobs[0].mime.as_str()), (big.clone(), "a/c"));
    assert_eq!(blobs[1].read().unwrap(), [1, 2, 3]);
    assert_eq!(std::fs::read_dir(d.0.join("files/ihn/blobs")).unwrap().count(), 1);
    // A blob read from the store can be stored again, and outlives its record while someone holds it.
    let mut t = Tx::new();
    t.put(Store::Assets, Put::Replace, Key::Str("copy"), &Value::Blob { obj: 1, size: big.len() as f64, mime: "a/c".into() });
    t.del(Store::Assets, Range::Only(Key::Str("big")));
    run(&s, 1, 1, t, &blobs[..1]).unwrap();
    assert_eq!(blobs[0].read().unwrap(), big);
    drop(blobs);
    // The writer lets go of the job, and with it of the blob, before it takes the next one.
    let (tx, rx) = mpsc::channel();
    s.call(move |_| tx.send(()).unwrap());
    rx.recv().unwrap();
    assert_eq!(std::fs::read_dir(d.0.join("files/ihn/blobs")).unwrap().count(), 1);
    let mut t = Tx::new();
    t.del(Store::Assets, Range::All);
    run(&s, 1, 1, t, &[]).unwrap();
    assert_eq!(std::fs::read_dir(d.0.join("files/ihn/blobs")).unwrap().count(), 0);
}

#[test]
fn reads_see_the_writes_issued_before_them_and_not_the_later_ones() {
    let d = Dir::new("order");
    let s = d.open();
    open(&s, 1, 1, "a", 1).unwrap();
    let (tx, rx) = mpsc::channel();
    for i in 0..400u32 {
        let mut t = Tx::new();
        t.put(Store::Kv, Put::Replace, Key::Str("k"), &(i as f64).into());
        s.transact(1, 1, job(t, &[]), Box::new(|r| drop(r.unwrap())));
        let mut t = Tx::new();
        t.get(Store::Kv, Key::Str("k"));
        let tx = tx.clone();
        s.transact(1, 1, job(t, &[]), Box::new(move |r| tx.send((i, Value::decode(&r.unwrap().data).unwrap())).unwrap()));
        // This read overlaps no write and may run at any time.
        let mut t = Tx::new();
        t.count(Store::Ops, Range::All);
        s.transact(1, 1, job(t, &[]), Box::new(|r| drop(r.unwrap())));
    }
    drop(tx);
    for _ in 0..400 {
        let (i, v) = rx.recv().unwrap();
        assert_eq!(v, Value::Num(i as f64));
    }
    assert!(s.flush(Duration::from_secs(5)));
}

#[test]
fn a_damaged_file_keeps_the_readable_records() {
    let d = Dir::new("salvage");
    {
        let s = d.open();
        open(&s, 1, 1, "a", 1).unwrap();
        for i in 0..200 {
            let mut t = Tx::new();
            t.put(Store::Docs, Put::Replace, Key::Str(&format!("d{i:04}")), &Value::Bytes(vec![i as u8; 3000]));
            run(&s, 1, 1, t, &[]).unwrap();
        }
        s.call(|db| db.checkpoint_now());
    }
    let file = d.0.join("files/ihn/store.db");
    let mut bytes = std::fs::read(&file).unwrap();
    let n = bytes.len();
    // A bad stretch in the middle.
    bytes[n / 2..n / 2 + 8192].fill(0x5a);
    std::fs::write(&file, &bytes).unwrap();
    std::fs::write(d.0.join("files/ihn/store.db.damaged"), b"").unwrap();
    let s = d.open();
    open(&s, 1, 1, "a", 1).unwrap();
    let mut t = Tx::new();
    t.count(Store::Docs, Range::All);
    let left = run(&s, 1, 1, t, &[]).unwrap().0[0].as_f64().unwrap();
    assert!((190.0..200.0).contains(&left), "{left} of 200 records left");
    drop(s);
    // A file that is no database at all still opens.
    std::fs::write(&file, vec![7u8; 9000]).unwrap();
    let s = d.open();
    assert_eq!(open(&s, 1, 1, "a", 1), Ok(()));
}

/// A store with five files of 200 kB each; returns their content.
fn with_files(d: &Dir) -> Vec<Vec<u8>> {
    let files: Vec<Vec<u8>> = (0..5u32).map(|n| (0..200_000u32).map(|i| (i * 7 + n) as u8).collect()).collect();
    let s = d.open();
    open(&s, 1, 1, "a", 1).unwrap();
    for (i, f) in files.iter().enumerate() {
        let mut t = Tx::new();
        t.put(Store::Assets, Put::Replace, Key::Str(&format!("f{i}")), &Value::Blob { obj: 1, size: f.len() as f64, mime: "image/png".into() });
        run(&s, 1, 1, t, &[Blob::mem(f.clone(), "image/png")]).unwrap();
    }
    s.call(|db| db.checkpoint_now());
    files
}

fn assets(d: &Dir) -> Vec<Vec<u8>> {
    let s = d.open();
    open(&s, 1, 1, "a", 1).unwrap();
    let mut t = Tx::new();
    t.scan(Store::Assets, Range::All, 0, false);
    run(&s, 1, 1, t, &[]).unwrap().1.iter().map(|b| b.read().unwrap_or_default()).collect()
}

/// Every file of blob content below the store, wherever it was put.
fn kept(d: &Dir) -> usize {
    ["blobs", "blobs.orphans"].iter().filter_map(|n| std::fs::read_dir(d.0.join("files/ihn").join(n)).ok()).map(Iterator::count).sum()
}

#[test]
fn a_destroyed_header_loses_no_file_and_no_record() {
    let d = Dir::new("header");
    let files = with_files(&d);
    let file = d.0.join("files/ihn/store.db");
    let mut bytes = std::fs::read(&file).unwrap();
    bytes[..100].fill(0);
    std::fs::write(&file, &bytes).unwrap();
    assert!(assets(&d) == files);
    assert_eq!(kept(&d), 5);
    assert!(assets(&d) == files);
}

#[test]
fn an_unreadable_database_keeps_every_file() {
    let d = Dir::new("gone");
    with_files(&d);
    let file = d.0.join("files/ihn/store.db");
    let n = std::fs::metadata(&file).unwrap().len() as usize;
    std::fs::write(&file, vec![0u8; n]).unwrap();
    for _ in 0..3 {
        assert_eq!(assets(&d).len(), 0);
        assert_eq!(kept(&d), 5);
    }
    // What is stored next takes no file of the lost records and shows up in none of them.
    let s = d.open();
    open(&s, 1, 1, "a", 1).unwrap();
    let mut t = Tx::new();
    t.put(Store::Assets, Put::Replace, Key::Str("new"), &Value::Blob { obj: 1, size: 100_000.0, mime: String::new() });
    run(&s, 1, 1, t, &[Blob::mem(vec![9; 100_000], "")]).unwrap();
    assert_eq!(kept(&d), 6);
}

#[test]
fn a_salvage_can_stop_after_any_step() {
    for step in 0..12 {
        let d = Dir::new(&format!("step{step}"));
        let files = with_files(&d);
        let file = d.0.join("files/ihn/store.db");
        let mut bytes = std::fs::read(&file).unwrap();
        bytes[..100].fill(0);
        std::fs::write(&file, &bytes).unwrap();
        let blobs = Blobs::open(d.0.join("files/ihn/blobs")).unwrap();
        let stopped = salvage::stop_after(step, || salvage::open(&file, &blobs).is_err());
        assert!(assets(&d) == files, "stopped after step {step}: {stopped}");
        assert_eq!(kept(&d), 5);
    }
}

/// What a version that renamed without a marker left behind when it was killed between the two renames.
#[test]
fn a_missing_database_is_resumed_from_the_one_set_aside() {
    let d = Dir::new("between");
    let files = with_files(&d);
    let dir = d.0.join("files/ihn");
    std::fs::copy(dir.join("store.db"), dir.join("store.db.new")).unwrap();
    std::fs::rename(dir.join("store.db"), dir.join("store.db.bad-1700000000000")).unwrap();
    assert!(assets(&d) == files);
    assert_eq!(kept(&d), 5);
}

#[test]
fn a_lost_blob_row_breaks_only_that_blob() {
    let d = Dir::new("row");
    let files = with_files(&d);
    {
        let s = d.open();
        s.call(|db| drop(db.conn.execute("DELETE FROM blobs WHERE id = 3", [])));
        s.flush(Duration::from_secs(5));
        open(&s, 1, 1, "a", 1).unwrap();
        let mut t = Tx::new();
        t.scan(Store::Assets, Range::All, 0, false);
        let blobs = run(&s, 1, 1, t, &[]).unwrap().1;
        assert_eq!(blobs.len(), 5);
        assert!(blobs[1].read().unwrap() == files[1]);
    }
    let again = assets(&d);
    assert!(again.len() == 5 && again[4] == files[4]);
}

#[test]
fn a_document_that_lost_a_page_does_not_claim_to_be_whole() {
    use ihn_app::store::schema::{DocRecord, LastExport, Relay};
    let d = Dir::new("claims");
    let name = ihn_app::store::DB_NAME;
    let row = |doc: usize, n: usize| vec![(1 + doc * 40 + n) as u8; 3000];
    let op = |doc: usize, n: usize| [vec![200 + doc as u8; 2999], vec![n as u8]].concat();
    {
        let s = d.open();
        open(&s, 1, 1, name, 1).unwrap();
        // Documents 0 and 1 are in Drive, 2 was made offline.
        for n in 0..40 {
            for doc in 0..3 {
                let id = format!("doc{doc}");
                let mut t = Tx::new();
                if n == 0 {
                    let mut r = DocRecord { account: "a".into(), ..Default::default() };
                    if doc < 2 {
                        r.exports.push(("head".into(), vec![1]));
                        r.last_export = Some(LastExport { head: "head".into(), ..Default::default() });
                        r.relay.file_id = "relay".into();
                        r.relay.applied.insert(7, (1, [1; 16]));
                    }
                    t.doc_put(&id, &r);
                    t.put(Store::Kv, Put::Replace, Key::Pair("a", "inst"), &"0000000000000100".into());
                }
                t.chunk_put(&id, n as u32, &row(doc, n));
                // The journal of edits the relay does not have yet.
                t.put(Store::Ops, Put::Replace, Key::Op(&id, 5, n as u32), &Value::Bytes(op(doc, n)));
                run(&s, 1, 1, t, &[]).unwrap();
            }
        }
        s.call(|db| db.checkpoint_now());
    }
    let file = d.0.join("files/ihn/store.db");
    let whole = std::fs::read(&file).unwrap();
    let damage = |rows: &[Vec<u8>]| {
        let mut bytes = whole.clone();
        for row in rows {
            let at = whole.windows(3000).position(|w| w == row).unwrap() / 4096 * 4096;
            bytes[at..at + 100].fill(0x5a);
        }
        // Connections that close at the same time leave their log; it is not the one of this file.
        for log in ["store.db-wal", "store.db-shm"] {
            let _ = std::fs::remove_file(d.0.join("files/ihn").join(log));
        }
        std::fs::write(&file, &bytes).unwrap();
        std::fs::write(d.0.join("files/ihn/store.db.damaged"), b"").unwrap();
        let s = d.open();
        open(&s, 1, 1, name, 1).unwrap();
        let left = |doc: &str| {
            let mut t = Tx::new();
            t.chunk_scan(doc);
            run(&s, 1, 1, t, &[]).unwrap().0[0].items().len() / 2
        };
        let mut t = Tx::new();
        t.get(Store::Kv, Key::Pair("a", "inst"));
        assert_eq!(run(&s, 1, 1, t, &[]).unwrap().0[0], Value::Undef, "ids start anew");
        let records = ["doc0", "doc1", "doc2"].map(|id| {
            let mut t = Tx::new();
            t.doc_get(id);
            let r = DocRecord::from_value(&run(&s, 1, 1, t, &[]).unwrap().0[0]);
            assert!(r.account == "a" && r.relay == Relay::default() && r.flags.relay_pending, "{id} {r:?} {:?}", s.salvaged);
            // What the app knows of the file in Drive: all or nothing.
            assert_eq!(r.exports.is_empty(), r.last_export.is_none());
            !r.exports.is_empty()
        });
        let mut t = Tx::new();
        t.ops_scan("doc1");
        let journal = run(&s, 1, 1, t, &[]).unwrap().0[0].items().len() / 2;
        (["doc0", "doc1", "doc2"].map(left), s.salvaged.clone().unwrap().reset, records, journal)
    };
    let (left, reset, knows, journal) = damage(&[row(1, 20)]);
    assert_eq!((knows, journal), ([true, false, false], 40), "the file in Drive is merged before one is written");
    assert_eq!((left[0], left[1], left[2]), (40, 0, 40), "{reset:?}");
    assert_eq!(reset, ["doc1"]);
    // Nothing in Drive could replace what is left of this one.
    let (left, reset, knows, _) = damage(&[row(2, 7)]);
    assert_eq!(knows, [true, true, false]);
    assert_eq!((left[0], left[1]), (40, 40), "{reset:?}");
    assert!((38..40).contains(&left[2]), "{left:?}");
    // Every page gone: no row is left that would lead to the record.
    let (left, reset, knows, journal) = damage(&(0..40).map(|n| row(1, n)).collect::<Vec<_>>());
    assert_eq!((left[1], &reset[..], knows, journal > 30), (0, &["doc1".to_string()][..], [true, false, false], true));
    // A lost edit may be in the file already; what is here is whole and stays.
    let (left, reset, knows, journal) = damage(&[op(1, 20)]);
    assert_eq!((left[1], &reset[..], knows), (40, &["doc1".to_string()][..], [true, false, false]));
    assert!((38..40).contains(&journal), "{journal}");
}

#[test]
fn a_database_made_anew_shows_nothing_of_the_one_that_took_its_tables() {
    let d = Dir::new("again");
    let s = d.open();
    let put = |engine, v: f64| {
        let mut t = Tx::new();
        t.put(Store::Kv, Put::Replace, Key::Str("k"), &v.into());
        run(&s, engine, 1, t, &[]).unwrap();
    };
    open(&s, 1, 1, "a", 1).unwrap();
    put(1, 1.0);
    assert_eq!(get(&s, Store::Kv, "k"), Value::Num(1.0));
    let (tx, rx) = mpsc::channel();
    s.delete_db("a", Box::new(move |r| tx.send(r).unwrap()));
    rx.recv().unwrap().unwrap();
    open(&s, 2, 1, "b", 1).unwrap();
    put(2, 2.0);
    open(&s, 1, 1, "a", 1).unwrap();
    assert_eq!(get(&s, Store::Kv, "k"), Value::Undef);
}

#[test]
fn damage_met_by_a_read_is_salvaged_at_the_next_start() {
    let d = Dir::new("read");
    with_files(&d);
    {
        let s = d.open();
        open(&s, 1, 1, "a", 1).unwrap();
        for i in 0..200u32 {
            let mut t = Tx::new();
            t.put(Store::Docs, Put::Replace, Key::Str(&format!("d{i:04}")), &Value::Bytes(vec![i as u8; 3000]));
            run(&s, 1, 1, t, &[]).unwrap();
        }
        s.call(|db| db.checkpoint_now());
    }
    let file = d.0.join("files/ihn/store.db");
    let mut bytes = std::fs::read(&file).unwrap();
    let at = bytes.windows(3000).position(|w| w == [77; 3000]).unwrap() / 4096 * 4096;
    bytes[at..at + 100].fill(0x5a);
    std::fs::write(&file, bytes).unwrap();
    {
        let s = d.open();
        open(&s, 1, 1, "a", 1).unwrap();
        let mut t = Tx::new();
        t.scan(Store::Docs, Range::All, 0, false);
        assert!(run(&s, 1, 1, t, &[]).is_err());
    }
    let s = d.open();
    assert!(s.salvaged.is_some());
    open(&s, 1, 1, "a", 1).unwrap();
    let mut t = Tx::new();
    t.scan(Store::Docs, Range::All, 0, false);
    assert!(run(&s, 1, 1, t, &[]).unwrap().0[0].items().len() >= 2 * 198);
}

/// Runs SQL on the database of a closed store.
fn sql(d: &Dir, sql: &str) { rusqlite::Connection::open(d.0.join("files/ihn/store.db")).unwrap().execute_batch(sql).unwrap() }

#[test]
fn a_damaged_setting_does_not_hide_the_others() {
    let d = Dir::new("setting");
    {
        let s = d.open();
        s.ls.set("good", "1").unwrap();
        s.ls_changed();
    }
    sql(&d, "INSERT INTO ls(k, v) VALUES ('bad', CAST(X'ff' AS TEXT)), (CAST(X'fe' AS TEXT), 'x'); INSERT INTO meta(k, v) VALUES ('m', CAST(X'41ff' AS TEXT))");
    // The first start goes on without it, the next one makes a new file. The old one keeps it.
    for salvaged in [false, true, false] {
        let s = d.open();
        assert_eq!((s.ls.get("good"), s.ls.get("bad"), s.salvaged.is_some()), (Some("1".into()), None, salvaged));
    }
    assert!(std::fs::read_dir(d.0.join("files/ihn")).unwrap().any(|f| f.unwrap().file_name().to_string_lossy().contains(".bad-")));
}

#[test]
fn a_database_that_lost_a_store_gets_it_back_when_it_is_opened() {
    use ihn_app::store::schema::DocRecord;
    let d = Dir::new("incomplete");
    let name = ihn_app::store::DB_NAME;
    let put = |s: &Shared| {
        let mut t = Tx::new();
        t.get(Store::Docs, Key::Str("d"));
        t.put(Store::Ops, Put::Replace, Key::Op("d", 5, 1), &Value::Bytes(vec![1]));
        run(s, 1, 1, t, &[]).unwrap().0[0].clone()
    };
    {
        let s = d.open();
        open(&s, 1, 1, name, 1).unwrap();
        let mut t = Tx::new();
        t.doc_put("d", &DocRecord { account: "a".into(), exports: vec![("head".into(), vec![1])], ..Default::default() });
        run(&s, 1, 1, t, &[]).unwrap();
        put(&s);
    }
    // Its table is still there, without a name.
    let lose = || sql(&d, "DELETE FROM stores WHERE name IN ('ops', 'kv')");
    lose();
    {
        let s = d.open();
        open(&s, 1, 1, name, 1).unwrap();
        assert_eq!(DocRecord::from_value(&put(&s)).account, "a");
    }
    lose();
    std::fs::write(d.0.join("files/ihn/store.db.damaged"), b"").unwrap();
    let s = d.open();
    assert_eq!(s.salvaged.as_ref().unwrap().reset, ["d"], "the journal is gone, so the head in Drive comes first");
    open(&s, 1, 1, name, 1).unwrap();
    assert!(DocRecord::from_value(&put(&s)).exports.is_empty());
}
