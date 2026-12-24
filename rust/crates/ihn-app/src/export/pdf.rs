//! Export job planning and the export-worker export role (ARCHITECTURE §8.2, §4.5). Owned by W5.4.
//!
//! [`start`] builds the PDF of the open document: the worker encodes bullet paper, the editor encodes SVG backgrounds (JPEG 0.85 of 5.18.0's
//! template canvas at the export scale), every blob the PDF needs is posted to the export worker, then the snapshot
//! and the page plan. The worker's instance of this module ([`worker`]) builds the file ([`super::assemble`]).
//!
//! [`rebuild`] restores a source PDF this device lacks from the latest export (§4.5): the worker copies the export's
//! pages that carry it, strips `/IHN6Ink`, and fills the other page numbers with blank pages, so page `n` of the
//! rebuilt blob is page `n` of the source (no remap table is needed to render it).
// v5: app-v5.js:buildPdfBlobWithPdfLib (template JPEG cache, page plan, metadata) / buildPdfBlob

use super::assemble::{self, BG_IMAGE, BG_PDF, BG_TEMPLATE, BG_WHITE};
use crate::abi::{chan, fam, fx, Event, Io};
use crate::app::{worker_role, Mod};
use crate::doc::open::{self, pdf as pdfjs, Kind};
use crate::doc::{backgrounds, session};
use crate::drive::revisions;
use crate::editor::pages;
use crate::shell::fx::{self as sfx, deflate_flag, Src};
use crate::store::sv::hex;
use crate::{App, Host};
use ihn_core::codec::{b64_decode, Reader, Writer};
use ihn_core::doc::Doc;
use ihn_core::id::Hash;
use ihn_core::jsmath;
use ihn_core::op::{Background, Body, Template};
use ihn_core::render::cmd::{Cmds, Surf};
use ihn_core::render::template::Templates;
use ihn_core::snapshot::EncodedSnapshot;
use ihn_core::stamp::VersionVector;

/// Worker ops of the export role.
mod op {
    /// main → worker: `[u32 job][u32 key]`, obj = a Blob the job uses.
    pub const BLOB: u8 = 1;
    /// main → worker: `[u32 job]` + request plan + snapshot (→ [`super::worker`]).
    pub const BUILD: u8 = 2;
    /// worker → main: `[u32 job][u8 ok]` + the PDF length (obj = Blob), or an error text.
    pub const BUILT: u8 = 4;
    /// main → worker: `[u32 job]` + rebuild plan ([`super::rebuild_plan`]), obj = the export.
    pub const REBUILD: u8 = 5;
    /// worker → main: `[u32 job][u8 ok]`, obj = the rebuilt source Blob.
    pub const REBUILT: u8 = 6;
    /// main → worker JS: retire an obsolete automatic build, including any queued blobs.
    pub const CANCEL: u8 = 8;
    /// main → worker: [key, width, height] as u32s. Render and keep the JPEG with this job.
    pub const PAPER: u8 = 9;
    /// worker → main: [u8 ok][u32 key]. Failure requests the same drawing on the document canvas.
    pub const PAPER_DONE: u8 = 10;
    /// worker JS → worker Rust: is this module as new as the script? Answered with `fx::WORKER_LOCAL`; the module of
    /// a page opened before 6.3 is silent and the worker loads the current one.
    pub const HELLO: u8 = 11;
}

/// A page number of a rebuilt source that no exported page carries: a blank A4 page (nothing shows it).
const BLANK_PT: (f64, f64) = (595.28, 841.89);

/// 5.18.0 export overlay scales: `options.highQuality ? min(3.5, CANVAS_SCALE * 1.75) : 2.5`.
const SCALE_STD: f64 = 2.5;
const SCALE_HQ: f64 = 3.5;
const TEMPLATE_JPEG_QUALITY: f64 = 0.85;

/// Who asked for a build; the result goes back to it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Purpose {
    /// The sync engine's export desk (`core.export.build = Some(job)`).
    Desk(u32),
    /// The first upload of a document created on this device.
    Create,
    /// Export to the user of a document that is not in Drive (high quality).
    User,
}

/// The finished PDF and the version vector it holds.
pub struct PdfBlob {
    pub id: u32,
    pub size: usize,
    pub vv: VersionVector,
}
pub type Built = Option<PdfBlob>;

struct Job {
    id: u32,
    purpose: Purpose,
    vv: VersionVector,
    /// Template JPEGs being encoded: `(request, key, template canvas)`.
    tpl_wait: Vec<(u32, u32, Surf)>,
    /// Worker encodes in flight: (key, width, height), retained for the compatibility path.
    paper_wait: Vec<(u32, u32, u32)>,
    /// The `BUILD` payload, posted once every template JPEG is in the worker.
    build: Vec<u8>,
    /// Images whose bytes are being compared with their hash, before there is a plan: `(request, hash, blob)`.
    checks: Vec<(u32, Hash, u32)>,
    damaged: Vec<Hash>,
}

struct Rebuild {
    hashes: Vec<Hash>,
    media: u32,
    blob: u32,
    pdf_req: u32,
    pdf: u32,
    keywords: String,
    inflate_req: u32,
    /// `(hash, request)` of the sources the export has as attachments (`assemble::build`: unreadable ones).
    fetching: Vec<(Hash, u32)>,
    /// `(hash, worker job)` of the rebuilds posted.
    posted: Vec<(Hash, u32)>,
}

