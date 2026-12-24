//! Drive the real store through the application's Tx encoder and the asynchronous Shared API.
use ihn_app::store::{Tx, DB_NAME, DB_VERSION, STORES};
use ihn_native::blob::Blob;
use ihn_native::store::{db, value, Reply, Shared, TxJob};
use std::path::Path;
use std::sync::{mpsc, Arc};
use std::time::Duration;

const LIMIT: Duration = Duration::from_secs(30);

pub fn open(dir: &Path) -> Arc<Shared> {
    let s = Shared::open(&dir.join("files"), &dir.join("cache")).unwrap();
    let (tx, rx) = mpsc::channel();
    s.open_db(
        1,
        1,
        DB_NAME,
        DB_VERSION,
        STORES.map(String::from).to_vec(),
        Box::new(move |r| tx.send(r).unwrap()),
    );
    rx.recv_timeout(LIMIT).unwrap().unwrap();
    s
}

pub fn job(t: Tx, blobs: Vec<Blob>) -> TxJob {
    let p = crate::encoder::encode(t);
    let mut ops = p[13..].to_vec();
    let n = u32::from_le_bytes(p[9..13].try_into().unwrap());
    let mut slots = Vec::new();
    value::walk_ops(&ops, n, &mut |o| slots.push(o)).unwrap();
    for o in slots {
        let obj = u32::from_le_bytes(ops[o..o + 4].try_into().unwrap());
        assert!((1..=blobs.len()).contains(&(obj as usize)));
        ops[o..o + 4].copy_from_slice(&(db::NEW + obj - 1).to_le_bytes());
    }
    let job = TxJob {
        write: p[8] & 1 != 0,
        durable: p[8] & 2 != 0,
        ops,
        n,
        blobs,
    };
    assert!(!job.write || job.durable);
    job
}

pub fn submit(s: &Shared, job: TxJob) -> Reply {
    let (tx, rx) = mpsc::channel();
    s.transact(1, 1, job, Box::new(move |r| tx.send(r).unwrap()));
    rx.recv_timeout(LIMIT).unwrap().unwrap()
}
