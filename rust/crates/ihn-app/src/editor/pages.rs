//! Editor: Page DOM rows, activation, canvas resolution sync, previews (ARCHITECTURE §6.1).
//!
//! Every page has a `.page-row > .page-wrapper` (5.18.0 `renderAllPages` / `createPageElement`); at most three
//! pages near the viewport are *active*: they carry `canvas.page-canvas`, the three overlays and the selection box
//! (`attachPageCanvases`), sized with 5.18.0's backing-store formulas. Inactive pages show a JPEG preview (or the
//! template URL) as the wrapper's CSS background. The canvas command encoder, the template canvases and the
//! `Path2D` cache of the whole app live here ([`Gfx`]); the ink tools draw through [`with_gfx`] and [`flush`].
//!
//! v6 keeps the whole document in memory, so a page is always "loaded": `ensurePageDataLoaded` and
//! `unloadPageData` have no counterpart; previews still replace released canvases, as in 5.18.0.

use super::{layout, view, viewport};
use crate::abi;
use crate::doc::session;
use crate::shell::{self, Status, StatusOpts};
use crate::{tag, App, Event, Host, Mod, Node, Rect, Ui};
use ihn_core::doc::Doc;
use std::rc::Rc;
use ihn_core::geom::{js_max, js_min};
use ihn_core::id::{Hash, Id};
use ihn_core::jsfmt::num;
use ihn_core::op::{Background, Body, Template, Tool};
use ihn_core::render::cmd::{Cmds, Img, Surf, REC_BATCH};
use ihn_core::render::page::{self as rpage, Bg, PageView, Staged};
use ihn_core::render::template::{self, Templates};
use ihn_core::render::thumb::{self, ScrollPreview};
use ihn_core::render::{PageItems, PathCache};

// v5: app-v5.js constants
const CANVAS_SCALE: f64 = 2.0;
const CANVAS_SCALE_STEP: f64 = 0.25;
const PAGE_ACTIVATION_IDLE_TIMEOUT: f64 = 120.0;
/// Strokes per staged-repaint chunk and per scroll-preview slice. A staged-repaint slice runs chunks (each flushed to
/// the canvas at once) until 5.18.0's 4 ms are used, as 5.18.0 checks `performance.now()` after every stroke.
const STAGED_SLICE: usize = 40;
const STAGED_SLICE_MS: f64 = 4.0;
/// 5.18.0 yields a scroll preview after more than 3 ms.
const PREVIEW_SLICE_MS: f64 = 3.0;
const PREVIEW_SLICE: usize = 40;
/// The same while the view moves: at most this much of a frame, so a long scroll shows the pages it passes.
const PREVIEW_SCROLL_MS: f64 = 1.5;

const T_VISIBLE_RETRY: u32 = tag(Mod::EditorPages, 2);
const T_ACTIVATE: u32 = tag(Mod::EditorPages, 3);
const I_ACTIVATE: u32 = tag(Mod::EditorPages, 4);
const T_STAGED: u32 = tag(Mod::EditorPages, 5);
const T_PREVIEW: u32 = tag(Mod::EditorPages, 6);
const T_NEW_PAGE: u32 = tag(Mod::EditorPages, 7);
const T_REPAINT: u32 = tag(Mod::EditorPages, 8);
const W_INK_PREVIEW: u32 = tag(Mod::EditorPages, 9);
const PREVIEW_QUIET_MS: f64 = 640.0;
/// v5 PDF import: `setTimeout(() => scheduleVisiblePageUpdate(false), 80)` after the deferred `renderAllPages`.
const T_OPEN_VISIBLE: u32 = tag(Mod::EditorPages, 30);
const T_CLEAN_SWAP: u32 = tag(Mod::EditorPages, 31);

/// v5: `SELECTION_ALLOWED_COLORS` (= `ink-palette.js`).
pub const INK_PALETTE: [&str; 3] = ["#4D4D4D", "#002FD9", "#E81010"];

#[derive(Clone, Copy)]
pub struct PenTile {
    pub node: Node,
    pub surf: Surf,
    edge: u32,
}

/// The canvases of an active page (v5 `attachPageCanvases`).
pub struct Active {
    pub canvas: Node,
    pub lasso: Node,
    pub cursor: Node,
    pub remote: Node,
    pub selection_box: Node,
    pub surf: Surf,
    pub lasso_surf: Surf,
    pub cursor_surf: Surf,
    pub pen_tile: Option<PenTile>,
    pub remote_surf: Surf,
    /// Backing size of the page canvas and its `dataset.renderScale`.
    pub px: (u32, u32),
    /// The desired backing. Keep the actual size and scale until the
    /// replacement is ready so the pen always draws into the displayed bitmap.
    pub target_px: (u32, u32),
    pub scale: f64,
    pub lasso_px: (u32, u32),
    pub lasso_scale: f64,
    pub cursor_px: (u32, u32),
    pub cursor_scale: f64,
    /// v5 `dataset.hasPageDraw === '1'`.
    pub drawn: bool,
    /// v5 `overlay.__inkHidden` of lasso / cursor / remote.
    pub ink_hidden: [bool; 3],
}

/// One page row.
pub struct Row {
    pub id: Id,
    pub row: Node,
    pub wrapper: Node,
    pub w: f64,
    pub h: f64,
    pub active: Option<Active>,
    pub needs_redraw: bool,
    /// Number of committed items represented on a clean page canvas.
    painted_items: usize,
    /// v5 `page.preview` (JPEG data URL) and `scrollPreviewDirty`.
    preview: Option<Rc<str>>,
    preview_dirty: bool,
    /// The URL of the wrapper's current CSS background (to skip identical writes). Data URLs are shared, not
    /// copied: a template URL is a ~350 KB JPEG data URL used by every page.
    wrapper_bg: Option<Rc<str>>,
    /// Bumped whenever the page's items or background change (v5 `pageDirtyGeneration`).
    gen: u32,
    preview_failed_at: f64,
}

/// A decoded asset image (and its blob URL for CSS backgrounds).
struct Picture {
    hash: Hash,
    img: Img,
    req: u32,
    ready: bool,
    url: Option<String>,
    url_req: u32,
}

/// Canvas state shared by the editor: one encoder, the template canvases and the `Path2D` cache.
pub struct Gfx {
    pub cmds: Cmds,
    pub tpl: Templates,
    pub paths: PathCache,
    pictures: Vec<Picture>,
    /// PDF page rasters (`doc::backgrounds`): page → (blob URL, image, decoded).
    rasters: Vec<(Id, String, Img, u32, bool)>,
}

struct StagedJob {
    page: Id,
    gen: u32,
    px: (u32, u32),
    staged: Staged,
    replacement: Option<Node>,
    done: bool,
}

impl StagedJob {
    fn cancel(self, app: &mut App, host: &mut dyn Host) {
        with_gfx(app, |_, g| self.staged.discard(&mut g.cmds));
        if let Some(node) = self.replacement { host.out().release(node); }
    }
}

struct PreviewJob {
    page: Id,
    gen: u32,
    sp: ScrollPreview,
    background_done: bool,
}

#[derive(Default)]
pub struct State {
    gfx: Option<Box<Gfx>>,
    pub rows: Vec<Row>,
    /// v5 `state.activePageIndex` (an id here: indices move).
    active_page: Id,
    desired: Vec<Id>,
    /// Buffered neighbours whose ink bitmap is outside the viewport.
    offscreen: Vec<Node>,
    pending: Vec<(Id, usize)>,
    activation_armed: bool,
    visible_frame: bool,
    visible_force: bool,
    /// A pass asked for from another frame callback of the frame that runs the pending one: the next frame.
    visible_again: Option<bool>,
    retry_armed: bool,
    repaint_armed: bool,
    staged: Option<StagedJob>,
    previews: Vec<(Id, usize)>,
    preview_job: Option<PreviewJob>,
    /// One completed surface, at most 320 × 440 RGBA pixels per editor.
    ink_preview: Option<PreviewJob>,
    preview_armed: bool,
    /// Requests of preview data URLs: req → page.
    preview_reqs: Vec<(u32, Id, u32)>,
    new_pages: Vec<Id>,
    /// The open's `renderAllPages` already ran ([`render_opened`]); `rebuild_opened` only arms its 80 ms pass.
    open_rendered: bool,
    /// The armed deferred PDF maintenance swaps to the clean source ([`arm_clean_swap`]): every page is redrawn.
    clean_swap_redraw: bool,
    is_pc: Option<bool>,
    /// Backing-store resizes of page canvases (gesture budget test).
    pub resizes: u32,
    /// The page holding the lasso selection (set by `editor::selection`): it keeps its canvases first.
    pub selection_page: Id,
}

// ---- graphics ---------------------------------------------------------------------------------------------------

fn new_gfx(app: &mut App) -> Box<Gfx> {
    let (a, d) = (app.req(Mod::EditorPages), app.req(Mod::EditorPages));
    Box::new(Gfx {
        cmds: Cmds::new(),
        tpl: Templates::new(a, d),
        paths: PathCache::default(),
        pictures: Vec::new(),
        rasters: Vec::new(),
    })
}

/// Runs `f` with the editor's canvas state (the encoder, templates, path cache), the rest of the app borrowable.
pub fn with_gfx<R>(app: &mut App, f: impl FnOnce(&mut App, &mut Gfx) -> R) -> R {
    let mut gfx = match app.st.editor_pages.gfx.take() {
        Some(g) => g,
        None => new_gfx(app),
    };
    let r = f(app, &mut gfx);
    app.st.editor_pages.gfx = Some(gfx);
    r
}

/// Sends the canvas commands encoded so far as one record (they run after the DOM records written before them).
pub fn flush(app: &mut App, host: &mut dyn Host) {
    let Some(g) = app.st.editor_pages.gfx.as_mut() else { return };
    flush_gfx(g, host);
}

fn flush_gfx(g: &mut Gfx, host: &mut dyn Host) {
    if g.cmds.is_empty() {
        return;
    }
    let out = host.out();
    let m = out.w.rec(abi::fam::CANVAS, REC_BATCH);
    g.cmds.flush_into(&mut out.w);
    out.w.end(m);
}

/// v5: `detectDeviceType() === 'pc'` (app-v5.js:24020): tablets and phones use the touch budgets.
pub fn is_pc(app: &mut App) -> bool {
    if let Some(v) = app.st.editor_pages.is_pc {
        return v;
    }
    let ua = &app.cfg.user_agent;
    let has = |s: &str| ua.to_ascii_lowercase().contains(&s.to_ascii_lowercase());
    let android = has("android");
    let tablet = (android && !has("mobile")) || has("ipad") || has("tablet") || has("playbook") || (app.cfg.max_touch_points > 1 && has("macintosh") && app.cfg.viewport.0 >= 768.0);
    let mobile = has("mobi") || (android && has("mobile")) || has("iphone") || has("ipod") || has("blackberry") || has("iemobile") || has("opera mini");
    let pc = !tablet && !mobile;
    app.st.editor_pages.is_pc = Some(pc);
    pc
}

/// A full backing can be composited at both pen-down and lift. Keep at least
/// 20% oversampling on small projections, then use the normal 2× backing
/// and zoom limits. Never infer low density from missing display metrics.
pub fn target_scale(w: f64, h: f64, zoom: f64, pc: bool, dpr: f64) -> f64 {
    let (w, h) = (w.max(1.0), h.max(1.0));
    let zoom = if zoom.is_finite() { zoom.max(0.5) } else { 1.0 };
    if dpr.is_finite() && dpr > 0.0 && dpr.max(1.0) * zoom <= 1.25 {
        return 1.5;
    }
    let density = if dpr.is_finite() && dpr > 0.0 { dpr.clamp(1.0, CANVAS_SCALE) } else { CANVAS_SCALE };
    let desired = density * zoom.max(1.0);
    let (max_scale, max_pixels) = if pc { (6.0, 28.0 * 1024.0 * 1024.0) } else { (4.5, 16.0 * 1024.0 * 1024.0) };
    let bound = (max_pixels / (w * h)).sqrt();
    let capped = js_max(CANVAS_SCALE, js_min(js_min(desired, max_scale), bound));
    let q = (capped / CANVAS_SCALE_STEP).floor() * CANVAS_SCALE_STEP;
    js_max(CANVAS_SCALE, if q == 0.0 || q.is_nan() { CANVAS_SCALE } else { q })
}

/// v5: `getTargetPageCanvasBackingSize(w, h, zoom)`: backing pixels and the applied scale.
pub fn backing(w: f64, h: f64, zoom: f64, pc: bool, dpr: f64) -> ((u32, u32), f64) {
    let scale = target_scale(w, h, zoom, pc, dpr);
    let tw = js_max(1.0, ihn_core::jsmath::round(w * scale));
    let applied = tw / w;
    let th = js_max(1.0, ihn_core::jsmath::round(h * applied));
    ((tw as u32, th as u32), applied)
}

