//! The PDF export: who writes it and when (SYNC §14), the upload loop with the same-head fast retry (§14.2), the
//! known-export table (§14.3–14.4), head classification (§15.1) and the document-name rule (§14.7). Owner: W2.7.
//!
//! Building a PDF and merging a downloaded revision are host work (export worker, pdf.js, `v5::import`): the part
//! asks for them through [`Desk`] (`Core::export`) and the session binding answers there, then calls `tick`.

use crate::*;
use ihn_core::doc::ExportPhase;
use ihn_core::id::fnv1a64;

const IDLE_MS: f64 = 2_500.0;
// A remote burst can arrive in batches two seconds apart, plus polling and network jitter.
const REMOTE_IDLE_MS: f64 = 4_000.0;
const MIN_INTERVAL_MS: f64 = 6_000.0;
const MAX_INTERVAL_MS: f64 = 60_000.0;
/// Once they have rested this long, a large PDF does not wait for its whole interval: the dot turns green.
const REST_MS: f64 = 6_000.0;
const REST_INTERVAL_MS: f64 = 10_000.0;
const BUSY_INTERVAL_MS: f64 = 300_000.0;
pub const LOOPS: u32 = 3;
pub const FAST_RETRIES: u32 = 10;
pub const LOOP_PAUSE_MS: f64 = 30_000.0;
/// A new head nobody described yet is downloaded only after this grace: the descriptor usually arrives first
/// through `ExportDone` or the exporter's next relay write (§14.3).
pub const UNKNOWN_HEAD_GRACE_MS: f64 = 6_000.0;

/// A described head whose batches still have not arrived by the relay or a peer is downloaded after this.
pub const GAP_GRACE_MS: f64 = 10_000.0;
/// Both graces on a document that was just opened or come back to: an old copy is on screen, and what its writer left
/// in the relay is read within this time.
pub const ARRIVING_GRACE_MS: f64 = 1_500.0;
/// An editor whose image is not in Drive uploads the PDF itself, elected or not. Whoever lacks that image waits
/// this long before it writes a PDF without it.
pub const LACK_WAIT_MS: f64 = 120_000.0;
/// The elected editor did not deliver (stuck, or its uploads fail): anyone present takes over.
pub const TAKEOVER_MS: f64 = 90_000.0;
/// `ExportPhase::Failed::detail` of an upload Drive has no room for.
pub const DRIVE_FULL: &str = "storageQuotaExceeded";
/// `appProperties` key: images the exporter did not have (first 8 bytes in hex, comma separated).
pub const LACK_KEY: &str = "ihn6_lack";
const LACK_LISTED: usize = 5;
/// `appProperties` key: snapshots of the version history the exporter did not have (first 3 bytes in hex each).
/// `ihn6_lack` keeps its meaning and its room for images. Writers up to 6.3.0 do not set it.
pub const HIST_KEY: &str = "ihn6_hist";
const HIST_LISTED: usize = 17;
/// Whoever writes the PDF gives the device that has a new snapshot this long to write it itself.
const HIST_WAIT_MS: f64 = 20_000.0;
/// Reads of a revision Drive says it does not have, before its current content is taken instead.
const UNLISTED_MAX: u32 = 4;
/// An asset that this many complete revisions did not bring is gone.
const ABSENT_MAX: u8 = 3;
const UNWRITTEN_ASSET_MS: f64 = 15_000.0;

/// Test command hook: `__IHN_TEST_API__.cmd('sync.<module>.<name>', args)` (JSON text in, JSON text out).
pub fn test_cmd(name: &str, args: &str) -> Option<String> {
    match name {
        "classify" => Some(format!("\"{:?}\"", classify(args.trim_matches('"')))),
        _ => None,
    }
}

/// This module's protocol part for a session.
pub fn part() -> Option<Box<dyn crate::Part>> { Some(Box::new(Export::default())) }

/// §15.1, from a revision's PDF `Keywords`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Class {
    /// Contains `;IHN6:`: `load_snapshot` (merge).
    V6,
    /// Starts with `STROKES_`: `v5::import` with the revision's import actor, then `receive`.
    V5,
    /// Neither: a new document imports its pages; an existing v6 document keeps its state and saves the revision as
    /// `"<name> (recovered Drive version).pdf"` before the next export.
    Plain,
}

pub fn classify(keywords: &str) -> Class {
    if keywords.contains(";IHN6:") {
        Class::V6
    } else if keywords.starts_with("STROKES_") {
        Class::V5
    } else {
        Class::Plain
    }
}

/// Name of the sibling copy that preserves a foreign revision (§15.1).
pub fn recovered_name(name: &str) -> String { format!("{} (recovered Drive version).pdf", name.strip_suffix(".pdf").unwrap_or(name)) }

/// §14.7: an export pushes the Drive `name` only when the `DocName` register is newer than the stamp at which
/// `docs.drive_name` was observed (a rename made outside the editor is never reverted).
pub fn push_name(register: &str, register_at: Stamp, drive_name: &Option<(String, Stamp)>) -> bool {
    match drive_name {
        Some((v, at)) => v != register && register_at > *at,
        None => true,
    }
}

/// `appProperties.ihn6_vv`: compact hash of the exported VV (ARCHITECTURE §8.2).
pub fn vv_tag(vv: &VersionVector) -> String {
    let mut w = Writer::default();
    vv.encode(&mut w);
    format!("{:016x}", fnv1a64(&w.buf))
}

