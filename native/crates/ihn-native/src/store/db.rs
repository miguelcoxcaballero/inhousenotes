//! One SQLite connection executing the transactions of `host/idb.js`: same operations, results, failure statuses and
//! atomicity (all operations of a transaction commit together or not at all). No threads here; see `store/mod.rs`.
//!
//! ```text
//! meta(k, v)                                   facts about this file (legacy import state, …)
//! ls(k, v)                                     localStorage
//! dbs(id, name, version)                       IndexedDB databases
//! stores(id, db, name, blobs)                  object stores; blobs = some record holds a Blob
//! s<id>(k, b, v)                               records: ordered key (`key.rs`), has blobs, structured value
//! blobs(id, refs, size, mime, name, modified, data)   data NULL = the file blobs/<id hex>
//! ```
//! In a stored value the handle of a `Blob` is its `blobs.id`; while a transaction runs, blobs that arrived with it
//! have [`NEW`] ids. A blob file is written and synced before the commit that makes it reachable, and deleted after
//! the commit that drops its last reference; files a crash left behind are removed at the next open.

use super::value::{get_path, is_object, number, project, same, set_path, walk_blobs};
use super::{key, Blobs};
use crate::blob::{Blob, BlobFile};
use ihn_app::store::status;
use ihn_app::store::sv::{Value, R, W};
use rusqlite::{ffi, params, Connection, ErrorCode, OptionalExtension};
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::Arc;

/// Blobs up to this size live in the database, larger ones in a file of their own.
const INLINE: u64 = 64 << 10;
/// Ids from here on number the blobs that came with the running transaction.
pub const NEW: u32 = 0xc000_0000;
/// Write-ahead log size at which it is folded back into the database, when idle and at the latest.
const WAL_IDLE: u64 = 2 << 20;
const WAL_MAX: u64 = 32 << 20;

/// Why a transaction failed: the status of `store::status` and a message.
#[derive(Debug, Clone, PartialEq)]
pub struct Fail(pub i32, pub String);

pub type Res<T> = Result<T, Fail>;

impl Fail {
    pub fn new(status: i32, message: impl Into<String>) -> Fail { Fail(status, message.into()) }
    pub(super) fn data() -> Fail { Fail::new(status::ERROR, "The parameter is not a valid key.") }
    fn wire() -> Fail { Fail::new(status::ERROR, "ihn: malformed store operation") }
    pub fn closed() -> Fail { Fail::new(status::CLOSED, "The database connection is closed") }
}

// An operation of this thread met a damaged page.
thread_local!(static DAMAGE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });

impl From<rusqlite::Error> for Fail {
    fn from(e: rusqlite::Error) -> Fail {
        if matches!(e.sqlite_error_code(), Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase)) {
            DAMAGE.set(true);
        }
        let code = match e.sqlite_error_code() {
            Some(ErrorCode::DiskFull) => status::QUOTA,
            _ => status::ERROR,
        };
        Fail::new(code, e.to_string())
    }
}

impl From<std::io::Error> for Fail {
    fn from(e: std::io::Error) -> Fail {
        let full = matches!(e.raw_os_error(), Some(libc::ENOSPC | libc::EDQUOT));
        Fail::new(if full { status::QUOTA } else { status::ERROR }, e.to_string())
    }
}

/// The results of a transaction: encoded values with blob handles still to be given out.
#[derive(Default, Debug)]
pub struct Reply {
    pub data: Vec<u8>,
    /// `(offset of the u32 handle in data, blob)`.
    pub blobs: Vec<(usize, Blob)>,
}

/// One object store of the running transaction.
#[derive(Clone, Copy, Debug)]
struct Table {
    id: i64,
    blobs: bool,
}

pub struct Db {
    pub conn: Connection,
    blobs: Arc<Blobs>,
    wal: std::path::PathBuf,
    /// `(database, store)` → its table; dropped whenever the schema changes.
    tables: HashMap<(String, String), Table>,
    /// `Blobs::schema` when `tables` was filled.
    seen: u64,
    full_sync: Option<bool>,
}

/// State of one write transaction.
pub(super) struct Work<'a> {
    /// Blobs that came with the transaction, by index.
    pub(super) incoming: &'a [Blob],
    /// Their stored ids once written.
    stored: HashMap<u32, i64>,
    /// Files written for this transaction (removed on rollback).
    created: Vec<i64>,
    /// Blobs whose last reference went away (files deleted after the commit).
    dropped: Vec<i64>,
}

enum Range {
    All,
    Only(Vec<u8>),
    /// Lower and upper bound: key, open.
    Bound(Option<(Vec<u8>, bool)>, Option<(Vec<u8>, bool)>),
}

