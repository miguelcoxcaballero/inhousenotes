# Scores for 6.17.1

| # | Category | Score | Points not verified |
|---|---|---:|---:|
| 1 | Android 100 % native | **45.0** | 55 |
| 2 | Shared architecture and parity | **32.7** | 60 |
| 3 | 120 FPS | **28.3** | 65 |
| 4 | Pen latency and accuracy | **25.0** | 60 |
| 5 | Multi-device sync and Drive saving | **55.0** | 45 |
| 6 | Local persistence, integrity, offline | **100.0** | 0 |
| 7 | Energy and memory | **27.4** | 55 |
| 8 | Design and motion | **29.8** | 65 |
| 9 | Code quality and stability | **25.0** | 65 |
| 10a | Mobile web | **91.2** | 0 |
| 10b | Desktop web | **98.2** | 0 |

Mean: **50.7**. Target: every category ≥ 95, mean ≥ 97.

## 1. Android 100 % native

| Criterion | Weight | Value | Result | Evidence |
|---|---:|---|---|---|
| No android.webkit / androidx.webkit reference in any dex of the release APK (= 0) | 25 | 0 | pass | `node tests/scorers/apk.mjs inhouse-notes-release-v1.1.0.apk` @b789808; 50 files, 1 dex; found: none |
| No Capacitor or Cordova class, plugin or config in the APK (= 0) | 10 | 0 | pass | `node tests/scorers/apk.mjs inhouse-notes-release-v1.1.0.apk` @b789808; 50 files, 1 dex; found: none |
| No JavaScript, wasm or JS engine in the APK (= 0) | 10 | 0 | pass | `node tests/scorers/apk.mjs inhouse-notes-release-v1.1.0.apk` @b789808; 50 files, 1 dex; found: none |
| Share of the web e2e behaviours that pass on the native app (>= 1) | 30 | — | NOT VERIFIED | none |
| Installed WebView data imported byte for byte from real profiles (true) | 15 | — | NOT VERIFIED | none |
| The published channel-A APK is the native app (true) | 10 | — | NOT VERIFIED | none |

## 2. Shared architecture and parity

| Criterion | Weight | Value | Result | Evidence |
|---|---:|---|---|---|
| Share of non-presentation code (lines) used by both platforms (>= 0.9) | 25 | 0.7826 | partial 71 % | `node tests/scorers/arch.mjs` @0d53f3b; code lines: shared 51431, web only 2927, Android only 11363; screen output and input left out |
| Both platforms read the same markup and stylesheets (true) | 15 | true | pass | `node tests/scorers/arch.mjs` @0d53f3b; compiled in: index.html, offline-v5.css, vendor/fonts/ui.css, shared/inhouse-services-updater/updater.css; missing none; copies none |
| Native boxes within 0.5 px of Chromium over all recorded states (>= 0.995) | 25 | — | NOT VERIFIED | none |
| States whose native screenshot differs from Chromium in < 1 % of pixels (ΔE > 5) (>= 1) | 25 | — | NOT VERIFIED | none |
| Web pixel parity suite: failures (= 0) | 10 | — | NOT VERIFIED | none |

## 3. 120 FPS

| Criterion | Weight | Value | Result | Evidence |
|---|---:|---|---|---|
| ≥ 99 % of frames within 8.33 ms on a named 120 Hz phone: scroll, zoom, pen, transitions (>= 0.99) | 40 | — | NOT VERIFIED | none |
| P99 UI-thread work per frame (ms) on the CI emulator across scroll, pan, zoom, pen on a dense page (<= 8.33) | 25 | — | NOT VERIFIED | none |
| Web desktop: share of frames within 8.33 ms of main-thread work, no throttle (>= 0.99) | 15 | 0.9974 | pass | `node tests/scorers/web.mjs --profile desktop --runs 5` @34a4f80; GitHub ubuntu runner, headless Chromium, Drive mock |
| Web mobile (4× CPU slowdown): share of frames within 16.7 ms of main-thread work (>= 0.99) | 10 | 0.9681 | partial 76 % | `node tests/scorers/web.mjs --profile mobile --runs 5` @34a4f80; GitHub ubuntu runner, headless Chromium, Drive mock, 4x CPU slowdown |
| 100,000 strokes / 300 pages: no frame over 50 ms while scrolling (<= 50) | 10 | 114.554798 | partial 57 % | `cargo run --manifest-path native/stress/Cargo.toml --release --locked -- scroll 300` @e7a81f1; Linux host native Rust UI and SQLite, offline. Wheel, pump, frame, display list. Target 120 Hz, no Android GPU or compositor. Includes stream parsing. Sampling and pacing excluded. Cold scroll, canvas encoding unavailable. Check content coverage separately. |

