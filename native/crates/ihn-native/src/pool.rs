//! A few threads for work that must not block the engine: hashing, inflating, reading files, parsing PDFs.

use crate::store::lock;
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex};

type Task = Box<dyn FnOnce() + Send>;

#[derive(Default)]
struct State {
    tasks: VecDeque<Task>,
    /// Threads waiting for a task.
    idle: usize,
    threads: usize,
    stop: bool,
}

/// Threads start on demand, up to the limit, and stay.
pub struct Pool {
    shared: Arc<(Mutex<State>, Condvar)>,
    limit: usize,
}

impl Pool {
    pub fn new(limit: usize) -> Pool { Pool { shared: Arc::default(), limit } }
    pub fn run(&self, task: impl FnOnce() + Send + 'static) {
        let mut s = lock(&self.shared.0);
        s.tasks.push_back(Box::new(task));
        if s.idle >= s.tasks.len() || s.threads >= self.limit {
            self.shared.1.notify_one();
            return;
        }
        s.threads += 1;
        drop(s);
        let shared = self.shared.clone();
        let started = std::thread::Builder::new().name("ihn-work".into()).stack_size(4 << 20).spawn(move || work(&shared));
        if started.is_err() {
            lock(&self.shared.0).threads -= 1;
        }
    }
}

fn work(shared: &(Mutex<State>, Condvar)) {
    let mut s = lock(&shared.0);
    loop {
        if let Some(task) = s.tasks.pop_front() {
            drop(s);
            // A task answers its request itself; if it panics, its guard answers (`host::Later`).
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(task));
            s = lock(&shared.0);
            continue;
        }
        if s.stop {
            s.threads -= 1;
            return;
        }
        s.idle += 1;
        s = shared.1.wait(s).unwrap_or_else(|e| e.into_inner());
        s.idle -= 1;
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        let mut s = lock(&self.shared.0);
        s.stop = true;
        s.tasks.clear();
        self.shared.1.notify_all();
    }
}
