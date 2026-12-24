//! The Drive relay (SYNC §8): relay/archive/record codecs, the writer (epochs, archive rotation, gen persistence,
//! parallel file + record upload, seal, retries), the reader (digest check, doc check, gaps through archives) and the
//! garbage collection of own files and stale records. Owner: W2.7.
//!
//! One [`Relay`] part per session. Only the network-leader tab of an editor writes; every leader (viewers too)
//! reads. Asset files are listed in the header but not uploaded here: the pure crate cannot read blob bytes
//! (`Replica` exposes assets as host handles), see NOTES-W2.7.

use crate::*;
use ihn_core::codec::b64_encode;
use ihn_core::id::{fnv1a64, inst13};
use ihn_core::snapshot::{get_bytes, get_hash, put_bytes, put_hash};
use mode::WRITE_CAP_MS;
use ihn_core::vecmap::VecSet;

/// Deflated tail cap (§8.1, §8.5 step 3).
pub const TAIL_MAX: usize = 48 << 10;
pub const READS: usize = 4;
pub const DIGEST_RETRY_MS: f64 = 300.0;
pub const DIGEST_RETRIES: u32 = 10;
pub const OLD_FILE_DELETE_MS: f64 = 10_000.0;
pub const DAY_MS: f64 = 86_400_000.0;
/// File ids kept ready for the next new file (an epoch, an archive).
pub const IDS: u32 = 3;
pub const MAX_FILE_ID: usize = 44;
/// Slow retries of a record whose file did not match or did not exist: the
/// upload it announces may still be on its way, or its writer may have died.
pub const SLOW_READ_MS: f64 = 5_000.0;
pub const SLOW_READ_MAX_MS: f64 = 3_600_000.0;
pub const RECORD_GC_COUNT: usize = 24;
/// Drive refuses a 31st public property: from here on the age no longer matters.
pub const RECORD_GC_FULL: usize = 28;
pub const RECORD_GC_AGE_MS: f64 = 30.0 * DAY_MS;
const EPOCH_2020_MS: u64 = 1_577_836_800_000;
const RELAY_MAGIC: &[u8; 5] = b"IHN6R";
const ARCHIVE_MAGIC: &[u8; 5] = b"IHN6A";

/// Test command hook: `__IHN_TEST_API__.cmd('sync.<module>.<name>', args)` (JSON text in, JSON text out).
pub fn test_cmd(_name: &str, _args: &str) -> Option<String> { None }

/// This module's protocol part for a session.
pub fn part() -> Option<Box<dyn crate::Part>> { Some(Box::new(Relay::default())) }

// ------------------------------------------------------------------------------------------------ codecs

/// A count whose items take at least one byte each (safe to allocate).
fn count(r: &mut Reader) -> Option<usize> { usize::try_from(r.leb()?).ok().filter(|&n| n <= r.buf.len()) }

fn put_range(w: &mut Writer, r: &Range) {
    w.u64(r.actor.0);
    w.leb(r.first as u64);
    w.leb(r.last as u64);
}
fn get_range(r: &mut Reader) -> Option<Range> {
    let actor = ActorId(r.u64()?);
    let first = u32::try_from(r.leb()?).ok().filter(|&f| f >= 1)?;
    let last = u32::try_from(r.leb()?).ok().filter(|&l| l >= first)?;
    Some(Range { actor, first, last })
}
fn put_ranges(w: &mut Writer, ranges: &[Range]) {
    w.leb(ranges.len() as u64);
    ranges.iter().for_each(|r| put_range(w, r));
}
fn get_ranges(r: &mut Reader) -> Option<Vec<Range>> { (0..count(r)?).map(|_| get_range(r)).collect() }
fn put_batches(w: &mut Writer, batches: &[EncodedBatch]) {
    w.leb(batches.len() as u64);
    batches.iter().for_each(|b| put_bytes(w, &b.0));
}
fn get_batches(r: &mut Reader) -> Option<Vec<EncodedBatch>> {
    (0..count(r)?).map(|_| get_bytes(r).filter(|b| !b.is_empty()).map(|b| EncodedBatch(b.to_vec()))).collect()
}

/// `(actor, first, last)` runs of the given batches (sorted by actor, then seq).
pub fn ranges_of(batches: &[EncodedBatch]) -> Vec<Range> {
    let mut keys: Vec<(ActorId, u32)> = batches.iter().filter_map(|b| b.header()).map(|(a, s, _)| (a, s)).collect();
    ihn_core::sort::ord(&mut keys);
    keys.dedup();
    let mut out: Vec<Range> = Vec::new();
    for (actor, seq) in keys {
        match out.last_mut() {
            Some(r) if r.actor == actor && r.last + 1 == seq => r.last = seq,
            _ => out.push(Range { actor, first: seq, last: seq }),
        }
    }
    out
}

/// SYNC §8.3 `Payload` of a relay file.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct RelayFile {
    pub doc_id: String,
    pub inst: u64,
    pub gen: u64,
    pub written_at: u64,
    pub profile: Profile,
    pub mail: Vec<Mail>,
    /// Last export known to the writer (§14.4).
    pub export: Option<(String, VersionVector)>,
    pub assets: Vec<AssetRef>,
    pub archives: Vec<ArchiveRef>,
    pub ranges: Vec<Range>,
    pub batches: Vec<EncodedBatch>,
}

impl RelayFile {
    pub fn payload(&self) -> Vec<u8> {
        let mut w = Writer::default();
        put_str(&mut w, &self.doc_id);
        w.u64(self.inst);
        w.leb(self.gen);
        w.leb(self.written_at);
        self.profile.encode(&mut w);
        w.leb(self.mail.len() as u64);
        self.mail.iter().for_each(|m| m.encode(&mut w));
        match &self.export {
            Some((head, vv)) => {
                w.u8(1);
                put_str(&mut w, head);
                vv.encode(&mut w);
            }
            None => w.u8(0),
        }
        w.leb(self.assets.len() as u64);
        for a in &self.assets {
            put_hash(&mut w, &a.hash);
            put_str(&mut w, &a.file_id);
            w.leb(a.size);
        }
        w.leb(self.archives.len() as u64);
        for a in &self.archives {
            put_str(&mut w, &a.file_id);
            put_bytes(&mut w, &a.digest);
            put_ranges(&mut w, &a.ranges);
        }
        put_ranges(&mut w, &self.ranges);
        put_batches(&mut w, &self.batches);
        w.buf
    }

    pub fn decode_payload(bytes: &[u8]) -> Option<RelayFile> {
        let r = &mut Reader::new(bytes);
        let text = |r: &mut Reader| get_str(r).map(str::to_string);
        let (doc_id, inst, gen, written_at) = (text(r)?, r.u64()?, r.leb()?, r.leb()?);
        let profile = Profile::decode(r)?;
        let mail = (0..count(r)?).map(|_| Mail::decode(r)).collect::<Option<Vec<_>>>()?;
        let export = match r.u8()? {
            0 => None,
            1 => Some((text(r)?, VersionVector::decode(r)?)),
            _ => return None,
        };
        let assets = (0..count(r)?).map(|_| Some(AssetRef { hash: get_hash(r)?, file_id: text(r)?, size: r.leb()? })).collect::<Option<Vec<_>>>()?;
        let archives = (0..count(r)?)
            .map(|_| Some(ArchiveRef { file_id: text(r)?, digest: get_bytes(r)?.try_into().ok()?, ranges: get_ranges(r)? }))
            .collect::<Option<Vec<_>>>()?;
        let (ranges, batches) = (get_ranges(r)?, get_batches(r)?);
        r.is_empty().then_some(RelayFile { doc_id, inst, gen, written_at, profile, mail, export, assets, archives, ranges, batches })
    }
}

/// SYNC §8.3 `ArchiveFile` body (after the `IHN6A` header).
pub fn archive_payload(doc_id: &str, inst: u64, batches: &[EncodedBatch]) -> Vec<u8> {
    let mut w = Writer::default();
    put_str(&mut w, doc_id);
    w.u64(inst);
    put_batches(&mut w, batches);
    w.buf
}
pub fn decode_archive(bytes: &[u8]) -> Option<(String, u64, Vec<EncodedBatch>)> {
    let r = &mut Reader::new(bytes);
    let out = (get_str(r)?.to_string(), r.u64()?, get_batches(r)?);
    r.is_empty().then_some(out)
}

