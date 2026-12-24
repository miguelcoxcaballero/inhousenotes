//! The durable store of one data directory, shared by every engine of the process (foreground, headless).
//!
//! * **Writer thread**: every write, open, upgrade and deletion, one at a time in the order they were issued.
//! * **Reader thread**: read-only transactions that no earlier unfinished write overlaps; the others take their place in
//!   the writer's queue. A write waits for the earlier reads it overlaps, so transactions see exactly what IndexedDB
//!   would show them.
//! * localStorage is a map in memory with a write-behind journal of its own (`ls.rs`), Web Locks live in `locks.rs`.
//!
//! Completions run on these threads: they only queue a message for their engine (`inbox.rs`).

pub mod db;
pub mod import;
pub mod key;
pub mod locks;
pub mod ls;
pub mod salvage;
pub mod value;

#[cfg(test)]
pub mod testing;
#[cfg(test)]
mod tests;

use crate::blob::{Blob, BlobFile, Temp};
pub use db::{Db, Fail, Reply, Res};
use ihn_app::store::sv::Value;
use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

/// How long localStorage changes may wait for company before they are written.
const LS_DELAY: Duration = Duration::from_millis(100);
/// Quiet time before the write-ahead log is folded back.
const IDLE: Duration = Duration::from_millis(1500);
/// How long a start waits for the previous process to let go of the directory.
const PROCESS_WAIT: Duration = Duration::from_secs(5);

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> { m.lock().unwrap_or_else(|e| e.into_inner()) }

/// Blobs of the store that are files: `<dir>/blobs/<id>`.
pub struct Blobs {
    /// Counts the changes of the tables, for both connections.
    pub(super) schema: AtomicU64,
    dir: PathBuf,
    live: Mutex<HashMap<i64, Weak<BlobFile>>>,
}

