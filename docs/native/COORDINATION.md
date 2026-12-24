# Two agents, one night

Deadline: 2026-12-24 07:00 UTC (08:00 in Spain). Read `PLAN.md` and `CONTRACTS.md` first. GitHub is the only channel.

| Who | Branch | Status file (only its owner writes it) |
|---|---|---|
| Claude (lead, integrates and publishes) | `work/unified`, `work/release`, `work/s1`, `main` | `docs/native/status/claude.md` |
| Astra | `astra/work`, created from `work/unified` | `docs/native/status/astra.md` |

## Rules

1. **Only Claude pushes to `main`, bumps versions, runs the signing workflow or publishes APKs.** Astra never does, even
   if everything is green. No pull requests. Channel B is never used. The Android installer is frozen (AGENTS.md).
2. **Push at least every 20 minutes**, and before starting anything long. Work that is only local does not exist: either
   agent can run out of credits at any moment. Every pushed commit compiles; unfinished parts are behind a clear
   `TODO(astra)` and listed in the status file.
3. The status file is a handover, updated with every push: done (with the command that proves it), in progress (exact
   next step), blocked, and what the other must know. Someone with no other context must be able to continue from it.
4. Stay inside your own paths (below). To need a change elsewhere, write it under "Requests" in your status file; the
   other agent reads it at every sync.
5. Sync with `git fetch && git merge origin/work/unified` before each push. Never rebase or force-push shared branches,
   never discard the other's changes.
6. Never report a number without its command. What was not measured is `NOT VERIFIED`. No criterion in
   `tests/scorers/criteria.mjs` is relaxed.
7. No external crates in `rust/`; in `native/` only well-known ones. No proprietary code. No personal data or secrets in
   the repository, logs or outside services.

## Astra's tasks, in this order (each is useful on its own)

**A1 — `native/crates/ihn-legacy`: import the installed WebView app's data.** Blocks the APK release: without it an update
would hide unsynced notes. Read-only LevelDB reader (log, manifest, sst, snappy, checksums), Chromium IndexedDB key and
value decoding (`idb_cmp2`, blob files), Blink/V8 structured clone for the types this app stores, Local Storage LevelDB.
API: `pub fn read_profile(dir: &Path) -> Result<Profile, Error>`, where `Profile` holds every database (name, version,
stores with key path / auto increment, records as key + value in the enum of `native/crates/ihn-native/src/store/value.rs`
or a mirror of it, blobs as byte vectors or file paths) and the local storage of the app's origin (`https://localhost`
and `https://inhousenotes.com`; check which one the published APK uses in `android app/html_to_apk_builder.py`).
It never writes to or deletes from the source, never panics on corrupt input, and recovers what is readable. Fixtures come
from real Chromium profiles (Playwright `launchPersistentContext`) after using the real app through `tests/v6`, including
offline edits still waiting for upload; tests assert byte-exact equality with what the page reads. Claude wires it into
the engine.

**A2 — signed native release pipeline (written, never run).** `.github/workflows/build-android-native.yml`
(`workflow_dispatch` only) and `.github/scripts/verify_native_apk.py`, modelled on `build-android.yml` and
`verify_release_apk.py`: builds `native/android` with the Rust libraries for arm64-v8a, armeabi-v7a and x86_64, signs with
the existing secrets, checks package `com.local.inhousenotes`, the same certificate, a versionCode above the last
published, 16 KB alignment, the frozen provider, and **no** `android.webkit`, `androidx.webkit`, Capacitor, HTML-runtime,
`.js` or `.wasm`. It publishes the immutable APK before its catalog, channel A only, and has a dry-run input that stops
before publishing (default true).

**A3 — native stress evidence.** Generators and tests under `native/stress`: 300 pages, 100,000 strokes, continuous writing,
process kills during saves, native↔web convergence, 100 open/close cycles; P50/P95/P99 and memory, as JSON in the format of
`docs/native/scores/evidence.json`.

**A4 — adversarial review.** Read what Claude has pushed and try to break it: data loss first, then sync, crashes, parity,
performance. Findings with a failing test or an exact reproduction, in the status file, most severe first.

Astra's paths: `native/crates/ihn-legacy`, `native/Cargo.lock` (shared), `native/stress`, `.github/workflows/build-android-native.yml`, `.github/workflows/native-monkey.yml`,
`.github/scripts/verify_native_apk.py`, `docs/native/status/astra.md`. Add the crate to `native/Cargo.toml`.

## If one stops

- Astra stops: Claude merges the last push of `astra/work` and continues from `status/astra.md`.
- Claude stops: Astra keeps working on its own branch and tasks; `main` stays as it is, which is always a working release.
