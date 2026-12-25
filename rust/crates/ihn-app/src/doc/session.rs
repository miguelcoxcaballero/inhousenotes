//! The open document session: model, persistence queue, the `Replica` side of the sync binding
//! (ARCHITECTURE §4.4, §7.1; SYNC §7). Owned by W3.1.
//!
//! * [`load`] reads the whole document (header chunk, page chunks, journal) and builds the writer
//!   (`Author::resume`); its `notify` request completes with [`LOADED_EMPTY`] or [`LOADED_LOCAL`].
//! * [`edit`] is the write path: build the batch, apply it, append it to `ops` with `docs.seq` in one transaction;
//!   only after the commit does the batch enter the outbox the sync engine drains ([`drain_local`], announced with
//!   [`sig::COMMITTED`]). In degraded storage the batch stays in the in-memory journal and enters the outbox at once.
//! * [`with_replica`] lends the session to `ihn-sync` as a `Replica`: remote batches are deduplicated, applied
//!   (budgeted while a pointer is in contact), journalled and reported with [`sig::CHANGED`].
//! * Compaction (the `ihn6-net` holder, pen idle) folds dirty pages into chunks and trims the journal by the
//!   retention rule (covered, or older than 24 h, within 8 MiB).

use crate::abi::{tag, Event};
use crate::app::Mod;
use crate::store::schema::{kv, DocRecord, Record};
use crate::store::sv::{hex16, unhex16, Value};
use crate::store::{self, locks, Reply, Tx as StoreTx};
use crate::testapi::json_str;
use crate::{auth, shell, App, Host, LsOp};
use ihn_core::doc::{Author, BlobHandle, Changes, Compacted, Doc, PeerRef, ReceiveResult, Replica, SyncStatus, Tx};
use ihn_core::id::{ActorId, DocId, Hash, Id, IdGen};
use ihn_core::op::{Background, Batch, Body, Op};

use ihn_core::snapshot::{self, BatchDecoder, EncodedBatch, EncodedSnapshot, Loader};
use ihn_core::stamp::VersionVector;
use std::collections::VecDeque;

/// Broadcasts of the document modules (`Event::Msg`, sent with `shell::signal`).
pub mod sig {
    /// A document finished opening (data = its id): the editor builds its view.
    pub const OPENED: u8 = 0x40;
    /// Remote batches or a snapshot changed the document: read [`super::take_changes`].
    pub const CHANGED: u8 = 0x41;
    /// Local batches are durable (or the storage is degraded): the sync engine reads [`super::drain_local`].
    pub const COMMITTED: u8 = 0x42;
    /// An input of the save presentation changed (`doc::save_state` re-derives it).
    pub const STATE: u8 = 0x43;
    /// The session ended (data = the document id).
    pub const CLOSED: u8 = 0x44;
    /// `doc::open` holds a PDF that is not a v6 container (data = `v5` | `plain`); the importer claims it by
    /// returning `ret::PREVENT_DEFAULT` (see `doc::open::take_foreign`).
    pub const FOREIGN: u8 = 0x45;
}

/// `notify` status of [`load`]: nothing stored for this document.
pub const LOADED_EMPTY: i32 = 0;
/// `notify` status of [`load`]: chunks or journal entries were loaded.
pub const LOADED_LOCAL: i32 = 1;

/// Journal retention (SYNC §7.3).
pub const JOURNAL_MAX_AGE_MS: u64 = 24 * 60 * 60 * 1000;
pub const JOURNAL_MAX_BYTES: usize = 8 << 20;
/// Remote-apply budget per frame while a pointer is in contact, and per idle slice otherwise (ARCHITECTURE §4.4).
pub const CONTACT_BUDGET_MS: f64 = 0.5;
pub const IDLE_BUDGET_MS: f64 = 4.0;
/// Ops decoded or applied between two looks at the clock.
const SLICE_OPS: usize = 256;
/// Quiet time before compaction (5.18.0's burst gating of local checkpoints).
const COMPACT_QUIET_MS: f64 = 1200.0;
/// What a tab adds to its slot when it may not write as the actor of that slot. (Slots are taken from 0 up.)
const SPARE_SLOTS: [u8; 4] = [0, 0x80, 0x40, 0xc0];
/// How long after a refused write the next edit tries the store again.
const AGAIN_MS: f64 = 30_000.0;
/// Bound retained capacity, including spare allocation, on large scanned pages.
const CHECKPOINT_LIMIT: usize = 2 << 20;

const T_ASSETS: u32 = tag(Mod::DocSession, 5);
const T_UNSENT: u32 = tag(Mod::DocSession, 6);
/// Batches that Drive lacks after one to two of these get a second copy ([`super::unsent`]).
const UNSENT_MS: f64 = 3_000.0;
/// The first look at a document that an earlier session left with batches of its own.
const UNSENT_FIRST_MS: f64 = 100.0;
const T_LATER: u32 = tag(Mod::DocSession, 1);
const W_COMPACT: u32 = tag(Mod::DocSession, 2);
const W_DRAIN: u32 = tag(Mod::DocSession, 3);
const W_MERGE: u32 = tag(Mod::DocSession, 4);
const MERGE_QUIET_MS: f64 = 180.0;
const MAX_PENDING_COPIES: usize = 4;
/// One complete message always fits. Additional copies share this budget.
const MAX_PENDING_BYTES: usize = 8 << 20;

struct Entry {
    actor: u64,
    seq: u32,
    clock: u64,
    bytes: Vec<u8>,
}

/// The journal in memory, sorted by `(actor, seq)` (sorted vectors, not maps: every map type costs wasm bytes).
#[derive(Default)]
struct Journal {
    e: Vec<Entry>,
    bytes: usize,
}

impl Journal {
    fn find(&self, actor: u64, seq: u32) -> Result<usize, usize> { self.e.binary_search_by(|e| (e.actor, e.seq).cmp(&(actor, seq))) }
    fn put(&mut self, actor: u64, seq: u32, clock: u64, bytes: Vec<u8>) {
        self.bytes += bytes.len();
        let entry = Entry { actor, seq, clock, bytes };
        match self.find(actor, seq) {
            Ok(i) => self.bytes -= std::mem::replace(&mut self.e[i], entry).bytes.len(),
            Err(i) => self.e.insert(i, entry),
        }
    }
}

fn issued_key(actor: ActorId, doc_id: &str) -> String { format!("ihn6-issued:{}:{doc_id}", hex16(actor.0)) }

/// `actor → seq` pairs sorted by actor.
type Through = Vec<(u64, u32)>;
fn through_of(t: &Through, actor: u64) -> Option<u32> { t.binary_search_by_key(&actor, |e| e.0).ok().map(|i| t[i].1) }
fn through_set(t: &mut Through, actor: u64, seq: u32) {
    match t.binary_search_by_key(&actor, |e| e.0) {
        Ok(i) => t[i].1 = seq,
        Err(i) => t.insert(i, (actor, seq)),
    }
}

/// A remote batch being decoded and applied in slices.
struct Partial {
    bytes: Vec<u8>,
    dec: Option<BatchDecoder>,
    batch: Option<Batch>,
    at: usize,
}

/// One journal transaction belongs to one open session. Dropping this
/// receipt leaves the storage transaction intact, including its retry.
struct PendingAppend {
    req: u32,
    actor: u64,
    seq: u32,
    batch: EncodedBatch,
    with_record: bool,
}

/// One open document.
pub struct Session {
    pub doc_id: DocId,
    pub account: String,
    pub doc: Doc,
    /// The writer; `None` when the tab has no actor slot (B-Y7: read-only).
    pub author: Option<Author>,
    pub record: DocRecord,
    /// The Drive capability (`capabilities.canEdit`).
    pub can_edit: bool,
    /// False: nothing is written to IndexedDB (no account, or the store could not be read).
    pub persistent: bool,
    /// This tab holds `ihn6-net:<account>:<docId>`.
    pub net_holder: bool,
    /// Size of the Drive file last downloaded (5.18.0 `state.lastExportSize`), 0 = unknown.
    pub export_size: f64,
    record_stored: bool,
    journal: Journal,
    compact_req: u32,
    /// Own batches whose IDB append is in flight: kept off every transport until the commit (SYNC §6 invariant 1).
    unstored: Vec<PendingAppend>,
    /// `doc.vv` without `unstored` (what the sync engine is told while `unstored` is not empty).
    wire_vv: VersionVector,
    failed: bool,
    /// The journal in memory has batches the store refused; when they were last offered to it, and the request.
    unsaved: bool,
    again_at: f64,
    again_req: u32,
    /// The id high-water mark last sent to the store.
    mark: u64,
    saved_at: f64,
    outbox: Vec<EncodedBatch>,
    queue: VecDeque<Vec<u8>>,
    queued_keys: Vec<(u64, u32)>,
    /// Queued import batches that go straight into page chunks: neither journalled in memory nor appended to `ops`
    /// (see [`receive_owned`]).
    folded: Vec<(u64, u32)>,
    partial: Option<Partial>,
    /// Complete peer/tab documents waiting for a pause in handwriting.
    /// Only applied changes belong in doc.vv and wire_vv.
    incoming: VecDeque<EncodedSnapshot>,
    covered: VersionVector,
    /// Page → chunk number.
    chunks: Vec<(Id, u32)>,
    /// Owned by this session only. Never substitutes for an IndexedDB acknowledgement.
    checkpoint: Option<snapshot::Checkpoint>,
    preparing: Option<snapshot::ChunkEncoder>,
    next_chunk: u32,
    full_compact: bool,
    /// The store lost a part of the document: what it held. Until all of it is back (or a whole revision from Drive
    /// is merged) nothing is exported, called saved, compacted or trimmed.
    lost: Option<VersionVector>,
    assets: Vec<(Hash, BlobHandle)>,
    new_assets: Vec<(Hash, BlobHandle, String, f64)>,
    /// Images placed and versions kept by this session's own edits (`Replica::assets_added`).
    images_added: u32,
    /// Assets whose stored bytes are damaged: the next ones replace them.
    damaged: Vec<Hash>,
    assets_lost: u32,
    /// A tab of this browser sent batches: assets they name are in the store. How often each was looked for.
    sibling: bool,
    looked_for: Vec<(Hash, u8)>,
    /// The next look at unsent batches is armed, and the last own seq at the previous one.
    unsent_armed: bool,
    unsent_seq: u32,
    pending: StoreTx,
    changes: Changes,
    /// `sig::CHANGED` was sent for what `changes` holds.
    announced: bool,
    sync: Option<SyncStatus>,
}

struct Load {
    account: String,
    doc_id: String,
    notify: u32,
    slot: Option<u8>,
    slot_asked: bool,
    /// The rows of two accounts are being exchanged ([`exchange`]).
    exchange: bool,
    exchanged: bool,
    /// Copies of unsent batches were put back ([`super::unsent`]).
    restored: bool,
    req: u32,
}

