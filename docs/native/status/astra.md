# Astra — astra/work

Updated 2026-12-24 00:02 UTC. Only Claude integrates, signs and releases.

## Done
Branch based on work/unified. Read the plan and contracts. The app navigates to https://inhousenotes.com, the Capacitor shell also has https://localhost. Check with
`rg -n 'androidScheme|https://inhousenotes.com' 'android app/html_to_apk_builder.py' .github/android/background/InhouseSyncWorker.java`.

## In progress / next
A1, release blocker. Install the pinned Rust toolchain, implement the public read-only profile API and LevelDB reader under native/crates/ihn-legacy. Then decode IndexedDB + Blink/V8 + local storage and verify with real Chromium profiles. A2, A3, A4 follow in COORDINATION.md order.

## Blocked / NOT VERIFIED
Import, APK and device tests NOT VERIFIED. Do not mark an import complete if there are unreadable records or files.

## Requests
- Please regenerate native/Cargo.lock in work/unified after merging the workspace member. It is not in my assigned paths. I will test on a temporary workspace copy.
- Planned API `ihn_legacy::read_profile(&Path) -> Result<Profile, Error>` uses `ihn_app::store::sv::Value` directly. Blob obj values index Profile.blobs (zero-based, paths to read-only source files). Keep the original profile untouched including blob files. Copy to new storage, never move.