/// This module's state, stored in `App::st`.
#[derive(Default)]
pub struct State {
    /// v5 `buildPdfBlobWithPdfLib.templateJpegCache`: the JPEG blob of each template canvas, reused by the next
    /// exports while the canvas stays in the template cache (5.18.0 keys a WeakMap by the canvas).
    tpl_jpegs: Vec<(Surf, u32)>,
    job: Option<Job>,
    queue: Vec<Purpose>,
    next: u32,
    rebuild: Option<Rebuild>,
    /// Heads whose rebuild already ran (a head is tried once per session).
    rebuilt_heads: Vec<(String, u8)>,
    /// Images of the open document whose blob has the bytes of its hash.
    whole: Vec<(Hash, u32)>,
    /// Those that did not: what Drive has instead is used as it is.
    replaced: Vec<Hash>,
    /// Test: `(purpose, ok, size)` of the finished builds.
    log: Vec<(String, bool, usize)>,
}

/// A source is missing: it is looked for in the latest export.
const T_MISSING: u32 = crate::tag(Mod::ExportPdf, 1);
/// The worker owes a file.
const T_LIMIT: u32 = crate::tag(Mod::ExportPdf, 2);
/// A worker that answers nothing for this long is stopped: the largest files take seconds.
const LIMIT_MS: f64 = 120_000.0;
/// Attempts to rebuild sources from one revision when a download or the worker fails.
const REBUILD_TRIES: u8 = 3;

/// `doc::backgrounds` lists a source that this device lacks. The next task looks for it: no other change of the
/// session may follow.
pub fn source_missing(app: &mut App, host: &mut dyn Host) { app.sched.timer(host.out(), T_MISSING, 0.0); }

fn post(app: &mut App, host: &mut dyn Host, obj: u32, bytes: &[u8]) { crate::doc::v5open::worker_send(app, host, obj, bytes) }

fn header(w: &mut Writer, o: u8, job: u32) {
    w.u8(worker_role::EXPORT);
    w.u8(o);
    w.u32(job);
}

pub fn busy(app: &App) -> bool { app.st.export_pdf.job.is_some() || !app.st.export_pdf.queue.is_empty() }

/// History and PDF jobs share the same worker, including background source rebuilds.
pub(crate) fn using_worker(app: &App) -> bool { busy(app) || app.st.export_pdf.rebuild.is_some() }

/// Starts (or queues) a build of the open document for `purpose`. One build runs at a time.
pub fn start(app: &mut App, host: &mut dyn Host, purpose: Purpose) {
    let st = &mut app.st.export_pdf;
    if st.job.as_ref().is_some_and(|j| j.purpose == purpose) || st.queue.contains(&purpose) {
        return;
    }
    if st.job.is_some() {
        st.queue.push(purpose);
        return;
    }
    begin(app, host, purpose);
}

/// The sync engine withdraws its build on contact, before an upload starts.
/// Drop its pending plan immediately and tell both the worker and the host
/// to discard the result. Import, creation and explicit download jobs do
/// not belong to the desk. A late template callback releases its own blob.
pub fn reconcile_desk(app: &mut App, host: &mut dyn Host, wanted: Option<u32>) {
    let st = &mut app.st.export_pdf;
    let stale = |p| matches!(p, Purpose::Desk(job) if Some(job) != wanted);
    st.queue.retain(|p| !stale(*p));
    let Some(j) = st.job.take_if(|j| stale(j.purpose)) else { return };
    // A worker cannot read CANCEL while synchronous PDF generation is
    // running. Stop that CPU work at contact unless an import or source
    // rebuild shares the instance. Those must be allowed to finish.
    if st.rebuild.is_some() || !crate::doc::v5open::interrupt_worker(app, host) {
        let mut w = Writer::default();
        header(&mut w, op::CANCEL, j.id);
        post(app, host, 0, &w.buf);
    }
    start_next(app, host);
}

/// Version-snapshot assets attached to an export at most (newest first).
pub(crate) const VERSION_ASSETS: usize = 48;

/// A key per distinct blob of the plan.
#[derive(Default)]
struct Keys {
    assets: Vec<(Hash, u32)>,
    templates: Vec<(Template, u32, u32, u32)>,
    next: u32,
}

/// The images attached to an export: those on its pages, and the newest timeline snapshots with their delta bases
/// (SYNC §14.6). Rust does not know blob sizes, so 5.18.0's 3.5 MB `IH_VERSIONS` budget is a count here (NOTES-W6.1).
fn attached(doc: &Doc) -> Vec<Hash> {
    let items = doc.items.values().filter(|i| i.is_live()).filter_map(|i| if let Body::Image { asset, .. } = i.body.v { Some(asset) } else { None });
    let papers = doc.pages.values().filter(|p| !p.deleted.v).filter_map(|p| if let Background::Custom { asset } = p.background.v { Some(asset) } else { None });
    let mut images: Vec<Hash> = Vec::new();
    for h in items.chain(papers).chain(ihn_core::history::needed_assets(doc).into_iter().take(VERSION_ASSETS)) {
        if !images.contains(&h) {
            images.push(h);
        }
    }
    images
}