/// Requests to the host and their answers. Out = set by the part, In = set by the binding (then `tick`).
#[derive(Default, Debug)]
pub struct Desk {
    /// In: export now (user Export, or the headless page found `export_pending`); cleared when that export is done.
    pub force: bool,
    /// Out: build the export of the current state (job number).
    pub build: Option<u32>,
    /// In: `(job, Some((PDF, VV captured in the PDF)))`, or `None` when building failed.
    pub built: Option<(u32, Option<(PdfFile, VersionVector)>)>,
    /// Retained through the head check and all same-head 412 retries.
    pub upload: Option<PdfFile>,
    /// Out: `(job, head, modifiedTime ms, bytes)`: classify (§15.1, [`classify`]) and merge this revision; for
    /// [`Class::Plain`] on an existing document also save the sibling copy ([`recovered_name`]).
    pub merge: Option<(u32, String, u64, Vec<u8>)>,
    /// In: `(job, Some(VV the revision holds))` (an import actor's batches for 5.x, empty for a plain PDF), or
    /// `None` when it could not be read.
    pub merged: Option<(u32, Option<VersionVector>)>,
    /// Out: the Drive name changed outside the editor (§14.7): emit a `DocName` op stamped now if the register
    /// differs. The binding takes it.
    pub rename: Option<String>,
    /// Out: head revision of the newest export this session uploaded (export to the user waits for it).
    pub done: Option<String>,
}

#[derive(Clone, PartialEq, Debug)]
enum St {
    Idle,
    Build(u32),
    Check(u32),
    Fetch { req: u32, head: String, modified: u64, exact: bool },
    Merge { job: u32, head: String, exact: bool },
    Put(u32),
    /// After a 412: the head and etag again.
    Recheck(u32),
}

/// Why the current job runs.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Why {
    Export,
    /// Only a download (a relay gap or an unknown head); no upload follows.
    Fetch,
}

pub struct Export {
    st: St,
    why: Why,
    job: u32,
    vv: VersionVector,
    /// Head the current build is based on.
    base: String,
    /// Head of the last CheckHead (fast retries need it unchanged).
    checked: String,
    loops: u32,
    fast: u32,
    fails: u32,
    retry_at: f64,
    leaving: bool,
    /// Leaving, and no other editor is known to be there now: a record alone can be of a device that is gone.
    last: bool,
    /// Local time of the latest remote batch (export interval under remote activity).
    remote_at: f64,
    /// Start of the current run of edits without a confirmed PDF.
    pending_since: Option<f64>,
    /// Monotonic timestamp, valid only for the current engine.
    last_put_at: f64,
    last_pdf_bytes: usize,
    seen: u64,
    /// Unknown head and the local time it was first seen.
    unknown: Option<(String, f64)>,
    /// Described head with batches we do not have, and since when.
    gap: Option<(String, f64)>,
    /// Head and document state last examined for assets we lack, since when one is wanted, and the last head
    /// downloaded.
    looked: (String, u64, bool),
    wanted_at: Option<f64>,
    searched: String,
    /// The last head merged, whatever it brought.
    read: String,
    /// What was still missing right after that: it is not in it.
    not_there: Vec<Hash>,
    /// The last `Replica::assets_lost`.
    lost: u32,
    /// Downloads of the current head that returned an older revision.
    behind: u32,
    /// Assets a download did not bring, and how often.
    absent: Vec<(Hash, u8)>,
    /// Since when a build waits for an image only another device has.
    lack_since: Option<f64>,
    /// The head and since when it is current (nobody takes over from an editor whose uploads arrive).
    fresh: (String, f64),
    /// Images missing in the current build, and what was held when it was asked for.
    lack: String,
    held: Vec<Hash>,
    /// All that was missing then.
    gone: Vec<Hash>,
    /// Snapshots missing in the current build.
    hist: Vec<Hash>,
    /// The PDF this session wrote last, and what it holds.
    own: (String, Vec<Hash>),
    /// It lacks something that is held now (all items are looked at: not on every tick), and when that was looked at.
    own_lacks: (bool, f64),
    /// How often Drive did not know the revision its own metadata named.
    unlisted: u32,
    /// Local additions (`Replica::assets_added`) confirmed by our uploads.
    assets_put: u32,
    assets_built: u32,
}

impl Default for Export {
    fn default() -> Export {
        Export {
            st: St::Idle,
            why: Why::Export,
            job: 0,
            vv: VersionVector::default(),
            base: String::new(),
            checked: String::new(),
            loops: 0,
            fast: 0,
            fails: 0,
            retry_at: f64::NEG_INFINITY,
            leaving: false,
            last: false,
            remote_at: f64::NEG_INFINITY,
            pending_since: None,
            last_put_at: f64::NEG_INFINITY,
            last_pdf_bytes: 0,
            seen: 0,
            unknown: None,
            gap: None,
            looked: (String::new(), 0, false),
            wanted_at: None,
            behind: 0,
            searched: String::new(),
            read: String::new(),
            not_there: Vec::new(),
            lost: 0,
            absent: Vec::new(),
            lack_since: None,
            fresh: (String::new(), f64::NEG_INFINITY),
            lack: String::new(),
            held: Vec::new(),
            gone: Vec::new(),
            hist: Vec::new(),
            own: Default::default(),
            own_lacks: (false, f64::NEG_INFINITY),
            unlisted: 0,
            assets_put: 0,
            assets_built: 0,
        }
    }
}

pub(crate) fn lack_tag(h: &Hash) -> String { h[..8].iter().map(|b| format!("{b:02x}")).collect() }

fn lack_text(missing: &[Hash]) -> String { missing.iter().take(LACK_LISTED).map(lack_tag).collect::<Vec<_>>().join(",") }

pub(crate) fn hist_tag(h: &Hash) -> String { h[..3].iter().map(|b| format!("{b:02x}")).collect() }

