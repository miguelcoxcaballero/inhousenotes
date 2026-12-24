//! Recover Chromium multi-batch transactions **in memory only**. A scope
//! with locks has no commit point. Its undo operations are stored in reverse
//! write order (descending counter encoded big endian). A scope without
//! locks has committed and only its deferred cleanup can still be due.
//!
//! Format: components/services/storage/indexed_db/scopes/scopes_metadata.proto
//! and leveldb_scopes_coding.h. Only the fields used by IndexedDB are needed.
use super::key;
use crate::{bytes::Cursor, level::Entries, Error, Result};
use std::collections::{BTreeMap, BTreeSet};

const PREFIX: &[u8] = &[0, 0, 0, 0, 50];

#[derive(Default)]
struct State {
    locked: bool,
    ignore_cleanup: bool,
    last_undo: Option<u64>,
}

fn state(data: &[u8]) -> Result<State> {
    let mut r = Cursor(data);
    let mut result = State::default();
    while !r.0.is_empty() {
        match r.var()? {
            10 => {
                r.bytes()?;
                result.locked = true;
            }
            16 => result.ignore_cleanup = r.var()? != 0,
            _ => return Err(Error::Unsupported("scope metadata")),
        }
    }
    if result.ignore_cleanup && result.locked {
        return Err(Error::Invalid("contradictory scope metadata"));
    }
    Ok(result)
}

enum Change<'a> {
    Restore(&'a [u8], &'a [u8]),
    Remove(&'a [u8]),
    DropDatabase(u64),
}

fn database_boundary(bytes: &[u8]) -> Result<u64> {
    let mut r = Cursor(bytes);
    let (db, store, index) = key::prefix(&mut r)?;
    // Chromium defers cleanup only for a whole, deleted database. A byte
    // comparison of arbitrary ranges would NOT implement idb_cmp1/idb_cmp2.
    if db == 0 || store != 0 || index != 0 || r.0 != [0] {
        return Err(Error::Unsupported("scope range boundary"));
    }
    Ok(db)
}

fn change(data: &[u8], cleanup: bool) -> Result<Change<'_>> {
    let mut r = Cursor(data);
    let field = r.var()?;
    let mut message = Cursor(r.bytes()?);
    r.finish()?;
    let (mut k, mut v) = (None, None);
    while !message.0.is_empty() {
        match message.var()? {
            10 if k.is_none() => k = Some(message.bytes()?),
            18 if v.is_none() => v = Some(message.bytes()?),
            _ => return Err(Error::Unsupported("scope operation")),
        }
    }
    let key = k.ok_or(Error::Invalid("missing scope key"))?;
    if key.starts_with(PREFIX) || key.len() < 5 {
        return Err(Error::Invalid("invalid undo target"));
    }
    match (cleanup, field) {
        (false, 10) => Ok(Change::Restore(key, v.unwrap_or_default())),
        (false, 18) if v.is_none() => Ok(Change::Remove(key)),
        (false, 26) | (true, 18) => {
            let from = database_boundary(key)?;
            let to = database_boundary(v.unwrap_or_default())?;
            if to != from + 1 {
                return Err(Error::Unsupported("scope range"));
            }
            Ok(Change::DropDatabase(from))
        }
        _ => Err(Error::Unsupported("scope operation")),
    }
}