/// An automatic export replaces the PDF in Drive, which may have the only good copy of an image that is damaged here.
/// True when there is something to compare first.
fn check(app: &mut App, host: &mut dyn Host, purpose: Purpose) -> bool {
    let (Some(s), Purpose::Desk(_)) = (session::get(app), purpose) else { return false };
    let st = &app.st.export_pdf;
    let new: Vec<(Hash, u32)> = attached(&s.doc)
        .into_iter()
        .filter_map(|h| Some((h, s.asset_blob(&h)?)))
        .filter(|a| !st.whole.contains(a) && !st.replaced.contains(&a.0))
        .collect();
    if new.is_empty() {
        return false;
    }
    let checks: Vec<_> = new.into_iter().map(|(h, blob)| (app.req(Mod::ExportPdf), h, blob)).collect();
    for c in &checks {
        sfx::digest(host.out(), c.0, Src::blob(c.2));
    }
    let st = &mut app.st.export_pdf;
    st.next += 1;
    st.job = Some(Job { id: st.next, purpose, vv: VersionVector::default(), tpl_wait: Vec::new(), paper_wait: Vec::new(), build: Vec::new(), checks, damaged: Vec::new() });
    true
}

fn checked(app: &mut App, host: &mut dyn Host, io: &Io) -> bool {
    let st = &mut app.st.export_pdf;
    let Some(j) = st.job.as_mut() else { return false };
    let Some(at) = j.checks.iter().position(|c| c.0 == io.req) else { return false };
    let (_, hash, blob) = j.checks.swap_remove(at);
    if io.status >= 0 && io.data == hash {
        st.whole.push((hash, blob));
    } else {
        j.damaged.push(hash);
    }
    if !j.checks.is_empty() {
        return true;
    }
    let Some(j) = st.job.take() else { return true };
    if j.damaged.is_empty() {
        begin(app, host, j.purpose);
        return true;
    }
    st.replaced.extend(&j.damaged);
    for &h in &j.damaged {
        host.log(2, &format!("export: the stored bytes of image {} are damaged", hex(&h)));
        session::asset_damaged(app, host, h);
    }
    finish(app, host, j.purpose, None, "an image is damaged on this device".into());
    true
}

fn begin(app: &mut App, host: &mut dyn Host, purpose: Purpose) {
    if check(app, host, purpose) {
        return;
    }
    let Some(s) = session::get(app) else { return finish(app, host, purpose, None, String::new()) };
    let scale = if purpose == Purpose::User { SCALE_HQ } else { SCALE_STD };
    let doc = &s.doc;
    let mut keys = Keys::default();
    let mut blobs: Vec<(u32, u32)> = Vec::new();
    let mut plan = Writer::default();
    let job_id = app.st.export_pdf.next + 1;
    header(&mut plan, op::BUILD, job_id);
    let order = doc.order();
    plan.u32(order.len() as u32);
    let mut missing: Vec<Hash> = Vec::new();
    let asset_key = |keys: &mut Keys, blobs: &mut Vec<(u32, u32)>, h: Hash| -> Option<u32> {
        if let Some(k) = keys.assets.iter().find(|a| a.0 == h) {
            return Some(k.1);
        }
        let blob = s.asset_blob(&h)?;
        keys.next += 1;
        keys.assets.push((h, keys.next));
        blobs.push((keys.next, blob));
        Some(keys.next)
    };
    for &id in order {
        let Some(page) = doc.pages.get(&id) else { continue };
        let (w, h) = page.size.v;
        plan.raw(&id.0.to_le_bytes());
        plan.f64(w as f64);
        plan.f64(h as f64);
        let (bg, key, src) = match page.background.v {
            Background::Pdf { asset, page: n } => match asset_key(&mut keys, &mut blobs, asset) {
                Some(k) => (BG_PDF, k, n),
                None => {
                    missing.push(asset);
                    (BG_WHITE, 0, 0)
                }
            },
            Background::Custom { asset } => match asset_key(&mut keys, &mut blobs, asset) {
                Some(k) => (BG_IMAGE, k, 0),
                None => (BG_WHITE, 0, 0),
            },
            Background::Template => {
                let kind = page.template.v;
                let (tw, th) = (jsmath::round(w as f64 * scale).max(1.0) as u32, jsmath::round(h as f64 * scale).max(1.0) as u32);
                let key = match keys.templates.iter().find(|t| (t.0, t.1, t.2) == (kind, tw, th)) {
                    Some(t) => t.3,
                    None => {
                        keys.next += 1;
                        keys.templates.push((kind, tw, th, keys.next));
                        keys.next
                    }
                };
                (BG_TEMPLATE, key, 0)
            }
        };
        plan.u8(bg);
        plan.u32(key);
        plan.u32(src);
    }
    // Image assets: drawn on their pages and attached (`IHN6-<hex>`, ARCHITECTURE §8.2).
    let mut attach = Vec::new();
    for h in attached(doc) {
        if let Some(k) = asset_key(&mut keys, &mut blobs, h) {
            attach.push((h, k));
        }
    }
    let assets = keys.assets.clone();
    plan.u32(assets.len() as u32);
    for (h, k) in &assets {
        plan.raw(h);
        plan.u32(*k);
    }
    plan.u32(attach.len() as u32);
    for (h, k) in &attach {
        plan.str(&format!("IHN6-{}", hex(h)));
        plan.u32(*k);
    }
    let vv = doc.vv.clone();
    if !missing.is_empty() {
        // A PDF page whose source this device lacks: it is rebuilt from the latest export first.
        finish(app, host, purpose, None, "a PDF background source is missing".into());
        return rebuild(app, host, missing);
    }
    s.write_snapshot(&mut plan);
    let st = &mut app.st.export_pdf;
    st.next = job_id;
    st.job = Some(Job { id: job_id, purpose, vv, tpl_wait: Vec::new(), paper_wait: Vec::new(), build: plan.buf, checks: Vec::new(), damaged: Vec::new() });
    for (key, blob) in blobs {
        send_blob(app, host, job_id, key, blob);
    }
    // v5: drawTemplateBackground(null, w, h, 1, kind) → canvasToBlobSafe(tplCanvas, 'image/jpeg', 0.85), the
    // encoding cached per template canvas across consecutive saves.
    let stale = pages::with_gfx(app, |app, g| {
        let st = &mut app.st.export_pdf;
        let (keep, stale): (Vec<_>, Vec<_>) = st.tpl_jpegs.drain(..).partition(|e| g.tpl.holds(e.0));
        st.tpl_jpegs = keep;
        stale
    });
    for (_, blob) in stale {
        host.out().obj_release(blob);
    }
    for (kind, tw, th, key) in keys.templates {
        if kind == Template::Default {
            let mut w = Writer::default();
            header(&mut w, op::PAPER, job_id);
            w.u32(key);
            w.u32(tw);
            w.u32(th);
            app.st.export_pdf.job.as_mut().unwrap().paper_wait.push((key, tw, th));
            post(app, host, 0, &w.buf);
        } else {
            editor_template(app, host, kind, key, tw, th);
        }
    }
    maybe_build(app, host);
}

