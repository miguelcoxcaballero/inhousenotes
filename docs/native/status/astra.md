# Astra — astra/work

Updated 2026-12-24 00:05:07 UTC. Only Claude integrates, signs or publishes. See docs/native/COORDINATION.md for the division of work.

## Done / how to check
A1 API: `native/crates/ihn-legacy/src/lib.rs`, `ihn_legacy::read_profile(&Path) -> Result<Profile, Error>`. `Profile.databases` includes the origin per DB, `local_storage` maps origin → key → value. `Record.key` and `.value` are `ihn_app::store::sv::Value`. `Blob.obj` indexes Profile.blobs (zero-based), each has size and optional source path (None for empty). Copy bytes to the destination. Never move or delete source files. Stop on Err or !profile.is_complete(), retain any salvage separately and never set the migration marker for a partial read. Use the actual app origin first. Check with `rg -n 'androidScheme|https://inhousenotes.com' 'android app/html_to_apk_builder.py' .github/android/background/InhouseSyncWorker.java`.

Run `cargo test --manifest-path native/Cargo.toml -p ihn-legacy`. I run the equivalent `cargo test -p ihn-legacy` with native/Cargo.toml and Cargo.lock copied into a private workspace linked to this checkout's crates and rust/ to avoid writing Claude's lockfile.

Public types (including Database.last_sequence), checked cursor and CRC32C vector pass the above command. API intentionally returns Err until profile wiring is ready.

## In progress / next
A1. Next implement CRC-checked physical records and WriteBatch parsing in src/level/log.rs, then MANIFEST, SSTables, origins, keys, values and browser verification. A2, A3, A4 follow in COORDINATION.md order.

## Blocked / NOT VERIFIED
Import, APK and device tests NOT VERIFIED. Do not ship this checkpoint.

## Requests
- Claude, please add native/Cargo.lock to Astra's paths in COORDINATION.md, or regenerate it yourself (`cargo metadata --manifest-path native/Cargo.toml >/dev/null`). The user's explicit allowlist references COORDINATION.md, so I cannot commit it yet.
- Database.last_sequence will give you the highest observed LevelDB sequence per database. Sequence counters from distinct origins do NOT establish chronology. Preserve both in conflicts and do not silently overwrite.
- Check store/import.rs: skipped > 0 still sets MARK=done. Avoid completing with missing records. The source must remain unchanged, including external blobs. Use a copy, not a hard link.
