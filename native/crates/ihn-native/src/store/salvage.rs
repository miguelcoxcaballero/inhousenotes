//! Opens the database file. A damaged one is set aside and every record that can still be read is copied into a new
//! one, so a bad block costs the records on it and never the store. Nothing is deleted: the damaged database stays as
//! `store.db.bad-<time>` and files whose record is gone move to `blobs.orphans`.
//!
//! The steps, each safe on disk before the next, so that a start can take up wherever another was stopped:
//!
//! 1. `store.db.damaged` holds the name the old database gets.
//! 2. The old database is renamed, its log first: once the database has the new name, both have.
//! 3. The copy is made as `store.db.new`.
//! 4. It is renamed to `store.db`: from here on it is the store.
//! 5. The marker goes away.
//!
//! A document that lost a part would still claim to hold every edit (its version vector is in one row, its pages in
//! others), and its next upload would replace the good file in Drive. Such a document keeps only its journal here and
//! forgets which files in Drive it has: the app never writes over a file it does not know, it takes it first. What else
//! was readable of the document stays in a database `salvage:…`.

use super::db::blob_ids;
use super::{key, Blobs, Db};
use ihn_app::store::schema::{kv, DocRecord, Relay};
use ihn_app::store::sv::Value;
use ihn_app::store::DB_NAME;
use rusqlite::config::DbConfig;
use rusqlite::types::{ToSqlOutput, Type};
use rusqlite::{params, Connection, ErrorCode, OpenFlags};
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

type Res<T> = Result<T, super::Fail>;

/// What a salvage could read.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Report {
    pub records: usize,
    /// Tables that could not be read, or not to their end.
    pub partial: Vec<String>,
    /// Documents that lost a part of their content here and take it from Drive.
    pub reset: Vec<String>,
    /// Records whose file is gone.
    pub missing_files: usize,
}

pub(super) fn damaged(e: &rusqlite::Error) -> bool { matches!(e.sqlite_error_code(), Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase)) }

fn beside(file: &Path, suffix: &str) -> PathBuf { file.with_file_name(format!("{}{suffix}", file.file_name().unwrap_or_default().to_string_lossy())) }

fn remove(file: &Path) -> io::Result<()> {
    match std::fs::remove_file(file) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

fn sync(file: &Path) -> io::Result<()> { File::open(file)?.sync_all() }
fn sync_dir(file: &Path) -> io::Result<()> { sync(file.parent().unwrap_or(Path::new("."))) }

/// Replaces the content of a small file.
fn write(file: &Path, text: &str) -> io::Result<()> {
    let part = beside(file, ".part");
    let mut f = File::create(&part)?;
    f.write_all(text.as_bytes())?;
    f.sync_all()?;
    std::fs::rename(&part, file)?;
    sync_dir(file)
}

/// The next start salvages `file` even if it opens.
pub(super) fn request(file: &Path) {
    let marker = beside(file, ".damaged");
    if !marker.exists() {
        let _ = write(&marker, "");
    }
}

/// The newest database that was set aside.
fn set_aside(file: &Path) -> Option<String> {
    let prefix = beside(file, ".bad-").file_name()?.to_str()?.to_string();
    let names = std::fs::read_dir(file.parent()?).ok()?.filter_map(|e| e.ok()?.file_name().into_string().ok());
    names.filter(|n| n.strip_prefix(&prefix).is_some_and(|t| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()))).max()
}

/// Records of this store were lost at some time.
pub(super) fn happened(file: &Path) -> bool { set_aside(file).is_some() }

#[cfg(test)]
thread_local!(static STEPS: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) });
/// Runs `f`, in which the salvage fails after `n` steps. Returns what it returns.
#[cfg(test)]
pub(super) fn stop_after<T>(n: u32, f: impl FnOnce() -> T) -> T {
    STEPS.set(Some(n));
    let r = f();
    STEPS.set(None);
    r
}
fn step() -> io::Result<()> {
    #[cfg(test)]
    if let Some(n) = STEPS.get() {
        if n == 0 {
            return Err(io::Error::other("stopped"));
        }
        STEPS.set(Some(n - 1));
    }
    Ok(())
}

