# Native stress probes

Use the repository root and a Linux host with procfs. These are isolated host-side tests of the production Rust libraries. The nested workspace keeps test tooling out of Android. No credentials, real accounts, existing data directories or signing steps are needed.

```sh
cargo test --manifest-path native/stress/Cargo.toml --release --locked
cargo clippy --manifest-path native/stress/Cargo.toml --release --locked --all-targets --no-deps -- -D warnings
cargo run --manifest-path native/stress/Cargo.toml --release --locked -- kill 1000
```

JSON goes to stdout. Only use results from clean, committed release builds. Redirect outside the checkout. The command, revision, scope and UTC time travel with each value. Percentiles use nearest rank. Host times measure the indicated stages and cannot establish Android frame rate or stylus latency.

## Power interruption simulation at process level

Each iteration has a private temporary directory and a fresh writer process. The writer uses the real app transaction encoder and production store threads. It acknowledges a strict save of a new page, pen stroke and external attachment only after the completion callback. It starts another strict save with another stroke and a larger attachment.

The parent detects the SQLite WAL writer lock, varies the delay, stops the child, checks the child still owns the lock, then sends SIGKILL and waits for proof of termination. A missed window still undergoes recovery checks and is retried. A complete save of the in-flight transaction is legal. A torn save, missing acknowledged stroke, stale sequence, changed attachment, orphan file or failure to recover aborts the run with no passing evidence. Every reopen uses a new store after the writer is gone.

The probe reports `native.killLosses` only for at least 1,000 confirmed interruptions. Smaller runs use `stress.killLosses`. Timings include transaction encoding and acknowledgement, and separately opening, reading, comparing, and closing the recovered store. Memory is the writer's proportional set size just after acknowledgement. This models process death, with the OS still powered on.

## Opening, closing and scrolling

```sh
cargo run --manifest-path native/stress/Cargo.toml --release --locked -- cycles 100
cargo run --manifest-path native/stress/Cargo.toml --release --locked -- scroll
```

A separate process creates actual editable pen strokes using the app's document model. It stores the header and page chunks with the native store, reopens and compares a full snapshot fingerprint. Using a different process keeps generator memory out of the editor's PSS. Each probe starts the native engine with the production Rust UI, an offline test account, and a platform that collects display lists without drawing to Android. It verifies the open session against the original snapshot.

- `cycles` opens a dense 20-page document with 800 strokes per page, returns by the Android Back entry point and repeats in the same engine. The first open and return establish a baseline. Each reopen must release the previous session. The count of actual session-close events must equal the requested cycles. PSS includes the process allocator's caches and e2e logs. Growth alone does not establish a leak.
- `cycles-settled 100` keeps dispatching callbacks at the first and final Home for two seconds each so delayed allocator work can run. Both immediate and settled PSS are reported. This diagnostic uses a separate key and does not replace the rapid-cycle score.
- `python3 native/stress/profile-cycles.py 100` samples live allocations at both settled Home checkpoints on Linux with binutils and jemalloc (profiling enabled). It runs only the separate stress binary with the alternate allocator. Results are statistical estimates grouped by the first application frame in each allocation stack, useful for identifying retaining code paths. The temporary raw profiles are removed on exit. This produces no score.
- `scroll` opens a 300-page document with 100,000 strokes. Each target vsync delivers a wheel event to the native viewport, pumps messages, runs a Rust UI frame and collects display commands. The test checks page activation, distance traversed, display output, final page drawing and snapshot stability. The 120 Hz pacing target is an input to the test. Frame times stop before Android playback and composition. Neither host result is an on-device score.

`native/stress/evidence/` holds individual reports in the scorer's JSON format. Only the lead combines eligible measurements into the official evidence file.

## Continuous writing

```sh
cargo run --manifest-path native/stress/Cargo.toml --release --locked -- write 120
```

The same offline native editor gets stylus down, move with one historical sample, and up through the pointer ABI. Each stroke must issue a live-ink draw command before lift. The display reader validates the framing, follows surface bindings, counts draws on the live canvas and returns an explicit unavailable status to image encoders. It supplies no synthetic pixels. The scroll probe reports missing drawings and previews at sampled viewport centers, the number of canvas requests in motion and the time until the last full page renders after stopping. Rendering and encoding on Android require separate verification.

Immediately after lift the probe puts a FIFO callback behind the editor's own native write. The timestamp at that barrier is an upper bound on the time to commit. A read of the document sequence inside the callback must include the exact stroke. This uses the native adapter's FULL synchronous setting for journal writes. Reopening the store and replaying the journal must yield the complete snapshot seen in the session.

On a clean release build the full commands emit the scorer keys `native.leakPct`, `native.stressWorst` and `native.commitP95`. All three are Linux native host measurements with their boundaries recorded. The PSS result includes allocator memory. On glibc 2.33 or later the test also records allocator snapshots without trimming. Display-list timing and coverage are distinct. A rapid frame whose page has no drawing is still a visual defect.

## MotionEvent history from Android

```sh
native/stress/android.sh samples
```

With JDK 21, the Android project SDK and Rust installed, the script runs the Gradle wrapper in a disposable copy of the current commit. It compiles only the host tests. It never assembles an APK. Robolectric runs the production Kotlin `Pointers` with API 36 `MotionEvent` instances at density 2, including histories of varying length. The test checks each encoded coordinate, time, pressure, order and button against its source. A binary pipe file in the temporary directory connects the exact emitted bytes to the production Rust pointer ABI. This bypasses JNI timing.