## 4. Pen latency and accuracy

| Criterion | Weight | Value | Result | Evidence |
|---|---:|---|---|---|
| Pen-to-photon latency (ms) on a named device with a stylus, high-speed camera or equivalent (<= 9) | 40 | — | NOT VERIFIED | none |
| P95 input event → ink submitted to the front buffer (ms) in process (<= 2) | 20 | — | NOT VERIFIED | none |
| Samples lost or invented between MotionEvent and stored stroke over ≥ 1,000,000 samples (= 0) | 15 | 0 | pass | `native/stress/android.sh samples` @c3b988a; Robolectric API 36 MotionEvent history → production Pointers → Rust engine pointer ABI → native SQLite reopen. Accelerated, no digitizer or JNI timing. One calibrated page transform, exact ordered pressures including carry on lift. |
| Largest pixel difference between live and committed ink (<= 2) | 15 | 102 | partial 0 % | `native/stress/android.sh raster` @b3d6f68; Robolectric API 36 native graphics, production Kotlin Presenter/CanvasEngine software draw, real Rust display lists. Max absolute RGBA channel difference across the ink area just before and after identical-position pen lift. Physical display/front buffer unmeasured. |
| No predicted point is ever drawn (code and test) (true) | 10 | true | pass | `node tests/scorers/arch.mjs` @0d53f3b; platform calls: none; unit test present: true |

## 5. Multi-device sync and Drive saving

| Criterion | Weight | Value | Result | Evidence |
|---|---:|---|---|---|
| Simulated multi-device histories that converge without loss (≥ 10,000 seeds with faults) (= 0) | 25 | 0 | pass | `node tests/scorers/ci.mjs --chaos 51733225994 --green 9c285b38ee4e72a6bd0617594ba0d07032bd316b "Production checks" "Native Android" --browser 51737266696` @d107f9e; 96000 new seeds, simulated Drive; 1 to 5 devices and tabs, refused, lost, repeated, stale and cut answers, crashes, offline periods |
| Histories where green shows before both strokes and PDF are confirmed (= 0) | 20 | 0 | pass | `node tests/scorers/ci.mjs --chaos 51733225994 --green 9c285b38ee4e72a6bd0617594ba0d07032bd316b "Production checks" "Native Android" --browser 51737266696` @d107f9e; 96000 new seeds, simulated Drive; strokes, pages and images of a green device are in the PDF |
| P95 stroke visible on the second device over P2P (ms), local network (<= 100) | 15 | — | NOT VERIFIED | none |
| P95 stroke visible through Drive only (s), with a mock that has Drive-like latency (<= 5) | 15 | — | NOT VERIFIED | none |
| Two real clients and a real Google account converge (true) | 15 | — | NOT VERIFIED | none |
| Native ↔ web: a document edited on both converges and both PDFs open (true) | 10 | true | pass | `npm run build && node native/stress/cross.mjs` @bc582d4; Production Rust native editor and Chromium wasm editor on separate stores. Local Google Drive mock. No Android bitmap encoder, real account or TURN. Each edits offline, reconnects and exports. PDF.js renders and Rust decodes both copies plus the uploaded PDF. |

## 6. Local persistence, integrity, offline