// SVGs use the editor's decoded images. Also used if OffscreenCanvas or worker JPEG encoding is unavailable.
fn editor_template(app: &mut App, host: &mut dyn Host, kind: Template, key: u32, tw: u32, th: u32) {
    let surf = pages::with_gfx(app, |_, g| {
        g.tpl.draw(&mut g.cmds, None, tw, th, kind);
        g.tpl.cached(kind, tw, th)
    });
    let Some(surf) = surf else { return };
    let Some(job) = app.st.export_pdf.job.as_ref() else { return };
    if let Some(&(_, blob)) = app.st.export_pdf.tpl_jpegs.iter().find(|e| e.0 == surf) {
        send_blob(app, host, job.id, key, blob);
        return;
    }
    let req = app.req(Mod::ExportPdf);
    app.st.export_pdf.job.as_mut().unwrap().tpl_wait.push((req, key, surf));
    pages::with_gfx(app, |_, g| g.cmds.to_blob(surf, req, "image/jpeg", TEMPLATE_JPEG_QUALITY));
    pages::flush(app, host);
}

fn send_blob(app: &mut App, host: &mut dyn Host, job: u32, key: u32, blob: u32) {
    let mut w = Writer::default();
    header(&mut w, op::BLOB, job);
    w.u32(key);
    post(app, host, blob, &w.buf);
}

fn maybe_build(app: &mut App, host: &mut dyn Host) {
    let Some(j) = app.st.export_pdf.job.as_mut().filter(|j| j.paper_wait.is_empty() && j.tpl_wait.is_empty() && !j.build.is_empty()) else { return };
    let bytes = std::mem::take(&mut j.build);
    post(app, host, 0, &bytes);
    app.sched.timer(host.out(), T_LIMIT, LIMIT_MS);
}

fn template_done(app: &mut App, host: &mut dyn Host, io: &Io) -> bool {
    let Some(j) = app.st.export_pdf.job.as_mut() else { return false };
    let Some(at) = j.tpl_wait.iter().position(|t| t.0 == io.req) else { return false };
    let (_, key, surf) = j.tpl_wait.swap_remove(at);
    let id = j.id;
    if io.obj != 0 {
        app.st.export_pdf.tpl_jpegs.push((surf, io.obj));
        send_blob(app, host, id, key, io.obj);
    }
    // A template that failed to encode leaves a white page (5.18.0 warns and continues).
    maybe_build(app, host);
    true
}

fn finish(app: &mut App, host: &mut dyn Host, purpose: Purpose, out: Built, error: String) {
    let size = out.as_ref().map_or(0, |o| o.size);
    app.st.export_pdf.log.push((format!("{purpose:?}"), out.is_some(), size));
    if out.is_none() {
        host.log(2, &format!("export: build failed: {error}"));
    }
    match purpose {
        Purpose::Desk(_) | Purpose::Create => super::upload::built(app, host, purpose, out),
        Purpose::User => super::user::built(app, host, out),
    }
    start_next(app, host);
}

fn start_next(app: &mut App, host: &mut dyn Host) {
    if app.st.export_pdf.job.is_none() && !app.st.export_pdf.queue.is_empty() {
        let next = app.st.export_pdf.queue.remove(0);
        begin(app, host, next);
    }
}

fn worker_msg(app: &mut App, host: &mut dyn Host, obj: u32, data: &[u8]) -> bool {
    let mut r = Reader::new(data);
    let (Some(worker_role::EXPORT), Some(o), Some(job)) = (r.u8(), r.u8(), r.u32()) else { return false };
    match o {
        op::PAPER_DONE => {
            let Some(j) = app.st.export_pdf.job.as_mut().filter(|j| j.id == job) else { return true };
            let (Some(ok), Some(key)) = (r.u8(), r.u32()) else { return true };
            let Some(i) = j.paper_wait.iter().position(|t| t.0 == key) else { return true };
            let (_, tw, th) = j.paper_wait.swap_remove(i);
            if ok != 1 {
                editor_template(app, host, Template::Default, key, tw, th);
            }
            maybe_build(app, host);
        }
        op::BUILT => {
            let Some(j) = app.st.export_pdf.job.take_if(|j| j.id == job) else {
                host.out().obj_release(obj);
                return true;
            };
            let ok = r.u8() == Some(1);
            let size = if ok { r.u32().unwrap_or(0) as usize } else { 0 };
            if obj != 0 && size != 0 && r.buf.is_empty() {
                let pdf = PdfBlob { id: obj, size, vv: j.vv };
                finish(app, host, j.purpose, Some(pdf), String::new());
            } else {
                host.out().obj_release(obj);
                let error = if ok { "invalid PDF worker response".into() } else { String::from_utf8_lossy(r.buf).into_owned() };
                finish(app, host, j.purpose, None, error);
            }
        }
        op::REBUILT => rebuilt(app, host, job, r.u8() == Some(1), obj),
        _ => {}
    }
    true
}

