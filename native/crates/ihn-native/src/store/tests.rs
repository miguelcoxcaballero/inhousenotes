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