pub(super) fn open(file: &Path, blobs: &Arc<Blobs>) -> Res<(Db, Option<Report>)> {
    let marker = beside(file, ".damaged");
    if !marker.exists() {
        // Without a database, one that was set aside is the data of this store.
        let aside = if file.exists() { None } else { set_aside(file) };
        if aside.is_none() {
            match Db::open(file, blobs.clone(), false) {
                Err(e) if damaged(&e) => {}
                other => return Ok((other?, None)),
            }
        }
        write(&marker, aside.as_deref().unwrap_or(""))?;
    }
    step()?;
    let mut name = String::new();
    File::open(&marker)?.read_to_string(&mut name)?;
    if name.is_empty() {
        let base = file.file_name().unwrap_or_default().to_string_lossy().into_owned();
        name = format!("{base}.bad-{}", crate::clock::wall_ms() as u64);
        write(&marker, &name)?;
    }
    step()?;
    let bad = file.with_file_name(&name);
    let mut report = Report::default();
    // With both there, the copy already took its place.
    if !(bad.exists() && file.exists()) {
        if !bad.exists() && file.exists() {
            for suffix in ["-wal", ""] {
                let from = beside(file, suffix);
                if from.exists() {
                    std::fs::rename(&from, beside(&bad, suffix))?;
                }
                step()?;
            }
        }
        sync_dir(file)?;
        let fresh = beside(file, ".new");
        for f in [&fresh, &beside(&fresh, "-wal"), &beside(&fresh, "-shm"), &beside(file, "-wal"), &beside(file, "-shm")] {
            remove(f)?;
        }
        {
            let db = Db::open(&fresh, blobs.clone(), false)?;
            step()?;
            if bad.exists() {
                report = copy(&bad, &db.conn, blobs)?;
            }
            step()?;
            db.conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
        }
        remove(&beside(&fresh, "-wal"))?;
        remove(&beside(&fresh, "-shm"))?;
        sync(&fresh)?;
        step()?;
        std::fs::rename(&fresh, file)?;
        sync_dir(file)?;
    }
    step()?;
    remove(&marker)?;
    sync_dir(file)?;
    step()?;
    Ok((Db::open(file, blobs.clone(), false)?, Some(report)))
}

/// Opens a damaged database without ever changing its file: its log is read, not folded back.
fn old(bad: &Path) -> rusqlite::Result<Connection> {
    let c = Connection::open_with_flags(bad, OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    c.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)?;
    let n: i64 = c.query_row("SELECT count(*) FROM sqlite_master WHERE name = 'stores'", [], |r| r.get(0))?;
    if n == 1 { Ok(c) } else { Err(rusqlite::Error::QueryReturnedNoRows) }
}

/// A copy of the damaged file with a new header: everything in it but the size is the same in all our databases.
fn with_header(bad: &Path, new: &Connection) -> Res<PathBuf> {
    let fixed = beside(bad, "-fixed");
    std::fs::copy(bad, &fixed)?;
    remove(&beside(&fixed, "-wal"))?;
    remove(&beside(&fixed, "-shm"))?;
    if beside(bad, "-wal").exists() {
        std::fs::copy(beside(bad, "-wal"), beside(&fixed, "-wal"))?;
    }
    new.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
    let mut header = [0u8; 100];
    File::open(new.path().unwrap_or_default())?.read_exact(&mut header)?;
    let page = match u16::from_be_bytes([header[16], header[17]]) {
        1 => 65536,
        n => n as u64,
    };
    let f = File::options().write(true).open(&fixed)?;
    let pages = (f.metadata()?.len() / page.max(512)) as u32;
    header[28..32].copy_from_slice(&pages.to_be_bytes());
    // No free pages known; the size above is the one of this change counter.
    header[32..40].fill(0);
    let count: [u8; 4] = [header[24], header[25], header[26], header[27]];
    header[92..96].copy_from_slice(&count);
    f.write_all_at(&header, 0)?;
    Ok(fixed)
}