| Criterion | Weight | Value | Result | Evidence |
|---|---:|---|---|---|
| Acknowledged edits lost over ≥ 1,000 process kills during saves (native store) (= 0) | 30 | 0 | pass | `cargo run --manifest-path native/stress/Cargo.toml --release --locked -- kill 1000` @191e3c1; Linux host, production native SQLite WAL. A strict transaction acknowledges a new page, stroke and external asset. SIGKILL during the next strict save. Cold store reopen after every attempt. Not a power-loss test. |
| The same on the web store (= 0) | 15 | 0 | pass | `node tests/scorers/kill-web.mjs --kills 100` @34a4f80; 1600 SIGKILLs of Chromium during saves in 16 runs, 3210 acknowledged strokes, IndexedDB |
| P95 lift → durable (ms), native (<= 20) | 15 | 9.000638 | pass | `cargo run --manifest-path native/stress/Cargo.toml --release --locked -- write 120` @e7a81f1; Native Rust host, real editor, offline, continuous stylus. Lift to FIFO barrier after the SQLite commit. Input and display-list CPU costs exclude the Android digitizer, GPU and compositor. |
| Offline: create, open, edit, organise documents and folders, previews, restart, then sync (>= 1) | 25 | 1 | pass | `node tests/scorers/ci.mjs --chaos 51733225994 --green 9c285b38ee4e72a6bd0617594ba0d07032bd316b "Production checks" "Native Android" --browser 51737266696` @9c285b3; web, 12 tests of 09-offline, 09b-offline-organise: create, write, name, folders, move, star, colour, bin, restore, upload, previews, restarts, conflicts, two tabs, then Drive |
| Every historical fixture (5.x, 6.x) opens unchanged (>= 1) | 15 | 1 | pass | `node tests/scorers/ci.mjs --chaos 51733225994 --green 9c285b38ee4e72a6bd0617594ba0d07032bd316b "Production checks" "Native Android" --browser 51737266696` @9c285b3; web, 17 tests of 12-open-v5, 13-migrate: every 5.x fixture opens as 5.18.0 imported it; stored 5.x data is migrated |

## 7. Energy and memory

| Criterion | Weight | Value | Result | Evidence |
|---|---:|---|---|---|
| Measured power while writing, reading and idle on a named device, no regression (true) | 35 | — | NOT VERIFIED | none |
| Timers, frames and wakeups in 60 s of idle, native (<= 1) | 20 | 3 | partial 97 % | `cargo run --manifest-path native/stress/Cargo.toml --release --locked -- idle 60` @0c1cb44; Native Rust UI, cached account on offline Home, Linux host. Platform.wake callbacks including the engine alarm, plus requested vsync frames. No polling, input, or test queries during measurement. Excludes Kotlin/OS background services and timer callbacks coalesced inside one pump. |
| The same on the web (<= 2) | 10 | 13 | partial 81 % | `node tests/scorers/idle-web.mjs --seconds 60` @34a4f80; per minute, the worse of Home {"timeout":0,"interval":2,"frame":2,"fetch":6} and an open document {"timeout":10,"interval":0,"frame":0,"fetch":3}, 15 s after loading, alone in the document |
| PSS with a dense 20-page document open (MB), native (<= 150) | 20 | — | NOT VERIFIED | none |
| Memory growth after 100 open/close cycles (%) (<= 5) | 15 | 80.76795212765957 | partial 0 % | `cargo run --manifest-path native/stress/Cargo.toml --release --locked -- cycles 100` @e7a81f1; Linux host native engine and Rust UI, same process and editor lifecycle, offline. PSS after Back relative to first warmed Home. Android display and platform excluded. |

## 8. Design and motion

| Criterion | Weight | Value | Result | Evidence |
|---|---:|---|---|---|
| Independent visual review of every screen, light and dark, phone/tablet/desktop: defects (= 0) | 25 | — | NOT VERIFIED | none |
| Animations that drop no frame of work over budget and match the web timing (>= 1) | 25 | — | NOT VERIFIED | none |
| Controls reachable and named by the screen reader, both platforms (>= 1) | 20 | 1 | pass | `node tests/scorers/a11y.mjs` @34a4f80; web only; 959 controls, 56 layouts |
| Interactive targets of at least 40 px on touch screens (>= 1) | 15 | 0.895 | partial 65 % | `node tests/scorers/a11y.mjs` @34a4f80; web only; 959 controls, 56 layouts |
| No flash or layout jump from launch to Home and Home to document (frame diffs) (= 0) | 15 | — | NOT VERIFIED | none |

## 9. Code quality and stability

