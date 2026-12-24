//! Timers, animation-frame and idle requests (family 3.1). One deadline for all of them, one sleeping thread, no
//! polling.

use crate::inbox::{Inbox, Msg};
use crate::store::lock;
use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

struct Timer {
    due: f64,
    seq: u64,
    /// `setInterval` period.
    every: Option<f64>,
}

struct Idle {
    seq: u64,
    /// When it runs even though nothing is idle.
    limit: Option<f64>,
}

#[derive(Default)]
pub struct Timers {
    timers: HashMap<u32, Timer>,
    idles: HashMap<u32, Idle>,
    seq: u64,
    /// `requestAnimationFrame` is pending.
    pub raf: bool,
}

impl Timers {
    pub fn set(&mut self, id: u32, ms: f64, repeat: bool, now: f64) {
        self.seq += 1;
        let ms = if ms.is_finite() { ms.max(0.0) } else { 0.0 };
        self.timers.insert(id, Timer { due: now + ms, seq: self.seq, every: repeat.then_some(ms.max(1.0)) });
    }
    pub fn clear(&mut self, id: u32) { self.timers.remove(&id); }
    pub fn idle(&mut self, id: u32, timeout: f64, now: f64) {
        self.seq += 1;
        self.idles.insert(id, Idle { seq: self.seq, limit: (timeout > 0.0).then_some(now + timeout) });
    }
    pub fn idle_cancel(&mut self, id: u32) { self.idles.remove(&id); }

    /// Takes the timer that is due first at `now`. `newest`: timers set after this mark wait for the next round, so
    /// a timer that sets itself again with 0 ms cannot keep everything else out.
    pub fn pop(&mut self, now: f64, newest: u64) -> Option<u32> {
        let id = *self.timers.iter().filter(|(_, t)| t.due <= now && t.seq <= newest).min_by(|a, b| a.1.due.total_cmp(&b.1.due).then(a.1.seq.cmp(&b.1.seq)))?.0;
        self.seq += 1;
        let t = self.timers.get_mut(&id)?;
        match t.every {
            // Like the browser: late ticks are dropped, not made up for.
            Some(ms) => {
                t.due = (t.due + ms).max(now);
                t.seq = self.seq;
            }
            None => drop(self.timers.remove(&id)),
        }
        Some(id)
    }
    pub fn mark(&self) -> u64 { self.seq }
    /// Takes the oldest idle request, or only one past its limit.
    pub fn pop_idle(&mut self, now: f64, late_only: bool) -> Option<(u32, bool)> {
        let late = |i: &Idle| i.limit.is_some_and(|l| l <= now);
        let (id, timed_out) = self.idles.iter().filter(|(_, i)| !late_only || late(i)).min_by_key(|(_, i)| i.seq).map(|(id, i)| (*id, late(i)))?;
        self.idles.remove(&id);
        Some((id, timed_out))
    }
    pub fn has_idle(&self) -> bool { !self.idles.is_empty() }
    /// When the engine must wake up at the latest.
    pub fn deadline(&self) -> Option<f64> {
        self.timers.values().map(|t| t.due).chain(self.idles.values().filter_map(|i| i.limit)).min_by(f64::total_cmp)
    }
}

/// Wakes the engine at a time: a thread that sleeps until the deadline it was last given.
pub struct Alarm {
    state: Arc<(Mutex<State>, Condvar)>,
    set: Option<f64>,
}

#[derive(Default)]
struct State {
    /// `clock::monotonic_ms`.
    at: Option<f64>,
    stop: bool,
}

impl Alarm {
    pub fn start(inbox: Arc<Inbox>) -> std::io::Result<Alarm> {
        let state: Arc<(Mutex<State>, Condvar)> = Arc::default();
        let shared = state.clone();
        std::thread::Builder::new().name("ihn-alarm".into()).stack_size(128 << 10).spawn(move || {
            let (m, cv) = &*shared;
            let mut s = lock(m);
            while !s.stop {
                s = match s.at {
                    None => cv.wait(s).unwrap_or_else(|e| e.into_inner()),
                    Some(at) => {
                        let left = at - crate::clock::monotonic_ms();
                        if left <= 0.0 {
                            s.at = None;
                            drop(s);
                            inbox.push(Msg::Tick);
                            lock(m)
                        } else {
                            // Rounded up to the next 0.1 ms: never early, so one wake-up is enough.
                            cv.wait_timeout(s, Duration::from_micros((left * 1e3).ceil() as u64 + 50)).unwrap_or_else(|e| e.into_inner()).0
                        }
                    }
                };
            }
        })?;
        Ok(Alarm { state, set: None })
    }
    /// Sets the one deadline (`clock::monotonic_ms`); `None` sleeps for good.
    pub fn set(&mut self, at: Option<f64>) {
        if self.set == at {
            return;
        }
        self.set = at;
        lock(&self.state.0).at = at;
        self.state.1.notify_one();
    }
    /// The deadline was used up.
    pub fn fired(&mut self) { self.set = None; }
}

impl Drop for Alarm {
    fn drop(&mut self) {
        lock(&self.state.0).stop = true;
        self.state.1.notify_one();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timers_fire_in_order_once_and_intervals_drop_late_ticks() {
        let mut t = Timers::default();
        t.set(1, 20.0, false, 0.0);
        t.set(2, 10.0, false, 0.0);
        t.set(3, 10.0, true, 0.0);
        t.set(4, 5.0, false, 0.0);
        t.clear(4);
        assert_eq!(t.deadline(), Some(10.0));
        let m = t.mark();
        assert_eq!([t.pop(35.0, m), t.pop(35.0, m), t.pop(35.0, m), t.pop(35.0, m)], [Some(2), Some(3), Some(1), None]);
        assert_eq!(t.deadline(), Some(35.0), "the missed ticks collapse into one");
        t.set(3, 1.0, false, 40.0);
        assert_eq!(t.pop(40.5, t.mark()), None, "setting a timer again replaces it");
        t.idle(7, 0.0, 0.0);
        t.idle(8, 50.0, 0.0);
        assert_eq!((t.pop_idle(10.0, true), t.pop_idle(60.0, true), t.pop_idle(60.0, false)), (None, Some((8, true)), Some((7, false))));
    }
}