/// v5: `getCursorOverlayScale(zoom)` / `getLassoOverlayScale(zoom)`.
pub fn overlay_scale(zoom: f64, lasso: bool) -> f64 {
    let z = if zoom.is_finite() { zoom.max(1.0) } else { 1.0 };
    let (base, max, k) = if lasso { (1.35, 2.2, 0.45) } else { (1.25, 1.8, 0.35) };
    js_max(base, js_min(max, base + (z - 1.0) * k))
}

fn overlay_px(w: f64, h: f64, s: f64) -> (u32, u32) {
    (js_max(1.0, ihn_core::jsmath::round(w * s)) as u32, js_max(1.0, ihn_core::jsmath::round(h * s)) as u32)
}

// ---- rows -------------------------------------------------------------------------------------------------------

fn doc(app: &App) -> Option<&Doc> { session::get(app).map(|s| &s.doc) }

fn page_bg(app: &App, id: Id) -> Background { doc(app).and_then(|d| d.pages.get(&id)).map_or(Background::Template, |p| p.background.v) }
fn page_template(app: &App, id: Id) -> Template { doc(app).and_then(|d| d.pages.get(&id)).map_or(Template::Default, |p| p.template.v) }

pub(super) fn index(app: &App, id: Id) -> Option<usize> { app.st.editor_pages.rows.iter().position(|r| r.id == id) }
fn row(app: &App, id: Id) -> Option<&Row> { app.st.editor_pages.rows.iter().find(|r| r.id == id) }
fn row_mut(app: &mut App, id: Id) -> Option<&mut Row> { app.st.editor_pages.rows.iter_mut().find(|r| r.id == id) }

/// Some page has a canvas (v5 `activePageIndices.size > 0`).
pub fn any_active(app: &App) -> bool { app.st.editor_pages.rows.iter().any(|r| r.active.is_some()) }

/// The active canvases of a page.
pub fn active(app: &App, id: Id) -> Option<&Active> { row(app, id).and_then(|r| r.active.as_ref()) }
/// Page ids in display order.
pub fn order(app: &App) -> Vec<Id> { app.st.editor_pages.rows.iter().map(|r| r.id).collect() }
fn row_of_node(app: &App, node: Node) -> Option<&Row> {
    app.st.editor_pages.rows.iter().find(|r| r.wrapper == node || r.active.as_ref().is_some_and(|a| a.canvas == node))
}

/// The page under a wrapper or canvas node.
pub fn page_of_node(app: &App, node: Node) -> Option<Id> { row_of_node(app, node).map(|r| r.id) }

/// Resolve a contact once, nearest target first. The container owns the
/// listener so every placeholder works, including rows reused after a reorder.
/// A selection handle inside a wrapper must never be treated as ink.
pub(super) fn contact_canvas(app: &mut App, host: &mut dyn Host, path: abi::Handles) -> Option<(Node, Id, f64, f64)> {
    let (node, row) = path.iter().find_map(|n| row_of_node(app, n).map(|r| (n, r)))?;
    let (id, w, h) = (row.id, row.w, row.h);
    let wrapper = node == row.wrapper;
    let unloaded = row.active.is_none();
    if !view::read_only(app) {
        app.st.editor_pages.active_page = id;
        if unloaded {
            attach(app, host, id);
            schedule_visible(app, host, true);
            // The browser hit the bare preview. The pointerdown won't be
            // replayed after attachment. Use the new canvas for this same
            // contact, including coordinate conversion and pointer capture.
            if path.first() == node {
                return active(app, id).map(|a| (a.canvas, id, w, h));
            }
        }
    }
    // The sheet itself was hit: its edge, or its canvas is being replaced. The stroke belongs to it all the same.
    if wrapper && path.first() == node && !view::read_only(app) {
        return active(app, id).map(|a| (a.canvas, id, w, h));
    }
    (!wrapper).then_some((node, id, w, h))
}

/// v5: `state.activePageIndex = i`.
pub fn set_active_page(app: &mut App, i: usize) {
    if let Some(r) = app.st.editor_pages.rows.get(i) {
        app.st.editor_pages.active_page = r.id;
    }
}

/// Client → page coordinates for a rect measured once per contact (v5 `getCanvasPointFromClient`).
pub fn to_page(rect: Rect, w: f64, h: f64, x: f64, y: f64) -> (f64, f64) { ((x - rect.x) * w / rect.w, (y - rect.y) * h / rect.h) }

/// The page canvas rect (one layout read; cache it for the gesture).
pub fn page_rect(app: &App, host: &mut dyn Host, id: Id) -> Option<Rect> {
    let a = active(app, id)?;
    Some(host.rect(a.canvas))
}

fn sync_layout(app: &mut App) {
    let dims = app.st.editor_pages.rows.iter().map(|r| layout::Dim { id: r.id, w: r.w, h: r.h }).collect();
    layout::set_pages(app, dims);
    viewport::forget_geometry(app);
}

fn row_html(i: usize, w: f64, h: f64) -> String {
    format!(
        "<div class=\"page-row\" data-page-row=\"{i}\"><div class=\"page-wrapper\" data-page=\"{i}\" style=\"width: {}px; height: {}px;\"><div class=\"page-number\">{}</div></div></div>",
        num(w),
        num(h),
        i + 1
    )
}

fn make_row(app: &mut App, host: &mut dyn Host, id: Id, i: usize, animate: bool) -> Row {
    let (w, h) = doc(app).and_then(|d| d.pages.get(&id)).map_or((layout::A4_WIDTH, layout::A4_HEIGHT), |p| (p.size.v.0 as f64, p.size.v.1 as f64));
    let before = viewport::indicator(app);
    let out = host.out();
    let row = out.insert_html(Ui::CANVAS_CONTAINER, before, &row_html(i, w, h));
    let wrapper = out.child(row, &[0]);
    if animate {
        out.class(wrapper, "new-page", true);
    }
    Row { id, row, wrapper, w, h, active: None, needs_redraw: true, painted_items: 0, preview: None, preview_dirty: false, wrapper_bg: None, gen: 0, preview_failed_at: f64::NEG_INFINITY }
}

fn drop_row(app: &mut App, host: &mut dyn Host, mut r: Row) {
    if let Some(a) = r.active.take() {
        crate::agent::page_hidden(app, host, r.id);
        drop_active(app, host, a);
    }
    let out = host.out();
    out.remove(r.row);
    out.release(r.wrapper);
    out.release(r.row);
}

/// Removes every row and canvas (document closed or about to be rebuilt).
pub fn clear(app: &mut App, host: &mut dyn Host) {
    cancel_jobs(app, host);
    for r in std::mem::take(&mut app.st.editor_pages.rows) {
        drop_row(app, host, r);
    }
    let st = &mut app.st.editor_pages;
    st.desired.clear();
    st.offscreen.clear();
    st.pending.clear();
    st.previews.clear();
    st.new_pages.clear();
    st.open_rendered = false;
    st.active_page = Id::NONE;
    app.sched.clear(host.out(), T_CLEAN_SWAP);
    let urls = with_gfx(app, |_, g| {
        g.paths.clear(&mut g.cmds);
        for (_, _, img, _, _) in g.rasters.drain(..) {
            g.cmds.image_drop(img);
        }
        g.pictures.drain(..).filter_map(|p| {
            g.cmds.image_drop(p.img);
            p.url
        }).collect::<Vec<_>>()
    });
    flush(app, host);
    for url in urls {
        crate::shell::fx::url_revoke(host.out(), &url);
    }
    sync_layout(app);
}

fn cancel_jobs(app: &mut App, host: &mut dyn Host) {
    app.sched.cancel(W_INK_PREVIEW);
    if std::mem::take(&mut app.st.editor_pages.preview_armed) {
        app.sched.clear(host.out(), T_PREVIEW);
    }
    if let Some(job) = app.st.editor_pages.staged.take() {
        job.cancel(app, host);
    }
    if let Some(job) = app.st.editor_pages.preview_job.take() {
        with_gfx(app, |_, g| job.sp.cancel(&mut g.cmds));
    }
    drop_ink_preview(app);
    app.st.editor_pages.preview_reqs.clear();
    flush(app, host);
}

/// v5: `renderAllPages()`: one row per page of the document, previews or template backgrounds, indicator last.
pub fn rebuild(app: &mut App, host: &mut dyn Host) { render_all(app, host, false) }

/// v5: the open's `renderAllPages({deferVisibleUpdate: true})`: no forced visible pass now (the view's alignment
/// asks for a normal one, which waits for quiet input), and a normal pass 80 ms after the document is shown
/// (5.18.0: right after `hideLoading`). A 5.x import built the rows a frame earlier ([`render_opened`]).
pub fn rebuild_opened(app: &mut App, host: &mut dyn Host) {
    if !std::mem::take(&mut app.st.editor_pages.open_rendered) {
        render_all(app, host, true);
    }
    app.sched.timer(host.out(), T_OPEN_VISIBLE, 80.0);
}

/// v5: the 5.x import's `renderAllPages({deferVisibleUpdate: true})`, one animation frame before the document is
/// shown (`doc::open::finish_foreign`).
pub fn render_opened(app: &mut App, host: &mut dyn Host) {
    render_all(app, host, true);
    app.st.editor_pages.open_rendered = true;
}

/// v5: `importPDFData`'s deferred PDF maintenance (`scheduleDeferredPdfMaintenance`, 1.8 s after `hideLoading`,
/// postponed by 0.7 s while a smooth interaction runs or within 1.8 s of user input), for an import whose clean
/// source PDF exists (`doc::v5open`: stripped or attachment). 5.18.0 then swaps the displayed pdf.js document to
/// it (`swapDisplayDocToCleanOriginal`): the PDF rasters are dropped and rendered again, every page needs a redraw
/// and a forced visible pass runs, which puts the previews of the drawn pages back under their canvases until their
/// new rasters are painted. v6 stored that source at the import; the raster round and the pass remain.
/// The same maintenance reads the sizes of the pages after the first that have a PDF background and no stored size
/// (`pageSizeRefinement`: every page after the first of a plain PDF) and then runs the same forced pass (`refine`;
/// v6 knows those sizes at the import, so only the pass remains).
pub fn arm_clean_swap(app: &mut App, host: &mut dyn Host, clean: bool, refine: bool) {
    if !clean && !refine {
        return;
    }
    app.st.editor_pages.clean_swap_redraw = clean;
    app.sched.timer(host.out(), T_CLEAN_SWAP, 1800.0);
}

/// Images that were missing on this device are there now.
pub fn images_arrived(app: &mut App, host: &mut dyn Host) {
    app.st.editor_pages.rows.iter_mut().for_each(|r| r.needs_redraw = true);
    schedule_visible(app, host, true);
}

fn clean_swap(app: &mut App, host: &mut dyn Host) {
    if app.st.editor_pages.rows.is_empty() {
        return;
    }
    let now = host.now();
    if viewport::smooth(app) || app.sched.quiet_for(now) < 1800.0 {
        app.sched.timer(host.out(), T_CLEAN_SWAP, 700.0);
        return;
    }
    if app.st.editor_pages.clean_swap_redraw {
        crate::doc::backgrounds::invalidate(app, host);
        for r in app.st.editor_pages.rows.iter_mut() {
            r.needs_redraw = true;
        }
    }
    schedule_visible(app, host, true);
}

fn render_all(app: &mut App, host: &mut dyn Host, defer_visible: bool) {
    let keep_active = app.st.editor_pages.active_page;
    let previews: Vec<(Id, Option<Rc<str>>, bool)> = app.st.editor_pages.rows.iter_mut().map(|r| (r.id, r.preview.take(), r.preview_dirty)).collect();
    clear(app, host);
    let ids: Vec<Id> = doc(app).map(|d| d.order().to_vec()).unwrap_or_default();
    for (i, id) in ids.iter().enumerate() {
        let mut r = make_row(app, host, *id, i, false);
        if let Some((_, p, dirty)) = previews.iter().find(|p| p.0 == *id) {
            r.preview = p.clone();
            r.preview_dirty = *dirty;
        }
        app.st.editor_pages.rows.push(r);
    }
    sync_layout(app);
    for id in ids.iter() {
        apply_preview(app, host, *id);
    }
    viewport::update_indicator(app, host);
    let st = &mut app.st.editor_pages;
    st.active_page = if st.rows.iter().any(|r| r.id == keep_active) { keep_active } else { st.rows.first().map_or(Id::NONE, |r| r.id) };
    if !defer_visible {
        schedule_visible(app, host, true);
    }
    queue_scroll_previews(app, host, true);
}