/// `magic ‖ u8 ver=1 ‖ u8 comp ‖ body`.
pub fn wrap(archive: bool, comp: bool, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(body.len() + 7);
    out.extend_from_slice(if archive { ARCHIVE_MAGIC } else { RELAY_MAGIC });
    out.extend_from_slice(&[1, comp as u8]);
    out.extend_from_slice(body);
    out
}
/// `(compressed, body)` of a wrapped file.
pub fn unwrap(archive: bool, bytes: &[u8]) -> Option<(bool, &[u8])> {
    let magic = if archive { ARCHIVE_MAGIC } else { RELAY_MAGIC };
    let rest = bytes.strip_prefix(&magic[..])?;
    match rest {
        [1, comp @ (0 | 1), body @ ..] => Some((*comp == 1, body)),
        _ => None,
    }
}

/// `d16`: base64url (no padding) of the first 12 bytes of a SHA-256.
pub fn d16(sha: &[u8]) -> String { b64_encode(&sha[..sha.len().min(12)], true) }

fn b36(mut v: u64) -> String {
    let mut out = Vec::new();
    loop {
        out.push(b"0123456789abcdefghijklmnopqrstuvwxyz"[(v % 36) as usize]);
        v /= 36;
        if v == 0 {
            break;
        }
    }
    out.reverse();
    String::from_utf8(out).unwrap_or_default()
}

/// A Drive file id that is safe to put in a request path.
pub fn valid_file_id(id: &str) -> bool { !id.is_empty() && id.len() <= MAX_FILE_ID && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') }

/// SYNC §8.4 record value `"1|" gen36 "|" n36 "|" fileId "|" d16 "|" flags`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Record {
    pub gen: u64,
    pub nonce: u64,
    pub file_id: String,
    pub d16: String,
    /// Subset of `c`, `l`, `x`, in that order.
    pub flags: String,
}

impl Record {
    pub fn parse(value: &str) -> Option<Record> {
        mode::record_flags(value)?;
        let p: Vec<&str> = value.split('|').collect();
        let num = |s: &str| u64::from_str_radix(s, 36).ok();
        let rec = Record { gen: num(p[1])?, nonce: num(p[2])?, file_id: p[3].into(), d16: p[4].into(), flags: p[5].into() };
        valid_file_id(&rec.file_id).then_some(rec)
    }
    pub fn value(&self) -> String { format!("1|{}|{}|{}|{}|{}", b36(self.gen), b36(self.nonce), self.file_id, self.d16, self.flags) }
}

pub fn record_key(inst: u64) -> String { format!("ihn6_{}", inst13(inst)) }

/// 5.x sync keys nulled by an installation's first record write (§8.4): `(properties, appProperties)`.
pub fn legacy_keys(meta: &DriveMeta) -> (Vec<String>, Vec<String>) {
    let props = meta.props.iter().map(|(k, _)| k).filter(|k| k.starts_with("p_") || *k == "ihn_live_key_v1" || k.starts_with("ihn_ink_") || k.starts_with("ihn_live_"));
    let app = meta.app.iter().map(|(k, _)| k).filter(|k| k.starts_with("ihn_lm1_"));
    (props.cloned().collect(), app.cloned().collect())
}

/// Hash of the document's `permissionIds` (epoch rotation, §8.5 step 1); 0 when unknown.
pub fn perm_hash(ids: &[String]) -> u64 {
    if ids.is_empty() {
        return 0;
    }
    let mut ids: Vec<&str> = ids.iter().map(String::as_str).collect();
    ihn_core::sort::ord(&mut ids);
    fnv1a64(ids.join(",").as_bytes()) | 1
}

/// Whether a batch may travel in installation `inst`'s relay file of `doc_id`: its tabs and its migration actor.
pub fn relayed_by(actor: ActorId, inst: u64, doc_id: &str) -> bool {
    (!actor.is_import() && actor.inst() == inst) || actor == ActorId::import(&migration_source(inst, doc_id))
}

/// Stale sync-folder files for housekeeping (§8.7): `files` are `(file id, ihn6Doc)`; a file is stale when its
/// document is queued in `relay-gc` or no longer exists / is trashed (`gone`).
pub fn stale_files<'a>(files: &'a [(String, String)], relay_gc: &[String], gone: &dyn Fn(&str) -> bool) -> Vec<&'a str> {
    files.iter().filter(|(_, doc)| relay_gc.contains(doc) || gone(doc)).map(|(id, _)| id.as_str()).collect()
}

// ------------------------------------------------------------------------------------------------ writer

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum WStage {
    /// Deflating the candidate tail.
    Deflate,
    /// Deflating / digesting / creating the archive of the old tail.
    ArchDeflate,
    ArchDigest,
    ArchUpload,
    /// Digest of the relay file bytes.
    Digest,
    /// File and record PATCHes in flight or waiting for a retry.
    Upload,
}

struct Write {
    stage: WStage,
    req: Option<u32>,
    keepalive: bool,
    left: bool,
    tail: Vec<EncodedBatch>,
    /// Old tail batches being moved to an archive.
    arch: Vec<EncodedBatch>,
    arch_id: String,
    arch_bytes: Vec<u8>,
    arch_digest: [u8; 12],
    archives: Vec<ArchiveRef>,
    /// Own versions the relay holds after this write, without gaps.
    through: VecMap<ActorId, u32>,
    /// Where the tail starts: what is below is in the archives or in the PDF this file names.
    floor: VecMap<ActorId, u32>,
    /// This write leaves files behind (an old epoch, archives the PDF covers): sweep after the seal.
    leftovers: bool,
    rotate: bool,
    gen: u64,
    file_id: String,
    create: bool,
    bytes: Vec<u8>,
    record: String,
    perm: u64,
    sealed: Vec<(ActorId, u32)>,
    nulls: Vec<(String, Option<String>)>,
    app_nulls: Vec<(String, Option<String>)>,
    file_req: Option<u32>,
    rec_req: Option<u32>,
    /// Drive says the reserved id is taken: is the file ours (an answer was lost) or somebody else's?
    owner_req: Option<u32>,
    file_ok: bool,
    rec_ok: bool,
}

// ------------------------------------------------------------------------------------------------ reader

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum RStage {
    Wait,
    Fetch,
    Digest,
    Inflate,
    ArchFetch,
    /// A failed archive read waits for its retry.
    ArchWait,
    ArchDigest,
    ArchInflate,
}

struct Read {
    rec: Record,
    stage: RStage,
    at: f64,
    req: Option<u32>,
    tries: u32,
    /// The fast retries are used up.
    slow: u32,
    raw: Vec<u8>,
    file: Option<RelayFile>,
    todo: Vec<ArchiveRef>,
    got: Vec<ArchiveRef>,
    batches: Vec<EncodedBatch>,
}

impl Read {
    fn new(rec: Record, at: f64) -> Read { Read { rec, stage: RStage::Wait, at, req: None, tries: 0, slow: 0, raw: Vec::new(), file: None, todo: Vec::new(), got: Vec::new(), batches: Vec::new() } }
}

// ------------------------------------------------------------------------------------------------ part

/// The relay part (writer + reader + GC).
pub struct Relay {
    w: Option<Write>,
    /// Local time of the previous relay write (2 s cap).
    wrote_at: f64,
    fails: u32,
    retry_at: f64,
    pending_since: Option<f64>,
    last_batch_at: f64,
    /// Reserved ids only this engine uses. A shared list would let two
    /// writers create, and then overwrite, the same file.
    ids: Vec<String>,
    ids_req: Option<u32>,
    folder_req: Option<u32>,
    /// Backoff of the two requests above.
    aux_fails: u32,
    aux_at: f64,
    /// When to look for own files nothing refers to any more.
    sweep_at: Option<f64>,
    sweep_req: Option<u32>,
    /// The own record carries `l`; no more writes until visible again.
    left: bool,
    /// A suspend/leave asked for an `l` write.
    want_left: bool,
    /// The record write was refused for lack of rights: no writes until the poll says otherwise.
    demoted: bool,
    /// A file answered 404 or an id was refused: the next write starts a new epoch.
    force_rotate: bool,
    /// The outcome of a file upload is unknown (no answer): it may still
    /// arrive, so the next write uses another file.
    rotate_next: bool,
    legacy_done: bool,
    /// Records whose relay file names another document (a Drive copy, §8.4): nulled by the next write.
    foreign: VecSet<u64>,
    /// Batches above a gap that the relay file has. The seal cannot name them, and a number that never comes back
    /// must not keep us writing.
    carried: Vec<(ActorId, u32)>,
    reads: VecMap<u64, Read>,
    /// Record values given up on (digest never matched, file gone, foreign).
    stale: VecMap<u64, String>,
    /// Per remote installation: `written_at` and ranges of its last applied file (record GC).
    seen: VecMap<u64, (u64, Vec<Range>)>,
}

