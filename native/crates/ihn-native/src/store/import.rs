//! Takes over the databases and the localStorage of the previous app (the WebView profile `ihn-legacy` reads).
//!
//! * What belongs together is taken over together, or not at all yet: a document with all its rows and blobs, or a record
//!   that belongs to none. One that could not be read completely is kept aside in a database of its own (`salvage:…`) and
//!   tried again at the next start, because a document that lacks a part must never be exported over the one in Drive.
//!   When the reader cannot say what it missed, that is so for everything.
//! * The import is **complete** only when nothing is left. It goes on where it was stopped: what is committed is marked
//!   in the same transaction, and never taken over twice (the app may have changed or deleted it since).
//! * What is imported is **merged** into what is there: into nothing at the first start, into the work done since when
//!   an earlier attempt failed, and into the first origin's data when two origins of the old app hold the same
//!   database. Documents merge like the replicas of two devices; nothing is decided by which copy looks newer.
//! * The source is only read. Its blob files are copied.

use super::db::Work;
use super::{key, lock, Core, Db, Fail, Res};
use std::path::Path;
use crate::blob::{Blob, BlobFile, BlobReader};
use ihn_app::store::schema::{kv, DocRecord};
use ihn_app::store::sv::{hex, Value};
use ihn_app::store::{v5, Tx as StoreTx, DB_NAME};
use ihn_core::codec::Writer;
use ihn_core::doc::Doc;
use ihn_core::op::{Background, Body};
use ihn_core::snapshot::{self, Loader};
pub use ihn_legacy::Profile;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

const TRIED: &str = "import-tried";
/// What one attempt counts: a little when it starts, for a profile that ends the process every time, and much when the
/// reader has answered, because it will say the same again. A full disk or the user closing the app is not its fault.
const STARTED: u32 = 1;
const ANSWERED: u32 = 9;
const ENOUGH: u32 = 30;
/// Before the name of what is taken over already.
const TAKEN: &str = "imported:";
/// About as much is written in one transaction.
const BATCH: (usize, u64) = (500, 64 << 20);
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
    /// Something is left for the next start: why, how many records of it were kept aside, and what was taken over.
    Incomplete(String, usize, Report),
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
    /// Starts an attempt to read the profile `dir`. False: this version has failed often enough on the same files, and
    /// would again; only the start would be slower.
    pub fn import_try(&self, dir: &Path, version: &str) -> bool { self.import_count(dir, version, STARTED) }
    /// The attempt ended, and something in the profile could not be read.
    pub fn import_failed(&self, dir: &Path, version: &str) { self.import_count(dir, version, ANSWERED); }

    fn import_count(&self, dir: &Path, version: &str, add: u32) -> bool {
        let print = fingerprint(dir, version);
        let (tx, rx) = std::sync::mpsc::channel();
        self.call(move |db| {
            let old = db.meta(TRIED).ok().flatten().unwrap_or_default();
            let n = old.strip_prefix(&print).and_then(|n| n.trim().parse::<u32>().ok()).unwrap_or(0);
            if n < ENOUGH {
                let _ = db.set_meta(TRIED, &format!("{print} {}", n + add));
            }
            drop(tx.send(n < ENOUGH));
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
            let mut local = Vec::new();
            let result = db.import(&profile, &mut local);
            core.ls.adopt(local, db.import_pending().unwrap_or(true));
            drop(tx.send(result));
        });
        rx.recv().unwrap_or_else(|_| Err(Fail::closed()))
    }
}

/// The settings of the sign-in. They belong together: those of two accounts never mix.
const SIGNED_OUT: &str = "inhouse-notes-oauth-v1:signed-out";
const HINT: &str = "drive-hint-email";
const PROFILE: &str = "drive-profile-v1";
const GRANT: &str = "inhouse-notes-oauth-v1";
/// What signs in without asking. Nothing of it survives a sign-out.
const CREDENTIALS: [&str; 5] = [GRANT, "drive-token-v1", "drive-refresh-token-v1", "drive-remember-v1", "drive-consent-granted"];
/// Leftovers of an attempt; they say nothing about an account.
const REST: [&str; 4] = ["inhouse-notes-oauth-v1:transaction", "drive-pkce-verifier-v1", "google-scope-version-v1", "google-granted-scopes-v1"];

fn of_account(k: &str) -> bool { k == SIGNED_OUT || k == HINT || k == PROFILE || CREDENTIALS.contains(&k) || REST.contains(&k) }

