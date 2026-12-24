# Adversarial review of the native app: host, UI runtime, Kotlin shell

Reviewed 2026-12-24, 00:00 to 00:42 UTC, on `work/unified` (`548d0e0` to `662cbba3`) plus the authors' uncommitted working
tree. The authors were writing during the review and fixed most findings within minutes, so each finding has a state:

- **OPEN**: still in the working tree at 00:40 UTC.
- **FIXED, checked**: fixed in the working tree, and my reproduction now passes.
- **FIXED, read**: fixed in the working tree; I read the change but did not run it.

Many fixes are in `bafc0cf0`, `efc9974b` and `a7339f4b`; the rest was **not committed** when this was written. Line
numbers are of `548d0e0` for fixed findings and of the working tree for open ones.

**How things were checked.** "Measured" and "Reproduced" mean a scratch crate outside the repository, linked against
these crates (`cargo build -j1`, dev profile, x86-64 Linux). Everything else is by reading. Nothing ran on a phone, an
emulator or a release build, so every statement about Android behaviour, timing or battery on a device is NOT VERIFIED.
Not read: `render/{Layers,Items,Tiles,Fonts,Css}.kt`, `perf/*`, `UpdateSheet.kt`, `ihn-ui/src/{layout/*,style,css/*,
svg,text,hit,html}.rs`, `ihn-native/src/svg.rs`, `ihn-pdf` internals.

| Severity | Found | Open |
|---|---|---|
| CRITICAL | 4 | 1 |
| HIGH | 6 | 1 |
| MEDIUM | 13 | 2 |
| LOW | 10 | 4 |

## CRITICAL

### C1. A partly salvaged document looks complete and can replace the good copy in Drive — OPEN (partly fixed)
`ihn-native/src/store/salvage.rs` `reset`, `rust/crates/ihn-app/src/doc/{session.rs loaded(), open.rs advance()}`

- **Scenario.** A bad page in `store.db` costs one row of `chunks`. Salvage copies the rest. The user opens the document,
  one page has lost its strokes, they write a line, and the export uploads the PDF.
- **Evidence, first state.** The header chunk (id 0) holds the version vector of the whole document, and each page's items
  are a row of their own. Reproduced with `ihn_core`: 3 pages with one stroke each, loaded without chunk 2: no error,
  2 pages with items, `vv` equal to the complete document's.
- **What was fixed (`bafc0cf0`).** Salvage finds the lost rows through the key index and removes the chunks of such a
  document, so that the app takes it from Drive. That works when the document has no journal rows.
- **What is still open.** The `docs` record keeps `exports` and `last_export`. With one journal row `loaded()` answers
  LOADED_LOCAL, `advance()` finds Drive's head in `exports` and does not download, and `ihn-sync/export.rs` builds without
  merging and uploads because the head is the one it knows. Reproduced for the first step in a private copy of `ihn-app`:
  6 items, export `h1` known, one stroke not uploaded, chunks removed: after the reload 1 item, 0 pages, `exports=["h1"]`,
  export needed. The rest is by reading. Journal rows stay until the relay has sealed them, so they are common.
- **Fix.** `reset` also clears `exports` and `last_export` of these records. The head is then unknown: the app downloads it
  and merges it before any export. The same hole exists in the web app when a chunk cannot be decoded (`ok = false` with
  journal rows); `loaded()` should treat that head as unknown too.

### C2. Opening a damaged store deleted every blob file — FIXED, checked
`store/mod.rs:218` (`blobs.collect`), `store/salvage.rs`

- **Scenario.** The database header is destroyed. Salvage cannot open the old file and creates an empty one. `collect`
  then removes every file the empty database does not know: all images and PDFs above 64 KiB.
- **Evidence.** Reproduced: zeroing 100 bytes of `store.db` took `blobs/` from 5 files to 0. After the fix: 5 of 5, and
  the records are read too.
- **Fix made.** Unknown files move to `blobs.orphans` once a salvage has happened; the header is rebuilt on a copy.

