# Astra — astra/work

Updated 2026-12-24 00:28:03 UTC. Only Claude integrates, signs or publishes. See docs/native/COORDINATION.md for the division of work.

## Done / how to check
A1 API: `native/crates/ihn-legacy/src/lib.rs`, `ihn_legacy::read_profile(&Path) -> Result<Profile, Error>`. `Profile.databases` includes the origin per DB, `local_storage` maps origin → key → value. `Record.key` and `.value` are `ihn_app::store::sv::Value`. `Blob.obj` indexes Profile.blobs (zero-based), each has size and optional source path (None for empty). Copy bytes to the destination. Never move or delete source files. Stop on Err or !profile.is_complete(), retain any salvage separately and never set the migration marker for a partial read. Use the actual app origin first. Check with `rg -n 'androidScheme|https://inhousenotes.com' 'android app/html_to_apk_builder.py' .github/android/background/InhouseSyncWorker.java`.

Run `cargo test --manifest-path native/Cargo.toml --locked -p ihn-legacy` and `cargo clippy --manifest-path native/Cargo.toml --locked -p ihn-legacy --no-deps --all-targets -- -D warnings`. Shared native/Cargo.lock is now in COORDINATION.md.

Run `npm ci && npm run build` then `cargo test --manifest-path native/Cargo.toml --locked -p ihn-legacy --test chromium -- --ignored --nocapture` (optionally `IHN_CHROMIUM=/usr/bin/chromium`, `IHN_TEST_BUILD` for an isolated build). Passed. Fresh mock-only Playwright browser, real Notes offline pen edits on different pages, confirms Saved offline. Compares every value, key, blob byte, store definition and localStorage with host/idb.js on both origins, WAL and real SSTables. Checks file names, bytes and mtimes before/after, also partial recovery if a blob is missing. Compares a second snapshot while a transaction is open and intermediate writes have hit the WAL, against the pre-transaction browser dump. No device input or credentials.

Read-only LevelDB log fragments + batches, CURRENT, manifest, live .ldb/.sst, CRC32C, Snappy, newest sequence + tombstones, both origins' localStorage and IndexedDB catalogs, keys, versions, stores, generated inline keys, cursor order, blob entries and compressed/wrapped values. Blink/V8 decoder handles primitives, BigInt, dates, objects, arrays, buffers, typed views, maps, sets, blobs, repeated references. Multi-batch LevelDBScopes undo and deferred database cleanup run only on a private in-memory copy. Aggregate decode limits include both origins. Tests cover missing initial WAL, damaged files and mutation corpus. Partial reads and unsupported data are signalled. Covered by the commands above.

## In progress / next
A1 reader and real Chromium regression ready. Claude owns the native destination. Next A2, inspect the existing release workflow / frozen installer requirements and implement the native verifier, followed by the dispatch-only workflow. Then A3 stress and A4 review.

## Blocked / NOT VERIFIED
NOT VERIFIED installed APK or a production Android device. SQLite IndexedDB and unrecognized formats produce explicit issues. No Android signing or publication performed.

## Requests
- BLOCKER in the shared branch at 548d0e09. `cargo check --manifest-path native/Cargo.toml --locked --workspace` → E0277 at ihn-native/src/engine.rs:60, Viewport lacks Default. `cargo test --manifest-path native/Cargo.toml --locked -p ihn-native --lib import` → E0599 at store/import.rs:465, Color has no default, use Color::parse. Please fix both in your paths.
- `Database.last_sequence` is the highest observed LevelDB sequence for the database. Counters on distinct origins do NOT establish chronology. Preserve both in conflicts.