/// The state of a sign-in, from whatever holds its settings.
struct SignIn {
    out: bool,
    credentials: bool,
    email: Option<String>,
}
impl SignIn {
    fn new(get: impl Fn(&str) -> Option<String>) -> SignIn {
        let get = |k: &str| get(k).filter(|v| !v.trim().is_empty());
        let of = |k: &str| get(k).and_then(|v| serde_json::from_str::<serde_json::Value>(&v).ok()?.get("email")?.as_str().map(String::from)).filter(|v| !v.trim().is_empty());
        let email = get(HINT).or_else(|| of(PROFILE)).or_else(|| of(GRANT)).map(|e| e.trim().to_lowercase());
        SignIn { out: get(SIGNED_OUT).as_deref() == Some("1"), credentials: CREDENTIALS[..4].iter().any(|k| get(k).is_some()), email }
    }
    /// There is an account, or there was one until its user signed out.
    fn known(&self) -> bool { self.out || self.credentials || self.email.is_some() }
}

/// The settings to take over now, except those of the sign-in. The app's own origin first: where both have one, that
/// one counts, also when it could not be read.
fn local(p: &Profile) -> impl Iterator<Item = (&String, &String)> {
    let of = |o: &str| p.local_storage.get(o);
    let unread = |k: &String| p.unread_local.iter().any(|u| u.0 == ihn_legacy::APP && u.1.as_ref() == Some(k));
    of(ihn_legacy::APP).into_iter().chain(of(ihn_legacy::SHELL)).flatten().filter(move |e| !unread(e.0) && !of_account(e.0))
}

/// The sign-in to take over: the one of the app's own origin, or the shell's when the app never had one. `None`: some
/// of it could not be read yet, so it is not known.
fn sign_in<'a>(p: &'a Profile, native: &SignIn) -> Option<Vec<(&'a String, &'a String)>> {
    for origin in [ihn_legacy::APP, ihn_legacy::SHELL] {
        if p.unread_local.iter().any(|u| u.0 == origin && u.1.as_deref().is_none_or(of_account)) {
            return None;
        }
        let Some(keys) = p.local_storage.get(origin) else { continue };
        let old = SignIn::new(|k| keys.get(k).cloned());
        if !old.known() {
            continue;
        }
        // What the user has done in this app since counts.
        let other = native.known() && (native.out || native.email.is_none() || native.email != old.email);
        let keys = keys.iter().filter(|(k, _)| of_account(k) && !(old.out && (CREDENTIALS.contains(&&k[..]) || REST.contains(&&k[..]))));
        return Some(if other { Vec::new() } else { keys.collect() });
    }
    Some(Vec::new())
}

/// The mark of a setting that was taken over, or that the app has deleted since: it does not come back.
pub(super) fn local_mark(k: &str) -> String { format!("{TAKEN}local:{k}") }

impl super::ls::Ls {
    /// Imported keys, on the disk already. What the app has done with one in the meantime counts.
    fn adopt(&self, new: Vec<(String, String)>, pending: bool) {
        let mut s = lock(&self.0);
        s.pending = pending;
        // A sign-in or sign-out that is not on the disk yet decides about all of it.
        let changed = new.iter().any(|(k, _)| of_account(k)) && [SIGNED_OUT, HINT, PROFILE].iter().chain(&CREDENTIALS).any(|k| s.changed(k));
        for (k, v) in new {
            if changed && of_account(&k) {
                s.touch(&k);
                continue;
            }
            if !s.map.contains_key(&k) && !s.changed(&k) {
                s.size += super::ls::units(&k) + super::ls::units(&v);
                s.map.insert(k, v);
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
    fn is_empty(&self) -> bool { self.record.is_none() && self.chunks.is_empty() && self.ops.is_empty() }
    fn owner(&self) -> Option<String> { self.record.as_ref().map(|r| r.account.trim().to_lowercase()) }
    /// The document as a session would load it, or `None` when a part of it is damaged or missing: its version vector
    /// would claim strokes that are not there.
    fn doc(&self) -> Option<ihn_core::doc::Doc> {
        let mut loader = Loader::default();
        let header = self.chunks.first().and_then(|c| key::decode(&c.0)).is_some_and(|k| k.items().get(1).and_then(Value::as_f64) == Some(0.0));
        let declared = self.record.as_ref().and_then(|r| r.chunks);
        if (!self.chunks.is_empty() || declared.is_some()) && !header || declared.is_some_and(|n| self.chunks.len() <= n as usize) {
            return None;
        }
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
    r.chunks = Some(chunks.len() as u32 - 1);
    // Neither the relay nor the PDF in Drive can have all of it.
    r.flags.relay_pending = true;
    r.flags.export_pending = true;
    Some((r, chunks))
}

/// Same content; `blob` compares the blobs of two handles.
fn same(a: &Value, b: &Value, blob: &mut dyn FnMut(u32, u32) -> bool) -> bool {
    match (a, b) {
        (Value::Blob { obj: a, size: x, mime: m }, Value::Blob { obj: b, size: y, mime: n }) => x == y && m == n && blob(*a, *b),
        (Value::Arr(a), Value::Arr(b)) | (Value::Set(a), Value::Set(b)) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b, blob)),
        (Value::Obj(a), Value::Obj(b)) => a.len() == b.len() && a.iter().all(|(k, a)| b.iter().find(|f| f.0 == *k).is_some_and(|f| same(a, &f.1, blob))),
        (Value::Map(a), Value::Map(b)) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(&a.0, &b.0, blob) && same(&a.1, &b.1, blob)),
        _ => a == b,
    }
}

/// Byte by byte; what cannot be read is not equal to anything.
fn same_bytes(a: &Blob, b: &Blob) -> bool {
    let (mut a, mut b) = (BlobReader::new(a), BlobReader::new(b));
    let (mut x, mut y) = (vec![0; 64 << 10], vec![0; 64 << 10]);
    let mut at = 0;
    a.len == b.len && loop {
        let n = (a.len - at).min(x.len() as u64) as usize;
        if n == 0 {
            break true;
        }
        if a.read_at(at, &mut x[..n]).is_err() || b.read_at(at, &mut y[..n]).is_err() || x[..n] != y[..n] {
            break false;
        }
        at += n as u64;
    }
}

/// What is taken over together.
fn unit(database: &str, store: &str, k: &Value) -> String {
    match (database, store) {
        (DB_NAME, "docs" | "chunks" | "ops") => format!("doc:{}", doc_of(k)),
        // The working copy of one document, spread over all its stores.
        (v5::NOTEBOOK_DB | v5::BACKGROUND_NOTEBOOK_DB, _) => "all".into(),
        // A document and what waits for its upload.
        (v5::OFFLINE_DB, "documents" | "outbox") => format!("doc:{}", k.as_str().or_else(|| k.items().iter().rev().find_map(Value::as_str)).unwrap_or("")),
        _ => format!("{store}:{}", hex(&key::encode(k).unwrap_or_default())),
    }
}

/// The keys in `assets` of what the pages of a document show.
fn assets(doc: &Doc) -> BTreeSet<String> {
    let pages = doc.pages.values().filter_map(|p| match p.background.v {
        Background::Pdf { asset, .. } | Background::Custom { asset } => Some(asset),
        Background::Template => None,
    });
    let images = doc.items.values().filter_map(|i| match (&i.body.v, i.deleted.v) {
        (Body::Image { asset, .. }, false) => Some(*asset),
        _ => None,
    });
    pages.chain(images).chain(ihn_core::history::needed_assets(doc)).map(|h| hex(&h)).collect()
}

type Rows<'a> = Vec<(Vec<u8>, &'a ihn_legacy::Record)>;