### C3. A kill between the two renames of a salvage lost the whole store — FIXED, checked
`store/salvage.rs:39,42`

- **Scenario.** `store.db` is already `.bad-…` and `.new` is not in place yet. The next start creates an empty database
  and then deletes all files as in C2. Rename errors were ignored and nothing was synced.
- **Evidence.** Reproduced: 0 files and an empty scan. After the fix: 5 of 5 files and all records.
- **Fix made.** A synced marker comes first, every step can be resumed, and errors stop the start.

### C4. The engine spun after every tap, and long press never fired — FIXED, checked
`engine.rs:464 status`, `:470 arm`

- **Scenario.** `arm` set the alarm to `Ui::next_deadline()` (end of `:active`, show press, long press, delayed
  animations), but only `Ui::frame` and `Ui::pointer` serve those. A deadline in the past re-armed itself at once.
- **Evidence.** Measured, pumps in 2 s: idle 1; after one tap 124 030; with a resting finger 206 045; frames 0. After
  the fix: 1 and 2 pumps, 1 and 2 frames. That long press never fired without movement was by reading.
- **Fix made.** A passed deadline asks for a frame; `arm` ignores passed ones and those of a hidden window. A test that
  counts pumps after a tap is still missing. `ihn-ui`'s `input_deadline` also ignored `caught`; fixed too.

## HIGH

### H1. Temporary file names repeat after the engine is recreated — FIXED, read
`ihn-native/src/blob.rs:225-234`, `services/Http.kt` (`file?.delete()` after a cancel)

- **Scenario.** The last engine goes away (recreate, `EXIT`) and a new one opens. `Temp::open` empties `<cache>/ihn` and
  counts from 1 again. Pool threads and cancelled OkHttp calls of the old engine still hold paths such as `…/ihn/5`:
  they finish writing into, or delete, the new engine's file 5.
- **Evidence.** Reproduced: two consecutive stores hand out the same first path. The collision itself is by reasoning.
  Consequence: a download or an export blob that is missing or has foreign content.
- **Fix made.** A directory with a random name per opening.

### H2. A canvas that ran out of memory was exported as if complete — FIXED, read
`render/CanvasEngine.kt:280,284`

- **Scenario.** `OutOfMemoryError` or `RuntimeException` during a batch was logged and `TO_BLOB` still answered 0, so a
  page picture with strokes missing went into the PDF. The browser answers 1 after a lost context (`host/canvas.js`).
- **Fix made.** A `damaged` flag per surface, carried through `drawImage`, answers 1; one retry when the batch starts empty.

### H3. Backups cloned the device identity and the Google token — FIXED, read
`AndroidManifest.xml:20`

- **Scenario.** `allowBackup="true"` without rules copied `files/ihn/store.db` to a second phone: same install id, so the
  same `ActorId` and sequence range on two live devices (their edits collide in sync), plus the refresh token.
- **Evidence.** By reading: `kv inst` → `ActorId::tab(inst, slot)`, `session.rs:1130-1171`. Not run.
- **Fix made.** `ihn/` and the secrets are excluded from cloud backup and device transfer. The published APK's behaviour was
  not checked: phones already cloned from a WebView profile would still share an id after the import.

### H4. The text overlay moved the caret and called into the core during a replay — FIXED, read
`ui/EditOverlay.kt:74-78`, `ui/Engine.kt settle`

- **Scenario.** `requestFocus()` ran after `quiet = false`. Android puts the caret at the end, which was reported as a
  user edit inside `Presenter.replay`: the tapped position was lost, and a nested `stream()` could recycle the buffer
  still being read (CONTRACTS §3.3).
- **Fix made.** Focus comes before the selection and stays quiet; `settle` no longer nests replays.

### H5. One lost `blobs` row made every scan of its store fail — FIXED, checked (rest: M1)
`store/db.rs:408`

- **Evidence.** Reproduced: after deleting one row, the scan of `assets` answers "A stored file is missing" for ever.
  IndexedDB returns the record with a Blob that cannot be read. After the fix the scan succeeds.