/// The worker died: the running build fails (the desk retries with backoff).
fn worker_failed(app: &mut App, host: &mut dyn Host) {
    if let Some(j) = app.st.export_pdf.job.take() {
        finish(app, host, j.purpose, None, "worker".into());
    }
    if app.st.export_pdf.rebuild.as_ref().is_some_and(|rb| !rb.posted.is_empty()) {
        rebuild_failed(app, host);
    }
}

/// Nothing came back for [`LIMIT_MS`]: the worker goes, and what it owed is done again by a new one.
fn worker_silent(app: &mut App, host: &mut dyn Host) {
    let st = &app.st.export_pdf;
    let owed = st.job.as_ref().is_some_and(|j| j.build.is_empty()) || st.rebuild.as_ref().is_some_and(|rb| !rb.posted.is_empty());
    if owed && crate::doc::v5open::interrupt_worker(app, host) {
        worker_failed(app, host);
    }
}

// ---- the worker's instance ----------------------------------------------------------------------------------------

/// Export-worker entry for this role (`ihn_worker`, first payload byte = `app::worker_role`); runs in the
/// worker's own instance of the module.
pub fn worker(host: &mut dyn Host, msg: &[u8]) {
    let mut r = Reader::new(msg);
    let (Some(o), Some(job)) = (r.u8(), r.u32()) else { return };
    let mut w = Writer::default();
    match o {
        op::BUILD => {
            header(&mut w, op::BUILT, job);
            match assemble::build(host, r.buf) {
                Ok(size) => {
                    w.u8(1);
                    w.u32(size as u32);
                    assemble::post_file(host, assemble::PDF, &w.buf);
                }
                Err(e) => {
                    w.u8(0);
                    w.raw(e.as_bytes());
                    assemble::post(host, &w);
                }
            }
        }
        op::REBUILD => {
            header(&mut w, op::REBUILT, job);
            match assemble::rebuild(host, r.buf) {
                Ok(_) => {
                    w.u8(1);
                    assemble::post_file(host, assemble::PDF, &w.buf);
                }
                Err(e) => {
                    host.log(2, &format!("export: source rebuild failed: {e}"));
                    w.u8(0);
                    assemble::post(host, &w);
                }
            }
        }
        op::PAPER => {
            let (Some(key), Some(tw), Some(th)) = (r.u32(), r.u32(), r.u32()) else { return };
            let mut cmds = Cmds::new();
            let surf = Templates::new(0, 0).bullet(&mut cmds, tw, th);
            cmds.to_blob(surf, key, "image/jpeg", TEMPLATE_JPEG_QUALITY);
            w.bytes(&cmds.take());
            local(host, &w.buf);
        }
        op::HELLO => local(host, &[1]),
        _ => {}
    }
}

/// An answer for the worker's own JS.
fn local(host: &mut dyn Host, bytes: &[u8]) {
    let w = &mut host.out().w;
    let m = w.rec(fam::FX, fx::WORKER_LOCAL);
    w.raw(bytes);
    w.end(m);
}

// ---- source rebuild (ARCHITECTURE §4.5) -----------------------------------------------------------------------------

/// Sources the background renderer could not find: download the latest export and rebuild them from it.
fn rebuild(app: &mut App, host: &mut dyn Host, extra: Vec<Hash>) {
    if app.st.export_pdf.rebuild.is_some() {
        return;
    }
    let Some(s) = session::get(app) else { return };
    let head = s.record.last_export.as_ref().map(|l| l.head.clone()).or_else(|| s.record.exports.last().map(|e| e.0.clone())).unwrap_or_default();
    if head.is_empty() || app.st.export_pdf.rebuilt_heads.iter().any(|h| h.0 == head && h.1 >= REBUILD_TRIES) || !s.record.flags.created {
        return;
    }
    let mut hashes = backgrounds::take_missing(app);
    for h in extra {
        if !hashes.contains(&h) {
            hashes.push(h);
        }
    }
    if hashes.is_empty() {
        return;
    }
    // Once, unless `rebuild_failed` takes some of it back. The current revision is the last of the list.
    let heads = &mut app.st.export_pdf.rebuilt_heads;
    let failed = heads.iter().position(|h| h.0 == head).map_or(0, |at| heads.remove(at).1);
    heads.push((head, failed + REBUILD_TRIES));
    let doc = session::doc_id(app).to_string();
    let key = session::get(app).map_or(String::new(), |s| s.record.drive_meta.get("resourceKey").text());
    let media = revisions::download(app, host, Mod::ExportPdf, &doc, &key);
    app.st.export_pdf.rebuild = Some(Rebuild { hashes, media, blob: 0, pdf_req: 0, pdf: 0, keywords: String::new(), inflate_req: 0, fetching: Vec::new(), posted: Vec::new() });
}

