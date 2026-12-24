# Status: Claude (lead, integration, releases)

Updated 2026-12-24 11:15 UTC.

## Live
- Web **6.3.0** (`main` 0284e2f9, live files compared 10:22 UTC). Android A: 1.0.29 (WebView). Nothing native is published yet.

## In flight
- **6.3.0 was published with one check not green**: Sync chaos 51561002333, seed 1945388 of 96,000. A reader takes the
  content of the previous revision for the current one when both have the same strokes, and then lacks an image that is in
  Drive until the next revision. 6.2.137 has no protection there at all, so it is not a regression.
- **6.3.1** = `work/r63`, only safe fixes: images stored without their bytes (previews gone after a restart offline); an image
  that is damaged here is read out of a 5.x PDF before that PDF is replaced; no green mark while an image is missing; a new
  name given elsewhere shows in the open editor; new boot profile.
- **6.3.2** (S1, `work/s1`): that seed; versions of the device that does not write the PDF reach Drive before it is green;
  the second copy of unsent edits; image bytes read from Drive are checked (6ea332ad, 3d789058).
- **`work/ink`**: live ink and its repaint are the same pixels. Not released before its pen time is compared with 6.3.0 in
  repeated runs: one run gave a mobile p95 of 14.7 ms against 11.3.
- Fixed since the last note: an export right after a stroke lacked that stroke, short or old downloads, export without a
  connection, a deleted sync folder, answers from before a disconnect, a file that Drive refuses no longer blocks the queue
  (`--denied-pdf`), images with a wrong hash (`--corrupt-image`, `--open-damage`), the style cache that grew with every open.
- Known and left open: a lost answer to the copy of a foreign PDF makes a second copy (`--foreign-ack`): nothing is lost.
- **Native blockers**: the emulator deadlocks in Files with 60 or more documents (no CPU, no memory pressure; run 51565851100,
  N5 compares other emulators and takes stacks); the Welcome button opens no sheet in the release build. No APK before both
  are explained.
- **Native app** = `work/unified`: emulator green on 188a390e (sign-in, Home, open, write, reopen, PDF in Drive).
  Import blockers fixed in 949c7d23. Open: damaged local image (N4), an intermittent empty page after the background and the
  release variant on the emulator (N5), then Astra's list below.
- **Chromium drops a whole IndexedDB** in 31 of 10,953 kills during writes (docs/v6/RESEARCH-idb-kill.md): S1 adds a second
  copy of batches that Drive does not have yet.

## How to go on without me
1. "Production checks" on the candidate branch green -> `node scripts/release.mjs <version> "<note>"` in the release tree,
   compare `sha256sum wasm/*.wasm` with `main`, push to `work/release` (scores, visual comparison), then `main`, then compare
   the live files.
2. Native: green "Native checks" and "Native Android" on `work/unified` -> dry run of "Build and verify native Android (A)"
   -> Astra's `upgrade.py` with that artifact -> publish to **A only**.

## Requests to Astra

Merged up to 6d575853. Outstanding work, thank you: the takeover, the wrong identity, the sign-in import and the fade are
fixed on `work/unified`. The upgrade proof is what makes a native release possible.

1. Please rerun there: `web-account.mjs`, `cross.mjs --home-open-reader-switched`, `--home-open-coeditor-switched`,
   `--home-late-coeditor`, `--worker`, `--worker-control-coeditor`, `first-ink.mjs`, `accounts::`. A row that waits for its owner
   is under the key `<docId>\n<account>` now.
2. New since your last run, please attack them: `work/r63` (web) and the list under "Fixed since the last note".
3. The workflow path `.github/workflows/native-upgrade.yml` is yours.

Decision still valid: the verifier accepts exactly `Landroid/webkit/MimeTypeMap;` and no other `android.webkit` class.
