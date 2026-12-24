//! Decode one first-party Chromium backing store at a time. Database names
//! are catalog entries: a record on its own must never revive a deleted DB.
mod external;
mod key;
mod scope;
mod sqlite;
mod v8;

use crate::{
    bytes::Cursor, directory, level, report, Database, Error, KeyPath, Profile, Record, Result,
    Store, Unread, Value, APP, SHELL,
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
    invalid: Option<Error>,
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
                    if let Err(e) = def.metadata(field, data) {
                        def.invalid = Some(e);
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

struct Source<'a> {
    origin: &'a str,
    database: &'a str,
    db_id: u64,
    schema: u64,
    base: &'a Path,
}

impl Source<'_> {
    fn unread(&self, p: &mut Profile, store: Option<&str>, key: Option<Value>) {
        p.unread.push(Unread {
            origin: self.origin.to_owned(),
            database: self.database.to_owned(),
            store: store.map(str::to_owned),
            key,
        });
    }
}

impl Row<'_> {
    fn value(
        self,
        source: &Source<'_>,
        decoder: &mut v8::Decoder,
        first: usize,
    ) -> Result<(Value, Vec<crate::Blob>)> {
        let mut data = Cursor(self.data.ok_or(Error::Invalid("missing record data"))?);
        let version = data.var()?;
        if self.exists.and_then(|b| key::int(b).ok()) != Some(version) {
            return Err(Error::Invalid("record version mismatch"));
        }
        let mut files = external::blobs(
            source.base,
            source.db_id,
            self.blobs.unwrap_or_default(),
            source.schema,
        )?;
        let body = external::unwrap(data.0, &mut files)?;
        let first = u32::try_from(first).map_err(|_| Error::Limit("profile blobs"))?;
        let value = decoder.decode(&body, &files, first)?;
        Ok((value, files))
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
    fn metadata(&mut self, field: u8, data: &[u8]) -> Result<()> {
        match field {
            0 => self.name = Some(key::string(data)?),
            1 => self.path = Some(key::path(data)?),
            2 => self.auto = Some(boolean(data)?),
            6 => self.has_path = Some(boolean(data)?),
            7 => self.next = Some(key::int(data)?),
            _ => {}
        }
        Ok(())
    }

    fn descriptor(&mut self) -> Result<Store> {
        if let Some(e) = self.invalid {
            return Err(e);
        }
        let key_path = match (self.path.take(), self.has_path) {
            (Some(KeyPath::String(s)), Some(false)) if s.is_empty() => KeyPath::None,
            (Some(path), present) if present.is_none_or(|b| b != matches!(path, KeyPath::None)) => {
                path
            }
            _ => return Err(Error::Invalid("store key path")),
        };
        let auto_increment = self.auto.ok_or(Error::Invalid("store auto increment"))?;
        let name = self
            .name
            .take()
            .ok_or(Error::Invalid("missing store name"))?;
        Ok(Store {
            name,
            key_path,
            auto_increment,
            next_key: self.next.unwrap_or(1),
            records: vec![],
        })
    }

    fn decode(
        mut self,
        source: &Source<'_>,
        profile: &mut Profile,
        decoder: &mut v8::Decoder,
    ) -> Option<Store> {
        let mut store = match self.descriptor() {
            Ok(store) => store,
            Err(e) => {
                if self.rows.is_empty() {
                    report(&mut profile.issues, e);
                }
                for raw in self.rows.keys() {
                    source.unread(profile, self.name.as_deref(), key::decode(raw).ok());
                }
                return None;
            }
        };
        let name = Some(store.name.as_str());
        // Sort decoded keys before materializing values. If two corrupt keys
        // normalize to the same JS key, neither can safely overwrite the other.
        let mut rows = vec![];
        for (encoded, row) in self.rows {
            match key::decode(encoded) {
                Ok(key) => rows.push((key, row)),
                Err(_) => source.unread(profile, name, None),
            }
        }
        rows.sort_unstable_by(|a, b| key::compare(&a.0, &b.0));
        let mut rows = rows.into_iter().peekable();
        while let Some((key, row)) = rows.next() {
            if rows
                .peek()
                .is_some_and(|(next, _)| key::compare(&key, next).is_eq())
            {
                while let Some((duplicate, _)) =
                    rows.next_if(|(next, _)| key::compare(&key, next).is_eq())
                {
                    source.unread(profile, name, Some(duplicate));
                }
                source.unread(profile, name, Some(key));
                continue;
            }
            if self.next.is_none() && store.auto_increment {
                if let Value::Num(n) = key {
                    store.next_key = store.next_key.max((n as u64).saturating_add(1));
                }
            }
            let Ok((mut value, mut files)) = row.value(source, decoder, profile.blobs.len()) else {
                source.unread(profile, name, Some(key));
                continue;
            };
            if let (true, KeyPath::String(path)) = (store.auto_increment, &store.key_path) {
                if inject_generated(&mut value, path, &key).is_err() {
                    source.unread(profile, name, Some(key));
                    continue;
                }
            }
            profile.blobs.append(&mut files);
            store.records.push(Record { key, value });
        }
        Some(store)
    }
}

