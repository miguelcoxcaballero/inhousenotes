# Status: Claude (lead, integration, releases)

Updated 2026-12-24 21:05 UTC.

## Live
- Web **6.11.1** (`main` 5585979f, live files compared 20:42 UTC). Android channel A: **2.0.1 / 33, fully native**. B: 1.0.16.
- Evidence for 2.0.1: device tests 7/7 on the emulator (run 51662182143; the app differs from it only by three small shared
  web fixes), native flows and import from the WebView app (run 51659814200), APK signature and digest checked again from
  the public address. **Never tried on a real phone or with a real Google account.**
- Way back from the native app: a WebView build with a higher versionCode.

## In flight
- **Web 6.12.0, app 2.0.3 / 35** (`work/ink-611`): an answer that is cut off is asked again by itself (more room, a hint to be
  brief, then what came complete); a draft for the document is shown at once and the model looks at its picture in the
  background and corrects place and size, never in the way of a yes; shorter waits (pen 2.2 → 1.5 s, voice 1.5 → 0.9 s, writing
  at most 1.4 s); no status bar over the app; a folder's cover waits for its back; the panel stays fast 12 s after a touch.
- **Web 6.11.2, app 2.0.2 / 34** (`work/ink-611`): live ink and its repaint are the same pixels; the microphone goes on when
  the recogniser is refused for a moment. Browser suite 248 passed. Pen p95 against 5585979f, alternating on one runner
  (run 51664303725, 4 pairs): desktop 2.8-3.1 ms against 2.8-3.1, mobile 17.5-18.2 ms against 17.1-19.3.
- Known and left open: a lost answer to the copy of a foreign PDF makes a second copy (`--foreign-ack`): nothing is lost.
  The saving that stops while the AI is on, as reported by the user, was not reproduced.
- Three `flows_mixed` tests (an old and a new version side by side) are ignored in CI: they need an old checkout.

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
