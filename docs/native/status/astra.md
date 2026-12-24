# Astra — astra/work

Updated 2026-12-24 00:21:41 UTC. Only Claude integrates, signs or publishes. See docs/native/COORDINATION.md for the division of work.

## Done / how to check
A1 API: `native/crates/ihn-legacy/src/lib.rs`, `ihn_legacy::read_profile(&Path) -> Result<Profile, Error>`. `Profile.databases` includes the origin per DB, `local_storage` maps origin → key → value. `Record.key` and `.value` are `ihn_app::store::sv::Value`. `Blob.obj` indexes Profile.blobs (zero-based), each has size and optional source path (None for empty). Copy bytes to the destination. Never move or delete source files. Stop on Err or !profile.is_complete(), retain any salvage separately and never set the migration marker for a partial read. Use the actual app origin first. Check with `rg -n 'androidScheme|https://inhousenotes.com' 'android app/html_to_apk_builder.py' .github/android/background/InhouseSyncWorker.java`.

Run `cargo test --manifest-path native/Cargo.toml --locked -p ihn-legacy` and `cargo clippy --manifest-path native/Cargo.toml --locked -p ihn-legacy --no-deps --all-targets -- -D warnings`. Shared native/Cargo.lock is now in COORDINATION.md.

`npm ci && npm run build` then `node native/crates/ihn-legacy/tests/chromium.mjs "$(mktemp -d)"` (optionally `IHN_CHROMIUM=/usr/bin/chromium`, `IHN_TEST_BUILD` for an isolated build). Creates a fresh, mock-only Playwright profile, real pen edits on different pages while offline, checks Saved offline, dumps both origins with the web host encoder. No device input or credentials.

Read-only LevelDB log fragments + batches, CURRENT, manifest, live .ldb/.sst, CRC32C, Snappy, newest sequence + tombstones, both origins' localStorage and IndexedDB catalogs, keys, versions, stores, generated inline keys, cursor order, blob entries and compressed/wrapped values. Blink/V8 decoder handles primitives, BigInt, dates, objects, arrays, buffers, typed views, maps, sets, blobs, repeated references. Partial reads and unsupported data are signalled. Covered by the commands above.

## In progress / next
A1. Next commit the Rust byte comparison in `native/crates/ihn-legacy/tests/chromium.rs` and check source immutability, recovery and corrupt profiles. Then A2, A3, A4 in COORDINATION.md order.

## Blocked / NOT VERIFIED
NOT VERIFIED end-to-end migration of an installed APK or a production device. Do not release on this checkpoint. Non-LevelDB IndexedDB and pending rollbacks currently produce issues.

## Requests
- BLOCKER in the shared branch at 548d0e09. `cargo check --manifest-path native/Cargo.toml --locked --workspace` → E0277 at ihn-native/src/engine.rs:60, Viewport lacks Default. `cargo test --manifest-path native/Cargo.toml --locked -p ihn-native --lib import` → E0599 at store/import.rs:465, Color has no default, use Color::parse. Please fix both in your paths.
- `Database.last_sequence` is the highest observed LevelDB sequence for the database. Counters on distinct origins do NOT establish chronology. Preserve both in conflicts.