/// The download or the worker failed, not the file: the sources stay wanted and the revision may be tried again.
fn rebuild_failed(app: &mut App, host: &mut dyn Host) {
    let Some(rb) = app.st.export_pdf.rebuild.take() else { return };
    if let Some(h) = app.st.export_pdf.rebuilt_heads.last_mut() {
        h.1 -= REBUILD_TRIES - 1;
    }
    backgrounds::still_missing(app, &rb.hashes);
    end_rebuild(host, rb);
    app.sched.timer(host.out(), T_MISSING, 5000.0);
}

fn end_rebuild(host: &mut dyn Host, rb: Rebuild) {
    if rb.pdf != 0 {
        pdfjs::close(host.out(), rb.pdf);
    }
    host.out().obj_release(rb.blob);
}

fn rebuild_io(app: &mut App, host: &mut dyn Host, io: &Io) -> bool {
    let Some(rb) = app.st.export_pdf.rebuild.as_mut() else { return false };
    if io.req == rb.media {
        rb.media = 0;
        if io.status < 0 || io.obj == 0 || !(200..300).contains(&io.status) {
            host.out().obj_release(io.obj);
            rebuild_failed(app, host);
            return true;
        }
        rb.blob = io.obj;
        let req = app.req(Mod::ExportPdf);
        let rb = app.st.export_pdf.rebuild.as_mut().unwrap();
        rb.pdf_req = req;
        pdfjs::open(host.out(), req, rb.blob);
    } else if io.req == rb.pdf_req {
        rb.pdf_req = 0;
        let opened = (io.status >= 0).then(|| pdfjs::Opened::parse(io.data)).flatten();
        rb.pdf = io.obj;
        let payload = opened.as_ref().map(|o| open::classify(&o.keywords)).filter(|c| c.0 == Kind::V6).and_then(|c| b64_decode(c.1.as_bytes()));
        let Some(bytes) = payload else {
            let rb = app.st.export_pdf.rebuild.take().unwrap();
            end_rebuild(host, rb);
            return true;
        };
        let names = opened.map(|o| o.attachments).unwrap_or_default();
        let mut rb = app.st.export_pdf.rebuild.take().unwrap();
        rb.keywords.clear();
        rb.hashes.retain(|h| {
            let name = format!("IHN6-{}", hex(h));
            let there = names.iter().any(|n| n.0 == name);
            if there {
                let req = app.req(Mod::ExportPdf);
                pdfjs::attachment(host.out(), req, rb.pdf, &name);
                rb.fetching.push((*h, req));
            }
            !there
        });
        if rb.hashes.is_empty() {
            app.st.export_pdf.rebuild = Some(rb);
            return true;
        }
        let req = app.req(Mod::ExportPdf);
        rb.inflate_req = req;
        app.st.export_pdf.rebuild = Some(rb);
        sfx::deflate(host.out(), req, deflate_flag::INFLATE | deflate_flag::ZLIB, Src::Bytes(&bytes));
    } else if io.req == rb.inflate_req {
        rb.inflate_req = 0;
        let doc = (io.status >= 0).then(|| EncodedSnapshot(io.data.to_vec()).decode().ok()).flatten();
        let mut rb = app.st.export_pdf.rebuild.take().unwrap();
        if let Some(doc) = doc {
            for h in rb.hashes.clone() {
                let pages = carried(&doc, &h);
                if pages.is_empty() {
                    continue;
                }
                app.st.export_pdf.next += 1;
                let job = app.st.export_pdf.next;
                let mut w = Writer::default();
                header(&mut w, op::REBUILD, job);
                rebuild_plan(&mut w, &pages);
                post(app, host, rb.blob, &w.buf);
                rb.posted.push((h, job));
                app.sched.timer(host.out(), T_LIMIT, LIMIT_MS);
            }
        }
        app.st.export_pdf.rebuild = Some(rb);
        rebuild_done(app, host);
    } else if let Some(at) = rb.fetching.iter().position(|f| f.1 == io.req) {
        let (hash, _) = rb.fetching.swap_remove(at);
        if io.status >= 0 && io.obj != 0 {
            let size = Reader::new(io.data).f64().unwrap_or(0.0);
            session::put_asset(app, host, hash, io.obj, "application/pdf", size);
            backgrounds::asset_arrived(app, host, hash);
        } else {
            host.out().obj_release(io.obj);
        }
        rebuild_done(app, host);
    } else {
        return false;
    }
    true
}

/// Ends the rebuild when nothing of it is on its way.
fn rebuild_done(app: &mut App, host: &mut dyn Host) {
    let st = &mut app.st.export_pdf;
    if let Some(rb) = st.rebuild.take_if(|rb| rb.posted.is_empty() && rb.fetching.is_empty() && rb.inflate_req == 0) {
        end_rebuild(host, rb);
        // Listed while this one ran.
        source_missing(app, host);
    }
}

/// `[u32 max][f64 w][f64 h][str ink call][u32 n × (u32 source page, u32 export page 0-based)]`: the worker copies
/// the listed export pages it has (in this order: each source page once, at its first appearance, carried by the
/// last export page that holds it) with the ink removed, as page numbers `1..=max`; a number
/// without a copy is a blank `w × h` pt page.
///
/// This layout and that of [`plan`] are read by workers of other releases: a tab that is open during a release starts
/// the newest `host/export-worker.js`. Never change them under the same `op`.
fn rebuild_plan(w: &mut Writer, carried: &[(u32, u32)]) {
    let mut pairs: Vec<(u32, u32)> = Vec::new();
    for &(at, src) in carried {
        match pairs.iter_mut().find(|p| p.0 == src) {
            Some(p) => p.1 = at,
            None => pairs.push((src, at)),
        }
    }
    w.u32(pairs.iter().map(|p| p.0).max().unwrap_or(0));
    w.f64(BLANK_PT.0);
    w.f64(BLANK_PT.1);
    w.str(assemble::INK.call);
    w.u32(pairs.len() as u32);
    for (src, at) in pairs {
        w.u32(src);
        w.u32(at);
    }
}