/// What the store holds of a document under one key.
struct Rows<'a> {
    record: Option<DocRecord>,
    chunks: Vec<(u32, &'a [u8])>,
    ops: Vec<(u64, u32, &'a [u8])>,
}

/// Asks for what is stored of a document, to only look at it: [`peeked`].
pub fn peek(t: &mut StoreTx, doc_id: &str) { Rows::ask(t, doc_id) }

/// What this device has of the document of a [`peek`] when it is of `account`.
#[inline(never)]
pub fn peeked(reply: &mut Reply, account: &str) -> Option<Doc> {
    let rows = Rows::read(reply);
    rows.record.as_ref().filter(|r| r.account == account)?;
    let mut loader = Loader::default();
    for &(id, bytes) in &rows.chunks {
        let _ = if id == 0 { loader.header(bytes) } else { loader.chunk(bytes) };
    }
    let mut doc = loader.finish();
    for (_, _, bytes) in rows.ops {
        if let Ok(b) = snapshot::decode_batch(bytes) {
            doc.apply_owned(b);
        }
    }
    Some(doc)
}

impl<'a> Rows<'a> {
    fn ask(t: &mut StoreTx, key: &str) {
        t.doc_get(key);
        t.chunk_scan(key);
        t.ops_scan(key);
    }
    fn read(reply: &mut Reply<'a>) -> Self { Rows { record: reply.doc(), chunks: reply.chunks(), ops: reply.ops() } }
    fn put(&self, t: &mut StoreTx, key: &str) {
        if let Some(r) = &self.record {
            t.doc_put(key, r);
        }
        self.chunks.iter().for_each(|&(id, bytes)| t.chunk_put(key, id, bytes));
        self.ops.iter().for_each(|&(actor, seq, bytes)| t.ops_put(key, actor, seq, bytes));
    }
    /// Removes exactly these rows: a batch that arrived meanwhile stays.
    fn del(&self, t: &mut StoreTx, key: &str) {
        t.del(store::Store::Docs, store::Range::Only(store::Key::Str(key)));
        self.chunks.iter().for_each(|&(id, _)| t.chunk_del(key, id));
        for (i, &(actor, seq, _)) in self.ops.iter().enumerate() {
            if self.ops.get(i + 1).is_none_or(|next| next.0 != actor) {
                t.ops_trim(key, actor, seq);
            }
        }
    }
}

/// One file, two accounts on this device. Rows that belong to another account are never shown to, sent by or written
/// over by this one: what its owner has not sent to Drive waits under the owner's key, the rest is in Drive and goes.
/// Rows that wait for this account come back. `None`: nothing to do.
fn exchange(doc: &str, account: &str, here: &Rows, parked: &Rows) -> Option<StoreTx> {
    let mut t = StoreTx::new();
    let mut free = here.record.is_none();
    if let Some(r) = here.record.as_ref().filter(|r| !r.account.is_empty() && r.account != account) {
        if r.upload_pending() {
            here.put(&mut t, &StoreTx::parked_key(doc, &r.account));
        }
        here.del(&mut t, doc);
        free = true;
    }
    if free && parked.record.is_some() {
        parked.put(&mut t, doc);
        parked.del(&mut t, &StoreTx::parked_key(doc, account));
    }
    (!t.is_empty()).then_some(t)
}

/// This module's state, stored in `App::st`.
#[derive(Default)]
pub struct State {
    s: Option<Session>,
    load: Option<Load>,
    later: Vec<(u32, i32)>,
    asset_req: u32,
    net_req: u32,
    /// Hashes of the asset read in flight, in request order, and whether a record patch precedes them.
    asset_wanted: Vec<Hash>,
    asset_skip: bool,
}

/// Local inputs of the save presentation (`doc::save_state`).
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Local {
    /// A local batch is not committed yet.
    pub pending: bool,
    /// A local commit failed or the storage is degraded.
    pub failed: bool,
    /// `Date.now()` of the last local commit (0 = none in this session).
    pub saved_at: f64,
}

/// The result of [`edit`].
pub struct Edit {
    pub seq: u32,
    /// The ops that undo the batch (`Doc::inverse`, taken before it was applied).
    pub inverse: Vec<Op>,
    pub changes: Changes,
}

// ---- accessors ----------------------------------------------------------------------------------------------------

pub fn get(app: &App) -> Option<&Session> { app.st.doc_session.s.as_ref() }
pub fn get_mut(app: &mut App) -> Option<&mut Session> { app.st.doc_session.s.as_mut() }
/// Every edit of this device is stored and handed to the sync engine.
pub fn committed(app: &App) -> bool { get(app).is_none_or(|s| s.unstored.is_empty() && s.outbox.is_empty()) }
/// This device has every image the pages show.
pub fn complete(app: &App) -> bool { get(app).is_none_or(|s| s.attached_images().iter().all(|h| s.asset_blob(h).is_some())) }
/// The open document's id, or "".
pub fn doc_id(app: &App) -> &str { get(app).map_or("", |s| &s.doc_id) }
pub fn local(app: &App) -> Local {
    get(app).map_or(Local::default(), |s| Local { pending: !s.unstored.is_empty(), failed: s.failed, saved_at: s.saved_at })
}

impl Session {
    fn new(account: &str, doc_id: &str) -> Session {
        Session {
            doc_id: doc_id.into(),
            account: account.into(),
            doc: Doc::default(),
            author: None,
            record: DocRecord { account: account.into(), ..DocRecord::default() },
            can_edit: true,
            persistent: false,
            net_holder: false,
            export_size: 0.0,
            record_stored: false,
            journal: Journal::default(),
            compact_req: 0,
            unstored: Vec::new(),
            wire_vv: VersionVector::default(),
            failed: false,
            unsaved: false,
            again_at: 0.0,
            again_req: 0,
            mark: 0,
            saved_at: 0.0,
            outbox: Vec::new(),
            queue: VecDeque::new(),
            queued_keys: Vec::new(),
            folded: Vec::new(),
            partial: None,
            incoming: VecDeque::new(),
            covered: VersionVector::default(),
            chunks: Vec::new(),
            checkpoint: None,
            preparing: None,
            next_chunk: 1,
            full_compact: false,
            lost: None,
            assets: Vec::new(),
            new_assets: Vec::new(),
            images_added: 0,
            damaged: Vec::new(),
            assets_lost: 0,
            sibling: false,
            looked_for: Vec::new(),
            unsent_armed: false,
            unsent_seq: 0,
            pending: StoreTx::new(),
            changes: Changes::default(),
            announced: false,
            sync: None,
        }
    }

    /// The store lost a part of this document that has not come back yet.
    pub fn incomplete(&mut self) -> bool {
        let Some(lost) = &self.lost else { return false };
        let back = self.doc.vv.covers(lost)
            || self.record.exports.last().and_then(|(_, vv)| VersionVector::from_bytes(vv)).is_some_and(|vv| self.doc.vv.covers(&vv));
        if back {
            self.lost = None;
        }
        !back
    }

    /// May this tab write ops? (Drive capability and an actor slot.)
    pub fn writable(&self) -> bool { self.can_edit && self.author.is_some() }

    /// Own batches not sealed in the relay, by the persisted seal (used until a sync engine reports its own count).
    pub fn unsealed_local(&self) -> u32 {
        let inst = self.author.as_ref().map(|a| a.actor.inst());
        self.journal.e.iter().filter(|e| Some(ActorId(e.actor).inst()) == inst && self.record.relay.sealed.get(e.actor).is_none_or(|&sealed| e.seq > sealed)).count() as u32
    }

    /// The store refused a batch that others may get all the same: its number and ids are noted outside the database.
    fn refused(&mut self, host: &mut dyn Host) {
        self.unsaved = true;
        if let Some(a) = self.author.as_ref().filter(|_| self.persistent) {
            let seq = self.record.seq.get(a.actor.0).copied().unwrap_or(0);
            host.ls(LsOp::Set, &issued_key(a.actor, &self.doc_id), Some(&format!("{seq}|{}", self.mark)));
        }
    }

    fn journal_put(&mut self, actor: u64, seq: u32, clock: u64, bytes: Vec<u8>) { self.journal.put(actor, seq, clock, bytes) }

    /// Rebuilds `wire_vv` (own uncommitted batches are always each actor's newest seqs).
    fn refresh_wire(&mut self) {
        if self.unstored.is_empty() {
            return;
        }
        let (mut vv, out) = (VersionVector::default(), &self.unstored);
        for (a, top) in self.doc.vv.iter() {
            let cut = out.iter().filter(|k| k.actor == a.0).map(|k| k.seq).min().map_or(top, |m| top.min(m - 1));
            vv.raise(a, cut);
        }
        for (a, seq) in self.doc.vv.extras() {
            if !out.iter().any(|k| k.actor == a.0 && k.seq == seq) {
                vv.add(a, seq);
            }
        }
        self.wire_vv = vv;
    }

    /// Only offload when there is already a substantial checkpoint to reuse.
    pub(super) fn history_page_size(&self) -> Option<usize> {
        if !self.writable() || self.batches_pending() || self.doc.order().len() != 1 { return None; }
        let c = self.checkpoint.as_ref()?;
        let size = c.data().1.len();
        (size >= 64 * 1024 && c.covers_items(&self.doc)).then_some(size)
    }

    /// Export can reuse the page just encoded by local compaction. Reads
    /// between checkpoints fall back to normal encoding on every dirty page.
    pub(crate) fn write_snapshot(&self, w: &mut ihn_core::codec::Writer) {
        let checkpoint = self.checkpoint.as_ref().map(snapshot::Checkpoint::data);
        snapshot::encode_from_checkpoint(&self.doc, w, checkpoint);
    }

    fn merge_snapshot(&mut self, snap: &EncodedSnapshot, wall: u64) -> ReceiveResult {
        let Ok(other) = snap.decode() else { return ReceiveResult::default() };
        if let Some(author) = &mut self.author {
            author.clock.observe(other.max_clock(wall), wall);
        }
        let changes = self.doc.merge(&other);
        let pages = changes.pages.clone();
        self.note(Changes { applied: true, ..changes });
        self.refresh_wire();
        ReceiveResult { applied: 1, duplicate: 0, queued: 0, changed_pages: pages }
    }

    fn note(&mut self, c: Changes) {
        let m = &mut self.changes;
        m.pages.extend(c.pages);
        m.items.extend(c.items);
        m.page_props.extend(c.page_props);
        m.order |= c.order;
        m.name |= c.name;
        m.versions |= c.versions;
        m.applied |= c.applied;
        // Nobody read the changes for a long time: keep the lists bounded by the document's size.
        if m.items.len() > 8192 {
            for list in [&mut m.pages, &mut m.items, &mut m.page_props] {
                list.sort_unstable();
                list.dedup();
            }
        }
    }

    /// Asset hashes the document refers to: page backgrounds and images that are not deleted.
    pub fn referenced_assets(&self) -> Vec<Hash> {
        let mut out: Vec<Hash> = Vec::new();
        let mut add = |h: Hash| {
            if !out.contains(&h) {
                out.push(h);
            }
        };
        for page in self.doc.pages.values() {
            match page.background.v {
                Background::Pdf { asset, .. } | Background::Custom { asset } => add(asset),
                Background::Template => {}
            }
        }
        for item in self.doc.items.values() {
            if let (false, Body::Image { asset, .. }) = (item.deleted.v, &item.body.v) {
                add(*asset);
            }
        }
        // Timeline snapshots and their delta bases (W5.3): loaded at open, kept by the GC, wanted from peers.
        ihn_core::history::needed_assets(&self.doc).into_iter().for_each(add);
        out
    }

    /// The images a PDF of the document carries: placed on a page or its background (`export::pdf`).
    fn attached_images(&self) -> Vec<Hash> {
        let mut out: Vec<Hash> = Vec::new();
        let items = self.doc.items.values().filter(|i| i.is_live()).filter_map(|i| match i.body.v {
            Body::Image { asset, .. } => Some(asset),
            _ => None,
        });
        let papers = self.doc.pages.values().filter(|p| !p.deleted.v).filter_map(|p| match p.background.v {
            Background::Custom { asset } => Some(asset),
            _ => None,
        });
        for h in items.chain(papers) {
            if !out.contains(&h) {
                out.push(h);
            }
        }
        out
    }

    /// The blob handle of a stored asset.
    pub fn asset_blob(&self, h: &Hash) -> Option<BlobHandle> { self.assets.iter().find(|a| a.0 == *h).map(|a| a.1) }

    /// Remembers the blob of an asset; false when it was known.
    fn asset_add(&mut self, h: Hash, blob: BlobHandle) -> bool {
        let new = self.asset_blob(&h).is_none();
        if new {
            self.assets.push((h, blob));
        }
        new
    }

    pub(crate) fn batches_pending(&self) -> bool { self.partial.is_some() || !self.queue.is_empty() }

    /// Avoid even one decode/apply slice on a pen frame for a paste,
    /// scan or catch-up burst. Ordinary individual edits still flow.
    fn bulk(&self) -> bool {
        const LARGE: usize = 32 * 1024;
        self.queue.len() >= 32 || self.partial.as_ref().is_some_and(|p| p.bytes.len() >= LARGE)
            || self.queue.iter().any(|b| b.len() >= LARGE)
    }

    /// Decodes and applies queued remote batches until `budget_ms` of `now()` time is used. Returns true when the
    /// queue is empty.
    fn drain(&mut self, host: &mut dyn Host, budget_ms: f64) -> bool {
        let start = host.now();
        loop {
            if self.partial.is_none() {
                let Some(bytes) = self.queue.pop_front() else { return true };
                self.partial = Some(Partial { dec: BatchDecoder::new(&bytes).ok(), bytes, batch: None, at: 0 });
                if self.partial.as_ref().is_some_and(|p| p.dec.is_none()) {
                    self.partial = None; // damaged: dropped whole, the sender will offer it again
                    continue;
                }
            }
            let p = self.partial.as_mut().unwrap();
            if let Some(dec) = &mut p.dec {
                match dec.step(&p.bytes, SLICE_OPS) {
                    Ok(true) => p.batch = p.dec.take().and_then(BatchDecoder::finish),
                    Ok(false) => {}
                    Err(_) => self.partial = None,
                }
            } else if let Some(batch) = &mut p.batch {
                let end = (p.at + SLICE_OPS).min(batch.ops.len());
                let changes = self.doc.apply_part(batch, p.at..end);
                p.at = end;
                let done = end == batch.ops.len();
                self.note(changes);
                if done {
                    let p = self.partial.take().unwrap();
                    let b = p.batch.unwrap();
                    let wall = host.time() as u64;
                    if let Some(author) = &mut self.author {
                        author.clock.observe(b.max_clock(), wall);
                    }
                    let key = (b.actor.0, b.seq);
                    self.queued_keys.retain(|k| *k != key);
                    match self.folded.iter().position(|k| *k == key) {
                        // Its pages are dirty: the compaction that follows writes them.
                        Some(at) => _ = self.folded.swap_remove(at),
                        None => {
                            if self.persistent {
                                self.pending.ops_put(&self.doc_id, b.actor.0, b.seq, &p.bytes);
                            }
                            self.journal_put(b.actor.0, b.seq, b.clock, p.bytes);
                        }
                    }
                }
            } else {
                self.partial = None;
            }
            if host.now() - start >= budget_ms {
                return self.partial.is_none() && self.queue.is_empty();
            }
        }
    }

    /// The `(actor, seq)` of a batch that is neither applied nor queued.
    fn wanted(&self, eb: &EncodedBatch) -> Option<(u64, u32)> {
        let (actor, seq, _) = eb.header()?;
        (seq > 0 && !self.doc.vv.contains(actor, seq) && !self.queued_keys.contains(&(actor.0, seq))).then_some((actor.0, seq))
    }

    /// Queues `bytes` (the batch `key` names).
    fn enqueue(&mut self, key: (u64, u32), bytes: Vec<u8>) {
        self.queued_keys.push(key);
        self.queue.push_back(bytes);
    }

    /// The migration actor of this installation and document (SYNC §15.4).
    fn migration_actor(&self) -> Option<u64> {
        self.author.as_ref().map(|a| ActorId::import(&ihn_core::id::migration_source(a.actor.inst(), &self.doc_id)).0)
    }

    /// An import batch of a Drive revision that the next compaction would trim at once (older than the journal's
    /// age limit; not the migration actor's, which waits for the relay seal).
    fn foldable(&self, actor: u64, clock: u64, wall: u64) -> bool {
        ActorId(actor).is_import() && Some(actor) != self.migration_actor() && clock.saturating_add(JOURNAL_MAX_AGE_MS) < wall
    }

    /// The journal prefixes compaction may delete: `actor → through`.
    fn trimmable(&self, wall: u64) -> Through {
        let own = self.author.as_ref().map(|a| a.actor.inst());
        // The migration actor's batches carry 5.x clocks (often older than the age limit): like own batches they
        // stay until the relay has sealed them (SYNC §15.4).
        let migration = self.migration_actor();
        let unsealed = |e: &Entry| Some(e.actor) == migration && self.record.relay.sealed.get(e.actor).is_none_or(|&s| e.seq > s);
        let (mut through, mut stopped, mut left) = (Through::new(), None, self.journal.bytes);
        for e in &self.journal.e {
            if stopped == Some(e.actor) {
                continue;
            }
            let old = e.clock.saturating_add(JOURNAL_MAX_AGE_MS) < wall && !unsealed(e);
            if self.doc.vv.contains(ActorId(e.actor), e.seq) && (old || self.covered.contains(ActorId(e.actor), e.seq)) {
                through_set(&mut through, e.actor, e.seq);
                left -= e.bytes.len();
            } else {
                stopped = Some(e.actor);
            }
        }
        // The 8 MiB cap: the oldest received batches go first, own ones last.
        while left > JOURNAL_MAX_BYTES {
            let (mut best, mut seen): (Option<(bool, u64, usize)>, Option<u64>) = (None, None);
            for (i, e) in self.journal.e.iter().enumerate() {
                // The head of each actor: its first entry beyond what is already trimmed.
                if seen == Some(e.actor) || through_of(&through, e.actor).is_some_and(|t| e.seq <= t) {
                    continue;
                }
                seen = Some(e.actor);
                let key = (Some(ActorId(e.actor).inst()) == own || Some(e.actor) == migration, e.clock);
                if best.is_none_or(|b| key < (b.0, b.1)) {
                    best = Some((key.0, key.1, i));
                }
            }
            let Some((_, _, i)) = best else { break };
            let e = &self.journal.e[i];
            through_set(&mut through, e.actor, e.seq);
            left -= e.bytes.len();
        }
        through
    }
}

// ---- Replica ------------------------------------------------------------------------------------------------------

/// The session as `ihn-sync` sees it.
pub struct Rep<'a> {
    s: &'a mut Session,
    host: &'a mut dyn Host,
    contact: bool,
}

impl Rep<'_> {
    /// The tail of `receive` once `n` batches were offered and `duplicate` of them were not queued.
    fn drained(&mut self, n: u32, duplicate: u32, network: bool) -> ReceiveResult {
        let s = &mut *self.s;
        let mut r = ReceiveResult { duplicate, ..ReceiveResult::default() };
        let mark = (s.changes.pages.len(), n - duplicate);
        let bulk = network && s.bulk();
        if !(self.contact && bulk) {
            let budget = if self.contact { CONTACT_BUDGET_MS } else if bulk { IDLE_BUDGET_MS } else { f64::INFINITY };
            s.drain(self.host, budget);
        }
        r.queued = s.queue.len() as u32 + s.partial.is_some() as u32;
        r.applied = mark.1.saturating_sub(r.queued);
        s.refresh_wire();
        for page in &s.changes.pages[mark.0..] {
            if !r.changed_pages.contains(page) {
                r.changed_pages.push(*page);
            }
        }
        r
    }
}

impl Replica for Rep<'_> {
    fn doc_id(&self) -> &DocId { &self.s.doc_id }
    fn has_item(&self, item: Id) -> bool { self.s.doc.items.contains_key(&item) }
    fn version_vector(&self) -> &VersionVector { if self.s.unstored.is_empty() { &self.s.doc.vv } else { &self.s.wire_vv } }

    fn batches_since(&self, have: &VersionVector, max_bytes: usize) -> Result<Vec<EncodedBatch>, Compacted> {
        let (s, mut out, mut size, vv) = (&*self.s, Vec::new(), 0, self.version_vector());
        // Validate every missing sequence before applying the byte budget.
        // Reuse the binary searches to bound the ordered scan. A single
        // new stroke then visits one journal entry even after a long session.
        // Extras can precede the contiguous ranges of another actor.
        let pairs = vv.iter().flat_map(|(a, top)| (have.get(a)..top).map(move |n| (a, n + 1))).chain(vv.extras());
        let (mut first, mut end) = (usize::MAX, 0);
        for (actor, seq) in pairs.filter(|&(a, seq)| !have.contains(a, seq)) {
            let at = s.journal.find(actor.0, seq).map_err(|_| Compacted)?;
            first = first.min(at);
            end = end.max(at + 1);
        }
        if end == 0 { return Ok(out); }
        for e in &s.journal.e[first..end] {
            if have.contains(ActorId(e.actor), e.seq) || !vv.contains(ActorId(e.actor), e.seq) {
                continue;
            }
            if !out.is_empty() && size + e.bytes.len() > max_bytes {
                break;
            }
            size += e.bytes.len();
            out.push(EncodedBatch(e.bytes.clone()));
        }
        Ok(out)
    }

    fn receive(&mut self, b: &[EncodedBatch], from: PeerRef) -> ReceiveResult {
        let mut duplicate = 0;
        self.s.sibling |= from == PeerRef::Tab;
        for eb in b {
            match self.s.wanted(eb) {
                Some(key) => self.s.enqueue(key, eb.0.clone()),
                None => duplicate += 1,
            }
        }
        self.drained(b.len() as u32, duplicate, matches!(from, PeerRef::Tab | PeerRef::Peer(_) | PeerRef::Relay(_)))
    }

    fn snapshot(&self) -> Option<EncodedSnapshot> {
        (self.s.unstored.is_empty() && !self.s.batches_pending() && self.s.incoming.is_empty()).then(|| snapshot::encode(&self.s.doc))
    }

    fn load_snapshot(&mut self, snap: &EncodedSnapshot, from: PeerRef) -> ReceiveResult {
        let s = &mut *self.s;
        // Downloads and imports need the result synchronously. A peer can
        // retry while we write, so collapse only byte-identical copies.
        if matches!(from, PeerRef::Peer(_) | PeerRef::Tab) && (self.contact || !s.incoming.is_empty()) {
            if s.incoming.contains(snap) {
                return ReceiveResult { duplicate: 1, ..Default::default() };
            }
            // Under exceptional pressure use the synchronous path instead
            // of losing a distinct edit or retaining unbounded history.
            let bytes = s.incoming.iter().map(|x| x.0.len()).sum::<usize>();
            if s.incoming.is_empty() || (s.incoming.len() < MAX_PENDING_COPIES && snap.0.len() <= MAX_PENDING_BYTES.saturating_sub(bytes)) {
                s.incoming.push_back(snap.clone());
                return ReceiveResult { queued: 1, ..Default::default() };
            }
        }
        s.merge_snapshot(snap, self.host.time() as u64)
    }

    fn missing_assets(&self) -> Vec<Hash> { self.s.referenced_assets().into_iter().filter(|h| self.s.asset_blob(h).is_none()).collect() }

    fn missing_visible(&self) -> Vec<Hash> { self.s.attached_images().into_iter().filter(|h| self.s.asset_blob(h).is_none()).collect() }
    fn missing_attached(&self) -> Vec<Hash> {
        let mut out = self.missing_visible();
        out.extend(ihn_core::history::needed_assets(&self.s.doc).into_iter().take(crate::export::pdf::VERSION_ASSETS).filter(|h| self.s.asset_blob(h).is_none()));
        out
    }
    fn held_assets(&self) -> Vec<Hash> { self.s.attached_images().into_iter().filter(|h| self.s.asset_blob(h).is_some()).collect() }
    fn held_attached(&self) -> Vec<Hash> {
        let mut out = self.held_assets();
        out.extend(ihn_core::history::needed_assets(&self.s.doc).into_iter().take(crate::export::pdf::VERSION_ASSETS).filter(|h| self.s.asset_blob(h).is_some()));
        out
    }
    fn assets_added(&self) -> u32 { self.s.images_added }
    fn assets_lost(&self) -> u32 { self.s.assets_lost }

    fn put_asset(&mut self, h: Hash, bytes: BlobHandle) {
        if self.s.asset_add(h, bytes) {
            self.s.new_assets.push((h, bytes, String::new(), -1.0));
        }
    }

    fn asset(&self, h: &Hash) -> Option<BlobHandle> { self.s.asset_blob(h) }
    fn can_edit(&self) -> bool { self.s.writable() }
    fn retain(&mut self, covered: &VersionVector) { self.s.covered.merge(covered) }
}

/// Lends the open session to the sync engine (or to `doc::open`) as a `Replica`, then writes what the calls
/// produced (journal entries, assets), announces changes and schedules the queue and compaction.
pub fn with_replica<R>(app: &mut App, host: &mut dyn Host, f: impl FnOnce(&mut dyn Replica) -> R) -> Option<R> {
    let mut s = app.st.doc_session.s.take()?;
    let contact = app.sched.is_busy() || app.st.editor_viewport.pen_writing;
    s.refresh_wire();
    let empty = s.incoming.is_empty();
    let pending = s.batches_pending();
    let r = f(&mut Rep { s: &mut s, host, contact });
    let queued = empty && !s.incoming.is_empty();
    let changed = pending != s.batches_pending();
    app.st.doc_session.s = Some(s);
    if queued {
        app.sched.defer(W_MERGE, MERGE_QUIET_MS, true);
    }
    if queued || changed {
        shell::signal(app, host, sig::STATE, "");
    }
    after(app, host);
    Some(r)
}