impl Range {
    fn read(r: &mut R) -> Res<Range> {
        let k = |r: &mut R| -> Res<Vec<u8>> { key::encode(&r.value().ok_or_else(Fail::wire)?).ok_or_else(Fail::data) };
        let flag = |r: &mut R| r.0.u8().map(|f| f != 0).ok_or_else(Fail::wire);
        Ok(match r.0.u8().ok_or_else(Fail::wire)? {
            0 => Range::All,
            1 => Range::Only(k(r)?),
            2 => {
                let (lo, hi) = (k(r)?, k(r)?);
                let flags = r.0.u8().ok_or_else(Fail::wire)?;
                let open = (flags & 1 != 0, flags & 2 != 0);
                if lo > hi || (lo == hi && (open.0 || open.1)) {
                    return Err(Fail::new(status::ERROR, "The lower key is greater than the upper key."));
                }
                Range::Bound(Some((lo, open.0)), Some((hi, open.1)))
            }
            3 => {
                let lo = k(r)?;
                Range::Bound(Some((lo, flag(r)?)), None)
            }
            _ => {
                let hi = k(r)?;
                Range::Bound(None, Some((hi, flag(r)?)))
            }
        })
    }
    /// The WHERE clause over `k` and its parameters (always two, unused ones are NULL).
    fn sql(&self) -> (&'static str, [Option<&[u8]>; 2]) {
        match self {
            Range::All => ("?1 IS NULL AND ?2 IS NULL", [None, None]),
            Range::Only(k) => ("k = ?1 AND ?2 IS NULL", [Some(k), None]),
            Range::Bound(Some((lo, a)), Some((hi, b))) => (
                match (a, b) {
                    (false, false) => "k >= ?1 AND k <= ?2",
                    (true, false) => "k > ?1 AND k <= ?2",
                    (false, true) => "k >= ?1 AND k < ?2",
                    (true, true) => "k > ?1 AND k < ?2",
                },
                [Some(lo), Some(hi)],
            ),
            Range::Bound(Some((lo, open)), None) => (if *open { "k > ?1 AND ?2 IS NULL" } else { "k >= ?1 AND ?2 IS NULL" }, [Some(lo), None]),
            Range::Bound(None, Some((hi, open))) => (if *open { "k < ?1 AND ?2 IS NULL" } else { "k <= ?1 AND ?2 IS NULL" }, [Some(hi), None]),
            Range::Bound(None, None) => ("?1 IS NULL AND ?2 IS NULL", [None, None]),
        }
    }
}

fn read_path<'a>(r: &mut R<'a>) -> Res<Vec<&'a str>> {
    let n = r.0.u32().ok_or_else(Fail::wire)?;
    (0..n).map(|_| r.0.str().ok_or_else(Fail::wire)).collect()
}

fn read_paths<'a>(r: &mut R<'a>) -> Res<Vec<Vec<&'a str>>> {
    let n = r.0.u32().ok_or_else(Fail::wire)?;
    (0..n).map(|_| read_path(r)).collect()
}

pub(super) fn blob_ids(value: &[u8]) -> Vec<u32> {
    let mut at = Vec::new();
    walk_blobs(value, &mut |o| at.push(o));
    at.iter().map(|&o| u32::from_le_bytes([value[o], value[o + 1], value[o + 2], value[o + 3]])).collect()
}

impl Db {
    /// Opens (creating it unless `read_only`) the database file and checks that it is usable.
    pub fn open(path: &Path, blobs: Arc<Blobs>, read_only: bool) -> rusqlite::Result<Db> {
        use rusqlite::OpenFlags as F;
        let base = F::SQLITE_OPEN_NO_MUTEX;
        let conn = Connection::open_with_flags(path, if read_only { base | F::SQLITE_OPEN_READ_WRITE } else { base | F::SQLITE_OPEN_READ_WRITE | F::SQLITE_OPEN_CREATE })?;
        conn.busy_timeout(std::time::Duration::from_secs(10))?;
        conn.set_prepared_statement_cache_capacity(96);
        conn.pragma_update(None, "journal_mode", "WAL")?;
        // The log is folded back by `checkpoint` between transactions, never inside a commit someone waits for.
        conn.execute_batch("PRAGMA wal_autocheckpoint = 0; PRAGMA temp_store = MEMORY; PRAGMA cache_size = -4096; PRAGMA journal_size_limit = 4194304;")?;
        if read_only {
            conn.execute_batch("PRAGMA query_only = ON;")?;
        } else {
            conn.execute_batch(
                "PRAGMA synchronous = FULL;
                 BEGIN IMMEDIATE;
                 CREATE TABLE IF NOT EXISTS meta(k TEXT PRIMARY KEY, v) WITHOUT ROWID;
                 CREATE TABLE IF NOT EXISTS ls(k TEXT PRIMARY KEY, v TEXT NOT NULL) WITHOUT ROWID;
                 CREATE TABLE IF NOT EXISTS dbs(id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE, version INTEGER NOT NULL);
                 CREATE TABLE IF NOT EXISTS stores(id INTEGER PRIMARY KEY, db INTEGER NOT NULL, name TEXT NOT NULL, blobs INTEGER NOT NULL DEFAULT 0, UNIQUE(db, name));
                 CREATE TABLE IF NOT EXISTS blobs(id INTEGER PRIMARY KEY AUTOINCREMENT, refs INTEGER NOT NULL, size INTEGER NOT NULL, mime TEXT NOT NULL, name TEXT NOT NULL, modified REAL NOT NULL, data BLOB);
                 PRAGMA user_version = 1;
                 COMMIT;",
            )?;
        }
        // Reads the schema of every table, so that a damaged file fails here and not under the first transaction.
        conn.query_row("SELECT count(*) FROM stores JOIN dbs ON dbs.id = stores.db", [], |r| r.get::<_, i64>(0))?;
        let wal = path.with_file_name(format!("{}-wal", path.file_name().unwrap_or_default().to_string_lossy()));
        Ok(Db { conn, blobs, wal, tables: HashMap::new(), seen: 0, full_sync: None })
    }

    // ---- databases ----

    pub fn version(&self, name: &str) -> rusqlite::Result<Option<u32>> {
        self.conn.prepare_cached("SELECT version FROM dbs WHERE name = ?1")?.query_row([name], |r| r.get(0)).optional()
    }

