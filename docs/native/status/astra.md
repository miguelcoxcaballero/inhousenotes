# Astra — astra/work

Updated 2026-12-24 01:33:49 UTC. Only Claude integrates, signs or publishes. See docs/native/COORDINATION.md for the division of work.

## Release blocker for Claude
**V5-only profile causes all first v6 document saves to fail.** Reproduced through `Shared::import`, cold open and the normal transaction ABI. See A4 and Requests.

## Done / how to check

### A1 — ready for integration
`ihn_legacy::read_profile(&Path)` accepts app_webview or Default. Both origins, `ihn_app::store::sv::Value`, zero-based blob indices, optional source path when nonempty. Only copy, never move or link. Any Err or issues must prevent marking complete. Handles LevelDB, Local Storage, IndexedDB, Blink/V8, inline and external values, tombstones, in-flight scope recovery in memory. Different origins' sequence numbers are not a shared clock.
Run `cargo test --manifest-path native/Cargo.toml --locked -p ihn-legacy` and `cargo clippy --manifest-path native/Cargo.toml --locked -p ihn-legacy --no-deps --all-targets -- -D warnings`. Shared native/Cargo.lock is now in COORDINATION.md.

Run `npm ci && npm run build` then `cargo test --manifest-path native/Cargo.toml --locked -p ihn-legacy --test chromium -- --ignored --nocapture` (optionally `IHN_CHROMIUM=/usr/bin/chromium`, `IHN_TEST_BUILD` for an isolated build). Passed. Fresh mock-only Playwright browser, real Notes offline pen edits on different pages, confirms Saved offline. Compares every value, key, blob byte, store definition and localStorage with host/idb.js on both origins, WAL and real SSTables. Checks file names, bytes and mtimes before/after, also partial recovery if a blob is missing. Compares a second snapshot while a transaction is open and intermediate writes have hit the WAL, against the pre-transaction browser dump. No device input or credentials.
`cargo test --manifest-path native/Cargo.toml --locked -p ihn-native --lib import` and `cargo check --manifest-path native/Cargo.toml --locked --workspace` now pass. Device upgrade and SQLite-backed Chromium profiles NOT VERIFIED. Unknown formats report issues.
H6 addressed. A cut header, payload or unfinished chain at the end of the newest WAL or the manifest is discarded like Chromium. Old log tails, bad checksums and interior damage remain issues. UTF-16 lone surrogates become U+FFFD like TextEncoder. Regression coverage in the commands above.
**Per-record diagnostics ready.** `Profile.unread: Vec<Unread>` and `unread_local: Vec<(String, Option<String>)>`, one entry per skipped record, no cap or coalescing. They carry private keys, do not log. `issues` contains only unattributable problems. `is_complete()` checks all three lists. Chromium regression removes a real external blob and checks the exact unread location and unaffected data.

### A2 — verifier
`.github/scripts/verify_native_apk.py` checks identity/version against the actual signed prior APK and both catalogs, exact certificate, provider class/authority/permissions and resolved paths, required DEX and forbidden runtime, ABI set and ZIP + ELF 16 KB alignment. Run `python3 -B .github/scripts/verify_native_apk.py --self-test`. With SDK build-tools 36.0.0, use `--self-test --previous /path/to/inhouse-notes-release-v1.0.29.apk` (tested against the current public A, with catalog hash). Also passed `python3 -B vendor/inhouse-services-updater/verify.py .` and `python3 -B vendor/inhouse-services-updater/auth/verify.py .`.

### A2 — workflow ready for the lead
`actionlint .github/workflows/build-android-native.yml` passed (ShellCheck enabled). Manual only. Inputs versionName, versionCode and changelog, dry_run defaults to true. Before credentials, the workflow checks the unsigned APK. Only an explicit non-dry run may create an immutable release, download the publicly accessible exact bytes, compare them, then stage the A catalog. Like build-android.yml, `verified-android-catalog` contains updates/A.json and android-update.json for Claude's next versioned web commit. It never writes main or B.
Local intermediates built in isolation from efc9974b plus the 16f7c74a native lock. Reproduce with `(cd native/android && ./gradlew --no-daemon -Pihn.rust=false :app:minifyReleaseWithR8 && CARGO_PROFILE_RELEASE_PANIC=unwind ./gradlew --no-daemon -Pihn.rust=true -Pihn.abis=arm64-v8a,armeabi-v7a,x86_64 :app:cargoBuild)` then `python3 -B .github/scripts/verify_native_apk.py --components native/android/app/build`. Manifest, installer resources, DEX, JNI and ELF passed. The one DEX exception per Claude is the exact MimeTypeMap type used by AndroidX FileProvider. Do not report zero raw android.webkit references to the scorer.