/// `Replica::receive` of batches the caller gives away (a 5.x import: megabytes): queued without a copy, and the
/// store transaction that journals them is sized once instead of doubling.
///
/// Import batches of a Drive revision older than the journal's age limit would be appended to `ops`, kept in the
/// in-memory journal and deleted from both by the compaction that follows the import (the forced one of the open,
/// or the holder's). They are folded into page chunks directly instead: applied (their pages become dirty) but
/// neither journalled nor appended, so megabytes are not written twice and not held three times (journal, store
/// transaction, out-buffer) while the open runs. Only when this tab will compact: persistent, holding the network
/// lock, storage healthy, no compaction in flight; otherwise they take the journal path.
pub fn receive_owned(app: &mut App, host: &mut dyn Host, batches: Vec<EncodedBatch>) -> Option<ReceiveResult> {
    let mut s = app.st.doc_session.s.take()?;
    let fold = !store::degraded(app) && s.compact_req == 0;
    let contact = app.sched.is_busy();
    let (wall, fold) = (host.time() as u64, fold && s.persistent && s.net_holder);
    s.refresh_wire();
    let (n, mut duplicate, mut journalled) = (batches.len() as u32, 0, 0);
    for eb in batches {
        match s.wanted(&eb) {
            Some(key) => {
                if fold && eb.header().is_some_and(|(_, _, clock)| s.foldable(key.0, clock, wall)) {
                    s.folded.push(key);
                } else {
                    // Each journal put adds the batch and a key of a few dozen bytes.
                    journalled += eb.0.len() + 128;
                }
                s.enqueue(key, eb.0);
            }
            None => duplicate += 1,
        }
    }
    if s.persistent {
        s.pending.buf.reserve(journalled);
    }
    let r = Rep { s: &mut s, host, contact }.drained(n, duplicate, false);
    app.st.doc_session.s = Some(s);
    after(app, host);
    Some(r)
}

/// What remote batches and snapshots changed since the last call (the reader of `sig::CHANGED`).
pub fn take_changes(app: &mut App) -> Changes {
    let mut c = get_mut(app).map(|s| (std::mem::take(&mut s.announced), std::mem::take(&mut s.changes)).1).unwrap_or_default();
    for list in [&mut c.pages, &mut c.items, &mut c.page_props] {
        list.sort_unstable();
        list.dedup();
    }
    c
}

/// The local batches that became durable since the last call, in commit order (`SyncEngine::local_batch`).
pub fn drain_local(app: &mut App) -> Vec<EncodedBatch> { get_mut(app).map(|s| std::mem::take(&mut s.outbox)).unwrap_or_default() }

/// The sync engine's status (`collab` calls this whenever it changes); `None` detaches the engine.
pub fn set_sync_status(app: &mut App, host: &mut dyn Host, status: Option<SyncStatus>) {
    let Some(s) = get_mut(app) else { return };
    // Degraded storage: the error state lasts until every own batch is sealed (ARCHITECTURE §4.4).
    if status.as_ref().is_some_and(|st| st.unsealed_local == 0) {
        s.failed = false;
    }
    if s.sync != status {
        s.sync = status;
        shell::signal(app, host, sig::STATE, "");
    }
}

/// The status the save presentation uses: the engine's, or one derived from the persisted record.
pub fn sync_status(app: &App) -> SyncStatus {
    let Some(s) = get(app) else { return SyncStatus::default() };
    let mut st = s.sync.clone().unwrap_or_else(|| SyncStatus {
        unsealed_local: s.unsealed_local(),
        // A newly opened file is unconfirmed until its Drive metadata arrives.
        not_created: !s.record.flags.created,
        export_pending: s.record.flags.export_pending,
        online: !shell::offline(app),
        auth_paused: auth::reconnecting(app),
        ..SyncStatus::default()
    });
    // The engine does not see own batches before their IDB commit; they are unsealed all the same.
    if s.sync.is_some() {
        st.unsealed_local += s.unstored.len() as u32;
    }
    st.export_pending |= s.lost.is_some() || s.record.flags.export_pending || !s.incoming.is_empty() || s.batches_pending();
    if s.sync.is_none() { st.export_pending |= s.record.upload_pending(); }
    st
}

fn after(app: &mut App, host: &mut dyn Host) {
    let Some(s) = get_mut(app) else { return };
    let mut tx = std::mem::take(&mut s.pending);
    for (hash, blob, mime, size) in std::mem::take(&mut s.new_assets) {
        if !s.persistent {
            continue;
        }
        let damaged = s.damaged.iter().position(|h| *h == hash);
        if let Some(at) = damaged {
            s.damaged.swap_remove(at);
            tx.asset_forget(&hash);
        }
        tx.asset_put(&hash, blob, &mime, size);
        if damaged.is_none() {
            tx.asset_ref(&hash, 1, false);
        }
    }
    // One signal per batch of changes: the next one follows `take_changes`.
    let changed = s.changes != Changes::default() && !std::mem::replace(&mut s.announced, true);
    let queued = s.batches_pending();
    let bulk = queued && s.bulk();
    if !tx.is_empty() {
        let req = app.req(Mod::DocSession);
        store::tx(app, host, req, tx);
    }
    if queued {
        if bulk && (app.sched.is_busy() || app.st.editor_viewport.pen_writing) {
            // A small pending delivery may already have armed a zero-delay
            // drain before this became a paste or a catch-up burst.
            app.sched.cancel(W_DRAIN);
            app.sched.defer(W_DRAIN, MERGE_QUIET_MS, true);
        } else if app.sched.is_busy() {
            app.sched.frame(host.out(), Mod::DocSession);
        } else {
            app.sched.defer(W_DRAIN, 0.0, true);
        }
    }
    if changed {
        app.sched.defer(W_COMPACT, COMPACT_QUIET_MS, true);
        shell::signal(app, host, sig::CHANGED, "");
    }
    if get(app).is_some_and(|s| s.sibling) && !queued {
        sibling_assets(app, host);
    }
}

// ---- write path ---------------------------------------------------------------------------------------------------

/// One user action: `f` fills the transaction; the batch is applied, journalled and (after the commit) handed to
/// the sync engine. `None` when there is no writable session or `f` added nothing.
pub fn edit(app: &mut App, host: &mut dyn Host, f: impl FnOnce(&mut Tx)) -> Option<Edit> {
    let wall = host.time() as u64;
    let degraded = store::degraded(app);
    let s = app.st.doc_session.s.as_mut().filter(|s| s.writable())?;
    let author = s.author.as_mut()?;
    let mut tx = Tx::new(&s.doc, author, wall);
    f(&mut tx);
    if tx.is_empty() {
        return None;
    }
    let batch = tx.commit();
    let again = s.unsaved && host.now() - s.again_at >= AGAIN_MS;
    s.images_added += batch.ops.iter().any(|op| matches!(op, Op::VersionAdd { .. } | Op::ItemPut { body: Body::Image { .. }, .. } | Op::PageNew { background: Background::Custom { .. }, .. } | Op::PageSet { prop: ihn_core::op::PageProp::Background(Background::Custom { .. }), .. })) as u32;
    let inverse = s.doc.inverse(&batch);
    // Encode the intact operations once. The journal and the upload
    // use these bytes, so the document can take the stroke buffers.
    let encoded = snapshot::encode_batch(&batch);
    let (actor, seq, clock) = (batch.actor.0, batch.seq, batch.clock);
    let changes = s.doc.apply_owned(batch);
    if let Some(checkpoint) = &mut s.checkpoint {
        checkpoint.record(&s.doc, &changes);
    }
    s.journal_put(actor, seq, clock, encoded.0.clone());
    s.record.seq.insert(actor, seq);
    let mark = s.author.as_mut().and_then(|a| a.ids.persist_mark());
    s.mark = mark.unwrap_or(s.mark);
    if s.persistent && !degraded {
        let mut t = StoreTx::new();
        let with_record = !std::mem::replace(&mut s.record_stored, true);
        if with_record {
            t.doc_put(&s.doc_id, &s.record);
        }
        t.ops_append(&s.doc_id, actor, seq, &encoded.0);
        s.record.flags.export_pending = true;
        if let Some(mark) = mark {
            t.kv_put(&s.account, &kv::ctr(actor), &Value::from(mark as f64));
        }
        let req = app.req(Mod::DocSession);
        get_mut(app).unwrap().unstored.push(PendingAppend { req, actor, seq, batch: encoded, with_record });
        store::tx(app, host, req, t);
    } else {
        // Degraded storage: the in-memory journal holds the batch and the relay seal is the durability point.
        s.failed = true;
        s.outbox.push(encoded);
        s.refused(host);
        shell::signal(app, host, sig::COMMITTED, "");
        if again {
            store_again(app, host);
        }
    }
    app.sched.defer(W_COMPACT, COMPACT_QUIET_MS, true);
    if get_mut(app).is_some_and(|s| !std::mem::replace(&mut s.unsent_armed, true)) {
        app.sched.timer(host.out(), T_UNSENT, UNSENT_MS);
    }
    shell::signal(app, host, sig::STATE, "");
    Some(Edit { seq, inverse, changes })
}

/// A look at the batches Drive lacks. `all`: the document closes, there is no second look.
fn unsent(app: &mut App, host: &mut dyn Host, all: bool) {
    let busy = app.sched.is_busy() || app.st.editor_viewport.pen_writing;
    let Some(s) = get_mut(app).filter(|s| s.persistent) else { return };
    let Some(actor) = s.author.as_ref().map(|a| a.actor.0) else { return };
    let mut next = 500.0;
    while all || !busy {
        let last = s.record.seq.get(actor).copied().unwrap_or(0);
        let through = if all { last } else { s.unsent_seq };
        // What earlier sessions of this browser wrote as somebody else has waited long enough.
        let earlier = s.record.seq.iter().filter(|a| a.0 != actor).map(|a| (a.0, u32::MAX));
        let mut look = super::unsent::Look::Clean;
        for (actor, through) in earlier.chain([(actor, through)]) {
            look = super::unsent::keep(host, &s.doc_id, &s.record, actor, through, s.journal.e.iter().filter(|e| e.actor == actor).map(|e| (e.seq, &e.bytes[..])));
            if look == super::unsent::Look::More {
                break;
            }
        }
        if look == super::unsent::Look::More {
            if all { continue }
            break;
        }
        s.unsent_seq = last;
        next = if through < last { UNSENT_MS } else { 10_000.0 };
        s.unsent_armed = look == super::unsent::Look::Left || through < last;
        break;
    }
    if !all && s.unsent_armed {
        app.sched.timer(host.out(), T_UNSENT, next);
    }
}

fn appended(app: &mut App, host: &mut dyn Host, at: usize, io: &crate::abi::Io) {
    let time = host.time();
    let Some(s) = get_mut(app) else { return };
    let PendingAppend { batch, with_record, .. } = s.unstored.swap_remove(at);
    let mut reply = Reply::new(io);
    if reply.ok() {
        s.saved_at = time;
        // The `docs` record vanished (retention in another tab): the batch is stored, write the record again.
        if with_record {
            reply.skip();
        }
        reply.skip();
        if reply.flag() == Some(false) {
            let mut t = StoreTx::new();
            t.doc_put(&s.doc_id, &s.record);
            let req = app.req(Mod::DocSession);
            store::tx(app, host, req, t);
        }
    } else {
        s.failed = true;
        s.record_stored &= !with_record;
        s.refused(host);
    }
    let Some(s) = get_mut(app) else { return };
    s.outbox.push(batch);
    shell::signal(app, host, sig::COMMITTED, "");
    shell::signal(app, host, sig::STATE, "");
}

/// Offers the store again what it refused: the whole journal, so that it has no gap. After a full disk was cleaned up,
/// or when the user asks to retry.
pub fn store_again(app: &mut App, host: &mut dyn Host) {
    let now = host.now();
    let Some(s) = get_mut(app).filter(|s| s.persistent && s.unsaved && s.again_req == 0) else { return };
    s.again_at = now;
    let mut t = StoreTx::new();
    if !std::mem::replace(&mut s.record_stored, true) {
        t.doc_put(&s.doc_id, &s.record);
    }
    for e in &s.journal.e {
        t.ops_put(&s.doc_id, e.actor, e.seq, &e.bytes);
    }
    if let Some(actor) = s.author.as_ref().map(|a| a.actor.0) {
        t.seq_put(&s.doc_id, actor, s.record.seq.get(actor).copied().unwrap_or(0));
        t.kv_put(&s.account, &kv::ctr(actor), &Value::from(s.mark as f64));
    }
    let req = app.req(Mod::DocSession);
    get_mut(app).unwrap().again_req = req;
    store::reopen(app, host);
    store::tx(app, host, req, t);
}

/// Stores an asset of the open document (image bytes, a source PDF) and keeps its blob handle.
pub fn put_asset(app: &mut App, host: &mut dyn Host, hash: Hash, blob: BlobHandle, mime: &str, size: f64) {
    let Some(s) = get_mut(app) else { return };
    if s.asset_add(hash, blob) {
        s.new_assets.push((hash, blob, mime.into(), size));
    }
    after(app, host);
}

/// The stored bytes of an asset are not the ones it was made of. It counts as missing from now on, so the copy in
/// Drive is looked for; the record in the store stays as it is until that arrives.
pub fn asset_damaged(app: &mut App, host: &mut dyn Host, hash: Hash) {
    let Some(s) = get_mut(app) else { return };
    let Some(at) = s.assets.iter().position(|a| a.0 == hash) else { return };
    let blob = s.assets.swap_remove(at).1;
    s.new_assets.retain(|a| a.0 != hash);
    s.damaged.push(hash);
    s.assets_lost += 1;
    store::release(app, host, blob);
}

/// Sets the Drive facts of the open document (`doc::open` after the metadata arrived) and stores the record.
pub fn set_meta(app: &mut App, host: &mut dyn Host, name: &str, can_edit: bool, meta: Value, export: Option<(String, Vec<u8>)>) {
    let time = host.time();
    let Some(s) = get_mut(app) else { return };
    s.can_edit = can_edit;
    s.record.name = name.into();
    s.record.drive_meta = meta;
    s.record.last_opened_at = time;
    // Field patches, never the whole record: `seq` and `relay` belong to the tabs that append and seal. (Until the
    // record exists the patches do nothing and the compaction below writes it whole.)
    let mut t = StoreTx::new();
    t.doc_patch(&s.doc_id, &[(&["name"], Value::from(name)), (&["driveMeta"], s.record.drive_meta.clone()), (&["lastOpenedAt"], Value::from(time))]);
    t.persist(&s.account, &s.doc_id, &mut s.record, Record::Flags { relay_pending: None, export_pending: None, created: Some(true) });
    if let Some((head, vv)) = export {
        t.persist(&s.account, &s.doc_id, &mut s.record, Record::KnownExport { head, vv });
    }
    if s.persistent && s.record_stored {
        let req = app.req(Mod::DocSession);
        store::tx(app, host, req, t);
    }
    compact(app, host, true);
    shell::signal(app, host, sig::STATE, "");
}

/// A sync record of the open document (`SyncEffect::Persist`): written and mirrored in `Session::record`.
pub fn persist(app: &mut App, host: &mut dyn Host, r: Record) {
    let Some(s) = get_mut(app) else { return };
    let mut t = StoreTx::new();
    t.persist(&s.account, &s.doc_id, &mut s.record, r);
    if s.persistent {
        let req = app.req(Mod::DocSession);
        store::tx(app, host, req, t);
    }
    shell::signal(app, host, sig::STATE, "");
}

/// Writes the open document's record whole and folds its pages into chunks: a document the 5.x migration has just
/// built (W5.6), which nobody else holds yet.
pub fn write_record(app: &mut App, host: &mut dyn Host) {
    let Some(s) = get_mut(app).filter(|s| s.persistent) else { return };
    let mut t = StoreTx::new();
    t.doc_put(&s.doc_id, &s.record);
    s.record_stored = true;
    let req = app.req(Mod::DocSession);
    store::tx(app, host, req, t);
    compact(app, host, true);
}

/// A queued copy has no journal entries of its own. Finish it before
/// the last checkpoint on Home, pagehide or a document switch. During
/// editing return to the event loop between distinct copies.
fn merge_pending(app: &mut App, host: &mut dyn Host, all: bool) {
    let Some(s) = get_mut(app).filter(|s| !s.incoming.is_empty()) else { return };
    while let Some(copy) = s.incoming.pop_front() {
        s.merge_snapshot(&copy, host.time() as u64);
        if !all { break; }
    }
    if s.incoming.is_empty() {
        app.sched.cancel(W_MERGE);
    } else {
        app.sched.defer(W_MERGE, MERGE_QUIET_MS, true);
    }
    after(app, host);
    crate::collab::kick(app, host);
    shell::signal(app, host, sig::STATE, "");
}

// ---- compaction ---------------------------------------------------------------------------------------------------

/// Folds dirty pages into chunks and trims the journal. Only the `ihn6-net` holder compacts; `force` is for the
/// tab that just downloaded the document (nothing is stored yet, so there is nothing to race with).
pub fn compact(app: &mut App, host: &mut dyn Host, force: bool) {
    // Home, visibility loss and pagehide cannot rely on another idle
    // callback. Finish and journal a partially received document first.
    if let Some(s) = get_mut(app).filter(|s| s.batches_pending()) {
        s.drain(host, f64::INFINITY);
        app.sched.cancel(W_DRAIN);
        after(app, host);
    }
    checkpoint(app, host, force, false);
}