fn sorted(mut v: Vec<Hash>) -> Vec<Hash> {
    ihn_core::sort::ord(&mut v);
    v
}

/// The snapshots of the version history that are not here.
fn missing_hist(r: &dyn Replica) -> Vec<Hash> {
    let visible = r.missing_visible();
    r.missing_attached().into_iter().filter(|h| !visible.contains(h)).collect()
}

fn vv_sum(vv: &VersionVector) -> u64 { vv.iter().map(|(_, s)| s as u64).sum::<u64>() + vv.extras().count() as u64 }

impl Export {
    fn head(cx: &Core) -> Option<String> { cx.head.clone() }
    fn known(cx: &Core, head: &str) -> Option<VersionVector> { cx.known(head).cloned() }
    /// The replica holds something the PDF in Drive lacks. (While the head is unknown: the newest known export.)
    fn needed(&self, cx: &Core, r: &dyn Replica) -> bool {
        let rv = r.version_vector();
        !rv.is_empty() && (!cx.drive_vv().or(cx.stored.export_vv()).is_some_and(|vv| vv.covers(rv)) || self.lacked(cx, r))
    }
    /// The PDF in Drive was written by a device without an image or a snapshot we have.
    fn lacked(&self, cx: &Core, r: &dyn Replica) -> bool {
        if cx.head.as_ref() == Some(&self.own.0) {
            return self.own_lacks.0;
        }
        let list = Self::lack_list(cx);
        if !list.is_empty() && r.held_assets().iter().any(|h| list.split(',').any(|x| x == lack_tag(h))) {
            return true;
        }
        // A full list may leave some out. What this device has written stays in the PDFs of the others; the rest is
        // written by it once.
        let untold = |h: &Hash| !self.own.1.contains(h);
        if list.split(',').count() >= LACK_LISTED && r.held_assets().iter().any(untold) {
            return true;
        }
        match Self::hist_said(cx) {
            Some("") => false,
            Some(list) => {
                let shown = r.held_assets();
                let full = list.len() >= HIST_LISTED * 6;
                r.held_attached().iter().filter(|h| !shown.contains(h)).any(|h| Self::hist_names(list, h) || full && untold(h))
            }
            // An older writer does not tell. What was added here is not in Drive before this device wrote it.
            None => Self::described(cx) && r.assets_added() > self.assets_put,
        }
    }
    fn look_at_own(&mut self, cx: &Core, r: &dyn Replica) { self.own_lacks = (r.held_attached().iter().any(|h| !self.own.1.contains(h)), cx.now) }
    fn hist_names(list: &str, h: &Hash) -> bool { list.as_bytes().chunks(6).any(|x| x == hist_tag(h).as_bytes()) }
    /// The last poll described the current head.
    fn described(cx: &Core) -> bool { cx.meta.as_ref().is_some_and(|(m, _)| cx.head.as_ref() == Some(&m.head)) }
    /// Assets worth a download of the head: missing, not listed as absent by its writer, not looked for in vain.
    fn wanted(&self, cx: &Core, missing: Vec<Hash>) -> bool {
        let said = Self::lack_said(cx);
        let lack: Vec<&str> = said.unwrap_or("").split(',').collect();
        let all = said.is_some() && lack.len() < LACK_LISTED;
        let hist = Self::hist_said(cx).unwrap_or("");
        missing.iter().any(|h| (all || !self.absent.iter().any(|(a, n)| a == h && *n >= ABSENT_MAX)) && !lack.contains(&lack_tag(h).as_str()) && !Self::hist_names(hist, h))
    }
    /// The same before this device replaces the head: only what its writer listed is known not to be in it, however
    /// often earlier revisions came without it.
    fn unread(&self, cx: &Core, r: &dyn Replica) -> bool {
        let (lack, hist) = (Self::lack_list(cx), Self::hist_said(cx).unwrap_or(""));
        // An image that was erased here when the head was read was not kept: undone since then, it is still only there.
        let Some(head) = cx.head.as_ref().filter(|h| !h.is_empty()) else { return false };
        r.missing_attached().iter().any(|h| {
            if *head == self.read {
                !self.not_there.contains(h)
            } else if *head == self.own.0 {
                self.own.1.contains(h)
            } else {
                !lack.split(',').any(|x| x == lack_tag(h)) && !Self::hist_names(hist, h)
            }
        })
    }
    /// Of the current head only: a peer can announce a newer one than the last poll described.
    /// `None`: the writer did not say (6.2.132 and older).
    fn lack_said(cx: &Core) -> Option<&str> { Self::said(cx, LACK_KEY) }
    /// `None`: 6.3.0 and older.
    fn hist_said(cx: &Core) -> Option<&str> { Self::said(cx, HIST_KEY) }
    fn said<'a>(cx: &'a Core, key: &str) -> Option<&'a str> {
        let (m, _) = cx.meta.as_ref().filter(|(m, _)| cx.head.as_ref() == Some(&m.head))?;
        let of = |key: &str| m.app.iter().find(|x| x.0 == key).map(|x| x.1.as_str());
        of(key)?.strip_prefix(&of("ihn6_vv")?.get(..8)?)?.strip_prefix(':')
    }
    fn lack_list(cx: &Core) -> &str { Self::lack_said(cx).unwrap_or("") }

    /// This device writes the PDF: elected, or the only one that has an image of the document.
    fn writer(&self, cx: &Core, r: &dyn Replica) -> bool { cx.is_scribe() || r.assets_added() > self.assets_put }

    fn idle(&mut self, cx: &mut Core) {
        self.st = St::Idle;
        cx.export.build = None;
        cx.export.upload = None;
        cx.export.built = None;
        cx.status.export = ExportPhase::Idle;
    }

    fn fail(&mut self, cx: &mut Core, code: &str) {
        self.fails += 1;
        self.retry_at = cx.now + cx.backoff(2_000.0, 300_000.0, self.fails);
        cx.wake(self.retry_at);
        if self.why == Why::Export {
            cx.persist(SyncRecord::Flags { relay_pending: None, export_pending: Some(true), created: None });
            cx.status.export = ExportPhase::Failed { code: code.into(), detail: String::new() };
        }
        if self.why == Why::Fetch {
            // Only a download failed. The indicator tells it from the unknown head, not from a job that never ends.
            cx.status.export = ExportPhase::Idle;
            cx.export.merge = None;
        }
        self.st = St::Idle;
        cx.export.build = None;
        cx.export.upload = None;
        cx.export.built = None;
    }

    fn build(&mut self, cx: &mut Core, r: &dyn Replica) {
        self.lack = lack_text(&r.missing_visible());
        self.held = sorted(r.held_attached());
        self.gone = sorted(r.missing_attached());
        self.hist = missing_hist(r);
        self.assets_built = r.assets_added();
        self.job += 1;
        self.base = Self::head(cx).unwrap_or_default();
        self.st = St::Build(self.job);
        cx.export.upload = None;
        cx.export.build = Some(self.job);
        cx.export.built = None;
        cx.status.export = ExportPhase::Building;
    }

    fn check(&mut self, cx: &mut Core) {
        self.st = St::Check(cx.http(HttpReq::Meta { file: cx.doc_id.clone() }));
        cx.status.export = ExportPhase::Checking;
    }

    fn fetch(&mut self, cx: &mut Core, head: String, modified: u64) {
        self.fetch_as(cx, head, modified, cx.can_edit);
    }

    /// The very revision the poll named, so what is merged is what is recorded for it. Readers may not open
    /// revisions: they, and an editor whom Drive refuses one, take the current content.
    fn fetch_as(&mut self, cx: &mut Core, head: String, modified: u64, exact: bool) {
        let req = cx.http(HttpReq::Pdf { file: cx.doc_id.clone(), rev: if exact { head.clone() } else { String::new() } });
        self.st = St::Fetch { req, head, modified, exact };
        cx.status.export = ExportPhase::Merging;
    }

    /// Drive answered with an older state of the file than its metadata describes: ask again in a moment.
    fn read_again(&mut self, cx: &mut Core) {
        self.unlisted += 1;
        self.retry_at = cx.now + 500.0 * (1u32 << self.unlisted.min(7)) as f64;
        cx.wake(self.retry_at);
        self.idle(cx);
    }

    /// The current content was read (readers may not open revisions), but it is not the PDF whose writer described
    /// itself in the properties of `head`. It can also be what another app saved over it or a revision restored in Drive:
    /// both keep those properties, so it is believed after a while.
    fn another(cx: &Core, head: &str, vv: &VersionVector) -> bool {
        let tag = cx.meta.as_ref().filter(|(m, _)| m.head == head).and_then(|(m, _)| m.app.iter().find(|x| x.0 == "ihn6_vv"));
        tag.is_some_and(|t| t.1 != vv_tag(vv))
    }

    /// The device misses an image or a snapshot that the writer of `head` does not list: a replica of Drive that lags
    /// behind answered with an older revision of the same document state.
    fn another_same(cx: &Core, head: &str, vv: &VersionVector, r: &dyn Replica) -> bool {
        if cx.head.as_deref() != Some(head) || !vv.covers(r.version_vector()) {
            return false;
        }
        let whole = |list: &str| list.split(',').count() < LACK_LISTED;
        Self::lack_said(cx).is_some_and(|list| whole(list) && r.missing_visible().iter().any(|h| !list.split(',').any(|x| x == lack_tag(h))))
            || Self::hist_said(cx).is_some_and(|list| list.len() < HIST_LISTED * 6 && missing_hist(r).iter().any(|h| !Self::hist_names(list, h)))
    }

    fn put(&mut self, cx: &mut Core, etag: &str) {
        let tag = vv_tag(&self.vv);
        let hist: String = self.hist.iter().take(HIST_LISTED).map(hist_tag).collect();
        let app = vec![("ihn6".into(), "1".into()), (LACK_KEY.into(), format!("{}:{}", &tag[..8], self.lack)), (HIST_KEY.into(), format!("{}:{hist}", &tag[..8])), ("ihn6_vv".into(), tag)];
        let Some(pdf) = cx.export.upload.clone() else { return self.fail(cx, "build") };
        let req = HttpReq::Put { file: cx.doc_id.clone(), if_match: etag.into(), pdf, app };
        self.st = St::Put(cx.http(req));
        cx.status.export = ExportPhase::Uploading;
    }

    /// CheckHead's answer (also used after a 412 whose head changed).
    fn head_answer(&mut self, cx: &mut Core, meta: &DriveMeta, etag: &str) {
        self.checked = meta.head.clone();
        let known = Self::known(cx, &meta.head);
        if meta.head != self.base && known.as_ref().is_some_and(|vv| vv.covers(&self.vv)) && self.lack.is_empty() && self.assets_put == self.assets_built {
            // Another device was faster and its PDF already has all of ours.
            cx.export.done = Some(meta.head.clone());
            cx.export.force = false;
            (self.fails, self.loops, self.fast) = (0, 0, 0);
            return self.idle(cx);
        }
        // Built without an image or a snapshot: a head that came meanwhile may have it, which its version vector does not say. It is
        // read first; the next build stands on it.
        let blind = meta.head != self.base && !(self.lack.is_empty() && self.hist.is_empty());
        let covered = !blind && known.is_some_and(|vv| self.vv.covers(&vv));
        // Also for the head we built on: the relay can describe a revision before its strokes reach us.
        if meta.head.is_empty() || covered {
            return self.put(cx, etag);
        }
        self.loops += 1;
        if self.loops > LOOPS {
            self.loops = 0;
            self.retry_at = cx.now + LOOP_PAUSE_MS;
            cx.wake(self.retry_at);
            return self.idle(cx);
        }
        self.fetch(cx, meta.head.clone(), meta.modified_ms);
    }

    fn done(&mut self, cx: &mut Core, head: String, etag: &str, r: &dyn Replica) {
        self.last_put_at = cx.now;
        self.last_pdf_bytes = cx.export.upload.as_ref().map_or(0, PdfFile::size);
        let vv = std::mem::take(&mut self.vv);
        self.assets_put = self.assets_built;
        if self.checked != head {
            cx.replaced(&self.checked);
        }
        // The upload replaced `checked`. A head learnt since then, other than ours, came after ours: the answer is late.
        let newer = cx.head.clone().filter(|h| !h.is_empty() && *h != self.checked && *h != head);
        if newer.is_none() {
            cx.see_head(&head);
        }
        let (lack, hist) = (&self.lack, &self.hist);
        self.held.retain(|h| !hist.contains(h) && !lack.split(',').any(|x| x == lack_tag(h)));
        self.own = (head.clone(), std::mem::take(&mut self.held));
        self.look_at_own(cx, r);
        cx.persist(SyncRecord::KnownExport { head: head.clone(), vv: vv.clone() });
        cx.persist(SyncRecord::LastExport { head: head.clone(), vv: vv.clone(), etag: etag.into(), at: cx.record_time() });
        if let Some(now) = &newer {
            cx.see_head(now); // the current head stays last in the record
        } else {
            cx.persist(SyncRecord::Flags { relay_pending: None, export_pending: Some(!vv.covers(r.version_vector())), created: None });
        }
        // The wire form leaves out batches above a gap. A description without them would let another device replace
        // this revision although it lacks those batches: undescribed, it is read first.
        if vv.whole() && newer.is_none() {
            cx.send_all(&Frame::ExportDone { head: head.clone(), vv });
        }
        // The descriptor goes into our next relay write (§14.2 Done), so relay-only readers need no download.
        cx.flush = cx.flush.max(Flush::Soon);
        cx.export.done = Some(head);
        cx.export.force = cx.stored.export_pending && cx.mode == Mode::Alone;
        (self.fails, self.loops, self.fast) = (0, 0, 0);
        self.leaving = false;
        self.idle(cx);
    }

    fn takeover_at(&self, cx: &Core) -> f64 { self.pending_since.unwrap_or(cx.now).max(self.fresh.1) + TAKEOVER_MS }

    fn auto_at(&self, cx: &Core) -> f64 {
        // A single elected editor pays the cost of the PDF in company.
        // Space uploads by actual bytes (64 KiB/s) just as when working solo.
        let spacing = (self.last_pdf_bytes as f64 * 1000.0 / 65_536.0).clamp(MIN_INTERVAL_MS, MAX_INTERVAL_MS);
        let rested = (cx.last_input_at + REST_MS).max(self.last_put_at + REST_INTERVAL_MS);
        let local = (self.last_put_at + spacing).min(rested).max(cx.last_input_at + IDLE_MS);
        if cx.mode == Mode::Alone {
            return local;
        }
        // Wait for the incoming burst to settle without delaying the next
        // small edit for a whole minute. Keep a checkpoint for a remote
        // editor who writes continuously. Never cut the local pause short.
        let checkpoint = self.pending_since.unwrap_or(cx.now) + BUSY_INTERVAL_MS;
        local.max((self.remote_at + REMOTE_IDLE_MS).min(checkpoint))
    }

    /// §14.1: start an export or a download when one is due.
    fn decide(&mut self, cx: &mut Core, r: &dyn Replica) {
        if !cx.networking() || !cx.polled || cx.now < self.retry_at {
            if cx.now < self.retry_at {
                cx.wake(self.retry_at);
            }
            return;
        }
        let head = Self::head(cx);
        // Downloads: a relay gap (§8.6 step 3) or an unknown head after its grace (§14.3).
        if head.as_ref().is_some_and(|h| *h != self.fresh.0) {
            self.fresh = (head.clone().unwrap_or_default(), cx.now);
        }
        if r.assets_lost() != self.lost {
            // The current revision may have a whole copy of what this device had until now.
            self.lost = r.assets_lost();
            self.searched.clear();
            self.read.clear();
            self.absent.clear();
            self.looked = Default::default();
        }
        let vv = r.version_vector();
        match head.as_ref().filter(|h| Self::known(cx, h).is_some_and(|k| !vv.covers(&k))) {
            Some(h) if self.gap.as_ref().is_none_or(|g| g.0 != *h) => self.gap = Some((h.clone(), cx.now)),
            None => self.gap = None,
            _ => {}
        }
        let grace = |usual: f64| if cx.arriving() { ARRIVING_GRACE_MS } else { usual };
        let (gap_grace, unknown_grace) = (grace(GAP_GRACE_MS), grace(UNKNOWN_HEAD_GRACE_MS));
        let gap_due = self.gap.as_ref().map(|g| g.1 + gap_grace);
        // Images travel only inside the PDF: a new revision may bring one we show a gap for.
        let said = Self::lack_said(cx).is_some();
        if let Some(h) = head.as_ref().filter(|h| (self.looked.0 != **h || (self.looked.1, self.looked.2) != (self.seen, said)) && !cx.contact && cx.known(h).is_some()) {
            self.looked = (h.clone(), self.seen, said);
            let wanted = self.searched != *h && self.wanted(cx, r.missing_visible());
            // A revision that has all our edits has the image too; an older one possibly not yet.
            let wait = if self.behind == 0 && cx.drive_vv().is_some_and(|k| k.covers(vv)) { 0.0 } else { UNWRITTEN_ASSET_MS * (1u32 << self.behind) as f64 };
            self.wanted_at = wanted.then(|| self.wanted_at.unwrap_or(f64::INFINITY).min(cx.now + wait));
        }
        let assets_due = self.wanted_at;
        let unknown_due = self.unknown.as_ref().filter(|(h, _)| Some(h) == head.as_ref() && Self::known(cx, h).is_none()).map(|(_, at)| at + unknown_grace);
        if cx.need_export || [unknown_due, gap_due, assets_due].into_iter().flatten().any(|at| cx.now >= at) {
            if let Some(head) = head.clone() {
                self.why = Why::Fetch;
                let modified = cx.meta.as_ref().map_or(0, |m| m.0.modified_ms);
                return self.fetch(cx, head, modified);
            }
        }
        for at in [unknown_due, gap_due, assets_due].into_iter().flatten() {
            cx.wake(at);
        }
        if !cx.can_edit || cx.mode == Mode::Viewer || cx.contact {
            return;
        }
        let needed = self.needed(cx, r);
        if cx.export.force && !needed && head.as_ref().is_some_and(|h| Self::known(cx, h).is_some()) {
            // Nothing to add: the head already is a complete export.
            cx.export.done = head;
            cx.export.force = false;
            return;
        }
        let at = if cx.export.force || (self.leaving && self.last && needed) {
            cx.now
        } else if needed && cx.visible {
            // An image added here exists nowhere else yet: only this device can put it into the PDF.
            let at = self.auto_at(cx);
            if self.writer(cx, r) { at } else { at.max(self.takeover_at(cx)) }
        } else {
            return;
        };
        if cx.now >= at {
            self.why = Why::Export;
            self.loops = 0;
            // Never build over a revision nobody merged yet (a 5.x save, a foreign app): merge it first (§15.3).
            if let Some(head) = head.filter(|h| Self::known(cx, h).is_none()) {
                let modified = cx.meta.as_ref().map_or(0, |m| m.0.modified_ms);
                return self.fetch(cx, head, modified);
            }
            // Nor over one that has strokes we do not: the relay brings them soon, else they are in the PDF.
            if let (Some(gap), Some(head)) = (self.gap.clone(), Self::head(cx)) {
                if cx.now < gap.1 + gap_grace && !cx.export.force && !self.leaving {
                    return;
                }
                let modified = cx.meta.as_ref().map_or(0, |m| m.0.modified_ms);
                return self.fetch(cx, head, modified);
            }
            // A PDF built without an image we lack would remove it from Drive.
            let head = Self::head(cx).unwrap_or_default();
            if self.unread(cx, r) {
                let modified = cx.meta.as_ref().map_or(0, |m| m.0.modified_ms);
                return self.fetch(cx, head, modified);
            }
            if r.missing_attached().is_empty() {
                self.lack_since = None;
            } else if cx.mode != Mode::Alone && !cx.export.force && !self.leaving {
                let until = *self.lack_since.get_or_insert(cx.now) + if r.missing_visible().is_empty() { HIST_WAIT_MS } else { LACK_WAIT_MS };
                if cx.now < until {
                    return cx.wake(until);
                }
            }
            self.build(cx, r);
        } else {
            cx.wake(at);
        }
    }
}