    /// `indexedDB.open(name, version)` with the upgrade handler of `host/idb.js` (creates the missing stores).
    /// Returns whether the database was created or upgraded.
    pub fn open_database(&mut self, name: &str, version: u32, stores: &[String]) -> Res<bool> {
        match self.version(name)? {
            Some(v) if v == version => {
                // One that lost a store, or never had it, is completed.
                let there = self.stores(name)?;
                if stores.iter().any(|s| !there.contains(s)) {
                    let tx = self.conn.unchecked_transaction()?;
                    stores.iter().try_for_each(|s| self.create_store(name, s))?;
                    tx.commit()?;
                    self.new_schema();
                }
                return Ok(false);
            }
            Some(v) if v > version => {
                return Err(Fail::new(status::ERROR, format!("The requested version ({version}) is less than the existing version ({v}).")));
            }
            _ => {}
        }
        self.tables.clear();
        let tx = self.conn.unchecked_transaction()?;
        self.conn.execute("INSERT INTO dbs(name, version) VALUES (?1, ?2) ON CONFLICT(name) DO UPDATE SET version = excluded.version", params![name, version])?;
        for store in stores {
            self.create_store(name, store)?;
        }
        tx.commit()?;
        self.new_schema();
        Ok(true)
    }

    /// Creates an object store inside the current transaction unless it exists.
    pub fn create_store(&self, database: &str, store: &str) -> Res<()> {
        let db: i64 = self.conn.query_row("SELECT id FROM dbs WHERE name = ?1", [database], |r| r.get(0))?;
        // A table may be there without its store, after damage.
        let id: i64 = self.conn.query_row(
            "SELECT 1 + max((SELECT coalesce(max(id), 0) FROM stores), (SELECT coalesce(max(CAST(substr(name, 2) AS INTEGER)), 0) FROM sqlite_master WHERE type = 'table' AND name GLOB 's[0-9]*'))",
            [],
            |r| r.get(0),
        )?;
        if self.conn.execute("INSERT OR IGNORE INTO stores(id, db, name) VALUES (?1, ?2, ?3)", params![id, db, store])? == 1 {
            self.conn.execute_batch(&format!("CREATE TABLE s{id}(k BLOB PRIMARY KEY NOT NULL, b INTEGER NOT NULL, v BLOB NOT NULL)"))?;
        }
        Ok(())
    }

