//! Takes over the databases and the localStorage of the previous app (the WebView profile `ihn-legacy` reads).
//!
//! * The import is **complete** only when the reader found everything, every record and every blob file could be
//!   written, and the transaction that also holds the marker was committed. Anything less leaves the app's own
//!   databases as they are, keeps what could be read in databases of its own (`salvage:…`), and is tried again at the
//!   next start: a document that lacks part of its content must never be exported over the one in Drive.
//! * What is imported is **merged** into what is there: into nothing at the first start, into the work done since when
//!   an earlier attempt failed, and into the first origin's data when two origins of the old app hold the same
//!   database. Documents merge like the replicas of two devices; nothing is decided by which copy looks newer.
//! * The source is only read. Its blob files are copied.

use super::db::Work;
use super::{key, lock, Core, Db, Fail, Res};
use std::path::Path;
use crate::blob::{Blob, BlobFile};
use ihn_app::store::schema::{kv, DocRecord};
use ihn_app::store::sv::Value;
use ihn_app::store::DB_NAME;
use ihn_core::codec::Writer;
use ihn_core::snapshot::{self, Loader};
pub use ihn_legacy::Profile;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

const TRIED: &str = "import-tried";
/// A failure can pass (a full disk, a file still being written), but not for ever.
const TRIES: u32 = 3;
const MARK: &str = "legacy_import";
const DONE: &str = "done";

#[derive(Debug, Default, PartialEq, Clone, Copy)]
pub struct Report {
    pub records: usize,
    /// Documents both sides had.
    pub merged: usize,
    pub keys: usize,
}

#[derive(Debug, PartialEq, Clone)]
pub enum Outcome {
    /// An earlier start did it.
    Already,
    Complete(Report),
    /// Nothing of the app's own data changed; why, and how many records were kept aside.
    Incomplete(String, usize),
}

/// The blobs of the profile; `None` when one of their files is missing or has another size.
fn blobs(p: &Profile) -> Vec<Option<Blob>> {
    p.blobs
        .iter()
        .map(|b| match &b.path {
            None => (b.size == 0).then(|| Blob::mem(Vec::new(), &b.mime)),
            Some(path) => std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() == b.size).then(|| Blob::file(BlobFile::stored(path.clone()), b.size, &b.mime)),
        })
        .collect()
}

/// What a profile looks like from outside: changes with any of its files, and with the version that reads it.
fn fingerprint(dir: &Path, version: &str) -> String {
    use std::os::unix::fs::MetadataExt;
    fn walk(dir: &Path, out: &mut (u64, u64, i64), depth: u32) {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let Ok(m) = e.metadata() else { continue };
            if m.is_dir() {
                if depth < 8 {
                    walk(&e.path(), out, depth + 1);
                }
            } else {
                *out = (out.0 + 1, out.1 + m.len(), out.2.max(m.mtime()));
            }
        }
    }
    let mut out = (0, 0, 0);
    walk(dir, &mut out, 0);
    format!("{version} {} {} {}", out.0, out.1, out.2)
}

impl Core {
    /// Counts an attempt to read the profile `dir`. False: this version has failed [`TRIES`] times on the same files,
    /// and would again; only the start would be slower.
    pub fn import_try(&self, dir: &Path, version: &str) -> bool {
        let print = fingerprint(dir, version);
        let (tx, rx) = std::sync::mpsc::channel();
        self.call(move |db| {
            let old = db.meta(TRIED).ok().flatten().unwrap_or_default();
            let n = old.strip_prefix(&print).and_then(|n| n.trim().parse::<u32>().ok()).unwrap_or(0);
            let go = n < TRIES;
            if go {
                let _ = db.set_meta(TRIED, &format!("{print} {}", n + 1));
            }
            drop(tx.send(go));
        });
        rx.recv().unwrap_or(true)
    }

    /// Whether the previous app's data still has to be taken over. Blocks for the store's queue.
    pub fn import_pending(&self) -> bool {
        let (tx, rx) = std::sync::mpsc::channel();
        self.call(move |db| drop(tx.send(db.import_pending())));
        matches!(rx.recv(), Ok(Ok(true)))
    }

