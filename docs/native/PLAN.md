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
| 1 | 2026-12-23 | 6.2.134 | CI: nightly runs on `main` again, checks split into parallel jobs. Scorers fixed before measuring. Narrow cards no longer break names inside a word; updater label in English like the rest. Touch areas of 40 px without changing the look (47 % → 91 % of controls). | run 51464163057; `tests/scorers/web.mjs` |