/// v5: `addPage(null, animate)`: a page after the last one with the last page's template and default size.
pub fn add_page(app: &mut App, host: &mut dyn Host, animate: bool) -> Option<Id> {
    let last = app.st.editor_pages.rows.last().map(|r| r.id);
    let kind = last.map_or(Template::Default, |id| page_template(app, id));
    let (w, h) = template::default_size(kind);
    let mut new_id = Id::NONE;
    session::edit(app, host, |tx| {
        new_id = tx.page_new(last, kind, (w as u32, h as u32), Background::Template);
    })?;
    let i = app.st.editor_pages.rows.len();
    let r = make_row(app, host, new_id, i, animate);
    app.st.editor_pages.rows.push(r);
    sync_layout(app);
    apply_preview(app, host, new_id);
    if animate {
        app.st.editor_pages.new_pages.push(new_id);
        app.sched.timer(host.out(), T_NEW_PAGE, 600.0);
    }
    schedule_visible(app, host, true);
    shell::status(app, host, "Page added", StatusOpts::from(Status::Info).preserve());
    crate::agent::page_added(app, host, new_id);
    Some(new_id)
}

/// Follows a model change (remote batches, a snapshot merge, local structure edits made elsewhere): rows for a
/// changed page list, repaints for changed pages.
pub fn changed(app: &mut App, host: &mut dyn Host, c: &ihn_core::doc::Changes) {
    if c.order || app.st.editor_pages.rows.iter().map(|r| &r.id).ne(doc(app).map_or(&[][..], |d| d.order())) {
        // The pages of a document that was shown empty (its pages arrive right after the open's first render) are
        // still the open's render: no forced visible pass (5.18.0 renders them once, deferred, `rebuild_opened`).
        let first = app.st.editor_pages.rows.is_empty();
        if first && crate::doc::open::busy(app) {
            // An open still before its render (5.18.0 builds the rows in `importPDFData`, after its frame yields):
            // the open renders them (`render_opened` / `rebuild_opened`).
            return;
        }
        render_all(app, host, first);
        viewport::update_transform(app, host);
        return;
    }
    if let ([page], [item], []) = (&c.pages[..], &c.items[..], &c.page_props[..]) {
        if with_gfx(app, |app, g| append_ink(app, g, *page, *item)).is_some() {
            flush(app, host);
            ink_committed(app, *page, *item);
            return;
        }
    }
    let mut dims_changed = false;
    for id in c.page_props.iter() {
        let Some((w, h)) = doc(app).and_then(|d| d.pages.get(id)).map(|p| (p.size.v.0 as f64, p.size.v.1 as f64)) else { continue };
        if let Some(r) = row_mut(app, *id) {
            if (r.w, r.h) != (w, h) {
                (r.w, r.h) = (w, h);
                let out = host.out();
                out.style(r.wrapper, "width", Some(&format!("{}px", num(w))));
                out.style(r.wrapper, "height", Some(&format!("{}px", num(h))));
                dims_changed = true;
            }
        }
        if index(app, *id).is_some() {
            touch(app, *id);
            if let Some(a) = active(app, *id) {
                let canvas = a.canvas;
                apply_background(app, host, *id, canvas);
            }
            request_repaint(app, host, *id);
        }
    }
    if dims_changed {
        reveal_neighbours(app, host);
        sync_layout(app);
        sync_resolution(app, host, false);
        viewport::update_indicator(app, host);
        schedule_visible(app, host, true);
    }
    for id in c.pages.iter() {
        if index(app, *id).is_some() {
            touch(app, *id);
            request_repaint(app, host, *id);
        }
    }
}

/// A single changed item and exactly one more item, last in paint order,
/// prove that the existing pixels are a prefix. Never paint over provisional
/// erasures, a live pen, or a pending repaint. All other changes use repaint.
fn append_ink(app: &App, g: &mut Gfx, page: Id, item: Id) -> Option<()> {
    let r = row(app, page)?;
    let a = r.active.as_ref()?;
    if r.needs_redraw || !a.drawn || a.px != a.target_px || app.sched.is_busy() || app.st.editor_viewport.pen_writing
        || app.st.editor_pages.staged.as_ref().is_some_and(|job| job.page == page)
        || app.st.collab.run.as_ref().is_some_and(|run| !run.sync.core.live.erases.is_empty()) {
        return None;
    }
    let d = doc(app)?;
    let items = d.draw_list(page);
    let last = items.strokes.last()?;
    if items.len() != r.painted_items + 1 || last.id != item { return None; }
    let stroke = PageItems::resolve(d, last)?;
    if stroke.len() > 2048 { return None; }
    let c = &mut g.cmds;
    c.ctx(a.surf, false);
    c.save();
    c.set_transform(a.px.0 as f64 / r.w, 0.0, 0.0, a.px.1 as f64 / r.h, 0.0, 0.0);
    rpage::strokes(c, &mut g.paths, &[stroke]);
    c.restore();
    Some(())
}

/// The page's content changed: previews are stale, a running staged repaint restarts.
pub fn touch(app: &mut App, id: Id) { invalidate(app, id, false) }

/// Newly appended ink is already on the bitmap. It can skip its own repaint but
/// cannot discharge one owed to a remote edit or a resolution change.
pub(super) fn ink_committed(app: &mut App, id: Id, item: Id) {
    // Only the pen/highlighter path can certify an append. A changed
    // generation (undo, remote edit, decoded background) breaks the chain.
    if let Some(mut job) = app.st.editor_pages.ink_preview.take() {
        if job.page == id && row(app, id).is_some_and(|r| r.gen == job.gen)
            && doc(app).is_some_and(|d| job.sp.accept_append(d, id, item)) {
            job.gen = job.gen.wrapping_add(1);
        }
        app.st.editor_pages.ink_preview = Some(job);
    }
    invalidate(app, id, true);
}

fn invalidate(app: &mut App, id: Id, already_painted: bool) {
    if let Some(r) = row_mut(app, id) {
        r.gen = r.gen.wrapping_add(1);
        r.painted_items += already_painted as usize;
        r.needs_redraw |= !already_painted || !r.active.as_ref().is_some_and(|a| a.drawn);
        r.preview_dirty = true;
    }
}

// ---- previews and backgrounds -----------------------------------------------------------------------------------

/// Only the placeholder under the ink canvas needs CSS. Keep it independent of the
/// backing resolution so a zoom never rasterizes or JPEG-encodes another background.
fn template_url(kind: Template) -> Rc<str> {
    Rc::from(match kind {
        Template::Default => "icons/bullet-page.svg",
        Template::Agenda => template::AGENDA_SVG,
        Template::Diary => template::DIARY_SVG,
    })
}

/// `url("<u>")`, allocated once (`format!` doubles its buffer through a 350 KB data URL).
fn css_url(u: &str) -> String {
    let mut css = String::with_capacity(u.len() + 7);
    css.push_str("url(\"");
    css.push_str(u);
    css.push_str("\")");
    css
}

fn set_wrapper_bg(host: &mut dyn Host, r: &mut Row, url: Option<Rc<str>>, size: &str) {
    if r.wrapper_bg.as_deref() == url.as_deref() {
        return;
    }
    let css = url.as_ref().map(|u| css_url(u)).unwrap_or_default();
    let out = host.out();
    out.style(r.wrapper, "background-image", Some(&css));
    if url.is_some() {
        out.style(r.wrapper, "background-size", Some(size));
        out.style(r.wrapper, "background-repeat", Some("no-repeat"));
        out.style(r.wrapper, "background-position", Some("center"));
    }
    r.wrapper_bg = url;
}

/// v5: `applyPagePreview(i)`: the preview, else the template URL (not for PDF pages), else nothing.
fn apply_preview(app: &mut App, host: &mut dyn Host, id: Id) {
    let bg = page_bg(app, id);
    let tpl = (!matches!(bg, Background::Pdf { .. }) && row(app, id).is_some_and(|r| r.preview.is_none())).then(|| page_template(app, id));
    let url = tpl.map(template_url);
    let Some(r) = row_mut(app, id) else { return };
    if let Some(p) = r.preview.clone() {
        set_wrapper_bg(host, r, Some(p), "cover");
    } else {
        set_wrapper_bg(host, r, url, "100% 100%");
    }
}

/// v5: `clearPagePreview(i)` once the canvas has painted (PDF pages keep it until their raster exists).
fn clear_preview(app: &mut App, host: &mut dyn Host, id: Id) {
    let keep = matches!(page_bg(app, id), Background::Pdf { .. }) && raster(app, id).is_none();
    if keep {
        return;
    }
    if let Some(r) = row_mut(app, id) {
        set_wrapper_bg(host, r, None, "");
    }
}

/// W5.3 (timeline preview): the decoded image of an asset (its decode starts on the first call), and the decoded
/// pdf.js raster of page `id`.
pub fn image_of(app: &mut App, hash: Hash) -> Option<Img> { picture(app, hash) }
pub fn pdf_raster_of(app: &App, id: Id) -> Option<Img> { raster(app, id).filter(|r| r.2).map(|r| r.1) }

/// Whether the editor holds a pdf.js raster for page `id` (`doc::backgrounds`).
pub fn has_pdf_raster(app: &App, id: Id) -> bool { raster(app, id).is_some() }

fn raster(app: &App, id: Id) -> Option<(String, Img, bool)> {
    app.st.editor_pages.gfx.as_ref()?.rasters.iter().find(|r| r.0 == id).map(|r| (r.1.clone(), r.2, r.4))
}

/// `doc::backgrounds` hands over (or drops, `None`) the rendered pdf.js raster of a PDF page as a blob URL.
pub fn set_pdf_raster(app: &mut App, host: &mut dyn Host, page: Id, url: Option<&str>) {
    let req = app.req(Mod::EditorPages);
    with_gfx(app, |_, g| {
        if let Some(at) = g.rasters.iter().position(|r| r.0 == page) {
            let (_, _, img, _, _) = g.rasters.remove(at);
            g.cmds.image_drop(img);
        }
        if let Some(url) = url {
            let img = g.cmds.image_url(req, url);
            g.rasters.push((page, url.into(), img, req, false));
        }
    });
    flush(app, host);
    if let Some(a) = active(app, page) {
        let canvas = a.canvas;
        apply_background(app, host, page, canvas);
    }
}

/// The decoded image of an asset, starting its decode (and its blob URL) on first use.
fn picture(app: &mut App, hash: Hash) -> Option<Img> {
    if let Some(p) = app.st.editor_pages.gfx.as_ref().and_then(|g| g.pictures.iter().find(|p| p.hash == hash)) {
        return p.ready.then_some(p.img);
    }
    let blob = session::get(app).and_then(|s| s.asset_blob(&hash))?;
    let (req, url_req) = (app.req(Mod::EditorPages), app.req(Mod::EditorPages));
    with_gfx(app, |_, g| {
        let img = g.cmds.image_blob(req, blob);
        g.pictures.push(Picture { hash, img, req, ready: false, url: None, url_req });
    });
    None
}

fn picture_url(app: &App, hash: &Hash) -> Option<String> { app.st.editor_pages.gfx.as_ref()?.pictures.iter().find(|p| p.hash == *hash)?.url.clone() }

/// v5: `applyPageBackground(i, canvas)`: the canvas' CSS background.
fn apply_background(app: &mut App, host: &mut dyn Host, id: Id, canvas: Node) {
    let (url, size) = match page_bg(app, id) {
        Background::Template => (Some(template_url(page_template(app, id))), "100% 100%"),
        Background::Custom { asset } => {
            picture(app, asset);
            (picture_url(app, &asset).map(Rc::from), "cover")
        }
        Background::Pdf { .. } => {
            crate::doc::backgrounds::apply(app, host, id);
            (raster(app, id).map(|r| Rc::from(r.0)), "100% 100%")
        }
    };
    flush(app, host);
    let out = host.out();
    out.style(canvas, "background-image", Some(&url.as_deref().map(css_url).unwrap_or_default()));
    if url.is_some() {
        out.style(canvas, "background-size", Some(size));
        out.style(canvas, "background-repeat", Some("no-repeat"));
        out.style(canvas, "background-position", Some("center"));
    }
    out.style(canvas, "background-color", Some("transparent"));
}

/// What a repaint draws under the ink.
fn bg_of(app: &mut App, id: Id) -> Bg {
    match page_bg(app, id) {
        Background::Template => Bg::Template(page_template(app, id)),
        Background::Custom { asset } => Bg::Image(picture(app, asset)),
        Background::Pdf { .. } => match raster(app, id) {
            Some((_, img, true)) => Bg::Image(Some(img)),
            _ => Bg::PdfPending,
        },
    }
}

/// The decoded images of a page's items (decodes start for the others).
fn decoded_images(app: &mut App, id: Id) -> Vec<(Hash, Img)> {
    let hashes: Vec<Hash> = doc(app).map_or(Vec::new(), |d| {
        d.draw_list(id).images.iter().filter_map(|r| match &d.live(r.id)?.body.v {
            ihn_core::op::Body::Image { asset, .. } => Some(*asset),
            _ => None,
        }).collect()
    });
    hashes.into_iter().filter_map(|h| picture(app, h).map(|img| (h, img))).collect()
}

/// v5: `state.activePageIndex`.
pub fn active_index(app: &App) -> Option<usize> { index(app, app.st.editor_pages.active_page) }

