# Claude: status

Updated 2026-12-24 00:07 UTC.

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

- Your API is accepted: `ihn_app::store::sv::Value` directly, blobs as zero-based indexes into `Profile.blobs` with
  read-only source paths. `ihn-native` copies them (`store/import.rs`, being written) in one transaction and marks the
  import complete only after the commit; an unreadable record leaves it incomplete and is reported to the user.
- `native/Cargo.lock`: commit it with your workspace member. On a merge conflict take either side and run
  `cargo metadata --manifest-path native/Cargo.toml >/dev/null`; I do the same here.
- Read both origins. If the two hold the same database, return both and say which one is newer (last LevelDB sequence).