impl Default for Relay {
    fn default() -> Relay {
        Relay {
            w: None,
            wrote_at: f64::NEG_INFINITY,
            fails: 0,
            retry_at: f64::NEG_INFINITY,
            pending_since: None,
            last_batch_at: f64::NEG_INFINITY,
            ids: Vec::new(),
            ids_req: None,
            folder_req: None,
            aux_fails: 0,
            aux_at: f64::NEG_INFINITY,
            sweep_at: None,
            sweep_req: None,
            left: false,
            want_left: false,
            demoted: false,
            force_rotate: false,
            rotate_next: false,
            legacy_done: false,
            foreign: VecSet::new(),
            carried: Vec::new(),
            reads: VecMap::new(),
            stale: VecMap::new(),
            seen: VecMap::new(),
        }
    }
}

/// Highest archived seq per actor.
fn archived(stored: &Stored) -> VecMap<ActorId, u32> {
    let mut out = VecMap::new();
    for r in stored.archives.iter().flat_map(|a| &a.ranges) {
        let e = out.entry(r.actor).or_insert(0);
        *e = (*e).max(r.last);
    }
    out
}

/// A relay (or archive) file this installation wrote for this document.
fn own_file(cx: &Core, status: u16, body: &[u8], kind: &str) -> Option<bool> {
    let meta = (status == 200).then(|| DriveMeta::decode(body)).flatten()?;
    let app = |k: &str| meta.app.iter().find(|x| x.0 == k).map_or("", |x| &x.1);
    Some(app("ihn6Kind") == kind && app("ihn6Doc") == cx.doc_id && app("ihn6Inst") == inst13(cx.inst))
}

fn ok(status: u16) -> bool { (200..300).contains(&status) }

/// Records an over-full document can do without (§8.4): the installation is
/// away, its relay file was applied here and the PDF in Drive holds every
/// batch it wrote. Oldest first; young ones only when the space runs out.
fn spare_records(cx: &Core, r: &dyn Replica, seen: &VecMap<u64, (u64, Vec<Range>)>) -> Vec<u64> {
    let (Some((meta, _)), Some(pdf)) = (&cx.meta, cx.drive_vv()) else { return Vec::new() };
    let records: Vec<(u64, &str)> = meta.props.iter().filter_map(|(k, v)| Some((mode::record_inst(k)?, v.as_str()))).collect();
    if records.len() <= RECORD_GC_COUNT {
        return Vec::new();
    }
    let wall = cx.record_time();
    let mut out: Vec<(u64, u64)> = Vec::new();
    for &(inst, value) in &records {
        let applied = Record::parse(value).is_some_and(|x| cx.stored.applied.get(&inst).is_some_and(|(g, d)| *g == x.gen && *d == x.d16));
        if inst == cx.inst || !applied || cx.presence.present(inst, cx.now) {
            continue;
        }
        let in_pdf = r.version_vector().iter().filter(|(a, _)| relayed_by(*a, inst, &cx.doc_id)).all(|(a, s)| pdf.get(a) >= s)
            && seen.get(&inst).is_none_or(|(_, ranges)| ranges.iter().all(|g| pdf.get(g.actor) >= g.last));
        // `written_at` was the time since the page loaded before 6.2.133.
        let written = seen.get(&inst).map_or(0, |s| s.0);
        let old = written > EPOCH_2020_MS && wall.saturating_sub(written) as f64 >= RECORD_GC_AGE_MS;
        if in_pdf && (old || records.len() >= RECORD_GC_FULL) {
            out.push((written, inst));
        }
    }
    ihn_core::sort::ord(&mut out);
    out.truncate(records.len() - RECORD_GC_COUNT);
    out.into_iter().map(|x| x.1).collect()
}

impl Relay {
    /// Own (relayed) batches the replica holds above `floor` (per actor; other actors excluded).
    fn own_batches(cx: &Core, r: &dyn Replica, floor: &VecMap<ActorId, u32>) -> Option<Vec<EncodedBatch>> {
        let rv = r.version_vector();
        let mut have = VersionVector::default();
        for (a, s) in rv.iter() {
            have.raise(a, if cx.relays(a) { floor.get(&a).copied().unwrap_or(0).min(s) } else { s });
        }
        for (a, s) in rv.extras() {
            if !cx.relays(a) || s <= floor.get(&a).copied().unwrap_or(0) {
                have.add(a, s);
            }
        }
        let mut out = r.batches_since(&have, usize::MAX).ok()?;
        out.retain(|b| b.header().is_some_and(|(a, _, _)| cx.relays(a)));
        ihn_core::sort::by_key(&mut out, |b| b.header().map(|(a, s, _)| (a, s)));
        Some(out)
    }

    fn unsealed(&self, cx: &Core, r: &dyn Replica) -> bool {
        let rv = r.version_vector();
        rv.actors().into_iter().filter(|&a| cx.relays(a)).any(|a| {
            let sealed = cx.stored.sealed.get(&a).copied().unwrap_or(0);
            rv.get(a) > sealed || rv.extras().any(|x| x.0 == a && x.1 > sealed && !self.carried.contains(&x))
        })
    }

    fn own_record(cx: &Core) -> Option<Record> {
        let key = record_key(cx.inst);
        cx.meta.as_ref()?.0.props.iter().find(|(k, _)| *k == key).and_then(|(_, v)| Record::parse(v))
    }

    /// Whether the last known record of this installation names the relay file in use.
    fn record_is_current(&self, cx: &Core) -> bool { Self::own_record(cx).is_none_or(|o| o.file_id == cx.stored.relay_file) }

    fn may_write(&self, cx: &Core) -> bool {
        cx.networking() && cx.can_edit && cx.mode != Mode::Viewer && !self.demoted && cx.polled && self.reads.get(&cx.inst).is_none_or(|j| j.slow > 0)
    }

    fn flags(cx: &Core, left: bool) -> String {
        let live = matches!(cx.mode, Mode::Company | Mode::Linked | Mode::RelayOnly) && !left;
        [(live, 'c'), (left, 'l'), (cx.stored.no_link, 'x')].iter().filter(|f| f.0).map(|f| f.1).collect()
    }

    /// Takes a reserved id (≤ 44 chars).
    fn take_id(&mut self) -> Option<String> { (!self.ids.is_empty()).then(|| self.ids.remove(0)) }

    fn aux_failed(&mut self, cx: &mut Core) {
        self.aux_fails += 1;
        self.aux_at = cx.now + cx.backoff(1_000.0, 300_000.0, self.aux_fails);
    }

    /// Reserved ids and sync folder (§8.2), whenever online and leader.
    fn housekeeping(&mut self, cx: &mut Core) {
        if !cx.networking() || !cx.can_edit {
            return;
        }
        let now = cx.now;
        let folder = cx.stored.relay_folder.is_none() && self.folder_req.is_none();
        let ids = self.ids.is_empty() && self.ids_req.is_none();
        if (folder || ids) && now < self.aux_at {
            cx.wake(self.aux_at);
        } else {
            if folder {
                self.folder_req = Some(cx.http(HttpReq::SyncFolder));
            }
            if ids {
                self.ids_req = Some(cx.http(HttpReq::GenerateIds { count: IDS }));
            }
        }
        if let Some(at) = self.sweep_at.filter(|_| self.sweep_req.is_none() && self.w.is_none() && cx.stored.relay_folder.is_some()) {
            if now >= at && !self.record_is_current(cx) {
                // Until the poll shows our last record, the one in Drive may still name an old file.
                self.sweep_at = Some(now + OLD_FILE_DELETE_MS);
                cx.wake(now + OLD_FILE_DELETE_MS);
            } else if now >= at {
                self.sweep_at = None;
                self.sweep_req = Some(cx.http(HttpReq::OwnFiles { doc: cx.doc_id.clone(), inst: inst13(cx.inst) }));
            } else {
                cx.wake(at);
            }
        }
    }

