//! Opens the database file. A damaged one is set aside and every record that can still be read is copied into a new
//! one, so a bad block costs the records on it and never the store.

use super::{Blobs, Db};
use rusqlite::{Connection, ErrorCode, OpenFlags};
use std::path::{Path, PathBuf};
use std::sync::Arc;

fn damaged(e: &rusqlite::Error) -> bool { matches!(e.sqlite_error_code(), Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase)) }

fn beside(file: &Path, suffix: &str) -> PathBuf { file.with_file_name(format!("{}{suffix}", file.file_name().unwrap_or_default().to_string_lossy())) }

pub(super) fn open(file: &Path, blobs: &Arc<Blobs>) -> rusqlite::Result<Db> {
    let marker = beside(file, ".damaged");
    if !marker.exists() {
        match Db::open(file, blobs.clone(), false) {
            Err(e) if damaged(&e) => {}
            other => return other,
        }
    }
    // The copy is made beside the original and takes its place only when it is complete, so this can be interrupted
    // anywhere and start again.
    let fresh = beside(file, ".new");
    for f in [&fresh, &beside(&fresh, "-wal"), &beside(&fresh, "-shm")] {
        let _ = std::fs::remove_file(f);
    }
    {
        let db = Db::open(&fresh, blobs.clone(), false)?;
        // The original is opened writable for its log to be applied; nothing is changed in it.
        if let Ok(old) = Connection::open_with_flags(file, OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX) {
            copy(&old, &db.conn)?;
        }
        db.conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
    }
    let stamp = crate::clock::wall_ms() as u64;
    for suffix in ["", "-wal", "-shm"] {
        let from = beside(file, suffix);
        if from.exists() {
            let _ = std::fs::rename(&from, beside(file, &format!(".bad-{stamp}{suffix}")));
        }
    }
    let _ = std::fs::rename(&fresh, file);
    let _ = std::fs::remove_file(&marker);
    Db::open(file, blobs.clone(), false)
}

/// Copies what can be read, table by table. Rows are visited from both ends, so one bad page in the middle does not
/// hide what comes after it.
fn copy(old: &Connection, new: &Connection) -> rusqlite::Result<()> {
    let tx = new.unchecked_transaction()?;
    for (table, columns) in [("meta", 2), ("ls", 2), ("dbs", 3), ("stores", 4), ("blobs", 7)] {
        rows(old, new, table, columns)?;
    }
    let ids: Vec<i64> = new.prepare("SELECT id FROM stores")?.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
    for id in ids {
        new.execute_batch(&format!("CREATE TABLE s{id}(k BLOB PRIMARY KEY NOT NULL, b INTEGER NOT NULL, v BLOB NOT NULL)"))?;
        rows(old, new, &format!("s{id}"), 3)?;
    }
    tx.commit()
}

fn rows(old: &Connection, new: &Connection, table: &str, columns: usize) -> rusqlite::Result<()> {
    let marks = vec!["?"; columns].join(",");
    let mut put = new.prepare(&format!("INSERT OR IGNORE INTO {table} VALUES ({marks})"))?;
    // `meta` and `ls` have no rowid; their key order serves as well.
    let by = if matches!(table, "meta" | "ls") { "k" } else { "rowid" };
    for order in ["ASC", "DESC"] {
        let Ok(mut q) = old.prepare(&format!("SELECT * FROM {table} ORDER BY {by} {order}")) else { return Ok(()) };
        let Ok(mut rows) = q.query([]) else { continue };
        loop {
            match rows.next() {
                Ok(None) => return Ok(()),
                Err(_) => break,
                Ok(Some(row)) => {
                    let values: Result<Vec<rusqlite::types::Value>, _> = (0..columns).map(|i| row.get(i)).collect();
                    if let Ok(values) = values {
                        put.execute(rusqlite::params_from_iter(values))?;
                    }
                }
            }
        }
    }
    Ok(())
}