impl Part for Export {
    #[cfg(test)]
    fn debug(&self) -> String {
        format!(
            "   export {:?} {:?} unknown {:?} gap {:?} looked {:?} wanted {:?} searched {} read {} unlisted {} base {} behind {} absent {:?} lack {:?} since {:?} assets {}/{}\n",
            self.st, self.why, self.unknown, self.gap, self.looked, self.wanted_at, self.searched, self.read, self.unlisted, self.base, self.behind, self.absent.iter().map(|(h, n)| (lack_tag(h), *n)).collect::<Vec<_>>(), self.lack, self.lack_since, self.assets_put, self.assets_built
        )
    }
    fn local_batch(&mut self, _cx: &mut Core, _b: &EncodedBatch, _r: &mut dyn Replica) { self.seen += 1 }

    fn meta(&mut self, cx: &mut Core, _r: &mut dyn Replica) {
        let Some((meta, _)) = cx.meta.as_ref() else { return };
        let (head, name) = (meta.head.clone(), meta.name.clone());
        if !head.is_empty() && Self::known(cx, &head).is_none() && self.unknown.as_ref().is_none_or(|u| u.0 != head) {
            self.unknown = Some((head, cx.now));
            if cx.leader && cx.can_edit && !cx.stored.export_pending {
                // A session without a connection must not take the replaced revision for the current one.
                cx.persist(SyncRecord::Flags { relay_pending: None, export_pending: Some(true), created: None });
            }
        }
        // §14.7: a Drive name we did not push or observe is a rename made outside the editor.
        if !name.is_empty() && cx.stored.drive_name.as_ref().is_none_or(|(v, _)| *v != name) {
            let at = Stamp::new(cx.record_time(), cx.actor, 0);
            // The first observation of a document only records the name (it opened from that name's state).
            if cx.stored.drive_name.is_some() {
                cx.export.rename = Some(name.clone());
            }
            cx.persist(SyncRecord::DriveName { v: name, observed_at: at });
        }
    }

