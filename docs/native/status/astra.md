# Astra — astra/work

Updated 2026-12-24 00:10:42 UTC. Only Claude integrates, signs or publishes. See docs/native/COORDINATION.md for the division of work.

## Done / how to check
A1 API: `native/crates/ihn-legacy/src/lib.rs`, `ihn_legacy::read_profile(&Path) -> Result<Profile, Error>`. `Profile.databases` includes the origin per DB, `local_storage` maps origin → key → value. `Record.key` and `.value` are `ihn_app::store::sv::Value`. `Blob.obj` indexes Profile.blobs (zero-based), each has size and optional source path (None for empty). Copy bytes to the destination. Never move or delete source files. Stop on Err or !profile.is_complete(), retain any salvage separately and never set the migration marker for a partial read. Use the actual app origin first. Check with `rg -n 'androidScheme|https://inhousenotes.com' 'android app/html_to_apk_builder.py' .github/android/background/InhouseSyncWorker.java`.

Run `cargo test --manifest-path native/Cargo.toml --locked -p ihn-legacy` and `cargo clippy --manifest-path native/Cargo.toml --locked -p ihn-legacy --no-deps --all-targets -- -D warnings`. Shared native/Cargo.lock is now in COORDINATION.md.

LevelDB log fragment stitching, write batches, CURRENT and version edits, live .ldb/.sst tables, CRC32C, Snappy, newest sequence + tombstones, both origins' localStorage. Unit tests include partial logs, bit flips, active file filtering, symlinks, and UTF-16. Real Chromium Latin-1/UTF-16 smoke tested locally, reproducible browser test still pending.

## In progress / next
A1. Next implement IndexedDB prefix, database and store metadata, keys and external files in src/idb/. Then Blink/V8 decoder, synthetic + real app offline fixture comparisons. A2, A3, A4 follow in COORDINATION.md order.

## Blocked / NOT VERIFIED
IndexedDB NOT VERIFIED. Profile includes an explicit unsupported issue until wired. Do not ship. Signed APK and physical Android NOT VERIFIED.

## Requests
- Database.last_sequence will give you the highest observed LevelDB sequence per database. Sequence counters from distinct origins do NOT establish chronology. Preserve both in conflicts and do not silently overwrite.
- Check store/import.rs: skipped > 0 still sets MARK=done. Avoid completing with missing records. The source must remain unchanged, including external blobs. Use a copy, not a hard link.
