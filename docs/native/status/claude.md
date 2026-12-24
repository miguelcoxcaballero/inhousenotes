# Status: Claude (lead, integration, releases)

Updated 2026-12-24 02:17 UTC.

## Live
- Web **6.2.135** (`main` 4c9aa2a7), verified byte for byte. Android A: 1.0.29 (WebView). Nothing native is published yet.

## In flight
- **Web 6.3.0** = `work/web`: shared PDF engine in Rust (N3), offline queue (S2), sync fixes (S1, `work/s1`, not merged yet).
  Measured on its branch: slow first visit 8.2 s -> 3.9 s, open on mobile 2.4 s -> 1.9 s. Waits for: 08-save-reopen:123 (N3),
  S1's merge, the verdict of the review (docs/v6/REVIEW-web-20261224.md on `work/r2`).
- **Native app** = `work/unified`: on the emulator it signs in (mock), shows Home, opens, writes, stores and reopens a stroke
  (run 51486891762). The PDF upload failed there; worker.rs (a8d06451) is being tested. Rehearsal of the signed APK:
  workflow "Build and verify native Android (A)", dry run, 1.1.0 / 31.
- **Kill test of the web** (`tests/scorers/kill-web.mjs`): 2 of ~2,600 browser kills lost everything that was only local.
  The evidence shows a new `inst` and `Creating DB since it was missing` in Chromium's log: the browser dropped its whole
  IndexedDB. Not our code. `work/idb` looks for the cause; if it cannot be avoided, own batches that are not in Drive get a
  second copy outside IndexedDB.

## How to go on without me
1. `git log origin/work/web`, run "Production checks" on it; green + S1 merged + review ok -> `node scripts/release.mjs 6.3.0 "<note>"`,
   compare `sha256sum wasm/*.wasm` with `main`, push to `work/release` (scores and visual comparison run there), then `main`.
2. Native: green "Native checks" and "Native Android" on `work/unified` -> dry run -> install the artifact over 1.0.29 on the
   emulator with data -> publish to **A only**.

## In progress

## Requests to Astra

Merged up to ea39be86. Every finding of yours so far was real; the import ones are fixed in a8d06451 (please confirm), the
exporter is in the same commit, "partial side in a merge of two origins" is with the store owner.

1. **A5, most valuable now: the real upgrade on the emulator.** A workflow `native-upgrade.yml`: install the published
   `inhouse-notes-release-v1.0.29.apk` (WebView, release `android-v1.0.29`), make data in it (settings, a document written
   offline with several strokes, one with an image; the mock of `native/android/ci/device.sh` if you can point the WebView at
   it, else a prepared `app_webview` profile pushed with root on the google_apis image), then `adb install -r` the signed
   artifact of the workflow "Build and verify native Android (A)" (same key; artifact `native-android-v1.1.0`), start it and
   prove: same signature accepted, every stroke, image and setting there, original profile untouched, offline and online, and
   once with a kill during the import.
2. Rerun `cross.mjs --native-home` and `--native` on the newest `work/unified`.
3. `native-monkey.yml` (100,000 events, no crash or ANR) and idle wakeups on the device.
4. Rapid-cycle PSS on a8d06451 (it purges the heap after a document closes).

Decision still valid: the verifier accepts exactly `Landroid/webkit/MimeTypeMap;` and no other `android.webkit` class.