    /// Merges `profile` into the store. Blocks until it is on the disk.
    pub fn import(self: &Arc<Core>, profile: Profile) -> Res<Outcome> {
        let (tx, rx) = std::sync::mpsc::channel();
        let core = self.clone();
        self.call(move |db| {
            let result = db.import(&profile);
            if matches!(result, Ok(Outcome::Complete(_))) {
                core.ls.adopt(&profile);
            }
            drop(tx.send(result));
        });
        rx.recv().unwrap_or_else(|_| Err(Fail::closed()))
    }
}

/// The app's own origin first: where both have a setting, that one counts.
fn local(p: &Profile) -> impl Iterator<Item = (&String, &String)> {
    let of = |o: &str| p.local_storage.get(o);
    of(ihn_legacy::APP).into_iter().chain(of(ihn_legacy::SHELL)).flatten()
}

impl super::ls::Ls {
    /// Imported keys that the app has not set itself. They are on the disk already.
    fn adopt(&self, p: &Profile) {
        let mut s = lock(&self.0);
        for (k, v) in local(p) {
            if !s.map.contains_key(k) {
                s.size += super::ls::units(k) + super::ls::units(v);
                s.map.insert(k.clone(), v.clone());
            }
        }
    }
}

/// One document of `inhouse-notes-v6`.
#[derive(Default)]
struct Parts {
    record: Option<DocRecord>,
    chunks: Vec<(Vec<u8>, Value)>,
    ops: Vec<(Vec<u8>, Value)>,
}

impl Parts {
    /// The document as a session would load it, or `None` when a part of it is damaged.
    fn doc(&self) -> Option<ihn_core::doc::Doc> {
        let mut loader = Loader::default();
        for (k, v) in &self.chunks {
            let id = key::decode(k)?.items().get(1)?.as_f64()?;
            let bytes = v.as_bytes()?;
            if id == 0.0 { loader.header(bytes).ok()? } else { loader.chunk(bytes).ok()? }
        }
        let mut doc = loader.finish();
        for (_, v) in &self.ops {
            doc.apply_owned(snapshot::decode_batch(v.as_bytes()?).ok()?);
        }
        Some(doc)
    }
}

/// What two devices would hold after they exchanged everything. `None`: one side cannot be read.
fn merge(doc_id: &str, mine: &Parts, other: &Parts) -> Option<(DocRecord, Vec<(Vec<u8>, Value)>)> {
    let (mut doc, theirs) = (mine.doc()?, other.doc()?);
    doc.merge(&theirs);
    let chunk = |n: u32, bytes: Vec<u8>| Some((key::encode(&Value::Arr(vec![doc_id.into(), n.into()]))?, Value::Bytes(bytes)));
    let mut chunks = vec![chunk(0, snapshot::encode_header(&doc))?];
    for (i, page) in doc.chunk_pages().into_iter().enumerate() {
        chunks.push(chunk(i as u32 + 1, snapshot::encode_chunk(&doc, page))?);
    }
    let (a, b) = (mine.record.clone(), other.record.clone());
    let mut r = a.clone().or(b.clone())?;
    if let (Some(a), Some(b)) = (a, b) {
        for (actor, seq) in b.seq.iter() {
            r.seq.insert(actor, a.seq.get(actor).copied().unwrap_or(0).max(*seq));
        }
        if b.drive_name.as_ref().map(|n| n.observed_at) > a.drive_name.as_ref().map(|n| n.observed_at) {
            r.drive_name = b.drive_name;
        }
        for e in b.exports {
            if !r.exports.iter().any(|x| x.0 == e.0) {
                // Older than what this side knows: it must not count as the last one.
                r.exports.insert(0, e);
            }
        }
        r.flags.created |= b.flags.created;
        r.last_opened_at = a.last_opened_at.max(b.last_opened_at);
        r.pinned |= b.pinned;
    }
    let mut vv = Writer::default();
    doc.vv.encode(&mut vv);
    r.vv = vv.buf;
    // Neither the relay nor the PDF in Drive can have all of it.
    r.flags.relay_pending = true;
    r.flags.export_pending = true;
    Some((r, chunks))
}

