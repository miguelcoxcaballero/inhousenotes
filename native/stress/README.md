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
