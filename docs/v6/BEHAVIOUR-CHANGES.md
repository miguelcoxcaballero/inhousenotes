# Inhouse Notes 6.0.0 — Intended differences from 5.18.0

The parity suite (TESTING §3) fails on any difference from 5.18.0 that is not listed here. Every entry has an id that
parity states reference. **The owner approved the documented release behaviour on 2026-11-19.**
(REQUIREMENTS §1 and §6). Rule used to decide: keep every intended look and behaviour; do not reproduce evident bugs;
keep intentional-looking oddities (listed in §5 as decisions the user may change).

Legend — *Visible*: **yes** (pixels or flows differ in some state), **flow** (only behaviour over time differs),
**no** (internal; listed so the user knows).

---

## 1. Removed features shown as "Soon" (unchanged from 5.18.0)

5.18.0 already removed these and shows "Soon"; v6 keeps exactly that, with the same markup, badge and toast.

| Id | Entry point | 5.18.0 and v6 behaviour |
|---|---|---|
| S-1 | `#btn-scan-page` "Scan" in the Manage-Pages panel | Soon badge; tap shows the `#soon-toast` "Soon" for 1.8 s. No camera, no scanner assets. Photo pages from the gallery still work. |
| S-2 | Profile menu `Diary` / `Agenda` (`#btn-drive-menu-diary`, `#btn-drive-menu-agenda`) | Soon badges; tap shows the toast. No agenda/diary/academic-year creation. |
| S-3 | Google Calendar | No calendar scope, API calls, side panels, month/day modals, event editor or 5 s sync. Existing agenda/diary pages keep their SVG page background; side-panel data is kept but not shown. Diary/Agenda PDFs are ordinary documents. |

---

## 2. v5 bugs fixed (REQUIREMENTS §6)

### 2.1 Home, links, shell

| Id | 5.18.0 | v6 | Why | Visible | Affected parity states |
|---|---|---|---|---|---|
| B-H1 | REQUIREMENTS §6 lists the public-link download bug of 5.17.22 (`fetchWithDeadline` consumer in the timeout slot, so signed-out recipients always got the Drive preview iframe). **5.18.0 already fixed it** (`app-v5.js:7533` passes the 45 s timeout before the consumer). | v6 reproduces 5.18.0: download (`drive.usercontent.google.com`, then `drive.google.com/uc`, credentials omitted, `%PDF-` check), open read-only with the 5.18.0 strings and polling; the iframe preview stays the fallback when the download is refused. | Listed so the requirement is visibly closed. | no (same as 5.18.0) | share/public-link viewer (must match 5.18.0) |
| B-H2 | Create-menu `ArrowUp` moves focus forward like `ArrowDown` (spec/home.md §12.6). | `ArrowUp` moves to the previous item. | Evident keyboard bug. | flow | none (keyboard only) |
| B-H3 | Toggling Night mode at runtime leaves `meta[name=theme-color]` and the `html` inline background at the boot colour until reload (Android status bar stays the old colour) (spec/shell.md §19.2). | The toggle also updates `#app-theme-color` and `html.style.backgroundColor` with the boot colours (`#151515` / `#f5f5f0`). | Evident inconsistency between boot and runtime theme. | **yes** (browser/Android chrome; page pixels only on overscroll) | profile-menu night toggle (meta tag in DOM diff) |
| B-H4 | Superseded in 5.19.0. | Both versions use the shared OAuth module to check a random, expiring state and consume the transaction once. | Parity with 5.19.0. | no | Android sign-in |

### 2.2 Editor (spec/editor.md §11)