    /// Deletes this installation's files of the document that nothing refers to any more. Only what the listing of
    /// the account's own sync folder returned: ids in records and relay files are written by any editor of the
    /// document, and must never name what gets deleted.
    fn sweep(&mut self, cx: &mut Core, listed: &[u8]) {
        if self.w.is_some() || !self.record_is_current(cx) {
            // A new file is on its way: the record in Drive may name an old one until that write ends.
            let at = *self.sweep_at.get_or_insert(cx.now + OLD_FILE_DELETE_MS);
            return cx.wake(at);
        }
        let current = |id: &str| id == cx.stored.relay_file || id == cx.doc_id || cx.stored.archives.iter().any(|a| a.file_id == id)
            || self.w.as_ref().is_some_and(|w| w.file_id == id || w.arch_id == id || w.archives.iter().any(|a| a.file_id == id));
        let old: Vec<String> = String::from_utf8_lossy(listed).lines().filter(|id| valid_file_id(id) && !current(id)).map(String::from).collect();
        for file in old {
            cx.http(HttpReq::Delete { file });
        }
    }

    /// When the next write is due (`None`: nothing to write).
    fn due(&self, cx: &Core, r: &dyn Replica) -> Option<f64> {
        let cap = if self.wrote_at.is_finite() { self.wrote_at + WRITE_CAP_MS } else { cx.now };
        let keepalive = cx.flush == Flush::Keepalive;
        if self.want_left {
            return Some(cx.now);
        }
        if self.left {
            return None;
        }
        let mut cadence = cx.cadence();
        // The leader arms pending_since on takeover, including a clean
        // open. Bound the initial wait from there, not the last letter:
        // repeated strokes otherwise outlive the reader's discovery polls.
        // A returning owner may see only its own previous record while
        // another device is looking for a change to that record.
        // write_tick still yields until the pen lifts.
        if cx.mode == Mode::Alone && !self.wrote_at.is_finite() && (cx.discovery_left > 0 || cx.stored.relay_gen > 0) {
            cadence.flush_max = mode::FIRST_FLUSH_MS;
        }
        let mut due = f64::INFINITY;
        if self.unsealed(cx, r) {
            let first = self.pending_since.unwrap_or(cx.now);
            due = if keepalive { cx.now } else { cadence.flush_at(first, self.last_batch_at.max(first), self.wrote_at) };
        }
        if cx.mail_changed || cx.record_due || cx.flush == Flush::Soon || self.force_rotate || !self.foreign.is_empty() {
            due = due.min(if keepalive { cx.now } else { cap });
        }
        if let (Some(every), true, true) = (cadence.refresh, self.wrote_at.is_finite(), cx.visible) {
            due = due.min((self.wrote_at + every).max(cap));
        }
        due.is_finite().then_some(due.max(self.retry_at))
    }

    /// §8.5 steps 1–5: plan a write and start deflating its tail.
    fn start(&mut self, cx: &mut Core, r: &mut dyn Replica, left: bool) {
        let keepalive = cx.flush == Flush::Keepalive || left;
        // The tail starts above the archives and above what is both sealed and in the newest export (readers below
        // that take the export, §8.8), so a GC'd archive never grows back into the tail.
        let mut floor = archived(&cx.stored);
        let pdf = cx.drive_vv().cloned();
        if let Some(vv) = &pdf {
            for (&a, &s) in &cx.stored.sealed {
                let e = floor.entry(a).or_insert(0);
                *e = (*e).max(s.min(vv.get(a)));
            }
        }
        // Journal retention may have folded batches the newest export covers (§7.3): the tail then starts above the
        // export (a reader below it takes the export), and in the worst case above the seal.
        let raised = |by: Option<&VersionVector>, sealed: bool| {
            let mut f = floor.clone();
            for (a, s) in by.map(|vv| vv.iter().collect::<Vec<_>>()).unwrap_or_default().into_iter().chain(if sealed { cx.stored.sealed.iter().map(|(&a, &s)| (a, s)).collect() } else { Vec::new() }) {
                let e = f.entry(a).or_insert(0);
                *e = (*e).max(s);
            }
            f
        };
        let any = cx.stored.exports.iter().fold(VersionVector::default(), |mut all, x| { all.merge(&x.1); all });
        let from = [floor.clone(), raised(pdf.as_ref(), false), raised(Some(&any), false), raised(None, true)];
        let Some((tail, from)) = from.into_iter().find_map(|f| Some((Self::own_batches(cx, r, &f)?, f))) else { return };
        // Archives an export covers are dropped from the header and deleted after the seal (§8.7).
        let (mut archives, mut leftovers) = (Vec::new(), false);
        for a in cx.stored.archives.clone() {
            if pdf.as_ref().is_some_and(|vv| a.ranges.iter().all(|g| vv.get(g.actor) >= g.last)) {
                leftovers = true;
            } else {
                archives.push(a);
            }
        }
        self.reads.remove(&cx.inst); // an own file that cannot be read is replaced
        cx.flush = Flush::None;
        cx.record_due = false;
        cx.mail_changed = false;
        self.want_left = false;
        self.left = left;
        self.wrote_at = cx.now;
        cx.status.relay_writing = true;
        let perm = cx.meta.as_ref().map_or(0, |m| perm_hash(&m.0.permission_ids));
        let perm = if perm == 0 { cx.stored.perm } else { perm };
        let rotate = std::mem::take(&mut self.force_rotate) | std::mem::take(&mut self.rotate_next);
        self.w = Some(Write {
            stage: WStage::Deflate,
            req: None,
            keepalive,
            left,
            tail,
            arch: Vec::new(),
            arch_id: String::new(),
            arch_bytes: Vec::new(),
            arch_digest: [0; 12],
            archives,
            floor: from,
            through: r.version_vector().iter().filter(|(a, _)| cx.relays(*a)).collect(),
            leftovers,
            rotate,
            gen: 0,
            file_id: String::new(),
            create: false,
            bytes: Vec::new(),
            record: String::new(),
            perm,
            sealed: Vec::new(),
            nulls: Vec::new(),
            app_nulls: Vec::new(),
            file_req: None,
            rec_req: None,
            owner_req: None,
            file_ok: false,
            rec_ok: false,
        });
        self.deflate_tail(cx);
    }

    fn file_of(&self, cx: &Core) -> RelayFile {
        let w = self.w.as_ref().expect("write");
        RelayFile {
            doc_id: cx.doc_id.clone(),
            inst: cx.inst,
            gen: w.gen,
            written_at: cx.record_time(),
            profile: cx.profile.clone(),
            mail: cx.mail_out.clone(),
            export: cx.stored.exports.last().filter(|x| x.1.whole()).cloned(),
            assets: cx.stored.assets.clone(),
            archives: w.archives.clone(),
            ranges: ranges_of(&w.tail),
            batches: w.tail.clone(),
        }
    }

    fn deflate_tail(&mut self, cx: &mut Core) {
        let payload = self.file_of(cx).payload();
        let w = self.w.as_mut().expect("write");
        w.stage = WStage::Deflate;
        w.req = Some(cx.deflate(false, payload));
    }

