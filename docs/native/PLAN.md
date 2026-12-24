# Inhouse Notes — unified native + web programme

Single tracker for the programme the owner started on 2026-12-23. Read this first when resuming.
Rules: `AGENTS.md`, `CLAUDE.md`, `vendor/inhouse-services-updater/FROZEN_INSTALLER.md`. Contracts: `docs/native/CONTRACTS.md`.
Previous web-only cycles: `docs/OPTIMIZATION-CYCLES.md`.

## Goal (the owner's brief, turned into engineering terms)

One product, two presentation layers, one Rust core.

| Layer | Web | Android |
|---|---|---|
| Presentation markup and styles | `index.html` body + CSS (single source) | the same markup and CSS, compiled into the APK and laid out / painted by our own native runtime |
| UI logic, documents, sync, storage rules, export | `ihn-app`, `ihn-core`, `ihn-sync` as WebAssembly | the same crates as AOT machine code (`libihn.so`) |
| UI runtime | the browser | `ihn-ui` (Rust: tree, cascade, layout, animation, hit testing) + Kotlin (Canvas/RenderNode, input, IME) |
| Effects | `host/*.js` | `ihn-native` (Rust: timers, SQLite store, network queue, PDF) + Kotlin platform services |

Why a runtime and not hand-written screens: `ihn-app` already drives the whole interface through one binary ABI (30 DOM
ops, 57 canvas ops, ~60 effect ops). Executing that ABI natively gives the same design and behaviour from one source, so
the platforms cannot diverge. There is no WebView, no Capacitor, no JavaScript engine and no browser component in the APK.

## Non-negotiables

1. No data loss: installed WebView data (IndexedDB, localStorage) is imported before the native app takes over, and the
   import never deletes its source until Drive confirms the content.
2. `main` is always releasable; every push bumps `APP_VERSION`; production is checked after each push.
3. Same APK package and signing key; frozen installer untouched; APKs only to channel A, and only once the native app
   covers what the published APK does.
4. No external servers or relays (Drive and direct P2P only). No paid services.
5. No number is reported without the command that produced it. Unmeasured = `NOT VERIFIED`.

## Workstreams

| Id | Scope | Paths |
|---|---|---|
| N1 | UI runtime: tree, HTML, CSS cascade, animation, events | `native/crates/ihn-ui/src/{dom,html,css,anim,input,ui}` |
| N2 | UI runtime: layout, text, SVG, display lists | `native/crates/ihn-ui/src/{layout,text,svg,paint}` |
| N3 | PDF engine shared by both platforms (replaces pdf-lib) | `rust/crates/ihn-pdf` |
| N4 | Native host: effects, SQLite store, worker, JNI | `native/crates/{ihn-native,ihn-jni}` |
| N5 | Kotlin app: renderer, input, services, updater, build | `native/android` |
| S1 | Sync and durability audit of the shared core | `rust/crates/{ihn-sync,ihn-app}` |
| W1 | Web performance and code health | `host`, `scripts`, `tests/v6` |
| Q1 | Scorers and benchmarks | `tests/scorers` |

## Scorers

Ten independent scorers, 0–100, in `tests/scorers/`. Each is a checklist of objective criteria with weights; a criterion
counts only with a reproducible command and its output stored in `docs/native/scores/`. Missing evidence scores 0 for that
criterion and is listed as NOT VERIFIED. Reviewers are separate agents that did not write the code and are told to break
it. Targets: every category ≥ 95, mean ≥ 97, no known critical bugs, no data loss, no WebView.

1. Android 100 % native · 2. Shared architecture and parity · 3. 120 FPS · 4. Pen latency and accuracy · 5. Multi-device
sync and Drive saving · 6. Local persistence, integrity, offline · 7. Energy and memory · 8. Design and motion ·
9. Code quality and stability · 10. Mobile web and desktop web, scored separately.

Criteria that need a physical 120 Hz device (pen-to-photon latency, power draw, 120 Hz frame delivery) cannot be proven
from CI. They stay NOT VERIFIED until measured on hardware; emulator and JVM numbers are reported as what they are.

## Cycle log

| Cycle | Date | Release | What changed | Evidence |
|---|---|---|---|---|
| 1 | 2026-12-23 | 6.2.133 | CI: nightly runs on `main` again, checks split into parallel jobs. Scorers fixed before measuring. Narrow cards no longer break names inside a word; updater label in English like the rest. | run 51464163057; `tests/scorers/web.mjs` |
| 2 | 2026-12-24 | 6.2.134 | Touch areas of 40 px without moving a control, whole words on narrow cards. A screen-by-screen comparison of two builds (`tests/scorers/visual-diff.mjs`) caught the avatar losing its border before release. | browser 1-4 of run 51481779760; `a11y.mjs`: targets 0.916, names 1.0 |
| 3 | 2026-12-24 | 6.2.135 | A document opened right after the first sign-in waited for no account and kept its ink in memory only: fixed. Page previews lost when the page changed during encoding: fixed. Long scrolls draw the page in the middle first. The build packaged an old wasm when `CARGO_TARGET_DIR` was set: fixed. | cargo tests of `doc::open`, `editor::pages` |
| 4 | 2026-12-24 | 6.2.136 | Two accounts on one device that open the same shared PDF: the second one took over the unsent strokes of the first. Rows wait under their owner now, and nothing is uploaded before Drive confirms the account. Found by `native/stress/web-account.mjs`. | run 51549755135; `tests/v6/e2e/08b-two-accounts.spec.mjs`; visual comparison 51549757913: equal |
| 5 | 2026-12-24 | 6.2.137 | The touch areas of 6.2.134 covered two thirds of the Read/Edit button on tablets: tapping it opened the save details. Fixed, and a test now taps where areas could overlap at four sizes. Found by the native flows of N1; the accessibility scorer had skipped covered controls. | `tests/v6/e2e/19-touch-areas.spec.mjs` (fails on 6.2.136); runs 51558315157 and 51558315204; live files compared with the commit |
| 6 | 2026-12-24 | 6.3.0 | One sync protocol without the known ways to lose or hide a change, safer PDF uploads (a PDF that lacks an image no longer replaces one that has it; work left in a document that is being closed is retried), faster start and opening on phones. Published with one check not green: 1 of 96,000 simulated histories (seed 1945388) leaves a reader without an image that is in Drive, until the next revision. 6.2.137 has no protection at all in that case. After publishing, R2 ran real pairs of browsers: strokes, pages and images agreed in every run; the newest versions of the history of the device that does not write the PDF stay on that device while it is green (6.2.137 too). A report that Drive lost versions was withdrawn: the entries had only been compared by id. Also found after publishing: images stored without their bytes when the write had to wait, seen as Home previews gone after a restart offline (older than 6.3.0). The images go into 6.3.1, the rest into 6.3.2. | Production checks 51560994379, Sync browser tests 51560998508 (one job repeated after a runner hang), Visual comparison 51564546564: success; Sync chaos 51561002333: failure, 1 seed; live files compared with 0284e2f9 at 10:22 UTC |

Lessons kept for the next cycles: compare the hash of the wasm with the previous release before publishing; a new function
on the boot path needs a new `scripts/wasm-split-keep.txt` (`work/split`); every heavy suite runs on GitHub, not here. A scorer that skips a
case must say so in its scope. Two worktrees never share a cargo target directory: tests of one linked the core of the other. Before
changing the arguments of a script, look for the workflows that call it. `sync.falseGreen` stays NOT VERIFIED until the simulator also compares the images in the PDF.
