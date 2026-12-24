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
- `scroll` opens a 300-page document with 100,000 strokes. Each target vsync delivers a wheel event to the native viewport, pumps messages, runs a Rust UI frame and collects display commands. The test checks page activation, distance traversed, display output, final page drawing and snapshot stability. The 120 Hz pacing target is an input to the test. Frame times stop before Android playback and composition. Neither host result is an on-device score.

`native/stress/evidence/` holds individual reports in the scorer's JSON format. Only the lead combines eligible measurements into the official evidence file.

## Continuous writing

```sh
cargo run --manifest-path native/stress/Cargo.toml --release --locked -- write 120
```

The same offline native editor gets stylus down, move with one historical sample, and up through the pointer ABI. Each stroke must issue a live-ink draw command before lift. The display reader validates the framing, follows surface bindings, counts draws on the live canvas and returns an explicit unavailable status to image encoders. It supplies no synthetic pixels. The scroll probe reports missing drawings and previews at sampled viewport centers, the number of canvas requests in motion and the time until the last full page renders after stopping. Rendering and encoding on Android require separate verification.

Immediately after lift the probe puts a FIFO callback behind the editor's own native write. The timestamp at that barrier is an upper bound on the time to commit. A read of the document sequence inside the callback must include the exact stroke. This uses the native adapter's FULL synchronous setting for journal writes. Reopening the store and replaying the journal must yield the complete snapshot seen in the session.

On a clean release build the full commands emit the scorer keys `native.leakPct`, `native.stressWorst` and `native.commitP95`. All three are Linux native host measurements with their boundaries recorded. The PSS result includes allocator memory. On glibc 2.33 or later the test also records allocator snapshots without trimming. Display-list timing and coverage are distinct. A rapid frame whose page has no drawing is still a visual defect.
