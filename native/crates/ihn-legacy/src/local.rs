//! localStorage LevelDB user keys are '_' + serialized storage key + NUL
//! + encoded DOMString. Match the complete first-party storage key.
use crate::{directory, level, report, Error, Profile, Result, APP, SHELL};
use std::path::Path;

fn string(bytes: &[u8]) -> Result<String> {
    match bytes.split_first() {
        Some((1, body)) => Ok(body.iter().copied().map(char::from).collect()),
        Some((0, body)) => crate::bytes::utf16(body, u16::from_le_bytes),
        _ => Err(Error::Invalid("localStorage encoding")),
    }
}

pub(super) fn pre_leveldb(name: &str) -> bool {
    crate::ORIGINS.iter().any(|(_, id)| {
        name.strip_prefix(id)
            .is_some_and(|ext| ext.starts_with('.'))
    })
}

pub(super) fn load(root: &Path, p: &mut Profile) -> Result<()> {
    let dir = root.join("Local Storage");
    if !directory(&dir)? {
        return Ok(());
    }
    let db = dir.join("leveldb");
    if !directory(&db)? {
        for entry in dir.read_dir()? {
            let name = entry?.file_name();
            if name.to_str().is_some_and(pre_leveldb) {
                report(
                    &mut p.issues,
                    Error::Unsupported("pre-LevelDB localStorage"),
                );
            }
        }
        return Ok(());
    }

    let entries = level::read(&db, &mut p.issues)?;
    let mut duplicates = std::collections::BTreeSet::new();
    for (key, (_, value)) in entries.rows {
        let Some(value) = value else { continue };
        let Some(key) = key.strip_prefix(b"_") else {
            continue;
        };
        let Some(i) = key.iter().position(|&b| b == 0) else {
            continue;
        };
        let Some(origin) = [APP, SHELL]
            .into_iter()
            .find(|url| url.as_bytes() == &key[..i])
        else {
            continue;
        };
        let k = string(&key[i + 1..]).ok();
        match (k, string(&value)) {
            (Some(k), Ok(v)) => {
                use std::collections::btree_map::Entry;
                let storage = p.local_storage.entry(origin.to_owned()).or_default();
                if duplicates.contains(&(origin, k.clone())) {
                    p.unread_local.push((origin.to_owned(), Some(k)));
                    continue;
                }
                match storage.entry(k) {
                    Entry::Vacant(slot) => {
                        slot.insert(v);
                    }
                    Entry::Occupied(slot) => {
                        let (key, _) = slot.remove_entry();
                        duplicates.insert((origin, key.clone()));
                        p.unread_local.push((origin.to_owned(), Some(key.clone())));
                        p.unread_local.push((origin.to_owned(), Some(key)));
                    }
                }
            }
            (key, _) => p.unread_local.push((origin.to_owned(), key)),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn latin1_and_utf16() {
        assert_eq!(string(&[1, b'A', 0xf3]).unwrap(), "Aó");
        assert_eq!(string(&[0, 0x3c, 0xd8, 0x35, 0xdf]).unwrap(), "🌵");
        assert_eq!(string(&[1]).unwrap(), "");
        assert!(string(&[0, 0xd8]).is_err());
        assert_eq!(string(&[0, 0x3c, 0xd8]).unwrap(), "�");
        assert_eq!(string(&[0, 0, 0xdc, b'A', 0, 0, 0xd8]).unwrap(), "�A�");
        assert!(string(&[2]).is_err());
    }
}