The Rust side replays a million samples without real-time pacing, reopens SQLite, replays the journal and compares each stroke in draw order. Positions use one fixed page transform calibrated with two points of the first stroke, cross-checked against the reported viewport zoom. Pressure must match bit for bit, including the pen's defined carry of the previous non-zero pressure on lift. Any missing, extra, or altered sample fails the test. This is a sample-integrity test. It cannot establish physical stylus latency.

## Live ink against committed pixels

```sh
native/stress/android.sh raster
```

The test drives the production Rust editor through actual pointer events on a blank document. It records display lists before, during and immediately after each contact, including a tap, short segments, curves and variable pressure. The lift repeats the last coordinate. The Android test plays exactly those streams with the production Kotlin Presenter and CanvasEngine on Robolectric's API 36 native graphics backend (software canvas). It compares all four channels within each stroke region. A blank live and final pair aborts the test. A missing live stroke with a visible final is a real difference and contributes to the score. The result also records whether the high-bit live surface bindings can be located in the layer tree. A measured pixel difference above the threshold is reported to the scorer even when the probe itself ran correctly.

The first series preserves the original sample counts. The second keeps the point count fixed and changes spacing. The third uses closely spaced samples on either side of the live ink chunk boundaries. For each case, `tileCenters` lists the live drawing surface centers, `peak` locates the largest error and `extentX` spans the columns outside tolerance. All coordinates are in pixels relative to the contact origin. This separates small contour differences from seams when a new live surface appears.

This does not test a physical panel or the optional Android front buffer. The command creates a host-test source set in a private temporary directory just like the samples test.

## Native and web editing the same document

```sh
npm run build
node native/stress/cross.mjs
```

Install the repository's npm dependencies and Playwright Chromium first, or set `IHN_CHROMIUM` to a compatible Chromium executable. Use a clean checkout with the web build from that commit. `IHN_TEST_BUILD` selects an alternate built tree for experiments and suppresses the scorer key. `IHN_STRESS_DEBUG=1` prints progress and diagnostics to stderr.

The Rust child runs the production native engine, UI and SQLite store in a private directory. The browser loads the real test-enabled app and has a separate IndexedDB profile. Both use a synthetic account on the same local tests/v6 Google mock. The harness routes the native HTTP ABI through loopback, including upload part ranges and file downloads. No real Drive account or signalling server is needed.

