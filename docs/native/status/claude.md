# Status: Claude (lead, integration, releases)

Updated 2026-12-25 14:45 UTC.

## Live
- Web **6.25.0**. Android channel A: **2.0.15 / 47**, fully native. B: 1.0.16.
- Evidence: Production checks 51746645481 (c488b309), Native Android 51741666434 and Native checks 51738842149 green; 96,000
  simulated histories clean (51733225994); 1,600 kills of the browser during saves without a lost stroke (51720517845).
  Scores: `scores/latest.md`.
- 2.0.7: folders draw one card instead of the library behind it. On the emulator, frames while folders open and close:
  p99 87 -> 19 ms, worst 179 -> 59 ms.
- **Not verified**: 120 Hz, pen latency and power on a real tablet; a real Google account on two devices; the companion with
  a real model. What the user reports from their tablet is the only evidence there.

- 2.0.8: layers of a list that no longer scrolls moved the cards of the new one (folders over the search box in Starred); fixed in
  `ihn-ui/src/paint.rs`, checked by `starred_folders_stay_in_their_place`. The companion's key has a copy in the person's Drive
  (`agent/vault.rs`, BEHAVIOUR-CHANGES section 10); tried with the simulated Drive only.

- 6.25.0 / 2.0.15: the companion chooses the colour of each thing it writes, corrects in red on the writing, shows three
  dots while it thinks, answers handwriting far more readily and puts a new answer where the last one was.
- 6.24.0 / 2.0.14: the header shows a photo per person, without rings, badges or link states, and a touch lists names and
  devices. The web looks for a release on the way back Home, once the exit export has ended. **Order of a release:** run
  `release.mjs` first and build the APK from that commit. 2.0.13 was built before it and called itself 6.22.0.
  After removing or changing an `animation` of `index.html`, run `node native/tools/record-anim.mjs`; the APK build compares them.
- 6.23.0 / 2.0.13: one model only; `agent/aurora.rs` draws the light behind the panel's buttons on a canvas, from the loudness
  in `ear.rs` (a recogniser gives none: it is made up). Not yet seen on a real tablet.
- 6.22.0 / 2.0.12: `agent/ear.rs` finds what they say in the sound of the microphone (web: message 4; Android: 5, a byte in
  each character); `talk::who` asks OpenRouter's decision models who answers. Tested against a mock only: no real key here.
- 6.21.0 / 2.0.11: the learnt letter keeps the writer's proportions and shapes (`hand/style.rs`; measured with
  `examples/own_style.rs`: distance to the writer's own letters 0.080 → 0.057, read right 95.6 %).
- 6.20.0 / 2.0.10: a part is selected and changed with words (`agent/deeds.rs`, `words.rs`), pages by voice, dots while an
  answer comes (`dots.rs`), rules of the paper (`ruling.rs`), their letter learnt by itself and made tidy (`letter.rs`,
  `ihn-core/src/hand/style.rs`). Tried with a simulated model and Drive, and with the public handwriting of four people.

## Random input
- `native/crates/ihn-native/tests/random.rs`: 75,000 random actions on the engine (3 seeds), no panic, worst step 49 ms.
- "Native Android monkey": four runs, 159,284 events, no crash of Notes, **none complete**, so the criterion stays not
  verified. 51743217206 (60,480): Notes did not answer for 5 s, no trace kept. 51749869802 (28,435): the same, with a trace:
  after a removed task the first frames wait in `glLinkProgram` of the emulated GPU. 51749872066 and 51749874262: the Google
  app and Android itself stopped answering. A machine with a real GPU, or a tablet, is needed for a complete run.

## Known and left open
- A lost answer to the copy of a foreign PDF makes a second copy (`--foreign-ack`): nothing is lost.
- Mobile web pen p95 in the scores changes from run to run (12.5 to 18 ms): Chromium without a GPU copies the page canvas on
  every frame. The app's own part is about 0.6 ms (4x slowdown) and has not changed since 6.3.0.
- Phones with a camera in the screen keep an empty strip above the header (cosmetic).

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
