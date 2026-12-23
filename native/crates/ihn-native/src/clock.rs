//! The two clocks of `Host`: `performance.now()` (monotonic, from the engine's start) and `Date.now()`.

/// `CLOCK_MONOTONIC` in ms: the clock of `SystemClock.uptimeMillis`, `System.nanoTime` and `Choreographer`.
pub fn monotonic_ms() -> f64 {
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: `t` is a valid timespec for the kernel to fill.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut t) };
    t.tv_sec as f64 * 1e3 + t.tv_nsec as f64 / 1e6
}

/// Milliseconds since the epoch.
pub fn wall_ms() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| (d.as_micros() / 1000) as f64)
}
