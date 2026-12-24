//! Decode one first-party Chromium backing store at a time. Database names
//! are catalog entries: a record on its own must never revive a deleted DB.
mod external;
mod key;
mod v8;

use crate::{
    bytes::Cursor, directory, level, report, Database, Error, KeyPath, Profile, Record, Result,
    Store, Value, APP, SHELL,
};
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Default)]
struct Catalog<'a> {
    schema: Option<u64>,
    databases: BTreeMap<u64, DbInfo<'a>>,
}

#[derive(Default)]
struct DbInfo<'a> {
    name: Option<String>,
    version: Option<u64>,
    latest: u64,
    stores: BTreeMap<u64, StoreInfo<'a>>,
}

#[derive(Default)]
struct StoreInfo<'a> {
    name: Option<String>,
    path: Option<KeyPath>,
    has_path: Option<bool>,
    auto: Option<bool>,
    next: Option<u64>,
    rows: BTreeMap<&'a [u8], Row<'a>>,
}

#[derive(Default)]
struct Row<'a> {
    data: Option<&'a [u8]>,
    exists: Option<&'a [u8]>,
    blobs: Option<&'a [u8]>,
}

impl<'a> Catalog<'a> {
    fn add(
        &mut self,
        identifier: &str,
        raw: &'a [u8],
        seq: u64,
        value: Option<&'a [u8]>,
    ) -> Result<()> {
        let mut r = Cursor(raw);
        let (db, store, index) = key::prefix(&mut r)?;
        if db == 0 {
            let Some(data) = value else {
                return Ok(());
            };
            match r.byte()? {
                0 => self.schema = Some(key::int(data)?),
                201 => {
                    let origin = key::sized(&mut r)?;
                    if origin.strip_suffix("@1").unwrap_or(&origin) != identifier {
                        return Err(Error::Invalid("catalog origin"));
                    }
                    let name = key::sized(&mut r)?;
                    r.finish()?;
                    let id = key::int(data)?;
                    if id == 0 {
                        return Err(Error::Invalid("database id"));
                    }
                    let info = self.databases.entry(id).or_default();
                    info.latest = info.latest.max(seq);
                    if info.name.replace(name).is_some() {
                        return Err(Error::Invalid("duplicate database id"));
                    }
                }
                // A scope with locks is still open. Do not silently import
                // uncommitted changes if the previous process was killed.
                50 if r.0.first() == Some(&1) && data.first() == Some(&0x0a) => {
                    return Err(Error::Unsupported("pending IndexedDB rollback"));
                }
                _ => {}
            }
            return Ok(());
        }
        let info = self.databases.entry(db).or_default();
        info.latest = info.latest.max(seq);
        let Some(data) = value else {
            return Ok(());
        };
        if store == 0 {
            match r.byte()? {
                4 => {
                    let mut version = Cursor(data);
                    info.version = Some(version.var()?);
                    version.finish()?;
                }
                50 => {
                    let id = r.var()?;
                    let field = r.byte()?;
                    r.finish()?;
                    let def = info.stores.entry(id).or_default();
                    match field {
                        0 => def.name = Some(key::string(data)?),
                        1 => def.path = Some(key::path(data)?),
                        2 => def.auto = Some(boolean(data)?),
                        6 => def.has_path = Some(boolean(data)?),
                        7 => def.next = Some(key::int(data)?),
                        _ => {}
                    }
                }
                _ => {}
            }
        } else if (1..=3).contains(&index) {
            let row = info
                .stores
                .entry(store)
                .or_default()
                .rows
                .entry(r.0)
                .or_default();
            let slot = match index {
                1 => &mut row.data,
                2 => &mut row.exists,
                _ => &mut row.blobs,
            };
            if slot.replace(data).is_some() {
                return Err(Error::Invalid("ambiguous IndexedDB record"));
            }
        }
        Ok(())
    }
}

fn boolean(data: &[u8]) -> Result<bool> {
    match key::int(data)? {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(Error::Invalid("metadata bool")),
    }
}

impl Row<'_> {
    fn record(
        self,
        raw_key: &[u8],
        schema: u64,
        db: u64,
        base: &Path,
        profile: &mut Profile,
    ) -> Result<Record> {
        let key = key::decode(raw_key)?;
        let mut data = Cursor(self.data.ok_or(Error::Invalid("missing record data"))?);
        let version = data.var()?;
        if self.exists.and_then(|b| key::int(b).ok()) != Some(version) {
            report(
                &mut profile.issues,
                Error::Invalid("record version mismatch"),
            );
        }
        let mut files = external::blobs(base, db, self.blobs.unwrap_or_default(), schema)?;
        let body = external::unwrap(data.0, &mut files)?;
        let first =
            u32::try_from(profile.blobs.len()).map_err(|_| Error::Limit("profile blobs"))?;
        let value = v8::decode(&body, &files, first)?;
        profile.blobs.append(&mut files);
        Ok(Record { key, value })
    }
}

