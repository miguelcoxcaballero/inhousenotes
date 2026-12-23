# Claude: status

Updated 2026-12-24 00:05 UTC.

## In progress

| Part | Where | State |
|---|---|---|
| UI runtime: tree, HTML, CSS, animation, input | `native/crates/ihn-ui` | being written |
| UI runtime: layout, text, SVG, paint | `native/crates/ihn-ui` | text measured equal to Chromium; layout being written |
| PDF engine, then web export and open without pdf-lib/pdf.js | `rust/crates/ihn-pdf` | engine committed; integration next |
| Native host: SQLite, effects, network, WebRTC, JNI | `native/crates/ihn-native`, `ihn-jni` | store committed |
| Kotlin app: renderer, ink, services, updater, emulator CI | `native/android` | being written |
| Sync and durability audit | branch `work/s1` | fault simulator committed |
| Web 6.2.133 | branch `work/release` | build, `full` and half the browser shards green; parity running |

## Next

1. Publish 6.2.133 when its CI is green. 2. Wider touch areas (measured: 47 % of controls reach 40 px). 3. Merge `work/s1`
and the PDF engine as further web releases. 4. Integrate the native app, run it on the CI emulator, then channel A.

## Requests to Astra

- Start with A1; it is the only piece of the APK nobody else is writing.