/// v5: `generateThumbnail(i)` for the Pages panel: paints page `id` on `thumb` (`tw × th` backing pixels). Returns
/// false while its background or an image is still decoding (5.18.0 repaints in the image's `onload`).
pub fn panel_thumb(app: &mut App, host: &mut dyn Host, id: Id, thumb: Surf, tw: u32, th: u32) -> bool {
    let done = with_view(app, id, |g, view| {
        let (bg, mut done) = match view.bg {
            Bg::Template(kind) => (thumb::ThumbBg::Template(kind), true),
            Bg::Image(Some(img)) => (thumb::ThumbBg::Image(img), true),
            Bg::Image(None) => (thumb::ThumbBg::Waiting, false),
            Bg::PdfPending => (thumb::ThumbBg::PdfPlaceholder, true),
        };
        done &= view.items.images.iter().all(|i| i.img.is_some());
        thumb::panel(&mut g.cmds, &mut g.tpl, &mut g.paths, thumb, tw, th, bg, view);
        done
    });
    flush(app, host);
    done.unwrap_or(true)
}

/// Paints page `id` with `f(gfx, view)`; `None` when the page or the document is gone.
pub fn with_view<R>(app: &mut App, id: Id, f: impl FnOnce(&mut Gfx, &PageView) -> R) -> Option<R> {
    with_layers(app, id, true, f)
}

fn with_layers<R>(app: &mut App, id: Id, include_ink: bool, f: impl FnOnce(&mut Gfx, &PageView) -> R) -> Option<R> {
    let bg = bg_of(app, id);
    let images = decoded_images(app, id);
    let (w, h) = row(app, id).map(|r| (r.w, r.h))?;
    let mut gfx = app.st.editor_pages.gfx.take().unwrap_or_else(|| new_gfx(app));
    let r = doc(app).map(|d| {
        let decoded = |hash| images.iter().find(|e| e.0 == hash).map(|e| e.1);
        let items = if include_ink {
            let mut items = PageItems::collect(d, id, &decoded);
            crate::collab::erase_view(app, id, &mut items.strokes);
            items
        } else {
            PageItems::backdrop(d, id, &decoded)
        };
        f(&mut gfx, &PageView { w, h, bg, items: &items })
    });
    app.st.editor_pages.gfx = Some(gfx);
    r
}

// ---- canvases ---------------------------------------------------------------------------------------------------

const SELECTION_BOX: &str = r##"
                <div class="selection-rotate-line"></div>
                <div class="rotate-handle" data-handle="rotate"></div>
                <div class="selection-actions">
                    <button class="selection-color-btn" type="button" title="Change color" aria-label="Change color">
                        <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                            <circle cx="12" cy="12" r="9"/>
                            <circle cx="12" cy="7.5" r="2" fill="#E81010" stroke="none"/>
                            <circle cx="7.5" cy="14" r="2" fill="#002FD9" stroke="none"/>
                            <circle cx="16.5" cy="14" r="2" fill="#4D4D4D" stroke="none"/>
                        </svg>
                        <div class="selection-color-menu">
                            SWATCHES
                        </div>
                    </button>
                    <button class="selection-duplicate" type="button" title="Duplicate selection" aria-label="Duplicate selection">
                        <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
                            <rect x="9" y="9" width="10" height="10" rx="2"/>
                            <rect x="5" y="5" width="10" height="10" rx="2"/>
                        </svg>
                    </button>
                    <button class="selection-trash" type="button" title="Delete selection" aria-label="Delete selection">
                        <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
                            <polyline points="3 6 5 6 21 6"/>
                            <path d="M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6m3 0V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2"/>
                        </svg>
                    </button>
                </div>
                <div class="selection-handle edge handle-n" data-handle="n"></div>
                <div class="selection-handle edge handle-s" data-handle="s"></div>
                <div class="selection-handle edge handle-e" data-handle="e"></div>
                <div class="selection-handle edge handle-w" data-handle="w"></div>
                <div class="selection-handle handle-ne" data-handle="ne"></div>
                <div class="selection-handle handle-nw" data-handle="nw"></div>
                <div class="selection-handle handle-se" data-handle="se"></div>
                <div class="selection-handle handle-sw" data-handle="sw"></div>
            "##;

fn selection_box_html(i: usize) -> String {
    let swatches: String = INK_PALETTE.iter().map(|c| format!("<div class=\"selection-color-swatch\" data-swatch-color=\"{c}\" style=\"background:{c}\"></div>")).collect();
    format!("<div class=\"selection-box hidden\" data-page=\"{i}\">{}</div>", SELECTION_BOX.replace("SWATCHES", &swatches))
}

fn overlay_html(class: &str, i: usize, px: (u32, u32), w: f64) -> String {
    format!(
        "<canvas class=\"{class}\" data-page=\"{i}\" width=\"{}\" height=\"{}\" data-overlay-scale=\"{}\" style=\"width: 100%; height: 100%; visibility: hidden;\"></canvas>",
        px.0,
        px.1,
        num(px.0 as f64 / w.max(1.0))
    )
}

/// v5: `ensurePageCanvas(i)` + `attachPageCanvases(wrapper, i)`.
fn attach(app: &mut App, host: &mut dyn Host, id: Id) {
    let Some(i) = index(app, id) else { return };
    if app.st.editor_pages.rows[i].active.is_some() {
        return;
    }
    let (w, h, wrapper) = {
        let r = &app.st.editor_pages.rows[i];
        (r.w, r.h, r.wrapper)
    };
    let (zoom, pc) = (app.st.editor_viewport.zoom, is_pc(app));
    let (px, scale) = backing(w, h, zoom, pc, app.cfg.dpr);
    let (ls, cs) = (overlay_scale(zoom, true), overlay_scale(zoom, false));
    let (lpx, cpx) = (overlay_px(w, h, ls), overlay_px(w, h, cs));
    let out = host.out();
    let first = out.child(wrapper, &[0]); // the page number (or the first child)
    let canvas = out.insert_html(
        wrapper,
        first,
        &format!("<canvas class=\"page-canvas\" width=\"{}\" height=\"{}\" style=\"width: 100%; height: 100%;\" data-render-scale=\"{}\" data-page=\"{i}\"></canvas>", px.0, px.1, num(px.0 as f64 / w.max(1.0))),
    );
    let lasso = out.insert_html(wrapper, first, &overlay_html("lasso-overlay", i, lpx, w));
    let cursor = out.insert_html(wrapper, first, &overlay_html("cursor-overlay", i, cpx, w));
    let remote = out.insert_html(wrapper, first, &overlay_html("remote-live-overlay", i, cpx, w));
    let selection_box = out.insert_html(wrapper, first, &selection_box_html(i));
    out.release(first);
    let (surf, lasso_surf, cursor_surf, remote_surf) = with_gfx(app, |_, g| {
        let s = g.cmds.bind(canvas.0);
        rpage::context_defaults(&mut g.cmds, s, px.0 as f64 / w.max(1.0));
        (s, g.cmds.bind(lasso.0), g.cmds.bind(cursor.0), g.cmds.bind(remote.0))
    });
    app.st.editor_pages.rows[i].active = Some(Active {
        canvas,
        lasso,
        cursor,
        remote,
        selection_box,
        surf,
        lasso_surf,
        cursor_surf,
        pen_tile: None,
        remote_surf,
        px,
        target_px: px,
        scale: px.0 as f64 / w.max(1.0),
        lasso_px: lpx,
        lasso_scale: lpx.0 as f64 / w.max(1.0),
        cursor_px: cpx,
        cursor_scale: cpx.0 as f64 / w.max(1.0),
        drawn: false,
        ink_hidden: [true; 3],
    });
    let _ = scale;
    flush(app, host);
    apply_background(app, host, id, canvas);
    repaint(app, host, id);
    crate::agent::page_shown(app, host, id);
    // painted() clears the preview only after the new pixels are on screen.
}

/// Prepare one surface before the first press, including on entering edit mode.
pub(super) fn prepare_pen(app: &mut App, host: &mut dyn Host) {
    prepare_tip(app, host, app.st.editor_pages.active_page);
}

fn prepare_tip(app: &mut App, host: &mut dyn Host, page: Id) {
    if active(app, page).is_some_and(|a| a.pen_tile.is_none_or(|t| t.edge != ihn_core::render::live::tile_px(a.scale))) {
        pen_tile(app, host, page);
        flush(app, host);
    }
}