| Id | 5.18.0 | v6 | Why | Visible | Affected parity states |
|---|---|---|---|---|---|
| B-E1 | Selection move/scale, duplicate clamping and image placement/clamping use A4 constants (794×1123) whatever the page size (Q1). On A5 agenda/diary pages and imported PDF pages (595×842) the selection moves faster/slower than the pointer and images are placed as if on A4. | The page's real size is used. Identical on A4 template pages. | Evident bug. | **yes** (non-A4 pages) | editor-tools selection/images on A5 and PDF pages |
| B-E2 | Cross-page drag shifts y by exactly ±1123 regardless of real page heights and gaps (Q2). | Shift = real distance between the two pages' origins in page px. | Evident bug (strokes land at the wrong height on non-A4 pages). | **yes** (non-A4 pages) | editor-tools cross-page drag on A5/PDF |
| B-E3 | A single-tap pen dot is shown live but disappears at the next repaint (pens need ≥ 2 points) (Q4). | The dot is kept and redrawn with the live dot rule (filled circle radius `max(0.7, width/2)`), in repaints, thumbnails and export. | Evident data-visible bug (user's dots vanish). | **yes** | canvas scenes with dots (i, full stops) after repaint |
| B-E4 | Undoing an area erase re-appends the restored strokes on top of the z-order (Q6). | Restored strokes return to their original z position. | Evident bug (highlighters end up over ink). | **yes** (after undo) | editor-tools undo after area erase |
| B-E5 | Layout metrics centre narrower pages (`left = 30 + (maxW − w)/2`) and assume 30 px padding, while the DOM left-aligns rows and uses 20 px padding at ≤768 px (Q3). | Metrics follow the DOM (left-aligned, 20/30 px). The DOM and CSS are unchanged. | Evident mismatch; affects which page is considered visible and the add-page indicator offset. | **yes** (indicator offset on phones with mixed page widths) | editor-view pull-to-add on phone with mixed sizes |
| B-E6 | Erasers test sample positions only; a fast swipe skips thin strokes between samples spaced ≥ `max(0.8, 0.18·eraserWidth)` (Q7). | Erasers test the swept segment between consecutive samples (capsule of radius eraserWidth/2). | Evident bug (erasing misses ink). | flow | none at paused instants; e2e 04 |

### 2.3 Documents and export (spec/documents.md)

| Id | 5.18.0 | v6 | Why | Visible | Affected states |
|---|---|---|---|---|---|
| B-D1 | Exported PDFs draw ink as page rasters (PNG/raw) or, for sparse pen-only pages, as polylines through every sample; a jsPDF raster fallback can flatten a whole document; highlighters multiply against transparency; imported PDFs also embed a second clean copy of the source (`IH_CLEAN_ORIGINAL.pdf`) when the structure changed. | Ink is one vector layer per page (a separate content stream over the unchanged source page, so no second copy of the source is stored): pens as the same Bézier spline as on screen, highlighters with `/Multiply` blend at alpha 0.22 + 0.10, images as image objects. No raster fallback: if pdf-lib fails, the save reports an error and retries (ops are already durable through sync, so nothing is lost or flattened). | Smaller files, sharper ink in other PDF apps, no destructive saves, much less code (no jsPDF, no overlay rasterizer). | **yes, outside the app** (other PDF readers, Drive thumbnails); in-app screens identical | none in the app; e2e 08 checks the file |
| B-D2 | After deleting, reordering or inserting pages, `pdfPageIndex` is the export position but is resolved against the clean original, so a later export can copy the wrong original page (DEFECT, §5.3). | Each PDF page keeps its provenance (source asset + page index); exports copy the right page. | Evident data bug. | **yes** (only in the affected documents) | open: PDF doc after reorder (fixture) |
| B-D3 | Overlays on PDF pages with `/Rotate ≠ 0`, a non-zero MediaBox origin or CropBox ≠ MediaBox are misplaced in exported files (QUIRK/DEFECT, §2.2). | Ink is placed with CropBox origin and rotation. Editable coordinates are unchanged. | Evident export bug. | **yes, outside the app** | — |
| B-D4 | Raster-path exports of imported PDF pages come out at 75 % of physical size (QUIRK, §2.2). | Gone with the raster path (pages keep their size). | Evident bug. | **yes, outside the app** | — |

### 2.4 Collaboration and security (spec/collaboration.md §12, §16)

| Id | 5.18.0 | v6 | Why | Visible |
|---|---|---|---|---|
| B-C1 | The live signalling key property `ihn_live_key_v1` matches the `ihn_live_` preview prefix and is fetched as a preview file: a 404 every 3 s. | The 5.x signalling/preview mechanism is not used (SYNC.md). | Evident bug; also wasted requests and battery. | no |
| B-C2 | The signalling key is stored in public file `properties`, readable by viewers. | No signalling key exists (B-Y4). | Security. | no |
| B-C3 | Peers are never checked for edit rights; a viewer's snapshot is merged additively and re-uploaded by editors. | Only installations whose relay files are sealed by an editor-only property write can connect or contribute ops; viewers never send ops. | Security (REQUIREMENTS §6). | no |
| B-C4 | A journal op for an unknown page throws and blocks that source until the page arrives (hazard 7); history-prefix conflicts retry forever (hazard 8). | Ops are order-independent by design (ARCHITECTURE §4.2); no blocking states. | Evident bugs. | flow (faster convergence) |

---

## 3. Consequences of the new design (not bugs; the user should know)

| Id | 5.18.0 | v6 | Why | Visible | Affected parity states / expected-diff rule |
|---|---|---|---|---|---|
| N-1 | Every saved edit eventually rewrites the PDF in Drive (debounced 0.04–3 s, often several uploads per minute while writing, by every editor). | Edits sync instantly as operations; the PDF in Drive is rebuilt by one device (the scribe) after 10 s idle, by a device leaving alone, and on user Export (SYNC §14). Other PDF apps and Drive's own preview/thumbnail/`modifiedTime` see changes after that delay; Drive keeps fewer revisions. | REQUIREMENTS §2, network and battery. | flow | Sweep states that cross time (`open doc → write → Home`: Recents order, card "edited" text, Drive thumbnail) are captured only after **both** apps settle (5.18.0 upload done; v6 export done), so they must not differ. Editor states captured within ~6 s of an edit (pen, highlighter, erasers, selection, images, page delete/insert, undo/redo) are tagged `N-1` and may differ **only inside the save indicator dot** (5.18.0 `saved` green after its upload, v6 `paused` until the relay flush); `tests/v6/parity/support/editor.mjs` `SAVE_DOT`. No other state may differ. |
| N-2 | The save indicator's `saved` means "PDF uploaded to Drive"; Home's pending badge means "outbox upload pending". | `saved` and "no badge" mean "every own edit is sealed in the Drive relay" (ARCHITECTURE §6.6); `building`/`uploading` appear while an export runs. Same classes, colours and badge texts. The save-details popup lines that described PDF build phases describe the export; the error report's `<phase>` may be `relay`. W3.1/W5.5 append the exact changed strings here before merging. | Follows N-1. | **yes** (save-details popup text, error report phase) | `export/save details popup`: only the listed lines differ. Save-indicator and badge states: none (captured after settling). |
| N-3 | A 5.x device can open and edit any document. | Documents saved by v6 carry a fence: a still-open 5.x tab cannot open them (it shows its "could not open" error) until it reloads into 6.0.0. Anything a 5.x device uploads later is merged, never overwritten. | REQUIREMENTS §4. | flow (stale 5.x tabs only) | — |
| N-4 | Version history travels inside the PDF (`IH_VERSIONS`, 3.5 MB budget; entries over budget silently stay local). | Each editor captures its own versions (same moments, coalescing and caps); versions travel with the document's operations, so every collaborator sees the same timeline; the export carries the newest within 3.5 MB; imported 5.x history is kept. | Collaborative by design. | no (same UI) | — |
| N-5 | The web service worker uploads the outbox on `sync`/`periodicsync`; a hidden `?offline-worker=1` iframe uploads while the app is open. | No service-worker background run and no iframe. Edits are sealed in the Drive relay as they happen and on `pagehide` (keepalive); a pending PDF export completes in the Android WorkManager headless page (same `InhouseBackground.complete({busy,pending,errors})` contract) or in the next session of any editor. | A service worker cannot start the PDF worker; less code; nothing is lost (edits are already in Drive). | no | — |
| N-6 | When IndexedDB is blocked, the document metadata is backed up in `localStorage` (`notebook-data-v3`). | When IndexedDB is unavailable the session keeps the document in memory, sends edits to Drive at once, and shows 5.18.0's local-save error state until they are sealed; leaving waits for the seal. No localStorage backup. | Removes a legacy layer; Drive becomes the durable copy within seconds. | **yes** (only when storage is blocked) | — |
| N-7 | 5.x local databases and caches persist forever. | After the one-time migration, once every migrated edit is sealed in Drive, no 5.x tab is open and no 5.x tab wrote since, the 5.x databases and `inhouse-media-*` caches are deleted. | REQUIREMENTS §4; frees device storage. | no | — |
| N-8 | `notebook-view-mode-v1` is written on every view switch but never read. | Not written. | Dead state. | no | — |
| N-9 | pdf.js, pdf-lib and jsPDF load at every start. | pdf.js and pdf-lib load on first need; jsPDF is gone. | Lighter boot. | no | — |
| N-10 | On WebViews older than Chrome 96 the app runs (JS). | v6 needs WebAssembly reference types (Chrome/WebView ≥ 96) and shows "update Android System WebView" otherwise. | Platform requirement of Rust 1.90's wasm target. | **yes** (very old WebViews only) | — |
| N-11 | Page rows and timeline rows carry 5.x string ids in `data-page-id` / `data-version-id`. | They carry v6 ids (hex of the 128-bit id). | Ids are 128-bit in the model; not visible. | no | DOM diagnostics normalise these attributes by order of first appearance (TESTING §3.2). |
| N-12 | Creating a document offline always works (`local-` id, `Created on this device`). | Works the same while the device holds reserved Drive ids (20 for documents, then up to 50 shared with the library queue, refilled whenever online); with none left, creation shows 5.18.0's `Failed to create PDF`. | A document gets its final Drive id at creation, removing all re-keying code. | flow (rare) | — |
| N-13 | The offline library queues work while offline: a PDF chosen in Upload file becomes a `local-` outbox document, New folder creates a pending local folder, and Save offline downloads a document that has no copy on the device. | Since 6.3 New folder, Upload file, rename, move, star, colour, bin and restore work without a connection and show at once also with one (no `Moving file...` overlay); waiting items carry the badge of waiting documents (`Saved offline` / `Waiting to upload`), folders included. A queued upload can be organised but not opened until Drive has it. When a change could not be applied, one line in the status under the search box says so. Copies need a connection. Save offline pins a document that has a copy on this device; without one it shows `Open this document once to keep it offline` (offline: 5.18.0's `Connect once to download this document`). | ARCHITECTURE §7.1 "Library queue". | flow | none (offline-only flows; no parity state) |

### 3.1 Sync (SYNC.md)

| Id | 5.18.0 | 6.0.0 | Why | Visible |
|---|---|---|---|---|
| B-Y1 | Same-account devices without a P2P route saw in-progress ink through Drive "live preview" files (100–400 ms frames). | In-progress ink only over P2P; without P2P the finished stroke arrives through the relay (< 4 s P95). | Preview files cost a Drive write every 100 ms per writer and a read every 100–300 ms per reader. | flow |
| B-Y2 | Journal files lived in the private `inhouse notes` folder (same account only). Removing someone from a document removed their access to everything. | Relay files live in a link-readable, non-discoverable `Inhouse Notes sync` folder whose file ids are published only to the document's readers. The mutable relay file moves to a new id daily and whenever the document's permissions change. **Residual:** a removed person who saved file ids can still read, until the next PDF export deletes them, the archive and asset files they could already see, plus at most one more relay write per device made before that device noticed the removal; group-membership changes are bounded to one day. | Cross-account collaborators and viewers read edits without copying permissions. | no (security trade-off for the user to approve) |
| B-Y3 | No extra folder. | A folder `Inhouse Notes sync` appears in the user's My Drive root (in Google Drive's own UI; hidden inside the app). Deleting it is harmless (it is recreated; edits since the last export are re-sent). | Needed by B-Y2. | **yes, outside the app** |
| B-Y4 | The P2P signalling key was readable by viewers and peers were not checked for edit rights. | No key exists; signalling offers/answers travel in editor-sealed relay files; only proven editors connect. A viewer of the document can read the editors' connection offers (which contain their IP addresses) for at most 60 s while a connection is being set up; it cannot use them to connect. | Security finding fixed with the least code; encrypting offers would add a key-exchange layer only to hide IP addresses from the document's own readers (open question in BUILD-PLAN). | no |
| B-Y5 | Signed-in viewers saw changes only through PDF re-downloads (1.8–20 s). Presence online window 13–61 s with sticky misses. | Signed-in viewers get changes through the relay (< 4 s P95). Present = record changed within 120 s (measured on the viewer's own clock) or an open channel; leaving devices disappear at once. The popup's `Última actividad` of another device is likewise on the viewer's clock: now while a channel is open, else when its record last changed (5.18.0: the other device's last heartbeat, on its clock). Signed-out public links are unchanged (5.18.0 poll). | Network documents. | flow |
| B-Y6 | Every editor uploaded the PDF, so Drive's "modified by" was usually the last writer. | Automatic exports are written by the scribe (smallest installation id present), so "modified by" in Drive may name another collaborator. | One export instead of one per editor. | **yes, outside the app** |
| B-Y7 | Unlimited tabs. | A browser profile can edit with up to 256 tabs at once; a 257th tab opens documents in 5.18.0's read-only viewer state. | Per-tab actor slots. | no (practically unreachable) |
| B-Y8 | Cross-account changes without P2P needed a whole-PDF save + poll (0.6–20 s). | Relay-only changes arrive in < 4 s P95 (typ. 1–3 s); writes are capped at one per 2 s per device to stay within Drive's per-file limits. | Network documents within Drive's limits. | flow |

## 4. Kept on purpose (5.18.0 oddities reproduced exactly)

Reproduced because they look intentional or are part of the byte-identical UI: every session starts in Read mode;
mouse drawing needs "Draw with finger"; `Ctrl+Z`/`Ctrl+Y` only with Ctrl and lowercase keys; recolouring a selection
also recolours selected highlighters with the pen palette (Q9); the highlighter's live preview differs slightly from
its committed rendering (Q5); the dead `#status-bar` markup and unused CSS stay in the copied stylesheet; Spanish
strings (`Actualizaciones · A/B`, `Abre la app Android para instalar.`, `Cerrar`, `Actividad del documento`, the export
loading texts); `installedVersion:'1.0.2'` updater fallback; the PDF Info `Title 'Cuaderno Digital'`; `public=1` in links
is decorative and `mode=edit` grants the writer flow; Escape closes only the photo modal in the editor; the "Inhouse
Notes" folder lookup matches a folder of that name anywhere in Drive; Import PDF replaces the open document's pages.

---

## 5. Candidates for the user's decision (kept as 5.18.0 unless the user says otherwise)

| Id | 5.18.0 behaviour | Possible change |
|---|---|---|
| Q-1 | `#drive-status` is hidden by CSS, but an error/upload message forces it visible permanently (spec/home.md §12.2). | Hide it again when the message clears. |
| Q-2 | Starred ignores the search term; cached Recents/Starred/Shared also ignore it (§12.3). | Filter all lists by the search term. |
| Q-3 | Lists never page: > 24 recents/shared, > 12 starred, > 100 per folder are truncated (§12.4). | Load more on scroll. |
| Q-4 | The new-PDF picker pre-fills the previous document's name; copy pre-fills `Copy of X.pdf` with a visible `.pdf` (§12.5). | Empty name / no `.pdf` suffix. |
| Q-5 | The web "Download APK" link is pinned to Android 1.0.11 (spec/shell.md §19.4). | Point to the latest release (the catalog's B or A latest). |
| Q-6 | Home auto-refresh (30 s) refreshes only Recents and the open folder (§12.10). | Also Starred/Shared. |

Release scope: §2 and §3 (including §3.1) are approved. §5 keeps its current defaults. The parity report
lists every state that differs and the id that explains it.

## 6. N-2 — exact strings of the save indicator and the save-details popup (appended by W3.1)

Source: `rust/crates/ihn-app/src/doc/save_state.rs` (`derive`, `present`); 5.18.0: `getSavePresentation`,
`renderSaveDebugPopup`. Markup, class names, row order (`This device`, `Google Drive`) and every string not listed
here are 5.18.0's. "Unsynced" = own batches not sealed in the relay, or the document not created in Drive yet.

| Where | 5.18.0 | 6.0.0 |
|---|---|---|
| Indicator class | `building` never set by `getSavePresentation` (phases: error, saving, uploading, syncing, paused, saved) | `building` while this device builds an export |
| Indicator title, phase `uploading` | `Saving to Google Drive` (upload) / `Checking Google Drive` (verifying) / `Preparing Drive copy` (other) | `Saving to Google Drive` (relay write with own batches, export upload) / `Checking Google Drive` (export `Checking`) / `Preparing Drive copy` (export `Merging`, `Preserving`; also the title of phase `building`) |
| Short label, phase `building` | — | `Syncing` (as `uploading`) |
| `Google Drive` row, an export running | outbox: `Checking Drive` / `Preparing` / `Merging changes` / `Uploading`, else `Syncing`; live save: `Uploading` / `Checking Drive` / `Preparing` | export phase: `Checking Drive` / `Preparing` / `Merging changes` / `Uploading`, and **new** `Keeping both versions` (export `Preserving`; 5.18.0 showed `Syncing` for that outbox phase) |
| `Google Drive` row, relay write in flight with own batches | — | `Uploading` |
| `Google Drive` row, unsynced, nothing running | `Waiting`, or `Retrying` / `Upload failed` while `driveSavePhase === 'retrying'` | `Waiting`, or `Upload failed` when the last relay write or export failed (`Retrying` is gone: retries are the engine's) |
| `Google Drive` row `Strokes saved` | ink journal acknowledged while the PDF upload is pending | everything sealed in the relay while an export is still pending (ARCHITECTURE §6.6) |
| `Google Drive` row `Needs attention` | `driveSaveBlockedReason` (pages that could not be recovered) | not shown (that failure mode does not exist; a failed export is `Upload failed`) |
| Notice line | local error: `Keep this document open and retry.`; blocked: `Some pages could not be recovered. Keep this document open.`; else the outbox error text | local error (also degraded storage, N-6): `Keep this document open and retry.`; else the detail of the last sync error while unsynced |
| Button | `Retry save` / `Save now` / `Reconnect Drive`; `Save now` runs `queueSave` then the outbox upload | same labels; `Save now` / `Retry save` ask the sync binding for an immediate relay flush (`save_state::SIG_SAVE_NOW`) |
| Popup detail sentences (`driveDetail`, `localDetail`, `detail`) | computed, never rendered by `renderSaveDebugPopup` | not computed |
| `#save-timestamp` | `Last saved <t>` title, element `hidden` and `display: none` | not written (never visible) |

## 7. After 6.0.0: pen writing (W7) — **approved by the owner on 2026-11-21, released in 6.1.0**

Differences from the published 6.0.0 (`488f6d7`). Details and tuning: `docs/v6/NOTES-W7-pen.md`.

| Id | 6.0.0 | Proposed | Why | Visible |
|---|---|---|---|---|
| W7-1 | Pen ink is a fixed-width line; the pen pressure is stored with each point but never used. | Pen ink is a filled outline whose width follows the smoothed pressure (6.2.1: very slight, ×0.85 at the lightest touch, about ×1 at normal writing pressure, ×1.15 at full pressure, changing gradually). Strokes whose pressure does not change (mouse, touch, older documents) keep exactly the chosen width; their edges are antialiased slightly differently (a filled outline instead of a stroked line, at most a few levels on edge pixels). Same geometry live, on the page, in thumbnails, in other devices' live view and in the exported PDF (a filled vector path). The highlighter and the stored data are unchanged. | The owner found writing unsatisfying; ink that responds to pressure is what handwriting apps do. | **yes** (every pen stroke: clearly for strokes with varying pressure, including older ones; edge pixels only for the rest). Parity: every capture allows differences inside the v6 pen-stroke boxes (`editor.pages.ink`). |
| W7-2 | — | While the S Pen side button is held (or with a stylus eraser end), the pen erases with the eraser mode chosen in the eraser menu; releasing it writes again. The toolbar keeps its tool. The context menu the button can open on the page is cancelled. | Requested by the owner. | flow |
| W7-3 | The live ink ends at the last pen sample. | Withdrawn in 6.2.1 at the owner's request (the predicted tip distracted). Same as 6.0.0. | — | no |
| W7-4 | A stroke was drawn again as one shape when it was finished or the page repainted: its edges changed a little when the pen lifted. | It is drawn in windows whose ends depend only on the points before them, the same ones while writing and in every later repaint: no pixel changes. Whether a pen has pressure is decided by its first 8 samples. | Requested: no difference between the stroke while writing and afterwards. | yes |
| W10-1 | — | Notebook companion: a toolbar button (the Inhouse Learn lamp) connects the person's own model (OpenRouter or Claude key). When the pen rests 2.2 s after new writing, the model gets a picture of the part of the page on the screen and may answer by hand beside it, in the pen's colour half way to white. That ink is never an item: it is not in the document, the history, Drive, the PDF, thumbnails or other devices. A new answer replaces it, the eraser rubs out a phrase, closing the notebook drops it. Without a connected model nothing is sent. | Requested by the owner. | toolbar button, menu, dialog |
| W10-2 | — | The companion's handwriting is the app's own alphabet (`ihn-core/src/hand.txt`), with several forms per common letter and small changes in size, slant, height, spacing and pressure, so that no two letters are alike. 6.4.1: LaTeX is laid out in two dimensions (`hand/formula.rs`) and written with the same letters; bars, roots and brackets are pen strokes. | Requested by the owner. | companion only |
| W10-3 | On the first sign-in, Home could show the documents and then empty itself until the next refresh, when the account's name came after the lists. | What is on the screen stays. | Defect. | no |
| W10-4 | – | The companion's button opens a small panel at the top right instead of a menu. The person can talk (one utterance at a time, turned into text by the browser's or the system's recogniser) or type; the words go to the model with the picture and the answer is written on the page. The microphone opens with the panel unless it was closed there before, and closes with the panel, in read mode and when the app is hidden. The panel shows the credit left when the provider tells it. | Requested by the owner. | companion only |
| W10-5 | – | With "Read my Drive" on (off by default) the model may list files of the person's Drive and look at pages of PDFs, Google documents, pictures and text files (`agent/files.rs`): `GET` requests only, at most eight look-ups for an answer, only files that a list showed. What it reads goes to the provider of the model. | Requested by the owner. | companion only |
| W10-6 | – | An answer can hold drawings with values that the person moves with the pen, the mouse or a finger, or that move by themselves for 20 s, and texts under a cover that opens at a touch (`agent/live.rs`). The model only describes them; its formulas are worked out by the app, which runs no code of the model. They are never saved. Any tool but the eraser holds them, in Read mode too. | Requested by the owner. | companion only |
| W10-7 | The companion's panel had dark text at night; "Listening…" could show without an open microphone; on phones the gap between the word and the switch of the Read/Edit button did nothing. | The panel follows the app's theme. The microphone is asked for before the recogniser starts, "Listening…" shows only once it is open, and a recogniser that never starts is given up after 6 s with a message. The whole button reacts. | Reported by the owner; defect. | no |
| W10-8 | – | With "Read my Drive" on, the model can open a PDF, Google document, picture or text file beside the notebook (`agent/beside.rs`): in the left half, or below in portrait and on phones. The notebook's page and the toolbar move into the room that is left and go back when the file is closed. The model can write over the pages of the file in its lighter ink; that ink is drawn on the screen only and is never sent to Drive nor put in the notebook. | Requested by the owner. | companion only |
| W10-9 | A page of an imported PDF could stay white until the document was opened again, when the page asked for its picture just before the document was announced as open. | It is drawn. | Defect. | no |
| W10-10 | In the Android app the companion said that voice does not work. | From app version 1.0.30 the recogniser of the device listens (`.github/android/performance/InhouseSpeech.java`); an older app is told to update. | Requested. | yes |
| W10-11 | A file beside the notebook was on the left and took half of the screen. | It is on the right; a bar shares the room (25–75 %, also with the arrow keys), a button moves it to the other side, and this device remembers both. On a narrow screen it is below and the bar changes its height. | Requested. | yes |
| W10-12 | The companion forgot the conversation when the notebook was closed. | Each notebook keeps its own (the last 30 turns, with their page, of the last 20 notebooks) on this device, outside of the document. It goes with the connection to the model or the account. | Requested. | yes |
| W10-13 | The microphone closed after every sentence and silence, while the companion answered and when they typed. | It stays on until its button turns it off, also for the next time. It rests while the panel is closed, the notebook is out of sight or its settings are open. What is said before an answer comes goes with the question. | Requested. | yes |
| W10-14 | The companion saw only the part of the page around what is on the screen, and each earlier answer was cut to 300 characters: it forgot an exercise that it had given. | It always gets the whole page they are on and the list of written pages, and looks at up to 4 pages at a time by itself (`agent/leaves.rs`; also without Drive). Its answers are kept word for word (12,000 characters a notebook), also the text under a cover, and a look without an answer pushes none of them out. | Requested. | yes |
| W10-15 | An answer took the place where they were about to write. | The rest of their last line and the lines below it stay free (`ink::next`): the model is told so, and whatever it says, the writing moves to another empty part of the page when there is one. | Requested. | yes |
| W10-16 | The companion answered by itself also with its panel closed. | It speaks by itself only while its panel is open; closing it calls off what is on its way. What is written already stays; a draft goes. | Requested. | yes |
| W10-17 | It could never write into the document. | When they ask for it in words, it shows a draft in its light ink with a question in the panel. "Sí" or ✓ makes it strokes of their pen (one undo step); "no" drops it; "un poco más abajo" moves it. Never by itself. | Requested. | yes |
| W10-18 | "Borra todo" was a question for the model, which could not rub out its notes on the file beside. | Understood on the device at once (`agent/words.rs`), on the page and on the file; the model can rub out its own writing too. | Requested. | yes |
| W10-19 | The file beside had one size. | Two fingers, Ctrl and the wheel, a double tap or the model make it up to five times as large. | Requested. | yes |
| W10-20 | Each notebook had its memory. | There is one for all notebooks of the account too, on this device: listed in the menu with a button to forget. It can ask when a notebook is edited, and what goes on every page is written on each new one. | Requested. | yes |
| W10-21 | The microphone expected the language of the device until another was chosen. | The model names the language they speak, once, while none is chosen. | Requested: better recognition. | yes |
| W10-22 | "Thinking…" also showed while the companion looked at new writing by itself, and after turning the microphone off or on. | It shows only while it answers something that they asked. The microphone's button asks nothing: half a sentence stays in the field. | Requested. | yes |
| W10-23 | Every sentence heard started the question again, and a step that never ended left it "thinking" for good. | What is said later than 2.5 s after a question waits for its answer. A step without progress is given up (12 s; the model has 60 s) and the question returns to its field. | Requested. | yes |
| W10-24 | The companion guessed positions by eye and the app moved its text to a free place. | Its pictures have rulers, it is told the measures and the print of the paper, it can enlarge a part, and it can write exactly inside a box or at even distances. What must be in an exact place is checked once in the background. | Requested. | yes |
| W10-25 | The companion's answer appeared when all of it had arrived. | Every item is written as soon as it is complete, while the rest is still on its way (`talk::Heard`). A draft and what goes with a file still wait for the end. An answer that breaks off keeps what came. | Requested: faster. | yes |
| W10-26 | It forgot which files they work with, and what it had found out, when the conversation got long. | It remembers by itself, on this device, the files opened beside each notebook with their page and how often, and takes short notes for itself (`agent/desk.rs`). The notes are in its menu, each with a button to forget it; all go with the connection to the model. | Requested. | yes |
| W10-27 | They had to copy the statement of an exercise. | When they begin an exercise whose statement it can find in a file or another page, it offers it as a draft with ✓ and ✗. Never by itself, never from memory; writing on drops the offer. | Requested. | yes |
| W10-28 | The companion always wrote with the app's alphabet. | "Write like me" in its menu, or asking for it with words: it takes up to 84 lines of ink from the open notebook and the others on this device (`agent/letter.rs`), the model that they connected reads them, `hand::own` cuts them into letters, and the model points out the letters that came out wrong. It writes with up to four forms of each letter, their lean, spacing and size; a character that they never wrote comes from the app's alphabet. What the companion wrote in a notebook is not learnt from. Without ten of the fourteen most common letters it says so and changes nothing. The letters stay on this device and go with the connection to the model. | Requested. | yes |
| W10-29 | On a file beside the notebook only the companion could write. | Their pen writes on it too, and the mouse with the tool of the notebook in Edit mode; fingers move the file. The side button of the pen, or the eraser, rubs out. It is only on the screen (`agent/pencil.rs`): neither in the file, nor in Drive, nor in the notebook, and it goes when the file is closed, with "Clear" or with "borra todo". The model is told where the marks are. | Requested. | yes |
| W10-30 | Moving, colouring or erasing something written needed the lasso. | It can be told to select a part. The part is shown in the usual box, with any tool, and words move it (also "un poco", centimetres, squares), turn it, make it larger or smaller, change its colour or thickness, copy, erase and undo it. Words that are plain are understood on the device, without the model. What it erases without having been selected before is shown first and waits for their yes. | Requested. | yes |
| W10-31 | Pages went by with the hand only. | "Página siguiente", "baja un poco", "a la derecha", "ve a la página 5", "al principio": in the notebook or in the file beside it, whichever was named or used last. | Requested. | yes |
| W10-32 | Nothing showed whether an answer was on its way. | Three small dots, not quite level, come one after the other behind the last words, only once the model has said that it will answer. | Requested. | yes |
| W10-33 | "Write like me" had to be turned on and learnt once. | It is on unless turned off, and learns by itself: first from the notebooks that there are, then from what they write, a few lines at a time. What it learnt adds up. The letter is theirs made tidy: the middle of their alike forms, with even proportions. The app's own alphabet has softer curves and more variation. | Requested. | yes |
| W10-34 | What it wrote ignored the paper. | It finds the lines, squares or dots of the page in its picture, whatever the page is, and writes on them, with whole steps between its lines. Without any, as before. | Requested. | yes |
| W10-35 | Its letter, learnt from theirs, went a long way towards the drawn alphabet: everyone's looked alike. | Their proportions (stems, tails, width, spacing, lean) are measured and kept, also for letters not learnt yet; a letter goes towards the drawn one only as far as it takes to read it. Half letters and ink of the letter beside are left out. | Requested. | yes |
| W10-36 | The companion's panel had six controls and eight rows, and showed what they said as they said it. | A pill: the bulb (a ring while it listens, turning while it thinks), waves while they speak, the microphone. The bulb opens a card with the field, the models and the credit. Their words are never shown. "Write like me", "Answer when I pause" and Drive are always on. | Requested. | yes |
| W10-37 | What they said was answered only when the recogniser called the sentence complete; turning the microphone off dropped it, and the model could stay silent. | 0.9 s of silence ends a sentence, also when the microphone, the page or the settings close in the middle. It is always answered, unless it is clearly not for the companion. | Requested. | yes |
| W10-38 | The recogniser wrote down what they said, in one language. | With OpenRouter the model gets the sound itself (16 kHz, only the parts with a voice, at most 30 s), in any language. For a model that cannot hear, a small one writes it down. With Claude alone, or without a way to record, the recogniser still listens. | Requested. | yes |
| W10-39 | One model answered everything. | A decision model picks a quick or a thinking model for each question (2.5 s at most, while the picture is made); without its answer the quick one begins and hands over what is too hard. Both can be chosen, and the choice can be switched off. | Requested. | yes |
| W10-40 | Another model chose between a quick and a thinking one. | One model answers everything: the one that was "Thinking". A connection saved before keeps it; the choice and the quick one are ignored. | Requested; the quick one cost more than their own. | yes |
| W10-41 | The panel had the lamp, four dots or a loader, and the microphone, which did not look on while it thought. | Two buttons. A golden aurora (`agent/aurora.rs`) runs from the microphone to the lamp and follows how loud they are, also while it thinks; the lamp glows while it thinks. A question shows ✕ and ✓, and the lamp only if the microphone is off. | Requested. | yes |
| W10-42 | What they said while an answer failed or never came was lost. | It is answered next. | Defect. | yes |
| W8-1 | On phones a document card reserves the full 40 px menu target, so "Shared plan" breaks inside a word ("Share / d plan") and dates lose their day. | The label uses 12 px of the empty side of the target and words never break inside when they fit a line. The menu target keeps its size. | Polish; same look. |  |

## 8. Saving (`docs/native/SYNC-AUDIT.md`)

| Id | 6.3.1 | Now | Why | Visible |
|---|---|---|---|---|
| S-1 | The dot turns green when Drive's PDF has all strokes and visible images. | It also waits until the PDF has the version snapshots that this device holds. | They exist nowhere else. | dot, a few seconds |
| S-2 | A document with images or versions, reopened without a connection, can be green although nobody has checked them. | "Offline" until Drive has been asked. | Green must be confirmed. | dot |
| S-3 | Unsent edits are only in IndexedDB. | A second copy in `localStorage` until they are sent. | A browser can drop its database. | no |
| S-4 | A new version entry causes no upload of its own beside another device. | It can cause one more PDF upload. | S-1 | no |
| S-5 | A large PDF waited up to 60 s after the upload before it, also when they had stopped. | Six seconds after their last stroke it is sent, at most once every 10 s. | The dot turned green late. | dot, sooner |
| S-6 | Every save drew and compressed the ink of all pages (a notebook of 100,000 strokes: 55 s), with coordinates of four decimals. | The ink of pages that did not change is copied from the export before (3.4 s; the first one 13 s). Coordinates have two decimals: at most 0.005 px away, and the PDF is about 30 % smaller. | The dot turned green late. | dot, sooner; smaller files |
| S-7 | A pen contact stopped the PDF that was being made, with its worker. A large notebook whose PDF takes longer than the pauses of its writer was saved in the journal and between devices, but not as a PDF. | The PDF that was begun is finished and not uploaded; the next one takes over its ink. | As S-6. | none, except the dot, sooner |

## 9. Opening

| Id | 6.10.1 | Now | Why | Visible |
|---|---|---|---|---|
| O-1 | A notebook opened at the top of its first page. | It opens where it was left on this device (`notebook-places-v1`), with its zoom. One left at its top opens there. | Requested. | yes |
| O-2 | A change of the size of the window while a notebook opened put it back at its top. | It stays where it was left. | Defect. | yes |

## 10. The companion's connection (6.18.3)

| Id | 6.17.2 | Now | Why | Visible |
|---|---|---|---|---|
| K-1 | The key and the chosen model were only on the device: signing out or installing again lost them. | A copy is in the `appProperties` of an empty file of the person's own Drive ("Inhouse Notes – AI connection"), which Drive shows to this app alone. A device without a connection takes it after signing in. Never in the sync folder, which is shared by link; files of other people are not looked at. | Requested. | yes |
| K-2 | "Disconnect" forgot the key on the device. | It also takes it out of the Google account and bins the file. Signing out only clears the device. | K-1 | no |

## 11. Who else is here (6.24.0)

| Id | 6.23.0 | Now | Why | Visible |
|---|---|---|---|---|
| P-1 | A photo per device, with save rings, a pulse while linking, and device and link badges. | A photo per person, up to three and "+n". It fades in and out once; nothing moves in between. | Requested. | yes |
| P-2 | The popup listed accounts, e-mails, places, times, link and save states, with a title and a close button. | A name and its devices per person. Any touch or Escape closes it. The own device is not listed; the own account is "You" when it is open elsewhere. | Requested. | yes |
| P-3 | An open window heard of a release when it started or was shown again on Home. | Also four seconds after leaving a notebook, and never before its export to Drive has ended. | A device that lives in the editor stayed on the old release. | yes |

## 12. What the companion writes (6.25.0)

| Id | 6.24.1 | Now | Why | Visible |
|---|---|---|---|---|
| C-1 | All its ink had the colour of the pen used last. | The model gives each item, and each part of a drawing, one of the three pens (`color`); without one it is still the pen's. A draft keeps its colours in the notebook. | Requested. | yes |
| C-2 | The three dots after the writing came only once the model had said that it answers, which is just before the text. | They come as soon as the question is sent and go when the model says no. After two notes in a row without an answer they wait for its yes again. | Requested. | yes |
| C-3 | The model was told to stay silent unless something was asked; answers that could not be read, failures of a kind told before, and a setting that no longer has a switch left writing without an answer in silence. | It answers whatever can be meant for it. An unreadable answer is asked once more, a failure is told once a minute, opening the panel starts afresh, and the old `auto: false` is ignored. | Requested. | yes |
| C-4 | A new answer avoided the pale ink of the last one, which then went away and left a gap. | It takes that place, if it is on the screen and near what was written since. Drawings, boxes and circles stay where they belong. | Requested. | yes |
| C-5 | Asked whether something is right, it answered beside it. | It corrects on the writing in red: a circle that the app fits to the ink (`around`), an arrow and a short note. | Requested. | yes |
| C-6 | Each answer replaced all of the last one. | The model keeps the parts that still help on the same matter (`keep`), and its answers are a line or two unless more is asked for. | Requested. | yes |
| C-7 | A circle or an oval was drawn as a slanted line. | It is round. | Defect. | yes |
| C-8 | A letter that they make very differently was thrown away when learning, or pulled to the drawn one. | Three sure ones that look like each other are how they make it, and it is written so; the notebooks are read once more. | Requested. | yes |
| C-9 | It learnt letters only from lines of text, so that digits kept the drawn form. | Sums and equations in one line teach it their digits and signs. | Requested. | yes |
| C-10 | The model was told that simple formulas need no LaTeX, and sent most of them as text. | It is told to use LaTeX from the first time, and a formula that comes as text (`(a + 1)/2`, `sqrt(x)`, `x^2`) is written as one; units, dates and words stay. | Defect. | yes |
| C-11 | On an exercise it often wrote all the steps. | One step, the next one, unless all of it is asked for. | Requested. | yes |
| C-12 | An explanation was text beside the page. | It is written on what is there (`about`): the app circles or underlines their ink, finds a free place for the words and draws the arrow to them, clear of other ink. | Requested. | yes |
| C-13 | What was answered already could be answered again: writing that came while the answer arrived was asked together with the old one, a sentence that ended then was a new question, and marks got a second look that could rewrite the answer. | Only the new writing is asked; the model is told what was said meanwhile and what it has answered; only words in a box get a second look, and it cannot change them. | Defect. | yes |
| C-14 | Every question could go to another provider, which read all the instructions at full price; a mark on the page cost a second question; writing down a recording had the model think first. | One `session_id` keeps the provider and its cache; one question for an answer with marks; the recording is written down without thinking. | Cost. | no |
| C-15 | Each text of an answer looked for a place by itself: between the lines of another one, over the strips and the frame of the page, or outside it. With a circle or an underline in the answer their order was not kept, nor while it arrived. | The texts of an answer are one column in their order, inside the frame of the page or its margins and clear of what is printed (`Map::study` tells frames, tables and text from lines, squares and dots). If it has no room on the screen it is written smaller and with its lines nearer, and if it runs out of room while it arrives all of it takes a better place. The model is told the empty parts of the page. | Defect. | yes |

## 13. Opening and releases (6.26.0)

| Id | 6.25.4 | Now | Why | Visible |
|---|---|---|---|---|
| O-1 | A notebook with an old copy showed it for up to a minute when a request failed or was slow, and for ever when the session had run out and Google's script was still loading. | See SYNC.md §9.2; a request before the script waits for it (20 s at most). | Defect. | yes |
| O-2 | Opened straight into a notebook, a new release was not taken until going Home. | It is, while nobody has touched the page. | Requested. | yes |