### H6. A profile whose last write was cut off is never imported — OPEN
`ihn-legacy/src/level/log.rs` (`truncated log record`, `log trailer`, `unfinished log chain`), `store/import.rs` (`is_complete`)

- **Scenario.** Android kills the old app while its WebView is writing, for example when the update is installed right
  after a pause. The log ends in half a record. LevelDB treats that as the normal end of the log. The reader reports an
  issue, so the import is "incomplete". No WebView runs any more, so the profile never changes and every later start
  fails in the same way. The unsent notes stay in the profile and in `salvage:…`, and the user cannot see them.
- **Evidence.** Measured with a profile written by Chromium (Playwright build 1243, 20 records, one per transaction).
  Log cut by 5 bytes: Chromium reads 20 records; the reader finds the same 20 and says `complete=false`. Cut by 1200
  bytes: both find 19, and again `complete=false`. A cut inside the header, between two fragments, or at the end of the
  manifest gives the same (synthetic files). How often a kill leaves such a tail on a phone: NOT VERIFIED.
- **Fix.** As `leveldb/db/log_reader.cc` does: at the *end of the last* log (and of the manifest) drop a cut header, a
  cut payload or an unfinished chain without an issue. Keep the issue anywhere else, and for a wrong checksum.

## MEDIUM

| # | State | Where | Problem | Fix |
|---|---|---|---|---|
| M1 | FIXED, read | `store/db.rs:409` | The first fix of H5 answered a lost row with a 1-byte view of the file, which *succeeds* when the file still exists. | done: a path that does not exist |
| M2 | FIXED, read | `MainActivity.kt:124`, `store/mod.rs Shared::open` | When the store cannot be opened (full disk during a salvage, the 5 s process lock), `create` returns 0 and Kotlin only logs it: empty screen, no reason, no retry. | done: a dialog with the cause and Try again |
| M3 | FIXED, read | `ihn-jni create` → `Shared::open`; `Engine::drop`, `FLUSH` | Salvage copy, blob directory scan, checkpoint and up to 5 s of lock wait run on the UI thread; drop and flush wait up to 2 s each. ANR risk on large stores. NOT VERIFIED on a device. | done: the store opens on a thread. `FLUSH` and drop still wait up to 2 s each on the UI thread. |
| M4 | FIXED, read | `store/db.rs:260` (`tables` cache of the reader) | `delete_database` clears the writer's cache only. Reproduced: delete `a`, create `b`, create `a`; reading `a`.`kv` returns the record of `b`. The app only deletes 5.x databases today. | done: a schema counter for both connections |
| M5 | FIXED, read | `engine.rs import` | An incomplete import is repeated in full before the app at every start: slow start each time while the profile stays unreadable. | done: three attempts per profile state and version (but see M13) |
| M6 | FIXED, read | `store/db.rs:308` | Only a failed *write* asks for a salvage. A store with a damaged page that is only read keeps failing for ever. | done |
| M12 | OPEN | `store/import.rs` (`why`), `ihn-legacy/src/bytes.rs utf16`, `idb/v8.rs MAX_NODES`, `idb/external.rs MAX_WRAPPED` | One unreadable value anywhere, also in a database or setting that the app does not use, blocks every document for ever. Reproduced: a localStorage value with half an emoji (`Invalid("invalid UTF-16")`). By reading: a record of more than 1 000 000 nodes (about 250 000 pen points in a whole-document row of 5.x before 5.16.45, which packed ink) or a wrapped value above 64 MiB. | Decode strings with replacement characters, as `TextEncoder` does in `host/idb.js`. Decide per document: import the ones that are whole, keep the others aside. Bound nodes by the input's size. |
| M13 | OPEN | `store/import.rs import_try` (uncommitted) | The attempt is counted before the profile is read. Three kills during a long import (swiped away, out of memory) end it silently until the next version, with a healthy profile. By reading. | Count only attempts that answered `Incomplete` or an error; keep the notice after giving up. |
| M7 | FIXED, read | `EditOverlay.kt:70` | When the app replaced the text of the focused field, the caret went to 0. | done |
| M8 | FIXED, read | `Services.kt:159` | `CANVAS_ENCODE` took the 16-byte answer of `IMAGE_URL` for the image when the last command failed. | done |
| M9 | FIXED, read | `Http.kt:83` | `OutOfMemoryError` while reading a body: no answer, uncaught on the OkHttp thread. | done |
| M10 | FIXED, read | `MainActivity.kt` `openUrl` | Links in documents could start any scheme. | done (http, https, mailto) |
| M11 | FIXED, read | `MainActivity.kt:137`, `sys.rs:151` | `EXIT` with a URL lost it on recreate. CONTRACTS §3.2 op 19 still lacks the `str url`. | done; update the contract |

