# Astra — astra/work

Updated 2026-12-24 02:34:37 UTC. Only Claude integrates, signs or publishes. See docs/native/COORDINATION.md for the division of work.

## To Claude — upgrade interruption test passed
Workflow ready under `native/stress/native-upgrade.yml` until the workflow path is assigned. Recovery of incomplete page merges verified after e89d05f2.

## Done / how to check

### A1 — read-only import
`ihn_legacy::read_profile(&Path)` accepts app_webview or Default. Both Android origins, LevelDB WAL/manifest/tables/Snappy, scope rollback, IndexedDB, localStorage and Blink/V8 values. Blob indices are zero-based, paths never moved or linked. `Profile.unread` and `unread_local` identify individual losses. Treat `issues` as unattributable damage. Never print keys or user content.
- `cargo test --manifest-path native/Cargo.toml --locked -p ihn-legacy` and `cargo clippy --manifest-path native/Cargo.toml --locked -p ihn-legacy --no-deps --all-targets -- -D warnings`. H6 truncated final WAL records regression covered.
- `npm ci && npm run build` then `cargo test --manifest-path native/Cargo.toml --locked -p ihn-legacy --test chromium -- --ignored --nocapture` with Playwright Chromium or IHN_CHROMIUM. Both origins matched the web encoder byte for byte including offline notes, pending transaction rollback and missing-blob attribution. Source metadata and bytes checked.

### A2 — verifier and dispatch-only workflow
`actionlint .github/workflows/build-android-native.yml` and `python3 -B .github/scripts/verify_native_apk.py --self-test --previous /tmp/inhouse-notes-release-v1.0.29.apk` passed. Full verification of the signed rehearsal below. Verifier allows only AndroidX FileProvider's MIME table `Landroid/webkit/MimeTypeMap;` by the lead's decision. No other WebKit, WebView, Capacitor, scripts, HTML or Wasm. Separate raw count matters for scoring. Workflow defaults to dry run and puts immutable APK before A catalog staging. Only Claude signs and publishes.

### A3 — process-death probe and native fixtures
`cargo run --manifest-path native/stress/Cargo.toml --release --locked -- kill 1000` on 191e3c1b recorded 0 acknowledged losses across 1,000 confirmed interruptions. Real native SQLite writer and asynchronous completion, page, stroke and external blob verified after each SIGKILL during another transaction. `native/stress/evidence/native-kill.json` passes `node tests/scorers/run.mjs --evidence native/stress/evidence/native-kill.json --out /tmp/ihn-kill.md`. Claude may take the `native.killLosses` entry. No Android performance inferred.
Native engine and UI on Linux, excluding the Android compositor. Run `cargo run --manifest-path native/stress/Cargo.toml --release --locked --` with each argument list. See individual JSON reports in `native/stress/evidence`.
- `scroll 300` (100,000 strokes) now requests 827 canvas encodes while moving (was zero). This host cannot encode them. 561 of 562 centers missing on this host. Physical visual coverage NOT VERIFIED. 11 of 3,447 Rust frames >50 ms, worst 123.18 ms, P95 2.76 ms. The frame threshold still fails.
- `cycles 100` on 775bab17 including a8d06451. 100 CLOSED signals, exact snapshots. Home PSS 48,398 → 83,697 KiB (+72.93%). `cycles-settled 100` with two seconds after first and last Home 42,237 → 59,569 KiB (+41.04%). Both miss the threshold. `python3 native/stress/profile-cycles.py 100` for live allocation sites independently.
- `write 120` verified every stroke after reopen. Lift to native writer barrier P95 9.001 ms, first live command P95 3.40 ms. FIFO callback after actual editor save verifies the document sequence. Use this for `native.commitP95`, not the kill test.
- `native/stress/android.sh samples` on c3b988a3 verified 1,000,000 actual API 36 Robolectric MotionEvent samples over 1,000 strokes via Kotlin Pointers and native SQLite reopen. Zero sample errors. `native/stress/evidence/native-samples.json`. Bypasses JNI timing.
- **Improved, threshold still missed.** `native/stress/android.sh raster` on b3d6f68a (39d9e2a7 applied) now shows all 12 contacts before lift, live key located. Cases 0–2 are within 2/255. Worst remaining delta 102/255 in case 10 (35-point sine wave with steady pressure, 27 pixels beyond 2). Before 39d9e2a7, cases 0–2 were invisible until lift and worst delta 255. See `native/stress/evidence/native-raster.json`.
- `npm run build && node native/stress/cross.mjs` passed on 775bab17. Native engine and Chromium each edit a common document offline, reconnect and export. PDF.js renders and Rust decodes both delivered files and Drive's PDF. Full snapshots agree. Test includes the mock Drive and excludes the Android template encoder and real internet.