// Blink serializes before the key generator runs. An inline generated key
// therefore lives in the primary key, not necessarily in the stored value.
// Mirror what IDBObjectStore.get()/openCursor() exposes to the web host.
fn inject_generated(value: &mut Value, path: &str, key: &Value) -> Result<()> {
    let mut at = value;
    let mut parts = path.split('.').peekable();
    for depth in 0..=90 {
        let field = parts.next().ok_or(Error::Invalid("generated key path"))?;
        if field.is_empty() || depth >= 90 {
            return Err(Error::Invalid("generated key path"));
        }
        let Value::Obj(fields) = at else {
            return Err(Error::Invalid("generated key parent"));
        };
        let existing = fields.iter().position(|(name, _)| name == field);
        if parts.peek().is_none() {
            if let Some(i) = existing {
                if !key::compare(&fields[i].1, key).is_eq() {
                    return Err(Error::Invalid("conflicting inline key"));
                }
            } else {
                fields.push((field.to_owned(), key.clone()));
            }
            return Ok(());
        }
        let index = existing.unwrap_or_else(|| {
            fields.push((field.to_owned(), Value::Obj(vec![])));
            fields.len() - 1
        });
        at = &mut fields[index].1;
    }
    Err(Error::Limit("generated key path"))
}

impl StoreInfo<'_> {
    fn decode(self, db: u64, schema: u64, base: &Path, profile: &mut Profile) -> Result<Store> {
        let name = self.name.ok_or(Error::Invalid("missing store name"))?;
        let key_path = match (self.path, self.has_path) {
            (Some(KeyPath::String(s)), Some(false)) if s.is_empty() => KeyPath::None,
            (Some(path), present) if present.is_none_or(|b| b != matches!(path, KeyPath::None)) => {
                path
            }
            _ => return Err(Error::Invalid("store key path")),
        };
        let auto_increment = self.auto.ok_or(Error::Invalid("store auto increment"))?;
        let mut records = vec![];
        let mut next_key = self.next.unwrap_or(1);
        for (encoded, row) in self.rows {
            match row.record(encoded, schema, db, base, profile) {
                Ok(mut record) => {
                    if let (true, KeyPath::String(path)) = (auto_increment, &key_path) {
                        if let Err(e) = inject_generated(&mut record.value, path, &record.key) {
                            report(&mut profile.issues, e);
                            continue;
                        }
                    }
                    if self.next.is_none() && auto_increment {
                        if let Value::Num(n) = record.key {
                            next_key = next_key.max((n as u64).saturating_add(1));
                        }
                    }
                    records.push(record);
                }
                Err(e) => report(&mut profile.issues, e),
            }
        }
        records.sort_unstable_by(|a, b| key::compare(&a.key, &b.key));
        if records
            .windows(2)
            .any(|p| key::compare(&p[0].key, &p[1].key).is_eq())
        {
            report(&mut profile.issues, Error::Invalid("duplicate primary key"));
        }
        Ok(Store {
            name,
            key_path,
            auto_increment,
            next_key,
            records,
        })
    }
}

fn origin(dir: &Path, origin: &str, identifier: &str, p: &mut Profile) -> Result<()> {
    let sqlite = dir.join(identifier);
    if directory(&sqlite)? && sqlite.read_dir()?.next().is_some() {
        report(&mut p.issues, Error::Unsupported("SQLite IndexedDB"));
    }
    let db_dir = dir.join(format!("{identifier}.indexeddb.leveldb"));
    let base = dir.join(format!("{identifier}.indexeddb.blob"));
    if !directory(&db_dir)? {
        if directory(&base)? && base.read_dir()?.next().is_some() {
            report(&mut p.issues, Error::Invalid("orphan blob directory"));
        }
        return Ok(());
    }
    let entries = level::read(&db_dir, &mut p.issues)?;
    let mut catalog = Catalog::default();
    for (key, (seq, value)) in &entries.rows {
        if let Err(e) = catalog.add(identifier, key, *seq, value.as_deref()) {
            report(&mut p.issues, e);
        }
    }
    let schema = catalog.schema.unwrap_or(0);
    if !(3..=5).contains(&schema) && !catalog.databases.is_empty() {
        report(&mut p.issues, Error::Unsupported("IndexedDB schema"));
    }
    for (id, info) in catalog.databases {
        let Some(name) = info.name else {
            if info.version.is_some() || !info.stores.is_empty() {
                report(&mut p.issues, Error::Invalid("missing catalog entry"));
            }
            continue;
        };
        let Some(version) = info.version else {
            report(&mut p.issues, Error::Invalid("missing database version"));
            continue;
        };
        if version == 0 {
            continue;
        } // never completed its initial upgrade
        let mut stores = vec![];
        for def in info.stores.into_values() {
            match def.decode(id, schema, &base, p) {
                Ok(store) => stores.push(store),
                Err(e) => report(&mut p.issues, e),
            }
        }
        stores.sort_unstable_by(|a, b| a.name.encode_utf16().cmp(b.name.encode_utf16()));
        p.databases.push(Database {
            origin: origin.to_owned(),
            name,
            version,
            last_sequence: info.latest,
            stores,
        });
    }
    Ok(())
}

pub(super) fn load(root: &Path, p: &mut Profile) -> Result<()> {
    let dir = root.join("IndexedDB");
    if !directory(&dir)? {
        return Ok(());
    }
    for (url, identifier) in [
        (APP, "https_inhousenotes.com_0"),
        (SHELL, "https_localhost_0"),
    ] {
        if let Err(e) = origin(&dir, url, identifier, p) {
            report(&mut p.issues, e);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inline_key_created_only_if_absent() {
        let mut v = Value::obj([("v", Value::Null)]);
        let key = Value::Num(7.);
        inject_generated(&mut v, "a.id", &key).unwrap();
        assert_eq!(v.get("a").get("id"), &key);
        let before = v.clone();
        inject_generated(&mut v, "a.id", &key).unwrap();
        assert!(inject_generated(&mut v, "a.id", &Value::Num(8.)).is_err());
        assert_eq!(v, before);
    }
}