/// Same content, whatever the handles of the blobs are.
fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Blob { size: x, mime: m, .. }, Value::Blob { size: y, mime: n, .. }) => x == y && m == n,
        (Value::Arr(a), Value::Arr(b)) | (Value::Set(a), Value::Set(b)) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b)),
        (Value::Obj(a), Value::Obj(b)) => a.len() == b.len() && a.iter().all(|(k, a)| b.iter().any(|(l, b)| k == l && same(a, b))),
        (Value::Map(a), Value::Map(b)) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(&a.0, &b.0) && same(&a.1, &b.1)),
        _ => a == b,
    }
}

type Rows<'a> = Vec<(Vec<u8>, &'a ihn_legacy::Record)>;

struct Source<'a> {
    origin: &'a str,
    name: &'a str,
    version: u32,
    stores: Vec<(&'a str, Rows<'a>)>,
}

impl Db {
    fn import_pending(&self) -> Res<bool> { Ok(self.meta(MARK)?.as_deref() != Some(DONE)) }

    fn import(&mut self, p: &Profile) -> Res<Outcome> {
        if !self.import_pending()? {
            return Ok(Outcome::Already);
        }
        let found = blobs(p);
        let mut lost = 0;
        let mut sources: Vec<Source> = Vec::new();
        for d in &p.databases {
            let mut stores = Vec::new();
            for s in &d.stores {
                let rows: Rows = s.records.iter().filter_map(|r| Some((key::encode(&r.key)?, r))).filter(|(_, r)| handles(&r.value).iter().all(|h| matches!(found.get(*h as usize), Some(Some(_))))).collect();
                lost += s.records.len() - rows.len();
                stores.push((&s.name[..], rows));
            }
            sources.push(Source { origin: &d.origin, name: &d.name, version: u32::try_from(d.version).unwrap_or(u32::MAX), stores });
        }
        sources.sort_by_key(|s| s.origin != ihn_legacy::APP);
        let incoming: Vec<Blob> = found.into_iter().map(Option::unwrap_or_default).collect();
        let why = match (p.is_complete(), lost) {
            (true, 0) => None,
            (false, _) => Some(format!("{} parts of the profile could not be read ({})", p.issues.len(), p.issues.first().map_or(String::new(), |e| e.to_string()))),
            (true, n) => Some(format!("{n} records could not be read")),
        };
        if why.is_none() {
            let result = self.import_run(&incoming, |db, work| {
                let mut report = Report::default();
                for s in &sources {
                    db.merge_source(s, work, &mut report)?;
                }
                for (k, v) in local(p) {
                    report.keys += db.import_local(k, v)?;
                }
                db.set_meta(MARK, DONE)?;
                Ok(report)
            });
            return result.map(Outcome::Complete);
        }
        let kept = self.import_run(&incoming, |db, work| {
            let mut n = 0;
            for s in &sources {
                n += db.keep_source("salvage", s, work)?;
            }
            Ok(n)
        });
        Ok(Outcome::Incomplete(why.unwrap_or_default(), kept?))
    }

    /// A whole copy under a name of its own.
    fn keep_source(&mut self, prefix: &str, s: &Source, work: &mut Work) -> Res<usize> {
        let name = format!("{prefix}:{}:{}", s.origin, s.name);
        self.import_database(&name, s.version)?;
        let mut n = 0;
        for (store, rows) in &s.stores {
            self.create_store(&name, store)?;
            for (k, r) in rows {
                // An earlier attempt may have kept the same record.
                if self.import_get(&name, store, k)?.is_none_or(|old| !same(&old, &r.value)) {
                    self.import_put(&name, store, k, &r.value, work)?;
                }
                n += 1;
            }
        }
        Ok(n)
    }

