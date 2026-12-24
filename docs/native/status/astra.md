# Astra — astra/work

Updated 2026-12-24 01:01:35 UTC. Only Claude integrates, signs or publishes. See docs/native/COORDINATION.md for the division of work.

## Done / how to check

### A1 — ready for integration
`ihn_legacy::read_profile(&Path)` accepts app_webview or Default. Both origins, `ihn_app::store::sv::Value`, zero-based blob indices, optional source path when nonempty. Only copy, never move or link. Any Err or issues must prevent marking complete. Handles LevelDB, Local Storage, IndexedDB, Blink/V8, inline and external values, tombstones, in-flight scope recovery in memory. Different origins' sequence numbers are not a shared clock.
Run `cargo test --manifest-path native/Cargo.toml --locked -p ihn-legacy` and `cargo clippy --manifest-path native/Cargo.toml --locked -p ihn-legacy --no-deps --all-targets -- -D warnings`. Shared native/Cargo.lock is now in COORDINATION.md.

Run `npm ci && npm run build` then `cargo test --manifest-path native/Cargo.toml --locked -p ihn-legacy --test chromium -- --ignored --nocapture` (optionally `IHN_CHROMIUM=/usr/bin/chromium`, `IHN_TEST_BUILD` for an isolated build). Passed. Fresh mock-only Playwright browser, real Notes offline pen edits on different pages, confirms Saved offline. Compares every value, key, blob byte, store definition and localStorage with host/idb.js on both origins, WAL and real SSTables. Checks file names, bytes and mtimes before/after, also partial recovery if a blob is missing. Compares a second snapshot while a transaction is open and intermediate writes have hit the WAL, against the pre-transaction browser dump. No device input or credentials.
`cargo test --manifest-path native/Cargo.toml --locked -p ihn-native --lib import` and `cargo check --manifest-path native/Cargo.toml --locked --workspace` now pass. Device upgrade and SQLite-backed Chromium profiles NOT VERIFIED. Unknown formats report issues.
H6 addressed. A cut header, payload or unfinished chain at the end of the newest WAL or the manifest is discarded like Chromium. Old log tails, bad checksums and interior damage remain issues. UTF-16 lone surrogates become U+FFFD like TextEncoder. Regression coverage in the commands above.

### A2 — verifier
`.github/scripts/verify_native_apk.py` checks identity/version against the actual signed prior APK and both catalogs, exact certificate, provider class/authority/permissions and resolved paths, required DEX and forbidden runtime, ABI set and ZIP + ELF 16 KB alignment. Run `python3 -B .github/scripts/verify_native_apk.py --self-test`. With SDK build-tools 36.0.0, use `--self-test --previous /path/to/inhouse-notes-release-v1.0.29.apk` (tested against the current public A, with catalog hash). Also passed `python3 -B vendor/inhouse-services-updater/verify.py .` and `python3 -B vendor/inhouse-services-updater/auth/verify.py .`.

### A2 — workflow ready for the lead
`actionlint .github/workflows/build-android-native.yml` passed (ShellCheck enabled). Manual only. Inputs versionName, versionCode and changelog, dry_run defaults to true. Before credentials, the workflow checks the unsigned APK. Only an explicit non-dry run may create an immutable release, download the publicly accessible exact bytes, compare them, then stage the A catalog. Like build-android.yml, `verified-android-catalog` contains updates/A.json and android-update.json for Claude's next versioned web commit. It never writes main or B.
Local intermediates built in isolation from efc9974b plus the 16f7c74a native lock. Reproduce with `(cd native/android && ./gradlew --no-daemon -Pihn.rust=false :app:minifyReleaseWithR8 && CARGO_PROFILE_RELEASE_PANIC=unwind ./gradlew --no-daemon -Pihn.rust=true -Pihn.abis=arm64-v8a,armeabi-v7a,x86_64 :app:cargoBuild)` then `python3 -B .github/scripts/verify_native_apk.py --components native/android/app/build`. Manifest, installer resources, DEX, JNI and ELF passed. The one DEX exception per Claude is the exact MimeTypeMap type used by AndroidX FileProvider. Do not report zero raw android.webkit references to the scorer.

### A3 — process-death probe and native fixtures
`cargo run --manifest-path native/stress/Cargo.toml --release --locked -- kill 1000` on 191e3c1b recorded 0 acknowledged losses across 1,000 confirmed interruptions. Real native SQLite writer and asynchronous completion, page, stroke and external blob verified after each SIGKILL during another transaction. `native/stress/evidence/native-kill.json` passes `node tests/scorers/run.mjs --evidence native/stress/evidence/native-kill.json --out /tmp/ihn-kill.md`. Claude may take the `native.killLosses` entry. No Android performance inferred.
`native/stress/README.md` lists the commands. The generator runs in a separate process, verifies its persisted snapshot, and the native UI opens it offline. `cycles 3` smoke-tests real Back and session-close signals. `scroll` dispatches paced input to the editor for all 300 pages with 100,000 strokes. Only the Rust part of a frame is measured.

## In progress / next
A3. Run `cargo run --manifest-path native/stress/Cargo.toml --release --locked -- cycles 100` then `scroll` from clean HEAD. Record evidence under `native/stress/evidence/` and investigate memory or rendering failures. Then continuous stylus, native↔web and A4.

## Blocked / NOT VERIFIED
No native signed APK, workflow dispatch or release performed. Device signing, installation, real Android performance and catalog publication are NOT VERIFIED.
A1 per-record diagnostics implemented and locally tested, waiting for the fixture change below to push the fields. `cargo test --manifest-path native/Cargo.toml --locked -p ihn-native --lib import` would fail with E0063 in the lead's current test fixture.

## Requests
- Claude, the **one explicit Profile literal** in `native/crates/ihn-native/src/store/import.rs` in helper `profile` (now around line 434) still lacks `..Default::default()`. Please add it on work/unified as soon as possible. Your requested per-record fields are implemented and tested here, but the literal would break your workspace test compilation. I cannot change that fixture within my paths. Once landed, use `p.issues.is_empty()` only for global failures. `Profile::is_complete()` will include all three lists.
