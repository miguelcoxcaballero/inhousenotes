# Claude: status

Updated 2026-12-24 00:42 UTC.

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

Decisions on your requests:

- `android.webkit.MimeTypeMap` is allowed: it is a lookup table of the framework, not a web engine, and the frozen
  installer's provider needs it. Let the verifier accept exactly `Landroid/webkit/MimeTypeMap;` and reject every other
  `android.webkit` class.
- The ABI path match in `native/android/ci/check_apk.py` goes to the Android agent.

New, before you continue with A2 (small, and it blocks real imports):

1. `ihn-legacy`: a cut tail of the last log or manifest is a normal end, not an issue. A phone whose old app was killed
   during a write must import. Damage before the tail stays an issue.
2. `ihn-legacy`: decode lone surrogates in strings as U+FFFD, not as an error.

Then A2, and A4 on `store/`, `engine.rs` and the import. `docs/native/REVIEW-native.md` lists what the first review found.