    fn merge_source(&mut self, s: &Source, work: &mut Work, report: &mut Report) -> Res<()> {
        self.import_database(s.name, s.version)?;
        for (store, _) in &s.stores {
            self.create_store(s.name, store)?;
        }
        let mut conflict = false;
        let mut done = BTreeSet::new();
        if s.name == DB_NAME {
            conflict |= self.merge_docs(s, work, report, &mut done)?;
        }
        for (store, rows) in &s.stores {
            for (k, r) in rows {
                if s.name == DB_NAME && matches!(*store, "docs" | "chunks" | "ops") && done.contains(doc_of(&r.key)) {
                    continue;
                }
                let value = match self.import_get(s.name, store, k)? {
                    None => Some(r.value.clone()),
                    Some(old) if same(&old, &r.value) => None,
                    Some(old) if s.name == DB_NAME => together(store, &r.key, &old, &r.value),
                    Some(_) => {
                        conflict = true;
                        None
                    }
                };
                if let Some(v) = value {
                    self.import_put(s.name, store, k, &v, work)?;
                }
                report.records += 1;
            }
        }
        if conflict {
            self.keep_source("kept", s, work)?;
        }
        Ok(())
    }

    /// Merges the documents that exist on both sides; true when one of them could not be merged.
    fn merge_docs(&mut self, s: &Source, work: &mut Work, report: &mut Report, done: &mut BTreeSet<String>) -> Res<bool> {
        let mut theirs: BTreeMap<&str, Parts> = BTreeMap::new();
        for (store, rows) in &s.stores {
            for (k, r) in rows {
                let part = || (k.clone(), r.value.clone());
                match *store {
                    "docs" => theirs.entry(doc_of(&r.key)).or_default().record = Some(DocRecord::from_value(&r.value)),
                    "chunks" => theirs.entry(doc_of(&r.key)).or_default().chunks.push(part()),
                    "ops" => theirs.entry(doc_of(&r.key)).or_default().ops.push(part()),
                    _ => {}
                }
            }
        }
        for store in ["docs", "chunks", "ops"] {
            self.create_store(s.name, store)?;
        }
        let mut conflict = false;
        for (id, other) in theirs {
            let doc_key = key::encode(&id.into()).ok_or_else(Fail::data)?;
            let record = self.import_get(s.name, "docs", &doc_key)?.map(|v| DocRecord::from_value(&v));
            let mine = Parts { record, chunks: self.import_group(s.name, "chunks", id)?, ops: self.import_group(s.name, "ops", id)? };
            if mine.record.is_none() && mine.chunks.is_empty() && mine.ops.is_empty() {
                continue;
            }
            done.insert(id.to_string());
            let Some((record, chunks)) = merge(id, &mine, &other) else {
                conflict = true;
                continue;
            };
            for (k, _) in &mine.chunks {
                self.import_delete(s.name, "chunks", k, work)?;
            }
            for (k, v) in &chunks {
                self.import_put(s.name, "chunks", k, v, work)?;
            }
            // Their journal too: it has what was never sent.
            let own: HashMap<&[u8], &Value> = mine.ops.iter().map(|(k, v)| (&k[..], v)).collect();
            for (k, v) in other.ops.iter().filter(|(k, _)| !own.contains_key(&k[..])) {
                self.import_put(s.name, "ops", k, v, work)?;
            }
            self.import_put(s.name, "docs", &doc_key, &record.to_value(), work)?;
            report.merged += 1;
            report.records += 1 + other.chunks.len() + other.ops.len();
        }
        Ok(conflict)
    }
}

/// The document a key of `docs`, `chunks` or `ops` belongs to.
fn doc_of(k: &Value) -> &str { k.as_str().or_else(|| k.items().first().and_then(Value::as_str)).unwrap_or("") }