/// Move the same prewarmed canvas between pages. Match the displayed
/// backing, even while a replacement page is rendering at a new zoom.
pub fn pen_tile(app: &mut App, host: &mut dyn Host, id: Id) -> Option<PenTile> {
    let r = row(app, id)?;
    let a = r.active.as_ref()?;
    let edge = ihn_core::render::live::tile_px(a.scale);
    let (wrapper, cursor) = (r.wrapper, a.cursor);
    let mut tile = if let Some(tile) = a.pen_tile {
        if tile.edge == edge { return Some(tile); }
        tile
    } else if let Some(tile) = app.st.editor_pages.rows.iter_mut().find_map(|r| r.active.as_mut()?.pen_tile.take()) {
        host.out().insert(wrapper, cursor, tile.node);
        tile
    } else {
        let node = host.out().insert_html(wrapper, cursor, &format!(
            r#"<canvas class="pen-tile" data-live-ink width="{edge}" height="{edge}" aria-hidden="true" style="position:absolute;left:0;top:0;pointer-events:none;visibility:hidden;transform-origin:0 0"></canvas>"#));
        PenTile { node, surf: with_gfx(app, |_, g| g.cmds.bind(node.0)), edge }
    };
    if tile.edge != edge {
        with_gfx(app, |_, g| g.cmds.size(tile.surf, edge, edge));
        tile.edge = edge;
    }
    row_mut(app, id)?.active.as_mut()?.pen_tile = Some(tile);
    Some(tile)
}

fn drop_active(app: &mut App, host: &mut dyn Host, a: Active) {
    with_gfx(app, |_, g| {
        if let Some(tile) = a.pen_tile { g.cmds.drop_surf(tile.surf); }
        for s in [a.surf, a.lasso_surf, a.cursor_surf, a.remote_surf] {
            g.cmds.drop_surf(s);
        }
    });
    flush(app, host);
    let out = host.out();
    for n in [a.canvas, a.lasso, a.cursor, a.remote, a.selection_box].into_iter().chain(a.pen_tile.map(|t| t.node)) {
        out.remove(n);
        out.release(n);
    }
}

/// v5: `releasePageCanvas(i)`: the preview replaces the canvases.
fn release(app: &mut App, host: &mut dyn Host, id: Id) {
    let Some(i) = index(app, id) else { return };
    let Some(a) = app.st.editor_pages.rows[i].active.take() else { return };
    let st = &mut app.st.editor_pages;
    st.desired.retain(|d| *d != id);
    st.pending.retain(|p| p.0 != id);
    if st.staged.as_ref().is_some_and(|j| j.page == id) {
        if let Some(job) = st.staged.take() {
            job.cancel(app, host);
            resume_pending_paints(app, host);
        }
    }
    // v5: unloadPageData renders a preview when it is missing or dirty.
    let r = &app.st.editor_pages.rows[i];
    if r.preview.is_none() || r.preview_dirty {
        request_page_preview(app, id);
    }
    crate::agent::page_hidden(app, host, id);
    drop_active(app, host, a);
    apply_preview(app, host, id);
    if let Some(r) = row_mut(app, id) {
        r.needs_redraw = true;
    }
}

fn request_page_preview(app: &mut App, id: Id) {
    let req = app.req(Mod::EditorPages);
    let gen = row(app, id).map_or(0, |r| r.gen);
    let made = with_view(app, id, |g, view| thumb::page_preview(&mut g.cmds, &mut g.tpl, &mut g.paths, view, req)).unwrap_or(false);
    if made {
        app.st.editor_pages.preview_reqs.push((req, id, gen));
    }
}

/// v5: `applyPageDimensionsToWrapper(i)` for an active page whose backing size changed.
fn resize(app: &mut App, host: &mut dyn Host, id: Id, force: bool) {
    let Some(i) = index(app, id) else { return };
    let (w, h) = (app.st.editor_pages.rows[i].w, app.st.editor_pages.rows[i].h);
    let (zoom, pc) = (app.st.editor_viewport.zoom, is_pc(app));
    let (px, _) = backing(w, h, zoom, pc, app.cfg.dpr);
    let Some(a) = app.st.editor_pages.rows[i].active.as_ref() else { return };
    if !force && a.target_px == px {
        return;
    }
    let resized = a.target_px != px;
    let (lpx, cpx) = (overlay_px(w, h, overlay_scale(zoom, true)), overlay_px(w, h, overlay_scale(zoom, false)));
    let (lasso, cursor, remote) = (a.lasso_surf, a.cursor_surf, a.remote_surf);
    let (lnode, cnode, rnode, lold, cold) = (a.lasso, a.cursor, a.remote, a.lasso_px, a.cursor_px);
    with_gfx(app, |_, g| {
        if lold != lpx {
            g.cmds.size(lasso, lpx.0, lpx.1);
        }
        if cold != cpx {
            g.cmds.size(cursor, cpx.0, cpx.1);
            g.cmds.size(remote, cpx.0, cpx.1);
        }
    });
    flush(app, host);
    let out = host.out();
    out.attr(lnode, "data-overlay-scale", Some(&num(lpx.0 as f64 / w.max(1.0))));
    for n in [cnode, rnode] {
        out.attr(n, "data-overlay-scale", Some(&num(cpx.0 as f64 / w.max(1.0))));
    }
    if let Some(a) = app.st.editor_pages.rows[i].active.as_mut() {
        a.target_px = px;
        a.lasso_px = lpx;
        a.lasso_scale = lpx.0 as f64 / w.max(1.0);
        a.cursor_px = cpx;
        a.cursor_scale = cpx.0 as f64 / w.max(1.0);
    }
    if resized {
        app.st.editor_pages.rows[i].needs_redraw = true;
        repaint(app, host, id);
        crate::agent::page_shown(app, host, id);
    }
}

/// v5: `syncActivePageCanvasResolution({force})`.
pub fn sync_resolution(app: &mut App, host: &mut dyn Host, force: bool) {
    let ids: Vec<Id> = app.st.editor_pages.rows.iter().filter(|r| r.active.is_some()).map(|r| r.id).collect();
    for id in ids {
        resize(app, host, id, force);
    }
}

/// Sets an overlay's visibility once per change (v5 `setOverlayCanvasInk`); `which`: 0 lasso, 1 cursor, 2 remote.
pub fn overlay_ink(app: &mut App, host: &mut dyn Host, id: Id, which: usize, has_ink: bool) {
    let Some(a) = row_mut(app, id).and_then(|r| r.active.as_mut()) else { return };
    if a.ink_hidden[which] == !has_ink {
        return;
    }
    a.ink_hidden[which] = !has_ink;
    let node = [a.lasso, a.cursor, a.remote][which];
    host.out().style(node, "visibility", Some(if has_ink { "" } else { "hidden" }));
}

// ---- repaint ----------------------------------------------------------------------------------------------------

/// Asks for a repaint of page `id` (immediately if it is active and nothing writes; otherwise when it is).
pub fn request_repaint(app: &mut App, host: &mut dyn Host, id: Id) {
    if let Some(r) = row_mut(app, id) {
        r.needs_redraw = true;
    }
    if active(app, id).is_some() {
        repaint(app, host, id);
    }
}

/// Only change the live backing in the same command batch as its full
/// repaint or final blit. A resize clears the canvas, including context state.
fn prepare_backing(g: &mut Gfx, surf: Surf, old: (u32, u32), px: (u32, u32), scale: f64) {
    if old != px {
        g.cmds.size(surf, px.0, px.1);
        rpage::context_defaults(&mut g.cmds, surf, scale);
    }
}

/// v5: `redrawPage(i)`: synchronous, or staged on a processing canvas for dense pages.
pub fn repaint(app: &mut App, host: &mut dyn Host, id: Id) {
    let Some(a) = active(app, id) else { return };
    let (surf, old, px) = (a.surf, a.px, a.target_px);
    if app.st.editor_viewport.pen_writing {
        // v5: a repaint waits for the pen to lift.
        if !std::mem::replace(&mut app.st.editor_pages.repaint_armed, true) {
            app.sched.timer(host.out(), T_REPAINT, 40.0);
        }
        return;
    }
    let gen = row(app, id).map_or(0, |r| r.gen);
    let replacing = if let Some(job) = app.st.editor_pages.staged.as_ref().filter(|job| job.page == id) {
        if job.gen == gen && job.px == px {
            return;
        }
        // Only a new generation or backing size of this very page can
        // invalidate its work. Adjacent pages used to cancel each other.
        if let Some(job) = app.st.editor_pages.staged.take() {
            job.cancel(app, host);
        }
        true
    } else {
        false
    };
    enum Paint { Ready, Running(Staged, Option<Node>), Queued }
    let busy = app.st.editor_pages.staged.is_some();
    let paint = with_view(app, id, |g, view| {
        let scale = px.0 as f64 / view.w.max(1.0);
        if !rpage::is_staged(&view.items.strokes) {
            prepare_backing(g, surf, old, px, scale);
            rpage::repaint(&mut g.cmds, &mut g.tpl, &mut g.paths, surf, px, view, scale);
            Paint::Ready
        } else if busy {
            Paint::Queued
        } else {
            if old != px {
                let node = host.out().create("canvas");
                let target = g.cmds.bind(node.0);
                g.cmds.size(target, px.0, px.1);
                Paint::Running(Staged::begin_on(&mut g.cmds, &mut g.tpl, target, px, view, scale), Some(node))
            } else {
                Paint::Running(Staged::begin(&mut g.cmds, &mut g.tpl, px, view, scale), None)
            }
        }
    });
    flush(app, host);
    match paint {
        Some(Paint::Running(staged, replacement)) => {
            app.st.editor_pages.staged = Some(StagedJob { page: id, gen, px, staged, replacement, done: false });
            app.sched.timer(host.out(), T_STAGED, 0.0);
        }
        Some(Paint::Queued) => {
            if let Some(r) = row_mut(app, id) { r.needs_redraw = true; }
        }
        Some(Paint::Ready) => {
            painted(app, host, id);
            if replacing { resume_pending_paints(app, host); }
        }
        None => {}
    }
}

/// Keep just one processing canvas. Use the rows as the queue so edits to
/// a waiting page coalesce, and pages that left the viewport drop out.
fn resume_pending_paints(app: &mut App, host: &mut dyn Host) {
    let st = &mut app.st.editor_pages;
    if !st.repaint_armed && st.rows.iter().any(|r| r.active.is_some() && r.needs_redraw) {
        st.repaint_armed = true;
        app.sched.timer(host.out(), T_REPAINT, 0.0);
    }
}

fn painted(app: &mut App, host: &mut dyn Host, id: Id) {
    let count = doc(app).map_or(0, |d| d.draw_list(id).len());
    let Some(r) = row_mut(app, id) else { return };
    r.painted_items = count;
    r.needs_redraw = false;
    let Some(a) = r.active.as_mut() else { return };
    let resized = a.px != a.target_px;
    if resized {
        a.px = a.target_px;
        a.scale = a.px.0 as f64 / r.w.max(1.0);
        host.out().attr(a.canvas, "data-render-scale", Some(&num(a.scale)));
    }
    if !std::mem::replace(&mut a.drawn, true) {
        host.out().attr(a.canvas, "data-has-page-draw", Some("1"));
    }
    if resized {
        let warm = a.pen_tile.is_some();
        app.st.editor_pages.resizes += 1;
        if warm { prepare_tip(app, host, id); }
    }
    clear_preview(app, host, id);
}

fn paint_until_yield(g: &mut Gfx, host: &mut dyn Host, started: f64, mut paint: impl FnMut(&mut Gfx) -> bool) -> bool {
    loop {
        let done = paint(g);
        flush_gfx(g, host);
        host.flush();
        if done || host.now() - started >= STAGED_SLICE_MS {
            return done;
        }
    }
}

fn staged_slice(app: &mut App, host: &mut dyn Host) {
    let Some(mut job) = app.st.editor_pages.staged.take() else { return };
    let id = job.page;
    let valid = row(app, id).is_some_and(|r| r.gen == job.gen) && active(app, id).is_some_and(|a| a.target_px == job.px);
    if !valid {
        job.cancel(app, host);
        flush(app, host);
        if active(app, id).is_some() {
            repaint(app, host, id);
        } else {
            resume_pending_paints(app, host);
        }
        return;
    }
    if viewport::smooth(app) || (job.done && viewport::interacting(app, host.now()) && app.sched.is_busy()) {
        app.st.editor_pages.staged = Some(job);
        app.sched.timer(host.out(), T_STAGED, 40.0);
        return;
    }
    if !job.done {
        let started = host.now();
        // A resumed ink run needs only its next range. A provisional
        // erasure has a different order with fragments, so keep its view.
        job.done = if job.staged.ink_phase() && !app.st.collab.run.as_ref().is_some_and(|run| !run.sync.core.live.erases.is_empty()) {
            with_gfx(app, |app, g| {
                let Some(d) = doc(app) else { return true };
                paint_until_yield(g, host, started, |g| job.staged.paint_ink(&mut g.cmds, &mut g.paths, d, id, STAGED_SLICE))
            })
        } else {
            with_view(app, id, |g, view| {
                paint_until_yield(g, host, started, |g| job.staged.paint(&mut g.cmds, &mut g.paths, view, STAGED_SLICE))
            }).unwrap_or(true)
        };
        app.st.editor_pages.staged = Some(job);
        app.sched.timer(host.out(), T_STAGED, 0.0);
        return;
    }
    // A zoom changes the backing size. The complete detached canvas can
    // replace the old one in the same task, with no second allocation or
    // multi-megapixel drawImage. Pointer handling is delegated to the wrapper.
    let Some(i) = index(app, id) else { job.cancel(app, host); return };
    let r = &mut app.st.editor_pages.rows[i];
    let Some(a) = r.active.as_mut() else { job.cancel(app, host); return };
    if let Some(node) = job.replacement {
        let scale = job.px.0 as f64 / r.w.max(1.0);
        let (wrapper, old, old_surf) = (r.wrapper, a.canvas, a.surf);
        a.canvas = node;
        a.surf = job.staged.target;
        a.drawn = false;
        with_gfx(app, |_, g| {
            job.staged.finish(&mut g.cmds, scale);
            g.cmds.drop_surf(old_surf);
        });
        let out = host.out();
        out.class_set(node, "page-canvas");
        out.attr(node, "data-page", Some(&i.to_string()));
        out.style(node, "width", Some("100%"));
        out.style(node, "height", Some("100%"));
        out.insert(wrapper, old, node);
        out.remove(old);
        out.release(old);
        apply_background(app, host, id, node);
    } else {
        let surf = a.surf;
        with_gfx(app, |_, g| job.staged.blit(&mut g.cmds, surf));
        flush(app, host);
    }
    painted(app, host, id);
    resume_pending_paints(app, host);
}

// ---- visible pages ----------------------------------------------------------------------------------------------

/// v5: `scheduleVisiblePageUpdate(force)`: one pass in the next frame.
pub fn schedule_visible(app: &mut App, host: &mut dyn Host, force: bool) {
    let st = &mut app.st.editor_pages;
    st.visible_force |= force;
    if !std::mem::replace(&mut st.visible_frame, true) {
        app.sched.frame(host.out(), Mod::EditorPages);
    }
}

/// `scheduleVisiblePageUpdate(force)` from another `requestAnimationFrame` callback: when this frame still has a
/// pass pending, 5.18.0's handle is cleared by that pass first, so the new request is a pass in the next frame.
pub fn schedule_visible_from_frame(app: &mut App, host: &mut dyn Host, force: bool) {
    let st = &mut app.st.editor_pages;
    if st.visible_frame {
        st.visible_again = Some(st.visible_again.unwrap_or(false) || force);
    } else {
        schedule_visible(app, host, force);
    }
}

/// Keep the bitmap and its backing store. A hidden neighbour must rejoin
/// the compositor in the same DOM batch as the first pan or zoom, before
/// the deferred activation pass and without reading layout on every move.
pub(super) fn reveal_neighbours(app: &mut App, host: &mut dyn Host) {
    for wrapper in app.st.editor_pages.offscreen.drain(..) {
        host.out().class(wrapper, "page-offscreen", false);
    }
}

/// v5: `updateVisiblePages(force)`.
fn update_visible(app: &mut App, host: &mut dyn Host, force: bool) {
    let now = host.now();
    let defer = !force && viewport::interacting(app, now);
    if defer && app.st.editor_viewport.pen_writing {
        if !std::mem::replace(&mut app.st.editor_pages.retry_armed, true) {
            app.sched.timer(host.out(), T_VISIBLE_RETRY, 140.0);
        }
        return;
    }
    queue_scroll_previews(app, host, false);
    let n = app.st.editor_pages.rows.len();
    if n == 0 {
        return;
    }
    if defer {
        if !std::mem::replace(&mut app.st.editor_pages.retry_armed, true) {
            app.sched.timer(host.out(), T_VISIBLE_RETRY, 140.0);
        }
        return;
    }
    if std::mem::take(&mut app.st.editor_pages.retry_armed) {
        app.sched.clear(host.out(), T_VISIBLE_RETRY);
    }
    reveal_neighbours(app, host);
    let r = viewport::rect(app, host);
    let (zoom, pan_x, pan_y) = (app.st.editor_viewport.zoom, app.st.editor_viewport.pan_x, app.st.editor_viewport.pan_y);
    let direct_dom = layout::viewport_visible(app, r.w, r.h, pan_x, pan_y, zoom);
    let center = (-pan_y + r.h / 2.0) / zoom;
    let dist = |app: &App, i: usize| (layout::page_center(app, i) - center).abs();
    let (visible, direct): (Vec<usize>, Vec<usize>);
    if !direct_dom.is_empty() {
        let mut d = direct_dom;
        ihn_core::sort::by(&mut d, |a, b| dist(app, *a).partial_cmp(&dist(app, *b)).unwrap_or(std::cmp::Ordering::Equal));
        d.truncate(layout::MAX_ACTIVE_PAGES);
        visible = layout::expand(n, &d, layout::VISIBLE_PAGE_BUFFER);
        direct = d;
    } else {
        let (s, e) = layout::visible_range(app, r.h, pan_y, zoom, layout::VISIBLE_PAGE_BUFFER);
        if e < s {
            return;
        }
        visible = (s as usize..=e as usize).collect();
        let (ds, de) = layout::visible_range(app, r.h, pan_y, zoom, 0);
        direct = if de >= ds { (ds as usize..=de as usize).collect() } else { Vec::new() };
    }
    if visible.is_empty() {
        return;
    }
    let (start, end) = (visible[0], visible[visible.len() - 1]);
    let mut candidates: Vec<usize> = visible.clone();
    ihn_core::sort::by(&mut candidates, |a, b| dist(app, *a).partial_cmp(&dist(app, *b)).unwrap_or(std::cmp::Ordering::Equal));
    let ids: Vec<Id> = app.st.editor_pages.rows.iter().map(|r| r.id).collect();
    let mut ordered: Vec<usize> = Vec::new();
    let sel = ids.iter().position(|x| *x == app.st.editor_pages.selection_page && *x != Id::NONE);
    let act = ids.iter().position(|x| *x == app.st.editor_pages.active_page);
    for i in [sel, act].into_iter().flatten() {
        if i >= start && i <= end && !ordered.contains(&i) {
            ordered.push(i);
        }
    }
    for &i in direct.iter().chain(candidates.iter()) {
        if ordered.len() >= layout::MAX_ACTIVE_PAGES {
            break;
        }
        if !ordered.contains(&i) {
            ordered.push(i);
        }
    }
    let st = &mut app.st.editor_pages;
    st.desired = ordered.iter().map(|&i| ids[i]).collect();
    let desired = st.desired.clone();
    st.pending.retain(|p| desired.contains(&p.0));
    for &i in &direct {
        if i < n {
            attach(app, host, ids[i]);
            let needs = row(app, ids[i]).is_some_and(|r| r.needs_redraw || !r.active.as_ref().is_some_and(|a| a.drawn));
            if needs {
                repaint(app, host, ids[i]);
            }
        }
    }
    for (order, &i) in ordered.iter().enumerate() {
        if i < start || i > end {
            continue;
        }
        let id = ids[i];
        // v5 `updateVisiblePages`: `applyPagePreview(index)` on every ordered page, also an active painted one (its
        // wrapper shows the preview again under the canvas, e.g. at the antialiased edge of a photo page); only a
        // repaint below clears it.
        apply_preview(app, host, id);
        if active(app, id).is_some() {
            let needs = row(app, id).is_some_and(|r| r.needs_redraw || !r.active.as_ref().is_some_and(|a| a.drawn));
            if needs {
                repaint(app, host, id);
            }
            continue;
        }
        queue_activation(app, id, order);
    }
    for &i in &visible {
        if !ordered.contains(&i) {
            apply_preview(app, host, ids[i]);
        }
    }
    // Direct pages are already ordered by distance to the viewport centre.
    // Reparent before releasing the previous sheet. Never move a live tip
    // during a forced visibility pass, or allocate one for a read-only view.
    if !view::read_only(app) && !viewport::smooth(app) {
        if let Some(&i) = direct.first() {
            prepare_tip(app, host, ids[i]);
        }
        // A buffered sheet can be painted after this pass. Mark its wrapper
        // so the rule also covers replacement canvases after a zoom.
        // Never cull a partially visible page, even at the active-page cap.
        for &i in &ordered {
            let top = layout::page_top(app, i) * zoom + pan_y;
            let row = &app.st.editor_pages.rows[i];
            if top > r.h + 32.0 || top + row.h * zoom < -32.0 {
                host.out().class(row.wrapper, "page-offscreen", true);
                app.st.editor_pages.offscreen.push(row.wrapper);
            }
        }
    }
    let stale: Vec<Id> = app.st.editor_pages.rows.iter().enumerate().filter(|(i, r)| r.active.is_some() && !ordered.contains(i)).map(|(_, r)| r.id).collect();
    for id in stale {
        release(app, host, id);
    }
    schedule_activation(app, host);
}

fn queue_activation(app: &mut App, id: Id, priority: usize) {
    let st = &mut app.st.editor_pages;
    if !st.desired.contains(&id) {
        return;
    }
    match st.pending.iter_mut().find(|p| p.0 == id) {
        Some(p) if p.1 <= priority => {}
        Some(p) => p.1 = priority,
        None => st.pending.push((id, priority)),
    }
}

/// v5: `schedulePageActivationProcessing()`: an idle callback (timeout 120), or 90 ms while interacting.
fn schedule_activation(app: &mut App, host: &mut dyn Host) {
    if app.st.editor_pages.activation_armed || app.st.editor_pages.pending.is_empty() {
        return;
    }
    app.st.editor_pages.activation_armed = true;
    if viewport::interacting(app, host.now()) {
        app.sched.timer(host.out(), T_ACTIVATE, 90.0);
    } else {
        app.sched.idle(host.out(), I_ACTIVATE, PAGE_ACTIVATION_IDLE_TIMEOUT);
    }
}

/// v5: `processPendingPageActivations()`: one page per turn, best priority first.
fn process_activation(app: &mut App, host: &mut dyn Host) {
    app.st.editor_pages.activation_armed = false;
    if app.st.editor_pages.pending.is_empty() {
        return;
    }
    if viewport::interacting(app, host.now()) {
        schedule_activation(app, host);
        return;
    }
    let st = &mut app.st.editor_pages;
    let desired = st.desired.clone();
    st.pending.retain(|p| desired.contains(&p.0));
    let Some(at) = st.pending.iter().enumerate().min_by_key(|(_, p)| p.1).map(|(i, _)| i) else { return };
    let (id, _) = st.pending.remove(at);
    attach(app, host, id);
    if row(app, id).is_some_and(|r| r.needs_redraw) {
        repaint(app, host, id);
    }
    schedule_activation(app, host);
}

// ---- scroll previews --------------------------------------------------------------------------------------------

fn drop_ink_preview(app: &mut App) {
    if let Some(job) = app.st.editor_pages.ink_preview.take() {
        with_gfx(app, |_, g| job.sp.cancel(&mut g.cmds));
    }
}

/// v5: `queueScrollPagePreviews(all)`: pages in the visible range ±1 without a fresh preview.
pub fn queue_scroll_previews(app: &mut App, host: &mut dyn Host, all: bool) {
    let n = app.st.editor_pages.rows.len();
    if n == 0 || app.cfg.has(abi::mode::HEADLESS) {
        return;
    }
    let (s, e) = if all {
        (0, n as isize - 1)
    } else {
        let vh = viewport::rect(app, host).h;
        let v = &app.st.editor_viewport;
        let (pan_y, zoom) = (v.pan_y, v.zoom);
        layout::visible_range(app, vh, pan_y, zoom, 1)
    };
    let (first, last) = (s.max(0) as usize, (e.min(n as isize - 1)).max(-1));
    let range = if all { None } else { Some((s, e)) };
    let now = host.time();
    let mut i = first as isize;
    while i <= last {
        let k = i as usize;
        let r = &app.st.editor_pages.rows[k];
        let id = r.id;
        let skip = (r.preview.is_some() && !r.preview_dirty) || now - r.preview_failed_at < 3000.0;
        if !skip {
            let pri = if range.is_some_and(|(s, e)| i >= s && i <= e) { 0 } else { 1000 + k };
            let q = &mut app.st.editor_pages.previews;
            match q.iter_mut().find(|p| p.0 == id) {
                Some(p) => p.1 = p.1.min(pri),
                None => q.push((id, pri)),
            }
        }
        i += 1;
    }
    schedule_previews(app, host, 16.0);
}

fn schedule_previews(app: &mut App, host: &mut dyn Host, ms: f64) {
    let st = &mut app.st.editor_pages;
    if st.preview_armed || (st.previews.is_empty() && st.preview_job.is_none()) {
        return;
    }
    st.preview_armed = true;
    app.sched.timer(host.out(), T_PREVIEW, ms);
}

/// Draw one page at a time. The active sheet keeps its pixels for the next
/// append while the browser encodes an immutable snapshot in the background.
fn preview_step(app: &mut App, host: &mut dyn Host) {
    app.st.editor_pages.preview_armed = false;
    let scrolling = viewport::scrolling(app);
    if !scrolling && viewport::interacting(app, host.now()) {
        schedule_previews(app, host, 240.0);
        return;
    }
    let (next, middle) = nearest_preview(app, host);
    if scrolling {
        // The sheet the job draws has left the view: the one in the middle goes first.
        let gone = app.st.editor_pages.preview_job.as_ref().map(|j| j.page).filter(|&id| index(app, id).is_none_or(|i| i.abs_diff(middle) > 2));
        if let Some(id) = gone {
            if let Some(job) = app.st.editor_pages.preview_job.take() {
                with_gfx(app, |_, g| job.sp.cancel(&mut g.cmds));
                flush(app, host);
            }
            if row(app, id).is_some() && !app.st.editor_pages.previews.iter().any(|p| p.0 == id) {
                app.st.editor_pages.previews.push((id, 0)); // behind `next`: the indices before it stay
            }
        }
    }
    if app.st.editor_pages.preview_job.is_none() {
        let Some(at) = next else { return };
        let (id, _) = app.st.editor_pages.previews.remove(at);
        let Some(r) = row(app, id) else { return schedule_previews(app, host, 16.0) };
        if (r.preview.is_some() && !r.preview_dirty)
            || app.st.editor_pages.preview_reqs.iter().any(|&(_, page, gen)| page == id && gen == r.gen) {
            return schedule_previews(app, host, 16.0);
        }
        // A pending activation does not replace the page model in v6.
        // Keep its preview, including on the first open. PDF pages still
        // need a decoded raster before we can render their background.
        if matches!(page_bg(app, id), Background::Pdf { .. }) && !raster(app, id).is_some_and(|r| r.2) {
            return schedule_previews(app, host, 16.0);
        }
        let (w, h, gen) = (r.w, r.h, r.gen);
        let cached = app.st.editor_pages.ink_preview.take_if(|job| job.page == id && job.gen == gen);
        app.st.editor_pages.preview_job = Some(cached.unwrap_or_else(|| {
            let sp = with_gfx(app, |_, g| ScrollPreview::begin(&mut g.cmds, w, h));
            PreviewJob { page: id, gen, sp, background_done: false }
        }));
    }
    let Some(mut job) = app.st.editor_pages.preview_job.take() else { return };
    let id = job.page;
    if row(app, id).is_none_or(|r| r.gen != job.gen) {
        with_gfx(app, |_, g| job.sp.cancel(&mut g.cmds));
        flush(app, host);
        // A remote edit can invalidate a running preview without a
        // viewport change. Replace it even if no scroll follows.
        let st = &mut app.st.editor_pages;
        if st.rows.iter().any(|r| r.id == id) && !st.previews.iter().any(|p| p.0 == id) {
            st.previews.push((id, 0));
        }
        schedule_previews(app, host, 16.0);
        return;
    }
    if !job.background_done {
        // Every image of the page (and a photo background) must be decoded first.
        if images_pending(app, id) {
            app.st.editor_pages.preview_job = Some(job);
            flush(app, host);
            schedule_previews(app, host, 50.0);
            return;
        }
        with_layers(app, id, false, |g, view| job.sp.background(&mut g.cmds, &mut g.tpl, &mut g.paths, view));
        job.background_done = true;
    }
    let started = host.now();
    // Cache committed ink. A collaborator's provisional erase belongs
    // on the live canvas and can still be cancelled. The generation check
    // above discards this preview if the document changes between slices.
    let done = with_gfx(app, |app, g| {
        let Some(d) = doc(app) else { return true };
        loop {
            if job.sp.document_strokes(&mut g.cmds, &mut g.paths, d, id, PREVIEW_SLICE) {
                return true;
            }
            flush_gfx(g, host);
            host.flush();
            if host.now() - started > if scrolling { PREVIEW_SCROLL_MS } else { PREVIEW_SLICE_MS } {
                return false;
            }
        }
    });
    if done {
        let req = app.req(Mod::EditorPages);
        app.st.editor_pages.preview_reqs.push((req, id, job.gen));
        if app.st.editor_pages.active_page == id {
            drop_ink_preview(app);
            with_gfx(app, |_, g| job.sp.encode_retained(&mut g.cmds, req));
            app.st.editor_pages.ink_preview = Some(job);
        } else {
            with_gfx(app, |_, g| job.sp.finish(&mut g.cmds, req));
        }
    } else {
        app.st.editor_pages.preview_job = Some(job);
    }
    flush(app, host);
    schedule_previews(app, host, if done || scrolling { 16.0 } else { 0.0 });
}

/// The queued preview whose page is nearest to the middle of the view, and the page in the middle.
fn nearest_preview(app: &mut App, host: &mut dyn Host) -> (Option<usize>, usize) {
    let vh = viewport::rect(app, host).h;
    let v = &app.st.editor_viewport;
    let (s, e) = layout::visible_range(app, vh, v.pan_y, v.zoom, 0);
    let middle = ((s.max(0) + e.max(0)) / 2) as usize;
    let st = &app.st.editor_pages;
    let place: std::collections::HashMap<Id, usize> = st.rows.iter().enumerate().map(|(i, r)| (r.id, i)).collect();
    let at = st.previews.iter().enumerate().min_by_key(|(_, p)| place.get(&p.0).map_or(usize::MAX, |i| i.abs_diff(middle))).map(|(i, _)| i);
    (at, middle)
}

fn images_pending(app: &mut App, id: Id) -> bool {
    let mut hashes: Vec<Hash> = doc(app).map_or(Vec::new(), |d| {
        d.draw_list(id).images.iter().filter_map(|r| match &d.live(r.id)?.body.v {
            ihn_core::op::Body::Image { asset, .. } => Some(*asset),
            _ => None,
        }).collect()
    });
    if let Background::Custom { asset } = page_bg(app, id) {
        hashes.push(asset);
    }
    let mut pending = false;
    for h in hashes {
        let known = session::get(app).is_some_and(|s| s.asset_blob(&h).is_some());
        pending |= known && picture(app, h).is_none();
    }
    pending
}

// ---- events -----------------------------------------------------------------------------------------------------

fn io(app: &mut App, host: &mut dyn Host, io: &abi::Io) -> u32 {
    let ok = io.status >= 0;
    let text = std::str::from_utf8(io.data).unwrap_or("");
    // Template SVG loads (v5 `_getSvgImage` onload): canvas caches flushed, pages repainted.
    let svg = with_gfx(app, |_, g| {
        if g.tpl.svg_req.contains(&io.req) {
            Some(g.tpl.svg_loaded(&mut g.cmds, io.req, ok))
        } else {
            None
        }
    });
    if let Some(loaded) = svg {
        if loaded {
            let ids: Vec<Id> = app.st.editor_pages.rows.iter().map(|r| r.id).collect();
            for id in ids {
                touch(app, id);
                request_repaint(app, host, id);
            }
        }
        flush(app, host);
        return 0;
    }
    // Page previews (release) and scroll previews.
    if let Some(at) = app.st.editor_pages.preview_reqs.iter().position(|p| p.0 == io.req) {
        let (_, id, gen) = app.st.editor_pages.preview_reqs.swap_remove(at);
        let now = host.time();
        let Some(r) = row_mut(app, id) else { return 0 };
        // An older JPEG (or an error encoding it) must never replace a
        // newer result or invalidate its reusable surface.
        if r.gen != gen {
            // The page changed while this one was encoded. Handwriting asks for the next itself, other changes (a
            // merge, a decoded background) may not: the same quiet-time refresh covers both.
            let again = r.preview_dirty && !app.st.editor_pages.preview_reqs.iter().any(|p| p.1 == id);
            if again { app.sched.defer(W_INK_PREVIEW, PREVIEW_QUIET_MS, true); }
            return 0;
        }
        if !ok || text.is_empty() {
            r.preview_failed_at = now;
            if app.st.editor_pages.ink_preview.as_ref().is_some_and(|j| j.page == id) {
                drop_ink_preview(app);
                flush(app, host);
            }
            return 0;
        }
        r.preview = Some(text.into());
        r.preview_dirty = false;
        let show = r.active.as_ref().is_none_or(|a| !a.drawn);
        if show {
            apply_preview(app, host, id);
        }
        return 0;
    }
    // Decoded asset images and their blob URLs.
    let mut repaint_all = false;
    let mut raster_page: Option<Id> = None;
    let mut url_for: Option<Hash> = None;
    let mut blob_url: Option<(u32, u32)> = None;
    with_gfx(app, |_, g| {
        if let Some(p) = g.pictures.iter_mut().find(|p| p.req == io.req) {
            p.ready = ok;
            repaint_all = ok;
            if ok && p.url.is_none() {
                blob_url = Some((p.url_req, 0));
            }
        } else if let Some(p) = g.pictures.iter_mut().find(|p| p.url_req == io.req) {
            if ok {
                p.url = Some(text.to_string());
                url_for = Some(p.hash);
            }
        } else if let Some(r) = g.rasters.iter_mut().find(|r| r.3 == io.req) {
            r.4 = ok;
            raster_page = ok.then_some(r.0);
        }
    });
    // v5 `renderPdfPageToBackground`: `redrawPage(i)` of that page only (another page's repaint would clear the
    // preview a forced visible pass just put back under its canvas).
    if let Some(id) = raster_page {
        if active(app, id).is_some() {
            touch(app, id);
            request_repaint(app, host, id);
        }
        schedule_previews(app, host, 16.0);
    }
    if let Some((req, _)) = blob_url {
        let blob = with_gfx(app, |_, g| g.pictures.iter().find(|p| p.url_req == req).map(|p| p.hash)).and_then(|h| session::get(app).and_then(|s| s.asset_blob(&h)));
        if let Some(blob) = blob {
            crate::shell::fx::blob_url(host.out(), req, blob);
        }
    }
    if url_for.is_some() || repaint_all {
        let ids: Vec<Id> = app.st.editor_pages.rows.iter().filter(|r| r.active.is_some()).map(|r| r.id).collect();
        for id in ids {
            if url_for.is_some() {
                if let Some(canvas) = active(app, id).map(|a| a.canvas) {
                    apply_background(app, host, id, canvas);
                }
            }
            if repaint_all {
                touch(app, id);
                request_repaint(app, host, id);
            }
        }
        if repaint_all {
            schedule_previews(app, host, 16.0);
        }
    }
    0
}

/// Called once at boot, in `app::MODULES` order, after the `Ui` table is bound.
pub fn init(app: &mut App, _host: &mut dyn Host) {
    let g = new_gfx(app);
    app.st.editor_pages.gfx = Some(g);
}

/// Page timers that fired during handwriting kept their work queued.
/// Replacing a still-pending timer by id is safe. Let the final viewport
/// settle before activating neighbours and generating thumbnails.
pub(super) fn resume_after_ink(app: &mut App, host: &mut dyn Host) {
    // A word gap is long enough to resume visible work, but rebuilding
    // the same thumbnail between letters competes with the next contact.
    // The scheduler tracks subsequent input and deduplicates this job.
    // Scrolling or releasing the page still requests its preview directly.
    app.sched.defer(W_INK_PREVIEW, PREVIEW_QUIET_MS, true);
    let st = &app.st.editor_pages;
    if st.staged.is_some() { app.sched.timer(host.out(), T_STAGED, 0.0); }
    if st.repaint_armed { app.sched.timer(host.out(), T_REPAINT, 0.0); }
    if st.retry_armed { app.sched.timer(host.out(), T_VISIBLE_RETRY, 70.0); }
    if st.activation_armed {
        app.sched.idle_cancel(host.out(), I_ACTIVATE);
        app.sched.timer(host.out(), T_ACTIVATE, 90.0);
    }
    if st.preview_armed { app.sched.timer(host.out(), T_PREVIEW, 110.0); }
}

/// Events addressed to this module (ids made with `abi::tag`) and broadcasts (`Life`, `Msg`). Returns `abi::ret` bits.
pub fn event(app: &mut App, host: &mut dyn Host, event: &Event) -> u32 {
    match *event {
        Event::Frame(_) => {
            let st = &mut app.st.editor_pages;
            if std::mem::take(&mut st.visible_frame) {
                let force = std::mem::take(&mut st.visible_force);
                update_visible(app, host, force);
            }
            if let Some(force) = app.st.editor_pages.visible_again.take() {
                schedule_visible(app, host, force);
            }
            0
        }
        Event::Timer(T_CLEAN_SWAP) => {
            clean_swap(app, host);
            0
        }
        Event::Timer(T_OPEN_VISIBLE) => {
            schedule_visible(app, host, false);
            0
        }
        // Do not re-poll these queues every 40–240 ms under a pen.
        // Leave the armed flags intact for resume_after_ink.
        Event::Timer(T_VISIBLE_RETRY | T_ACTIVATE | T_STAGED | T_PREVIEW | T_REPAINT)
        | Event::Idle { id: I_ACTIVATE, .. } if app.st.editor_viewport.pen_writing => 0,
        Event::Timer(T_VISIBLE_RETRY) => {
            app.st.editor_pages.retry_armed = false;
            schedule_visible(app, host, false);
            0
        }
        Event::Timer(T_ACTIVATE) | Event::Idle { id: I_ACTIVATE, .. } => {
            process_activation(app, host);
            0
        }
        Event::Timer(T_STAGED) => {
            staged_slice(app, host);
            0
        }
        Event::Work { id: W_INK_PREVIEW, stale: false } => {
            queue_scroll_previews(app, host, false);
            0
        }
        Event::Timer(T_PREVIEW) => {
            preview_step(app, host);
            0
        }
        Event::Timer(T_REPAINT) => {
            app.st.editor_pages.repaint_armed = false;
            let ids: Vec<Id> = app.st.editor_pages.rows.iter().filter(|r| r.active.is_some() && r.needs_redraw).map(|r| r.id).collect();
            for id in ids {
                repaint(app, host, id);
            }
            0
        }
        Event::Timer(T_NEW_PAGE) => {
            for id in std::mem::take(&mut app.st.editor_pages.new_pages) {
                if let Some(w) = row(app, id).map(|r| r.wrapper) {
                    host.out().class(w, "new-page", false);
                }
            }
            0
        }
        Event::Io(ref i) => io(app, host, i),
        _ => 0,
    }
}

/// `__IHN_TEST_API__.cmd('editor.pages.state')`: rows, active canvases and their backing sizes.
pub fn test_cmd(app: &mut App, host: &mut dyn Host, name: &str, _args: &str) -> Option<String> {
    match name {
        "state" => {
            let rows: Vec<String> = app
                .st
                .editor_pages
                .rows
                .iter()
                .map(|r| match &r.active {
                    Some(a) => format!(
                        "{{\"w\":{},\"h\":{},\"active\":true,\"px\":[{},{}],\"scale\":{},\"lasso\":[{},{}],\"cursor\":[{},{}],\"drawn\":{},\"preview\":{}}}",
                        num(r.w), num(r.h), a.px.0, a.px.1, num(a.scale), a.lasso_px.0, a.lasso_px.1, a.cursor_px.0, a.cursor_px.1, a.drawn, r.preview.is_some()
                    ),
                    None => format!("{{\"w\":{},\"h\":{},\"active\":false,\"preview\":{}}}", num(r.w), num(r.h), r.preview.is_some()),
                })
                .collect();
            Some(format!("{{\"rows\":[{}],\"staged\":{}}}", rows.join(","), app.st.editor_pages.staged.is_some()))
        }
        "preview" => {
            let i = _args.parse::<usize>().ok()?;
            Some(crate::testapi::json_str(app.st.editor_pages.rows.get(i)?.preview.as_deref().unwrap_or("")))
        }
        "add" => {
            add_page(app, host, false);
            Some("{}".into())
        }
        // W7: screen boxes (CSS px) of the pen strokes, padded by their widest outline — where the parity suite
        // allows the outline ink (BEHAVIOUR-CHANGES W7-1) to differ. Strokes without varying pressure keep their
        // width, but a filled outline is antialiased slightly differently from a stroked line.
        "ink" => {
            // `screen`: CSS-px boxes over the page rows; `pages`: page-px boxes per page index (the parity harness
            // maps them onto each `#thumb-<index>` of the pages panel).
            let Some(s) = crate::doc::session::get(app) else { return Some("{\"screen\":[],\"pages\":[]}".into()) };
            // The page's scroll preview is a JPEG of the bitmap at PAGE_PREVIEW_SCALE: a changed stroke changes its
            // whole 16 × 16 block (4:2:0 chroma), and scaling the preview blends one more preview pixel.
            let (m, blend) = (16.0 / thumb::PAGE_PREVIEW_SCALE, 1.0 / thumb::PAGE_PREVIEW_SCALE);
            let snap = |v: f64, up: bool| if up { (v / m).ceil() * m + blend } else { (v / m).floor() * m - blend };
            let (mut screen, mut pages) = (Vec::new(), Vec::new());
            let padded = |b: [f64; 4], width: f64| {
                let pad = width * ihn_core::render::ink::max_factor() / 2.0 + 2.0;
                [b[0] - pad, b[1] - pad, b[2] + pad, b[3] + pad]
            };
            // Ink not in the document yet: the stroke being drawn, a selection being moved.
            let live = super::pen::live_ink(app);
            let moving = super::selection::preview_ink(app);
            for (index, &page) in s.doc.order().iter().enumerate() {
                let mut boxes = Vec::new();
                for d in s.doc.draw_list(page).strokes {
                    let Some(Body::Stroke { tool: Tool::Pen, width, .. }) = s.doc.live(d.id).map(|i| &i.body.v) else { continue };
                    boxes.push(padded(d.bounds, *width));
                }
                if let Some((_, b, width)) = live.filter(|l| l.0 == page) {
                    boxes.push(padded(b, width));
                }
                if let Some((_, list)) = moving.as_ref().filter(|m| m.0 == page) {
                    boxes.extend(list.iter().map(|&(b, width)| padded(b, width)));
                }
                if boxes.is_empty() {
                    continue;
                }
                let list: Vec<String> = boxes.iter().map(|b| format!("[{},{},{},{}]", num(b[0]), num(b[1]), num(b[2]), num(b[3]))).collect();
                let Some(r) = app.st.editor_pages.rows.iter().find(|r| r.id == page) else { continue };
                pages.push(format!("{{\"index\":{index},\"w\":{},\"h\":{},\"boxes\":[{}]}}", num(r.w), num(r.h), list.join(",")));
                let rect = host.rect(r.wrapper);
                if rect.w <= 0.0 || r.w <= 0.0 {
                    continue;
                }
                let (kx, ky) = (rect.w / r.w, rect.h / r.h);
                for [x0, y0, x1, y1] in boxes {
                    let [x0, y0, x1, y1] = [snap(x0, false), snap(y0, false), snap(x1, true), snap(y1, true)];
                    screen.push(format!(
                        "{{\"x\":{},\"y\":{},\"width\":{},\"height\":{}}}",
                        num(rect.x + x0 * kx),
                        num(rect.y + y0 * ky),
                        num((x1 - x0) * kx),
                        num((y1 - y0) * ky)
                    ));
                }
            }
            Some(format!("{{\"screen\":[{}],\"pages\":[{}]}}", screen.join(","), pages.join(",")))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn late_preview_and_late_error_leave_newer_ink_untouched() {
        let (mut app, mut host, _) = crate::store::fake::boot();
        let id = Id(7);
        let mut row = make_row(&mut app, &mut host, id, 0, false);
        row.gen = 3;
        row.preview = Some(Rc::from("new"));
        app.st.editor_pages.rows.push(row);
        for (gen, status, data) in [(2, 0, b"old".as_slice()), (1, -1, b"".as_slice())] {
            let req = app.req(Mod::EditorPages);
            app.st.editor_pages.preview_reqs.push((req, id, gen));
            io(&mut app, &mut host, &abi::Io { req, status, obj: 0, data });
            assert!(app.st.editor_pages.preview_reqs.is_empty());
            let current = &app.st.editor_pages.rows[0];
            assert_eq!(current.preview.as_deref(), Some("new"));
            assert!(!current.preview_dirty);
            assert_eq!(current.preview_failed_at, f64::NEG_INFINITY);
        }
    }

    #[test]
    fn word_gaps_keep_the_cached_preview_and_one_refresh_follows_the_last_stroke() {
        let (mut app, mut host, _) = crate::store::fake::boot();
        host.rects.insert(Ui::CANVAS_VIEWPORT, Rect { x: 0.0, y: 0.0, w: 800.0, h: 700.0 });
        let mut row = make_row(&mut app, &mut host, Id(7), 0, false);
        row.preview = Some(Rc::from("first"));
        app.st.editor_pages.rows.push(row);
        sync_layout(&mut app);
        let poll = |app: &mut App, host: &mut crate::host::FakeHost| {
            app.event(host, abi::kind::TIMER, &0xff00_0000u32.to_le_bytes());
        };
        for _ in 0..5 {
            app.sched.activity(host.now);
            ink_committed(&mut app, Id(7), Id(8));
            host.advance(180.0);
            resume_after_ink(&mut app, &mut host);
            host.advance(240.0);
            poll(&mut app, &mut host);
            assert!(app.st.editor_pages.previews.is_empty());
            assert!(!app.st.editor_pages.preview_armed);
        }
        host.advance(300.0);
        poll(&mut app, &mut host);
        assert!(app.st.editor_pages.preview_armed);
        assert_eq!(app.st.editor_pages.previews, [(Id(7), 0)]);
    }

    #[test]
    fn scrolling_requests_dirty_ink_before_the_quiet_deadline() {
        let (mut app, mut host, _) = crate::store::fake::boot();
        host.rects.insert(Ui::CANVAS_VIEWPORT, Rect { x: 0.0, y: 0.0, w: 800.0, h: 700.0 });
        let mut row = make_row(&mut app, &mut host, Id(7), 0, false);
        row.preview = Some(Rc::from("first"));
        app.st.editor_pages.rows.push(row);
        sync_layout(&mut app);
        app.sched.activity(host.now);
        ink_committed(&mut app, Id(7), Id(8));
        host.advance(180.0);
        resume_after_ink(&mut app, &mut host);
        assert!(app.st.editor_pages.previews.is_empty());
        queue_scroll_previews(&mut app, &mut host, false);
        assert_eq!(app.st.editor_pages.previews, [(Id(7), 0)]);
        assert!(app.st.editor_pages.preview_armed);
        clear(&mut app, &mut host);
        assert!(!app.st.editor_pages.preview_armed);
        assert!(app.sched.defer(W_INK_PREVIEW, PREVIEW_QUIET_MS, true), "old session left a job behind");
    }

    #[test]
    fn a_page_that_changes_while_its_preview_is_encoded_gets_another() {
        let (mut app, mut host, _) = crate::store::fake::boot();
        host.rects.insert(Ui::CANVAS_VIEWPORT, Rect { x: 0.0, y: 0.0, w: 800.0, h: 700.0 });
        let row = make_row(&mut app, &mut host, Id(1), 0, false);
        app.st.editor_pages.rows.push(row);
        sync_layout(&mut app);
        let req = app.req(Mod::EditorPages);
        app.st.editor_pages.preview_reqs.push((req, Id(1), 0));
        touch(&mut app, Id(1));
        io(&mut app, &mut host, &abi::Io { req, status: 0, obj: 0, data: b"stale" });
        assert!(app.st.editor_pages.rows[0].preview.is_none());
        assert!(!app.sched.defer(W_INK_PREVIEW, PREVIEW_QUIET_MS, true), "nobody asks for the preview again");
    }

    #[test]
    fn a_long_scroll_draws_the_sheets_it_passes_and_handwriting_none() {
        let (mut app, mut host, _) = crate::store::fake::boot();
        host.rects.insert(Ui::CANVAS_VIEWPORT, Rect { x: 0.0, y: 0.0, w: 800.0, h: 700.0 });
        for n in 0..40u128 {
            let row = make_row(&mut app, &mut host, Id(n + 1), n as usize, false);
            app.st.editor_pages.rows.push(row);
        }
        sync_layout(&mut app);
        queue_scroll_previews(&mut app, &mut host, true);
        let middle = |app: &App| {
            let v = &app.st.editor_viewport;
            let (s, e) = layout::visible_range(app, 700.0, v.pan_y, v.zoom, 0);
            ((s + e) / 2) as usize
        };
        viewport::note_scroll_for_test(&mut app, true);
        for target in [30.0, 10.0] {
            app.st.editor_viewport.pan_y = -layout::page_top(&app, target as usize) * app.st.editor_viewport.zoom;
            app.sched.activity(host.now);
            let near = nearest_preview(&mut app, &mut host);
            assert_eq!(near.1, middle(&app));
            assert_eq!(index(&app, app.st.editor_pages.previews[near.0.unwrap()].0), Some(near.1), "the sheet in the middle goes first");
            app.st.editor_pages.preview_armed = true;
            let queued = app.st.editor_pages.previews.len();
            preview_step(&mut app, &mut host);
            assert!(app.st.editor_pages.previews.len() < queued, "the queue waits for the end of the scroll");
            assert!(app.st.editor_pages.preview_armed);
            host.advance(16.0);
        }
        // The pen owns the frame: nothing is drawn while it writes.
        app.st.editor_viewport.pen_writing = true;
        let queued = app.st.editor_pages.previews.len();
        preview_step(&mut app, &mut host);
        assert_eq!(app.st.editor_pages.previews.len(), queued);
    }

    #[test]
    fn background_page_timers_wait_for_handwriting_then_resume() {
        let (mut app, mut host, _) = crate::store::fake::boot();
        app.st.editor_viewport.pen_writing = true;
        let st = &mut app.st.editor_pages;
        st.activation_armed = true;
        st.pending.push((Id(1), 0));
        st.previews.push((Id(2), 0));
        st.preview_armed = true;
        st.retry_armed = true;
        st.repaint_armed = true;
        host.take();
        for timer in [T_VISIBLE_RETRY, T_ACTIVATE, T_PREVIEW, T_REPAINT, T_STAGED] {
            event(&mut app, &mut host, &Event::Timer(timer));
        }
        event(&mut app, &mut host, &Event::Idle { id: I_ACTIVATE, remaining_ms: 10.0, timed_out: false });
        assert!(host.take().is_empty(), "queued work must not poll under the pen");
        assert_eq!(app.st.editor_pages.pending.len(), 1);
        assert_eq!(app.st.editor_pages.previews.len(), 1);
        app.st.editor_viewport.pen_writing = false;
        resume_after_ink(&mut app, &mut host);
        let log = host.take();
        for timer in [T_VISIBLE_RETRY, T_ACTIVATE, T_PREVIEW, T_REPAINT] {
            assert_eq!(log.matches(&format!("timer_set {timer} ")).count(), 1, "{log}");
        }
        host.advance(500.0);
        for timer in [T_VISIBLE_RETRY, T_ACTIVATE, T_PREVIEW, T_REPAINT] {
            event(&mut app, &mut host, &Event::Timer(timer));
        }
        assert!(app.st.editor_pages.pending.is_empty() && app.st.editor_pages.previews.is_empty());
    }

    #[test]
    fn small_projections_keep_a_margin_for_fine_ink() {
        for pc in [true, false] {
            let at = |zoom, dpr| backing(794.0, 1123.0, zoom, pc, dpr);
            for (zoom, dpr) in [(1.0, 1.0), (1.25, 1.0), (1.0, 1.25), (0.625, 2.0), (0.5, 2.5)] {
                assert_eq!(at(zoom, dpr), ((1191, 1685), 1.5));
            }
            for (zoom, dpr) in [(1.26, 1.0), (1.0, 1.5), (0.5, 3.0), (0.5, 0.0), (0.5, f64::NAN)] {
                assert_eq!(at(zoom, dpr), ((1588, 2246), 2.0));
            }
        }
    }

    #[test]
    fn backing_matches_display_density_and_handles_missing_metrics() {
        for pc in [true, false] {
            assert_eq!(backing(794.0, 1123.0, 3.0, pc, 1.0), ((2382, 3369), 3.0));
            assert_eq!(target_scale(794.0, 1123.0, 1.75, pc, 1.0), 2.0);
            assert_eq!(target_scale(794.0, 1123.0, 2.0, pc, 1.5), 3.0);
            for dpr in [0.0, -1.0, f64::NAN, f64::INFINITY, 2.0, 3.5] {
                assert_eq!(target_scale(794.0, 1123.0, 2.0, pc, dpr), 4.0);
            }
        }
    }

    #[test]
    fn high_density_backing_sizes_follow_v5() {
        // A4 at 100 %: 1588 × 2246; zoom 3 on PC is capped by the 28 MiB pixel budget.
        assert_eq!(backing(794.0, 1123.0, 1.0, true, 2.0), ((1588, 2246), 2.0));
        assert_eq!(backing(794.0, 1123.0, 0.75, true, 2.0).0, (1588, 2246));
        assert_eq!(target_scale(794.0, 1123.0, 2.0, true, 2.0), 4.0);
        assert_eq!(target_scale(794.0, 1123.0, 3.0, true, 2.0), 5.5);
        assert_eq!(target_scale(794.0, 1123.0, 3.0, false, 2.0), 4.25);
        assert_eq!(target_scale(559.0, 794.0, 3.0, false, 2.0), 4.5);
        assert_eq!(overlay_scale(1.0, false), 1.25);
        assert_eq!(overlay_scale(3.0, false), 1.8);
        assert_eq!(overlay_scale(2.0, true), 1.8);
        assert_eq!(overlay_px(794.0, 1123.0, 1.25), (993, 1404));
    }

    #[test]
    fn selection_box_has_the_palette_swatches() {
        let html = selection_box_html(2);
        assert!(html.starts_with("<div class=\"selection-box hidden\" data-page=\"2\">"));
        assert!(html.contains("data-swatch-color=\"#002FD9\" style=\"background:#002FD9\""));
        assert!(!html.contains("SWATCHES"));
    }
}
