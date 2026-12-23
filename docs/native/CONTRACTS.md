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
| 2 `PROPS` | `u32 id, f32 x, f32 y, f32 opacity, u8 has_matrix, [f32;16] column-major if set (about the layer origin), u8 clip, [f32;4] rect + [f32;8] radii if set, f32 blur, f32 backdrop_blur, f32 backdrop_saturate, f32 scroll_x, f32 scroll_y` |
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
| 10 `SAVE_CLIP` | `rect, radii8` · 11 `SAVE_CLIP_PATH` (path) · 12 `SAVE_OPACITY f32` · 13 `SAVE_MATRIX [f32;6]` · 14 `SAVE_MASK rect, paint` (multiplies by the alpha of the paint) · 15 `RESTORE` |

`rect` = 4×f32 x,y,w,h. `paint` = `u8 kind`: 0 `u32 argb`; 1 linear gradient `f32 x0,y0,x1,y1, u8 repeat, u8 n, n×(f32 offset, u32 argb)`;
2 image pattern `u32 image, rect tile`. A stream captured in Rust must replay identically on a hardware canvas
(RenderNode per layer), a software canvas (tests) and API levels without public RenderNode.

## 3. JNI (`com.local.inhousenotes.core.NativeCore`, library `ihn`)

```kotlin
external fun create(config: ByteArray, filesDir: String, cacheDir: String, platform: Platform): Long
external fun destroy(core: Long)
external fun frame(core: Long, timeMs: Double): Int        // bit0 wants another frame, bit1 stream has records
external fun stream(core: Long): ByteBuffer?               // direct; valid until the next call into the core
external fun pointer(core: Long, buf: ByteBuffer, len: Int): Int   // §3.1
external fun key(core: Long, down: Boolean, key: String, code: String, meta: Int): Int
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
    fun intl(op: Int, input: String): String                // ICU: Date, Compare, Lower, Upper, Number
    fun log(level: Int, text: String)
}
```

3.1 Pointer batches: `u8 action (1 down 2 move 3 up 4 cancel 5 hover), u8 type (1 mouse 2 pen 3 touch), i32 id, i32
button, u32 modifiers, u32 n, n × (f32 x, f32 y, f64 t_ms, f32 pressure, f32 tiltX, f32 tiltY, u32 buttons)`, CSS px,
oldest first; the last sample is the event itself, the others are its history (unbuffered dispatch on Android).

3.2 `Platform.request` ops: `1 HTTP` (method, url, headers, body or file path, response to memory or file, progress),
`2 OPEN_URL`, `3 OAUTH`, `4 SHARE`, `5 PICK_FILES`, `6 SAVE_PDF`, `7 CLIPBOARD_WRITE`, `8 CLIPBOARD_READ`, `9 PDF_RENDER`
(file, page, scale → surface), `10 IMAGE_DECODE`, `11 UPDATE_SETTINGS`, `12 NOTIFY`, `13 FULLSCREEN`, `14 BACKGROUND_SYNC`,
`15 SECRET_GET/SET` (Android Keystore). N4 owns the exact argument layouts and documents them here.

## 4. `ihn-pdf` (`rust/crates/ihn-pdf`, no dependencies, wasm-safe)

`Pdf::parse(bytes)` (xref tables and streams, object streams, incremental updates, broken-xref recovery, encrypted →
error), page tree with inherited attributes, `Info`, embedded files, page copy with renumbering, content stream append,
image XObjects (JPEG, PNG with alpha), deterministic writer with object streams. It replaces every use of pdf-lib in
`host/export-worker.js`; output must open in pdf.js, PDFium and Android PdfRenderer and keep the `IHN6` container readable.