/// A record of the shared stores that both sides have. `None`: this side's stays as it is.
fn together(store: &str, k: &Value, old: &Value, new: &Value) -> Option<Value> {
    match store {
        // Content-addressed: the same bytes, unless one side is still waiting for them.
        "assets" if old.get("blob").is_undef() && !new.get("blob").is_undef() => Some(new.clone()),
        "kv" => {
            let name = k.items().get(1).and_then(Value::as_str).unwrap_or("");
            if let (true, Value::Arr(a), Value::Arr(b)) = (matches!(name, kv::RECOVERIES | kv::RELAY_GC | kv::IDPOOL), old, new) {
                let more: Vec<Value> = b.iter().filter(|b| !a.iter().any(|a| same(a, b))).cloned().collect();
                return Some(Value::Arr([a.clone(), more].concat()));
            }
            // Ids are never given out twice.
            (name.starts_with(kv::CTR) && new.as_f64() > old.as_f64()).then(|| new.clone())
        }
        _ => None,
    }
}

/// The blob handles in a value.
fn handles(v: &Value) -> Vec<u32> {
    let mut out = Vec::new();
    fn walk(v: &Value, out: &mut Vec<u32>) {
        match v {
            Value::Blob { obj, .. } => out.push(*obj),
            Value::Arr(a) | Value::Set(a) => a.iter().for_each(|v| walk(v, out)),
            Value::Obj(f) => f.iter().for_each(|f| walk(&f.1, out)),
            Value::Map(m) => m.iter().for_each(|(k, v)| {
                walk(k, out);
                walk(v, out);
            }),
            _ => {}
        }
    }
    walk(v, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{tests::Dir, Shared};
    use ihn_core::doc::{Author, Doc, Tx};
    use ihn_core::id::{ActorId, IdGen};
    use ihn_legacy::{Database, Error, KeyPath, Record, Store, APP, SHELL};

    fn db(origin: &str, name: &str, stores: Vec<(&str, Vec<(Value, Value)>)>) -> Database {
        let stores = stores.into_iter().map(|(n, r)| Store { name: n.into(), key_path: KeyPath::None, auto_increment: false, next_key: 1, records: r.into_iter().map(|(key, value)| Record { key, value }).collect() }).collect();
        Database { origin: origin.into(), name: name.into(), version: 1, last_sequence: 9, stores }
    }
    fn profile(dir: &std::path::Path) -> Profile {
        let file = dir.join("source-blob");
        std::fs::write(&file, vec![7u8; 200_000]).unwrap();
        let blob = |obj, size: usize| Value::Blob { obj, size: size as f64, mime: "a/b".into() };
        let rows = vec![(1.0.into(), Value::obj([("b", blob(0, 200_000))])), (2.0.into(), Value::obj([("b", blob(1, 0)), ("again", blob(0, 200_000))]))];
        Profile {
            databases: vec![db(APP, "old", vec![("s", rows)])],
            local_storage: [(APP, "app"), (SHELL, "shell")].map(|(o, v)| (o.to_string(), [("k", v), ("mine", v), (v, v)].map(|(k, v)| (k.to_string(), v.to_string())).into())).into(),
            blobs: vec![ihn_legacy::Blob { path: Some(file), size: 200_000, mime: "a/b".into() }, ihn_legacy::Blob { path: None, size: 0, mime: "a/b".into() }],
            issues: vec![],
        }
    }
    fn read(s: &Shared, name: &str, store: &str) -> Vec<(Value, Value, Vec<Vec<u8>>)> {
        let (tx, rx) = std::sync::mpsc::channel();
        let (name, store) = (name.to_string(), store.to_string());
        s.call(move |db| {
            let reply = db.page(&name, &store, &Value::Undef, 1000, 1e9).unwrap();
            tx.send(reply.map(|r| (r.data, r.blobs.iter().map(|b| b.1.read().unwrap()).collect::<Vec<_>>()))).unwrap();
        });
        let Some((data, blobs)) = rx.recv().unwrap() else { return vec![] };
        let page = ihn_app::store::v5::Page::parse(&ihn_app::abi::Io { req: 1, status: 0, obj: 0, data: &data }).unwrap();
        // The blobs of all rows go with the first one.
        page.rows.into_iter().enumerate().map(|(i, (k, v))| (k, v, if i == 0 { blobs.clone() } else { vec![] })).collect()
    }

    #[test]
    fn an_import_happens_once_and_never_overwrites() {
        let (dir, source) = (Dir::new("import"), Dir::new("import-source"));
        {
            let s = dir.open();
            assert!(s.import_pending());
            s.ls.set("mine", "new").unwrap();
            s.ls_changed();
            assert_eq!(s.import(profile(&source.0)).unwrap(), Outcome::Complete(Report { records: 2, merged: 0, keys: 3 }));
            assert!(!s.import_pending());
            assert_eq!(s.import(profile(&source.0)).unwrap(), Outcome::Already);
        }
        let s = dir.open();
        assert_eq!(["k", "mine", "app", "shell"].map(|k| s.ls.get(k).unwrap()), ["app", "new", "app", "shell"]);
        let rows = read(&s, "old", "s");
        assert_eq!((rows.len(), &rows[0].2), (2, &vec![vec![7u8; 200_000], vec![], vec![7u8; 200_000]]));
        let source = source.0.join("source-blob");
        assert_eq!(std::fs::read(&source).unwrap().len(), 200_000);
        assert_eq!(std::os::unix::fs::MetadataExt::nlink(&std::fs::metadata(&source).unwrap()), 1, "copied, not linked");
    }

    #[test]
    fn a_partial_profile_changes_nothing_and_is_tried_again() {
        let (dir, source) = (Dir::new("partial"), Dir::new("partial-source"));
        let s = dir.open();
        let mut breaks: Vec<(&str, Box<dyn Fn(&mut Profile)>)> = vec![
            ("the reader reported a problem", Box::new(|p| p.issues.push(Error::Invalid("block")))),
            ("a blob file is missing", Box::new(|p| p.blobs[0].path = Some("/nowhere".into()))),
            ("a blob file is shorter", Box::new(|p| p.blobs[0].size += 1)),
            ("a blob is not in the list", Box::new(|p| drop(p.blobs.pop()))),
            ("a key cannot be stored", Box::new(|p| p.databases[0].stores[0].records[1].key = Value::Null)),
        ];
        for (what, spoil) in breaks.drain(..) {
            let mut p = profile(&source.0);
            spoil(&mut p);
            assert!(matches!(s.import(p).unwrap(), Outcome::Incomplete(..)), "{what}");
            assert!(s.import_pending(), "{what}");
            assert!(read(&s, "old", "s").is_empty(), "{what}: the app must not see part of the data");
            assert_eq!(s.ls.get("k"), None, "{what}");
        }
        assert!(!read(&s, "salvage:https://inhousenotes.com:old", "s").is_empty());
        // Hopeless attempts end until something is different.
        let tries = |v: &str| (0..5).filter(|_| s.import_try(&source.0, v)).count();
        assert_eq!((tries("6.3.0"), tries("6.3.0"), tries("6.3.1")), (3, 0, 3));
        std::fs::write(source.0.join("changed"), b"x").unwrap();
        assert_eq!(tries("6.3.1"), 3);
        assert!(matches!(s.import(profile(&source.0)).unwrap(), Outcome::Complete(_)));
        assert_eq!(read(&s, "old", "s").len(), 2);
    }

    /// The rows of a document with one stroke per actor that wrote in it; `folded`: in chunks, else in the journal.
    fn doc(id: &str, actor: u64, folded: bool) -> (Database, Doc) {
        let mut doc = Doc::default();
        let actor = ActorId(actor << 8);
        let mut author = Author::new(IdGen::new(actor, 0), 0);
        let mut ops = Vec::new();
        for n in 0..3 {
            let page = doc.order().first().copied();
            let mut tx = Tx::new(&doc, &mut author, 1_700_000_000_000 + n);
            match page {
                None => drop(tx.page_new(None, ihn_core::op::Template::Default, (794, 1123), ihn_core::op::Background::Template)),
                Some(p) => drop(tx.add_stroke(p, ihn_core::op::Body::Stroke { tool: ihn_core::op::Tool::Pen, color: ihn_core::op::Color::parse("#112233"), width: 2.0, xy: vec![n as f64, 1.5, 7.25, actor.0 as f64], p: None })),
            }
            let batch = tx.commit();
            let key = Value::Arr(vec![id.into(), format!("{:016x}", actor.0).into(), Value::Num(batch.seq as f64)]);
            ops.push((key, Value::Bytes(snapshot::encode_batch(&batch).0)));
            doc.apply_owned(batch);
        }
        let mut chunks = Vec::new();
        if folded {
            ops.clear();
            chunks.push((Value::Arr(vec![id.into(), 0.0.into()]), Value::Bytes(snapshot::encode_header(&doc))));
            for (i, p) in doc.chunk_pages().into_iter().enumerate() {
                chunks.push((Value::Arr(vec![id.into(), (i as f64 + 1.0).into()]), Value::Bytes(snapshot::encode_chunk(&doc, p))));
            }
        }
        let record = DocRecord { account: "a".into(), name: "n".into(), seq: [(actor.0, 3)].into(), ..Default::default() };
        (db("", DB_NAME, vec![("docs", vec![(id.into(), record.to_value())]), ("chunks", chunks), ("ops", ops), ("kv", vec![(Value::Arr(vec!["a".into(), "inst".into()]), Value::from("x"))])]), doc)
    }

    #[test]
    fn a_document_of_two_origins_keeps_the_content_of_both() {
        for (n, (a, b)) in [(false, false), (true, false), (false, true), (true, true)].into_iter().enumerate() {
            let dir = Dir::new(&format!("merge{n}"));
            let s = dir.open();
            let ((mut mine, mut want), (mut theirs, other)) = (doc("d", 1, a), doc("d", 2, b));
            (mine.origin, theirs.origin) = (APP.into(), SHELL.into());
            let (mut alone, only) = doc("e", 3, b);
            theirs.stores.iter_mut().zip(alone.stores.drain(..)).for_each(|(t, a)| if t.name != "kv" { t.records.extend(a.records) });
            // The order of the list decides nothing.
            let p = Profile { databases: vec![theirs, mine], ..Default::default() };
            let Outcome::Complete(report) = s.import(p).unwrap() else { panic!() };
            assert_eq!(report.merged, 1);
            want.merge(&other);
            for (id, want) in [("d", want), ("e", only)] {
                let of = |store| read(&s, DB_NAME, store).into_iter().filter(|r| doc_of(&r.0) == id).map(|r| (key::encode(&r.0).unwrap(), r.1)).collect::<Vec<_>>();
                let parts = Parts { record: Some(DocRecord::from_value(&of("docs")[0].1)), chunks: of("chunks"), ops: of("ops") };
                assert_eq!(snapshot::encode(&parts.doc().unwrap()).0, snapshot::encode(&want).0, "{id} {a} {b}");
                let record = parts.record.unwrap();
                assert!(id == "e" || record.flags.export_pending && record.flags.relay_pending && record.seq.len() == 2);
                assert!(record.upload_pending());
            }
        }
    }

    #[test]
    fn other_databases_of_two_origins_are_both_kept() {
        let dir = Dir::new("both");
        let s = dir.open();
        let rows = |v: &str| vec![("s", vec![(1.0.into(), Value::from(v)), (v.into(), Value::from(v))])];
        let p = Profile { databases: vec![db(SHELL, "v5", rows("shell")), db(APP, "v5", rows("app"))], ..Default::default() };
        assert!(matches!(s.import(p).unwrap(), Outcome::Complete(_)));
        let values = |name: &str| read(&s, name, "s").into_iter().map(|r| r.1.as_str().unwrap().to_string()).collect::<Vec<_>>();
        assert_eq!(values("v5"), ["app", "app", "shell"]);
        assert_eq!(values("kept:https://localhost:v5"), ["shell", "shell"]);
    }
}
