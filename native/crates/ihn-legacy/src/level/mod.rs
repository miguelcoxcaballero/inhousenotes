//! LevelDB checksums cover type+data in the log, data+type in tables.
const TABLE: [u32; 256] = {
    let mut table = [0; 256];
    let mut i = 0;
    while i < 256 {
        let mut x = i as u32;
        let mut j = 0;
        while j < 8 {
            x = (x >> 1) ^ if x & 1 == 0 { 0 } else { 0x82f63b78 };
            j += 1;
        }
        table[i] = x;
        i += 1;
    }
    table
};

fn checksum(bytes: &[u8]) -> u32 {
    let crc = !bytes.iter().fold(!0u32, |acc, &b| {
        (acc >> 8) ^ TABLE[(acc as u8 ^ b) as usize]
    });
    crc.rotate_right(15).wrapping_add(0xa282ead8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc32c_check_vector() {
        // A Chromium IndexedDB MANIFEST header covers type + VersionEdit only.
        assert_eq!(
            checksum(b"\x01\x01\x08idb_cmp1\x02\x00\x03\x02\x04\x00"),
            0xee8ed6e4
        );
        assert_eq!(
            checksum(b"123456789")
                .wrapping_sub(0xa282ead8)
                .rotate_left(15),
            0xe3069283
        );
    }
}

mod log;
mod manifest;
mod table;

use crate::{Error, Result};
use std::collections::BTreeMap;

const MAX_BLOCK: usize = 64 * 1024 * 1024;
const MAX_RESIDENT: usize = 256 * 1024 * 1024;

/// Retain tombstones during the merge. Neither the file number nor the order
/// of keys *within* a table tells which put/delete is the newest.
#[derive(Default)]
pub(super) struct Entries {
    pub rows: BTreeMap<Vec<u8>, (u64, Option<Vec<u8>>)>,
    bytes: usize,
}

impl Entries {
    fn put(&mut self, seq: u64, key: &[u8], value: Option<&[u8]>) -> Result<()> {
        let n = value.map_or(0, <[u8]>::len);
        if key.len() > MAX_BLOCK || n > MAX_BLOCK {
            return Err(Error::Limit("entry size"));
        }
        let cost = if let Some((existing, old)) = self.rows.get(key) {
            if *existing > seq {
                return Ok(());
            }
            if *existing == seq {
                return if old.as_deref() == value {
                    Ok(())
                } else {
                    Err(Error::Invalid("conflicting sequence"))
                };
            }
            self.bytes - old.as_ref().map_or(0, Vec::len)
        } else {
            // Include the owned key and the tree's bookkeeping, even on a deletion.
            self.bytes + key.len() + 96
        };
        if cost + n > MAX_RESIDENT {
            return Err(Error::Limit("profile data"));
        }
        self.rows
            .insert(key.to_vec(), (seq, value.map(<[u8]>::to_vec)));
        self.bytes = cost + n;
        Ok(())
    }
}

#[cfg(test)]
mod test_util {
    pub fn physical(kind: u8, data: &[u8]) -> Vec<u8> {
        let mut out = vec![0; 4];
        out.extend_from_slice(&(data.len() as u16).to_le_bytes());
        out.push(kind);
        out.extend_from_slice(data);
        let crc = super::checksum(&out[6..]);
        out[..4].copy_from_slice(&crc.to_le_bytes());
        out
    }
}

pub(super) fn uncompress(bytes: &[u8]) -> Result<Vec<u8>> {
    let bad = Error::Invalid("snappy");
    let n = snap::raw::decompress_len(bytes).map_err(|_| bad)?;
    if n > MAX_BLOCK || n > bytes.len().saturating_mul(64) {
        return Err(Error::Limit("snappy output"));
    }
    snap::raw::Decoder::new()
        .decompress_vec(bytes)
        .map_err(|_| bad)
}

/// Read immutable files only. The caller has validated the directory. A
/// damaged manifest permits salvage, never a successful migration.
pub(super) fn read(dir: &std::path::Path, issues: &mut Vec<Error>) -> Result<Entries> {
    use crate::{regular, report};
    let mut files = BTreeMap::new();
    for file in std::fs::read_dir(dir)? {
        let name = file?.file_name();
        let Some((number, extension)) = name.to_str().and_then(|s| s.split_once('.')) else {
            continue;
        };
        if !matches!(extension, "log" | "ldb" | "sst")
            || !number.bytes().all(|b| b.is_ascii_digit())
        {
            continue;
        }
        let Ok(id) = number.parse::<u64>() else {
            continue;
        };
        let is_table = extension != "log";
        if files.insert((is_table, id), dir.join(name)).is_some() {
            report(issues, Error::Invalid("duplicate LevelDB filename"));
        }
    }

    let live = match manifest::Manifest::read(dir) {
        Ok(m) => Some(m),
        Err(e) => {
            report(issues, e);
            None
        }
    };
    if let Some(m) = &live {
        if m.tables.keys().any(|id| !files.contains_key(&(true, *id))) {
            report(issues, Error::Invalid("missing live table"));
        }
        // The initial Chromium manifest can say log 0 even after records
        // have been flushed to 000003.log. No WAL and no table must not be
        // mistaken for a fresh empty profile after a failed file copy.
        if (m.min_log != 0 && !files.contains_key(&(false, m.min_log)))
            || (m.min_log == 0 && m.tables.is_empty() && !files.keys().any(|(table, _)| !table))
        {
            report(issues, Error::Invalid("missing active log"));
        }
    }
    let mut entries = Entries::default();
    let newest_log = files
        .keys()
        .rev()
        .find_map(|&(table, id)| (!table).then_some(id));
    for ((is_table, id), path) in files {
        if let Some(m) = &live {
            if is_table {
                if !m.tables.contains_key(&id) {
                    continue;
                }
            } else if id < m.min_log && id != m.prev_log {
                continue;
            }
        }
        let result = regular(&path).and_then(|file| {
            if is_table {
                table::read(
                    file,
                    live.as_ref().and_then(|m| m.tables.get(&id).copied()),
                    &mut entries,
                    issues,
                )
            } else {
                let tail = if newest_log == Some(id) {
                    log::Tail::Writable
                } else {
                    log::Tail::Sealed
                };
                log::records(file, tail, issues, |data| log::apply(data, &mut entries))
            }
        });
        if let Err(e) = result {
            report(issues, e);
        }
    }
    Ok(entries)
}

#[cfg(test)]
mod file_tests {
    use super::{read, test_util::physical};
    use crate::{read_profile, Error, APP, SHELL};
    use std::{fs, path::Path};

    fn test_dir(name: &str, body: impl FnOnce(&Path)) {
        let root = std::env::temp_dir().join(format!(
            "ihn-legacy-{}-{}-{}",
            name,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        body(&root);
        fs::remove_dir_all(&root).unwrap();
    }
    fn create(dir: &Path) {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join("CURRENT"), b"MANIFEST-000002\n").unwrap();
        fs::write(
            dir.join("MANIFEST-000002"),
            physical(
                1,
                b"\x01\x1aleveldb.BytewiseComparator\x02\x04\x03\x07\x04\x03\x09\x02",
            ),
        )
        .unwrap();
    }

    fn item(n: u64, origin: &str, key: &str, value: Option<&str>) -> Vec<u8> {
        let mut batch = n.to_le_bytes().to_vec();
        batch.extend(1u32.to_le_bytes());
        let k = format!("_{origin}\0\x01{key}");
        batch.extend([value.is_some() as u8, k.len() as u8]);
        batch.extend(k.as_bytes());
        if let Some(v) = value {
            batch.push((v.len() + 1) as u8);
            batch.push(1);
            batch.extend(v.as_bytes());
        }
        physical(1, &batch)
    }

    #[test]
    fn unrelated_default_directory_cannot_hide_a_flat_profile() {
        test_dir("flat", |root| {
            let storage = root.join("Local Storage/leveldb");
            create(&storage);
            let log = item(7, APP, "ink-color", Some("blue"));
            fs::write(storage.join("000004.log"), &log).unwrap();
            fs::create_dir_all(root.join("Default/Cache")).unwrap();
            let p = read_profile(root).unwrap();
            assert!(p.is_complete());
            assert_eq!(
                p.local_storage
                    .get(APP)
                    .and_then(|s| s.get("ink-color"))
                    .map(String::as_str),
                Some("blue")
            );
            assert_eq!(fs::read(storage.join("000004.log")).unwrap(), log);
            assert!(!storage.join("LOCK").exists());
            assert!(!root.join("Default/Local Storage").exists());
        });
    }

    #[test]
    fn nested_scaffolding_does_not_hide_flat_data() {
        test_dir("storage-directories", |root| {
            let outer = root.join("Local Storage/leveldb");
            create(&outer);
            let log = item(7, APP, "ink-color", Some("blue"));
            fs::write(outer.join("000004.log"), &log).unwrap();
            let inner = root.join("Default");
            let unrelated = inner.join("IndexedDB/https_example.org_0.indexeddb.leveldb");
            create(&unrelated);
            fs::write(
                unrelated.join("000004.log"),
                item(8, APP, "ink-color", Some("wrong")),
            )
            .unwrap();
            for name in [
                "IndexedDB/https_localhost_0",
                "IndexedDB/https_inhousenotes.com_0.indexeddb.blob",
                "IndexedDB/https_inhousenotes.com_0.indexeddb.leveldb",
                "Local Storage/leveldb",
            ] {
                fs::create_dir_all(inner.join(name)).unwrap();
                let p = read_profile(root).unwrap();
                assert!(p.is_complete());
                assert_eq!(
                    p.local_storage
                        .get(APP)
                        .and_then(|r| r.get("ink-color"))
                        .map(String::as_str),
                    Some("blue")
                );
                assert_eq!(fs::read(outer.join("000004.log")).unwrap(), log);
            }
        });
    }

    #[test]
    fn empty_nested_database_with_manifest_wins_over_stale_flat_data() {
        test_dir("empty-db", |root| {
            let outer = root.join("Local Storage/leveldb");
            create(&outer);
            fs::write(
                outer.join("000004.log"),
                item(7, APP, "drive-hint-email", Some("old@example.test")),
            )
            .unwrap();
            let inner = root.join("Default/Local Storage/leveldb");
            create(&inner);
            fs::write(inner.join("000004.log"), []).unwrap();
            let p = read_profile(root).unwrap();
            assert!(p.is_complete() && p.local_storage.is_empty());
            fs::remove_file(inner.join("000004.log")).unwrap();
            let partial = read_profile(root).unwrap();
            assert!(!partial.is_complete() && partial.local_storage.is_empty());
        });
    }

    #[test]
    fn default_profile_never_borrows_a_flat_session() {
        test_dir("separate-layouts", |root| {
            let old = root.join("Local Storage/leveldb");
            let current = root.join("Default/Local Storage/leveldb");
            create(&old);
            create(&current);
            fs::write(
                old.join("000004.log"),
                item(10, APP, "drive-hint-email", Some("old@example.test")),
            )
            .unwrap();
            fs::write(
                current.join("000004.log"),
                item(4, APP, "ink-color", Some("blue")),
            )
            .unwrap();
            let p = read_profile(root).unwrap();
            assert!(p.is_complete());
            assert_eq!(p.local_storage[APP].len(), 1);
            assert_eq!(p.local_storage[APP]["ink-color"], "blue");
            assert!(!p.local_storage[APP].contains_key("drive-hint-email"));
            assert!(!old.join("LOCK").exists());
            assert!(!current.join("LOCK").exists());
        });
    }

    #[test]
    fn selects_only_live_files_origins_and_latest_sequences() {
        test_dir("storage", |root| {
            let dir = root.join("Default/Local Storage/leveldb");
            create(&dir);
            // The manifest keeps log 2 and logs >= 4. Log 3 and table 5
            // are no longer live, even when their bytes are still present.
            fs::write(
                dir.join("000002.log"),
                item(2, SHELL, "shared", Some("shell")),
            )
            .unwrap();
            fs::write(
                dir.join("000003.log"),
                item(3, SHELL, "obsolete", Some("never")),
            )
            .unwrap();
            fs::write(dir.join("000005.ldb"), b"not a table").unwrap();
            let data = [
                item(4, APP, "shared", Some("new")),
                item(5, APP, "deleted", None),
                item(
                    6,
                    "https://inhousenotes.com.attacker",
                    "alien",
                    Some("never"),
                ),
            ]
            .concat();
            fs::write(dir.join("000004.log"), &data).unwrap();
            fs::write(
                dir.join("000006.log"),
                [
                    item(1, APP, "shared", Some("old")),
                    item(3, APP, "deleted", Some("old")),
                ]
                .concat(),
            )
            .unwrap();
            for location in [root.to_owned(), root.join("Default")] {
                let p = read_profile(&location).unwrap();
                assert_eq!(p.local_storage.len(), 2);
                assert_eq!(p.local_storage[APP].len(), 1);
                assert_eq!(p.local_storage[APP]["shared"], "new");
                assert_eq!(p.local_storage[SHELL].len(), 1);
                assert_eq!(p.local_storage[SHELL]["shared"], "shell");
            }
            assert_eq!(fs::read(dir.join("000004.log")).unwrap(), data);
            assert!(!dir.join("LOCK").exists());
        });
    }

    #[test]
    fn missing_tables_or_unsafe_current_prevent_success() {
        test_dir("manifest", |dir| {
            create(dir);
            let mut issues = vec![];
            read(dir, &mut issues).unwrap();
            assert!(issues.contains(&Error::Invalid("missing active log")));
            fs::write(dir.join("CURRENT"), b"MANIFEST-../outside\n").unwrap();
            fs::write(dir.join("000004.log"), item(4, APP, "k", Some("v"))).unwrap();
            let mut issues = vec![];
            let entries = read(dir, &mut issues).unwrap();
            assert!(!issues.is_empty());
            assert_eq!(entries.rows.len(), 1);
        });
    }

    #[test]
    fn current_manifest_and_wal_keep_the_last_complete_record() {
        test_dir("interrupted", |root| {
            let dir = root.join("Local Storage/leveldb");
            create(&dir);
            let name = dir.join("MANIFEST-000002");
            let mut manifest = fs::read(&name).unwrap();
            let mut edit = physical(1, b"\x02\x09");
            edit.pop();
            manifest.extend(edit);
            fs::write(&name, manifest).unwrap();
            let mut data = item(5, APP, "key", Some("saved"));
            let mut tail = item(6, APP, "key", Some("in progress"));
            tail.pop();
            data.extend(tail);
            fs::write(dir.join("000004.log"), &data).unwrap();
            let p = read_profile(root).unwrap();
            assert!(p.is_complete(), "{:?}", p.issues);
            assert_eq!(&p.local_storage[APP]["key"], "saved");
            fs::write(dir.join("000005.log"), item(7, APP, "other", Some("safe"))).unwrap();
            let p = read_profile(root).unwrap();
            assert!(!p.is_complete());
            assert_eq!(&p.local_storage[APP]["other"], "safe");
        });
    }

    #[test]
    fn lost_initial_log_never_looks_like_a_new_install() {
        test_dir("initial-log", |dir| {
            create(dir);
            fs::write(
                dir.join("MANIFEST-000002"),
                physical(1, b"\x01\x08idb_cmp1\x02\x00\x03\x02\x04\x00"),
            )
            .unwrap();
            let mut issues = vec![];
            read(dir, &mut issues).unwrap();
            assert!(issues.contains(&Error::Invalid("missing active log")));
        });
    }

    #[cfg(unix)]
    #[test]
    fn refuses_linked_directories_and_logs() {
        test_dir("links", |root| {
            let dir = root.join("Local Storage/leveldb");
            create(&dir);
            std::os::unix::fs::symlink("CURRENT", dir.join("000004.log")).unwrap();
            assert!(read_profile(root)
                .unwrap()
                .issues
                .contains(&Error::Invalid("profile file")));
            std::os::unix::fs::symlink(&dir, root.join("Default")).unwrap();
            assert!(read_profile(root).is_err());
        });
    }

    #[cfg(unix)]
    #[test]
    fn unsafe_nested_storage_never_selects_an_old_session() {
        test_dir("nested-link", |root| {
            let dir = root.join("Local Storage/leveldb");
            create(&dir);
            fs::write(
                dir.join("000004.log"),
                item(6, APP, "drive-hint-email", Some("old@example.test")),
            )
            .unwrap();
            fs::create_dir(root.join("Default")).unwrap();
            std::os::unix::fs::symlink(&dir, root.join("Default/IndexedDB")).unwrap();
            let p = read_profile(root).unwrap();
            assert!(p.issues.contains(&Error::Invalid("profile subdirectory")));
            assert!(p.local_storage.is_empty());
            assert!(!dir.join("LOCK").exists());
        });
    }

    #[test]
    fn local_storage_bad_value_is_attributable_even_when_repeated() {
        test_dir("local-issues", |root| {
            let dir = root.join("Local Storage/leveldb");
            create(&dir);
            let mut wal = item(5, APP, "kept", Some("saved"));
            for i in 0..180 {
                let key = format!("bad-{i}");
                let mut row = item(6 + i, APP, &key, Some("x"));
                let at = if i == 0 {
                    7 + 12 + 2 + 1 + APP.len() + 1
                } else {
                    row.len() - 2
                };
                row[at] = 2; // unsupported encoding, but a checksum-valid batch
                wal.extend(physical(1, &row[7..]));
            }
            fs::write(dir.join("000004.log"), wal).unwrap();
            let p = read_profile(root).unwrap();
            assert!(p.issues.is_empty());
            assert!(!p.is_complete());
            assert_eq!(p.unread_local.len(), 180);
            assert!(p
                .unread_local
                .contains(&(APP.to_owned(), Some("bad-179".into()))));
            assert!(p.unread_local.contains(&(APP.to_owned(), None)));
            assert_eq!(&p.local_storage[APP]["kept"], "saved");
        });
    }
}