    /// `indexedDB.deleteDatabase(name)`; deleting a missing one succeeds.
    pub fn delete_database(&mut self, name: &str) -> Res<()> {
        self.tables.clear();
        let mut work = Work { incoming: &[], stored: HashMap::new(), created: Vec::new(), dropped: Vec::new() };
        let tx = self.conn.unchecked_transaction()?;
        let stores: Vec<(i64, bool)> = self
            .conn
            .prepare("SELECT s.id, s.blobs FROM stores s JOIN dbs d ON d.id = s.db WHERE d.name = ?1")?
            .query_map([name], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?;
        for (id, blobs) in stores {
            self.unlink_range(Table { id, blobs }, &Range::All, &mut work)?;
            self.conn.execute_batch(&format!("DROP TABLE s{id}"))?;
        }
        self.conn.execute("DELETE FROM stores WHERE db IN (SELECT id FROM dbs WHERE name = ?1)", [name])?;
        self.conn.execute("DELETE FROM dbs WHERE name = ?1", [name])?;
        tx.commit()?;
        self.new_schema();
        self.blobs.dropped(&work.dropped);
        Ok(())
    }

    /// The other connection must look up its tables again.
    fn new_schema(&mut self) {
        self.tables.clear();
        self.seen = self.blobs.schema.fetch_add(1, Ordering::AcqRel) + 1;
    }

    fn table(&mut self, database: &str, store: &str) -> Res<Table> {
        let schema = self.blobs.schema.load(Ordering::Acquire);
        if schema != self.seen {
            self.tables.clear();
            self.seen = schema;
        }
        let k = (database.to_string(), store.to_string());
        if let Some(t) = self.tables.get(&k) {
            return Ok(*t);
        }
        let t = self
            .conn
            .prepare_cached("SELECT s.id, s.blobs FROM stores s JOIN dbs d ON d.id = s.db WHERE d.name = ?1 AND s.name = ?2")?
            .query_row([database, store], |r| Ok(Table { id: r.get(0)?, blobs: r.get(1)? }))
            .optional()?
            .ok_or_else(|| Fail::new(status::ERROR, format!("One of the specified object stores was not found: {store}")))?;
        self.tables.insert(k, t);
        Ok(t)
    }

    // ---- transactions ----

    /// Runs the operations of one `store::fx::TX` (the `n × operation` part, handles replaced by [`NEW`] ids).
    pub fn transact(&mut self, database: &str, stores: &[String], write: bool, durable: bool, ops: &[u8], n: u32, incoming: &[Blob]) -> Res<Reply> {
        if !write {
            // One snapshot for all reads.
            self.conn.execute_batch("BEGIN")?;
            let mut work = Work { incoming: &[], stored: HashMap::new(), created: Vec::new(), dropped: Vec::new() };
            let result = self.run(database, stores, ops, n, &mut work, false);
            let end = self.conn.execute_batch("COMMIT");
            let reply = result?;
            end?;
            return Ok(reply);
        }
        if self.full_sync != Some(durable) {
            self.conn.execute_batch(if durable { "PRAGMA synchronous = FULL" } else { "PRAGMA synchronous = NORMAL" })?;
            self.full_sync = Some(durable);
        }
        self.conn.execute_batch("BEGIN IMMEDIATE")?;
        let mut work = Work { incoming, stored: HashMap::new(), created: Vec::new(), dropped: Vec::new() };
        let result = self.run(database, stores, ops, n, &mut work, true).and_then(|reply| {
            if !work.created.is_empty() {
                self.blobs.sync_dir()?;
            }
            self.conn.execute_batch("COMMIT")?;
            Ok(reply)
        });
        match result {
            Ok(reply) => {
                self.blobs.dropped(&work.dropped);
                Ok(reply)
            }
            Err(e) => {
                self.rollback(&work.created);
                Err(e)
            }
        }
    }

    fn rollback(&mut self, created: &[i64]) {
        if !self.conn.is_autocommit() {
            let _ = self.conn.execute_batch("ROLLBACK");
        }
        // A `stores.blobs` flag set by this transaction is gone with it.
        self.tables.clear();
        self.blobs.dropped(created);
    }

    fn run(&mut self, database: &str, stores: &[String], ops: &[u8], n: u32, work: &mut Work, write: bool) -> Res<Reply> {
        let mut out = Reply::default();
        let mut r = R::new(ops);
        for _ in 0..n {
            let (op, store) = (r.0.u8().ok_or_else(Fail::wire)?, r.0.u8().ok_or_else(Fail::wire)? as usize);
            let t = self.table(database, stores.get(store).ok_or_else(Fail::wire)?)?;
            if !write && !matches!(op, 1 | 4 | 5) {
                return Err(Fail::new(status::ERROR, "The transaction is read-only."));
            }
            match op {
                1 => {
                    let k = self.key(&mut r)?;
                    match self.get(t, &k)? {
                        Some((_, v)) => self.emit(&mut out, &v)?,
                        None => W(&mut out.data).undef(),
                    }
                }
                2 => self.op_put(database, &stores[store], t, &mut r, work, &mut out)?,
                3 => {
                    let range = Range::read(&mut r)?;
                    self.delete(t, &range, work)?;
                    W(&mut out.data).undef();
                }
                4 => self.op_scan(t, &mut r, &mut out)?,
                5 => {
                    let range = Range::read(&mut r)?;
                    let (sql, p) = range.sql();
                    let n: i64 = self.conn.prepare_cached(&format!("SELECT count(*) FROM s{} WHERE {sql}", t.id))?.query_row(p, |r| r.get(0))?;
                    W(&mut out.data).num(n as f64);
                }
                6 => self.op_patch(database, &stores[store], t, &mut r, work, &mut out)?,
                7 => self.op_add(database, &stores[store], t, &mut r, work, &mut out)?,
                8 => self.op_delete_if(database, stores, t, &mut r, work, &mut out)?,
                _ => return Err(Fail::wire()),
            }
        }
        if !r.is_empty() {
            return Err(Fail::wire());
        }
        Ok(out)
    }

    fn key(&self, r: &mut R) -> Res<Vec<u8>> { key::encode(&r.value().ok_or_else(Fail::wire)?).ok_or_else(Fail::data) }

    /// `(has blobs, encoded value)`.
    fn get(&self, t: Table, k: &[u8]) -> Res<Option<(bool, Vec<u8>)>> {
        Ok(self.conn.prepare_cached(&format!("SELECT b, v FROM s{} WHERE k = ?1", t.id))?.query_row([k], |r| Ok((r.get(0)?, r.get(1)?))).optional()?)
    }

    pub(super) fn decode(v: &[u8]) -> Res<Value> { Value::decode(v).ok_or_else(|| Fail::new(status::ERROR, "A stored record cannot be read")) }

    /// Appends a stored value to the reply, resolving its blobs.
    fn emit(&self, out: &mut Reply, stored: &[u8]) -> Res<()> {
        let base = out.data.len();
        out.data.extend_from_slice(stored);
        self.resolve(out, base)
    }

    fn resolve(&self, out: &mut Reply, base: usize) -> Res<()> {
        let mut at = Vec::new();
        walk_blobs(&out.data[base..], &mut |o| at.push(base + o));
        for o in at {
            let id = u32::from_le_bytes([out.data[o], out.data[o + 1], out.data[o + 2], out.data[o + 3]]);
            out.blobs.push((o, self.load_blob(id as i64)?));
        }
        Ok(())
    }

    pub(super) fn load_blob(&self, id: i64) -> Res<Blob> {
        self.conn
            .prepare_cached("SELECT size, mime, name, modified, data FROM blobs WHERE id = ?1")?
            .query_row([id], |r| {
                let (size, mime, data): (i64, String, Option<Vec<u8>>) = (r.get(0)?, r.get(1)?, r.get(4)?);
                let mut blob = match data {
                    Some(bytes) => Blob::mem(bytes, &mime),
                    None => Blob::file(self.blobs.file(id), size as u64, &mime),
                };
                blob.name = r.get(2)?;
                blob.modified = r.get(3)?;
                Ok(blob)
            })
            .optional()?
            // As in IndexedDB: the record is there, and reading its blob fails.
            .map_or_else(|| Ok(Blob::file(BlobFile::stored(self.blobs.path(id).with_extension("lost")), 1, "")), Ok)
    }

    /// Writes a record: stores the blobs that are new, counts references, replaces what was there.
    fn put(&mut self, database: &str, store: &str, t: Table, k: &[u8], mut v: Vec<u8>, add: bool, work: &mut Work) -> Res<()> {
        let mut at = Vec::new();
        walk_blobs(&v, &mut |o| at.push(o)).filter(|n| *n == v.len()).ok_or_else(Fail::wire)?;
        let has = !at.is_empty();
        for o in at {
            let id = u32::from_le_bytes([v[o], v[o + 1], v[o + 2], v[o + 3]]);
            let stored = if id >= NEW { self.store_blob(id - NEW, work)? } else { id as i64 };
            self.conn.prepare_cached("UPDATE blobs SET refs = refs + 1 WHERE id = ?1")?.execute([stored])?;
            v[o..o + 4].copy_from_slice(&(stored as u32).to_le_bytes());
        }
        if has && !t.blobs {
            self.conn.execute("UPDATE stores SET blobs = 1 WHERE id = ?1", [t.id])?;
            self.tables.insert((database.to_string(), store.to_string()), Table { blobs: true, ..t });
        }
        if add {
            let done = self.conn.prepare_cached(&format!("INSERT INTO s{}(k, b, v) VALUES (?1, ?2, ?3)", t.id))?.execute(params![k, has, v]);
            return match done {
                Err(rusqlite::Error::SqliteFailure(e, _)) if e.extended_code == ffi::SQLITE_CONSTRAINT_PRIMARYKEY || e.extended_code == ffi::SQLITE_CONSTRAINT_UNIQUE => {
                    Err(Fail::new(status::CONSTRAINT, "Key already exists in the object store."))
                }
                other => Ok(other.map(drop)?),
            };
        }
        if t.blobs {
            if let Some((true, old)) = self.get(t, k)? {
                self.unref(&old, work)?;
            }
        }
        self.conn
            .prepare_cached(&format!("INSERT INTO s{}(k, b, v) VALUES (?1, ?2, ?3) ON CONFLICT(k) DO UPDATE SET b = excluded.b, v = excluded.v", t.id))?
            .execute(params![k, has, v])?;
        Ok(())
    }

    fn store_blob(&self, index: u32, work: &mut Work) -> Res<i64> {
        if let Some(id) = work.stored.get(&index) {
            return Ok(*id);
        }
        let blob = work.incoming.get(index as usize).ok_or_else(Fail::wire)?;
        let inline = if blob.len() <= INLINE { Some(blob.read()?) } else { None };
        self.conn
            .prepare_cached("INSERT INTO blobs(refs, size, mime, name, modified, data) VALUES (0, ?1, ?2, ?3, ?4, ?5)")?
            .execute(params![blob.len() as i64, blob.mime, blob.name, blob.modified, inline])?;
        let id = self.conn.last_insert_rowid();
        if id >= NEW as i64 {
            return Err(Fail::new(status::ERROR, "Too many stored files"));
        }
        if inline.is_none() {
            work.created.push(id);
            self.blobs.write(id, blob)?;
        }
        work.stored.insert(index, id);
        Ok(id)
    }

    /// Drops the references of a record that is going away.
    fn unref(&self, value: &[u8], work: &mut Work) -> Res<()> {
        for id in blob_ids(value) {
            let left: Option<(i64, bool)> = self
                .conn
                .prepare_cached("UPDATE blobs SET refs = refs - 1 WHERE id = ?1 RETURNING refs, data IS NULL")?
                .query_row([id], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()?;
            if let Some((refs, file)) = left.filter(|l| l.0 <= 0) {
                debug_assert_eq!(refs, 0);
                self.conn.prepare_cached("DELETE FROM blobs WHERE id = ?1")?.execute([id])?;
                if file {
                    work.dropped.push(id as i64);
                }
            }
        }
        Ok(())
    }

    fn unlink_range(&self, t: Table, range: &Range, work: &mut Work) -> Res<()> {
        if !t.blobs {
            return Ok(());
        }
        let (sql, p) = range.sql();
        let mut q = self.conn.prepare_cached(&format!("SELECT v FROM s{} WHERE {sql} AND b", t.id))?;
        let values: Vec<Vec<u8>> = q.query_map(p, |r| r.get(0))?.collect::<Result<_, _>>()?;
        values.iter().try_for_each(|v| self.unref(v, work))
    }

    fn delete(&self, t: Table, range: &Range, work: &mut Work) -> Res<()> {
        self.unlink_range(t, range, work)?;
        let (sql, p) = range.sql();
        self.conn.prepare_cached(&format!("DELETE FROM s{} WHERE {sql}", t.id))?.execute(p)?;
        Ok(())
    }

    fn op_put(&mut self, db: &str, store: &str, t: Table, r: &mut R, work: &mut Work, out: &mut Reply) -> Res<()> {
        let mode = r.0.u8().ok_or_else(Fail::wire)?;
        let k = self.key(r)?;
        let start = r.0.buf;
        r.skip().ok_or_else(Fail::wire)?;
        let v = &start[..start.len() - r.0.buf.len()];
        if mode <= 1 {
            self.put(db, store, t, &k, v.to_vec(), mode == 1, work)?;
            W(&mut out.data).undef();
            return Ok(());
        }
        let Some((_, old)) = self.get(t, &k)? else {
            self.put(db, store, t, &k, v.to_vec(), true, work)?;
            W(&mut out.data).undef();
            return Ok(());
        };
        self.emit(out, &old)?;
        if mode == 3 {
            // Fill: the stored object keeps its fields and gets the ones it lacks.
            if let (Value::Obj(mut fields), Value::Obj(new)) = (Self::decode(&old)?, Self::decode(v)?) {
                let before = fields.len();
                for f in new {
                    if !fields[..before].iter().any(|o| o.0 == f.0) {
                        fields.push(f);
                    }
                }
                if fields.len() > before {
                    self.put(db, store, t, &k, Value::Obj(fields).encode(), false, work)?;
                }
            }
        }
        Ok(())
    }

    fn op_scan(&self, t: Table, r: &mut R, out: &mut Reply) -> Res<()> {
        let range = Range::read(r)?;
        let (limit, flags) = (r.0.u32().ok_or_else(Fail::wire)?, r.0.u8().ok_or_else(Fail::wire)?);
        let fields = if flags & 2 != 0 { Some(read_paths(r)?) } else { None };
        let keys_only = flags & 1 != 0;
        let (sql, p) = range.sql();
        let mut q = self.conn.prepare_cached(&format!("SELECT k{} FROM s{} WHERE {sql} ORDER BY k LIMIT ?3", if keys_only { "" } else { ", b, v" }, t.id))?;
        let mut rows = q.query(params![p[0], p[1], if limit == 0 { -1 } else { limit as i64 }])?;
        let head = out.data.len();
        W(&mut out.data).arr(0);
        let mut n = 0u32;
        while let Some(row) = rows.next()? {
            let k = key::decode(row.get_ref(0)?.as_blob().map_err(rusqlite::Error::from)?).ok_or_else(|| Fail::new(status::ERROR, "A stored key cannot be read"))?;
            W(&mut out.data).value(&k);
            n += 1;
            if keys_only {
                continue;
            }
            n += 1;
            let (has, v) = (row.get::<_, bool>(1)?, row.get_ref(2)?.as_blob().map_err(rusqlite::Error::from)?);
            let base = out.data.len();
            match &fields {
                Some(fields) => W(&mut out.data).value(&project(&Self::decode(v)?, fields)),
                None => out.data.extend_from_slice(v),
            }
            if has {
                self.resolve(out, base)?;
            }
        }
        out.data[head + 1..head + 5].copy_from_slice(&n.to_le_bytes());
        Ok(())
    }

    fn op_patch(&mut self, db: &str, store: &str, t: Table, r: &mut R, work: &mut Work, out: &mut Reply) -> Res<()> {
        let k = self.key(r)?;
        let (flags, n) = (r.0.u8().ok_or_else(Fail::wire)?, r.0.u32().ok_or_else(Fail::wire)?);
        let old = self.get(t, &k)?;
        let existed = old.is_some();
        let mut record = old.map_or(Ok(Value::Undef), |o| Self::decode(&o.1))?;
        if !is_object(&record) {
            record = Value::Obj(Vec::new());
        }
        for _ in 0..n {
            let (path, value) = (read_path(r)?, r.value().ok_or_else(Fail::wire)?);
            // Flag 2 (max): a number never replaces a greater (or equal) number.
            if let (true, Value::Num(new), Value::Num(now)) = (flags & 2 != 0, &value, get_path(&record, &path)) {
                if now >= new {
                    continue;
                }
            }
            set_path(&mut record, &path, value);
        }
        if existed || flags & 1 == 0 {
            self.put(db, store, t, &k, record.encode(), false, work)?;
        }
        W(&mut out.data).bool(existed);
        Ok(())
    }

    fn op_add(&mut self, db: &str, store: &str, t: Table, r: &mut R, work: &mut Work, out: &mut Reply) -> Res<()> {
        let k = self.key(r)?;
        let (path, delta, flags) = (read_path(r)?, r.0.f64().ok_or_else(Fail::wire)?, r.0.u8().ok_or_else(Fail::wire)?);
        let mut record = self.get(t, &k)?.map_or(Ok(Value::Undef), |o| Self::decode(&o.1))?;
        let sum;
        if path.is_empty() {
            sum = record.as_f64().unwrap_or(0.0) + delta;
            record = Value::Num(sum);
        } else {
            if !is_object(&record) {
                record = Value::Obj(Vec::new());
            }
            sum = number(get_path(&record, &path)) + delta;
            set_path(&mut record, &path, Value::Num(sum));
        }
        if flags & 1 != 0 && sum <= 0.0 {
            self.delete(t, &Range::Only(k), work)?;
        } else {
            self.put(db, store, t, &k, record.encode(), false, work)?;
        }
        W(&mut out.data).num(sum);
        Ok(())
    }

    fn op_delete_if(&mut self, db: &str, stores: &[String], t: Table, r: &mut R, work: &mut Work, out: &mut Reply) -> Res<()> {
        let k = self.key(r)?;
        let fields = read_paths(r)?;
        let expected = r.value().ok_or_else(Fail::wire)?;
        let matched = match self.get(t, &k)? {
            Some((_, v)) => same(&project(&Self::decode(&v)?, &fields), &expected),
            None => false,
        };
        for _ in 0..r.0.u8().ok_or_else(Fail::wire)? {
            let target = r.0.u8().ok_or_else(Fail::wire)? as usize;
            let range = Range::read(r)?;
            if matched {
                let target = self.table(db, stores.get(target).ok_or_else(Fail::wire)?)?;
                self.delete(target, &range, work)?;
            }
        }
        W(&mut out.data).bool(matched);
        Ok(())
    }

    // ---- 5.x dumper (`store::v5`) ----

    /// `{version, stores: [{name, count, maxKey, stamp}]}` sorted by name; `None` when the database is missing.
    pub fn info(&mut self, name: &str, fields: &str) -> Res<Option<Value>> {
        let Some(version) = self.version(name)? else { return Ok(None) };
        let fields: Vec<&str> = fields.split(',').filter(|f| !f.is_empty()).collect();
        let mut names: Vec<String> = self.store_names(name)?;
        names.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
        let mut stores = Vec::new();
        for store in names {
            let t = self.table(name, &store)?;
            let (mut count, mut max_key, mut stamp) = (0u32, 0f64, 0f64);
            let mut q = self.conn.prepare(&format!("SELECT k, v FROM s{} ORDER BY k", t.id))?;
            let mut rows = q.query([])?;
            while let Some(row) = rows.next()? {
                count += 1;
                if let Some(n) = key::as_number(row.get_ref(0)?.as_blob().map_err(rusqlite::Error::from)?) {
                    max_key = max_key.max(n);
                }
                for (field, x) in top_numbers(row.get_ref(1)?.as_blob().map_err(rusqlite::Error::from)?) {
                    if x > stamp && fields.contains(&field) {
                        stamp = x;
                    }
                }
            }
            stores.push(Value::obj([("name", store.into()), ("count", count.into()), ("maxKey", max_key.into()), ("stamp", stamp.into())]));
        }
        Ok(Some(Value::obj([("version", version.into()), ("stores", stores.into())])))
    }

    pub fn store_names(&self, database: &str) -> rusqlite::Result<Vec<String>> {
        self.conn.prepare_cached("SELECT s.name FROM stores s JOIN dbs d ON d.id = s.db WHERE d.name = ?1 ORDER BY s.name")?.query_map([database], |r| r.get(0))?.collect()
    }

    /// `[done, key, value, …]` of the records after `after`; `None` when the database or store is missing.
    pub fn page(&mut self, name: &str, store: &str, after: &Value, limit: u32, max_bytes: f64) -> Res<Option<Reply>> {
        if self.version(name)?.is_none() || !self.store_names(name)?.iter().any(|s| s == store) {
            return Ok(None);
        }
        let t = self.table(name, store)?;
        let after = if after.is_undef() { Vec::new() } else { key::encode(after).ok_or_else(Fail::data)? };
        let mut out = Reply::default();
        W(&mut out.data).arr(0);
        W(&mut out.data).bool(true);
        let mut n = 0u32;
        let mut q = self.conn.prepare_cached(&format!("SELECT k, b, v FROM s{} WHERE k > ?1 ORDER BY k", t.id))?;
        let mut rows = q.query([after])?;
        while let Some(row) = rows.next()? {
            if n > 0 && ((limit > 0 && n >= limit) || out.data.len() as f64 >= max_bytes) {
                out.data[5] = ihn_app::store::sv::FALSE;
                break;
            }
            let k = key::decode(row.get_ref(0)?.as_blob().map_err(rusqlite::Error::from)?).ok_or_else(|| Fail::new(status::ERROR, "A stored key cannot be read"))?;
            W(&mut out.data).value(&k);
            let base = out.data.len();
            out.data.extend_from_slice(row.get_ref(2)?.as_blob().map_err(rusqlite::Error::from)?);
            if row.get(1)? {
                self.resolve(&mut out, base)?;
            }
            n += 1;
        }
        out.data[1..5].copy_from_slice(&(1 + 2 * n).to_le_bytes());
        Ok(Some(out))
    }

    // ---- import, localStorage, upkeep ----

    /// Writes a record of another app's database, inside the transaction of [`Db::import_run`]; the handles of its
    /// blobs are indices into `work.incoming`.
    pub(super) fn import_put(&mut self, database: &str, store: &str, k: &[u8], v: &Value, work: &mut Work) -> Res<()> {
        let t = self.table(database, store)?;
        let mut v = v.encode();
        let mut at = Vec::new();
        walk_blobs(&v, &mut |o| at.push(o));
        for o in at {
            let id = u32::from_le_bytes([v[o], v[o + 1], v[o + 2], v[o + 3]]);
            if id as usize >= work.incoming.len() {
                return Err(Fail::wire());
            }
            v[o..o + 4].copy_from_slice(&(id + NEW).to_le_bytes());
        }
        // The blobs of one import share their files, whatever record they came with.
        self.put(database, store, t, k, v, false, work)
    }
    pub(super) fn import_get(&mut self, database: &str, store: &str, k: &[u8]) -> Res<Option<Value>> {
        let t = self.table(database, store)?;
        self.get(t, k)?.map(|(_, v)| Db::decode(&v)).transpose()
    }
    /// Every record whose key is an array that starts with `first`.
    pub(super) fn import_group(&mut self, database: &str, store: &str, first: &str) -> Res<Vec<(Vec<u8>, Value)>> {
        let t = self.table(database, store)?;
        let bound = |last: Vec<Value>| key::encode(&Value::Arr([vec![Value::from(first)], last].concat())).unwrap_or_default();
        let (lo, hi) = (bound(vec![]), bound(vec![Value::Arr(vec![])]));
        let rows: Vec<(Vec<u8>, Vec<u8>)> =
            self.conn.prepare_cached(&format!("SELECT k, v FROM s{} WHERE k >= ?1 AND k < ?2 ORDER BY k", t.id))?.query_map(params![lo, hi], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?;
        rows.into_iter().map(|(k, v)| Ok((k, Db::decode(&v)?))).collect()
    }
    pub(super) fn import_all(&mut self, database: &str, store: &str) -> Res<Vec<(Vec<u8>, Value)>> {
        let t = self.table(database, store)?;
        let rows: Vec<(Vec<u8>, Vec<u8>)> = self.conn.prepare(&format!("SELECT k, v FROM s{} ORDER BY k", t.id))?.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?;
        rows.into_iter().map(|(k, v)| Ok((k, Db::decode(&v)?))).collect()
    }
    pub(super) fn import_delete(&mut self, database: &str, store: &str, k: &[u8], work: &mut Work) -> Res<()> {
        let t = self.table(database, store)?;
        self.delete(t, &Range::Only(k.to_vec()), work)
    }
    /// One durable transaction around `run`: all of it or nothing.
    pub(super) fn import_run<T>(&mut self, incoming: &[Blob], run: impl FnOnce(&mut Db, &mut Work) -> Res<T>) -> Res<T> {
        self.conn.execute_batch("PRAGMA synchronous = FULL; BEGIN IMMEDIATE")?;
        self.full_sync = Some(true);
        self.tables.clear();
        let mut work = Work { incoming, stored: HashMap::new(), created: Vec::new(), dropped: Vec::new() };
        let result = run(self, &mut work).and_then(|r| {
            self.blobs.sync_dir()?;
            self.conn.execute_batch("COMMIT")?;
            Ok(r)
        });
        match &result {
            Ok(_) => {
                self.new_schema();
                self.blobs.dropped(&work.dropped);
            }
            Err(_) => self.rollback(&work.created),
        }
        result
    }
    /// A database that exists keeps its version if that is higher.
    pub(super) fn import_database(&self, name: &str, version: u32) -> Res<()> {
        self.conn.execute("INSERT INTO dbs(name, version) VALUES (?1, ?2) ON CONFLICT(name) DO UPDATE SET version = max(version, excluded.version)", params![name, version])?;
        Ok(())
    }
    /// 1 when the key was new.
    pub(super) fn import_local(&self, k: &str, v: &str) -> Res<usize> { Ok(self.conn.prepare_cached("INSERT OR IGNORE INTO ls(k, v) VALUES (?1, ?2)")?.execute([k, v])?) }

    pub(super) fn setting(&self, k: &str) -> rusqlite::Result<Option<String>> {
        self.conn.query_row("SELECT v FROM ls WHERE k = ?1", [k], |r| Ok(r.get_ref(0)?.as_bytes().map(|b| String::from_utf8_lossy(b).into_owned()).unwrap_or_default())).optional()
    }

    /// After a job: when it met damage, the next start copies what is readable into a new file (`salvage.rs`).
    pub(super) fn report_damage(&self) {
        if DAMAGE.take() {
            super::salvage::request(&self.wal.with_extension("db"));
        }
    }

    pub fn meta(&self, k: &str) -> rusqlite::Result<Option<String>> {
        self.conn.query_row("SELECT v FROM meta WHERE k = ?1", [k], |r| Ok(r.get_ref(0)?.as_bytes().map(|b| String::from_utf8_lossy(b).into_owned()).unwrap_or_default())).optional()
    }
    pub fn set_meta(&self, k: &str, v: &str) -> rusqlite::Result<()> {
        self.conn.execute("INSERT INTO meta(k, v) VALUES (?1, ?2) ON CONFLICT(k) DO UPDATE SET v = excluded.v", [k, v]).map(drop)
    }
    /// Removes every key that starts with `prefix`.
    pub(super) fn forget_meta(&self, prefix: &str) -> rusqlite::Result<()> { self.conn.execute("DELETE FROM meta WHERE substr(k, 1, length(?1)) = ?1", [prefix]).map(drop) }
    fn stores(&self, database: &str) -> rusqlite::Result<Vec<String>> {
        self.conn.prepare_cached("SELECT s.name FROM stores s JOIN dbs d ON d.id = s.db WHERE d.name = ?1")?.query_map([database], |r| r.get(0))?.collect()
    }
    /// localStorage. An entry whose text is damaged does not hide the others; the next start salvages.
    pub fn ls_all(&self) -> rusqlite::Result<Vec<(String, String)>> {
        let mut q = self.conn.prepare("SELECT k, v FROM ls")?;
        let mut rows = q.query([])?;
        let mut out = Vec::new();
        while let Some(r) = rows.next()? {
            match (r.get(0), r.get(1)) {
                (Ok(k), Ok(v)) => out.push((k, v)),
                _ => DAMAGE.set(true),
            }
        }
        Ok(out)
    }
    /// Writes localStorage changes in one durable transaction (`None` = removed).
    pub fn ls_write(&mut self, changes: &[(String, Option<String>)]) -> Res<()> {
        self.conn.execute_batch("PRAGMA synchronous = FULL")?;
        self.full_sync = Some(true);
        let importing = changes.iter().any(|c| c.1.is_none()) && self.import_pending()?;
        let tx = self.conn.unchecked_transaction()?;
        for (k, v) in changes {
            if importing && v.is_none() {
                self.set_meta(&super::import::local_mark(k), "")?;
            }
            match v {
                Some(v) => self.conn.prepare_cached("INSERT INTO ls(k, v) VALUES (?1, ?2) ON CONFLICT(k) DO UPDATE SET v = excluded.v")?.execute([k, v])?,
                None => self.conn.prepare_cached("DELETE FROM ls WHERE k = ?1")?.execute([k])?,
            };
        }
        Ok(tx.commit()?)
    }

    /// Folds the write-ahead log back into the database when it is large; call it when nothing waits (`idle`) and
    /// after every transaction.
    pub fn checkpoint(&mut self, idle: bool) {
        let size = std::fs::metadata(&self.wal).map_or(0, |m| m.len());
        if size > if idle { WAL_IDLE } else { WAL_MAX } {
            let _ = self.conn.query_row(if idle { "PRAGMA wal_checkpoint(TRUNCATE)" } else { "PRAGMA wal_checkpoint(PASSIVE)" }, [], |_| Ok(()));
        }
    }

    /// Folds the whole log back now.
    pub fn checkpoint_now(&mut self) { let _ = self.conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(())); }

    /// Ids of every blob kept as a file.
    pub fn file_ids(&self) -> rusqlite::Result<std::collections::HashSet<i64>> {
        self.conn.prepare("SELECT id FROM blobs WHERE data IS NULL")?.query_map([], |r| r.get(0))?.collect()
    }
}

/// The top-level numeric fields of an encoded object, without decoding the rest.
fn top_numbers(v: &[u8]) -> Vec<(&str, f64)> {
    let mut r = R::new(v);
    let mut out = Vec::new();
    if r.tag() != Some(ihn_app::store::sv::OBJ) {
        return out;
    }
    let Some(n) = r.obj() else { return out };
    for _ in 0..n {
        let Some(name) = r.key() else { break };
        if r.tag() == Some(ihn_app::store::sv::NUM) {
            out.extend(r.num().map(|x| (name, x)));
        } else if r.skip().is_none() {
            break;
        }
    }
    out
}
