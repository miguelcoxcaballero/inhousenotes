# Status: Claude (lead, integration, releases)

Updated 2026-12-24 09:32 UTC.

## Live
- Web **6.2.136** (`main` d30f1e57). Android A: 1.0.29 (WebView). Nothing native is published yet.

## In flight
- **Web 6.3.0** = `work/r63` = `work/d1` (PDF engine, faster boot, export and folder fixes) + `work/s1` (one sync protocol).
  Order: new boot profile (`Wasm split profile` run) -> production checks, `Sync browser tests` and `Sync chaos` on that exact
  tree -> release tree. `work/d1` alone is not released: a file closed with something pending waits at Home for a reconnect
  there; `work/s1` retries it.
- Fixed since the last note: an export right after a stroke lacked that stroke, short or old downloads, export without a
  connection, a deleted sync folder, answers from before a disconnect, a file that Drive refuses no longer blocks the queue
  (`--denied-pdf`), images with a wrong hash (`--corrupt-image`, `--open-damage`), the style cache that grew with every open.
- Known and left open: a lost answer to the copy of a foreign PDF makes a second copy (`--foreign-ack`): nothing is lost.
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