    /// The deflated candidate is known: rotate an archive out, or plan and digest.
    fn tail_deflated(&mut self, cx: &mut Core, out: &[u8]) {
        let w = self.w.as_mut().expect("write");
        if out.len() > TAIL_MAX && !w.tail.is_empty() {
            // §8.5 step 3: the old (already sealed) tail becomes an archive; a new batch too big alone goes too.
            let sealed = |b: &EncodedBatch| b.header().is_some_and(|(a, s, _)| s <= cx.stored.sealed.get(&a).copied().unwrap_or(0));
            let (old, new): (Vec<_>, Vec<_>) = w.tail.drain(..).partition(sealed);
            (w.arch, w.tail) = if old.is_empty() { (new, Vec::new()) } else { (old, new) };
            w.rotate = true;
            w.stage = WStage::ArchDeflate;
            let body = archive_payload(&cx.doc_id, cx.inst, &w.arch);
            w.req = Some(cx.deflate(false, body));
            return;
        }
        // Step 1 and 4: epoch and generation, persisted before any upload.
        let today = Self::today(cx);
        let own = Self::own_record(cx);
        let mut rotate = w.rotate || cx.stored.relay_file.is_empty() || cx.stored.relay_epoch_day != today;
        rotate |= w.perm != 0 && cx.stored.perm != 0 && w.perm != cx.stored.perm;
        let prev = cx.stored.relay_file.clone();
        if rotate {
            let Some(id) = self.take_id() else {
                // No reserved id yet: the pool refill answers and the write starts again.
                return self.abort(cx, false);
            };
            let w = self.w.as_mut().expect("write");
            (w.file_id, w.create) = (id, true);
        } else {
            w.file_id = prev.clone();
        }
        // The previous epoch's file, and one a crash during a rotation left behind (still named by our record).
        let w = self.w.as_mut().expect("write");
        w.leftovers |= [Some(&prev), own.as_ref().map(|o| &o.file_id)].into_iter().flatten().any(|old| !old.is_empty() && *old != w.file_id);
        w.gen = cx.stored.relay_gen.max(own.map_or(0, |o| o.gen)) + 1;
        cx.persist(SyncRecord::RelayPlan { gen: w.gen, file_id: w.file_id.clone(), epoch_day: 0 });
        // The gen is in the payload: build again with it (sizes do not change by more than a few bytes).
        let payload = self.file_of(cx).payload();
        let w = self.w.as_mut().expect("write");
        // What the tail leaves to the PDF is in Drive too: without it here, those batches would count as unsealed for
        // ever, and be written again and again.
        let mut sealed: VecMap<ActorId, u32> = w.floor.iter().filter(|(a, _)| cx.relays(**a)).map(|(&a, &s)| (a, s)).collect();
        for g in w.archives.iter().flat_map(|a| &a.ranges).chain(&ranges_of(&w.tail)) {
            let e = sealed.entry(g.actor).or_insert(0);
            *e = (*e).max(g.last);
        }
        // A gap (a sibling tab's batch that has not arrived yet) ends the
        // seal: what comes later must still be uploaded.
        w.sealed = sealed.into_iter().map(|(a, s)| (a, s.min(w.through.get(&a).copied().unwrap_or(0)))).filter(|x| x.1 > 0).collect();
        w.bytes = wrap(false, false, &payload);
        // Compress when it pays (the sim's deflate stores; a real one shrinks).
        if out.len() + 7 < w.bytes.len() {
            w.stage = WStage::Digest;
            w.req = Some(cx.deflate(false, payload));
            w.bytes.clear();
        } else {
            w.stage = WStage::Digest;
            w.req = Some(cx.digest(w.bytes.clone()));
        }
    }

    fn abort(&mut self, cx: &mut Core, failed: bool) {
        self.w = None;
        cx.status.relay_writing = false;
        if failed {
            self.fails += 1;
            self.retry_at = cx.now + cx.backoff(500.0, 30_000.0, self.fails);
        }
    }

    fn upload(&mut self, cx: &mut Core) {
        let doc = cx.doc_id.clone();
        let w = self.w.as_mut().expect("write");
        if !w.file_ok && w.file_req.is_none() && w.owner_req.is_none() {
            let (file, bytes, keepalive) = (w.file_id.clone(), w.bytes.clone(), w.keepalive);
            w.file_req = Some(cx.http(if w.create {
                let app = vec![("ihn6Kind".into(), "relay".into()), ("ihn6Doc".into(), doc.clone()), ("ihn6Inst".into(), inst13(cx.inst))];
                HttpReq::Create { file, name: format!("ihn6-{doc}-{}.bin", inst13(cx.inst)), app, bytes, keepalive }
            } else {
                HttpReq::Update { file, bytes, keepalive }
            }));
        }
        if !w.rec_ok && w.rec_req.is_none() {
            let mut set = vec![(record_key(cx.inst), Some(w.record.clone()))];
            set.extend(w.nulls.iter().cloned());
            let discover = cx.mode == Mode::Alone && cx.visible && !w.keepalive && !w.left;
            let req = HttpReq::Props { file: doc, set, app: w.app_nulls.clone(), keepalive: w.keepalive, discover };
            w.rec_req = Some(cx.http(req));
        }
    }

    /// The relay bytes and their digest are final: build the record and upload both (§8.5 step 6).
    fn ready(&mut self, cx: &mut Core, digest: &[u8], r: &dyn Replica) {
        let flags = Self::flags(cx, self.w.as_ref().is_some_and(|w| w.left));
        let mut nulls: Vec<(String, Option<String>)> = Vec::new();
        let mut app_nulls = Vec::new();
        if let Some((meta, _)) = &cx.meta {
            if !self.legacy_done {
                let (p, a) = legacy_keys(meta);
                nulls.extend(p.into_iter().map(|k| (k, None)));
                app_nulls.extend(a.into_iter().map(|k| (k, None)));
            }
            let present: VecSet<&str> = meta.props.iter().map(|(k, _)| k.as_str()).collect();
            for inst in self.foreign.iter().chain(&spare_records(cx, r, &self.seen)) {
                let key = record_key(*inst);
                if present.contains(key.as_str()) && *inst != cx.inst {
                    nulls.push((key, None));
                }
            }
        }
        let w = self.w.as_mut().expect("write");
        w.record = Record { gen: w.gen, nonce: cx.record_time(), file_id: w.file_id.clone(), d16: d16(digest), flags }.value();
        (w.nulls, w.app_nulls) = (nulls, app_nulls);
        w.stage = WStage::Upload;
        self.upload(cx);
    }

    /// Step 7: both PATCHes succeeded.
    fn seal(&mut self, cx: &mut Core, r: &dyn Replica) {
        if !cx.leader {
            // Another tab has taken over meanwhile, and what it stored and told us is newer. For it this write is one
            // that a closed tab left behind.
            return self.abort(cx, false);
        }
        let w = self.w.take().expect("write");
        cx.persist(SyncRecord::RelayPlan { gen: w.gen, file_id: w.file_id.clone(), epoch_day: Self::today(cx) });
        cx.persist(SyncRecord::RelaySealed { sealed: w.sealed.clone(), archives: w.archives.clone(), assets: cx.stored.assets.clone(), perm: w.perm });
        cx.status.relay_writing = false;
        self.legacy_done = true;
        self.foreign.clear();
        let below = |a: &ActorId, s: u32| w.floor.get(a).is_some_and(|f| s <= *f) || w.tail.iter().any(|b| b.header().is_some_and(|h| (h.0, h.1) == (*a, s)))
            || w.archives.iter().flat_map(|x| &x.ranges).any(|g| g.actor == *a && (g.first..=g.last).contains(&s));
        self.carried = r.version_vector().extras().filter(|(a, s)| cx.relays(*a) && below(a, *s)).collect();
        self.fails = 0;
        if w.leftovers {
            // Readers may still be fetching the previous file.
            let at = *self.sweep_at.get_or_insert(cx.now + OLD_FILE_DELETE_MS);
            cx.wake(at);
        }
        if self.unsealed(cx, r) {
            cx.persist(SyncRecord::Flags { relay_pending: Some(true), export_pending: None, created: None });
            self.pending_since = Some(self.last_batch_at.min(cx.now));
        } else {
            self.pending_since = None;
        }
    }

