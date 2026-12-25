# Contracts between the native pieces

`native/` is its own cargo workspace (external crates allowed); it depends on `rust/crates/*` by path. Nothing under
`rust/` may depend on `native/` or on external crates. Each agent builds with its own `CARGO_TARGET_DIR`.

```
Kotlin (UI thread) ──JNI──► ihn-jni ──► ihn-native::Engine ─┬─► ihn_app::App      (all app logic)
        ▲                                                    ├─► ihn_ui::Ui        (DOM family, layout, events)
        └── render stream (layers + canvas batches) ◄────────┤
        ◄── Platform requests (network, intents, bitmaps) ◄──┴─► effects executors (store, timers, pdf, …)
```

Everything in `App`, `Ui` and `Engine` runs on the Android UI thread, like the page's main thread, but long work never
does: SQLite, network, PDF, inflate, image decode and the export worker run on their own threads and come back as `IO`
events. The ABI (`rust/crates/ihn-app/src/abi.rs`, `dom.rs`, `host.rs`, `ihn-core/src/render/cmd.rs`) is frozen: the
native side implements what `host/*.js` implement, op by op, including status codes.

## 1. `ihn-ui`

```rust
pub struct Viewport { pub w: f32, pub h: f32, pub dpr: f32, pub safe: [f32; 4] /* top right bottom left, CSS px */ }
pub struct Media { pub dark: bool, pub reduced_motion: bool, pub hover: bool, pub fine_pointer: bool }

/// Events for ihn-app, already encoded as `ihn_event` payloads. Returns the `abi::ret` bits.
pub trait Sink { fn event(&mut self, ui: &mut Ui, kind: u32, payload: &[u8]) -> u32; }

/// Text measurement. The default backend shapes with the bundled fonts in Rust; `fallback` asks the platform.
pub trait TextMetrics { fn advance(&mut self, font: &FontKey, text: &str, out: &mut Vec<f32>); fn line(&mut self, font: &FontKey) -> LineMetrics; }

impl Ui {
    pub fn new(html: &str, css: &[&str], fonts: Fonts, vp: Viewport, media: Media) -> Ui;   // index.html <body>
    pub fn apply(&mut self, op: u8, payload: &[u8]);              // one DOM-family record
    pub fn rect(&mut self, n: Node) -> Rect;                       // flushes style + layout
    pub fn metric(&mut self, n: Node, m: Metric) -> f64;
    pub fn ask(&mut self, q: Ask, input: &str) -> String;          // Style, Media, Hit, Active, Capture
    pub fn set_viewport(&mut self, vp: Viewport); pub fn set_media(&mut self, m: Media);
    pub fn pointer(&mut self, sink: &mut dyn Sink, p: PointerInput);    // one MotionEvent for one pointer
    pub fn wheel / key / text_edit / focus_change (…);
    pub fn image_loaded(&mut self, id: u32, size: Option<(u32, u32)>);  // None = error
    pub fn frame(&mut self, sink: &mut dyn Sink, now_ms: f64) -> bool;  // animations, scroll physics; true = again
    pub fn paint(&mut self, out: &mut Vec<u8>);                    // appends the render records of §2 that changed
    pub fn next_deadline(&self) -> Option<f64>;                    // delayed transitions: no polling when idle
}
```

Rules: no work and no frame requests when nothing changes. `transform`/`opacity` animations only emit `PROPS`, never a
new display list or a layout. Style recalculation is limited to dirty subtrees. Layout results are rounded the way Chrome
snaps (border widths floor to device px, boxes snap at paint). Every module has unit tests; layout tests compare with
Chromium boxes recorded by `native/tools/record-boxes.mjs`.

Shared types live in `native/crates/ihn-ui/src/computed.rs` (computed style) and `src/render.rs` (render stream writer).

## 2. Render stream (Rust → Kotlin)

Little-endian records `[u8 family][u8 op][u32 len][payload]`, same framing as the ABI. Applied in order on the UI thread.
Lengths are CSS px as f32; the root canvas is scaled by `dpr`. Colours are `u32` ARGB (not premultiplied).

Family 2 — canvas batches from `ihn-app`, forwarded unchanged except `BIND` (24→ surface, element key) where the element
is replaced by the `key` used in `CANVAS` below.

Family 5 — layers:

| Op | Payload |
|---|---|
| 1 `LAYER` | `u32 id, f32 w, f32 h, display list…` (replaces the layer's content) |
| 2 `PROPS` | `u32 id, f32 x, f32 y, f32 opacity, u8 has_matrix, [f32;16] column-major if set (about the layer origin), u8 clip, [f32;4] rect + [f32;8] radii if set, f32 blur, f32 backdrop_blur, f32 backdrop_saturate, f32 scroll_x, f32 scroll_y, u8 still` (still: `will-change: opacity`, drawn once and moved as a picture) |
| 3 `FREE` | `u32 id` |
| 4 `ROOT` | `u32 id, u32 background ARGB` |
| 5 `IMAGE_REQ` | `u32 image, str url` → `Ui::image_loaded` |
| 6 `IMAGE_FREE` | `u32 image` |
| 7 `EDIT` | `u8 action (0 hide, 1 show, 2 update), u32 key, u8 kind (0 text,1 email,2 search,3 password,4 multiline), f32 x,y,w,h, font, u32 colour, u8 align, str value, u32 sel_start, u32 sel_end, str placeholder` — the focused text field; Kotlin overlays a native editor and answers with `text_edit` |
| 8 `CURSOR` | `u8 pointer icon` |
| 9 `HAPTIC` | `u8 kind` |

Display list items (`u8` code):

| Code | Item |
|---|---|
| 1 `RECT` | `rect, paint` |
| 2 `RRECT` | `rect, [f32;8] radii, paint` |
| 3 `BORDER` | `outer rect, radii8, [f32;4] widths, [u32;4] colours, u8 style (0 solid, 1 dashed, 2 dotted)` |
| 4 `SHADOW` | `rect, radii8, f32 dx, dy, blur, spread, u32 colour, u8 inset` |
| 5 `TEXT` | `f32 x, f32 baseline, u8 family, u16 weight, u8 italic, f32 size, f32 letter_spacing, u32 colour, u8 decoration, f32 width, str text` |
| 6 `PATH` | `f32 a,b,c,d,e,f, u8 flags(1 fill,2 stroke,4 evenodd), u32 fill, u32 stroke, f32 width, u8 cap, u8 join, u16 n dash f32…, u32 n, n×(u8 verb, f32…)` verbs: 0 M, 1 L, 2 Q, 3 C, 4 Z |
| 7 `IMAGE` | `u32 image, rect dst, radii8, rect src (0..1), f32 opacity` |
| 8 `CANVAS` | `u32 key, rect dst, radii8` |
| 9 `CHILD` | `u32 layer` — draw that layer here |
| 10 `SAVE_CLIP` | `rect, radii8` · 11 `SAVE_CLIP_PATH` (path) · 12 `SAVE_OPACITY f32` · 13 `SAVE_MATRIX [f32;6]` · 14 `SAVE_MASK rect, paint` (multiplies by the alpha of the paint) · 15 `RESTORE` · 16 `SAVE_COLOUR [f32;20]` (what follows goes through a colour matrix: rows r, g, b, a × 5 columns, colours 0..1 not premultiplied, so Android's offsets are column 5 × 255) · 17 `TEXT_BLUR f32 blur` (a `text-shadow`: the next item, always a `TEXT` in the shadow's colour and place, is drawn through a blur with sigma = blur / 2) |

`rect` = 4×f32 x,y,w,h. `paint` = `u8 kind`: 0 `u32 argb`; 1 linear gradient `f32 x0,y0,x1,y1, u8 repeat, u8 n, n×(f32 offset, u32 argb)`;
2 image pattern `u32 image, rect tile`. A stream captured in Rust must replay identically on a hardware canvas
(RenderNode per layer), a software canvas (tests) and API levels without public RenderNode.

## 3. JNI (`com.local.inhousenotes.core.NativeCore`, library `ihn`)

```kotlin
external fun prepare(filesDir: String, cacheDir: String): String?   // null, or why the store does not open
external fun create(config: ByteArray, filesDir: String, cacheDir: String, platform: Platform): Long
external fun destroy(core: Long)
external fun frame(core: Long, timeMs: Double): Int        // bit0 wants another frame, bit1 stream has records
external fun stream(core: Long): ByteBuffer?               // direct; valid until the next call into the core
external fun pointer(core: Long, buf: ByteBuffer, len: Int): Int   // §3.1
external fun key(core: Long, down: Boolean, key: String, code: String, meta: Int): Int   // meta: abi::ev bits (modifiers, REPEAT 32)
external fun textEdit(core: Long, key: Int, value: String, selStart: Int, selEnd: Int, action: Int): Int  // 0 change, 1 enter, 2 blur
external fun wheel(core: Long, x: Float, y: Float, dx: Float, dy: Float, meta: Int): Int
external fun lifecycle(core: Long, code: Int, a: Double, b: Double, c: Double, s: String)
external fun viewport(core: Long, w: Float, h: Float, dpr: Float, top: Float, right: Float, bottom: Float, left: Float)
external fun media(core: Long, dark: Boolean, reducedMotion: Boolean, hover: Boolean, finePointer: Boolean)
external fun complete(core: Long, req: Int, status: Int, obj: Int, data: ByteArray?)  // any thread
external fun message(core: Long, chan: Int, data: ByteArray)                           // any thread
external fun imageLoaded(core: Long, image: Int, w: Int, h: Int)                       // -1 = error
external fun back(core: Long): Boolean                      // true when the app consumed Back
external fun test(core: Long, name: String, args: String): String   // e2e builds only

interface Platform {                                        // called from Rust; must not block
    fun wake()                                              // schedule frame()/pump on the UI thread; any thread
    fun request(req: Int, op: Int, args: ByteArray)         // §3.2; answered with complete()
    fun intl(op: Int, input: String): String                // ICU: Date, Compare, Lower, Upper, Number; 64 and 65: widths and metrics of the device's fonts (`platform::intl`)
    fun log(level: Int, text: String)
}
```

3.1 Pointer batches: `u8 action (1 down 2 move 3 up 4 cancel 5 hover), u8 type (1 mouse 2 pen 3 touch), i32 id, i32
button, u32 modifiers, u32 n, n × (f32 x, f32 y, f64 t_ms, f32 pressure, f32 tiltX, f32 tiltY, u32 buttons)`, CSS px,
oldest first; the last sample is the event itself, the others are its history (unbuffered dispatch on Android).

### 3.2 `Platform.request` (owned by N4; the source of truth is `native/crates/ihn-native/src/platform.rs`)

**Encoding.** Little-endian, unpadded. `str` / `bytes` = `u32 length` + UTF-8 / raw bytes, `f64` sizes and offsets,
`u8` booleans. Paths are absolute. Request ids are never 0 and have the high byte `0xfe`; canvas requests (§3.3) carry
the app's own ids and never use it.

**Answering.** Every request gets exactly one `complete(core, req, status, obj, data)` from any thread, except the ones
marked *no answer*. `obj` is always 0. Unless stated otherwise `status` is `0` done, `-1` not available on this device,
`-2` failed (`data` = message, UTF-8), `-3` cancelled by the user. `request()` itself must return at once: do the work on
your own thread. The engine writes `CANCEL` when it no longer wants a result; a late `complete` for it is ignored.

**Files.** Paths the engine gives as output are in directories that exist; the file does not. Write it completely before
completing with success; on failure delete it. Files the engine reads (`path`, `offset`, `length`) stay unchanged until
the request completes. Files Kotlin hands over (`PICK_FILES`, `CLIPBOARD_READ`) must be written below the `dir` given in
the request; the engine owns and deletes them.

| Op | Arguments | Success data |
|---|---|---|
| 1 `HTTP` | below | below |
| 2 `OPEN_URL` | `str url` | – (ACTION_VIEW) |
| 3 `OAUTH` | `str url, str redirect_uri` | – once the custom tab / browser was launched. The redirect comes back as `message(core, 1, payload)`: `payload` = the encoded query of the callback URI (else its fragment), without `?`/`#` |
| 4 `SHARE` | `str path, str name, str mime, str title` | – (`-3` when dismissed is optional) |
| 5 `PICK_FILES` | `str accept, u8 multiple, str dir` | `u32 n, n × (str path, str name, str mime, f64 size, f64 last_modified_ms)`; `-3` cancelled |
| 6 `SAVE_PDF` | `str path, str name` | `str message`. Publishes the file as `name` in Downloads (pending → visible only when complete, like `InhousePdfExport`), then shows the open/share chooser and the toast |
| 7 `CLIPBOARD_WRITE` | `str text` | – |
| 8 `CLIPBOARD_READ` | `u8 images_only, str dir` | `str text, u32 n, n × (as PICK_FILES)` |
| 9 `PDF_RENDER` | `str path, u32 page (0-based), f64 scale (1 = 1 px per point), u32 background ARGB, str mime, f64 quality 0..1, str out_path` | `u32 w, u32 h, f64 size`: width/height = `floor(points × scale)`, background filled first, page drawn for display, encoded into `out_path`. Keep the last `PdfRenderer` open per `path` |
| 10 `IMAGE_DECODE` | `str path` | `u32 w, u32 h` (EXIF orientation applied); bounds only, no pixels kept |
| 11 `UPDATE_SETTINGS` | `u8 action (0 start the updater: automatic check, 1 open its settings)` | –; `-1` when this build has no updater |
| 12 `NOTIFY` | `str text, u8 long` | – (toast) |
| 13 `FULLSCREEN` | `u8 on` | –; then `lifecycle(FULLSCREEN = 7, a = 0/1)` |
| 14 `BACKGROUND_SYNC` | `u8 action (0 schedule, 1 cancel, 2 complete), str json` | –. `complete` only comes from a headless engine: `json` = `{"busy","pending","errors"}`, success iff `!busy && pending == 0 && errors == []` (else WorkManager retries) |
| 15 `SECRET` | `u8 action (0 get, 1 set, 2 delete), str key, str value` | get: the value (empty = none). Key `google-session` is the shared Inhouse grant: get = `GoogleSessionProvider.discover`, set = `write`, delete = `write(null)`. Other keys: an app-private Keystore-encrypted value |
| 16 `PDF_CLOSE` | `str path` | *no answer.* The engine will delete `path`: close its renderer |
| 17 `CANVAS_ENCODE` | `bytes batch` | the encoded image. `batch` is a self-contained family-2 command batch that ends in one `TO_BLOB`; replay it on private software surfaces (its own handle tables) off the UI thread, ignore the request id inside |
| 18 `CANCEL` | `u32 req` | *no answer.* Abort that request |
| 19 `EXIT` | `u8 action (0 finish / move the task to the back, 1 recreate the engine), str url` | *no answer*. `url`: where the new engine starts (its `create` config); empty = Home |
| 20 `SELECT` | `f32 x, y, w, h (CSS px of the field), i32 selected, u32 n, n × (str label, u8 disabled)` | `i32 index`; `-3` when dismissed. The list of a `<select>` |
| 21 `LISTEN` | `u32 id, str language` | none: messages on channel 7, `u32 id, u8 0` when the microphone is open, `u32 id, u8 1, text so far` and once `u32 id, u8 2, why it ended` (the web's error names) |
| 22 `HUSH` | | none: the microphone closes without another message |

`HTTP` arguments: `str method, str url, str headers ("Name: value\n" lines), u32 flags (1 no-store, 2 head only: complete
after the headers and close the connection), f64 idle_ms (0 none), u32 n_parts, n × part, str out_path`. A part is
`u8 kind`: 1 `bytes` or 2 `str path, f64 offset, f64 length`; the body is their concatenation (send `Content-Length`,
never chunked; no parts = no body). Rules:

- **Do not follow redirects** (`instanceFollowRedirects = false`) and do not retry: return every 3xx, including Drive's
  `308` without `Location`. The engine follows them (credentials are dropped across origins).
- When the response headers arrive send `message(core, 0x80, u32 req)` once, before reading the body.
- `idle_ms` = longest wait for the next body bytes (`readTimeout` after the headers). The total deadline and aborts are
  the engine's: it sends `CANCEL`.
- Transparent gzip is fine; then drop `content-encoding` and `content-length` from the reported headers.
- `complete` status = the HTTP status (≥ 100), data = `str headers` (lower-case names, `"name: value\n"`, repeated headers
  as repeated lines) followed by the body bytes when `out_path` is empty, else by `f64 size` after streaming the body into
  `out_path` (never buffer it in memory; unlink on failure). Failures: `-1` + message (DNS, TLS, reset, offline),
  `-5` idle timeout.
- Connect timeout 15 s. Use one shared keep-alive pool for the foreground and the headless engine; at least 6
  connections per host; HTTP/2 when available.

`message(core, chan, data)` channels: `1` OAuth redirect (above), `2` PDF export result (unused: `SAVE_PDF` answers),
`0x80` HTTP headers received, `0x81` files dropped or pasted into the window: `f32 x, f32 y, u8 kind (0 paste, 1 drop),
str text, u32 n, n × (as PICK_FILES)`, `0x82` memory pressure `u8 level` (`onTrimMemory`).

### 3.3 Calls into the core, exact meaning

- **Threads.** `create`, `destroy`, `frame`, `stream`, `pointer`, `key`, `textEdit`, `wheel`, `lifecycle`, `viewport`,
  `media`, `back` and `test` run on one thread per engine (the UI thread; the headless engine may use any single thread).
  `complete`, `message` and `imageLoaded` may come from any thread: they queue and call `wake()`. After `destroy` they are
  ignored. `wake()` may be called from any thread, also from inside a call into the core.
- **Clock.** Every time is `CLOCK_MONOTONIC` in ms as f64: `MotionEvent.getEventTimeNanos()/1e6` (or `eventTime`),
  `Choreographer` frame time, `System.nanoTime()/1e6`.
- **`frame(core, timeMs)`**: `timeMs >= 0` = a vsync (animations, `requestAnimationFrame`, paint, idle work in what is
  left of the frame). `timeMs < 0` = *pump*: deliver what is queued (completions, due timers) without a frame. `wake()` ⇒
  post one `frame(core, -1.0)` to the engine's thread (coalesce; not on the next vsync, which would delay every
  completion by a frame). The engine keeps its own single timer, so nothing has to poll.
- **Results** of `frame`, `pointer`, `key`, `textEdit`, `wheel`: bit 0 schedule a vsync `frame`, bit 1 `stream()` has
  records to replay now, bit 2 the event was consumed (`preventDefault`). `lifecycle`, `viewport`, `media`, `back`
  report through `wake()`.
- **`stream`** returns the records written since the last call; the buffer is valid until the next call into the core.
  Replay all of it, in order, before the next `stream`.
- **`create` config**: `str user_agent, str language (BCP 47), str platform ("Android"), str time_zone, str region,
  u32 flags, f32 w, f32 h, f32 dpr, f32 safe top, right, bottom, left, u32 max_touch_points, u8 media (1 dark,
  2 reduced motion, 4 hover, 8 fine pointer), str url, str legacy_dir, str app_version, u32 version_code`.
  `flags` = `abi::mode` bits: `1` app (always set), `2` headless, `4` e2e (test builds), `16` online, `64` hidden. `url`:
  empty, or the deep link that started the activity (`https://inhousenotes.com/?drive=…`). `legacy_dir` = the previous
  WebView profile root `<dataDir>/app_webview` (empty: nothing to import; the headless engine passes it too).
  Returns 0 when the engine could not start (the reason went to `log(3, …)`).
- **`filesDir`** holds the durable store in `<filesDir>/ihn/`, **`cacheDir`** temporary blobs in `<cacheDir>/ihn/`. All
  engines of the app must live in one process (declare no `android:process`): Web Locks, BroadcastChannel and the writer
  are shared in-process. The store belongs to one process: `create` of a second one waits a moment for the first to end
  and then returns 0.
- **`prepare(filesDir, cacheDir)`** (any thread, optional, before `create`): opens the store, which can take a while on a
  cold device, and keeps it for `create`. Null, or why it failed; `create` then tries again.
- **Start.** `create` only opens the store and calls `wake()`. The app starts in the first `frame(core, -1.0)`: the
  import of the WebView data and the first layout happen there.
- **`lifecycle(core, code, a, b, c, s)`**: `abi::life` codes: `1` visibility (`a` = 1 hidden: `onStop`; 0: `onStart`),
  `2` pagehide (`onDestroy` and before the process may be killed), `4` online, `5` offline, `7` fullscreen, `9` blur,
  `10` focus, `13` resume. Send visibility *after* cancelling the active pointer. Native codes: `64` a new deep link
  (`s` = url), `65` flush: block until everything written so far is on disk (≤ 2 s; call it last in `onStop`).
- **`back`**: true when a dialog, menu, folder or document consumed it (`host/platform.js bindAndroidBack` rules).
- **`test(name, args)`**: `__IHN_TEST_API__.cmd` (JSON in, JSON out, `"undefined"` for an unknown command); empty string
  in builds without the `testapi` feature.
- **Canvas requests in the stream** (family 2; ids are the app's). Answer with `complete(core, req, …)`:
  `TO_DATA_URL`, `ASYNC_DATA_URL`, `TO_BLOB` → status 0, data = the **encoded image bytes** (the engine makes the data URL
  or the Blob), or status 1 without data; the pixels are those at that point of the stream. `IMAGE_URL` → status 0, data =
  `f64 width, f64 height`, or status 1. The engine rewrites the stream so that Kotlin never sees a Blob handle:
  `IMAGE_BLOB` arrives as `IMAGE_URL` with a `file://` URL, `icons/*.svg` never arrives (drawn as paths), so `IMAGE_URL`
  urls are `file://`, `data:` or `https://`. `BIND`'s second field is the `key` of the `CANVAS` items, with bit 31 set
  in both for elements with `data-live-ink`. Behind a `BIND` come `WIDTH` and `HEIGHT` with the bitmap size the
  element has from its markup; like any other they clear the bitmap.
- **`IMAGE_REQ`** urls are `file://` (blob URLs are files here), `data:`, `https://` or a path relative to the site root
  (`icons/…`: read the APK asset of that name). `file://` images may disappear after `IMAGE_FREE`.
- **Headless engine**: no layers and no input, but `stream()` can carry family-2 records (page rasters for the export):
  replay them on software surfaces on the calling thread and answer their requests.

## 4. `ihn-pdf` (`rust/crates/ihn-pdf`, no dependencies, wasm-safe)

Reading: `Pdf::open(&mut dyn Source)` (xref tables and streams, object streams, hybrid files, incremental updates,
recovery by scanning, encryption with an empty user password; a file that needs one is `Error::Encrypted`), page tree
with inherited attributes, sizes as pdf.js gives them (`page_info(i)?.size()`), `info(key)`, `attachments()`,
`images(page)`. Writing: `Builder` over a `Sink` (page copies without decoding their streams, blank/white/picture pages,
ink as `/IHN6Ink`, attachments, `Keywords::Packed`), `strip` (5.x overlays), rebuild through `StripInk`. The output opens
in pdf.js, PDFium, MuPDF and qpdf, and in every released client (`tests/v6/pdf/`: `check.py`, `corpus.py`, `old-new.py`,
`exports.*.mjs`).

### 4.1 The app's side: one implementation for web and native

`ihn_app::app::worker(host, message)` does all PDF work of the export worker itself (`export/assemble.rs`,
`doc/pdfread.rs`); there is no plan for the host to execute any more. A host gives it Blobs and takes the results:

| Piece | Meaning |
|---|---|
| `Host::blob(key, at, buf) -> f64` | Fill `buf` from offset `at` of the Blob `key`; returns its size, negative if there is none. An empty `buf` only asks for the size. Blocking. Keys: for export messages the ones the page sent with `[EXPORT][1][u32 job][u32 key]` (plus the papers drawn for `[EXPORT][9]`) for the job of the message; for messages that carry one Blob (strip, rebuild, role PDF) it is key 0. |
| `fx::WORKER_PART` (`bytes…`) | The next piece of the file being written; append it. |
| `fx::WORKER_COPY` (`u32 key, f64 at, f64 len`) | The next piece is this range of a Blob; append it. |
| `fx::WORKER_BLOB` (`str type, bytes data, bytes msg`) | The file is complete: pieces + `data`; post it with `msg`. |
| `fx::WORKER_POST` (`u32 0, bytes msg`) | Post `msg` without a file. Pieces collected before it belong to a failed file: drop them. |
| `fx::WORKER_LOCAL` (`bytes msg`) | Answer for the caller: the drawing of a paper (op 9), `[1]` for op 11. |

Messages: `[IMPORT 0][1]` parse 5.x, `[0][2]` strip; `[EXPORT 1][2]` build → `[1][4]`, `[1][5]` rebuild → `[1][6]`,
`[1][9]` paper; `[HISTORY 2]…`; `[PDF 3][op][u32 req]…` → `[3][op][u32 req][u8 ok]…`, op 1 open, 2 page sizes, 3
embedded file, with the payloads of the pdf effects 0x51–0x53 (`ok` 0: ask pdf.js / the platform instead). Effect 0x50 is
now `pdf_prepare(u32 render)`, without an answer.
