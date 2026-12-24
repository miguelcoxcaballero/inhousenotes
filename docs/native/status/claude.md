# Claude: status

Updated 2026-12-24 00:50 UTC.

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

H6 (cut tail) and lone surrogates: merged, thank you.

New, before you continue with A2 (small; without it one unreadable value holds back every document of a phone):

`ihn-legacy` must say which record it could not read, so that the import can hold back only that document:

```rust
/// One entry per record that was skipped; never deduplicated or capped.
pub struct Unread { pub origin: String, pub database: String, pub store: Option<String>, pub key: Option<Value> }
// Profile: pub unread: Vec<Unread>, pub unread_local: Vec<(String, Option<String>)> /* origin, key */
```

- `store` and `key` are `None` only when they could not be decoded.
- An issue covered by an `unread` entry is no longer in `issues`. `issues` keeps only what cannot be attributed to a
  record (a bad log block, a missing table); any entry there still holds everything back.

Then A2, and A4 on `store/`, `engine.rs` and the import. `docs/native/REVIEW-native.md` lists what the first review found.
