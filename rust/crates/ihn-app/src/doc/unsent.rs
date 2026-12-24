//! A second copy, in `localStorage`, of batches of this browser that are not in Drive yet.
//!
//! Chromium drops the whole IndexedDB of an origin when one of its files is damaged, which a kill during a write can
//! do (docs/v6/RESEARCH-idb-kill.md); `localStorage` is another store and stays. A batch that is still unsealed at the
//! second look ([`super::session`], every 3 s) is copied; in normal online writing none is. It is removed once Drive
//! has it. At the next start copies that the database lacks are put back into the journal, with a `docs` record that is
//! waiting to be uploaded, and the normal paths open, merge and send them. Images are not copied.
//!
//! `ihn-unsent`: one line per account, document and actor, tab-separated: `account doc actor lo hi bytes created
//! parent name`. `ihn-unsent:<account>:<doc>:<actor>:<seq>`: the batch in base64. Only the web needs it: native code
//! has SQLite.

use crate::store::schema::{DocRecord, Flags, IdMap};
use crate::store::sv::{hex16, unhex16, Value};
use crate::store::{Key, Put, Store, Tx};
use crate::{Host, LsOp};
use ihn_core::codec::{b64_decode, b64_encode};
use ihn_core::id::ActorId;
use ihn_core::snapshot;
use ihn_core::stamp::VersionVector;

const INDEX: &str = "ihn-unsent";
/// All copies together (characters); `localStorage` has 5 million for everything.
const LIMIT: usize = 2_000_000;
const ON: bool = cfg!(any(target_arch = "wasm32", test));

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub account: String,
    pub doc: String,
    pub actor: u64,
    pub lo: u32,
    pub hi: u32,
    bytes: usize,
    created: bool,
    parent: String,
    name: String,
}

fn read(host: &mut dyn Host) -> Vec<Line> {
    if !ON {
        return Vec::new();
    }
    let text = host.ls(LsOp::Get, INDEX, None).unwrap_or_default();
    let line = |l: &str| {
        let f: Vec<&str> = l.split('\t').collect();
        let [account, doc, actor, lo, hi, bytes, created, parent, name] = f[..] else { return None };
        Some(Line {
            account: account.into(), doc: doc.into(), actor: unhex16(actor)?, lo: lo.parse().ok()?, hi: hi.parse().ok()?,
            bytes: bytes.parse().ok()?, created: created == "1", parent: parent.into(), name: name.into(),
        })
    };
    text.lines().filter_map(line).collect()
}

fn write(host: &mut dyn Host, lines: &[Line]) {
    if lines.is_empty() {
        host.ls(LsOp::Remove, INDEX, None);
        return;
    }
    let mut text = String::new();
    for l in lines {
        let row: [&str; 9] = [&l.account, &l.doc, &hex16(l.actor), &l.lo.to_string(), &l.hi.to_string(), &l.bytes.to_string(), if l.created { "1" } else { "0" }, &l.parent, &l.name];
        text.push_str(&row.join("\t"));
        text.push('\n');
    }
    host.ls(LsOp::Set, INDEX, Some(&text));
}

fn key(l: &Line, seq: u32) -> String { format!("{INDEX}:{}:{}:{}:{seq}", l.account, l.doc, hex16(l.actor)) }

/// Drive has the batch: in this installation's relay file or in a PDF.
fn in_drive(r: &DocRecord, exports: &[VersionVector], actor: u64, seq: u32) -> bool {
    r.relay.sealed.get(actor).is_some_and(|&s| s >= seq) || exports.iter().any(|vv| vv.contains(ActorId(actor), seq))
}
fn exports(r: &DocRecord) -> Vec<VersionVector> { r.exports.iter().filter_map(|x| VersionVector::from_bytes(&x.1)).collect() }

/// Removes the copies at the start of a line that Drive has. False when none is left.
fn trim(host: &mut dyn Host, l: &mut Line, r: &DocRecord, exports: &[VersionVector]) -> bool {
    while l.lo <= l.hi && in_drive(r, exports, l.actor, l.lo) {
        host.ls(LsOp::Remove, &key(l, l.lo), None);
        l.lo += 1;
    }
    l.lo <= l.hi
}

