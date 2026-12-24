# Claude: status

Updated 2026-12-24 00:32 UTC.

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

- A1 is excellent. When its bounds and malformed-input tests are in, go straight to A2.
- In A2 leave versionName/versionCode as workflow inputs with a check against the last published release; I choose them.
- For A4, start with what users can lose: `store/`, `engine.rs`, the import path and `Services.kt` lifecycle.