    fn write_answer(&mut self, cx: &mut Core, id: u32, status: u16, body: &[u8], r: &dyn Replica) -> bool {
        let Some(w) = self.w.as_mut() else { return false };
        if w.owner_req == Some(id) {
            w.owner_req = None;
            let archive = w.stage == WStage::ArchUpload;
            let ours = own_file(cx, status, body, if archive { "archive" } else { "relay" })
                .or((matches!(status, 403 | 404) && !rate_limited(status, body)).then_some(false));
            match (ours, archive) {
                (Some(true), true) => self.archived(cx),
                (Some(true), false) => {
                    w.create = false;
                    self.upload(cx);
                }
                // Somebody else's file, or one we may not see: never write to it.
                (Some(false), _) => {
                    if !archive {
                        let gen = w.gen;
                        cx.persist(SyncRecord::RelayPlan { gen, file_id: String::new(), epoch_day: 0 });
                    }
                    self.force_rotate = true;
                    self.abort(cx, false);
                }
                (None, true) => self.abort(cx, true),
                (None, false) => return self.failed(cx),
            }
            return true;
        }
        if w.req == Some(id) && w.stage == WStage::ArchUpload {
            w.req = None;
            match status {
                409 => w.owner_req = Some(cx.http(HttpReq::Meta { file: w.arch_id.clone() })),
                s if ok(s) => self.archived(cx),
                400 => match self.take_id() {
                    Some(id) => {
                        let w = self.w.as_mut().expect("write");
                        w.arch_id = id;
                        self.create_archive(cx);
                    }
                    None => self.abort(cx, true),
                },
                _ => self.abort(cx, true),
            }
            return true;
        }
        let file = w.file_req == Some(id);
        if !file && w.rec_req != Some(id) {
            return false;
        }
        if file {
            w.file_req = None;
            match status {
                s if ok(s) => w.file_ok = true,
                // Probably created by a request whose answer was lost.
                409 if w.create => {
                    w.owner_req = Some(cx.http(HttpReq::Meta { file: w.file_id.clone() }));
                    return true;
                }
                // The file is gone or the id was refused: a new epoch, new gen.
                404 | 400 => {
                    self.force_rotate = true;
                    self.abort(cx, false);
                    return true;
                }
                s => {
                    self.rotate_next |= s == 0 || s >= 500;
                    return self.failed(cx);
                }
            }
        } else {
            w.rec_req = None;
            match status {
                s if ok(s) => {
                    w.rec_ok = true;
                    if !w.keepalive && cx.mode == Mode::Alone {
                        if let Some(hint) = DriveMeta::decode(body) {
                            cx.notice_peer(&hint);
                        }
                    }
                }
                403 if !rate_limited(status, body) => {
                    // §12.3: no right to write properties any more; the next poll makes the session a viewer.
                    self.demoted = true;
                    self.abort(cx, false);
                    return true;
                }
                // Too many properties, or one Drive refuses: plan again, with
                // what can be cleared by then.
                400 => {
                    cx.record_due = true;
                    self.abort(cx, true);
                    return true;
                }
                _ => return self.failed(cx),
            }
        }
        let w = self.w.as_ref().expect("write");
        if w.file_ok && w.rec_ok {
            self.seal(cx, r);
        }
        true
    }

    /// The archive file is in Drive.
    fn archived(&mut self, cx: &mut Core) {
        let w = self.w.as_mut().expect("write");
        let ranges = ranges_of(&w.arch);
        w.archives.push(ArchiveRef { file_id: std::mem::take(&mut w.arch_id), digest: w.arch_digest, ranges });
        w.arch.clear();
        self.deflate_tail(cx);
    }

    /// A failed upload: retry the same bytes and gen after the backoff (§8.5 "Fail").
    fn failed(&mut self, cx: &mut Core) -> bool {
        self.fails += 1;
        self.retry_at = cx.now + cx.backoff(500.0, 30_000.0, self.fails);
        cx.wake(self.retry_at);
        true
    }

    fn create_archive(&mut self, cx: &mut Core) {
        let doc = cx.doc_id.clone();
        let w = self.w.as_mut().expect("write");
        let gen = cx.stored.relay_gen + 1;
        let app = vec![("ihn6Kind".into(), "archive".into()), ("ihn6Doc".into(), doc.clone()), ("ihn6Inst".into(), inst13(cx.inst))];
        let name = format!("ihn6-{doc}-{}-a{}.bin", inst13(cx.inst), b36(gen));
        w.stage = WStage::ArchUpload;
        w.req = Some(cx.http(HttpReq::Create { file: w.arch_id.clone(), name, app, bytes: w.arch_bytes.clone(), keepalive: false }));
    }

    fn write_tick(&mut self, cx: &mut Core, r: &mut dyn Replica) {
        if let Some(w) = &self.w {
            // Retry what failed, once the backoff passed and we are online.
            if w.stage == WStage::Upload && (w.file_req.is_none() && w.owner_req.is_none() && !w.file_ok || w.rec_req.is_none() && !w.rec_ok) {
                if cx.now >= self.retry_at && cx.online {
                    self.upload(cx);
                } else if cx.online {
                    cx.wake(self.retry_at);
                } // offline: `online` resumes (§8.5 "Fail")
            }
            return;
        }
        // Sealing a journal tail gathers and encodes batches. A pen lift
        // pumps us again. Never delay a background handoff or a departure.
        if cx.contact && cx.visible && cx.leaving_since.is_none() && !self.want_left && cx.flush != Flush::Keepalive {
            return;
        }
        if !self.may_write(cx) {
            if cx.flush == Flush::Keepalive && !cx.leader {
                cx.flush = Flush::None;
            }
            return;
        }
        // Batches of another tab do not pass `local_batch`: their wait starts here.
        if self.pending_since.is_none() && self.unsealed(cx, r) {
            self.pending_since = Some(cx.now);
        }
        let Some(due) = self.due(cx, r) else {
            if cx.flush != Flush::None && !self.unsealed(cx, r) && !cx.mail_changed {
                cx.flush = Flush::None;
            }
            return;
        };
        if cx.now >= due {
            let left = self.want_left;
            self.start(cx, r, left);
        } else {
            cx.wake(due);
        }
    }

    // -------------------------------------------------------------------------------------------- reader

    fn read_tick(&mut self, cx: &mut Core) {
        if !cx.networking() {
            return;
        }
        let active = self.reads.values().filter(|j| j.stage != RStage::Wait).count();
        let mut free = READS.saturating_sub(active);
        let now = cx.now;
        for j in self.reads.values_mut().filter(|j| matches!(j.stage, RStage::Wait | RStage::ArchWait)) {
            if j.at > now {
                cx.wake(j.at);
            } else if j.stage == RStage::ArchWait {
                j.stage = RStage::ArchFetch;
                j.req = Some(cx.http(HttpReq::Media { file: j.todo[0].file_id.clone() }));
            } else if free > 0 {
                free -= 1;
                j.stage = RStage::Fetch;
                j.req = Some(cx.http(HttpReq::Media { file: j.rec.file_id.clone() }));
            }
        }
    }

    fn today(cx: &Core) -> u32 { (cx.record_time() as f64 / DAY_MS) as u32 }

    fn give_up(&mut self, inst: u64) {
        if let Some(j) = self.reads.remove(&inst) {
            self.stale.insert(inst, j.rec.value());
        }
    }

    fn retry_read(&mut self, cx: &mut Core, inst: u64, delay: f64) {
        let j = self.reads.get_mut(&inst).expect("read");
        j.tries += 1;
        // Keep asking, ever more rarely, while the record stays the same.
        // Giving up would hide those edits until their writer writes again.
        let delay = if j.tries < DIGEST_RETRIES { delay } else {
            j.slow += 1;
            (SLOW_READ_MS * (1u32 << (j.slow - 1).min(16)) as f64).min(SLOW_READ_MAX_MS)
        };
        (j.stage, j.at, j.req) = (RStage::Wait, cx.now + delay, None);
        cx.wake(j.at);
    }