    fn http(&mut self, cx: &mut Core, id: u32, status: u16, etag: &str, body: &[u8], r: &mut dyn Replica) {
        match self.st.clone() {
            St::Check(req) | St::Recheck(req) if req == id => {
                let Some(meta) = (status == 200).then(|| DriveMeta::decode(body)).flatten() else {
                    return self.fail(cx, &status.to_string());
                };
                cx.notice_peer(&meta);
                if cx.meta.as_ref().is_none_or(|(m, _)| meta.version >= m.version) {
                    cx.see_head(&meta.head);
                }
                // The build may have started before the two editors found
                // each other. Recheck ownership before every automatic PUT,
                // including retries. The elected writer will merge the edits.
                let overdue = cx.now >= self.takeover_at(cx);
                if !cx.export.force && !(self.leaving && self.last) && !self.writer(cx, r) && !overdue {
                    self.fast = 0;
                    return self.idle(cx);
                }
                if matches!(self.st, St::Recheck(_)) && meta.head == self.checked {
                    // Metadata churn (another device's record write moved the etag): the same bytes at once.
                    self.fast += 1;
                    if self.fast <= FAST_RETRIES {
                        return self.put(cx, etag);
                    }
                    self.fast = 0;
                    return self.fail(cx, "412");
                }
                self.head_answer(cx, &meta, etag);
            }
            St::Fetch { req, head, modified, exact } if req == id => {
                if exact && status == 404 && self.unlisted < UNLISTED_MAX {
                    // A Drive replica that does not know this revision yet would answer with the content of an older
                    // one, and that would be recorded as this one. Ask again instead.
                    return self.read_again(cx);
                }
                if exact && matches!(status, 400 | 403 | 404) && !rate_limited(status, body) {
                    return self.fetch_as(cx, head, modified, false);
                }
                if status != 200 {
                    return self.fail(cx, &status.to_string());
                }
                self.job += 1;
                cx.export.merge = Some((self.job, head.clone(), modified, body.to_vec()));
                cx.export.merged = None;
                self.st = St::Merge { job: self.job, head, exact };
            }
            St::Put(req) if req == id => match status {
                s if (200..300).contains(&s) => {
                    let head = String::from_utf8_lossy(body).trim().to_string();
                    if head.is_empty() { return self.fail(cx, "missing-head-revision"); }
                    self.done(cx, head, etag, r);
                }
                412 => {
                    self.st = St::Recheck(cx.http(HttpReq::Meta { file: cx.doc_id.clone() }));
                    cx.status.export = ExportPhase::Checking;
                }
                s => {
                    // Without room in Drive every attempt sends the whole file for nothing.
                    let full = s == 403 && body.windows(12).any(|w| w == b"storageQuota");
                    self.fails = self.fails.max(if full { 5 } else { 0 });
                    self.fail(cx, &s.to_string());
                    if full {
                        cx.status.export = ExportPhase::Failed { code: "403".into(), detail: DRIVE_FULL.into() };
                    }
                }
            },
            _ => {}
        }
    }