After both open an identical, editable PDF, the test disconnects each client. The native session appends a stroke and the Chromium page receives pen input. Each must store a distinct revision before reconnect. The test requires the union of both edits, matching version vectors and matching canonical snapshot fingerprints. It forces an export on each side and independently opens all three PDFs (both deliveries and the mock's Drive file) in PDF.js. It checks for rendered ink and decodes each embedded snapshot with the Rust codec. Each must match the merged revision in full.

Run the additional cases individually after the same build.

```sh
node native/stress/cross.mjs --auto
node native/stress/cross.mjs --home
node native/stress/cross.mjs --restart
node native/stress/cross.mjs --conflict
```

All four require automatic Google Drive upload. The auto case waits for both editors to report saved and for the merged PDF. The home case closes both editors offline and looks for a successful headless upload on each device. The restart case also tears down the native engine, reopens its SQLite store offline and reconnects from Home. These two cases check the complete original strokes and distinct new pen paths in the remote PDF without reopening the document. The conflict case returns HTTP 412 once on a real conditional update and verifies recovery. The mock records whether the fault actually fired.

Test native PDF creation in isolation with `IHN_STRESS_DEBUG=1 node native/stress/cross.mjs --native` or `--native-home`. Only the native client opens Notes. It edits offline, reconnects in the editor or on Home, and must update the remote PDF automatically. A Chromium process is started solely to validate that PDF after a successful upload. This catches a broken native exporter even when another device could upload on its behalf.

Android bitmap encoding and settings have no platform implementation in this test. The native result may omit the raster template. The ink and editable snapshot checks still apply. The test measures convergence via the simulated network, not real internet latency or visual parity.

## Recovery regression tests

```sh
cargo test --manifest-path native/stress/Cargo.toml --release --locked -- recovery:: --include-ignored --test-threads=1
```

The tests operate only on disposable synthetic profiles. They check a first upgrade from 5.x, incomplete schema recovery, a damaged setting, a delayed UI callback and colliding attachments in two origins, with clean controls. Each test asserts the desired behaviour. Open issues are individually marked ignored until their implementation lands. The explicit command above includes them and returns failure while a regression remains.

Run `cargo test --manifest-path native/stress/Cargo.toml --release --locked -- restart::merge_ --include-ignored --nocapture` to check two independent edits of the same document. The incoming record declares its exact page chunk count. The tests compare a full revision with three ways to lose a page, including a key absent from the source with no reader-level warning. A partial side must never advance the active vector to cover the missing stroke.

Run the selective recovery tests with `cargo test --manifest-path native/stress/Cargo.toml --release --locked -- selective::`. These simulate a lost asset with and without a decodable key, and a blob that disappears between reading the index and copying its bytes. They require a complete document to stay available and editable, the affected one to be held as a unit, then its asset and exact revision to be restored after retry. The local storage tests in `recovery::` additionally edit one setting and delete another between attempts.

## Offline upgrade across two starts

```sh
npm run build
cargo test --manifest-path native/stress/Cargo.toml --release --locked -- upgrade::offline_upgrade_and_restart --ignored --nocapture
```

This test drives Chromium with synthetic Notes data and both Android origins. It passes both the clean and interrupted profiles to the native engine via its startup options. It opens the document offline, checks the exact editable snapshot and version vector, writes another stroke, leaves the editor, and repeats the cold start. It checks the stored upload obligation and compares the source bytes, modification times and link counts after each run. The web and native reference revisions are taken after closing the editor so that they include the last history entry.

## Idle on Home

```sh
cargo run --manifest-path native/stress/Cargo.toml --release --locked -- idle 60
```

This probe boots the native Rust editor with a cached account and synthetic local document, with the network offline. It verifies that the startup produced frames and that the correct account is on Home before and after the observation. It uses the engine's alarm and platform callbacks and schedules a frame only on request. After a fixed five-second startup, it counts platform wake calls plus vsync frames, with a breakdown by caller and the first events. No state probes or periodic timers are added during measurement. Timers coalesced inside one engine pump cannot be distinguished. Kotlin services and hardware power consumption are outside this Linux-host measurement. Short runs emit a diagnostic key only.

## Android Monkey (manual CI)

`.github/workflows/native-monkey.yml` takes the numeric ID of a completed `Native Android` run on `work/unified` that includes this driver, and an optional choice of the supplied seed. It checks the workflow origin, checks out that source, downloads only its `apk-x86_64` artifact and selects the benchmark variant. This workflow does not assemble, sign or publish an APK. Run `actionlint .github/workflows/native-monkey.yml` and `node native/stress/monkey.mjs --self-test` to check the definition and parser locally.

The driver requires a fresh emulator with no prior Notes install, waits for a successful Drive list on the local mock and runs `adb shell monkey` with a fixed seed and Notes package restriction. It monitors the crash and event logs throughout the run. Only a complete, verified run with 100,000 injected events, no crashes or ANRs and a responsive app on return emits `native-monkey.json`. Failures remain nonzero and retain diagnostics, with no passing measurement. A parser self-test is not emulator evidence.

For a local software AVD, `IHN_SOFTWARE_AVD=1` extends the installation, mock startup and injection deadlines. Event count, throttle, distribution and success requirements stay the same. `IHN_APK_COMMIT` may select the full source SHA of an existing APK when only the stress driver has changed. The driver checks the engine and platform source trees and records both commits. Use a fresh `RUNNER_TEMP` and an emulator with a working route to the host mock. CI defaults are unchanged.

For a separate touch stress run on a disposable software emulator, add `IHN_MONKEY_GESTURES=1`. The selection weights are 15% taps, 80% drags and 5% pinch gestures, with no global keys, activity switches or rotation. The count, throttle, crash guard, ANR checks and logcat requirements stay the same. This produces a separate `gesture-monkey.json` diagnostic. It cannot supply a score for the default mixed-input run.

`IHN_MONKEY_PROFILE=1` is an optional additional setting for a disposable software-only userdebug emulator. It seeds a returning session for the local mock before first launch, using Chromium to create synthetic local storage and `adb root` to provision the newly installed package. The driver requires empty app data, switches back to the shell user before launch, and still requires a successful Drive list on the mock. The resulting evidence covers returning users and excludes cold shared-provider discovery.

```sh
cargo test --manifest-path native/stress/Cargo.toml --release --locked -- restart:: --nocapture
```

The restart test uses a new private store and a child of the test process. After observing the first committed import markers and a subsequent SQLite writer lock, it kills only that child and checks that progress is strictly partial. Between starts it replaces a setting, deletes another and saves a concurrent document edit via the native transaction ABI. After resuming it compares all settings and the expected merge with both source-origin histories. The recovery tests above also compare imports of same-size and different-size original blobs on both origins, changing the last byte.

## Install-over on Android

The signed upgrade test accepts only the pinned published v1.0.29 and an existing release-signed native artifact. It never signs or publishes an APK. Run only on a fresh, disposable, adb-rootable Android emulator (API 34, default or google_apis image), with no Notes installation. The script changes emulator connectivity and leaves the synthetic installation in place. Use a fresh emulator for each trial.

```sh
npm ci --no-fund --no-audit
npm run build
npx playwright install chromium
export IHN_DEVICE_FIXTURE="$(mktemp -d)/fixture"
node native/stress/upgrade-profile.mjs "$IHN_DEVICE_FIXTURE" 30000
cargo test --manifest-path native/stress/Cargo.toml --release --locked -- --exact device::fixture_import --ignored --nocapture
python3 -B native/stress/upgrade.py --fixture "$IHN_DEVICE_FIXTURE" --old /tmp/inhouse-notes-release-v1.0.29.apk --new /tmp/inhouse-notes-release-v1.1.0.apk --output /tmp/upgrade-proof --kill
```

Omit `--kill` for the uninterrupted trial. `--check-home` additionally requires local Tesseract with English data and waits for both synthetic file titles on each screen. It does not retain OCR text. `IHN_CHROMIUM` may select an installed Chromium. The verifier needs JDK, Android build-tools 36.0.0, adb and Rust as for the native checks.

The script writes offline through the real web editor using tests/v6 synthetic documents and pen events. The test API only runs on localhost. A second, empty persistent Chromium profile receives the synthetic stores through the existing test codec at the actual installed origin, https://inhousenotes.com. It has no OAuth grant. This is a prepared profile, not a Google sign-in or a capture of a person's WebView.

After installing the old APK, the script provisions that profile once and replaces the APK with `adb install -r`. From this point the profile is only read. SHA-256, file attributes and package UID are checked before and after the installation and after each start. The interrupted trial sends SIGKILL to the package's own UID after progress was committed. A copy of the WAL must prove that import started but did not complete.

The verifier checks the APK's own SQLite completion marker and integrity before opening a private copy without a legacy profile. It checks all batch settings, retention, local preferences, image bytes, both pending uploads and both complete editable revisions (including pen geometry and history) after offline and online starts. The verifier waits for the current process's first native draw before capturing each mode, checks both PNG boundaries and rejects a process restart during capture. The online phase checks persistence across network changes. Actual Drive transfer with this synthetic account is tested separately by `cross.mjs` using the Google mock. Keep `upgrade.json` and the two synthetic screenshots only. Raw databases and profiles remain local.

### Alternative Chromium IndexedDB backend

Generate another synthetic profile to test embedded media in Chromium's SQLite backend. The first test below passes the reader output directly to the real destination. The second isolates the media handoff by writing byte-identical assets to a temporary directory outside the source and removing the directory before the cold reopen. Only the first can demonstrate that the real SQLite migration works.

```sh
export IHN_DEVICE_FIXTURE="$(mktemp -d)/fixture"
node native/stress/upgrade-profile.mjs "$IHN_DEVICE_FIXTURE" 12000 --sqlite
IHN_STRESS_DEBUG=1 cargo test --manifest-path native/stress/Cargo.toml --release --locked -- --exact device::fixture_import --ignored --nocapture
cargo test --manifest-path native/stress/Cargo.toml --release --locked -- --exact device::sqlite_media_control --ignored --nocapture
```

The optional Chromium switch does not imply the backend is enabled on any particular phone. The normal install-over probe explicitly requests LevelDB. SQLite testing on desktop can use Zstandard. The Android WebView backend uses Snappy, which the reader tests separately.

## Android idle diagnostics

On a disposable userdebug emulator with synthetic data, start the installed app on Home and leave it alone. Wait for the library to settle. Use the actual installed APK, its source SHA and existing CI run. The signed build can use the install-over fixture above. Start it again after the verifier has stopped it.

```sh
python3 -B native/stress/idle-device.py --self-test
adb root
adb wait-for-device
adb shell am start -W -n com.local.inhousenotes/.MainActivity
python3 -B native/stress/idle-device.py --apk /tmp/inhouse-notes-release-v1.1.0.apk --commit 10769abe --run 51488761532 --scenario upgrade-online
```

This checks the installed APK digest and foreground activity. A private tracefs instance records only scheduler wakeups targeting the app's main thread. A 60-second slice between trace markers excludes the measuring command's own wakeup after the deadline. The script rejects a trace with lost events or a process restart. It leaves the global tracing configuration alone. The Android frame counters bracket the trace and may cover slightly longer. This diagnostic includes framework work and excludes other threads. Keep it separate from the engine's platform callbacks, frame submissions and physical energy measurements.

## Pending uploads after migration

```sh
npm run build
export IHN_DEVICE_FIXTURE="$(mktemp -d)/fixture"
node native/stress/upgrade-profile.mjs "$IHN_DEVICE_FIXTURE" 12000
node native/stress/cross.mjs --upgrade-home
IHN_STRESS_DEBUG=1 node native/stress/cross.mjs --lost-folder
```

By default both trials import the prepared Chromium profile into a new native store. After running the Android verifier on the same fixture, set `IHN_DEVICE_COPY=/tmp/upgrade-proof/online` (or its `offline` sibling) to run with a private copy of that emulator's database and blobs. The reference digest in the verified upgrade report must match. Use only these synthetic files. All HTTP calls go to the local Drive mock.

The first run restores the original synthetic Drive PDFs and their sync folder. The second keeps the local cached folder ID but removes that folder from the mock. The documents themselves are still readable and writable. Both runs require the native Home queue to finish automatically with no editor or browser running. They compare both uploaded PDF revisions, verify the SHA-256 of every attachment and the two embedded PNGs against the source, then reopen each PDF in its own empty Chromium context with reads of other Drive media blocked. A passing PDF upload alone does not count as a completed sync. The removed-folder case currently reproduces a queue timeout and intentionally exits nonzero until recovery works.

## Saving while the network is in flight

```sh
npm run build
for m in block-ink block-pdf edit-in-flight lost-pdf-ack lost-ink-ack; do
  node native/stress/cross.mjs --"$m" || exit 1
done
```

The native engine and asynchronous store stay active while a selected network request or response is held. The two block cases delay one required write, checking that the dot stays pending. The edit case changes the document while a successful PDF response for the older state is still withheld. The lost-response cases let Drive accept the write and return a network failure to the app. No manual save or second editor is present.

Once the engine reports saved, the verifier uses the PDF that was already on the mock at the beginning of that pump. It checks every original and new pen path, coverage of the version vector from the latest local commit, the exact confirmed snapshot including automatic history, no unsealed strokes, and rendering through PDF.js. These are individual fault regressions, separate from the randomized sync scorer.

## Shared session discovery

```sh
cargo test --manifest-path native/stress/Cargo.toml --release --locked -- grant:: --include-ignored --test-threads=1 --nocapture
```

The real native engine starts with a synthetic Android provider and private storage. No credentials or external requests are used. The controls verify immediate discovery, explicit sign-out and preservation of an existing local account. The fault probes deliver a valid result just after the provider's timeout or make the first read unavailable, then resume the app with connectivity restored. They check whether the engine recovers without an interactive login. Provider callback times measure the test harness and are not device latency measurements.

## Automatic Home uploads during interruptions

Using the same synthetic `IHN_DEVICE_FIXTURE` as the install-over tests, run the following from the root after the web build. Optionally point `IHN_DEVICE_COPY` at the matching `offline` or `online` proof directory.

```sh
node native/stress/cross.mjs --home-restart-ack
node native/stress/cross.mjs --denied-pdf
```

The first probe restarts the engine offline after Drive applies the first PDF but before the engine receives its acknowledgement. The second keeps returning 403 on one PDF until the other document is safely stored. It reports the time to save the unaffected document and the number of failed requests, then restores permission at restart. Neither opens the editor to advance the queue. Both require the final editable snapshots, attachment bytes and cold reopen in a separate Chromium client.

## Installed origin and historical PDF coverage

```sh
npm run build
node native/stress/import-exact.mjs
node native/stress/import-exact.mjs --sqlite
node native/stress/cross.mjs --historical
```

The first command after the build runs the installed-origin integration test on a clean revision and emits `native.importExact` only when the exact Chromium test ran and the byte comparisons agree. It compares the normal profile, a flat copy next to empty Default stores, a pending transaction and the Default directory itself. It accepts `IHN_CHROMIUM` for an installed browser. The opt-in SQLite mode also tests the flat copy and pending transaction, and emits `stress.sqliteImportExact` separately. That diagnostic covers the read-only decoder. The native destination must independently handle embedded blob storage.

The historical probe discovers the complete checked-in 5.x set through `v5Fixtures()`. It compares the Rust engine with each archived import expectation, including page dimensions and order, templates, PDF sources, image counts, legacy cover strokes, stable IDs and pen order. It compares the native and fresh Chromium snapshots, then restarts the native engine and opens every file again with networking disabled. Both Drive bytes and editable state are checked. Set `IHN_FIXTURE=inline-images` to investigate one case. The cross-runtime and upgraded-store probes above cover generated 6.x PDFs separately. No historical 6.x binary corpus is assumed.

## Taking over a background upload

Use the same fixture and optional install-over copy as in Pending uploads after migration.

```sh
for mode in handoff-same handoff-neighbor handoff-close; do
  node native/stress/cross.mjs --"$mode" || exit 1
done
```

The mock accepts the first Home PDF but withholds the HTTP reply. Open that notebook or its neighbor, add a pen stroke and wait for local durability. Release the stale response only after the new edit. The green dot requires a newer PDF already in Drive, the unsealed count at zero, and exact snapshot agreement. The close case leaves the editor immediately after the local commit, waits for both Home uploads and restarts the engine offline before checking the local revision. In all three cases verify version-vector coverage, content-addressed PNG attachments for the image notebook, and a fresh web reader with all other downloads blocked.

## Image damage before a Home upload

Use the same synthetic `IHN_DEVICE_FIXTURE` as in Pending uploads after migration. Only the new per-run private store is changed. Each command starts over.

```sh
node native/stress/cross.mjs --corrupt-image
node native/stress/cross.mjs --missing-image
node native/stress/cross.mjs --orphan-image
```

The first probe substitutes another PNG padded to the same size without changing the address. SQLite's structural check still succeeds. The second removes the backing blob while leaving the reference. The third removes an entire asset with the normal transaction API. The verifier checks the actual uploaded attachments, not just the snapshot or HTTP status. It accepts a restored file only after comparison against the original fixture and a new web client. If the job reports an error instead, it must leave the original cloud file untouched, never claim success, and complete the other upload. The report distinguishes that refusal from successful recovery. The mismatched PNG currently reproduces a false success and deliberately exits nonzero.

## Image damage in a Chromium profile before migration

```sh
npm run build
export IHN_DEVICE_FIXTURE="$(mktemp -d)/fixture"
node native/stress/upgrade-profile.mjs "$IHN_DEVICE_FIXTURE" 30000
cargo test --manifest-path native/stress/Cargo.toml --release --locked -- --exact device::same_size_image_damage --ignored --nocapture
```

This separate import regression creates a second disposable copy of the LevelDB profile. A single changed byte in one PNG must produce exactly one unread asset key. Check that the unrelated note can upload, that the affected one cannot enter the Home queue, and that the source has not changed further. A retry from the intact profile must restore both exact documents, both images and the complete settings set. The test only damages its own temporary copy. It does not repair or modify the original fixture.

## Replacing the cloud file while a native upload is in flight

```sh
npm run build
for m in race-image race-erase race-both foreign foreign-denied; do
  node native/stress/cross.mjs --"$m" || exit 1
done
node native/stress/cross.mjs --foreign-ack
node native/stress/cross.mjs --offline-export
```

The first three cases start independent web and native editors from the same PDF. The web client erases an original stroke, pastes a PNG, or does both offline. The native client adds its own offline ink. The web editor uploads to a separate mock so neither client can learn the other edit through Notes messaging. Insert its actual resulting PDF through the Drive media API after the native metadata check but before the pending PATCH. Drive itself rejects the stale write with 412. Check that the native client merges automatically, leaves no local stroke pending at green, retains both version vectors, renders the new picture and keeps its attachment byte-exact. Compare with a cold native offline restart and an empty web client with all other media blocked.

The foreign cases instead replace the Drive revision with a non-Notes PDF. A byte-exact sibling must exist before overwriting it and end up in the same folder. One case denies the first copy. Another loses the reply after accepting it. The latter currently reproduces duplicate recovery files.

The separate offline export check keeps both clients offline after different durable edits. It exercises the regular export dialog command and requires the two local PDFs with the appropriate strokes. Allow for the product's Drive confirmation timeout when reproducing a failure.

## Drive-only visible ink

```sh
npm run build
node native/stress/cross.mjs --relay-latency
```

Open one private file on the native Rust engine and in Chromium. A local Drive mock delays every response by 150 ms. Android pointer batches use the same path as the writing probe, with HTTP completion pumped independently. Each stroke has a distinct location. The reader samples the real page canvas on animation frames, verifies an unobstructed viewport and at least 20 new blue pixels, checks the expected live count and compares document-space geometry. The first stroke includes cold discovery. After the last stroke, check convergence of both snapshot and version vector, no peers and confirmation of both saves.

Only a clean run of 48 serial strokes emits `sync.relayP95`. Values are nearest-rank seconds from pen down to committed ink in Chromium, including scheduling, input and rendering. JSON also includes timings from lift and the first stroke separately. `IHN_RELAY_SAMPLES=4` is a short diagnostic run. Neither physical screen presentation nor real Google latency is measured.

## Embedded images from another editor

```sh
npm run build
node native/stress/cross.mjs --open-picture
IHN_STRESS_DEBUG=1 node native/stress/cross.mjs --open-damage
node native/stress/cross.mjs --race-both
IHN_STRESS_DEBUG=1 node native/stress/cross.mjs --race-damage
```

A closed web producer supplies a PDF with an editable image. The damaged variants substitute another valid PNG of the same length for just the attachment. The filename, snapshot, PDF image drawn on the page and cross-reference offsets are unchanged. Chromium decodes the substitute, PDF.js verifies the original red preview. The open cases inspect live PNGs independently in a new native SQLite store and a new browser IndexedDB store. The race cases put this file on mock Drive just before a native PATCH. Refuse to certify or propagate wrong bytes. When the original asset comes back, require the independent edit and the original image to survive.

## First stroke

```sh
IHN_STRESS_DEBUG=1 node native/stress/cross.mjs --first-ink
IHN_STRESS_DEBUG=1 IHN_PEN_WAIT_MS=450 node native/stress/cross.mjs --first-ink
IHN_STRESS_DEBUG=1 IHN_PEN_LAYOUT=1 node native/stress/cross.mjs --first-ink
```

Enter edit mode with the same environment as the Drive timing probe. Once both editors report an active and drawn first page, inject one stroke and check native event delivery, the exact new bounding box count and local durability. The second command pumps extra frames before contact. The third explicitly queries geometry before pen down, which can force layout. A missed stroke fails even if the document was still opening. This probe records the host editor state and does not measure a hardware digitizer.

For repeated paired trials use `node native/stress/first-ink.mjs 12`. Each pair launches the app twice on fresh data, once without delay and once with a 450 ms delay. The order alternates. The first pointer event is dispatched before reading any layout information. A missing stroke is counted only if the expected error was observed and it was still absent after 1.5 s of additional frames. Unrelated failures abort the measurement. The process exits unsuccessfully if any stroke was dropped. These results are kept separate from Drive timing.

### Isolating the fade

```sh
npm run build
node native/stress/first-ink.mjs 12 --native
cargo test --manifest-path native/stress/Cargo.toml --release --locked -- fade:: --include-ignored --test-threads=1 --nocapture
node native/stress/fade.mjs
node native/stress/fade.mjs --candidate
```

Native-only pairs remove the browser from the start-up path. In each pair the pen touches the page immediately or after 450 ms. The two-layer tests then isolate hit testing, using styles from the actual `index.html`. A pen event in the Rust UI and an equivalent point query in Chromium identify which element receives contact at the same timestamps. The live overlay must block input. A fading overlay must not block a loaded page. `fixtures/loading-fade.css` is a test-only candidate. It is never applied to the app. The ignored Rust regression and the browser command without `--candidate` test the current production rules.

### Continuous writing through Drive

```sh
npm run build
node native/stress/cross.mjs --relay-burst
node native/stress/cross.mjs --relay-active
```

The first probe writes continuously from cold open. The second waits for the first stroke to appear on the receiver, then writes the rest continuously. Input can continue while HTTP requests and browser observations are outstanding. Each contact follows the same page-space path in both trials. The observer accepts multiple commits in one frame, verifies each stroke's distinct new pixels and checks final matching geometry. After the last lift capture the PDF present on Drive when the native editor first reports saved, then check its embedded revision, stroke count and version vector. Record the time at which both editors agree and display the result separately. These are diagnostic keys, separate from the serial latency scorer.

## Android background worker

```sh
npm run build
export IHN_DEVICE_FIXTURE="$(mktemp -d)/fixture"
node native/stress/upgrade-profile.mjs "$IHN_DEVICE_FIXTURE" 12000
node native/stress/cross.mjs --worker
node native/stress/cross.mjs --worker-control
node native/stress/cross.mjs --worker-control-stop-ack
node native/stress/cross.mjs --worker-control-denied
node native/stress/cross.mjs --worker-control-offline
```

With a matching install-over report it is also possible to set `IHN_DEVICE_COPY=/tmp/proof/online`. The test always works on a new private copy. It never uses the original store to run a worker.

The standard probe reads the flags from Android's `Headless.kt` and `Config.kt`, starts the actual Rust engine without a UI or E2E mode, and consumes the background service completion callback. The host steps the pump while waiting. It does not invoke app commands or open a document to help the job. A successful report requires an empty queue, matching Drive revisions and attached bytes, an empty repeat run after restarting the engine and a fresh web reader. This checks engine and service behavior. It excludes WorkManager scheduling, Android graphics and a real Google account.

The `--worker-control` variants keep the headless engine and remove only the HIDDEN bit. They test an isolated change without modifying the shipped host. The suffixes `-stop-ack`, `-denied` and `-offline` also work without `-control`. They respectively stop after a successful PATCH but before delivery, refuse permission on one document and simulate a network failure. An interrupted or unsuccessful scan must leave uploads pending. Clear the fault and start a fresh worker to verify eventual recovery.

For diagnosis only, `IHN_STRESS_DEBUG=1 IHN_WORKER_INSPECT=1 node native/stress/cross.mjs --worker` adds E2E introspection and shortens the wait. This is separate from the unmodified flag test. An unsuccessful completion exits nonzero and includes the worker's actual report on stdout. Timeouts without a completion fail with a diagnostic on stderr.

### Foreground edit while the Android worker is saving

Use the A5 fixture described above. All modes also accept the shipping flags by removing `-control`. A stalled worker cannot reach the first PATCH and will fail the handshake.

```sh
for m in resume resume-stop resume-neighbor resume-close; do
  node native/stress/cross.mjs --worker-control-$m || exit 1
done
```

These cases hold a successful PDF response on the worker transport and start a second native engine on the same files, database, network locks and channels. The foreground engine can edit the same document, open the adjacent one, or write offline and close immediately. The cancellation variant disposes the worker before delivery. Only the returning foreground engine uses the test API. Each client owns its HTTP response queue.

Check that the foreground edit commits locally, the PDF at the first saved state covers its vector and contains its exact pen path once, and any subsequent PDF still contains the edit. The close case requires the background worker alone to finish the upload, with a second cold scan. All modes also compare the cold offline native snapshot and an independent Chromium reopening. The worker's completion report is recorded separately since a background timeout can occur even after the visible editor saved successfully. These tests run on the host. They do not measure WorkManager scheduling.

### A Drive response arriving after loss of connectivity

```sh
npm run build
node native/stress/cross.mjs --early-list
node native/stress/cross.mjs --late-list
node native/stress/cross.mjs --late-list-repeat
```

All three commands start with actual successful listing responses from the local mock and a writable PDF. The early control returns the list before disconnect. The late case delivers those same replies after Android reports the network lost. The repeat case also supplies another loss callback after going Home. Calls made while disconnected return the same failure status as Kotlin's HTTP client. An already completed request must not be used to infer current connectivity.

Each case writes a stroke offline, uses native Back, checks the pending count, keeps the mock unreachable, reconnects and verifies the automatic PDF and version vector. The CLI prints the checkpoints even if connectivity was falsely restored and the final upload worked. A failed offline assertion returns nonzero. `--native-home` and `--native` first finish already read replies so their network boundary is deterministic.

### Account isolation in the worker

Use the A5 fixture and optional matching Android copy above. Everything runs against the repository's synthetic Drive service, including permissions and user profiles.

```sh
node native/stress/cross.mjs --worker-control-switched
node native/stress/cross.mjs --worker-control-old-hint
node native/stress/cross.mjs --worker-control-old-profile
node native/stress/cross.mjs --worker-control-coeditor-switched
node native/stress/cross.mjs --worker-control-coeditor
```

The first and fourth controls start with a complete account switch. The second keeps the previous account hint. The third and fifth keep both that hint and the cached profile. The last two cases allow the second user to edit one synthetic PDF. Changing the active account must never cause a pending revision from a different local account to be uploaded, even when both users have write access. For the shipping worker constructor omit `-control`. A stalled worker cannot prove account isolation.

The test intercepts the first document write or observes the scan. Any changed PDF is copied before restarting with the owner, then decoded and compared to the exact pending revision including image hashes. The mock records the writer. Private-file lookups under the wrong identity are also failures even when Drive rejects the request. The test stops the other session, restores the owner's session on the same local store and verifies both uploads from a fresh scan. Only artificial accounts are used. No session data is written to the evidence report.

### Account confirmation racing with Home

```sh
node native/stress/cross.mjs --home-now-coeditor
node native/stress/cross.mjs --home-late-coeditor
node native/stress/cross.mjs --home-late-coeditor-switched
node native/stress/cross.mjs --home-now-old-profile
node native/stress/cross.mjs --home-late-old-profile
```

These cases use the same isolated A5 data and accounts with the Rust foreground engine. The mode flags match an Android Activity with the debug test interface enabled. No background worker is launched. The late cases hold only the authenticated profile confirmation for up to 1.6 s or until an incorrect document write reaches the mock. The now cases use the normal response order. An ordinary list or thumbnail lookup is allowed. A request to a private document from a different account or an outgoing document write fails the test. The probe checks the actual mock revision before allowing the owner's cold session to retry.

### Two clients leaving the editor before reconnecting

```sh
npm run build
for m in pair-direct pair-idle pair-late pair-quick pair-raw; do
  node native/stress/cross.mjs --$m || exit 1
done
```

The native client and a Chromium tab write different pen strokes offline and both return to Home. Each Home must show pending work. At each first transition to zero pending documents, the PDF already in the mock must contain that writer's exact stroke and cover the locally committed version vector. A response that races the actual observation and cannot be verified is inconclusive, which also fails the command. The probe verifies the final editable and rendered PDF even if one queue stalls. The two original strokes and each independently added path must appear exactly once.

`direct` reconnects as soon as both Home screens show pending edits. `idle` leaves them disconnected for a few seconds. `late` and `quick` do the same with a successful listing response held across the network change on the native side. `raw` keeps the ordinary uncoordinated order of all in-flight callbacks. See the separate `--late-list` case for the explicit offline indicator assertion.

### Upgrade and account boundaries

Run `IHN_ACCOUNT_BROWSER=1 cargo test --manifest-path native/stress/Cargo.toml --release --locked -- accounts:: --include-ignored --test-threads=1 --nocapture` from the repository root after installing Playwright's Chromium or setting `IHN_CHROMIUM` to an existing Chromium executable. Omit `IHN_ACCOUNT_BROWSER=1` for direct in-memory source maps. The Chromium mode generates fresh Local Storage at both intercepted app origins, checks the decoder against the browser and boots the Android Rust engine on the closed profile. The two partial-import tests always use constructed profiles so they can inject the unread keys. The platform records whether an HTTP request used the expected synthetic identity, never sends it, and does not print credentials. Normal tests cover the controls. Include the ignored regressions to test for a stale session after logout, profile mixing or an interrupted import.

Check ownership when switching accounts with `--home-open-reader-switched` and `--home-open-coeditor-switched` in the same A5 fixture as `--home-now-coeditor-switched`. All three start with a fully updated profile and a legitimately shared mock Drive file. Only the first two open the PDF in the second account. A read of the private test SQLite through the normal store ABI checks the account, queue obligations and exact durable snapshot before opening, after opening and after a cold return to the first account. Results are printed before asserting, including when a job was silently dropped. Run `cargo test --manifest-path native/stress/Cargo.toml --release --locked -- owner --include-ignored --test-threads=1 --nocapture` for the separate import case where both origins already have independent edits.

For the independent web path run `npm run build` then `node native/stress/web-account.mjs reader`, `writer`, and `control`. Repeat with `--mobile` after the role to use Playwright's emulated Pixel 7. These checks use a real browser, one offline pen edit and the UI account switch via local GIS and Drive fixtures. They observe IndexedDB through read-only transactions. In the control the loop omits the second account's click on the shared file. A successful upload must reopen with the exact pending revision in an empty browser context. Phone emulation does not establish hardware performance.

### Offline export that reconnects

With the same build and Chromium setup as `node native/stress/cross.mjs --offline-export`, try `--offline-export-return`, `--offline-export-native-first`, `--offline-export-web-first` and `--offline-export-conflict`. Both sides request PDFs after independent offline pen edits. The staggered cases return one connection first. The conflict injects a single real HTTP 412 on PDF upload. The checks decode both downloads, each first green acknowledgement and the final Drive PDF. Each download must include that editor's own edit. A green indicator needs the whole visible vector. A newer remote superset is fine. A write racing the observation is inconclusive unless the earlier PDF already covers it. The final state requires both exact paths, both original items, matching editor state and no outstanding save. These local fixture checks measure recovery after reconnect. The separate offline-only regression remains relevant.

### Download verification

Run `node native/stress/cross.mjs --download-current` after building the web app. Repeat with `--download-stale`, `--download-short` and `--download-empty`. The two independent exports each receive one controlled GET response after the native PDF and its latest local edit have been confirmed. The tests compare the user-visible file with the old and new Drive bytes and inspect complete PDFs through PDF.js and the Rust decoder. An explicit error without delivering broken bytes is safe in a fault case. The regular response must succeed.

For another local checkout, set `export IHN_WEB_REFERENCE=/path/to/clean/checkout` and build that checkout with `npm --prefix "$IHN_WEB_REFERENCE" ci && npm --prefix "$IHN_WEB_REFERENCE" run build`. Run the same `node native/stress/web-account.mjs reader` etc. from this repository. No merge is required. The report names both the revision serving the app and the revision providing the test and its synthetic Drive and GIS services.