#[derive(Clone)]
struct Source<'a> {
    origin: &'a str,
    name: &'a str,
    version: u32,
    stores: Vec<(&'a str, Rows<'a>)>,
}

impl<'a> Source<'a> {
    fn empty(&self) -> Source<'a> { Source { stores: self.stores.iter().map(|s| (s.0, Vec::new())).collect(), ..*self } }
    fn len(&self) -> usize { self.stores.iter().map(|s| s.1.len()).sum() }
    fn mark(&self, unit: &str) -> String { format!("{TAKEN}{}:{}:{unit}", self.origin, self.name) }

    fn documents(&self) -> BTreeMap<&'a str, Parts> {
        let mut out: BTreeMap<&str, Parts> = BTreeMap::new();
        for (store, rows) in &self.stores {
            for (k, r) in rows {
                let part = || (k.clone(), r.value.clone());
                match *store {
                    "docs" => out.entry(doc_of(&r.key)).or_default().record = Some(DocRecord::from_value(&r.value)),
                    "chunks" => out.entry(doc_of(&r.key)).or_default().chunks.push(part()),
                    "ops" => out.entry(doc_of(&r.key)).or_default().ops.push(part()),
                    _ => {}
                }
            }
        }
        out
    }

    /// Splits off the rows of the units in `held`.
    fn split(&mut self, held: &BTreeSet<String>) -> Source<'a> {
        let mut out = self.empty();
        for ((store, rows), o) in self.stores.iter_mut().zip(&mut out.stores) {
            (o.1, *rows) = std::mem::take(rows).into_iter().partition(|(_, r)| held.contains(&unit(self.name, store, &r.key)));
        }
        out
    }

    /// The rows as pieces for one transaction each, with the units in them. The documents come last: what they refer
    /// to, and the numbers of this device, are there before them.
    fn pieces(&self) -> Vec<(Source<'a>, Vec<String>)> {
        let mut units: BTreeMap<(bool, String), Vec<(usize, &(Vec<u8>, &'a ihn_legacy::Record))>> = BTreeMap::new();
        for (i, (store, rows)) in self.stores.iter().enumerate() {
            for row in rows {
                let unit = unit(self.name, store, &row.1.key);
                units.entry((unit.starts_with("doc:"), unit)).or_default().push((i, row));
            }
        }
        let mut out: Vec<(Source, Vec<String>)> = Vec::new();
        let mut full = (BATCH.0, 0);
        for ((_, unit), rows) in units {
            if full.0 >= BATCH.0 || full.1 >= BATCH.1 {
                out.push((self.empty(), Vec::new()));
                full = (0, 0);
            }
            let Some((piece, names)) = out.last_mut() else { break };
            names.push(unit);
            for (i, row) in rows {
                full = (full.0 + 1, full.1 + size(&row.1.value));
                piece.stores[i].1.push((row.0.clone(), row.1));
            }
        }
        out
    }
}

impl Db {
    pub(super) fn import_pending(&self) -> Res<bool> { Ok(self.meta(MARK)?.as_deref() != Some(DONE)) }

    /// `new`: the settings that were taken over now.
    fn import(&mut self, p: &Profile, new: &mut Vec<(String, String)>) -> Res<Outcome> {
        if !self.import_pending()? {
            return Ok(Outcome::Already);
        }
        let found = blobs(p);
        let mut lost = p.unread.len() + p.unread_local.len();
        // What is complete, and what is not, of every database.
        let mut sources: Vec<(Source, Source)> = Vec::new();
        for d in &p.databases {
            let (mut stores, mut held) = (Vec::new(), BTreeSet::new());
            // Records that are known to exist and could not be read hold back what they belong to; without a key, all
            // that they may belong to.
            let mut unknown = false;
            let mut open: BTreeSet<Option<&str>> = BTreeSet::new();
            for u in p.unread.iter().filter(|u| u.origin == d.origin && u.database == d.name) {
                match (&u.store, &u.key) {
                    (Some(s), Some(k)) => drop(held.insert(unit(&d.name, s, k))),
                    (Some(s), None) if d.name == DB_NAME && s == "assets" => unknown = true,
                    // Independent of each other.
                    (Some(s), None) if d.name == DB_NAME && !matches!(&s[..], "docs" | "chunks" | "ops") => {}
                    (s, _) => drop(open.insert(s.as_deref())),
                }
            }
            for s in &d.stores {
                let whole = |r: &ihn_legacy::Record| handles(&r.value).iter().all(|h| matches!(found.get(*h as usize), Some(Some(_))));
                let mut rows: Rows = Vec::new();
                for r in &s.records {
                    match key::encode(&r.key).filter(|_| whole(r)) {
                        Some(k) => {
                            let unit = unit(&d.name, &s.name, &r.key);
                            if open.contains(&None) || !open.is_empty() && (unit == "all" || unit.starts_with("doc:")) {
                                held.insert(unit);
                            }
                            rows.push((k, r));
                        }
                        None => {
                            lost += 1;
                            held.insert(unit(&d.name, &s.name, &r.key));
                        }
                    }
                }
                stores.push((&s.name[..], rows));
            }
            let mut source = Source { origin: &d.origin, name: &d.name, version: u32::try_from(d.version).unwrap_or(u32::MAX), stores };
            if d.name == DB_NAME && (unknown || held.iter().any(|u| u.starts_with("assets:"))) {
                let there: BTreeSet<&str> = source.stores.iter().filter(|s| s.0 == "assets").flat_map(|s| &s.1).filter_map(|r| r.1.key.as_str()).collect();
                for (id, parts) in source.documents() {
                    let missing = |a: &String| unknown && !there.contains(&a[..]) || held.contains(&unit(DB_NAME, "assets", &a.as_str().into()));
                    if parts.doc().is_some_and(|doc| assets(&doc).iter().any(missing)) {
                        held.insert(format!("doc:{id}"));
                    }
                }
            }
            let rest = source.split(&held);
            sources.push((source, rest));
        }
        sources.sort_by_key(|s| s.0.origin != ihn_legacy::APP);
        let incoming: Vec<Blob> = found.into_iter().map(Option::unwrap_or_default).collect();
        if !p.issues.is_empty() {
            let why = format!("{} parts of the profile could not be read ({})", p.issues.len(), p.issues.first().map_or(String::new(), |e| e.to_string()));
            let kept = self.import_run(&incoming, |db, work| {
                let mut n = 0;
                for (a, b) in &sources {
                    n += db.keep_source("salvage", a, work)? + db.keep_source("salvage", b, work)?;
                }
                Ok(n)
            })?;
            return Ok(Outcome::Incomplete(why, kept, Report::default()));
        }

        let mut report = Report::default();
        for (s, _) in &mut sources {
            let mut taken = BTreeSet::new();
            for (store, rows) in &s.stores {
                for (_, r) in rows {
                    let unit = unit(s.name, store, &r.key);
                    if !taken.contains(&unit) && self.meta(&s.mark(&unit))?.is_some() {
                        taken.insert(unit);
                    }
                }
            }
            s.split(&taken);
            for (piece, units) in s.pieces() {
                let mut now = report;
                self.import_run(&incoming, |db, work| {
                    if v5::DATABASES.contains(&s.name) {
                        db.migrate_again(work)?;
                    }
                    db.merge_source(&piece, work, &mut now)?;
                    units.iter().try_for_each(|u| Ok(db.set_meta(&piece.mark(u), "")?))
                })?;
                report = now;
                #[cfg(test)]
                tests::piece()?;
            }
        }
        let left: usize = lost + sources.iter().map(|s| s.1.len()).sum::<usize>();
        let first = self.meta(&format!("{TAKEN}stores"))?.is_none();
        let (keys, kept) = self.import_run(&incoming, |db, work| {
            let (mut keys, mut kept) = (Vec::new(), 0);
            for (whole, rest) in &sources {
                if rest.len() > 0 {
                    kept += db.keep_source("salvage", rest, work)?;
                } else if first {
                    // Also the databases and stores without records.
                    db.import_database(whole.name, whole.version)?;
                    whole.stores.iter().try_for_each(|s| db.create_store(whole.name, s.0))?;
                }
            }
            db.set_meta(&format!("{TAKEN}stores"), "")?;
            let native = |k: &str| db.setting(k).ok().flatten();
            let account = sign_in(p, &SignIn::new(native));
            let decided = account.is_some();
            for (k, v) in local(p).chain(account.into_iter().flatten()) {
                let mark = local_mark(k);
                if db.meta(&mark)?.is_none() {
                    if db.import_local(k, v)? == 1 {
                        keys.push((k.clone(), v.clone()));
                    }
                    db.set_meta(&mark, "")?;
                }
            }
            if decided {
                [SIGNED_OUT, HINT, PROFILE].iter().chain(&CREDENTIALS).chain(&REST).try_for_each(|k| db.set_meta(&local_mark(k), ""))?;
            }
            if left == 0 {
                db.set_meta(MARK, DONE)?;
                db.forget_meta(TAKEN)?;
            }
            Ok((keys, kept))
        })?;
        report.keys = keys.len();
        *new = keys;
        Ok(if left == 0 { Outcome::Complete(report) } else { Outcome::Incomplete(format!("{lost} records could not be read"), kept, report) })
    }

    /// The app looks once for data of 5.x and then never again; now there is some.
    fn migrate_again(&mut self, work: &mut Work) -> Res<()> {
        self.import_database(DB_NAME, ihn_app::store::DB_VERSION)?;
        ihn_app::store::STORES.iter().try_for_each(|s| self.create_store(DB_NAME, s))?;
        for (k, mut v) in self.import_all(DB_NAME, "kv")? {
            if key::decode(&k).is_some_and(|k| k.items().get(1).and_then(Value::as_str) == Some(kv::MIGRATION)) && v.get("deleted").flag() {
                v.set("deleted", false.into());
                self.import_put(DB_NAME, "kv", &k, &v, work)?;
            }
        }
        Ok(())
    }

    /// The value of the store `old` has the content of the incoming `new`.
    fn stored(&self, old: &Value, new: &Value, work: &Work) -> bool {
        same(old, new, &mut |a, b| match (self.load_blob(a as i64), work.incoming.get(b as usize)) {
            (Ok(a), Some(b)) => same_bytes(&a, b),
            _ => false,
        })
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
                if self.import_get(&name, store, k)?.is_none_or(|old| !self.stored(&old, &r.value, work)) {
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
                    Some(old) if self.stored(&old, &r.value, work) => None,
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

    fn parts(&mut self, database: &str, id: &str) -> Res<Parts> {
        let record = self.import_get(database, "docs", &key::encode(&id.into()).ok_or_else(Fail::data)?)?.map(|v| DocRecord::from_value(&v));
        Ok(Parts { record, chunks: self.import_group(database, "chunks", id)?, ops: self.import_group(database, "ops", id)? })
    }

    /// Merges the documents that exist on both sides; true when one of them could not be merged.
    fn merge_docs(&mut self, s: &Source, work: &mut Work, report: &mut Report, done: &mut BTreeSet<String>) -> Res<bool> {
        let theirs = s.documents();
        for store in ["docs", "chunks", "ops"] {
            self.create_store(s.name, store)?;
        }
        let mut conflict = false;
        for (id, mut other) in theirs {
            let mut mine = self.parts(s.name, id)?;
            if mine.is_empty() {
                continue;
            }
            done.insert(id.to_string());
            // The rows of another account wait beside these, where `doc::session` looks for them when it is used again.
            let parked = other.record.as_ref().filter(|_| mine.record.is_some() && mine.owner() != other.owner()).map(|r| StoreTx::parked_key(id, &r.account));
            let id = parked.as_deref().unwrap_or(id);
            if parked.is_some() {
                mine = self.parts(s.name, id)?;
                for (k, _) in other.chunks.iter_mut().chain(&mut other.ops) {
                    let Some(Value::Arr(mut parts)) = key::decode(k) else { return Err(Fail::data()) };
                    *parts.first_mut().ok_or_else(Fail::data)? = id.into();
                    *k = key::encode(&Value::Arr(parts)).ok_or_else(Fail::data)?;
                }
            }
            let doc_key = key::encode(&id.into()).ok_or_else(Fail::data)?;
            if mine.is_empty() {
                for (store, rows) in [("chunks", &other.chunks), ("ops", &other.ops)] {
                    for (k, v) in rows {
                        self.import_put(s.name, store, k, v, work)?;
                    }
                }
                if let Some(r) = &other.record {
                    self.import_put(s.name, "docs", &doc_key, &r.to_value(), work)?;
                }
                report.records += 1 + other.chunks.len() + other.ops.len();
                continue;
            }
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
                let more: Vec<Value> = b.iter().filter(|b| !a.iter().any(|a| same(a, b, &mut |_, _| false))).cloned().collect();
                return Some(Value::Arr([a.clone(), more].concat()));
            }
            // An empty one: the app looked before there was anything.
            if name == kv::MIGRATION && old.get("docs").items().is_empty() {
                return Some(new.clone());
            }
            // Ids are never given out twice.
            (name.starts_with(kv::CTR) && new.as_f64() > old.as_f64()).then(|| new.clone())
        }
        _ => None,
    }
}

/// The bytes of a value's blobs and largest parts.
fn size(v: &Value) -> u64 {
    match v {
        Value::Blob { size, .. } => *size as u64,
        Value::Bytes(b) => b.len() as u64,
        Value::Str(s) => s.len() as u64,
        Value::Arr(a) | Value::Set(a) => a.iter().map(size).sum(),
        Value::Obj(f) => f.iter().map(|f| size(&f.1)).sum(),
        Value::Map(m) => m.iter().map(|(k, v)| size(k) + size(v)).sum(),
        _ => 0,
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
    use ihn_core::doc::{Author, Tx};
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
            ..Default::default()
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

    // Pieces that are still written before the process "ends".
    thread_local!(static PIECES: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) });
    pub(super) fn piece() -> Res<()> {
        match PIECES.get() {
            Some(0) => Err(Fail::closed()),
            n => Ok(PIECES.set(n.map(|n| n - 1))),
        }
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
            let blocked = !p.issues.is_empty();
            assert!(matches!(s.import(p).unwrap(), Outcome::Incomplete(..)), "{what}");
            assert!(s.import_pending(), "{what}");
            if blocked {
                assert!(read(&s, "old", "s").is_empty() && s.ls.get("k").is_none(), "{what}: any record may lack something");
            }
        }
        // The first record was whole in the last attempts, and so were the settings.
        assert_eq!((read(&s, "old", "s").len(), s.ls.get("k").unwrap()), (1, "app".into()));
        assert!(!read(&s, "salvage:https://inhousenotes.com:old", "s").is_empty());
        // Hopeless attempts end until something is different; closing the app is not one.
        let tries = |v: &str| (0..5).filter(|_| s.import_try(&source.0, v) && { s.import_failed(&source.0, v); true }).count();
        assert_eq!((tries("6.3.0"), tries("6.3.0"), tries("6.3.1")), (3, 0, 3));
        std::fs::write(source.0.join("changed"), b"x").unwrap();
        assert_eq!((0..20).filter(|_| s.import_try(&source.0, "6.3.1")).count(), 20);
        assert!(matches!(s.import(profile(&source.0)).unwrap(), Outcome::Complete(_)));
        assert_eq!(read(&s, "old", "s").len(), 2);
    }

    #[test]
    fn a_setting_that_becomes_readable_later_is_taken_and_no_other_one_comes_back() {
        let dir = Dir::new("settings");
        let all = ["kept", "changed", "deleted", "late", "late-set", "late-deleted", "shell-too"];
        let source = |unread: &[&str]| Profile {
            local_storage: [
                (APP.to_string(), all.iter().filter(|k| !unread.contains(k)).map(|k| (k.to_string(), "old".to_string())).collect()),
                (SHELL.to_string(), [("shell-too".to_string(), "shell".to_string())].into()),
            ]
            .into(),
            unread_local: unread.iter().map(|k| (APP.to_string(), Some(k.to_string()))).collect(),
            ..Default::default()
        };
        {
            let s = dir.open();
            assert!(matches!(s.import(source(&all[3..])).unwrap(), Outcome::Incomplete(..)));
            assert_eq!(all.map(|k| s.ls.get(k)), [Some("old"), Some("old"), Some("old"), None, None, None, None].map(|v| v.map(String::from)));
            s.ls.set("changed", "new").unwrap();
            s.ls.set("late-set", "new").unwrap();
            s.ls.set("late-deleted", "new").unwrap();
            s.ls_changed();
            assert!(s.ls.remove("deleted") && s.ls.remove("late-deleted"));
            s.ls_changed();
        }
        for reopened in [false, true] {
            let s = dir.open();
            if !reopened {
                assert!(matches!(s.import(source(&[])).unwrap(), Outcome::Complete(_)));
            }
            assert_eq!(all.map(|k| s.ls.get(k)), [Some("old"), Some("new"), None, Some("old"), Some("new"), None, Some("old")].map(|v| v.map(String::from)));
        }
    }

    #[test]
    fn a_document_that_cannot_be_read_waits_alone() {
        let dir = Dir::new("alone");
        let s = dir.open();
        let ((mut d, _), (mut e, _)) = (doc("d", 1, true), doc("e", 3, false));
        d.origin = APP.into();
        d.stores.iter_mut().zip(e.stores.drain(..)).for_each(|(t, a)| if t.name != "kv" { t.records.extend(a.records) });
        let old = || db(APP, v5::OFFLINE_DB, vec![("documents", vec![(Value::Arr(vec!["a".into(), "x".into()]), Value::from("x"))])]);
        // The first page of `d` refers to a blob that is gone; the 5.x data is not found either.
        let good = d.stores[1].records[1].value.clone();
        d.stores[1].records[1].value = Value::Blob { obj: 0, size: 9.0, mime: String::new() };
        let gone = || ihn_legacy::Blob { path: Some("/nowhere".into()), size: 9, mime: String::new() };
        let mut p = Profile { databases: vec![d], blobs: vec![gone()], ..Default::default() };
        let run = |p: &Profile| s.import(Profile { databases: p.databases.iter().map(copy).collect(), blobs: p.blobs.iter().map(|_| gone()).collect(), ..Default::default() }).unwrap();
        let ids = |store| read(&s, DB_NAME, store).into_iter().map(|r| doc_of(&r.0).to_string()).collect::<BTreeSet<_>>();
        for _ in 0..2 {
            assert!(matches!(run(&p), Outcome::Incomplete(..)));
            assert_eq!((ids("docs"), ids("ops"), ids("chunks")), (["e".into()].into(), ["e".into()].into(), [].into()));
        }
        // Meanwhile the app deletes `e` and finds no data of 5.x.
        let (tx, rx) = std::sync::mpsc::channel();
        s.call(move |db| {
            let r = db.import_run(&[], |db, work| {
                db.import_delete(DB_NAME, "docs", &key::encode(&"e".into()).unwrap(), work)?;
                db.import_put(DB_NAME, "kv", &key::encode(&Value::Arr(vec!["a".into(), kv::MIGRATION.into()])).unwrap(), &Value::obj([("deleted", true.into())]), work)
            });
            tx.send(r.is_ok()).unwrap();
        });
        assert!(rx.recv().unwrap());
        p.databases[0].stores[1].records[1].value = good;
        p.databases.push(old());
        assert!(matches!(run(&p), Outcome::Complete(_)));
        assert_eq!((ids("docs"), ids("chunks")), (["d".into()].into(), ["d".into()].into()), "what was taken over does not come back");
        let migration = read(&s, DB_NAME, "kv").into_iter().find(|r| r.0.items()[1].as_str() == Some(kv::MIGRATION)).unwrap();
        assert!(!migration.1.get("deleted").flag(), "the app looks for data of 5.x again");
    }

    #[test]
    fn records_the_reader_could_not_read_hold_back_what_they_belong_to() {
        let key = |id: &str| Some(Value::Arr(vec![id.into(), 0.0.into()]));
        let cases: [(&str, Option<&str>, Option<Value>, &[&str]); 7] = [
            ("nothing", None, None, &["d", "e"]),
            ("a page of d", Some("chunks"), key("d"), &["e"]),
            ("a stroke of some document", Some("ops"), None, &[]),
            ("a number of the device", Some("kv"), None, &["d", "e"]),
            ("a picture that no document shows", Some("assets"), None, &["d", "e"]),
            ("anything", None, None, &[]),
            ("a document nobody knew of", Some("docs"), Some("f".into()), &["d", "e"]),
        ];
        for (i, (what, store, k, want)) in cases.into_iter().enumerate() {
            let dir = Dir::new("unread");
            let s = dir.open();
            let ((mut d, _), (mut e, _)) = (doc("d", 1, true), doc("e", 3, true));
            d.origin = APP.into();
            d.stores.iter_mut().zip(e.stores.drain(..)).for_each(|(t, a)| if t.name != "kv" { t.records.extend(a.records) });
            let mut p = Profile { databases: vec![d], ..Default::default() };
            if i > 0 {
                p.unread.push(ihn_legacy::Unread { origin: APP.into(), database: DB_NAME.into(), store: store.map(String::from), key: k });
            }
            assert_eq!(matches!(s.import(p).unwrap(), Outcome::Incomplete(..)), i > 0, "{what}");
            let ids: Vec<String> = read(&s, DB_NAME, "docs").into_iter().map(|r| doc_of(&r.0).to_string()).collect();
            assert_eq!(ids, want, "{what}");
            let kept = read(&s, "salvage:https://inhousenotes.com:inhouse-notes-v6", "docs").len();
            assert_eq!(kept, 2 - want.len(), "{what}");
        }
    }

    fn copy(d: &Database) -> Database {
        let stores = d.stores.iter().map(|s| (&s.name[..], s.records.iter().map(|r| (r.key.clone(), r.value.clone())).collect())).collect();
        db(&d.origin, &d.name, stores)
    }

    #[test]
    fn an_import_that_was_stopped_goes_on() {
        let dir = Dir::new("stopped");
        let rows = || (0..1800).map(|i| (Value::Num(i as f64), Value::from("v"))).collect::<Vec<_>>();
        let p = || Profile { databases: vec![db(APP, "old", vec![("s", rows())])], ..Default::default() };
        for n in [500, 1000, 1500] {
            let s = dir.open();
            s.call(|_| PIECES.set(Some(0)));
            assert!(s.import(p()).is_err() && s.import_pending());
            let (tx, rx) = std::sync::mpsc::channel();
            s.call(move |db| tx.send(db.import_all("old", "s").unwrap().len()).unwrap());
            assert_eq!(rx.recv().unwrap(), n);
        }
        let s = dir.open();
        assert_eq!(s.import(p()).unwrap(), Outcome::Complete(Report { records: 300, merged: 0, keys: 0 }));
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
    fn the_documents_of_two_accounts_wait_side_by_side() {
        let dir = Dir::new("owners");
        let s = dir.open();
        let make = |n, unread: bool| {
            let ((mut mine, want), (mut theirs, other)) = (doc("d", 1, true), doc("d", n, n == 2));
            (mine.origin, theirs.origin) = (APP.into(), SHELL.into());
            let row = &mut theirs.stores[0].records[0];
            row.value = DocRecord { account: "b".into(), ..DocRecord::from_value(&row.value) }.to_value();
            let mut p = Profile { databases: vec![mine, theirs], ..Default::default() };
            if unread {
                p.unread.push(ihn_legacy::Unread { origin: APP.into(), database: DB_NAME.into(), store: Some("kv".into()), key: Some("x".into()) });
            }
            (p, want, other)
        };
        let check = |docs: [(&str, &str, &Doc); 2]| {
            for (id, account, want) in docs {
                let of = |store| read(&s, DB_NAME, store).into_iter().filter(|r| doc_of(&r.0) == id).map(|r| (key::encode(&r.0).unwrap(), r.1)).collect::<Vec<_>>();
                let parts = Parts { record: Some(DocRecord::from_value(&of("docs")[0].1)), chunks: of("chunks"), ops: of("ops") };
                assert_eq!(parts.record.as_ref().unwrap().account, account);
                assert_eq!(snapshot::encode(&parts.doc().unwrap()).0, snapshot::encode(want).0);
            }
        };
        let (p, want, other) = make(2, true);
        assert!(matches!(s.import(p).unwrap(), Outcome::Incomplete(_, _, Report { merged: 0, .. })));
        check([("d", "a", &want), ("d\nb", "b", &other)]);
        // What waits is taken over once, like everything else.
        let (p, ..) = make(2, false);
        assert!(matches!(s.import(p).unwrap(), Outcome::Complete(Report { merged: 0, .. })));
        check([("d", "a", &want), ("d\nb", "b", &other)]);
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

    /// The size and the type of two blobs say nothing about their content.
    #[test]
    fn records_that_differ_in_the_bytes_of_a_blob_are_both_kept() {
        let (dir, source) = (Dir::new("bytes"), Dir::new("bytes-source"));
        // Kept as files and inside of the database.
        for (round, len) in [200_000usize, 100].into_iter().enumerate() {
            let dir = Dir(dir.0.join(round.to_string()));
            let mut bytes = vec![7u8; len];
            let one = source.0.join("one");
            std::fs::write(&one, &bytes).unwrap();
            bytes[len - 1] = 8;
            let two = source.0.join("two");
            std::fs::write(&two, &bytes).unwrap();
            let blob = |path: &Path| ihn_legacy::Blob { path: Some(path.into()), size: len as u64, mime: "a/b".into() };
            let v = |obj| Value::Arr(vec![Value::obj([("b", Value::Blob { obj, size: len as f64, mime: "a/b".into() })])]);
            let p = Profile {
                databases: vec![db(APP, "v5", vec![("s", vec![("same".into(), v(0)), ("other".into(), v(0))])]), db(SHELL, "v5", vec![("s", vec![("same".into(), v(1)), ("other".into(), v(2))])])],
                blobs: vec![blob(&one), blob(&one), blob(&two)],
                ..Default::default()
            };
            let s = dir.open();
            assert!(matches!(s.import(p).unwrap(), Outcome::Complete(_)));
            let last = |name: &str| read(&s, name, "s")[0].2.iter().map(|b| (b.len(), b[len - 1])).collect::<Vec<_>>();
            assert_eq!(last("v5"), [(len, 7), (len, 7)]);
            assert_eq!(last("kept:https://localhost:v5"), [(len, 8), (len, 7)], "in the order of the keys");
        }
    }
}
