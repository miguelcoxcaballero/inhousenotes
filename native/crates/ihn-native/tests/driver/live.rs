//! Several windows on one store, as the engines of the app have it, and the channel between them.

use super::*;
use ihn_native::inbox::{Inbox, Msg};
use ihn_native::store::Shared;

/// Turns all of them until `done`.
#[track_caller]
pub fn together(list: &mut [&mut Phone], what: &str, mut done: impl FnMut(&mut [&mut Phone]) -> bool) {
    let end = Instant::now() + Duration::from_secs(40);
    while !done(list) {
        if Instant::now() > end {
            let states: Vec<String> = list.iter_mut().map(|p| ["doc.session", "collab", "editor.pen"].map(|m| p.e.test(&format!("{m}.state"), "[]")).join("\n")).collect();
            panic!("timeout: {what}\n{}", states.join("\n---\n"));
        }
        for p in list.iter_mut() {
            p.turn();
        }
    }
}
pub fn all_run(list: &mut [&mut Phone], ms: u64) {
    let end = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < end {
        list.iter_mut().for_each(|p| p.turn());
    }
}

/// Somebody who only listens on the channel of a document, and can say what he likes (rust/crates/ihn-sync wire.rs).
pub struct Wire {
    shared: Arc<Shared>,
    inbox: Arc<Inbox>,
    name: String,
    engine: u64,
}
pub const BATCH: u8 = 3;
pub const SNAPSHOT: u8 = 8;
pub const INK_BEGIN: u8 = 0x10;
pub const INK_POINTS: u8 = 0x11;
pub const INK_END: u8 = 0x12;
pub const PRESENCE: u8 = 0x18;

impl Wire {
    pub fn new(dir: &Dir, account: &str, doc: &str) -> Wire {
        static N: AtomicU32 = AtomicU32::new(0);
        let shared = Shared::open(&dir.0.join("files"), &dir.0.join("cache")).unwrap_or_else(|_| panic!("the store opens"));
        let engine = (1 << 40) + N.fetch_add(1, Ordering::Relaxed) as u64;
        let inbox = Inbox::new(engine, Arc::new(Shim(Arc::new(Device::default()))));
        shared.channels.join(&inbox);
        let name = format!("ihn6:{:016x}:{doc}", ihn_core::id::fnv1a64(account.as_bytes()));
        shared.channels.open_channel(engine, &name);
        Wire { shared, inbox, name, engine }
    }
    pub fn say(&self, frame: &[u8]) { self.shared.channels.send(self.engine, &self.name, frame) }
    /// The frames since the last call.
    pub fn heard(&self) -> Vec<Vec<u8>> {
        let mut out = vec![];
        while let Some(m) = self.inbox.pop() {
            if let Msg::Message { data, .. } = m {
                let n = u32::from_le_bytes(data[1..5].try_into().unwrap()) as usize;
                out.push(data[5 + n..].to_vec());
            }
        }
        out
    }
}
impl Drop for Wire {
    fn drop(&mut self) { self.shared.close_engine(self.engine) }
}

/// Something happens to the records of the app between two starts: `f` gets each `(key, value)` of a store of the
/// app's database and says what is there afterwards. Gives how many records changed.
pub fn records(dir: &Dir, store: &'static str, mut f: impl FnMut(&Value0, Vec<u8>) -> Option<Vec<u8>> + Send + 'static) -> usize {
    let shared = Shared::open(&dir.0.join("files"), &dir.0.join("cache")).unwrap_or_else(|_| panic!("the store opens"));
    let (tx, rx) = std::sync::mpsc::channel();
    shared.call(move |db| {
        let t: i64 = db.conn.query_row("SELECT s.id FROM stores s JOIN dbs d ON d.id = s.db WHERE d.name = ?1 AND s.name = ?2", [ihn_app::store::DB_NAME, store], |r| r.get(0)).unwrap();
        let rows: Vec<(Vec<u8>, Vec<u8>)> = {
            let mut q = db.conn.prepare(&format!("SELECT k, v FROM s{t}")).unwrap();
            let rows = q.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
            rows.map(|r| r.unwrap()).collect()
        };
        let mut changed = 0;
        for (k, v) in rows {
            let after = f(&ihn_native::store::key::decode(&k).unwrap(), v.clone());
            if after.as_ref() == Some(&v) {
                continue;
            }
            changed += 1;
            match after {
                Some(v) => db.conn.execute(&format!("UPDATE s{t} SET v = ?2 WHERE k = ?1"), (k, v)).unwrap(),
                None => db.conn.execute(&format!("DELETE FROM s{t} WHERE k = ?1"), [k]).unwrap(),
            };
        }
        tx.send(changed).unwrap();
    });
    rx.recv().unwrap()
}
pub use ihn_app::store::sv::Value as Value0;