fn origin(
    dir: &Path,
    origin: &str,
    identifier: &str,
    p: &mut Profile,
    decoder: &mut v8::Decoder,
) -> Result<()> {
    let sqlite = dir.join(identifier);
    if directory(&sqlite)? {
        if let Err(e) = sqlite::load(&sqlite, origin, p, decoder) {
            report(&mut p.issues, e);
        }
    }
    let db_dir = dir.join(format!("{identifier}.indexeddb.leveldb"));
    let base = dir.join(format!("{identifier}.indexeddb.blob"));
    if !directory(&db_dir)? {
        if directory(&base)? && base.read_dir()?.next().is_some() {
            report(&mut p.issues, Error::Invalid("orphan blob directory"));
        }
        return Ok(());
    }
    let mut entries = level::read(&db_dir, &mut p.issues)?;
    scope::recover(&mut entries)?;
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
        if p.databases
            .iter()
            .any(|d| d.origin == origin && d.name == name)
        {
            // A partial backend migration is not a reason to choose one copy.
            report(
                &mut p.issues,
                Error::Invalid("conflicting IndexedDB backends"),
            );
            continue;
        }
        let source = Source {
            origin,
            database: &name,
            db_id: id,
            schema,
            base: &base,
        };
        let mut stores: Vec<_> = info
            .stores
            .into_values()
            .filter_map(|def| def.decode(&source, p, decoder))
            .collect();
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
    let mut decoder = v8::Decoder::new();
    for (url, identifier) in [
        (APP, "https_inhousenotes.com_0"),
        (SHELL, "https_localhost_0"),
    ] {
        if let Err(e) = origin(&dir, url, identifier, p, &mut decoder) {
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

    fn test_source() -> Source<'static> {
        Source {
            origin: APP,
            database: "notes",
            schema: 5,
            db_id: 1,
            base: Path::new("not-used"),
        }
    }

    fn def<'a>() -> StoreInfo<'a> {
        StoreInfo {
            name: Some("ops".into()),
            auto: Some(false),
            path: Some(KeyPath::None),
            ..Default::default()
        }
    }

    #[test]
    fn unread_rows_are_not_capped_or_coalesced() {
        let mut p = Profile::default();
        let mut store = def();
        // One valid row, unreadable values, a malformed primary key, then a
        // version conflict that must not also be imported as a good record.
        let keys: Vec<_> = (0..200u16)
            .map(|id| [1, 1, (id >> 8) as u8, id as u8])
            .collect();
        for key in &keys {
            store.rows.insert(
                key,
                Row {
                    data: Some(b"\x01\xff"),
                    exists: Some(b"\x01"),
                    blobs: None,
                },
            );
        }
        let add = |v| Row {
            data: Some(b"\x01\xff\x14\xff\x10T"),
            exists: Some(v),
            blobs: None,
        };
        store.rows.insert(b"\x01\x01\x01\x01", add(b"\x01"));
        store.rows.insert(b"\x01\x01\x01\x02", add(b"\x02"));
        store.rows.insert(b"\x01\x01\x01", add(b"\x01"));
        let read = store
            .decode(&test_source(), &mut p, &mut v8::Decoder::new())
            .unwrap();
        assert_eq!(read.records.len(), 1);
        assert!(p.issues.is_empty());
        assert!(!p.is_complete());
        assert_eq!(p.unread.len(), keys.len() + 2);
        assert_eq!(p.unread.iter().filter(|e| e.key.is_none()).count(), 1);
        assert!(p.unread.iter().all(|e| e.origin == APP
            && e.database == "notes"
            && e.store.as_deref() == Some("ops")));
    }

    #[test]
    fn missing_store_name_still_reports_the_primary_key() {
        let mut p = Profile::default();
        let mut store = def();
        store.name = None;
        store.rows.insert(b"\x01\x01\x00K", Row::default());
        assert!(store
            .decode(&test_source(), &mut p, &mut v8::Decoder::new())
            .is_none());
        assert!(p.issues.is_empty());
        assert_eq!(p.unread.len(), 1);
        assert_eq!(p.unread[0].store, None);
        assert_eq!(p.unread[0].key, Some(Value::Str("K".into())));
    }

    #[test]
    fn replacement_character_collisions_preserve_both_failures() {
        let mut p = Profile::default();
        let mut store = def();
        for key in [
            b"\x01\x01\xd8\x00",
            b"\x01\x01\xdc\x00",
            b"\x01\x01\xff\xfd",
        ] {
            store.rows.insert(key, Row::default());
        }
        let read = store
            .decode(&test_source(), &mut p, &mut v8::Decoder::new())
            .unwrap();
        assert!(read.records.is_empty());
        assert!(p.issues.is_empty());
        assert_eq!(p.unread.len(), 3);
        assert!(p
            .unread
            .iter()
            .all(|e| e.key == Some(Value::Str("�".into()))));
    }
}