/// `(position in the export, source page)` of the exported pages that carry source `h`.
fn carried(doc: &Doc, h: &Hash) -> Vec<(u32, u32)> {
    doc.order()
        .iter()
        .enumerate()
        .filter_map(|(at, id)| match doc.pages.get(id)?.background.v {
            Background::Pdf { asset, page } if asset == *h => Some((at as u32, page)),
            _ => None,
        })
        .collect()
}

fn rebuilt(app: &mut App, host: &mut dyn Host, job: u32, ok: bool, obj: u32) {
    let Some(rb) = app.st.export_pdf.rebuild.as_mut() else { return host.out().obj_release(obj) };
    let Some(at) = rb.posted.iter().position(|p| p.1 == job) else { return host.out().obj_release(obj) };
    let (hash, _) = rb.posted.swap_remove(at);
    if ok && obj != 0 {
        session::put_asset(app, host, hash, obj, "application/pdf", 0.0);
        backgrounds::asset_arrived(app, host, hash);
    } else {
        host.out().obj_release(obj);
    }
    rebuild_done(app, host);
}

/// Called once at boot, in `app::MODULES` order, after the `Ui` table is bound.
pub fn init(_app: &mut App, _host: &mut dyn Host) {}

/// Events addressed to this module (ids made with `abi::tag`) and broadcasts (`Life`, `Msg`). Returns `abi::ret` bits.
pub fn event(app: &mut App, host: &mut dyn Host, event: &Event) -> u32 {
    match *event {
        Event::Io(io) => {
            if !template_done(app, host, &io) && !checked(app, host, &io) && !rebuild_io(app, host, &io) {
                host.out().obj_release(io.obj);
            }
        }
        Event::Msg(m) if m.chan == chan::WORKER => {
            worker_msg(app, host, m.obj, m.data);
        }
        Event::Msg(m) if m.chan == chan::WORKER_ERROR => worker_failed(app, host),
        Event::Timer(T_MISSING) => rebuild(app, host, Vec::new()),
        Event::Timer(T_LIMIT) => worker_silent(app, host),
        Event::Msg(m) if m.chan == session::sig::STATE || m.chan == session::sig::CHANGED => rebuild(app, host, Vec::new()),
        Event::Msg(m) if m.chan == session::sig::CLOSED => {
            let st = &mut app.st.export_pdf;
            (st.rebuilt_heads, st.whole, st.replaced) = Default::default();
            if let Some(rb) = app.st.export_pdf.rebuild.take() {
                end_rebuild(host, rb);
            }
        }
        _ => {}
    }
    0
}