| Criterion | Weight | Value | Result | Evidence |
|---|---:|---|---|---|
| All suites green on the released commit (cargo, native, JVM, browser) (true) | 25 | true | pass | `node tests/scorers/ci.mjs --chaos 51733225994 --green 9c285b38ee4e72a6bd0617594ba0d07032bd316b "Production checks" "Native Android" --browser 51737266696` @9c285b3; Production checks 51737266696: success; Native Android 51734687897: success |
| Warnings: rustc + clippy + Kotlin (= 0) | 10 | 188 | partial 0 % | `cargo clippy --workspace --all-targets --message-format=json (rust, native); gradlew :app:compileDebugKotlin; node tests/scorers/warnings.mjs` @2aa26c0; clippy::excessive_precision 38, clippy::type_complexity 17, clippy::too_many_arguments 17, kotlin 14, clippy::suspicious_else_formatting 9, clippy::precedence 8 |
| Unreferenced or duplicated modules found by the review (= 0) | 15 | — | NOT VERIFIED | none |
| Crashes or ANRs in ≥ 100,000 random events on the emulator (= 0) | 20 | — | NOT VERIFIED | none |
| Known critical bugs open (= 0) | 20 | — | NOT VERIFIED | none |
| Reproducible builds, both platforms (true) | 10 | — | NOT VERIFIED | none |

## 10a. Mobile web

| Criterion | Weight | Value | Result | Evidence |
|---|---:|---|---|---|
| Home interactive (ms), 4× slowdown, warm shell (<= 1000) | 20 | 632.8 | pass | `node tests/scorers/web.mjs --profile mobile --runs 5` @34a4f80; GitHub ubuntu runner, headless Chromium, Drive mock, 4x CPU slowdown |
| First visit on 1.6 Mbps / 150 ms (s) (<= 5) | 15 | 4.1 | pass | `node tests/scorers/web.mjs --profile mobile --runs 5` @34a4f80; GitHub ubuntu runner, headless Chromium, Drive mock, 4x CPU slowdown |
| Open a dense 20-page document (ms), 4× slowdown (<= 1500) | 20 | 1684.6 | partial 97 % | `node tests/scorers/web.mjs --profile mobile --runs 5` @34a4f80; GitHub ubuntu runner, headless Chromium, Drive mock, 4x CPU slowdown |
| P95 main-thread work per pen move (ms), 4× slowdown, dense page (<= 8.33) | 25 | 16.5 | partial 67 % | `node tests/scorers/web.mjs --profile mobile --runs 5` @34a4f80; GitHub ubuntu runner, headless Chromium, Drive mock, 4x CPU slowdown |
| Memory with the dense document (MB, JS + wasm + buffers) (<= 40) | 20 | 4 | pass | `node tests/scorers/web.mjs --profile mobile --runs 5` @34a4f80; GitHub ubuntu runner, headless Chromium, Drive mock, 4x CPU slowdown |

## 10b. Desktop web

| Criterion | Weight | Value | Result | Evidence |
|---|---:|---|---|---|
| Home interactive (ms), warm shell (<= 300) | 20 | 158.3 | pass | `node tests/scorers/web.mjs --profile desktop --runs 5` @34a4f80; GitHub ubuntu runner, headless Chromium, Drive mock |
| Open a dense 20-page document (ms) (<= 500) | 25 | 684 | partial 93 % | `node tests/scorers/web.mjs --profile desktop --runs 5` @34a4f80; GitHub ubuntu runner, headless Chromium, Drive mock |
| P95 main-thread work per pen move (ms), dense page (<= 4) | 25 | 2.4 | pass | `node tests/scorers/web.mjs --profile desktop --runs 5` @34a4f80; GitHub ubuntu runner, headless Chromium, Drive mock |
| P95 frame work while zooming and scrolling (ms), dense page (<= 8.33) | 15 | 1.9 | pass | `node tests/scorers/web.mjs --profile desktop --runs 5` @34a4f80; GitHub ubuntu runner, headless Chromium, Drive mock |
| Responsive states from 320 to 2560 px without overlap or overflow (>= 1) | 15 | 1 | pass | `node tests/scorers/a11y.mjs` @34a4f80; web only; 959 controls, 56 layouts |