pub(super) fn recover(entries: &mut Entries) -> Result<()> {
    let mut states = BTreeMap::new();
    let mut tasks = vec![];
    // The global scope metadata, all states and all tasks are ordered by
    // their type byte. Task keys for each scope are contiguous.
    for (raw, (_, value)) in entries.rows.range(PREFIX.to_vec()..) {
        let Some(suffix) = raw.strip_prefix(PREFIX) else {
            break;
        };
        let Some(data) = value.as_deref() else {
            continue;
        };
        let mut r = Cursor(suffix);
        match r.byte()? {
            0 if r.0.is_empty() => {
                if data != [8, 1] {
                    return Err(Error::Unsupported("scope version"));
                }
            }
            1 => {
                let id = r.var()?;
                r.finish()?;
                if states.insert(id, state(data)?).is_some() {
                    return Err(Error::Invalid("repeated scope"));
                }
            }
            2 => {
                let id = r.var()?;
                let kind = r.byte()?;
                let seq = u64::from_be_bytes(r.array()?);
                r.finish()?;
                let s = states
                    .get_mut(&id)
                    .ok_or(Error::Invalid("orphaned scope task"))?;
                match kind {
                    0 if s.locked => {
                        if seq > i64::MAX as u64 || s.last_undo.is_some_and(|last| last + 1 != seq)
                        {
                            return Err(Error::Invalid("undo sequence gap"));
                        }
                        s.last_undo = Some(seq);
                        tasks.push((raw.clone(), false));
                    }
                    1 if !s.locked && !s.ignore_cleanup => tasks.push((raw.clone(), true)),
                    0 | 1 => {}
                    _ => return Err(Error::Unsupported("scope task kind")),
                }
            }
            _ => return Err(Error::Unsupported("scope key")),
        }
    }
    if states
        .values()
        .any(|s| s.locked && s.last_undo != Some(i64::MAX as u64))
    {
        return Err(Error::Invalid("missing undo task"));
    }

    // Consume the journal only from this reader's private copy. Replay is
    // the final mutation of Entries; the on-disk files are never opened for writing.
    let mut dropped = BTreeSet::new();
    for (task, cleanup) in tasks {
        let Some((seq, Some(data))) = entries.rows.remove(&task) else {
            return Err(Error::Invalid("missing scope task"));
        };
        match change(&data, cleanup)? {
            Change::Restore(k, v) => {
                entries.rows.insert(k.to_vec(), (seq, Some(v.to_vec())));
            }
            Change::Remove(k) => {
                entries.rows.remove(k);
            }
            Change::DropDatabase(db) => {
                dropped.insert(db);
            }
        }
    }
    if !dropped.is_empty() {
        entries.rows.retain(|raw, _| {
            !key::prefix(&mut Cursor(raw)).is_ok_and(|(db, _, _)| dropped.contains(&db))
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    const KEY: &[u8] = b"\0\x01\0\0\x04";
    fn profile(meta: &[u8]) -> Entries {
        let mut e = Entries::default();
        e.rows
            .insert([PREFIX, b"\x01\x07"].concat(), (10, Some(meta.to_vec())));
        e.rows.insert(KEY.to_vec(), (11, Some(vec![3])));
        e
    }
    fn task(e: &mut Entries, n: u64, cleanup: bool, data: &[u8]) {
        let seq = (i64::MAX as u64 - n).to_be_bytes();
        let k = [PREFIX, &[2, 7, cleanup as u8], &seq].concat();
        e.rows.insert(k, (12 + n, Some(data.to_vec())));
    }
    #[test]
    fn in_flight_writes_are_undone_in_reverse_order() {
        let mut e = profile(&[10, 0]);
        task(
            &mut e,
            0,
            false,
            b"\x0a\x0a\x0a\x05\0\x01\0\0\x04\x12\x01\x01",
        );
        task(
            &mut e,
            1,
            false,
            b"\x0a\x0a\x0a\x05\0\x01\0\0\x04\x12\x01\x02",
        );
        recover(&mut e).unwrap();
        assert_eq!(e.rows[KEY].1, Some(vec![1]));
    }
    #[test]
    fn commit_point_stops_undo_and_releases_cleanup() {
        for (meta, present) in [(&[10, 0][..], false), (&[][..], true), (&[16, 1][..], true)] {
            let mut e = profile(meta);
            task(&mut e, 0, false, b"\x12\x07\x0a\x05\0\x01\0\0\x04");
            recover(&mut e).unwrap();
            assert_eq!(e.rows.contains_key(KEY), present);
        }
        let mut e = profile(&[]);
        task(
            &mut e,
            0,
            true,
            b"\x12\x0e\x0a\x05\0\x01\0\0\0\x12\x05\0\x02\0\0\0",
        );
        recover(&mut e).unwrap();
        assert!(!e.rows.contains_key(KEY));
    }
    #[test]
    fn truncated_or_gapped_undo_is_never_complete() {
        for (counter, bytes) in [
            (0, &[10, 12, 10][..]),
            (1, &b"\x12\x07\x0a\x05\0\x01\0\0\x04"[..]),
        ] {
            let mut e = profile(&[10, 0]);
            task(&mut e, counter, false, bytes);
            assert!(recover(&mut e).is_err());
        }
    }
}