fn checkpoint(app: &mut App, host: &mut dyn Host, force: bool, background: bool) {
    merge_pending(app, host, true);
    let (wall, degraded) = (host.time() as u64, store::degraded(app));
    let Some(s) = get_mut(app) else { return };
    if !s.persistent || degraded || s.compact_req != 0 || s.batches_pending() || !(s.net_holder || force) {
        return;
    }
    if s.incomplete() {
        return; // the surviving chunks and the journal are all there is
    }
    // Keep the append journal and dirty markers intact
    // between slices. A forced save or exit always writes in one transaction.
    let mut prepared = s.checkpoint.take_if(|c| !s.full_compact && c.append(&s.doc));
    if prepared.is_none() && background && !s.full_compact {
        let actor = s.author.as_ref().map_or_else(ActorId::default, |a| a.ids.actor);
        let deadline = host.now() + 1.5;
        match snapshot::ChunkEncoder::prepare(&mut s.preparing, &s.doc, actor, || host.now() >= deadline) {
            snapshot::Preparation::Yield => {
                s.checkpoint = None; // the old page bytes are already stale
                app.sched.cancel(W_COMPACT); // merge_pending can have queued the same job
                if app.sched.defer(W_COMPACT, COMPACT_QUIET_MS, true) { return; }
                // A full scheduler queue must not cost us a checkpoint.
                return compact(app, host, force);
            }
            snapshot::Preparation::Ready(chunk) => prepared = Some(chunk),
            snapshot::Preparation::Immediate => {}
        }
    } else {
        s.preparing = None;
    }
    let (mut pages, header) = s.doc.take_dirty();
    if std::mem::take(&mut s.full_compact) {
        pages = s.doc.chunk_pages();
        pages.extend(s.chunks.iter().map(|c| c.0));
        ihn_core::sort::ord(&mut pages);
        pages.dedup();
    }
    // take_dirty just cleared the guard observed by snapshot encoding.
    // Invalidate before any early return, including a moved or deleted page.
    if !pages.is_empty() {
        s.checkpoint = None;
    }
    let through = s.trimmable(wall);
    if pages.is_empty() && !header && through.is_empty() && s.record_stored {
        return;
    }
    // The trimmed journal entries are freed before the chunks are encoded (the peak of a large compaction).
    let journal = &mut s.journal;
    let mut freed = 0;
    journal.e.retain(|e| {
        let keep = through_of(&through, e.actor).is_none_or(|t| e.seq > t);
        if !keep {
            freed += e.bytes.len();
        }
        keep
    });
    journal.bytes -= freed;
    if journal.e.is_empty() {
        journal.e = Vec::new();
    }
    // Size a large multi-page transaction before reserving it. For the common single-page
    // edit the sizing pass already has the exact bytes that go into the transaction.
    let single_page = pages.len() == 1;
    let mut scratch = ihn_core::codec::Writer::default();
    let header_bytes = snapshot::encode_header(&s.doc);
    let mut size = header_bytes.len() + 512 + s.record.vv.len() + through.len() * (s.doc_id.len() + 64);
    let mut writes = Vec::with_capacity(pages.len());
    for page in pages {
        let at = s.chunks.iter().position(|c| c.0 == page);
        if !s.doc.has_chunk(page) {
            if let Some(at) = at {
                writes.push((page, Some(s.chunks.swap_remove(at).1), false));
            }
        } else {
            let len = if let Some(chunk) = &prepared {
                debug_assert!(single_page && chunk.data().0 == page);
                chunk.data().1.len()
            } else {
                scratch.buf.clear();
                snapshot::encode_chunk_into(&s.doc, page, &mut scratch);
                scratch.buf.len()
            };
            size += len + s.doc_id.len() + 48;
            writes.push((page, at.map(|at| s.chunks[at].1), true));
        }
    }
    let mut t = StoreTx::new();
    t.strict = true; // survives a power cut, with the appends before it
    let mut vv = ihn_core::codec::Writer::default();
    s.doc.vv.encode(&mut vv);
    s.record.vv = vv.buf;
    let count = s.chunks.len() + writes.iter().filter(|w| w.1.is_none() && w.2).count();
    s.record.chunks = Some(count as u32);
    t.reserve(size + if s.record_stored { 0 } else { 4096 });
    if !std::mem::replace(&mut s.record_stored, true) {
        t.doc_put(&s.doc_id, &s.record);
    } else {
        t.doc_patch(&s.doc_id, &[(&["vv"], Value::from(&s.record.vv[..])), (&["chunks"], Value::from(count as f64))]);
    }
    t.chunk_put(&s.doc_id, 0, &header_bytes);
    drop(header_bytes);
    for (page, chunk, put) in writes {
        if !put {
            t.chunk_del(&s.doc_id, chunk.unwrap_or(0));
            continue;
        }
        let chunk = chunk.unwrap_or_else(|| {
            s.next_chunk += 1;
            s.chunks.push((page, s.next_chunk - 1));
            s.next_chunk - 1
        });
        if !single_page {
            scratch.buf.clear();
            snapshot::encode_chunk_into(&s.doc, page, &mut scratch);
        }
        if single_page {
            let encoded = prepared.take().unwrap_or_else(|| snapshot::Checkpoint::new(page, std::mem::take(&mut scratch.buf)));
            t.chunk_put(&s.doc_id, chunk, encoded.data().1);
            if encoded.capacity() <= CHECKPOINT_LIMIT {
                s.checkpoint = Some(encoded);
            }
        } else {
            t.chunk_put(&s.doc_id, chunk, &scratch.buf);
        }
    }
    drop(scratch);
    for &(actor, seq) in &through {
        t.ops_trim(&s.doc_id, actor, seq);
    }
    let req = app.req(Mod::DocSession);
    get_mut(app).unwrap().compact_req = req;
    store::tx(app, host, req, t);
}

// ---- load and close -----------------------------------------------------------------------------------------------

/// Ends the open session: releases the network lock and the asset handles.
pub fn close(app: &mut App, host: &mut dyn Host) {
    if crate::shell::view(app) == crate::shell::View::Editor {
        crate::editor::viewport::remember(app, host);
    }
    if get(app).is_some_and(|s| s.unsent_armed) {
        unsent(app, host, true);
        app.sched.clear(host.out(), T_UNSENT);
    }
    let st = &mut app.st.doc_session;
    st.load = None;
    st.later.clear();
    st.asset_req = 0;
    let net = std::mem::take(&mut st.net_req);
    if net != 0 {
        locks::release(host, net);
    }
    let Some(s) = st.s.take() else { return };
    for (_, blob) in s.assets {
        store::release(app, host, blob); // an image placed just now may still wait to be stored
    }
    app.sched.cancel(W_COMPACT);
    app.sched.cancel(W_DRAIN);
    app.sched.cancel(W_MERGE);
    shell::signal(app, host, sig::CLOSED, &s.doc_id);
}

/// The network lock follows the sync engine: a hidden page gives it to a visible tab and asks again when it returns.
pub fn hold_net(app: &mut App, host: &mut dyn Host, hold: bool) {
    let Some(s) = get(app).filter(|s| s.persistent) else { return };
    let name = locks::net_name(&s.account, &s.doc_id);
    let asked = app.st.doc_session.net_req;
    if hold == (asked != 0) {
        return;
    }
    if hold {
        let req = app.req(Mod::DocSession);
        app.st.doc_session.net_req = req;
        locks::request(host, req, &name, false);
    } else {
        // Compaction belongs to the holder: finish it while the lock is ours.
        compact(app, host, false);
        app.st.doc_session.net_req = 0;
        if let Some(s) = get_mut(app) {
            s.net_holder = false;
        }
        locks::release(host, asked);
    }
}

/// Opens the session of `doc_id` from the store. `notify` (a request id of the caller's module) completes with
/// [`LOADED_EMPTY`] or [`LOADED_LOCAL`]; never inside this call. With an empty `account` the session is
/// memory-only.
pub fn load(app: &mut App, host: &mut dyn Host, account: &str, doc_id: &str, notify: u32) {
    // Leaving a document that still has a dirty page: one last compaction by the holder.
    compact(app, host, false);
    close(app, host);
    let mut l = Load { account: account.into(), doc_id: doc_id.into(), notify, slot: None, slot_asked: false, exchange: false, exchanged: false, restored: false, req: app.req(Mod::DocSession) };
    if account.is_empty() {
        l.req = T_LATER;
        app.sched.timer(host.out(), T_LATER, 0.0);
    } else {
        locks::acquire_slot(app, host, account, l.req);
    }
    app.st.doc_session.load = Some(l);
}

#[cfg(test)]
pub fn loading(app: &App) -> bool { app.st.doc_session.load.is_some() }

/// A session for a document created on this device (`doc::create`): empty, writable at once, not in Drive yet.
pub fn begin_new(app: &mut App, host: &mut dyn Host, account: &str, doc_id: &str, notify: u32) { load(app, host, account, doc_id, notify) }

fn read_store(app: &mut App, host: &mut dyn Host) {
    let req = app.req(Mod::DocSession);
    let Some(l) = app.st.doc_session.load.as_mut() else { return };
    let mut random = [0u8; 8];
    host.random(&mut random);
    let inst = ActorId::inst_from_random(u64::from_le_bytes(random));
    let mut t = StoreTx::new();
    t.kv_put_if_absent(&l.account, kv::INST, &Value::from(hex16(inst)));
    t.kv_scan(&l.account);
    Rows::ask(&mut t, &l.doc_id);
    Rows::ask(&mut t, &StoreTx::parked_key(&l.doc_id, &l.account));
    l.req = req;
    store::tx(app, host, req, t);
}

fn loaded(app: &mut App, host: &mut dyn Host, io: Option<&crate::abi::Io>) {
    let Some(mut l) = app.st.doc_session.load.take() else { return };
    let (wall, mut s) = (host.time() as u64, Session::new(&l.account, &l.doc_id));
    let (mut inst, mut marks, mut local) = (0u64, [0u64; 4], false);
    let mut reply = io.map(Reply::new).filter(Reply::ok);
    if let Some(reply) = &mut reply {
        reply.skip();
        let kv_rows = reply.rows();
        let (here, parked) = (Rows::read(reply), Rows::read(reply));
        if let Some(t) = exchange(&l.doc_id, &l.account, &here, &parked) {
            // Read again once the exchange is stored. If it cannot be stored, or the other account is writing right
            // now, this session keeps nothing on the device.
            if l.exchanged {
                app.st.doc_session.load = Some(l);
                return loaded(app, host, None);
            }
            (l.req, l.exchange, l.exchanged) = (app.req(Mod::DocSession), true, true);
            let req = l.req;
            app.st.doc_session.load = Some(l);
            return store::tx(app, host, req, t);
        }
        // The browser lost its database, or rows of it: batches that only this device had come back from their copies.
        let (mut t, keys) = (StoreTx::new(), here.ops.iter().map(|o| (o.0, o.1)).collect::<Vec<_>>());
        if !l.restored && super::unsent::restore(host, &mut t, &l.account, &l.doc_id, here.record.as_ref(), &keys) {
            (l.req, l.exchange, l.restored) = (app.req(Mod::DocSession), true, true);
            let req = l.req;
            app.st.doc_session.load = Some(l);
            return store::tx(app, host, req, t);
        }
        s.persistent = true;
        let find = |key: &str| kv_rows.iter().find(|(k, _)| k.items().get(1).and_then(Value::as_str) == Some(key)).map(|(_, v)| v);
        inst = find(kv::INST).and_then(Value::as_str).and_then(unhex16).unwrap_or(0);
        if let Some(slot) = l.slot {
            marks = SPARE_SLOTS.map(|x| find(&kv::ctr(locks::actor(inst, slot | x))).and_then(Value::as_f64).unwrap_or(0.0) as u64);
        }
        if let Some(record) = here.record.filter(|r| r.account == l.account) {
            s.record = record;
            s.record_stored = true;
            s.can_edit = s.record.drive_meta.get("canEdit").as_bool().unwrap_or(true);
        }
        let mut loader = Loader::default();
        let mut ok = true;
        let chunks = here.chunks;
        let mut header = false;
        for &(id, bytes) in &chunks {
            ok &= if id == 0 {
                header = loader.header(bytes).is_ok();
                header
            } else {
                loader.chunk(bytes).is_ok()
            };
            if let (true, Some(page)) = (id != 0, bytes.get(1..17)) {
                s.chunks.push((Id(u128::from_le_bytes(page.try_into().unwrap())), id));
                s.next_chunk = s.next_chunk.max(id + 1);
            }
        }
        let held = s.chunks.len() as u32;
        ok &= s.record.chunks.is_none_or(|n| held >= n) && (header || (chunks.is_empty() && s.record.vv.is_empty()));
        s.doc = loader.finish();
        local = !chunks.is_empty();
        if !ok {
            // A chunk is damaged or gone. What is left stays on screen, but the header's version vector speaks for the
            // whole document: only the journal's batches count as held. Drive's revision counts as unknown and this
            // installation's relay state as lost, so both are read again and merged before anything is written.
            let mut all = std::mem::take(&mut s.doc.vv);
            if let Some(vv) = VersionVector::from_bytes(&s.record.vv) {
                all.merge(&vv);
            }
            s.full_compact = true;
            if s.record.flags.created {
                (s.record.exports, s.record.last_export, s.record.relay) = (Vec::new(), None, Default::default());
                s.record.flags.export_pending = true;
                s.lost = Some(all);
            } else {
                s.doc.vv = all; // no copy exists anywhere else
            }
        }
        for (actor, seq, bytes) in here.ops {
            if let Ok(b) = snapshot::decode_batch(bytes) {
                s.journal_put(actor, seq, b.clock, bytes.to_vec());
                s.doc.apply_owned(b);
                local = true;
            }
        }
        // Only edits, none of its pages: nothing to show before Drive's copy is here.
        local &= !(chunks.is_empty() && s.doc.order().is_empty());
        // Dirty flags of the replay stay set: the next compaction folds the journal into the chunks.
    }
    if inst == 0 {
        let mut random = [0u8; 8];
        host.random(&mut random);
        inst = ActorId::inst_from_random(u64::from_le_bytes(random));
    }
    // Without the store the session cannot know its id high-water mark or seq: it takes a fresh install id, so
    // nothing it issues can collide with an earlier session.
    let slot = if s.persistent { l.slot } else { Some(0) };
    if let Some(slot) = slot {
        // Numbers this slot issued while the store refused writes, or whose rows are gone, may be with a peer or in the
        // relay: they are never issued again. Skipping them would leave a hole, which version vectors cannot describe
        // on the wire, so the tab writes as another actor of this installation until those batches are back.
        // (After a damage the missing numbers come back from Drive.)
        let spare = if slot < 0x40 { &SPARE_SLOTS[..] } else { &SPARE_SLOTS[..1] };
        let issued = |i: usize, host: &mut dyn Host| {
            let actor = ActorId::tab(inst, slot | spare[i]);
            let key = issued_key(actor, &s.doc_id);
            let noted = host.ls(LsOp::Get, &key, None).filter(|_| s.persistent);
            let (seq, id) = noted.as_deref().and_then(|v| v.split_once('|')).map_or((0, 0), |(s, m)| (s.parse().unwrap_or(0), m.parse().unwrap_or(0)));
            let seq = s.record.seq.get(actor.0).copied().unwrap_or(0).max(seq);
            let whole = s.doc.vv.get(actor) >= seq;
            if whole && noted.is_some() {
                host.ls(LsOp::Remove, &key, None);
            }
            (whole || s.lost.is_some(), actor, seq.max(s.doc.vv.get(actor)), marks[i].max(id))
        };
        let (_, actor, seq, mark) = (0..spare.len()).map(|i| issued(i, host)).find(|x| x.0).unwrap_or_else(|| issued(0, host));
        s.mark = mark;
        s.author = Some(Author::resume(IdGen::new(actor, mark), seq, &s.doc, wall));
    }
    let wanted: Vec<Hash> = s.referenced_assets().into_iter().collect();
    let (persistent, stored) = (s.persistent, s.record_stored);
    app.sched.new_session();
    // Copies of an earlier session are looked at again, so that they go once Drive has their batches. What it left without
    // one has waited long enough: browsers that are killed soon after every start would never copy it.
    let earlier = s.journal.e.iter().any(|e| s.record.seq.get(e.actor).is_some());
    s.unsent_seq = s.author.as_ref().and_then(|a| s.record.seq.get(a.actor.0)).copied().unwrap_or(0);
    s.unsent_armed = persistent && (earlier || super::unsent::docs(host, &l.account).contains(&l.doc_id));
    if s.unsent_armed {
        app.sched.timer(host.out(), T_UNSENT, if earlier { UNSENT_FIRST_MS } else { UNSENT_MS });
    }
    app.st.doc_session.s = Some(s);
    if persistent {
        let mut t = StoreTx::new();
        if stored {
            t.doc_patch(&l.doc_id, &[(&["lastOpenedAt"], Value::from(host.time()))]);
        }
        wanted.iter().for_each(|h| t.asset_get(h));
        let req = app.req(Mod::DocSession);
        app.st.doc_session.asset_req = req;
        app.st.doc_session.asset_wanted = wanted;
        app.st.doc_session.asset_skip = stored;
        // The asset handles arrive before `notify`: the caller sees the session with its stored assets.
        app.st.doc_session.later.push((l.notify, if local { LOADED_LOCAL } else { LOADED_EMPTY }));
        store::tx(app, host, req, t);
        let net = app.req(Mod::DocSession);
        app.st.doc_session.net_req = net;
        locks::request(host, net, &locks::net_name(&l.account, &l.doc_id), false);
    } else {
        shell::deliver(app, host, l.notify, if local { LOADED_LOCAL } else { LOADED_EMPTY }, 0, &[]);
    }
}

/// Asks for the rows of the account's documents that have copies of unsent batches, and names them.
pub fn ask_unsent(app: &mut App, host: &mut dyn Host, account: &str, req: u32) -> Vec<String> {
    let docs = super::unsent::docs(host, account);
    if !docs.is_empty() {
        let mut t = StoreTx::new();
        docs.iter().for_each(|d| Rows::ask(&mut t, d));
        store::tx(app, host, req, t);
    }
    docs
}

/// The answer to [`ask_unsent`]: what the store lacks is put back before anything queued later reads it.
pub fn restore_unsent(app: &mut App, host: &mut dyn Host, account: &str, docs: &[String], io: &crate::abi::Io) {
    let mut reply = Reply::new(io);
    if !reply.ok() {
        return;
    }
    let mut t = StoreTx::new();
    for doc in docs {
        let rows = Rows::read(&mut reply);
        let keys: Vec<_> = rows.ops.iter().map(|o| (o.0, o.1)).collect();
        super::unsent::restore(host, &mut t, account, doc, rows.record.as_ref(), &keys);
    }
    if !t.is_empty() {
        store::tx(app, host, 0, t);
    }
}