const TABLES: [(&str, usize); 5] = [("meta", 2), ("ls", 2), ("dbs", 3), ("stores", 4), ("blobs", 7)];

/// Copies what can be read, table by table, and brings the files and their records together again.
fn copy(bad: &Path, new: &Connection, blobs: &Blobs) -> Res<Report> {
    let mut report = Report::default();
    let mut fixed = None;
    let source = match old(bad) {
        Ok(c) => Some(c),
        Err(_) => {
            let path = with_header(bad, new)?;
            let c = old(&path).ok();
            fixed = Some(path);
            c
        }
    };
    let tx = new.unchecked_transaction()?;
    if let Some(old) = &source {
        for (table, columns) in TABLES {
            rows(old, new, table, columns, &mut report)?;
        }
        // A store whose own row is lost cannot be attributed; its table stays in the old file.
        let ids: Vec<i64> = new.prepare("SELECT id FROM stores")?.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
        let mut lost = HashMap::new();
        for id in &ids {
            table(new, *id)?;
            report.records += rows(old, new, &format!("s{id}"), 3, &mut report)?;
            lost.insert(*id, missing(old, new, *id));
        }
        reset(new, &lost, report.partial.iter().any(|t| t == "stores" || t == "dbs"), &mut report)?;
        let ids: Vec<i64> = new.prepare("SELECT id FROM stores")?.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
        files(new, &ids, blobs, &mut report)?;
    } else {
        report.partial.push("everything".into());
    }
    tx.commit()?;
    drop(source);
    if let Some(f) = fixed {
        for suffix in ["", "-wal", "-shm"] {
            remove(&beside(&f, suffix))?;
        }
    }
    Ok(report)
}

fn table(new: &Connection, id: i64) -> rusqlite::Result<()> { new.execute_batch(&format!("CREATE TABLE s{id}(k BLOB PRIMARY KEY NOT NULL, b INTEGER NOT NULL, v BLOB NOT NULL)")) }

/// The keys of a store whose record could not be copied. The index of the keys is a second list of them, on other
/// pages than the records. None: that is unreadable too, any record may be missing.
fn missing(old: &Connection, new: &Connection, id: i64) -> Option<Vec<Vec<u8>>> {
    let mut lost = Vec::new();
    let mut q = old.prepare(&format!("SELECT k FROM s{id} INDEXED BY sqlite_autoindex_s{id}_1 ORDER BY k")).ok()?;
    let mut there = new.prepare(&format!("SELECT 1 FROM s{id} WHERE k = ?1")).ok()?;
    let mut keys = q.query([]).ok()?;
    while let Some(row) = keys.next().ok()? {
        let k: Vec<u8> = row.get(0).ok()?;
        if there.exists([&k]).ok()? {
            continue;
        }
        // Several bad pages hide what is between them from a scan, not from a lookup.
        let found = old.query_row(&format!("SELECT b, v FROM s{id} WHERE k = ?1"), [&k], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?)));
        match found {
            Ok((b, v)) => drop(new.execute(&format!("INSERT INTO s{id}(k, b, v) VALUES (?1, ?2, ?3)"), params![k, b, v]).ok()?),
            Err(_) => lost.push(k),
        }
    }
    Some(lost)
}

/// The document of a key: `docId` or `[docId, …]`.
fn doc_of(k: &[u8]) -> Option<String> {
    let k = key::decode(k)?;
    k.as_str().or_else(|| k.items().first()?.as_str()).map(String::from)
}