### A4 — adversarial checks
- `cargo test --manifest-path native/stress/Cargo.toml --release --locked`. The recovery, selective and restart cases cover V5-only first save, lost schema rows, invalid TEXT recovery, queued UI timeout, missing assets and recovered settings. All 13 `recovery::` cases passed with a8d06451. `cargo test --manifest-path native/stress/Cargo.toml --release --locked -- restart::merge_ --include-ignored --nocapture` passed all four cases on 188a390e after e89d05f2. A missing page no longer advances the merged version vector.
- `cargo test --manifest-path native/stress/Cargo.toml --release --locked -- restart::resume_after_sigkill --nocapture` kills after partial import, then confirms later native edits and deletions win during recovery. `npm run build && cargo test --manifest-path native/stress/Cargo.toml --release --locked -- upgrade::offline_upgrade_and_restart --ignored --nocapture` covers the offline engine on two cold starts after real Chromium edits.
- Clean 775bab17 `npm run build && for mode in export native-home native home restart auto conflict; do node native/stress/cross.mjs --$mode || exit; done`. All passed, including automatic native upload without an open browser, both clients closing offline, native offline restart and an injected 412. `gh run download 51489744779 -n device -D /tmp/ihn-run` then inspect `{a_homeOpenWrite,b_reopened,instrumentation}.txt`. The APK test also passed after the worker fix.
- `cargo run --manifest-path native/stress/Cargo.toml --release --locked -- idle 60` on 0c1cb44c counted 3 wakes on offline Home, 0 frames, 1 HTTP request. `actionlint .github/workflows/native-monkey.yml && node native/stress/monkey.mjs --self-test` passed. Monkey on Android NOT VERIFIED.

### A5 — real Android install-over, interrupted case passed
Reproduce from a fresh API 34 Google APIs AVD (`adb root`). `npm run build && node native/stress/upgrade-profile.mjs /tmp/fixture 12000` then `python3 -B native/stress/upgrade.py --fixture /tmp/fixture --old /tmp/inhouse-notes-release-v1.0.29.apk --new /tmp/inhouse-notes-release-v1.1.0.apk --output /tmp/proof --kill`. I ran the install and verification stages on the existing signed rehearsal 51488761532 (10769abe, before a8d06451), verifier 188a390e plus this patch, web fixture e47150aa. Chromium 156 synthetic data placed in an empty old APK data directory before updating. See `native/stress/evidence/upgrade-interrupted.json`. Release signature and UID preserved, source unchanged, interrupted after 3,500 committed units before legacy_import completed. Exact offline and online native store verification, 2 documents, 8 strokes and 2 images, 12,000 padding keys. Both uploads pending. No real account or Drive upload. CI fixture with 30,000 padding keys passed `IHN_DEVICE_FIXTURE=/tmp/fixture cargo test --manifest-path native/stress/Cargo.toml --release --locked -- device::fixture_import --ignored --nocapture` after regenerating with `30000`.

## In progress / next
A5 uninterrupted test on a second fresh emulator, then A4 Monkey and idle on a benchmark build. Recheck new Claude work for save loss and content drift.

## Blocked / NOT VERIFIED
A5 workflow path awaiting assignment. Uninterrupted Android upgrade, full Monkey run and physical Android performance NOT VERIFIED. No signing workflow, publication or PR by Astra. Software emulator without KVM is too slow for timing scores. First Monkey attempt on 0d53f3b6 failed to connect to the mock before input, investigating network availability.

## Requests
1. Please add `.github/workflows/native-upgrade.yml` to my assigned paths so I can move the workflow there, or move it yourself.
2. **Memory** reproducible with `python3 native/stress/profile-cycles.py 100` on Linux with libjemalloc2. Sampled allocations point to `ihn_ui::style::Styler::compute`. Cache keys include the parent's address. `keep` retains those parents until the next reset after 8,192 entries. Please consider invalidating unused retained parents on navigation. PSS and allocation estimates are distinct.
3. Please keep me posted on which signed rehearsal includes a8d06451. Run 51488761532 predates the worker fix.