    fn frame(&mut self, cx: &mut Core, from: PeerRef, f: &Frame, _r: &mut dyn Replica) {
        match f {
            Frame::ExportDone { head, vv } if !head.is_empty() && Self::known(cx, head).is_none() => {
                cx.persist(SyncRecord::KnownExport { head: head.clone(), vv: vv.clone() });
                cx.see_head(head);
            }
            Frame::Saved { sealed, head, vv, waits } if from == PeerRef::Tab && !cx.leader => {
                cx.tabs_wait = *waits;
                cx.tabs_head = head.clone();
                let mut newer: Vec<(ActorId, u32)> = sealed.clone();
                newer.retain(|(a, s)| cx.stored.sealed.get(a).is_none_or(|old| old < s));
                if !newer.is_empty() {
                    let (archives, assets, perm) = (cx.stored.archives.clone(), cx.stored.assets.clone(), cx.stored.perm);
                    cx.mirror(SyncRecord::RelaySealed { sealed: newer, archives, assets, perm });
                }
                if !head.is_empty() {
                    if let Some(vv) = vv.as_ref().filter(|vv| cx.known(head) != Some(*vv) || cx.stored.exports.last().is_some_and(|x| x.0 != *head)) {
                        cx.mirror(SyncRecord::KnownExport { head: head.clone(), vv: vv.clone() });
                    }
                    cx.see_head(head);
                }
            }
            _ => {}
        }
    }