impl Blobs {
    pub fn open(dir: PathBuf) -> io::Result<Arc<Blobs>> {
        std::fs::create_dir_all(&dir)?;
        Ok(Arc::new(Blobs { schema: AtomicU64::new(0), dir, live: Mutex::default() }))
    }
    pub fn path(&self, id: i64) -> PathBuf { self.dir.join(format!("{id:x}")) }
    /// The shared handle of a stored file.
    pub fn file(&self, id: i64) -> Arc<BlobFile> {
        let mut live = lock(&self.live);
        if let Some(f) = live.get(&id).and_then(Weak::upgrade) {
            return f;
        }
        if live.len() > 64 {
            live.retain(|_, f| f.strong_count() > 0);
        }
        let f = BlobFile::stored(self.path(id));
        live.insert(id, Arc::downgrade(&f));
        f
    }
    /// Writes the file of a new blob and waits until it is on the disk.
    fn write(&self, id: i64, blob: &Blob) -> io::Result<()> {
        let path = self.path(id);
        let _ = std::fs::remove_file(&path);
        if let Some(whole) = blob.whole_file().filter(|f| f.is_temp()) {
            // A download is already a file of its own that nobody changes: a second name is enough where the system
            // allows it (Android's policy may not). Files of others (the previous app's) are always copied.
            if std::fs::hard_link(&whole.path, &path).is_ok() {
                return File::open(&path)?.sync_all();
            }
        }
        let mut f = File::create(&path)?;
        blob.copy_to(&mut f)?;
        f.flush()?;
        if f.metadata()?.len() != blob.len() {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        f.sync_all()
    }
    fn sync_dir(&self) -> io::Result<()> { File::open(&self.dir)?.sync_all() }
    /// Deletes files nothing refers to any more, at once or when their last user in memory goes away.
    fn dropped(&self, ids: &[i64]) {
        let mut live = lock(&self.live);
        for id in ids {
            match live.remove(id).and_then(|f| f.upgrade()) {
                Some(f) => f.reap(),
                None => drop(std::fs::remove_file(self.path(*id))),
            }
        }
    }
    /// Every file: its id (none: not a name of the store) and its path.
    fn list(&self) -> io::Result<Vec<(Option<i64>, PathBuf)>> {
        std::fs::read_dir(&self.dir)?.map(|e| e.map(|e| (e.file_name().to_str().and_then(|n| i64::from_str_radix(n, 16).ok()), e.path()))).collect()
    }
    /// Clears away files no record refers to: those of transactions a crash cut off. `keep`: records were lost here
    /// once, and the files may be all that is left of them; they go to `blobs.orphans` instead.
    fn collect(&self, known: &std::collections::HashSet<i64>, keep: bool) -> io::Result<()> {
        let orphans = self.dir.with_file_name("blobs.orphans");
        for (id, path) in self.list()? {
            if id.is_some_and(|id| known.contains(&id)) {
                continue;
            }
            if !keep {
                let _ = std::fs::remove_file(path);
                continue;
            }
            std::fs::create_dir_all(&orphans)?;
            // The id is free for another file after this.
            let name = format!("{}-{}", path.file_name().unwrap_or_default().to_string_lossy(), crate::clock::wall_ms() as u64);
            std::fs::rename(&path, orphans.join(name))?;
        }
        Ok(())
    }
}

type Done<T> = Box<dyn FnOnce(T) + Send>;

/// One transaction as recorded by the app, blobs resolved.
pub struct TxJob {
    pub write: bool,
    /// Wait for the disk before completing.
    pub durable: bool,
    pub ops: Vec<u8>,
    pub n: u32,
    pub blobs: Vec<Blob>,
}

enum Work {
    Tx(String, Arc<Vec<String>>, TxJob, Done<Res<Reply>>),
    Call(Box<dyn FnOnce(&mut Db) + Send>),
}

struct Job {
    seq: u64,
    /// Bloom filter of the object stores it touches: an unneeded overlap only costs parallelism.
    scope: u64,
    work: Work,
}

#[derive(Default)]
struct Sched {
    seq: u64,
    writer: VecDeque<Job>,
    reader: VecDeque<Job>,
    /// `(seq, scope)` of what runs now.
    writing: Option<(u64, u64)>,
    reading: Option<(u64, u64)>,
    stop: bool,
}

/// An open connection: `(engine, handle)` → database.
struct Conn {
    name: String,
    stores: Arc<Vec<String>>,
}

/// What the worker threads share with the engines.
pub struct Core {
    pub blobs: Arc<Blobs>,
    pub ls: ls::Ls,
    sched: Mutex<Sched>,
    wake_writer: Condvar,
    wake_reader: Condvar,
    conns: Arc<Mutex<HashMap<(u64, u32), Conn>>>,
}

/// The open store. The last engine to drop it waits until everything issued is written.
pub struct Shared {
    pub dir: PathBuf,
    pub temp: Arc<Temp>,
    pub locks: locks::Locks,
    pub channels: crate::inbox::Channels,
    /// The database was damaged and this is what could be read of it.
    pub salvaged: Option<salvage::Report>,
    core: Arc<Core>,
    threads: Mutex<Vec<std::thread::JoinHandle<()>>>,
}

impl std::ops::Deref for Shared {
    type Target = Core;
    fn deref(&self) -> &Core { &self.core }
}

static OPEN: Mutex<Vec<(PathBuf, Weak<Shared>)>> = Mutex::new(Vec::new());

fn scope_of(database: &str, store: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (database, store).hash(&mut h);
    1 << (h.finish() & 63)
}

fn hold_process(dir: &Path) -> io::Result<File> {
    use std::os::fd::AsRawFd;
    let file = File::options().create(true).truncate(false).write(true).open(dir.join("process.lock"))?;
    let until = Instant::now() + PROCESS_WAIT;
    // SAFETY: flock on a descriptor this function owns.
    while unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        if Instant::now() > until {
            return Err(io::Error::new(io::ErrorKind::WouldBlock, "Another process uses the store"));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(file)
}

impl Shared {
    /// The store of `<files>/ihn` with temporary files in `<cache>/ihn`; engines of the same directory share it.
    pub fn open(files: &Path, cache: &Path) -> Result<Arc<Shared>, Fail> {
        let dir = files.join("ihn");
        std::fs::create_dir_all(&dir)?;
        let dir = dir.canonicalize()?;
        let mut open = lock(&OPEN);
        open.retain(|o| o.1.strong_count() > 0);
        if let Some(shared) = open.iter().find(|o| o.0 == dir).and_then(|o| o.1.upgrade()) {
            return Ok(shared);
        }
        let process = hold_process(&dir)?;
        let blobs = Blobs::open(dir.join("blobs"))?;
        let temp = Temp::open(cache.join("ihn"))?;
        let file = dir.join("store.db");
        let (mut db, mut salvaged) = salvage::open(&file, &blobs)?;
        let settings = match db.ls_all() {
            Err(e) if salvage::damaged(&e) && salvaged.is_none() => {
                drop(db);
                salvage::request(&file);
                (db, salvaged) = salvage::open(&file, &blobs)?;
                db.ls_all()?
            }
            other => other?,
        };
        db.report_damage();
        blobs.collect(&db.file_ids()?, salvage::happened(&file))?;
        db.checkpoint(true);
        let reader = Db::open(&file, blobs.clone(), true)?;
        let core = Arc::new(Core {
            ls: ls::Ls::new(settings, db.import_pending()?),
            blobs,
            sched: Mutex::default(),
            wake_writer: Condvar::new(),
            wake_reader: Condvar::new(),
            conns: Arc::default(),
        });
        let mut threads = Vec::new();
        let process = Arc::new(process);
        for (name, db, writer) in [("ihn-store-write", db, true), ("ihn-store-read", reader, false)] {
            let (core, process) = (core.clone(), process.clone());
            threads.push(std::thread::Builder::new().name(name.into()).spawn(move || {
                // The directory belongs to this process until both connections are closed.
                let _process = process;
                core.run(db, writer)
            })?);
        }
        let shared = Arc::new(Shared {
            dir: dir.clone(),
            temp: Arc::new(temp),
            locks: Default::default(),
            channels: Default::default(),
            salvaged,
            core,
            threads: Mutex::new(threads),
        });
        open.push((dir, Arc::downgrade(&shared)));
        Ok(shared)
    }

    /// Drops everything an engine holds.
    pub fn close_engine(&self, engine: u64) {
        lock(&self.conns).retain(|k, _| k.0 != engine);
        self.locks.close(engine);
        self.channels.close(engine);
    }
}

impl Core {
    fn push(&self, scope: u64, write: bool, work: Work) {
        let mut s = lock(&self.sched);
        s.seq += 1;
        let job = Job { seq: s.seq, scope, work };
        let blocked = write || s.writing.is_some_and(|w| w.1 & scope != 0) || s.writer.iter().any(|w| w.scope & scope != 0);
        if blocked {
            s.writer.push_back(job);
            self.wake_writer.notify_all();
        } else {
            s.reader.push_back(job);
            self.wake_reader.notify_all();
        }
    }

    /// Runs `work` on the writer after everything issued before it.
    pub fn call(&self, work: impl FnOnce(&mut Db) + Send + 'static) { self.push(u64::MAX, true, Work::Call(Box::new(work))) }
    /// Runs a read of anything.
    fn call_read(&self, work: impl FnOnce(&mut Db) + Send + 'static) { self.push(u64::MAX, false, Work::Call(Box::new(work))) }

    /// Waits until everything issued before (localStorage included) is on the disk.
    pub fn flush(&self, limit: Duration) -> bool {
        let (tx, rx) = std::sync::mpsc::channel();
        self.call(move |_| tx.send(()).unwrap_or(()));
        rx.recv_timeout(limit).is_ok()
    }

    /// What the threads do, for the log.
    pub fn describe(&self) -> String {
        let s = lock(&self.sched);
        format!("writing {:?}, reading {:?}, waiting {} + {}", s.writing, s.reading, s.writer.len(), s.reader.len())
    }

    // ---- connections (`host/idb.js`, 0x20..0x25) ----

    /// `OPEN`. Every connection gives way to an upgrade or a deletion (`onversionchange` closes it), so an open is
    /// never blocked.
    pub fn open_db(&self, engine: u64, id: u32, name: &str, version: u32, stores: Vec<String>, done: Done<Res<()>>) {
        let (name, conns) = (name.to_string(), self.conns.clone());
        self.call(move |db| {
            let result = db.open_database(&name, version, &stores);
            if let Ok(upgraded) = &result {
                let mut conns = lock(&conns);
                if *upgraded {
                    conns.retain(|_, c| c.name != name);
                }
                conns.insert((engine, id), Conn { name, stores: Arc::new(stores) });
            }
            done(result.map(drop));
        });
    }
    pub fn close_db(&self, engine: u64, id: u32) { lock(&self.conns).remove(&(engine, id)); }

    pub fn delete_db(&self, name: &str, done: Done<Res<()>>) {
        let (name, conns) = (name.to_string(), self.conns.clone());
        self.call(move |db| {
            let result = db.delete_database(&name);
            lock(&conns).retain(|_, c| c.name != name);
            done(result);
        });
    }

    /// `TX`.
    pub fn transact(&self, engine: u64, id: u32, tx: TxJob, done: Done<Res<Reply>>) {
        let conn = lock(&self.conns).get(&(engine, id)).map(|c| (c.name.clone(), c.stores.clone()));
        let Some((name, stores)) = conn else { return done(Err(Fail::closed())) };
        let scope = value::ops_stores(&tx.ops, tx.n).iter().filter_map(|i| stores.get(*i as usize)).fold(0, |m, s| m | scope_of(&name, s));
        self.push(scope, tx.write, Work::Tx(name, stores, tx, done));
    }

    pub fn v5_info(&self, name: &str, fields: &str, done: Done<Res<Option<Value>>>) {
        let (name, fields) = (name.to_string(), fields.to_string());
        self.call_read(move |db| done(db.info(&name, &fields)));
    }
    pub fn v5_read(&self, name: &str, store: &str, after: Value, limit: u32, max_bytes: f64, done: Done<Res<Option<Reply>>>) {
        let (name, store) = (name.to_string(), store.to_string());
        self.call_read(move |db| done(db.page(&name, &store, &after, limit, max_bytes)));
    }

    /// A localStorage change waits in memory: the writer picks it up with the next work or after [`LS_DELAY`].
    pub fn ls_changed(&self) {
        let _s = lock(&self.sched);
        self.wake_writer.notify_all();
    }
}

impl Shared {
    /// [`Core::import`].
    pub fn import(&self, profile: import::Profile) -> Res<import::Outcome> { self.core.import(profile) }
}

impl Drop for Shared {
    fn drop(&mut self) {
        lock(&self.sched).stop = true;
        self.wake_writer.notify_all();
        self.wake_reader.notify_all();
        for t in lock(&self.threads).drain(..) {
            // The last reference can go away inside a completion, on one of these threads.
            if t.thread().id() != std::thread::current().id() {
                let _ = t.join();
            }
        }
    }
}

// ---- worker threads ----

enum Next {
    Job(Work),
    Idle,
    Stop,
}

impl Core {
    fn run(&self, mut db: Db, writer: bool) {
        let mut idle = false;
        loop {
            let next = if writer { self.next_write(idle) } else { self.next_read() };
            idle = matches!(next, Next::Idle);
            // Changes made before a transaction was issued are on the disk before it completes.
            if writer {
                let changes = self.ls.take();
                if !changes.is_empty() {
                    if db.ls_write(&changes).is_err() {
                        self.ls.failed(changes);
                    }
                }
            }
            match next {
                Next::Job(work) => run_job(&mut db, work),
                Next::Idle => db.checkpoint(true),
                Next::Stop => return,
            }
            db.report_damage();
            let mut s = lock(&self.sched);
            if writer {
                s.writing = None;
                drop(s);
                db.checkpoint(false);
            } else {
                s.reading = None;
                drop(s);
                self.wake_writer.notify_all();
            }
        }
    }

    /// `quiet`: the idle work was done and nothing happened since.
    fn next_write(&self, quiet: bool) -> Next {
        let mut s = lock(&self.sched);
        loop {
            if let Some(job) = s.writer.front() {
                let clash = |seq: u64, scope: u64| seq < job.seq && scope & job.scope != 0;
                if !s.reading.is_some_and(|r| clash(r.0, r.1)) && !s.reader.iter().any(|r| clash(r.seq, r.scope)) {
                    let job = s.writer.pop_front().expect("peeked");
                    s.writing = Some((job.seq, job.scope));
                    return Next::Job(job.work);
                }
                s = self.wake_writer.wait(s).unwrap_or_else(|e| e.into_inner());
                continue;
            }
            if s.stop {
                return Next::Stop;
            }
            // Asleep without a deadline unless something is pending: localStorage changes, or the log to fold back
            // after the last work.
            let (wait, idle) = if self.ls.dirty() { (LS_DELAY, false) } else { (IDLE, true) };
            if quiet && idle {
                s = self.wake_writer.wait(s).unwrap_or_else(|e| e.into_inner());
                continue;
            }
            let (guard, timeout) = self.wake_writer.wait_timeout(s, wait).unwrap_or_else(|e| e.into_inner());
            s = guard;
            if timeout.timed_out() && s.writer.is_empty() {
                if idle {
                    return Next::Idle;
                }
                return Next::Job(Work::Call(Box::new(|_| {})));
            }
        }
    }

    fn next_read(&self) -> Next {
        let mut s = lock(&self.sched);
        loop {
            if let Some(job) = s.reader.pop_front() {
                s.reading = Some((job.seq, job.scope));
                return Next::Job(job.work);
            }
            if s.stop {
                return Next::Stop;
            }
            s = self.wake_reader.wait(s).unwrap_or_else(|e| e.into_inner());
        }
    }
}

fn run_job(db: &mut Db, work: Work) {
    match work {
        Work::Call(f) => f(db),
        Work::Tx(name, stores, tx, done) => done(db.transact(&name, &stores, tx.write, tx.durable, &tx.ops, tx.n, &tx.blobs)),
    }
}