/// Images, sources and old versions that another tab of this browser added: only their batches travel between tabs.
/// The other tab may still be storing one, so each is looked for a few times.
fn sibling_assets(app: &mut App, host: &mut dyn Host) {
    if app.st.doc_session.asset_req != 0 {
        return;
    }
    let Some(s) = get_mut(app).filter(|s| s.persistent && s.sibling && !s.batches_pending()) else { return };
    s.sibling = false;
    let mut wanted: Vec<Hash> = s.referenced_assets().into_iter().filter(|h| s.asset_blob(h).is_none() && !s.damaged.contains(h)).collect();
    wanted.retain(|h| match s.looked_for.iter_mut().find(|x| x.0 == *h) {
        Some(x) => (x.1 < 4).then(|| x.1 += 1).is_some(),
        None => {
            s.looked_for.push((*h, 1));
            true
        }
    });
    if wanted.is_empty() {
        return;
    }
    let mut t = StoreTx::new();
    wanted.iter().for_each(|h| t.asset_get(h));
    let req = app.req(Mod::DocSession);
    let st = &mut app.st.doc_session;
    (st.asset_req, st.asset_wanted, st.asset_skip) = (req, wanted, false);
    store::tx(app, host, req, t);
}

fn assets_read(app: &mut App, host: &mut dyn Host, io: &crate::abi::Io) {
    let st = &mut app.st.doc_session;
    let (wanted, mut reply, mut arrived) = (std::mem::take(&mut st.asset_wanted), Reply::new(io), Vec::new());
    if let (true, Some(s)) = (reply.ok(), st.s.as_mut()) {
        if st.asset_skip {
            reply.skip();
        }
        for hash in wanted {
            let record = reply.value();
            let mut handles = Vec::new();
            record.get("blob").handles(&mut handles);
            for (i, &blob) in handles.iter().enumerate() {
                if i > 0 || !s.asset_add(hash, blob) {
                    host.out().obj_release(blob);
                } else if s.looked_for.iter().any(|x| x.0 == hash) {
                    arrived.push(hash);
                }
            }
            if handles.is_empty() && s.looked_for.iter().any(|x| x.0 == hash) {
                s.sibling = true;
                app.sched.timer(host.out(), T_ASSETS, 1_000.0);
            }
        }
    }
    if !arrived.is_empty() {
        arrived.iter().for_each(|h| super::backgrounds::asset_arrived(app, host, *h));
        crate::editor::pages::images_arrived(app, host);
        shell::signal(app, host, sig::STATE, "");
    }
    for (notify, status) in std::mem::take(&mut app.st.doc_session.later) {
        shell::deliver(app, host, notify, status, 0, &[]);
    }
}

// ---- module contract ----------------------------------------------------------------------------------------------

/// Called once at boot, in `app::MODULES` order, after the `Ui` table is bound.
pub fn init(_app: &mut App, _host: &mut dyn Host) {}

/// Events addressed to this module (ids made with `abi::tag`) and broadcasts (`Life`, `Msg`). Returns `abi::ret` bits.
pub fn event(app: &mut App, host: &mut dyn Host, event: &Event) -> u32 {
    match *event {
        Event::Timer(T_LATER) => loaded(app, host, None),
        Event::Timer(T_ASSETS) => sibling_assets(app, host),
        Event::Timer(T_UNSENT) => unsent(app, host, false),
        Event::Work { id: W_COMPACT, stale: false } => checkpoint(app, host, false, true),
        Event::Work { id: W_MERGE, stale: false } => merge_pending(app, host, false),
        Event::Work { id: W_DRAIN, stale: false } | Event::Frame(_) => {
            let budget = if app.sched.is_busy() { CONTACT_BUDGET_MS } else { IDLE_BUDGET_MS };
            // A frame armed for a small message may already be queued
            // when a large burst arrives. Do not start it during contact.
            let contact = matches!(event, Event::Frame(_))
                && (app.sched.is_busy() || app.st.editor_viewport.pen_writing);
            let done = get_mut(app).is_some_and(|s| !(contact && s.bulk()) && s.drain(host, budget));
            after(app, host);
            if done {
                crate::collab::kick(app, host);
                shell::signal(app, host, sig::STATE, "");
            }
        }
        Event::Io(io) => route_io(app, host, &io),
        Event::Msg(m) if m.chan == shell::sig::SIGNED_OUT => close(app, host),
        _ => {}
    }
    0
}

fn route_io(app: &mut App, host: &mut dyn Host, io: &crate::abi::Io) {
    let st = &mut app.st.doc_session;
    if let Some(l) = st.load.as_mut().filter(|l| l.req == io.req) {
        if !std::mem::replace(&mut l.slot_asked, true) {
            // The slot answer: 0..=255, or EXHAUSTED / UNAVAILABLE (read-only session).
            l.slot = u8::try_from(io.status).ok();
            read_store(app, host);
        } else if std::mem::take(&mut l.exchange) {
            if Reply::new(io).ok() { read_store(app, host) } else { loaded(app, host, None) }
        } else {
            loaded(app, host, Some(io));
        }
    } else if let Some(at) = st.s.as_ref().and_then(|s| s.unstored.iter().position(|a| a.req == io.req)) {
        appended(app, host, at, io);
    } else if let Some(s) = st.s.as_mut().filter(|s| s.again_req != 0 && s.again_req == io.req) {
        s.again_req = 0;
        if io.status >= 0 {
            (s.unsaved, s.failed, s.saved_at) = (false, false, host.time());
            if let Some(a) = &s.author {
                host.ls(LsOp::Remove, &issued_key(a.actor, &s.doc_id), None);
            }
            shell::signal(app, host, sig::STATE, "");
        }
    } else if let Some(s) = st.s.as_mut().filter(|s| s.compact_req == io.req) {
        s.compact_req = 0;
        if io.status < 0 {
            s.full_compact = true;
            // Folded import batches live only in the dirty pages until a compaction succeeds.
            app.sched.defer(W_COMPACT, COMPACT_QUIET_MS, true);
        } else {
            // A checkpoint of the document is a local save (5.18.0 `confirmLocalSave` after `saveToIndexedDb`, which
            // also runs when a document opens): the save details then say `This device · Saved`.
            s.saved_at = host.time();
            shell::signal(app, host, sig::STATE, "");
        }
    } else if io.req == st.asset_req {
        st.asset_req = 0;
        assets_read(app, host, io);
    } else if io.req == st.net_req && io.status == locks::GRANTED {
        if let Some(s) = st.s.as_mut() {
            s.net_holder = true;
        }
        app.sched.defer(W_COMPACT, COMPACT_QUIET_MS, true);
    }
}

/// `__IHN_TEST_API__.cmd('doc.session.<name>', args)`:
/// * `state` → `{docId, account, pages, items, live, name, vv, snapshot (FNV-1a of the canonical bytes), canEdit,
///   writable, persistent, netHolder, journal, uncommitted, failed, assets, missing}` or `{docId: ""}`;
/// * `fixture` → base64 of the snapshot of a small deterministic document (three pages: template, agenda, photo;
///   two strokes and an image) — the e2e spec wraps it into a v6 container PDF;
/// * `stroke` → appends one pen stroke to the first page (the write path); `compact` forces a compaction.
pub fn test_cmd(app: &mut App, host: &mut dyn Host, name: &str, _args: &str) -> Option<String> {
    match name {
        "state" => Some(state_json(app)),
        "dense-batch" => Some(json_str(&ihn_core::codec::b64_encode(&snapshot::encode_batch(&fixture_batch(800)).0, false))),
        "fixture" | "dense-fixture" => {
            let doc = fixture_with_lines(if name == "dense-fixture" { 800 } else { 0 });
            Some(json_str(&ihn_core::codec::b64_encode(&snapshot::encode(&doc).0, false)))
        }
        "stroke" => {
            let page = get(app)?.doc.order().first().copied()?;
            let done = edit(app, host, |tx| _ = tx.add_stroke(page, pen(&[10.0, 10.0, 60.0, 80.0, 120.0, 40.0]))).is_some();
            Some(done.to_string())
        }
        "compact" => {
            compact(app, host, true);
            Some("true".into())
        }
        _ => None,
    }
}

fn pen(xy: &[f64]) -> Body { Body::Stroke { tool: ihn_core::op::Tool::Pen, color: ihn_core::op::Color::Hex(0x1a1a1a), width: 2.0, xy: xy.to_vec(), p: None } }

/// SHA-256 of the 1×1 PNG that the e2e specs attach as the photo of the fixture.
pub const FIXTURE_ASSET: Hash = [
    0xc4, 0x14, 0xcd, 0x0e, 0x20, 0x4d, 0xe9, 0x74, 0xf7, 0x37, 0x53, 0xc7, 0xe2, 0x8d, 0x76, 0x38,
    0xe7, 0xb3, 0x69, 0x1b, 0xb8, 0xb1, 0xa2, 0xba, 0xb6, 0xb2, 0x5b, 0xb7, 0xfe, 0xd7, 0xce, 0x77,
];

/// The deterministic document of `doc.session.fixture`.
pub fn fixture() -> Doc { fixture_with_lines(0) }

fn fixture_with_lines(lines: usize) -> Doc {
    let mut doc = Doc::default();
    doc.apply(&fixture_batch(lines));
    doc
}

fn fixture_batch(lines: usize) -> Batch {
    use ihn_core::op::{ImageRect, Template};
    let doc = Doc::default();
    let mut author = Author::new(IdGen::new(ActorId::tab(0x0f1e_2d3c_4b5a_6900, 0), 0), 0);
    let mut tx = Tx::new(&doc, &mut author, 1_793_354_400_000);
    let first = tx.page_new(None, Template::Default, (794, 1123), Background::Template);
    let second = tx.page_new(Some(first), Template::Agenda, (794, 1123), Background::Template);
    tx.page_new(Some(second), Template::Default, (794, 1123), Background::Custom { asset: FIXTURE_ASSET });
    for i in 0..lines {
        let y = 30.0 + i as f64;
        for page in [first, second] {
            tx.add_stroke(page, pen(&[30.0, y, 80.0, y + 3.0, 130.0, y]));
        }
    }
    tx.add_stroke(first, pen(&[100.0, 100.0, 150.0, 180.0, 220.0, 140.0, 300.0, 260.0]));
    tx.add_stroke(second, Body::Stroke { tool: ihn_core::op::Tool::Highlighter, color: ihn_core::op::Color::Hex(0xffe600), width: 16.0, xy: vec![80.0, 300.0, 400.0, 300.0], p: None });
    tx.add_image(first, FIXTURE_ASSET, ImageRect { cx: 400.0, cy: 600.0, w: 200.0, h: 120.0, rotation: 0.0 });
    tx.set_name("Fixture");
    tx.commit()
}

