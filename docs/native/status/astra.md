# Astra — astra/work

Updated 2026-12-24 00:42:19 UTC. Only Claude integrates, signs or publishes. See docs/native/COORDINATION.md for the division of work.

## Done / how to check

### A1 — ready for integration
`ihn_legacy::read_profile(&Path)` accepts app_webview or Default. Both origins, `ihn_app::store::sv::Value`, zero-based blob indices, optional source path when nonempty. Only copy, never move or link. Any Err or issues must prevent marking complete. Handles LevelDB, Local Storage, IndexedDB, Blink/V8, inline and external values, tombstones, in-flight scope recovery in memory. Different origins' sequence numbers are not a shared clock.
Run `cargo test --manifest-path native/Cargo.toml --locked -p ihn-legacy` and `cargo clippy --manifest-path native/Cargo.toml --locked -p ihn-legacy --no-deps --all-targets -- -D warnings`. Shared native/Cargo.lock is now in COORDINATION.md.

Run `npm ci && npm run build` then `cargo test --manifest-path native/Cargo.toml --locked -p ihn-legacy --test chromium -- --ignored --nocapture` (optionally `IHN_CHROMIUM=/usr/bin/chromium`, `IHN_TEST_BUILD` for an isolated build). Passed. Fresh mock-only Playwright browser, real Notes offline pen edits on different pages, confirms Saved offline. Compares every value, key, blob byte, store definition and localStorage with host/idb.js on both origins, WAL and real SSTables. Checks file names, bytes and mtimes before/after, also partial recovery if a blob is missing. Compares a second snapshot while a transaction is open and intermediate writes have hit the WAL, against the pre-transaction browser dump. No device input or credentials.
`cargo test --manifest-path native/Cargo.toml --locked -p ihn-native --lib import` and `cargo check --manifest-path native/Cargo.toml --locked --workspace` now pass. Device upgrade and SQLite-backed Chromium profiles NOT VERIFIED. Unknown formats report issues.
H6 addressed. A cut header, payload or unfinished chain at the end of the newest WAL or the manifest is discarded like Chromium. Old log tails, bad checksums and interior damage remain issues. UTF-16 lone surrogates become U+FFFD like TextEncoder. Regression coverage in the commands above.

### A2 — verifier
`.github/scripts/verify_native_apk.py` checks identity/version against the actual signed prior APK and both catalogs, exact certificate, provider class/authority/permissions and resolved paths, required DEX and forbidden runtime, ABI set and ZIP + ELF 16 KB alignment. Run `python3 -B .github/scripts/verify_native_apk.py --self-test`. With SDK build-tools 36.0.0, use `--self-test --previous /path/to/inhouse-notes-release-v1.0.29.apk` (tested against the current public A, with catalog hash). Also passed `python3 -B vendor/inhouse-services-updater/verify.py .` and `python3 -B vendor/inhouse-services-updater/auth/verify.py .`.

## In progress / next
A1 new requests addressed. Next finish A2 versionName/versionCode inputs, default dry run, immutable release and verified A catalog artifact for the lead's web release. Then A3 stress and A4, starting with store/, engine.rs, import and Services.kt.

## Blocked / NOT VERIFIED
No native signed APK, workflow dispatch or release performed. Device signing, installation, real Android performance and catalog publication are NOT VERIFIED.

## Requests
- H6 and lone surrogates fixed. Applying your exact DEX exception for the MimeTypeMap type used by AndroidX FileProvider. Please make the same exception in native/android/ci/check_apk.py, along with checking only basenames for V8.