## LOW

| # | State | Where | Problem |
|---|---|---|---|
| L1 | FIXED, read | `native/Cargo.toml:17` | `panic = "abort"` in the release profile. Both Android builds override it (`build-android.sh:22`; the Gradle task only in the working tree), but any other release build loses every `catch_unwind`. Set `unwind` here. |
| L2 | OPEN | `Secrets.kt:27` | Any exception deletes the stored secret, also a passing Keystore failure. Not used for the Google session today. |
| L3 | FIXED, read | `host.rs:190` | `tell()` leaves an entry in `asked` for requests that are never answered (16, 18, 19): slow leak. |
| L4 | FIXED, read | `net.rs:168` | A redirect from https to http is followed. The platform blocks cleartext at this `targetSdk`, so it fails late instead of being refused. |
| L5 | FIXED, read | `canvas.rs:127` | The template of an image id survives a reload of the same id with another URL. |
| L6 | OPEN | `Http.kt:105` | `detach()` cancels keepalive requests too; the Rust side means them to go on. |
| L7 | OPEN | `InhouseSyncWorker.kt` | If the 8 min limit hits while `start` is between its check and its `handler.post`, the engine is created after `stop` and keeps its Web Locks until the process ends. Check `done` again inside the post. |
| L8 | OPEN | `MainActivity.kt:48` | The result of a file picker is lost when Android recreates the activity while the picker is open. |
| L9 | FIXED, read | `ihn-ui/src/input.rs` `set_exact` | Freeing one of two dragged scrollers left an endless motion: frames until the next touch. |
| L10 | FIXED, read | `Files.kt` | `file://` items of a drop or paste were opened, also this app's own files. |

## Withdrawn after checking

- Pen samples lost by the raw/move filter of `event.rs`: it is reset on capture, and both events carry the same samples.
- "The shipped build aborts on a panic": `build-android.sh` already set `unwind` (see L1).
- An outdated export worker: `worker.rs` matches `host/export-worker.js` and `export/pdf.rs` message by message.

## Coverage: op → state

"Right" means no difference from the browser executor was found by reading; it is not a test result.

| Family | Ops | Right | Wrong | Not written | Executor |
|---|---|---|---|---|---|
| DOM (1) | 30 | 30 | 0 | 0 | `ihn-ui/src/ui.rs:131 apply`, `dom.rs` |
| Canvas (2) | 57 | 57 | 0 | 0 | `ihn-native/src/canvas.rs`, `CanvasEngine.kt:150-168,314-366`, `Context2D.kt` |
| Effects (3) | 69 | 64 | 0 | 5 | below |
| Synchronous calls | 18 | 18 | 0 | 0 | `host.rs`, `ihn-ui/src/ui.rs:334-380`, `Intl.kt` |
| Render stream (5) | 9 | 5 | 0 | 4 | `ihn-ui/src/render.rs`, `ui.rs paint`, `Presenter.kt:69` |
| `Platform.request` | 20 | 20 | 0 | 0 | `platform.rs`, `Services.kt dispatch` |
| **Total** | **203** | **194** | **0** | **9** | |