fn state_json(app: &App) -> String {
    let Some(s) = get(app) else { return "{\"docId\":\"\"}".into() };
    let snap = snapshot::encode(&s.doc).0;
    let mut vv = ihn_core::codec::Writer::default();
    s.doc.vv.encode(&mut vv);
    let missing = s.referenced_assets().iter().filter(|h| s.asset_blob(h).is_none()).count();
    format!(
        "{{\"docId\":{},\"account\":{},\"pages\":{},\"items\":{},\"live\":{},\"name\":{},\"vv\":{},\"snapshot\":\"{:032x}\",\"snapshotBytes\":{},\"canEdit\":{},\"writable\":{},\"persistent\":{},\"netHolder\":{},\"journal\":{},\"uncommitted\":{},\"failed\":{},\"assets\":{},\"missing\":{},\"imagesMissing\":{}}}",
        json_str(&s.doc_id), json_str(&s.account), s.doc.order().len(), s.doc.items.len(), s.doc.items.values().filter(|i| i.is_live()).count(), json_str(&s.doc.name.v),
        json_str(&ihn_core::codec::b64_encode(&vv.buf, false)), ihn_core::id::fnv1a128(&snap), snap.len(), s.can_edit, s.writable(), s.persistent, s.net_holder, s.journal.e.len(), s.unstored.len(), s.failed, s.assets.len(), missing, s.attached_images().iter().filter(|h| s.asset_blob(h).is_none()).count()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::abi::{kind, OutBuf};
    use crate::doc::save_state::{self, Phase};
    use crate::host::{Ask, FakeHost, IntlOp, LsOp, Metric, Rect};
    use crate::store::fake::{boot, MemDb};
    use crate::store::status;
    use ihn_core::codec::Writer;
    use ihn_core::op::Template;

    const ACCOUNT: &str = "ana@example.test";
    const DOC: &str = "drive-file-1";
    const NOTIFY: u32 = tag(Mod::DocOpen, 0x77);
    const A4: (u32, u32) = (794, 1123);

    /// A host whose `performance.now()` advances by `step` at every reading (the remote-apply budget needs time
    /// to pass while Rust runs).
    struct Ticking<'a> {
        inner: &'a mut FakeHost,
        step: f64,
        clock: std::cell::Cell<f64>,
    }
    impl Host for Ticking<'_> {
        fn out(&mut self) -> &mut OutBuf { &mut self.inner.out }
        fn flush(&mut self) {}
        fn rect(&mut self, h: crate::abi::Node) -> Rect { self.inner.rect(h) }
        fn metric(&mut self, h: crate::abi::Node, m: Metric) -> f64 { self.inner.metric(h, m) }
        fn now(&self) -> f64 {
            self.clock.set(self.clock.get() + self.step);
            self.clock.get()
        }
        fn time(&self) -> f64 { self.inner.time }
        fn random(&mut self, buf: &mut [u8]) { self.inner.random(buf) }
        fn ls(&mut self, op: LsOp, key: &str, val: Option<&str>) -> Option<String> { self.inner.ls(op, key, val) }
        fn intl(&mut self, op: IntlOp, input: &str) -> String { self.inner.intl(op, input) }
        fn log(&mut self, level: u32, msg: &str) { self.inner.log(level, msg) }
        fn ask(&mut self, q: Ask, input: &str) -> String { self.inner.ask(q, input) }
    }

    fn open(app: &mut App, host: &mut FakeHost, db: &mut MemDb) {
        load(app, host, ACCOUNT, DOC, NOTIFY);
        db.pump(app, host);
        assert!(get(app).is_some(), "the session is loaded");
    }
    fn stroke(app: &mut App, host: &mut dyn Host, x: f64) -> Edit {
        let page = get(app).unwrap().doc.order()[0];
        edit(app, host, |tx| _ = tx.add_stroke(page, pen(&[x, 10.0, x + 40.0, 80.0]))).expect("a writable session")
    }
    fn first_page(app: &mut App, host: &mut FakeHost) {
        edit(app, host, |tx| _ = tx.page_new(None, Template::Default, A4, Background::Template)).expect("a writable session");
    }
    fn snap(app: &App) -> Vec<u8> { snapshot::encode(&get(app).unwrap().doc).0 }
    fn work(app: &mut App, host: &mut FakeHost) {
        host.advance(5000.0);
        let mut w = Writer::default();
        w.u32(0xff00_0000);
        app.event(host, kind::TIMER, &w.buf);
    }
    /// `n` batches of another device: a page, then strokes on it.
    fn remote(n: usize) -> Vec<EncodedBatch> { batches_of(ActorId::tab(0x0bad_cafe_0000_0200, 3), n, 1_793_354_400_000) }
    fn batches_of(actor: ActorId, n: usize, clock: u64) -> Vec<EncodedBatch> {
        let mut doc = Doc::default();
        let mut author = Author::new(IdGen::new(actor, 0), 0);
        let mut out = Vec::new();
        let mut page = Id::NONE;
        for i in 0..n {
            let mut tx = Tx::new(&doc, &mut author, clock + i as u64);
            if i == 0 {
                page = tx.page_new(None, Template::Default, A4, Background::Template);
            } else {
                for k in 0..40 {
                    tx.add_stroke(page, pen(&[i as f64, k as f64, 50.0, 60.0, 70.0, 80.0]));
                }
            }
            let b = tx.commit();
            doc.apply(&b);
            out.push(snapshot::encode_batch(&b));
        }
        out
    }

    #[test]
    fn journal_range_preserves_actor_order_and_checks_gaps_past_the_budget() {
        let (mut app, mut host, mut db) = boot();
        open(&mut app, &mut host, &mut db);
        let s = get_mut(&mut app).unwrap();
        let (a, b) = (ActorId(11), ActorId(22));
        let mut have = VersionVector::default();
        for (actor, seq, byte) in [(b, 3, 5), (a, 1, 1), (b, 2, 4), (a, 7, 2), (b, 1, 3)] {
            s.journal.put(actor.0, seq, 0, vec![byte; 2]);
            s.doc.vv.add(actor, seq);
        }
        // An extra of actor A sorts before B's contiguous range. The
        // receiver already has B:2 and should not receive it again.
        have.raise(a, 1);
        have.add(b, 2);
        let read = |r: &dyn Replica, have: &VersionVector, budget| {
            r.batches_since(have, budget).map(|v| v.into_iter().map(|b| b.0[0]).collect::<Vec<_>>())
        };
        with_replica(&mut app, &mut host, |r| {
            assert_eq!(read(r, &have, 1), Ok(vec![2]));
            assert_eq!(read(r, &have, 4), Ok(vec![2, 3]));
            assert_eq!(read(r, &have, 99), Ok(vec![2, 3, 5]));
            let mut ahead = r.version_vector().clone();
            ahead.raise(b, u32::MAX);
            assert_eq!(read(r, &ahead, 1), Ok(vec![]));
        }).unwrap();
        get_mut(&mut app).unwrap().doc.vv.add(b, 4);
        assert_eq!(with_replica(&mut app, &mut host, |r| read(r, &have, 1)), Some(Err(Compacted)));
    }

    #[test]
    fn a_local_batch_is_journalled_before_the_sync_engine_sees_it() {
        let (mut app, mut host, mut db) = boot();
        open(&mut app, &mut host, &mut db);
        let s = get(&app).unwrap();
        assert!(s.persistent && s.writable() && s.net_holder && s.doc.order().is_empty());
        host.out.w.buf.clear();
        first_page(&mut app, &mut host);
        // Applied at once (the tool renders in the same frame), not yet durable, not yet for the network.
        assert_eq!(get(&app).unwrap().doc.order().len(), 1);
        assert!(local(&app).pending && drain_local(&mut app).is_empty());
        // Peers and tabs neither see nor get it before the commit (SYNC §6 invariant 1).
        assert_eq!(with_replica(&mut app, &mut host, |r| r.snapshot().is_none()), Some(true));
        let none = VersionVector::default();
        assert_eq!(with_replica(&mut app, &mut host, |r| (r.version_vector().is_empty(), r.batches_since(&none, 1 << 20).map(|b| b.len()))), Some((true, Ok(0))));
        assert_eq!(save_state::phase(&app), Phase::Saving);
        assert_eq!(db.dbs.get(store::DB_NAME).map_or(0, |stores| stores[2].len()), 0, "nothing in `ops` before the transaction ran");
        db.pump(&mut app, &mut host);
        let stores = &db.dbs[store::DB_NAME];
        assert_eq!((stores[0].len(), stores[2].len()), (1, 1), "the record and the batch, one transaction");
        let record = DocRecord::from_value(&stores[0][0].1);
        let actor = get(&app).unwrap().author.as_ref().unwrap().actor.0;
        assert_eq!((record.account.as_str(), record.seq.get(actor)), (ACCOUNT, Some(&1)));
        assert!(record.flags.export_pending && get(&app).unwrap().record.flags.export_pending);
        let out = drain_local(&mut app);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].header().map(|h| (h.0 .0, h.1)), Some((actor, 1)));
        assert!(!local(&app).pending && local(&app).saved_at > 0.0);
        assert_eq!(with_replica(&mut app, &mut host, |r| r.batches_since(&none, 1 << 20).map(|b| b.len())), Some(Ok(1)));
        assert_eq!(with_replica(&mut app, &mut host, |r| {
            r.snapshot().and_then(|doc| doc.version_vector()).as_ref() == Some(r.version_vector())
        }), Some(true));
        // Not sealed in the relay yet: "waiting to upload", never "saved".
        assert_eq!(save_state::phase(&app), Phase::Paused);
        // Several edits keep their order in the outbox.
        stroke(&mut app, &mut host, 1.0);
        stroke(&mut app, &mut host, 2.0);
        db.pump(&mut app, &mut host);
        assert_eq!(drain_local(&mut app).iter().map(|b| b.header().unwrap().1).collect::<Vec<_>>(), [2, 3]);
    }

    #[test]
    fn local_stroke_moves_into_the_document_and_survives_upload_and_reload() {
        use ihn_core::op::{Color, Tool};
        let (mut app, mut host, mut db) = boot();
        open(&mut app, &mut host, &mut db);
        first_page(&mut app, &mut host);
        db.pump(&mut app, &mut host);
        let mut replica = get(&app).unwrap().doc.clone();
        let _ = drain_local(&mut app);
        let page = replica.order()[0];
        let xy = vec![120.0, 330.0, 125.0, 335.0, 130.0, 330.0];
        let pressure = vec![0.25, 0.875, 0.5];
        let buffers = (xy.as_ptr(), pressure.as_ptr());
        let body = Body::Stroke { tool: Tool::Pen, color: Color::Hex(0x235678), width: 2.6, xy, p: Some(pressure) };
        let mut id = Id::NONE;
        let change = edit(&mut app, &mut host, |tx| id = tx.add_stroke(page, body)).unwrap();
        assert_eq!(change.inverse, [Op::ItemDel { item: id, deleted: true }]);
        let item = get(&app).unwrap().doc.live(id).unwrap();
        let Body::Stroke { xy, p: Some(p), .. } = &item.body.v else { panic!("missing stroke") };
        assert_eq!((xy.as_ptr(), p.as_ptr()), buffers);
        let expected = snap(&app);
        assert!(drain_local(&mut app).is_empty());
        db.pump(&mut app, &mut host);
        let out = drain_local(&mut app);
        assert_eq!(out.len(), 1);
        assert!(replica.apply(&out[0].decode().unwrap()).applied);
        assert_eq!(snapshot::encode(&replica).0, expected);
        close(&mut app, &mut host);
        db.pump(&mut app, &mut host);
        open(&mut app, &mut host, &mut db);
        assert_eq!(snap(&app), expected);
    }

    #[test]
    fn late_local_saves_cannot_publish_ink_to_the_next_session() {
        let (mut app, mut host, mut db) = boot();
        open(&mut app, &mut host, &mut db);
        first_page(&mut app, &mut host);
        db.pump(&mut app, &mut host);
        drain_local(&mut app);
        stroke(&mut app, &mut host, 42.);
        let expected = snap(&app);
        assert!(local(&app).pending);
        // A non-persistent document opens without waiting on IndexedDB.
        load(&mut app, &mut host, "", "another", NOTIFY);
        event(&mut app, &mut host, &Event::Timer(T_LATER));
        assert_eq!(doc_id(&app), "another");
        db.pump(&mut app, &mut host);
        assert!(drain_local(&mut app).is_empty(), "old ink reached a different outbox");
        let s = get(&app).unwrap();
        assert_eq!(s.saved_at, 0., "the new document has never been saved");
        assert!(!s.failed);
        open(&mut app, &mut host, &mut db);
        assert_eq!(snap(&app), expected, "the original write must still commit");
    }

    #[test]
    fn late_checkpoint_cannot_mark_the_next_document_saved_or_retry_it() {
        for abort in [false, true] {
            let (mut app, mut host, mut db) = boot();
            open(&mut app, &mut host, &mut db);
            first_page(&mut app, &mut host);
            db.pump(&mut app, &mut host);
            compact(&mut app, &mut host, true);
            assert_ne!(get(&app).unwrap().compact_req, 0);
            if abort { db.fail_writes.push_back(status::ERROR); }
            load(&mut app, &mut host, "", "another", NOTIFY);
            event(&mut app, &mut host, &Event::Timer(T_LATER));
            db.pump(&mut app, &mut host);
            let s = get(&app).unwrap();
            assert_eq!(s.doc_id, "another");
            assert_eq!(s.saved_at, 0.);
            assert!(!s.full_compact);
        }
    }

    #[test]
    fn a_failed_append_from_a_closed_session_cannot_fail_the_new_one() {
        let (mut app, mut host, mut db) = boot();
        open(&mut app, &mut host, &mut db);
        first_page(&mut app, &mut host);
        db.pump(&mut app, &mut host);
        db.fail_writes.push_back(status::ERROR);
        stroke(&mut app, &mut host, 42.);
        load(&mut app, &mut host, "", "another", NOTIFY);
        event(&mut app, &mut host, &Event::Timer(T_LATER));
        db.pump(&mut app, &mut host);
        assert_eq!(doc_id(&app), "another");
        assert_eq!(local(&app), Local::default());
        assert!(drain_local(&mut app).is_empty());
    }

    #[test]
    fn delayed_journal_flush_releases_each_local_stroke_once_in_order() {
        let (mut app, mut host, mut db) = boot();
        open(&mut app, &mut host, &mut db);
        first_page(&mut app, &mut host);
        db.pump(&mut app, &mut host);
        drain_local(&mut app);
        // Accumulate edits without delivering any IndexedDB callbacks.
        for i in 1..=256 { stroke(&mut app, &mut host, i as f64); }
        let expected = snap(&app);
        assert!(local(&app).pending);
        assert!(drain_local(&mut app).is_empty());
        db.pump(&mut app, &mut host);
        let out = drain_local(&mut app);
        assert!(!local(&app).pending);
        assert_eq!(out.len(), 256);
        for (i, batch) in out.iter().enumerate() {
            assert_eq!(batch.header().unwrap().1, 2 + i as u32);
        }
        close(&mut app, &mut host);
        db.pump(&mut app, &mut host);
        open(&mut app, &mut host, &mut db);
        assert_eq!(snap(&app), expected);
    }

    #[test]
    fn old_import_batches_go_straight_into_chunks() {
        let (mut app, mut host, mut db) = boot();
        open(&mut app, &mut host, &mut db);
        let wall = host.time() as u64;
        // A revision older than the journal's age limit: applied, neither journalled nor appended to `ops`.
        let old = batches_of(ActorId::import("rev-1"), 3, wall - JOURNAL_MAX_AGE_MS - 60_000);
        receive_owned(&mut app, &mut host, old);
        let s = get(&app).unwrap();
        assert_eq!((s.doc.order().len(), s.doc.items.len(), s.journal.e.len(), s.folded.len()), (1, 80, 0, 0));
        db.pump(&mut app, &mut host);
        assert_eq!(db.dbs[store::DB_NAME][2].len(), 0, "nothing appended to `ops`");
        compact(&mut app, &mut host, true);
        db.pump(&mut app, &mut host);
        let before = snap(&app);
        close(&mut app, &mut host);
        db.pump(&mut app, &mut host);
        open(&mut app, &mut host, &mut db);
        assert_eq!(snap(&app), before, "the chunks alone hold the import");
        // A recent revision takes the journal path (it stays for peers until covered or 24 h old).
        let recent = batches_of(ActorId::import("rev-2"), 2, wall - 1000);
        receive_owned(&mut app, &mut host, recent);
        db.pump(&mut app, &mut host);
        assert_eq!((get(&app).unwrap().journal.e.len(), db.dbs[store::DB_NAME][2].len()), (2, 2));
    }

    #[test]
    fn idle_checkpoint_yields_for_ink_and_restarts_after_a_remote_rewrite() {
        let (mut app, mut host, mut db) = boot();
        open(&mut app, &mut host, &mut db);
        let incoming = remote(32);
        with_replica(&mut app, &mut host, |r| r.receive(&incoming, PeerRef::Tab));
        db.pump(&mut app, &mut host);
        work(&mut app, &mut host);
        assert!(get(&app).unwrap().preparing.is_some());
        assert_eq!(get(&app).unwrap().compact_req, 0);
        // No page has been written, the complete journal is still durable.
        db.pump(&mut app, &mut host);
        assert_eq!(db.dbs[store::DB_NAME][2].len(), 32);
        app.sched.set_busy(Mod::EditorInput, true);
        for _ in 0..10 { work(&mut app, &mut host); }
        assert!(get(&app).unwrap().preparing.is_some());
        assert_eq!(get(&app).unwrap().compact_req, 0);
        app.sched.set_busy(Mod::EditorInput, false);
        stroke(&mut app, &mut host, 33.0);
        db.pump(&mut app, &mut host);
        work(&mut app, &mut host);
        let doc = &get(&app).unwrap().doc;
        let id = doc.chunk_items(doc.order()[0])[0];
        let mut peer = Author::new(IdGen::new(ActorId::tab(0x0bad_cafe_0000_0500, 7), 0), 0);
        let mut tx = Tx::new(doc, &mut peer, 1_793_359_400_000);
        tx.erase(&[id]); // rewrites the very first record without changing the chunk's item count
        let erased = snapshot::encode_batch(&tx.commit());
        with_replica(&mut app, &mut host, |r| r.receive(&[erased], PeerRef::Peer(9)));
        db.pump(&mut app, &mut host);
        assert!(get(&app).unwrap().doc.live(id).is_none());
        let before = snap(&app);
        let vv = get(&app).unwrap().doc.vv.clone();
        with_replica(&mut app, &mut host, |r| r.retain(&vv));
        for _ in 0..32 {
            work(&mut app, &mut host);
            db.pump(&mut app, &mut host);
            if get(&app).unwrap().preparing.is_none() { break; }
        }
        let s = get(&app).unwrap();
        assert!(s.preparing.is_none() && s.checkpoint.is_some());
        let mut out = Writer::default();
        s.write_snapshot(&mut out);
        assert!(out.buf == before, "the PDF must use the final page bytes");
        assert!(db.dbs[store::DB_NAME][2].is_empty(), "reopen from chunks alone");
        close(&mut app, &mut host);
        db.pump(&mut app, &mut host);
        open(&mut app, &mut host, &mut db);
        assert!(snap(&app) == before);
    }

    #[test]
    fn new_pen_strokes_use_one_checkpoint_turn_but_erasure_rebuilds() {
        let (mut app, mut host, mut db) = boot();
        open(&mut app, &mut host, &mut db);
        with_replica(&mut app, &mut host, |r| r.receive(&remote(32), PeerRef::Tab));
        db.pump(&mut app, &mut host);
        for _ in 0..32 {
            work(&mut app, &mut host);
            db.pump(&mut app, &mut host);
            if get(&app).unwrap().checkpoint.is_some() { break; }
        }
        for i in 0..3 {
            stroke(&mut app, &mut host, 100.0 + i as f64);
            stroke(&mut app, &mut host, 200.0 + i as f64);
            db.pump(&mut app, &mut host);
            work(&mut app, &mut host);
            assert_ne!(get(&app).unwrap().compact_req, 0);
            let s = get(&app).unwrap();
            assert!(s.preparing.is_none());
            let mut out = Writer::default();
            s.write_snapshot(&mut out);
            assert!(out.buf == snap(&app));
            db.pump(&mut app, &mut host);
        }
        let doc = &get(&app).unwrap().doc;
        let id = doc.page_items(doc.order()[0])[0];
        edit(&mut app, &mut host, |tx| tx.erase(&[id])).unwrap();
        stroke(&mut app, &mut host, 777.0);
        db.pump(&mut app, &mut host);
        work(&mut app, &mut host);
        assert!(get(&app).unwrap().preparing.is_some());
        let before = snap(&app);
        for _ in 0..32 {
            work(&mut app, &mut host);
            db.pump(&mut app, &mut host);
            if get(&app).unwrap().preparing.is_none() { break; }
        }
        close(&mut app, &mut host);
        db.pump(&mut app, &mut host);
        open(&mut app, &mut host, &mut db);
        assert!(snap(&app) == before);
    }

    #[test]
    fn exit_during_a_sliced_checkpoint_writes_the_latest_ink_immediately() {
        let (mut app, mut host, mut db) = boot();
        open(&mut app, &mut host, &mut db);
        with_replica(&mut app, &mut host, |r| r.receive(&remote(32), PeerRef::Tab));
        db.pump(&mut app, &mut host);
        work(&mut app, &mut host);
        assert!(get(&app).unwrap().preparing.is_some());
        stroke(&mut app, &mut host, 77.0);
        let expected = snap(&app);
        compact(&mut app, &mut host, false);
        assert_ne!(get(&app).unwrap().compact_req, 0);
        let s = get(&app).unwrap();
        assert!(s.preparing.is_none());
        let mut out = Writer::default();
        s.write_snapshot(&mut out);
        assert!(out.buf == expected);
        db.pump(&mut app, &mut host);
        close(&mut app, &mut host);
        db.pump(&mut app, &mut host);
        open(&mut app, &mut host, &mut db);
        assert!(snap(&app) == expected);
    }

    /// B17: a relaxed transaction can be lost when the power fails. The checkpoint after a pause reaches the disk, and
    /// with it the appends before it (one log); a single stroke does not wait for the disk.
    #[test]
    fn a_checkpoint_is_flushed_to_the_disk_and_a_stroke_does_not_wait_for_it() {
        let (mut app, mut host, mut db) = boot();
        open(&mut app, &mut host, &mut db);
        first_page(&mut app, &mut host);
        db.pump_io(&mut app, &mut host);
        let before = db.strict_transactions;
        stroke(&mut app, &mut host, 1.0);
        db.pump_io(&mut app, &mut host);
        assert_eq!(db.strict_transactions, before);
        compact(&mut app, &mut host, false);
        db.pump(&mut app, &mut host);
        assert_eq!(db.strict_transactions, before + 1);
    }

    #[test]
    fn a_peer_edit_invalidates_the_pdf_checkpoint_before_compaction() {
        let (mut app, mut host, mut db) = boot();
        open(&mut app, &mut host, &mut db);
        first_page(&mut app, &mut host);
        stroke(&mut app, &mut host, 1.0);
        db.pump(&mut app, &mut host);
        compact(&mut app, &mut host, false);
        db.pump(&mut app, &mut host);
        assert!(get(&app).unwrap().checkpoint.is_some());
        let mut author = Author::new(IdGen::new(ActorId::tab(0x0bad_cafe_0000_0200, 3), 0), 0);
        let doc = &get(&app).unwrap().doc;
        let mut tx = Tx::new(doc, &mut author, host.time() as u64);
        tx.add_stroke(doc.order()[0], pen(&[22.0, 18.0, 36.0, 10.0]));
        let added = snapshot::encode_batch(&tx.commit());
        with_replica(&mut app, &mut host, |r| r.receive(&[added], PeerRef::Peer(9)));
        let mut w = Writer::default();
        get(&app).unwrap().write_snapshot(&mut w);
        assert_eq!(snapshot::decode(&w.buf).unwrap().items.len(), 2);
        assert_eq!(w.buf, snap(&app));
    }

    #[test]
    fn pdf_checkpoint_cannot_hide_new_ink_or_a_move_to_another_page() {
        let (mut app, mut host, mut db) = boot();
        open(&mut app, &mut host, &mut db);
        let compare = |app: &App| {
            let mut out = Writer::default();
            out.u32(81);
            get(app).unwrap().write_snapshot(&mut out);
            assert_eq!(out.buf[4..], snap(app));
        };
        first_page(&mut app, &mut host);
        stroke(&mut app, &mut host, 1.0);
        db.pump(&mut app, &mut host);
        compact(&mut app, &mut host, false);
        assert!(get(&app).unwrap().checkpoint.is_some());
        db.pump(&mut app, &mut host);
        compare(&app);
        stroke(&mut app, &mut host, 3.0);
        compare(&app); // ink has changed while its append is in flight
        db.pump(&mut app, &mut host);
        compact(&mut app, &mut host, false);
        db.pump(&mut app, &mut host);
        compare(&app);
        let doc = &get(&app).unwrap().doc;
        let page = doc.order()[0];
        let ids = doc.page_items(page);
        edit(&mut app, &mut host, |tx| {
            let next = tx.page_new(Some(page), Template::Default, A4, Background::Template);
            tx.move_to_page(&ids, next, 10.0);
        }).unwrap();
        compare(&app);
        db.pump(&mut app, &mut host);
        compact(&mut app, &mut host, false);
        db.pump(&mut app, &mut host);
        assert!(get(&app).unwrap().checkpoint.is_none());
        compare(&app);
    }

    /// Chromium dropped the whole database (a kill during a write): what was only on this device comes back from the
    /// copies in `localStorage`, once, and waits to be uploaded.
    #[test]
    fn unsent_edits_survive_the_loss_of_the_database() {
        for created in [true, false] {
            let (mut app, mut host, mut db) = boot();
            open(&mut app, &mut host, &mut db);
            first_page(&mut app, &mut host);
            get_mut(&mut app).unwrap().record.name = "Notes.pdf".into();
            stroke(&mut app, &mut host, 1.0);
            db.pump(&mut app, &mut host);
            assert!(super::super::unsent::docs(&mut host, ACCOUNT).is_empty());
            get_mut(&mut app).unwrap().record.flags.created = created;
            event(&mut app, &mut host, &Event::Timer(T_UNSENT));
            assert!(super::super::unsent::docs(&mut host, ACCOUNT).is_empty(), "nothing is copied at the first look");
            event(&mut app, &mut host, &Event::Timer(T_UNSENT));
            assert_eq!(super::super::unsent::docs(&mut host, ACCOUNT), [DOC]);
            let before = snap(&app);
            let actor = get(&app).unwrap().author.as_ref().unwrap().actor.0;

            let local = host.local.clone();
            let (mut app, mut host, mut db) = boot();
            host.local = local;
            let (req, docs) = (app.req(Mod::Home), super::super::unsent::docs(&mut host, ACCOUNT));
            assert_eq!(ask_unsent(&mut app, &mut host, ACCOUNT, req), docs);
            open(&mut app, &mut host, &mut db);
            let s = get(&app).unwrap();
            assert_eq!(snapshot::encode(&s.doc).0, before);
            assert_eq!((s.record.flags.created, s.record.flags.relay_pending, s.record.flags.export_pending, &s.record.name[..]), (created, true, true, "Notes.pdf"));
            assert_eq!(s.journal.e.len(), 2);

            // What another tab wrote between this one's read and write is not lost for good.
            let index = host.local.remove("ihn-unsent").unwrap();
            event(&mut app, &mut host, &Event::Timer(T_UNSENT));
            event(&mut app, &mut host, &Event::Timer(T_UNSENT));
            assert_eq!(host.local["ihn-unsent"], index);

            // Drive has them now: the copies go, and nothing comes back.
            let mut vv = Writer::default();
            get(&app).unwrap().doc.vv.encode(&mut vv);
            persist(&mut app, &mut host, Record::KnownExport { head: "rev".into(), vv: vv.buf });
            assert_ne!(get(&app).unwrap().author.as_ref().unwrap().actor.0, 0);
            close(&mut app, &mut host);
            assert!(super::super::unsent::docs(&mut host, ACCOUNT).is_empty());
            assert!(!host.local.keys().any(|k| k.starts_with("ihn-unsent") && k.contains(&hex16(actor))));
        }
    }

    /// A browser that is killed again and again within seconds: every start copies at once what the one before it stored.
    #[test]
    fn what_an_earlier_session_left_is_copied_at_the_first_look() {
        let (mut app, mut host, mut db) = boot();
        open(&mut app, &mut host, &mut db);
        first_page(&mut app, &mut host);
        stroke(&mut app, &mut host, 1.0);
        db.pump(&mut app, &mut host);
        super::super::unsent::forget(&mut host, ACCOUNT, DOC); // killed before the second copies
        let before = snap(&app);
        let local = host.local.clone();
        let (mut app, mut host, _) = boot();
        host.local = local;
        open(&mut app, &mut host, &mut db);
        assert!(super::super::unsent::docs(&mut host, ACCOUNT).is_empty());
        event(&mut app, &mut host, &Event::Timer(T_UNSENT));
        assert_eq!(super::super::unsent::docs(&mut host, ACCOUNT), [DOC]);
        // And with the database gone too, it is all there.
        let local = host.local.clone();
        let (mut app, mut host, mut db) = boot();
        host.local = local;
        open(&mut app, &mut host, &mut db);
        assert_eq!(snap(&app), before);
    }

    /// The second copies never take the room of the other keys, are made in slices, and not while the pen is down.
    #[test]
    fn copies_of_unsent_edits_leave_room_for_the_other_keys() {
        for quota in [90_000, 400_000, usize::MAX] {
            let (mut app, mut host, mut db) = boot();
            open(&mut app, &mut host, &mut db);
            first_page(&mut app, &mut host);
            let page = get(&app).unwrap().doc.order()[0];
            let long: Vec<f64> = (0..4_000).map(|i| ((i * 7919) % 5003) as f64 / 7.0).collect();
            for _ in 0..40 {
                edit(&mut app, &mut host, |tx| _ = tx.add_stroke(page, pen(&long))).unwrap();
            }
            db.pump(&mut app, &mut host);
            host.local.insert("theme".into(), "dark".into());
            host.local_quota = quota;
            let size = |host: &FakeHost| host.local.iter().map(|(k, v)| k.len() + v.len()).sum::<usize>();
            event(&mut app, &mut host, &Event::Timer(T_UNSENT));
            app.st.editor_viewport.pen_writing = true;
            event(&mut app, &mut host, &Event::Timer(T_UNSENT));
            assert_eq!(size(&host), "themedark".len());
            app.st.editor_viewport.pen_writing = false;
            let mut before = size(&host);
            for _ in 0..60 {
                event(&mut app, &mut host, &Event::Timer(T_UNSENT));
                let now = size(&host);
                assert!(now < before + 100_000, "{} at once", now - before);
                before = now;
            }
            assert_eq!(host.local["theme"], "dark");
            assert!(host.ls(LsOp::Set, "session", Some("a token")).is_some());
            assert!(host.local.keys().all(|k| k != "ihn-unsent-room"));
            assert_eq!(super::super::unsent::docs(&mut host, ACCOUNT).is_empty(), quota == 90_000);
            if quota == usize::MAX {
                assert_eq!(host.local.keys().filter(|k| k.starts_with("ihn-unsent:")).count(), 41);
            }
        }
    }

    /// Tabs of one browser send each other batches, not images: those are in the store they share.
    #[test]
    fn an_image_of_another_tab_is_taken_from_the_store() {
        let (mut app, mut host, mut db) = boot();
        open(&mut app, &mut host, &mut db);
        first_page(&mut app, &mut host);
        let page = get(&app).unwrap().doc.order()[0];
        db.pump(&mut app, &mut host);
        let hash = [9u8; 32];
        let (body, actor) = (Body::Image { asset: hash, cx: 20.0, cy: 20.0, w: 30.0, h: 40.0, rotation: 0.0 }, ActorId::tab(0x77 << 12, 1));
        let op = Op::ItemPut { item: Id::new(actor, 1), page, z: ihn_core::op::Z::TOP, body };
        let batch = snapshot::encode_batch(&Batch { actor, seq: 1, clock: host.time() as u64, ops: vec![op], stamps: None });
        with_replica(&mut app, &mut host, |r| r.receive(&[batch], PeerRef::Tab));
        db.pump(&mut app, &mut host);
        assert_eq!(with_replica(&mut app, &mut host, |r| r.missing_assets()), Some(vec![hash]), "the other tab is still storing it");
        let mut t = StoreTx::new();
        t.asset_put(&hash, 77, "image/png", 3.0);
        store::tx(&mut app, &mut host, 0, t);
        db.pump(&mut app, &mut host);
        event(&mut app, &mut host, &Event::Timer(T_ASSETS));
        db.pump(&mut app, &mut host);
        assert_eq!(with_replica(&mut app, &mut host, |r| r.missing_assets()), Some(vec![]));
    }

    #[test]
    fn a_reload_restores_the_document_from_chunks_and_journal_and_resumes_the_writer() {
        let (mut app, mut host, mut db) = boot();
        open(&mut app, &mut host, &mut db);
        first_page(&mut app, &mut host);
        let first = stroke(&mut app, &mut host, 1.0);
        db.pump(&mut app, &mut host);
        compact(&mut app, &mut host, false);
        db.pump(&mut app, &mut host);
        assert!(db.dbs[store::DB_NAME][1].len() >= 2, "header chunk and one page chunk");
        assert_eq!(db.dbs[store::DB_NAME][2].len(), 2, "nothing covers the journal yet: entries stay");
        stroke(&mut app, &mut host, 2.0); // journal only
        db.pump(&mut app, &mut host);
        let (before, ids): (Vec<u8>, usize) = (snap(&app), get(&app).unwrap().doc.items.len());
        close(&mut app, &mut host);
        db.pump(&mut app, &mut host);
        assert!(get(&app).is_none());
        open(&mut app, &mut host, &mut db);
        assert_eq!(snap(&app), before, "chunks + journal replay give the same canonical bytes");
        let s = get(&app).unwrap();
        assert_eq!((s.author.as_ref().unwrap().seq, s.journal.e.len()), (3, 3));
        // The next batch continues seq, ids and the clock.
        let next = stroke(&mut app, &mut host, 3.0);
        assert_eq!(next.seq, 4);
        assert!(next.seq > first.seq && get(&app).unwrap().doc.items.len() == ids + 1, "a fresh id, not a reissued one");
        db.pump(&mut app, &mut host);
        // Retention: covered entries leave the journal at the next compaction.
        let vv = get(&app).unwrap().doc.vv.clone();
        with_replica(&mut app, &mut host, |r| r.retain(&vv));
        compact(&mut app, &mut host, false);
        db.pump(&mut app, &mut host);
        assert_eq!((db.dbs[store::DB_NAME][2].len(), get(&app).unwrap().journal.e.len()), (0, 0));
        let have = VersionVector::default();
        assert_eq!(with_replica(&mut app, &mut host, |r| r.batches_since(&have, 1 << 20)), Some(Err(Compacted)));
        assert_eq!(with_replica(&mut app, &mut host, |r| r.batches_since(&vv, 1 << 20)), Some(Ok(Vec::new())));
        // And the compacted state alone reloads.
        let before = snap(&app);
        close(&mut app, &mut host);
        open(&mut app, &mut host, &mut db);
        assert_eq!(snap(&app), before);
    }

    /// The append failed, but the batch had already gone to a peer. Its number belongs to it: the copy of the peer is
    /// taken, not refused as a duplicate.
    #[test]
    fn a_batch_that_a_peer_has_comes_back_after_its_append_failed() {
        let (mut app, mut host, mut db) = boot();
        open(&mut app, &mut host, &mut db);
        first_page(&mut app, &mut host);
        for x in 0..3 {
            stroke(&mut app, &mut host, x as f64);
        }
        db.pump(&mut app, &mut host);
        let sent = with_replica(&mut app, &mut host, |r| r.batches_since(&VersionVector::default(), 1 << 20)).unwrap().unwrap();
        close(&mut app, &mut host);
        super::super::unsent::forget(&mut host, ACCOUNT, DOC); // a kill comes before the second copies
        db.pump(&mut app, &mut host);
        db.dbs.get_mut(store::DB_NAME).unwrap()[2].remove(2);
        open(&mut app, &mut host, &mut db);
        assert_eq!(get(&app).unwrap().doc.items.len(), 2);
        with_replica(&mut app, &mut host, |r| r.receive(&sent, PeerRef::Peer(7))).unwrap();
        db.pump(&mut app, &mut host);
        assert_eq!(get(&app).unwrap().doc.items.len(), 3);
    }

    /// The disk is full for a while. What was written meanwhile is stored as soon as writes work again, all of it and
    /// in order; and if the tab dies before that, the next session does not issue the same numbers and ids again.
    #[test]
    fn strokes_written_while_the_disk_was_full_are_stored_later() {
        for dies in [false, true] {
            let (mut app, mut host, mut db) = boot();
            open(&mut app, &mut host, &mut db);
            first_page(&mut app, &mut host);
            db.pump(&mut app, &mut host);
            db.fail_writes.extend([status::QUOTA; 4]);
            for x in 0..3 {
                stroke(&mut app, &mut host, x as f64);
                db.pump(&mut app, &mut host);
            }
            assert!(store::degraded(&app) && local(&app).failed);
            let next = get(&app).unwrap().author.as_ref().unwrap().ids.clone();
            if !dies {
                // Another stroke, half a minute later.
                host.now += AGAIN_MS;
                stroke(&mut app, &mut host, 3.0);
                for _ in 0..4 {
                    db.pump(&mut app, &mut host);
                }
                assert!(!store::degraded(&app) && !local(&app).failed, "the error stays although everything is stored");
            }
            let whole = snap(&app);
            let sent = with_replica(&mut app, &mut host, |r| r.batches_since(&VersionVector::default(), 1 << 20)).unwrap().unwrap();
            close(&mut app, &mut host);
            super::super::unsent::forget(&mut host, ACCOUNT, DOC); // a kill comes before the second copies
            db.pump(&mut app, &mut host);
            // The next page.
            let local = std::mem::take(&mut host.local);
            let (mut app, mut host, fresh) = boot();
            host.local = local;
            (db.fail_writes, db.held) = (fresh.fail_writes, fresh.held);
            open(&mut app, &mut host, &mut db);
            let s = get(&app).unwrap();
            let author = s.author.as_ref().unwrap();
            if dies {
                assert_eq!((s.doc.items.len(), author.seq), (0, 0), "the numbers 2 to 4 may be with a peer");
                assert!(author.actor != next.actor && author.actor.inst() == next.actor.inst());
                stroke(&mut app, &mut host, 9.0);
                with_replica(&mut app, &mut host, |r| r.receive(&sent, PeerRef::Peer(7))).unwrap();
                db.pump(&mut app, &mut host);
                assert_eq!(get(&app).unwrap().doc.items.len(), 4, "the peer's copies are taken");
                // They are all here now: the tab is itself again.
                for _ in 0..2 {
                    close(&mut app, &mut host);
                    db.pump(&mut app, &mut host);
                    open(&mut app, &mut host, &mut db);
                }
                let s = get(&app).unwrap();
                let author = s.author.as_ref().unwrap();
                assert_eq!((s.doc.items.len(), author.actor, author.seq), (4, next.actor, 4));
                assert!(author.ids.clone().take().0 >= next.clone().take().0, "an item id is issued twice");
            } else {
                assert_eq!((s.doc.items.len(), author.seq), (4, 5));
                assert_eq!(snap(&app), whole);
            }
        }
    }

    /// A chunk that is damaged or gone, with a stroke that only the journal has: the rest of the document must come
    /// from Drive before anything is exported, and the journal must survive until then.
    #[test]
    fn a_damaged_or_missing_chunk_is_fetched_from_drive_before_any_export() {
        for damage in ["cut the page", "drop the page", "drop the header", "drop all", "cut the header"] {
            let (mut app, mut host, mut db) = boot();
            open(&mut app, &mut host, &mut db);
            first_page(&mut app, &mut host);
            for x in 0..5 {
                stroke(&mut app, &mut host, x as f64);
            }
            db.pump(&mut app, &mut host);
            // The document is in Drive as revision `h1` and folded into chunks.
            let (vv, drive) = (get(&app).unwrap().doc.vv.clone(), snapshot::encode(&get(&app).unwrap().doc));
            let bytes = |vv: &VersionVector| {
                let mut w = Writer::default();
                vv.encode(&mut w);
                w.buf
            };
            set_meta(&mut app, &mut host, "Notes.pdf", true, Value::Undef, Some(("h1".into(), bytes(&vv))));
            with_replica(&mut app, &mut host, |r| r.retain(&vv));
            db.pump(&mut app, &mut host);
            compact(&mut app, &mut host, true);
            db.pump(&mut app, &mut host);
            assert_eq!(db.dbs[store::DB_NAME][2].len(), 0, "the journal is folded");
            stroke(&mut app, &mut host, 90.0); // not uploaded
            db.pump(&mut app, &mut host);
            let whole = get(&app).unwrap().doc.clone();
            close(&mut app, &mut host);
            db.pump(&mut app, &mut host);

            let chunks = &mut db.dbs.get_mut(store::DB_NAME).unwrap()[1];
            assert_eq!(chunks.len(), 2, "header and page");
            let cut = Value::from(&[1u8, 2, 3][..]);
            match damage {
                "cut the header" => chunks[0].1 = cut,
                "cut the page" => chunks[1].1 = cut,
                "drop the header" => drop(chunks.remove(0)),
                "drop the page" => drop(chunks.remove(1)),
                _ => chunks.clear(),
            }
            for _ in 0..2 {
                open(&mut app, &mut host, &mut db);
                let s = get(&app).unwrap();
                assert!(!s.doc.vv.covers(&vv), "{damage}: claims to hold what it lost");
                assert!(s.record.exports.is_empty() && s.record.last_export.is_none(), "{damage}: Drive's revision counts as read");
                assert!(sync_status(&app).export_pending, "{damage}: looks saved");
                // Nothing is folded or trimmed in this state, also not by a forced save or a second start.
                compact(&mut app, &mut host, true);
                db.pump(&mut app, &mut host);
                assert_eq!(db.dbs[store::DB_NAME][2].len(), 1, "{damage}: the journal is gone");
                close(&mut app, &mut host);
                db.pump(&mut app, &mut host);
            }
            open(&mut app, &mut host, &mut db);
            // The download of the open.
            with_replica(&mut app, &mut host, |r| r.load_snapshot(&drive, PeerRef::Export));
            set_meta(&mut app, &mut host, "Notes.pdf", true, Value::Undef, Some(("h1".into(), bytes(&vv))));
            db.pump(&mut app, &mut host);
            for _ in 0..2 {
                let s = get(&app).unwrap();
                assert_eq!((s.doc.items.len(), &s.doc.vv), (6, &whole.vv), "{damage}");
                assert_eq!(snap(&app), snapshot::encode(&whole).0, "{damage}: the document is not complete");
                close(&mut app, &mut host);
                db.pump(&mut app, &mut host);
                open(&mut app, &mut host, &mut db);
            }
            assert!(get(&app).unwrap().lost.is_none(), "{damage}: the repaired copy is complete");
        }
    }

    #[test]
    fn two_accounts_on_one_device_never_share_or_lose_the_rows_of_a_file() {
        const OTHER: &str = "other@example.test";
        let open_as = |app: &mut App, host: &mut FakeHost, db: &mut MemDb, who: &str| {
            load(app, host, who, DOC, NOTIFY);
            db.pump(app, host);
        };
        let keys = |db: &MemDb, store: usize| db.dbs[store::DB_NAME][store].iter().map(|(k, _)| k.items().first().map_or_else(|| k.text(), Value::text)).collect::<std::collections::BTreeSet<_>>();
        let (mut app, mut host, mut db) = boot();
        open(&mut app, &mut host, &mut db);
        first_page(&mut app, &mut host);
        stroke(&mut app, &mut host, 1.0);
        db.pump(&mut app, &mut host);
        work(&mut app, &mut host); // chunks
        db.pump(&mut app, &mut host);
        stroke(&mut app, &mut host, 2.0); // and a batch that is only in the journal
        db.pump(&mut app, &mut host);
        let mine = snap(&app);
        // The other account finds nothing of it, can write, and what the first one has not sent waits.
        open_as(&mut app, &mut host, &mut db, OTHER);
        let s = get(&app).unwrap();
        assert!(s.persistent && s.writable() && s.doc.items.is_empty() && s.doc.order().is_empty() && s.record.seq.is_empty());
        assert!(keys(&db, 0).contains(&StoreTx::parked_key(DOC, ACCOUNT)));
        first_page(&mut app, &mut host);
        db.pump(&mut app, &mut host);
        let theirs = snap(&app);
        // Each account gets its own back, as often as they take turns.
        for _ in 0..2 {
            open_as(&mut app, &mut host, &mut db, ACCOUNT);
            assert_eq!((snap(&app), get(&app).unwrap().record.upload_pending()), (mine.clone(), true));
            for store in [0, 1, 2] {
                assert!(!keys(&db, store).contains(&StoreTx::parked_key(DOC, ACCOUNT)), "store {store}");
            }
            open_as(&mut app, &mut host, &mut db, OTHER);
            assert_eq!(snap(&app), theirs);
        }
        // The exchange cannot be stored: the first account's rows stay as they are and this session writes nothing.
        db.fail_writes.extend([status::QUOTA; 8]);
        load(&mut app, &mut host, ACCOUNT, DOC, NOTIFY);
        for _ in 0..6 {
            db.pump(&mut app, &mut host);
            host.advance(2_000.0);
            app.sched.clear(host.out(), 0);
        }
        db.fail_writes.clear();
        close(&mut app, &mut host);
        assert!(keys(&db, 0).contains(&StoreTx::parked_key(DOC, ACCOUNT)) && keys(&db, 0).contains(DOC));
        // A copy with nothing to send is in Drive: it goes.
        let vv = {
            let (mut app, mut host, mut db) = boot();
            open(&mut app, &mut host, &mut db);
            first_page(&mut app, &mut host);
            db.pump(&mut app, &mut host);
            let s = get_mut(&mut app).unwrap();
            let seq = s.record.seq.clone();
            s.record.relay.sealed = seq.clone();
            s.record.flags = crate::store::schema::Flags { created: true, ..Default::default() };
            let mut w = ihn_core::codec::Writer::default();
            s.doc.vv.encode(&mut w);
            s.record.exports = vec![("h".into(), w.buf)];
            assert!(!s.record.upload_pending());
            let mut t = StoreTx::new();
            t.doc_put(DOC, &s.record);
            store::tx(&mut app, &mut host, 0, t);
            db.pump(&mut app, &mut host);
            open_as(&mut app, &mut host, &mut db, OTHER);
            assert!(!keys(&db, 0).contains(&StoreTx::parked_key(DOC, ACCOUNT)) && get(&app).unwrap().doc.order().is_empty());
            keys(&db, 2).len()
        };
        assert_eq!(vv, 0);
    }

    #[test]
    fn degraded_storage_keeps_batches_in_memory_and_shows_the_error_until_they_are_sealed() {
        // The database cannot be opened at all.
        let (mut app, mut host, mut db) = boot();
        db.fail_open = Some(status::BLOCKED);
        open(&mut app, &mut host, &mut db);
        assert!(store::degraded(&app) && !get(&app).unwrap().persistent && get(&app).unwrap().writable());
        first_page(&mut app, &mut host);
        assert_eq!(drain_local(&mut app).len(), 1, "sent at once: the relay seal is the durability point");
        assert_eq!((local(&app).failed, save_state::phase(&app)), (true, Phase::Error));
        let have = VersionVector::default();
        assert_eq!(with_replica(&mut app, &mut host, |r| r.batches_since(&have, 1 << 20).map(|b| b.len())), Some(Ok(1)), "the in-memory journal serves peers");
        set_sync_status(&mut app, &mut host, Some(SyncStatus { unsealed_local: 1, online: true, ..SyncStatus::default() }));
        assert_eq!(save_state::phase(&app), Phase::Error);
        set_sync_status(&mut app, &mut host, Some(SyncStatus { online: true, ..SyncStatus::default() }));
        assert_eq!(save_state::phase(&app), Phase::Saved);

        // The database works, then a write keeps failing with the quota (the store retried three times).
        let (mut app, mut host, mut db) = boot();
        open(&mut app, &mut host, &mut db);
        first_page(&mut app, &mut host);
        db.pump(&mut app, &mut host);
        drain_local(&mut app);
        db.fail_writes.extend([status::QUOTA; 4]);
        stroke(&mut app, &mut host, 1.0);
        db.pump(&mut app, &mut host);
        assert!(store::degraded(&app));
        assert_eq!((drain_local(&mut app).len(), local(&app).failed, save_state::phase(&app)), (1, true, Phase::Error));
        // While degraded nothing is attempted: the next batch goes straight to the engine.
        let transactions = db.transactions;
        stroke(&mut app, &mut host, 2.0);
        assert_eq!((drain_local(&mut app).len(), db.transactions), (1, transactions));
        assert_eq!(get(&app).unwrap().journal.e.len(), 3);
    }

    #[test]
    fn large_remote_ink_waits_for_lift_and_is_applied_once() {
        let (mut app, mut host, mut db) = boot();
        open(&mut app, &mut host, &mut db);
        let batch = snapshot::encode_batch(&fixture_batch(800));
        assert!(batch.0.len() > 32768);
        app.sched.set_busy(Mod::EditorInput, true);
        let receive = |a: &mut App, h: &mut FakeHost| with_replica(a, h, |r| r.receive(std::slice::from_ref(&batch), PeerRef::Tab)).unwrap();
        assert_eq!(receive(&mut app, &mut host).queued, 1);
        assert_eq!(receive(&mut app, &mut host).duplicate, 1);
        for i in 1..=16 { app.frame(&mut host, i as f64 * 8.33); }
        assert!(get(&app).unwrap().doc.items.is_empty());
        assert!(sync_status(&app).export_pending);
        assert!(with_replica(&mut app, &mut host, |r| r.snapshot()).unwrap().is_none());
        app.sched.set_busy(Mod::EditorInput, false);
        work(&mut app, &mut host);
        db.pump(&mut app, &mut host);
        assert_eq!(get(&app).unwrap().doc.items.len(), 1603);
        assert_eq!(get(&app).unwrap().journal.e.len(), 1);
    }

    #[test]
    fn a_small_message_cannot_force_a_large_one_into_a_pen_frame() {
        let (mut app, mut host, mut db) = boot();
        open(&mut app, &mut host, &mut db);
        let edits = remote(3);
        app.sched.set_busy(Mod::EditorInput, true);
        let first = with_replica(&mut app, &mut host, |r| r.receive(&edits[..1], PeerRef::Peer(9))).unwrap();
        assert_eq!(first.applied, 1, "ordinary delivery is still immediate");
        let group = [edits[1].clone(), snapshot::encode_batch(&fixture_batch(800))];
        let pending = with_replica(&mut app, &mut host, |r| r.receive(&group, PeerRef::Peer(9))).unwrap();
        assert_eq!(pending.queued, 2);
        // Another direct edit and a pre-existing animation callback cannot
        // pull the delayed import into the current frame.
        with_replica(&mut app, &mut host, |r| r.receive(&edits[2..], PeerRef::Peer(9)));
        event(&mut app, &mut host, &Event::Frame(16.0));
        assert!(get(&app).unwrap().doc.items.is_empty());
        app.sched.set_busy(Mod::EditorInput, false);
        work(&mut app, &mut host);
        assert_eq!(get(&app).unwrap().doc.items.len(), 1683);
    }

    #[test]
    fn exit_during_contact_journals_queued_device_edits() {
        let (mut app, mut host, mut db) = boot();
        open(&mut app, &mut host, &mut db);
        first_page(&mut app, &mut host);
        app.sched.set_busy(Mod::EditorInput, true);
        let batches = remote(35);
        let r = with_replica(&mut app, &mut host, |r| r.receive(&batches, PeerRef::Relay(7))).unwrap();
        assert_eq!(r.queued, 35);
        stroke(&mut app, &mut host, 33.0);
        compact(&mut app, &mut host, false);
        db.pump(&mut app, &mut host);
        let expected = snap(&app);
        assert_eq!(get(&app).unwrap().doc.items.len(), 1361);
        close(&mut app, &mut host);
        app.sched.set_busy(Mod::EditorInput, false);
        open(&mut app, &mut host, &mut db);
        assert_eq!(snap(&app), expected);
    }

    #[test]
    fn remote_batches_are_applied_at_once_but_budgeted_while_a_pointer_is_in_contact() {
        let (mut app, mut host, mut db) = boot();
        open(&mut app, &mut host, &mut db);
        let batches = remote(30);
        // No contact: everything is decoded and applied in the call.
        let r = with_replica(&mut app, &mut host, |r| r.receive(&batches[..10], PeerRef::Tab)).unwrap();
        assert_eq!((r.applied, r.duplicate, r.queued, r.changed_pages.len()), (10, 0, 0, 1));
        assert_eq!(take_changes(&mut app).pages.len(), 1);
        db.pump(&mut app, &mut host);
        assert_eq!(db.dbs[store::DB_NAME][2].len(), 10, "received batches are journalled");
        // Contact: half a millisecond per call, the rest waits.
        app.sched.set_busy(Mod::EditorInput, true);
        let mut ticking = Ticking { inner: &mut host, step: 0.2, clock: Default::default() };
        let r = with_replica(&mut app, &mut ticking, |r| r.receive(&batches[8..], PeerRef::Peer(7))).unwrap();
        assert_eq!(r.duplicate, 2);
        assert!(r.queued >= 15 && r.applied + r.queued == 20, "{r:?}");
        let applied = get(&app).unwrap().doc.vv.get(ActorId::tab(0x0bad_cafe_0000_0200, 3));
        assert_eq!(applied, 10 + r.applied);
        // A redelivery of queued batches is a duplicate, not a second queue entry.
        let again = with_replica(&mut app, &mut ticking, |r| r.receive(&batches[25..], PeerRef::Peer(7))).unwrap();
        assert_eq!(again.duplicate, 5);
        // Each frame applies a little more.
        let before = get(&app).unwrap().queue.len();
        app.frame(&mut ticking, 16.0);
        let after = get(&app).unwrap().queue.len();
        assert!(after < before && after > 0, "{before} → {after}");
        // Pen up: the queue drains in idle slices of the scheduler.
        app.sched.set_busy(Mod::EditorInput, false);
        app.frame(&mut ticking, 32.0);
        assert!(get(&app).unwrap().queue.len() < after, "the frame after pen-up applies an idle slice");
        for _ in 0..40 {
            work(&mut app, &mut host);
        }
        let s = get(&app).unwrap();
        assert!(s.queue.is_empty() && s.partial.is_none());
        assert_eq!(s.doc.vv.get(ActorId::tab(0x0bad_cafe_0000_0200, 3)), 30);
        assert_eq!(s.doc.items.len(), 29 * 40);
        db.pump(&mut app, &mut host);
        assert_eq!(db.dbs[store::DB_NAME][2].len(), 30);
        // The journal answers a peer that has the first twenty.
        let mut have = VersionVector::default();
        have.raise(ActorId::tab(0x0bad_cafe_0000_0200, 3), 20);
        assert_eq!(with_replica(&mut app, &mut host, |r| r.batches_since(&have, 1 << 24).map(|b| b.len())), Some(Ok(10)));
        // A damaged batch is dropped whole.
        let r = with_replica(&mut app, &mut host, |r| r.receive(&[EncodedBatch(vec![1, 2, 3])], PeerRef::Tab)).unwrap();
        assert_eq!((r.applied, r.duplicate), (0, 1));
    }

    #[test]
    fn delayed_snapshot_neither_interrupts_ink_nor_acknowledges_unapplied_edits() {
        let (mut app, mut host, mut db) = boot();
        open(&mut app, &mut host, &mut db);
        first_page(&mut app, &mut host);
        db.pump(&mut app, &mut host);
        let snap = snapshot::encode(&fixture_with_lines(800));
        let before = get(&app).unwrap().doc.vv.clone();
        app.sched.set_busy(Mod::EditorInput, true);
        let first = with_replica(&mut app, &mut host, |r| r.load_snapshot(&snap, PeerRef::Peer(3))).unwrap();
        assert_eq!((first.queued, first.applied), (1, 0));
        let duplicate = with_replica(&mut app, &mut host, |r| r.load_snapshot(&snap, PeerRef::Tab)).unwrap();
        assert_eq!(duplicate.duplicate, 1);
        work(&mut app, &mut host);
        assert!(sync_status(&app).export_pending);
        with_replica(&mut app, &mut host, |r| {
            assert_eq!(r.version_vector(), &before);
            assert!(r.snapshot().is_none());
        }).unwrap();
        stroke(&mut app, &mut host, 100.0);
        app.sched.set_busy(Mod::EditorInput, false);
        work(&mut app, &mut host);
        let s = get(&app).unwrap();
        assert_eq!((s.doc.order().len(), s.doc.items.len()), (4, 1604));
        assert!(s.doc.vv.covers(&snap.version_vector().unwrap()));
        assert!(with_replica(&mut app, &mut host, |r| r.snapshot().is_none()).unwrap(), "local append still pending");
        db.pump(&mut app, &mut host);
        assert!(with_replica(&mut app, &mut host, |r| r.snapshot().is_some()).unwrap());
    }

    #[test]
    fn bounded_inbox_merges_distinct_edits_and_skips_a_damaged_copy() {
        let (mut app, mut host, mut db) = boot();
        open(&mut app, &mut host, &mut db);
        app.sched.set_busy(Mod::EditorInput, true);
        let mut doc = Doc::default();
        for (i, batch) in remote(MAX_PENDING_COPIES + 1).iter().enumerate() {
            doc.apply(&batch.decode().unwrap());
            let copy = snapshot::encode(&doc);
            let r = with_replica(&mut app, &mut host, |r| r.load_snapshot(&copy, PeerRef::Peer(1))).unwrap();
            assert_eq!(r.applied, (i >= MAX_PENDING_COPIES) as u32);
        }
        assert_eq!(get(&app).unwrap().incoming.len(), MAX_PENDING_COPIES);
        app.sched.set_busy(Mod::EditorInput, false);
        merge_pending(&mut app, &mut host, false);
        assert_eq!(get(&app).unwrap().incoming.len(), MAX_PENDING_COPIES - 1);
        with_replica(&mut app, &mut host, |r| r.load_snapshot(&EncodedSnapshot(vec![0]), PeerRef::Tab)).unwrap();
        merge_pending(&mut app, &mut host, true);
        assert!(get(&app).unwrap().incoming.is_empty());
        assert_eq!(snap(&app), snapshot::encode(&doc).0);
    }

    #[test]
    fn exiting_during_contact_folds_the_queued_snapshot_with_local_ink() {
        let (mut app, mut host, mut db) = boot();
        open(&mut app, &mut host, &mut db);
        first_page(&mut app, &mut host);
        stroke(&mut app, &mut host, 100.0);
        db.pump(&mut app, &mut host);
        app.sched.set_busy(Mod::EditorInput, true);
        let incoming = snapshot::encode(&fixture());
        let res = with_replica(&mut app, &mut host, |r| r.load_snapshot(&incoming, PeerRef::Tab)).unwrap();
        assert_eq!(res.queued, 1);
        compact(&mut app, &mut host, false);
        db.pump(&mut app, &mut host);
        let expected = snap(&app);
        assert_eq!(get(&app).unwrap().doc.items.len(), 4);
        close(&mut app, &mut host);
        app.sched.set_busy(Mod::EditorInput, false);
        open(&mut app, &mut host, &mut db);
        assert_eq!(snap(&app), expected);
    }

    #[test]
    fn snapshots_merge_and_a_second_tab_does_not_compact() {
        let (mut app, mut host, mut db) = boot();
        // Another tab holds the document's network lock.
        db.held.insert(locks::net_name(ACCOUNT, DOC), 0);
        open(&mut app, &mut host, &mut db);
        assert!(!get(&app).unwrap().net_holder);
        first_page(&mut app, &mut host);
        let snapshot = snapshot::encode(&fixture());
        let r = with_replica(&mut app, &mut host, |r| (r.load_snapshot(&snapshot, PeerRef::Export), r.missing_assets())).unwrap();
        assert_eq!((r.0.applied, r.1), (1, vec![FIXTURE_ASSET]));
        assert_eq!(get(&app).unwrap().doc.order().len(), 4, "merged, never replaced");
        db.pump(&mut app, &mut host);
        compact(&mut app, &mut host, false);
        db.pump(&mut app, &mut host);
        assert_eq!(db.dbs[store::DB_NAME][1].len(), 0, "only the lock holder writes chunks");
        // The journal still holds the own batch; the next holder folds it.
        assert_eq!(db.dbs[store::DB_NAME][2].len(), 1);
    }

    #[test]
    fn the_journal_cap_drops_the_oldest_received_batches_first() {
        let mut s = Session::new(ACCOUNT, DOC);
        s.author = Some(Author::new(IdGen::new(ActorId::tab(0x1100, 1), 0), 0));
        let big = vec![0u8; 3 << 20];
        for (actor, seq, clock) in [(0x1101u64, 1u32, 50u64), (0x2200, 1, 10), (0x2200, 2, 30), (0x3300, 1, 20)] {
            s.doc.vv.add(ActorId(actor), seq);
            s.journal_put(actor, seq, clock, big.clone());
        }
        // 12 MiB with a cap of 8: the two oldest received batches go, the own one stays.
        let t = s.trimmable(60);
        assert_eq!(t, [(0x2200, 1), (0x3300, 1)]);
        // Age: everything older than a day goes, whoever wrote it.
        let t = s.trimmable(40 + JOURNAL_MAX_AGE_MS);
        assert_eq!(t, [(0x2200, 2), (0x3300, 1)]);
    }
}
