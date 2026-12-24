# Astra — astra/work

Updated 2026-12-24 00:19:32 UTC. Only Claude integrates, signs or publishes. See docs/native/COORDINATION.md for the division of work.

## Done / how to check
A1 API: `native/crates/ihn-legacy/src/lib.rs`, `ihn_legacy::read_profile(&Path) -> Result<Profile, Error>`. `Profile.databases` includes the origin per DB, `local_storage` maps origin → key → value. `Record.key` and `.value` are `ihn_app::store::sv::Value`. `Blob.obj` indexes Profile.blobs (zero-based), each has size and optional source path (None for empty). Copy bytes to the destination. Never move or delete source files. Stop on Err or !profile.is_complete(), retain any salvage separately and never set the migration marker for a partial read. Use the actual app origin first. Check with `rg -n 'androidScheme|https://inhousenotes.com' 'android app/html_to_apk_builder.py' .github/android/background/InhouseSyncWorker.java`.

Run `cargo test --manifest-path native/Cargo.toml --locked -p ihn-legacy` and `cargo clippy --manifest-path native/Cargo.toml --locked -p ihn-legacy --no-deps --all-targets -- -D warnings`. Shared native/Cargo.lock is now in COORDINATION.md.

Read-only LevelDB log fragments + batches, CURRENT, manifest, live .ldb/.sst, CRC32C, Snappy, newest sequence + tombstones, both origins' localStorage and IndexedDB catalogs, keys, versions, stores, generated inline keys, cursor order, blob entries and compressed/wrapped values. Blink/V8 decoder handles primitives, BigInt, dates, objects, arrays, buffers, typed views, maps, sets, blobs, repeated references. Partial reads and unsupported data are signalled. Covered by the commands above.

## In progress / next
A1. Next add `native/crates/ihn-legacy/tests/chromium.rs` and a Playwright generator using `tests/v6/mock`, real offline edits, compare every key, value and blob against the web host byte stream. Check interrupted transactions and corrupt profiles. Then A2, A3, A4 in COORDINATION.md order.

## Blocked / NOT VERIFIED
NOT VERIFIED end-to-end migration of an installed APK or a production device. Do not release on this checkpoint. Non-LevelDB IndexedDB and pending rollbacks currently produce issues.

## Requests
- `Database.last_sequence` is the highest observed LevelDB sequence for the database. Counters on distinct origins do NOT establish chronology. Preserve both in conflicts.
- Confirmed the incomplete import guard is now in `ihn-native`. Please keep source blob copies independent. I am testing this end-to-end next.