    fn read_answer(&mut self, cx: &mut Core, id: u32, status: u16, body: &[u8], r: &mut dyn Replica) -> bool {
        let Some((&inst, _)) = self.reads.iter().find(|(_, j)| j.req == Some(id)) else { return false };
        let j = self.reads.get_mut(&inst).expect("read");
        j.req = None;
        match (j.stage, status) {
            (RStage::Fetch, 200) => {
                j.raw = body.to_vec();
                j.stage = RStage::Digest;
                j.req = Some(cx.digest(body.to_vec()));
            }
            (RStage::Fetch, _) => self.retry_read(cx, inst, 1000.0),
            (RStage::ArchFetch, 200) => {
                j.raw = body.to_vec();
                j.stage = RStage::ArchDigest;
                j.req = Some(cx.digest(body.to_vec()));
            }
            (RStage::ArchFetch, 404) => {
                // GC'd: the export covers it (§8.6 step 3).
                j.todo.remove(0);
                self.next_archive(cx, inst, r);
            }
            (RStage::ArchFetch, _) => {
                j.tries += 1;
                if j.tries >= DIGEST_RETRIES {
                    j.todo.remove(0);
                    self.next_archive(cx, inst, r);
                } else {
                    (j.stage, j.at) = (RStage::ArchWait, cx.now + 1000.0);
                    cx.wake(j.at);
                }
            }
            _ => {}
        }
        true
    }

    fn read_digest(&mut self, cx: &mut Core, id: u32, out: &[u8], r: &mut dyn Replica) -> bool {
        let Some((&inst, _)) = self.reads.iter().find(|(_, j)| j.req == Some(id)) else { return false };
        let j = self.reads.get_mut(&inst).expect("read");
        j.req = None;
        if j.stage == RStage::Digest {
            if d16(out) != j.rec.d16 {
                // Seal ahead of the upload (or a tampered file): try again shortly (§8.6 step 2).
                self.retry_read(cx, inst, DIGEST_RETRY_MS);
                return true;
            }
            match unwrap(false, &j.raw) {
                Some((true, body)) => {
                    j.stage = RStage::Inflate;
                    j.req = Some(cx.deflate(true, body.to_vec()));
                }
                Some((false, body)) => {
                    let body = body.to_vec();
                    self.file_read(cx, inst, &body, r);
                }
                None => self.give_up(inst),
            }
        } else if j.stage == RStage::ArchDigest {
            let want = j.todo[0].digest;
            if out.get(..12) != Some(&want[..]) {
                j.todo.remove(0);
                self.next_archive(cx, inst, r);
                return true;
            }
            match unwrap(true, &j.raw) {
                Some((true, body)) => {
                    j.stage = RStage::ArchInflate;
                    j.req = Some(cx.deflate(true, body.to_vec()));
                }
                Some((false, body)) => {
                    let body = body.to_vec();
                    self.archive_read(cx, inst, &body, r);
                }
                None => {
                    j.todo.remove(0);
                    self.next_archive(cx, inst, r);
                }
            }
        }
        true
    }

    fn read_inflate(&mut self, cx: &mut Core, id: u32, out: &[u8], r: &mut dyn Replica) -> bool {
        let Some((&inst, _)) = self.reads.iter().find(|(_, j)| j.req == Some(id)) else { return false };
        let j = self.reads.get_mut(&inst).expect("read");
        j.req = None;
        match j.stage {
            RStage::Inflate => self.file_read(cx, inst, out, r),
            RStage::ArchInflate => self.archive_read(cx, inst, out, r),
            _ => {}
        }
        true
    }

    /// Step 3: the relay file passed the digest check.
    fn file_read(&mut self, cx: &mut Core, inst: u64, payload: &[u8], r: &mut dyn Replica) {
        let Some(file) = RelayFile::decode_payload(payload) else { return self.give_up(inst) };
        if file.doc_id != cx.doc_id || file.inst != inst {
            // A Drive copy carries the original's records: never apply them; the next write nulls them.
            if file.doc_id != cx.doc_id {
                self.foreign.insert(inst);
            }
            return self.give_up(inst);
        }
        let rv = r.version_vector();
        let mut todo = Vec::new();
        for g in &file.ranges {
            let have = rv.get(g.actor);
            if have + 1 < g.first {
                for a in &file.archives {
                    if a.ranges.iter().any(|x| x.actor == g.actor && x.last > have && x.first < g.first) && !todo.contains(a) && valid_file_id(&a.file_id) {
                        todo.push(a.clone());
                    }
                }
            }
        }
        // Actors only in archives (the whole tail rotated out).
        for a in &file.archives {
            let only = a.ranges.iter().any(|x| !file.ranges.iter().any(|g| g.actor == x.actor) && x.last > rv.get(x.actor));
            if only && !todo.contains(a) && valid_file_id(&a.file_id) {
                todo.push(a.clone());
            }
        }
        let j = self.reads.get_mut(&inst).expect("read");
        j.batches = file.batches.clone();
        j.file = Some(file);
        j.todo = todo;
        self.next_archive(cx, inst, r);
    }

    fn archive_read(&mut self, cx: &mut Core, inst: u64, payload: &[u8], r: &mut dyn Replica) {
        let j = self.reads.get_mut(&inst).expect("read");
        let a = j.todo.remove(0);
        if let Some((doc, from, batches)) = decode_archive(payload) {
            if doc == cx.doc_id && from == inst {
                j.batches.extend(batches);
                j.got.push(a);
            }
        }
        self.next_archive(cx, inst, r);
    }

    fn next_archive(&mut self, cx: &mut Core, inst: u64, r: &mut dyn Replica) {
        let j = self.reads.get_mut(&inst).expect("read");
        if let Some(a) = j.todo.first() {
            j.stage = RStage::ArchFetch;
            j.req = Some(cx.http(HttpReq::Media { file: a.file_id.clone() }));
            return;
        }
        let j = self.reads.remove(&inst).expect("read");
        self.apply(cx, inst, j, r);
    }

    /// Steps 4–7.
    fn apply(&mut self, cx: &mut Core, inst: u64, j: Read, r: &mut dyn Replica) {
        let Some(file) = j.file else { return };
        let own = inst == cx.inst;
        let mut batches: Vec<EncodedBatch> = j.batches.into_iter().filter(|b| b.header().is_some_and(|(a, _, _)| relayed_by(a, inst, &cx.doc_id))).collect();
        ihn_core::sort::by_key(&mut batches, |b| b.header().map(|(a, s, _)| (a, s)));
        // A gap the archives could not fill: the export must be downloaded (§8.6 step 3, §8.8).
        let rv = r.version_vector().clone();
        let mut covered = rv.clone();
        batches.iter().filter_map(|b| b.header()).for_each(|(a, s, _)| { covered.add(a, s); });
        if file.ranges.iter().chain(file.archives.iter().flat_map(|a| &a.ranges)).any(|g| covered.get(g.actor) < g.last && !(g.first..=g.last).all(|s| covered.contains(g.actor, s))) {
            cx.need_export = true;
        }
        // Batches below the tail that only the writer's newest export holds (§8.5: the tail starts above it).
        if file.export.as_ref().is_some_and(|(_, vv)| vv.iter().any(|(a, s)| relayed_by(a, inst, &cx.doc_id) && covered.get(a) < s)) {
            cx.need_export = true;
        }
        if !batches.is_empty() {
            r.receive(&batches, PeerRef::Relay(inst));
        }
        let mut sealed: VecMap<ActorId, u32> = VecMap::new();
        for g in file.ranges.iter().chain(file.archives.iter().flat_map(|a| &a.ranges)) {
            let e = sealed.entry(g.actor).or_insert(0);
            *e = (*e).max(g.last);
        }
        if own {
            // Recovery of an own relay file written by an incarnation whose state is lost (degraded storage, §7.2):
            // adopt its gen, file (rotated away by the next write), archives and seal.
            cx.persist(SyncRecord::RelayPlan { gen: file.gen.max(cx.stored.relay_gen), file_id: j.rec.file_id.clone(), epoch_day: 0 });
            cx.persist(SyncRecord::RelaySealed { sealed: sealed.into_iter().collect(), archives: file.archives.clone(), assets: file.assets.clone(), perm: cx.stored.perm });
            return;
        }
        let current = cx.presence.remotes.get(&inst).is_some_and(|x| Record::parse(&x.value).is_some_and(|v| v.gen == j.rec.gen && v.d16 == j.rec.d16));
        if current {
            cx.presence.verified(inst);
            if let Some(x) = cx.presence.remotes.get_mut(&inst) {
                x.profile = Some(file.profile.clone());
            }
            let me = cx.inst;
            cx.mail_in.extend(file.mail.iter().filter(|m| m.to == me).map(|m| (inst, m.clone())));
        }
        if let Some((head, vv)) = &file.export {
            // Never over a description we have: ours may come from the PDF itself.
            if !head.is_empty() && cx.known(head).is_none() {
                cx.persist(SyncRecord::KnownExport { head: head.clone(), vv: vv.clone() });
                // It may describe an older revision: the current head stays last.
                if let Some(now) = cx.head.clone() {
                    cx.see_head(&now);
                }
            }
        }
        let all: Vec<Range> = file.archives.iter().flat_map(|a| a.ranges.clone()).chain(file.ranges.clone()).collect();
        self.seen.insert(inst, (file.written_at, all));
        cx.persist(SyncRecord::RelayApplied { inst, gen: j.rec.gen, d16: j.rec.d16.clone() });
    }