Canvas 45, 46 and 57 (encodes), effects `0x22` and `0x23` and request 17 were wrong at `548d0e0` (H2, H5, M1, M4, M8) and count as right
with the working tree.

| Effect | Browser | Native | State |
|---|---|---|---|
| `0x01-03` handles, test, ready | `entry.js:209` | `fx.rs:34` | right |
| `0x10-15` timers, frame, idle | `entry.js:212` | `fx.rs:37`, `timers.rs` | right (C4 was in the engine loop) |
| `0x20` open, `0x21` close | `idb.js:348` | `fx.rs:90,119` | right |
| `0x22` transaction, `0x26` part | `idb.js:377,384` | `fx.rs:120,135`, `store/db.rs` | right with the working tree (H5, M1); order, atomicity and durability right |
| `0x23` delete database | `idb.js:385` | `fx.rs:142` | right with the working tree (M4) |
| `0x24-25` 5.x reader | `idb.js:401` | `fx.rs:150` | right |
| `0x30-31` fetch, abort | `fetch.js:99` | `net.rs`, `Http.kt` | right (L4) |
| `0x38-3e` blobs | `fetch.js:102` | `fx.rs:203-250`, `blob.rs` | right (H1 is about lifetimes) |
| `0x50-55` PDF | `pdf.js:88` | `pdf.rs:102-167`, `Pdf.kt` | right |
| `0x60-64` WebRTC | `peer.js:67` | `peer.rs` | **not written**: ignored without an answer |
| `0x65-67` BroadcastChannel | `peer.js:86` | `peer.rs:10` | right |
| `0x70-72` worker, `0x75-76` inside it | `entry.js:236`, `export-worker.js` | `worker.rs:55,212` | right |
| `0x73-74` other windows, caches | `entry.js:259` | `fx.rs:59` | right (constant: neither exists here) |
| `0x78` digest, `0x90` deflate | `fetch.js:135` | `fx.rs:67,78` | right |
| `0x80-82` Web Locks | `idb.js:436` | `store/locks.rs` | right |
| `0xa0-a6` sign-in, PDF publishing | `platform.js:111` | `auth.rs`, `sys.rs:47` | right |
| `0xa8-ab` updater, boot flag, background | `platform.js:162` | `sys.rs:74`, `Updater.kt`, `BackgroundSync.kt` | right |
| `0xb0-b9` files, clipboard, share, download | `platform.js:193` | `sys.rs:84` | right |
| `0xbc-c0` full screen, resize, navigation | `platform.js:239` | `sys.rs:126` | right |

**Security, checked and right:** PKCE S256 with a random verifier; `state` compared before anything is used, consumed once,
10 min limit; the exported activity passes redirect data only to that check; `GoogleSessionProvider` accepts pinned
signatures only; temporary and published file names are sanitised; no cleartext. Tokens are in plain text in the
app-private database, as in the WebView today. **Store, checked and right:** one writer, overlapping read and write
scopes keep their order, `synchronous=FULL` for everything but the catalogue, rollback removes the files it created.

## Not written yet (not counted as findings)

- `ihn-ui/src/paint.rs`: no `LAYER`, `PROPS`, `FREE` or `ROOT` record, so nothing but canvases can appear on screen.
- `ihn-native/src/shell.rs`: Back, boot screen and theme, zoom and A4 lock, dropped files, resize.
- `ihn-native/src/peer.rs`: WebRTC. Collaboration has only the relay until then.
- The accessibility tree (`CoreView.getAccessibilityNodeProvider` has nothing to show).
- The reader of the previous WebView profile (`ihn-legacy`) was merged during the review. I read it and found H6 and M12;
  the rest agrees with the LevelDB and Chromium formats as far as reading shows, and its limits fail closed. It has only
  been run on profiles of desktop Chromium. No build should reach a phone with 5.x or 6.x data before H6 and C1 are
  closed and one real WebView profile has been imported. A WebView that stores IndexedDB in SQLite is detected but not
  supported; whether any phone has that is NOT VERIFIED.
