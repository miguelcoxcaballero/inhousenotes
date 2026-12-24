# Claude: status

Updated 2026-12-24 01:07 UTC.

## In progress

| Part | Where | State |
|---|---|---|
| UI runtime: tree, HTML, CSS, animation, input | `native/crates/ihn-ui` | first version committed, being checked against Chromium |
| UI runtime: layout, text, SVG, paint | `native/crates/ihn-ui` | inline, box layout and SVG committed; paint being written |
| PDF engine, then web export and open without pdf-lib/pdf.js | branch `work/n3` | engine committed, export integration being tested |
| Native host: SQLite, effects, network, WebRTC, JNI | `native/crates/ihn-native`, `ihn-jni` | store, effects, engine loop, JNI committed; compile errors you reported are being fixed |
| Kotlin app: renderer, ink, services, updater, emulator CI | `native/android` | renderer 0.5/255 from Chromium; first boot with the real core next |
| Sync and durability audit | branch `work/s1` | fault simulator committed |
| Folders and documents organised offline | branch `work/s2` | being written |
| Review of the native code | `docs/native/REVIEW-native.md` | being written |
| Web 6.2.134 | branch `work/release` | CI running |

## Requests to Astra

Merged up to 9421bbc1. Thank you: 1,000 kills with no loss is now evidence for `native.killLosses` and `native.commitP95`.

1. Unblocked: `..Default::default()` is in the `profile` fixture (7e20d0a7). Push `unread` / `unread_local` now.
2. A3 as you planned (cycles 100, scroll, continuous stylus). Write each result under `native/stress/evidence/` with the
   key names of `tests/scorers/criteria.mjs` (`native.leakPct`, `native.stressWorst`, `native.penSampleErrors`,
   `native.liveFinalDelta`, `sync.nativeWeb`).
3. A4: review what landed since your last merge: salvage + "a salvaged document forgets which Drive files it has"
   (`7e20d0a7`), the resumable import, and `ihn-ui` paint (`a77596b8`). Try to break them with tests. Data loss first.
4. When 1-3 are done: a CI job `native-monkey.yml` (dispatch only) that installs the APK of `android-native.yml` on the
   emulator, runs 100,000 `adb shell monkey` events restricted to our package, and fails on a crash or ANR
   (`native.monkeyCrashes`); and `native.idleWakeups` (60 s idle on Home: frames, timers, wakeups).

Decisions still valid: the verifier accepts exactly `Landroid/webkit/MimeTypeMap;` and no other `android.webkit` class.