    /// A poll answer: schedule reads of changed records, own-file recovery and record GC.
    fn observe(&mut self, cx: &mut Core) {
        let Some((meta, _)) = cx.meta.clone() else { return };
        for (key, value) in &meta.props {
            let Some(inst) = mode::record_inst(key) else { continue };
            let Some(rec) = Record::parse(value) else { continue };
            let own = inst == cx.inst;
            if own && (rec.gen <= cx.stored.relay_gen || !cx.can_edit) {
                continue;
            }
            let applied = cx.stored.applied.get(&inst).is_some_and(|(g, d)| *g == rec.gen && *d == rec.d16);
            if applied && !own {
                // Read and checked in an earlier session: still vouched for (§10.1 b).
                cx.presence.verified(inst);
                continue;
            }
            if self.stale.get(&inst) == Some(value) || self.foreign.contains(&inst) {
                continue;
            }
            match self.reads.get(&inst) {
                // Only the flags moved (a refresh, a goodbye): the same bytes.
                Some(j) if (j.rec.gen, &j.rec.file_id, &j.rec.d16) == (rec.gen, &rec.file_id, &rec.d16) => {}
                Some(j) if j.stage != RStage::Wait => {} // finishes; the new value is read on the next poll
                _ => drop(self.reads.insert(inst, Read::new(rec, cx.now))),
            }
        }
    }
}

impl Part for Relay {
    #[cfg(test)]
    fn debug(&self) -> String {
        format!(
            "   relay write {:?} fails {} retry {:.0} left {}/{} demoted {} rotate {}/{} ids {} pending {:?} wrote {:.0} reads {:?} stale {:?}\n",
            self.w.as_ref().map(|w| (w.stage, w.gen, w.left, w.sealed.clone(), w.file_ok, w.rec_ok)), self.fails, self.retry_at, self.left, self.want_left, self.demoted, self.force_rotate, self.rotate_next, self.ids.len(), self.pending_since, self.wrote_at,
            self.reads.iter().map(|(i, j)| (*i, j.stage, j.at, j.tries, j.slow)).collect::<Vec<_>>(), self.stale
        )
    }
    fn local_batch(&mut self, cx: &mut Core, b: &EncodedBatch, _r: &mut dyn Replica) {
        if !b.header().is_some_and(|(a, _, _)| cx.relays(a)) {
            return;
        }
        self.last_batch_at = cx.now;
        if self.pending_since.is_none() {
            self.pending_since = Some(cx.now);
            if !cx.stored.relay_pending {
                cx.persist(SyncRecord::Flags { relay_pending: Some(true), export_pending: None, created: None });
            }
        }
    }

    fn meta(&mut self, cx: &mut Core, _r: &mut dyn Replica) {
        if cx.can_edit {
            self.demoted = false;
        }
        self.observe(cx);
    }

    fn http(&mut self, cx: &mut Core, id: u32, status: u16, _etag: &str, body: &[u8], r: &mut dyn Replica) {
        if self.sweep_req == Some(id) {
            self.sweep_req = None;
            if status == 200 {
                self.sweep(cx, body);
            }
            return;
        }
        if self.folder_req == Some(id) {
            self.folder_req = None;
            if status == 200 {
                let text = String::from_utf8_lossy(body);
                let mut lines = text.lines();
                if let Some(folder) = lines.next().filter(|f| !f.is_empty()) {
                    cx.persist(SyncRecord::RelayFolder(folder.into()));
                    cx.persist(SyncRecord::NoLink(lines.next() == Some("1")));
                    self.aux_fails = 0;
                }
            }
            if cx.stored.relay_folder.is_none() {
                self.aux_failed(cx);
            }
            return;
        }
        if self.ids_req == Some(id) {
            self.ids_req = None;
            if status == 200 {
                self.ids.extend(String::from_utf8_lossy(body).lines().map(str::to_string).filter(|i| valid_file_id(i)));
                self.aux_fails = 0;
            }
            if self.ids.is_empty() {
                self.aux_failed(cx);
            }
            return;
        }
        if !self.write_answer(cx, id, status, body, r) {
            self.read_answer(cx, id, status, body, r);
        }
    }

    fn digest(&mut self, cx: &mut Core, id: u32, out: &[u8], r: &mut dyn Replica) {
        if let Some(w) = self.w.as_mut().filter(|w| w.req == Some(id)) {
            w.req = None;
            match w.stage {
                WStage::ArchDigest => {
                    w.arch_digest.copy_from_slice(&out[..12]);
                    match self.take_id() {
                        Some(id) => {
                            self.w.as_mut().expect("write").arch_id = id;
                            self.create_archive(cx);
                        }
                        None => self.abort(cx, false),
                    }
                }
                WStage::Digest => self.ready(cx, out, r),
                _ => {}
            }
            return;
        }
        self.read_digest(cx, id, out, r);
    }

    fn deflate(&mut self, cx: &mut Core, id: u32, out: &[u8], r: &mut dyn Replica) {
        if let Some(w) = self.w.as_mut().filter(|w| w.req == Some(id)) {
            w.req = None;
            match w.stage {
                WStage::Deflate => self.tail_deflated(cx, out),
                WStage::ArchDeflate => {
                    w.arch_bytes = wrap(true, true, out);
                    w.stage = WStage::ArchDigest;
                    w.req = Some(cx.digest(w.arch_bytes.clone()));
                }
                WStage::Digest => {
                    w.bytes = wrap(false, true, out);
                    w.req = Some(cx.digest(w.bytes.clone()));
                }
                _ => {}
            }
            return;
        }
        self.read_inflate(cx, id, out, r);
    }

    fn change(&mut self, cx: &mut Core, c: Change, _r: &mut dyn Replica) {
        match c {
            Change::Suspend | Change::Leave if cx.can_edit && !self.left => {
                // Record `l` (keepalive) if this installation has a record or has written one in this session.
                if Self::own_record(cx).is_some_and(|o| !o.flags.contains('l')) || self.wrote_at.is_finite() {
                    self.want_left = true;
                }
            }
            Change::Visible => {
                // A goodbye that did not go out dies here: written now, it would stop this file while we are writing.
                let said = std::mem::take(&mut self.left) || self.w.as_ref().is_some_and(|w| w.left);
                self.want_left = false;
                cx.record_due |= said;
            }
            // The connection is back: nothing waits for an old backoff.
            Change::Online | Change::NetChange => {
                (self.fails, self.retry_at) = (0, f64::NEG_INFINITY);
                (self.aux_fails, self.aux_at) = (0, f64::NEG_INFINITY);
                for j in self.reads.values_mut().filter(|j| matches!(j.stage, RStage::Wait | RStage::ArchWait)) {
                    j.at = j.at.min(cx.now);
                }
            }
            Change::Leader(true) => {
                // Resume from `ops`/`docs.relay` (§11): unsealed batches of the other tabs are written by us now.
                self.pending_since = Some(cx.now);
            }
            Change::Leader(false) => {
                self.reads.retain(|_, j| j.stage != RStage::Wait);
            }
            Change::CanEdit(true) => self.demoted = false,
            _ => {}
        }
    }

    fn tick(&mut self, cx: &mut Core, r: &mut dyn Replica) {
        self.housekeeping(cx);
        self.write_tick(cx, r);
        self.read_tick(cx);
    }
}

#[cfg(test)]
#[path = "relay_tests.rs"]
mod tests;