/// `__IHN_TEST_API__.cmd('export.pdf.<name>', args)`: `state` → `{busy, log: [[purpose, ok, size]…]}`.
pub fn test_cmd(app: &mut App, _host: &mut dyn Host, name: &str, _args: &str) -> Option<String> {
    let st = &app.st.export_pdf;
    match name {
        "state" => {
            let log: Vec<String> = st.log.iter().map(|(p, ok, n)| format!("[\"{p}\",{ok},{n}]")).collect();
            Some(format!("{{\"busy\":{},\"rebuilding\":{},\"log\":[{}]}}", busy(app), st.rebuild.is_some(), log.join(",")))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_obsolete_automatic_builds_can_stop_an_exclusive_worker() {
        let mut app = App::new(Default::default());
        let mut host = crate::host::FakeHost::default();
        let job = |purpose| Job {
            id: 8, purpose, vv: VersionVector::default(), tpl_wait: vec![], paper_wait: vec![], checks: vec![], damaged: vec![], build: vec![],
        };
        // Open a shared worker through its real message path.
        post(&mut app, &mut host, 0, &[]);
        host.out().w.buf.clear();
        for purpose in [Purpose::User, Purpose::Create, Purpose::Desk(9)] {
            app.st.export_pdf.job = Some(job(purpose));
            assert!(using_worker(&app));
            reconcile_desk(&mut app, &mut host, Some(9));
            assert_eq!(app.st.export_pdf.job.as_ref().unwrap().purpose, purpose);
            assert!(host.out().w.buf.is_empty());
        }
        app.st.export_pdf.rebuild = Some(Rebuild {
            hashes: vec![], media: 0, blob: 0, pdf_req: 0, pdf: 0, keywords: String::new(),
            inflate_req: 0, fetching: vec![], posted: vec![([1; 32], 7)],
        });
        reconcile_desk(&mut app, &mut host, None);
        assert!(app.st.export_pdf.job.is_none() && app.st.export_pdf.rebuild.is_some());
        assert!(using_worker(&app));
        assert_eq!(host.out().w.buf[1], fx::WORKER_POST);
        assert_eq!(host.out().w.buf[15], op::CANCEL);
        host.out().w.buf.clear();
        app.st.export_pdf.rebuild = None;
        assert!(!using_worker(&app));
        app.st.export_pdf.job = Some(job(Purpose::Desk(10)));
        reconcile_desk(&mut app, &mut host, None);
        assert_eq!(&host.out().w.buf, &[fam::FX, fx::WORKER_STOP, 0, 0, 0, 0]);
        host.out().w.buf.clear();
        post(&mut app, &mut host, 0, &[]);
        assert_eq!(host.out().w.buf[1], fx::WORKER_START);
    }

    /// A source that the export has as an attachment (`assemble::build`) is fetched, never rebuilt from its pages.
    #[test]
    fn an_attached_source_is_fetched_instead_of_rebuilt() {
        let mut app = App::new(Default::default());
        let mut host = crate::host::FakeHost::default();
        let rebuild = |hashes| Rebuild {
            hashes, media: 0, blob: 3, pdf_req: 40, pdf: 0, keywords: String::new(), inflate_req: 0, fetching: vec![], posted: vec![],
        };
        let mut answer = Writer::default();
        answer.u32(1);
        answer.str("STROKES_Z:!;IHN6:QUJD");
        answer.u32(1);
        answer.str(&format!("IHN6-{}", "01".repeat(32)));
        answer.f64(9.0);
        let size = 9f64.to_le_bytes();
        let io = |req, status, obj, data| Io { req, status, obj, data };
        for (hashes, inflates) in [(vec![[1; 32]], false), (vec![[1; 32], [2; 32]], true)] {
            app.st.export_pdf.rebuild = Some(rebuild(hashes));
            assert!(rebuild_io(&mut app, &mut host, &io(40, 0, 5, &answer.buf)));
            let rb = app.st.export_pdf.rebuild.as_ref().unwrap();
            assert_eq!((rb.fetching.len(), rb.fetching[0].0, rb.inflate_req != 0), (1, [1; 32], inflates));
            assert!(!rb.hashes.contains(&[1; 32]));
            let (fetch, inflate) = (rb.fetching[0].1, rb.inflate_req);
            assert!(rebuild_io(&mut app, &mut host, &io(fetch, 0, 6, &size)));
            // Over once nothing is on its way.
            assert_eq!(app.st.export_pdf.rebuild.is_some(), inflates);
            if inflates {
                assert!(rebuild_io(&mut app, &mut host, &io(inflate, -1, 0, &[])));
                assert!(app.st.export_pdf.rebuild.is_none());
            }
        }
    }

    /// A worker that neither answers nor fails is replaced; a rebuild it owed is asked for again, three times at most.
    #[test]
    fn a_silent_worker_is_stopped_and_a_failed_rebuild_tried_again() {
        let mut app = App::new(Default::default());
        let mut host = crate::host::FakeHost::default();
        for attempt in 1..=REBUILD_TRIES {
            let heads = &mut app.st.export_pdf.rebuilt_heads;
            let failed = heads.pop().map_or(0, |h| h.1);
            assert!(failed < REBUILD_TRIES, "attempt {attempt}");
            heads.push(("h1".into(), failed + REBUILD_TRIES));
            app.st.export_pdf.rebuild = Some(Rebuild {
                hashes: vec![[1; 32]], media: 0, blob: 0, pdf_req: 0, pdf: 0, keywords: String::new(), inflate_req: 0, fetching: vec![], posted: vec![([1; 32], 7)],
            });
            post(&mut app, &mut host, 0, &[]);
            host.out().w.buf.clear();
            event(&mut app, &mut host, &Event::Timer(T_LIMIT));
            assert_eq!(host.out().w.buf[..2], [fam::FX, fx::WORKER_STOP]);
            assert!(app.st.export_pdf.rebuild.is_none());
            assert_eq!(backgrounds::take_missing(&mut app), [[1; 32]]);
        }
        assert!(app.st.export_pdf.rebuilt_heads[0].1 >= REBUILD_TRIES);
        // Nothing owed: the worker stays.
        post(&mut app, &mut host, 0, &[]);
        host.out().w.buf.clear();
        event(&mut app, &mut host, &Event::Timer(T_LIMIT));
        assert!(host.out().w.buf.is_empty());
    }

    #[test]
    fn rebuild_plan_keeps_the_first_position_and_the_last_page_of_each_source_page() {
        let mut w = Writer::default();
        rebuild_plan(&mut w, &[(0, 3), (1, 1), (4, 3), (6, 2)]);
        let mut r = Reader::new(&w.buf);
        assert_eq!((r.u32(), r.f64(), r.f64(), r.str(), r.u32()), (Some(3), Some(595.28), Some(841.89), Some("q /IHN6Ink Do Q"), Some(3)));
        let pairs: Vec<_> = (0..3).map(|_| (r.u32().unwrap(), r.u32().unwrap())).collect();
        assert_eq!(pairs, [(3, 4), (1, 1), (2, 6)]);
        assert!(r.buf.is_empty());
    }

    #[test]
    fn carried_pages_follow_the_export_order() {
        let doc = session::fixture();
        let pdf_pages: Vec<(u32, u32)> = doc.order().iter().enumerate().filter_map(|(at, id)| match doc.pages[id].background.v {
            Background::Pdf { page, .. } => Some((at as u32, page)),
            _ => None,
        }).collect();
        let hash = doc.order().iter().find_map(|id| match doc.pages[id].background.v {
            Background::Pdf { asset, .. } => Some(asset),
            _ => None,
        });
        if let Some(h) = hash {
            assert_eq!(carried(&doc, &h), pdf_pages);
        }
        assert!(carried(&doc, &[9; 32]).is_empty());
    }
}