/// Brings every document that lost some of its rows to a state that claims no more than it has (see above). `unsure`:
/// which stores there were is not certain.
fn reset(new: &Connection, lost: &HashMap<i64, Option<Vec<Vec<u8>>>>, unsure: bool, report: &mut Report) -> Res<()> {
    let store = |name: &str| new.query_row("SELECT stores.id FROM stores JOIN dbs ON dbs.id = stores.db WHERE dbs.name = ?1 AND stores.name = ?2", [DB_NAME, name], |r| r.get::<_, i64>(0)).ok();
    let keys = |id: i64| -> Res<Vec<Vec<u8>>> { Ok(new.prepare(&format!("SELECT k FROM s{id}"))?.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?) };
    let (docs, chunks, ops, kvs) = (store("docs"), store("chunks"), store("ops"), store("kv"));
    let of = |id: Option<i64>| id.map_or(Some(&[][..]), |id| lost.get(&id).and_then(|l| l.as_deref()));
    // A store that is not in the list any more has lost everything.
    let unsure = unsure || (docs.is_some() || chunks.is_some() || ops.is_some()) && ihn_app::store::STORES.iter().any(|s| store(s).is_none());
    let whole = !unsure && [docs, chunks, ops, kvs].into_iter().all(|id| of(id).is_some_and(<[_]>::is_empty));
    if whole {
        return Ok(());
    }
    // The counters of this device may be older than what it has given out: new ids, new numbers.
    if let Some(kvs) = kvs {
        for k in keys(kvs)? {
            if key::decode(&k).is_some_and(|k| k.items().get(1).and_then(Value::as_str) == Some(kv::INST)) {
                new.execute(&format!("DELETE FROM s{kvs} WHERE k = ?1"), [k])?;
            }
        }
    }
    // The documents of the lost rows; none: it may be any.
    let named = |ids: &[Option<i64>]| -> Option<HashSet<String>> {
        let mut out = HashSet::new();
        for id in ids {
            for k in of(*id).filter(|_| !unsure)? {
                out.insert(doc_of(k)?);
            }
        }
        Some(out)
    };
    let (parts, journal) = (named(&[docs, chunks]), named(&[ops]));
    let hit = |set: &Option<HashSet<String>>, doc: &str| set.as_ref().is_none_or(|s| s.contains(doc));
    // Documents that were never uploaded: nothing in Drive could replace what is left of them, or be spoiled by it.
    let mut only_here = HashSet::new();
    for k in docs.map(keys).transpose()?.unwrap_or_default() {
        let docs = docs.unwrap_or_default();
        let v: Vec<u8> = new.query_row(&format!("SELECT v FROM s{docs} WHERE k = ?1"), [&k], |r| r.get(0))?;
        let (Some(doc), Ok(mut v)) = (doc_of(&k), Db::decode(&v)) else { continue };
        let mut r = DocRecord::from_value(&v);
        if r.exports.is_empty() && r.last_export.is_none() {
            only_here.insert(doc);
        } else if hit(&parts, &doc) || hit(&journal, &doc) {
            // The head in Drive is one nobody merged here: it is taken before anything is written.
            r.exports.clear();
            r.last_export = None;
            v.set("last_export", Value::Undef);
            report.reset.push(doc);
        }
        // The relay file belongs to the old id, and what was read from the others may be among what is lost.
        r.relay = Relay::default();
        r.flags.relay_pending = true;
        for (name, value) in match r.to_value() {
            Value::Obj(fields) => fields,
            _ => continue,
        } {
            v.set(&name, value);
        }
        new.execute(&format!("UPDATE s{docs} SET v = ?2 WHERE k = ?1"), params![k, v.encode()])?;
    }
    let Some(chunks) = chunks else { return Ok(()) };
    let mut aside = None;
    for k in keys(chunks)? {
        let Some(doc) = doc_of(&k) else { continue };
        if only_here.contains(&doc) || !hit(&parts, &doc) {
            continue;
        }
        if !report.reset.contains(&doc) {
            report.reset.push(doc);
        }
        let aside = match aside {
            Some(id) => id,
            None => {
                let name = format!("salvage:{}:{DB_NAME}", crate::clock::wall_ms() as u64);
                new.execute("INSERT INTO dbs(name, version) VALUES (?1, 1)", [&name])?;
                new.execute("INSERT INTO stores(db, name, blobs) VALUES (?1, 'chunks', 0)", [new.last_insert_rowid()])?;
                let id = new.last_insert_rowid();
                table(new, id)?;
                aside = Some(id);
                id
            }
        };
        new.execute(&format!("INSERT INTO s{aside} SELECT k, b, v FROM s{chunks} WHERE k = ?1"), [&k])?;
        new.execute(&format!("DELETE FROM s{chunks} WHERE k = ?1"), [&k])?;
    }
    Ok(())
}