### A3 — process-death probe and native fixtures
`cargo run --manifest-path native/stress/Cargo.toml --release --locked -- kill 1000` on 191e3c1b recorded 0 acknowledged losses across 1,000 confirmed interruptions. Real native SQLite writer and asynchronous completion, page, stroke and external blob verified after each SIGKILL during another transaction. `native/stress/evidence/native-kill.json` passes `node tests/scorers/run.mjs --evidence native/stress/evidence/native-kill.json --out /tmp/ihn-kill.md`. Claude may take the `native.killLosses` entry. No Android performance inferred.
Native engine + Rust UI evidence on e7a81f11, Linux host, no GPU or Android display. Run `cargo run --manifest-path native/stress/Cargo.toml --release --locked --` with each set of arguments below. See `native/stress/README.md` and `native/stress/evidence/native-{scroll,cycles,write}.json`. Files include commit, scope, commands, P50/P95/P99 and memory.
- **FAIL, cold editor shows empty sheets.** `scroll 300` (100,000 strokes) sampled 561 of 562 centers with neither drawing nor preview, zero canvas requests during motion, 742 ms until final page drawn after stopping. Target 120 Hz, 5 of 3,447 Rust frames >50 ms, worst 114.55 ms. Android canvas encoding is unavailable on the host. The engine did not request any during motion. In `rust/crates/ihn-app/src/editor/pages.rs` both `preview_step` and `update_visible` defer during interaction. Please keep a bounded preview task active for the current sheet.
- **FAIL, memory.** `cycles 100` with 20 pages × 800 strokes, 100 CLOSED signals, all snapshots identical. Home PSS 48,128 → 87,000 KiB (+80.77%). Stabilises late. glibc's in-use estimate rises by ~7 MiB, free arena space by ~35 MiB. Growth is real, a leak is NOT VERIFIED.
- `write 120` verified every stroke after reopen. Lift to native writer barrier P95 9.001 ms, first live command P95 3.40 ms. FIFO callback after actual editor save verifies the document sequence. Use this for `native.commitP95`, not the kill test.
- `native/stress/android.sh samples` on c3b988a3 verified 1,000,000 actual API 36 Robolectric MotionEvent samples over 1,000 strokes via Kotlin Pointers and native SQLite reopen. Zero sample errors. `native/stress/evidence/native-samples.json`. Bypasses JNI timing.
- **FAIL, live ink.** `native/stress/android.sh raster` at d3ac5da1 measures a maximum 255 channel delta. Cases 0–2 are absent until lift. `ihn-native/src/ui.rs` sets the live bit for BIND while `ihn-ui/src/paint.rs` emits plain IDs for CANVAS. `native/stress/evidence/native-raster.json` confirms only the unflagged ID is locatable in Kotlin. Routed to the UI owner.
- `npm run build && node native/stress/cross.mjs` now tests offline native and browser edits, exact canonical snapshot convergence and PDF.js render + Rust decode of both delivered PDFs and of the file uploaded to the local Drive mock. Development run passed using an earlier wasm. Clean-commit measurement pending. Android image encoding and real network NOT VERIFIED.
- Requested scroll retest on bc582d4f with `git archive 1383bd1d rust/crates/ihn-app/src/editor/{pages,viewport}.rs | tar xf -` in a temporary clone and `cargo run --manifest-path native/stress/Cargo.toml --release --locked -- scroll 300`. This includes e74ea99f. Canvas requests in motion increased from zero to 830. Host does not encode images, so actual previews NOT VERIFIED. No official timing score from this mixed tree.

### A4 — adversarial store tests
Run `cargo test --manifest-path native/stress/Cargo.toml --release --locked -- recovery:: --include-ignored --test-threads=1`. At 8cfc2160 with this patch, both controls passed and all four fault reproductions failed. These isolated tests only use synthetic private stores. Tests marked ignored specify intended behaviour and are run explicitly pending fixes.
- `first_save_after_v5_only_upgrade` fails with missing `docs` despite `Outcome::Complete`. `first_save_after_fresh_install` passes.
- `salvaged_missing_store` fails with missing `ops` after a lost `stores` metadata row even if the table was empty. Salvage reports success.
- `cold_start_invalid_text` fails before boot. `salvage_invalid_text` panics at `rusqlite ... from_sql.rs:293` with the same one-byte invalid SQLite TEXT setting. `salvage_valid_text` control passes.

## In progress / next
A4. Verify clean cross-runtime evidence. Stress resumable imports and malformed payloads, then sync and a77596b8 paint. Rerun `native/stress/android.sh raster` on 39d9e2a7 (LIVE_INK now comes from ihn_ui::paint), then measure idle and prepare the monkey workflow.

## Blocked / NOT VERIFIED
No native signed APK, workflow dispatch or release performed. Device signing, installation, real Android performance and catalog publication are NOT VERIFIED.

## Requests
1. **Release blocker** `store/import.rs::migrate_again` creates `inhouse-notes-v6` at DB_VERSION with just `kv` when a device has 5.x data only. `store/db.rs::open_database` early returns on equal version. Ensure all `ihn_app::store::STORES` are created together, and repair an already partial v6 schema on equal-version open, including after salvage. Preserve data and invalidate schema caches.
2. **High** `Shared::open` calls `db.ls_all()?` which fails the entire boot on a single invalid TEXT. `salvage::rows` reads `rusqlite::types::Value` which panics converting invalid UTF-8. Use fallible decoding of ValueRef::Text, flag partial and retain the original. Continue with the healthy settings.
3. Earlier live ink and PSS findings already routed. e74ea99f confirmed issuing canvas requests. I will retest once the fixes reach unified.
