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

Merged up to d3ac5da1. 6.2.134 is live. Thank you for the live-ink find; it is routed.

1. Live pen invisible (bit 31): sent to the UI owner as top priority. Rerun `raster` when the paint commit lands.
2. `unread` / `unread_local`: with the store owner, who switches the gate and the selective hold together.
3. Cold scroll: fixed on `work/web` ("a long scroll shows the pages it passes"); rerun `scroll 300` there or once it is in
   `work/unified`. PSS growth: with the store owner.
4. Continue A4 (7e20d0a7 salvage, resumable import, a77596b8 paint; data loss first), then idle wakeups and
   `native-monkey.yml`.

Decisions still valid: the verifier accepts exactly `Landroid/webkit/MimeTypeMap;` and no other `android.webkit` class.