/// One look at the open document: copies the batches of `actor` up to `through` that Drive still lacks, and removes the
/// copies it has. True while copies are left.
pub fn keep<'a>(host: &mut dyn Host, doc: &str, r: &DocRecord, actor: u64, through: u32, journal: impl Iterator<Item = (u32, &'a [u8])>) -> bool {
    if !ON {
        return false;
    }
    let (old, exports) = (read(host), exports(r));
    let mut lines = old.clone();
    let mut used: usize = lines.iter().map(|l| l.bytes).sum();
    let ours = |l: &Line| l.account == r.account && l.doc == doc;
    let mut at = lines.iter().position(|l| ours(l) && l.actor == actor);
    for (seq, bytes) in journal {
        if seq > through || at.is_some_and(|i| seq <= lines[i].hi) || in_drive(r, &exports, actor, seq) {
            continue;
        }
        let text = b64_encode(bytes, false);
        if used + text.len() > LIMIT {
            break;
        }
        let i = *at.get_or_insert_with(|| {
            let parent = r.drive_meta.get("parents").items().first().map(Value::text).unwrap_or_default();
            let clean = |s: &str| s.replace(['\t', '\n', '\r'], " ");
            lines.push(Line { account: r.account.clone(), doc: doc.into(), actor, lo: seq, hi: seq, bytes: 0, created: true, parent: clean(&parent), name: clean(&r.name) });
            lines.len() - 1
        });
        if host.ls(LsOp::Set, &key(&lines[i], seq), Some(&text)).is_none() {
            break; // no room
        }
        used += text.len();
        (lines[i].hi, lines[i].bytes) = (seq, lines[i].bytes + text.len());
    }
    let mut left = false;
    lines.retain_mut(|l| {
        if !ours(l) {
            return true;
        }
        l.created = r.flags.created;
        let some = trim(host, l, r, &exports) && l.bytes > 0;
        left |= some;
        some
    });
    if lines != old {
        write(host, &lines);
    }
    left
}

/// The documents of an account that have copies.
pub fn docs(host: &mut dyn Host, account: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for l in read(host).into_iter().filter(|l| l.account == account) {
        if !out.contains(&l.doc) {
            out.push(l.doc);
        }
    }
    out
}

/// Puts back what the store lacks of a document (`ops` = the keys of its journal), and removes the copies of what Drive
/// has. True when `t` got something.
pub fn restore(host: &mut dyn Host, t: &mut Tx, account: &str, doc: &str, record: Option<&DocRecord>, ops: &[(u64, u32)]) -> bool {
    if record.is_some_and(|r| r.account != account) {
        return false; // the other account's rows are exchanged first (`session::load`)
    }
    let old = read(host);
    let mut lines = old.clone();
    let none = DocRecord::default();
    let r = record.unwrap_or(&none);
    let (exports, vv) = (exports(r), VersionVector::from_bytes(&r.vv).unwrap_or_default());
    let mut seqs = IdMap::default();
    let mut lost: Option<Line> = None;
    lines.retain_mut(|l| {
        if l.account != account || l.doc != doc {
            return true;
        }
        if !trim(host, l, r, &exports) {
            return false;
        }
        for seq in l.lo..=l.hi {
            if vv.contains(ActorId(l.actor), seq) || ops.contains(&(l.actor, seq)) || in_drive(r, &exports, l.actor, seq) {
                continue;
            }
            let Some(bytes) = host.ls(LsOp::Get, &key(l, seq), None).and_then(|text| b64_decode(text.as_bytes())) else { continue };
            if snapshot::decode_batch(&bytes).is_ok_and(|b| b.actor.0 == l.actor && b.seq == seq) {
                t.ops_put(doc, l.actor, seq, &bytes);
                seqs.insert(l.actor, seq);
                lost = Some(l.clone());
            }
        }
        true
    });
    if lines != old {
        write(host, &lines);
    }
    let Some(l) = lost else { return false };
    if record.is_some() {
        let on = || Value::from(true);
        t.doc_patch(doc, &[(&["flags", "relay_pending"], on()), (&["flags", "export_pending"], on())]);
        seqs.iter().for_each(|(actor, &seq)| t.seq_put(doc, actor, seq));
        return true;
    }
    let parents = if l.parent.is_empty() { Vec::new() } else { vec![Value::from(&l.parent[..])] };
    let record = DocRecord {
        account: account.into(),
        name: l.name,
        drive_meta: Value::obj([("parents", Value::from(parents)), ("canEdit", Value::from(true)), ("ownedByMe", Value::from(!l.created))]),
        seq: seqs,
        flags: Flags { relay_pending: true, export_pending: true, created: l.created, ..Flags::default() },
        last_opened_at: host.time(),
        ..DocRecord::default()
    };
    // The document may be opening right now: a record that is there already stays.
    t.put_with(Store::Docs, Put::IfAbsent, Key::Str(doc), |w| record.write(w));
    true
}

/// The document was removed from this device on purpose.
pub fn forget(host: &mut dyn Host, account: &str, doc: &str) {
    let mut lines = read(host);
    let all = lines.len();
    lines.retain(|l| {
        let gone = l.account == account && l.doc == doc;
        if gone {
            (l.lo..=l.hi).for_each(|seq| drop(host.ls(LsOp::Remove, &key(l, seq), None)));
        }
        !gone
    });
    if lines.len() != all {
        write(host, &lines);
    }
}