    fn change(&mut self, cx: &mut Core, c: Change, r: &mut dyn Replica) {
        match c {
            // An accepted canvas contact aborts the job before its upload (§14.1); it stays due.
            Change::Contact if matches!(self.st, St::Build(_) | St::Check(_)) && self.why == Why::Export => self.idle(cx),
            Change::Leave | Change::Suspend => {
                self.leaving = true;
                self.last = cx.mode == Mode::Alone || !cx.presence.remotes.values().any(|r| r.link == crate::mode::Link::Open && !r.value.is_empty() && !r.left);
            }
            Change::PageHide if cx.mode == Mode::Alone && cx.can_edit && self.needed(cx, r) => {
                // `pagehide` never exports: the headless page or the next session does it (§14.5).
                cx.persist(SyncRecord::Flags { relay_pending: None, export_pending: Some(true), created: None });
            }
            Change::Visible => self.leaving = false,
            Change::Online | Change::NetChange => (self.fails, self.retry_at) = (0, f64::NEG_INFINITY),
            Change::CanEdit(false) if self.why == Why::Export && self.st != St::Idle => self.idle(cx),
            _ => {}
        }
    }

    fn tick(&mut self, cx: &mut Core, r: &mut dyn Replica) {
        if cx.head.as_ref() == Some(&self.own.0) && cx.now >= self.own_lacks.1 + 10_000.0 {
            self.look_at_own(cx, r);
        }
        // A tab that stopped leading finishes its upload, and may read an older revision from Drive after the leader has
        // named the current one. It never polls, so nothing else would put it right. With the same strokes in both, this tab
        // may be the one that knows the newer revision.
        if !cx.leader && self.st == St::Idle && cx.head.as_ref() != Some(&cx.tabs_head) {
            let ours = cx.head.as_ref().and_then(|h| cx.known(h));
            if cx.known(&cx.tabs_head).is_some_and(|said| ours.is_some_and(|vv| said.covers(vv) && !vv.covers(said))) {
                cx.see_head(&cx.tabs_head.clone());
            }
        }
        // The version vector says nothing about images. Until a poll brings the list of the head's writer, nobody knows,
        // also when no head is known yet, as after opening without a connection
        // (in another tab: until the leader has said it).
        let asked = cx.leader || cx.head.as_ref() != Some(&cx.tabs_head);
        let unsure = asked && cx.can_edit && cx.head.as_ref().is_none_or(|h| h.is_empty() || *h != self.own.0) && !Self::described(cx) && !r.held_attached().is_empty();
        if unsure && !cx.export_unsure && cx.leader {
            cx.poll_now();
            cx.wake(cx.now);
        }
        cx.export_unsure = unsure;
        let pending = self.needed(cx, r) || (cx.head_unknown() && cx.can_edit);
        if self.needed(cx, r) {
            self.pending_since.get_or_insert(cx.now);
        } else {
            self.pending_since = None;
            if self.st == St::Idle && matches!(cx.status.export, ExportPhase::Failed { .. }) {
                cx.status.export = ExportPhase::Idle; // another device's PDF made up for our failure
            }
        }
        if cx.leader && cx.polled && cx.can_edit && pending != cx.stored.export_pending {
            cx.persist(SyncRecord::Flags { relay_pending: None, export_pending: Some(pending), created: None });
        }
        if !cx.leader && cx.head.is_some() && pending != cx.stored.export_pending {
            cx.mirror(SyncRecord::Flags { relay_pending: None, export_pending: Some(pending), created: None });
        }
        let sum = vv_sum(r.version_vector());
        if sum > self.seen {
            self.remote_at = cx.now;
        }
        self.seen = sum;
        match self.st.clone() {
            St::Build(job) => {
                if let Some((j, out)) = cx.export.built.take() {
                    if j != job {
                        return;
                    }
                    cx.export.build = None;
                    match out {
                        Some((pdf, vv)) => {
                            cx.export.upload = Some(pdf);
                            self.vv = vv;
                            // The PDF shows the document of a later moment. If images came, went or were shown again since
                            // `build`, nobody knows which of them it has, and the next writer trusts what is said about it.
                            if self.held != sorted(r.held_attached()) || self.gone != sorted(r.missing_attached()) {
                                cx.export.upload = None;
                                self.loops += 1;
                                if self.loops > LOOPS {
                                    self.loops = 0;
                                    self.retry_at = cx.now + LOOP_PAUSE_MS;
                                    cx.wake(self.retry_at);
                                    return self.idle(cx);
                                }
                                if self.unread(cx, r) {
                                    return self.idle(cx); // `decide` reads the head first: what is missing now may be in it
                                }
                                return self.build(cx, r);
                            }
                            self.check(cx);
                        }
                        None => self.fail(cx, "build"),
                    }
                }
            }
            St::Merge { job, head, exact } => {
                if let Some((j, vv)) = cx.export.merged.take() {
                    if j != job {
                        return;
                    }
                    cx.export.merge = None;
                    match vv {
                        Some(vv) if !exact && self.unlisted <= UNLISTED_MAX * (2 - vv.is_empty() as u32) && (Self::another(cx, &head, &vv) || Self::another_same(cx, &head, &vv, r)) => {
                            self.read_again(cx); // merged, but it is not what this revision holds
                        }
                        Some(vv) => {
                            self.unlisted = 0;
                            let complete = vv.covers(r.version_vector());
                            cx.persist(SyncRecord::KnownExport { head: head.clone(), vv });
                            cx.need_export = false;
                            self.wanted_at = None;
                            for h in r.missing_attached().into_iter().filter(|_| complete) {
                                match self.absent.iter_mut().find(|a| a.0 == h) {
                                    Some(a) => a.1 = a.1.saturating_add(1),
                                    None => self.absent.push((h, 1)),
                                }
                            }
                            self.looked = Default::default();
                            self.read = head.clone();
                            self.not_there = r.missing_attached();
                            if complete || self.behind >= 5 {
                                (self.searched, self.behind) = (head, 0);
                            } else {
                                self.behind += 1;
                            }
                            self.seen = vv_sum(r.version_vector());
                            if self.why == Why::Export {
                                // Merged: build again on the new head (counts as a loop, §14.2).
                                if cx.mode != Mode::Alone && !cx.export.force && !self.leaving && !r.missing_visible().is_empty() {
                                    self.idle(cx); // `decide` waits for the device that has the image
                                } else if self.unread(cx, r) {
                                    self.idle(cx); // the head changed during the download: `decide` reads it too
                                } else {
                                    self.build(cx, r);
                                }
                            } else {
                                self.idle(cx);
                            }
                        }
                        None => self.fail(cx, "merge"),
                    }
                }
            }
            St::Idle => self.decide(cx, r),
            _ => {}
        }
    }
}