/// Counts the references anew. A file without a row gets one (only its type is lost); an id without either is
/// occupied, so that no later file appears in the record that refers to it.
fn files(new: &Connection, stores: &[i64], blobs: &Blobs, report: &mut Report) -> Res<()> {
    let mut refs: HashMap<i64, i64> = HashMap::new();
    for store in stores {
        let mut any = false;
        let mut q = new.prepare(&format!("SELECT v FROM s{store} WHERE b"))?;
        let mut rows = q.query([])?;
        while let Some(r) = rows.next()? {
            for id in blob_ids(r.get_ref(0)?.as_blob().map_err(rusqlite::Error::from)?) {
                *refs.entry(id as i64).or_default() += 1;
                any = true;
            }
        }
        if any {
            new.execute("UPDATE stores SET blobs = 1 WHERE id = ?1", [store])?;
        }
    }
    new.execute("UPDATE blobs SET refs = 0", [])?;
    for (id, n) in refs {
        if new.execute("UPDATE blobs SET refs = ?2 WHERE id = ?1", params![id, n])? == 0 {
            let size = std::fs::metadata(blobs.path(id)).map(|m| m.len());
            report.missing_files += size.is_err() as usize;
            new.execute("INSERT INTO blobs(id, refs, size, mime, name, modified, data) VALUES (?1, ?2, ?3, '', '', 0, NULL)", params![id, n, size.unwrap_or(1).max(1) as i64])?;
        }
    }
    new.execute("DELETE FROM blobs WHERE refs = 0", [])?;
    Ok(())
}

/// Rows are visited from both ends, so one bad page in the middle does not hide what comes after it. Returns how many
/// were copied.
fn rows(old: &Connection, new: &Connection, table: &str, columns: usize, report: &mut Report) -> rusqlite::Result<usize> {
    let marks = vec!["?"; columns].join(",");
    let mut put = new.prepare(&format!("INSERT OR IGNORE INTO {table} VALUES ({marks})"))?;
    // `meta` and `ls` have no rowid; their key order serves as well.
    let by = if matches!(table, "meta" | "ls") { "k" } else { "rowid" };
    let (mut n, mut bad) = (0, false);
    'read: for order in ["ASC", "DESC"] {
        let Ok(mut q) = old.prepare(&format!("SELECT * FROM {table} ORDER BY {by} {order}")) else { break };
        let Ok(mut rows) = q.query([]) else { continue };
        loop {
            match rows.next() {
                Ok(None) if bad => break 'read,
                Ok(None) => return Ok(n),
                Err(_) => break,
                Ok(Some(row)) => {
                    // Not `Value`: that panics on a text that is not UTF-8.
                    let values = (0..columns).map(|i| row.get_ref(i).ok().filter(|v| v.data_type() != Type::Text || v.as_str().is_ok())).collect::<Option<Vec<_>>>();
                    match values {
                        Some(values) => put.execute(rusqlite::params_from_iter(values.iter().map(|v| ToSqlOutput::Borrowed(*v)))).map(|k| n += k)?,
                        None => bad = true,
                    }
                }
            }
        }
    }
    report.partial.push(table.into());
    Ok(n)
}
