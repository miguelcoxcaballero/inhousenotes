//! Takes over the databases and the localStorage of the previous app (the WebView profile read by `ihn-legacy`).
//!
//! Everything goes into one transaction together with the marker that says it was done: a crash at any point leaves
//! either nothing or all of it. A record that already exists is kept, so an import that is repeated after a failed one
//! never overwrites newer work.

use super::{lock, Core, Db, Fail, Res};
use crate::blob::{Blob, PartRef};
use ihn_app::store::sv::Value;
use std::sync::Arc;

const MARK: &str = "legacy_import";
/// Starts that try again after an error before the app stops looking at the old data.
const ATTEMPTS: u32 = 8;

/// What the previous app stored.
#[derive(Default)]
pub struct Profile {
    pub databases: Vec<Database>,
    /// localStorage of the app's origin.
    pub local: Vec<(String, String)>,
}

pub struct Database {
    pub name: String,
    pub version: u32,
    pub stores: Vec<Store>,
}

pub struct Store {
    pub name: String,
    pub records: Vec<Record>,
}

pub struct Record {
    pub key: Value,
    /// `Value::Blob { obj, .. }`: `obj` is an index into `blobs`.
    pub value: Value,
    /// `Blob::mem` or `Blob::file(BlobFile::stored(path), …)`: the files are copied, never moved or deleted.
    pub blobs: Vec<Blob>,
}

#[derive(Debug, Default, PartialEq, Clone, Copy)]
pub struct Report {
    pub records: usize,
    /// Records whose key or value cannot be stored .
    pub skipped: usize,
    pub keys: usize,
}

fn readable(b: &Blob) -> bool {
    b.parts().all(|p| match p {
        PartRef::Mem(_) => true,
        PartRef::File(path, at, n) => std::fs::metadata(path).is_ok_and(|m| m.len() >= at + n),
    })
}

impl Core {
    /// Whether the previous app's data still has to be taken over. Blocks for the store's queue.
    pub fn import_pending(&self) -> bool {
        let (tx, rx) = std::sync::mpsc::channel();
        self.call(move |db| drop(tx.send(db.import_state())));
        matches!(rx.recv(), Ok(Ok(Some(_))))
    }

    /// Writes `profile` and marks the import as done, in one transaction. Blocks until it is on the disk; doing it
    /// again changes nothing.
    pub fn import(self: &Arc<Core>, profile: Profile) -> Res<Report> {
        let (tx, rx) = std::sync::mpsc::channel();
        let core = self.clone();
        self.call(move |db| {
            let result = db.import(&profile);
            if let Ok(report) = &result {
                if *report != Report::default() {
                    core.ls.adopt(&profile.local);
                }
            }
            drop(tx.send(result));
        });
        rx.recv().unwrap_or_else(|_| Err(Fail::closed()))
    }

    /// The old data could not be read: try again at the next starts, but not for ever.
    pub fn import_failed(&self) {
        self.call(|db| {
            if let Ok(Some(n)) = db.import_state() {
                let _ = db.set_meta(MARK, &if n + 1 >= ATTEMPTS { "failed".into() } else { (n + 1).to_string() });
            }
        });
    }
}

impl super::ls::Ls {
    /// Imported keys that the app has not set itself. They are on the disk already.
    fn adopt(&self, rows: &[(String, String)]) {
        let mut s = lock(&self.0);
        for (k, v) in rows {
            if !s.map.contains_key(k) {
                s.size += super::ls::units(k) + super::ls::units(v);
                s.map.insert(k.clone(), v.clone());
            }
        }
    }
}

impl Db {
    /// Failed attempts so far; `None` when there is nothing left to do.
    fn import_state(&self) -> Res<Option<u32>> {
        Ok(match self.meta(MARK)? {
            None => Some(0),
            Some(s) => s.parse().ok(),
        })
    }

    fn import(&mut self, p: &Profile) -> Res<Report> {
        if self.import_state()?.is_none() {
            return Ok(Report::default());
        }
        let mut created = Vec::new();
        self.begin_import()?;
        let result = self.import_all(p, &mut created).and_then(|r| {
            self.set_meta(MARK, "done")?;
            self.end_import(true)?;
            Ok(r)
        });
        if result.is_err() {
            let _ = self.end_import(false);
            self.reset_cache();
            for id in created {
                let _ = std::fs::remove_file(self.blob_path(id));
            }
        }
        result
    }

    fn import_all(&mut self, p: &Profile, created: &mut Vec<i64>) -> Res<Report> {
        let mut report = Report::default();
        for d in &p.databases {
            self.import_database(&d.name, d.version)?;
            for s in &d.stores {
                self.create_store(&d.name, &s.name)?;
                for r in &s.records {
                    // A record this store cannot hold must not cost the others.
                    if super::key::encode(&r.key).is_none() || !r.blobs.iter().all(readable) {
                        report.skipped += 1;
                        continue;
                    }
                    self.import_record(&d.name, &s.name, &r.key, &r.value, &r.blobs, true, created)?;
                    report.records += 1;
                }
            }
        }
        for (k, v) in &p.local {
            report.keys += self.import_local(k, v)?;
        }
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blob::BlobFile;
    use crate::store::{tests::Dir, Shared};

    fn profile(dir: &std::path::Path) -> Profile {
        let file = dir.join("source-blob");
        std::fs::write(&file, vec![7u8; 200_000]).unwrap();
        let record = |k: f64, blobs: Vec<Blob>| Record {
            key: k.into(),
            value: Value::obj([("n", k.into()), ("b", Value::Blob { obj: 0, size: blobs[0].len() as f64, mime: "a/b".into() })]),
            blobs,
        };
        Profile {
            databases: vec![Database {
                name: "old".into(),
                version: 3,
                stores: vec![Store { name: "s".into(), records: vec![record(1.0, vec![Blob::mem(vec![1, 2, 3], "a/b")]), record(2.0, vec![Blob::file(BlobFile::stored(file), 200_000, "a/b")])] }],
            }],
            local: vec![("k".into(), "old".into()), ("mine".into(), "old".into())],
        }
    }

    #[test]
    fn an_import_happens_once_and_never_overwrites() {
        let dir = Dir::new("import");
        let source = Dir::new("import-source");
        {
            let s = Shared::open(&dir.0, &dir.0).unwrap();
            assert!(s.import_pending());
            s.import_failed();
            assert!(s.import_pending());
            s.ls.set("mine", "new").unwrap();
            s.ls_changed();
            assert_eq!(s.import(profile(&source.0)).unwrap(), Report { records: 2, skipped: 0, keys: 1 });
            assert!(!s.import_pending());
            assert_eq!((s.ls.get("k"), s.ls.get("mine")), (Some("old".into()), Some("new".into())));
            assert_eq!(s.import(profile(&source.0)).unwrap(), Report::default());
        }
        let s = Shared::open(&dir.0, &dir.0).unwrap();
        assert_eq!((s.ls.get("k"), s.ls.get("mine")), (Some("old".into()), Some("new".into())));
        let (tx, rx) = std::sync::mpsc::channel();
        s.v5_read("old", "s", Value::Undef, 10, 1e9, Box::new(move |r| tx.send(r).unwrap()));
        let reply = rx.recv().unwrap().unwrap().unwrap();
        let blobs: Vec<Vec<u8>> = reply.blobs.iter().map(|b| b.1.read().unwrap()).collect();
        assert_eq!(blobs, [vec![1, 2, 3], vec![7; 200_000]]);
        assert_eq!(std::fs::read(source.0.join("source-blob")).unwrap().len(), 200_000);
    }
}
