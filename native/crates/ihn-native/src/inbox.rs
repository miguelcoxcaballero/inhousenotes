//! What other threads tell an engine: a queue the engine drains on its own thread, and the BroadcastChannel between the
//! engines of the process.

use crate::blob::Blob;
use crate::platform::Platform;
use crate::store::{lock, Fail, Reply};
use ihn_app::abi::chan;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

pub enum Msg {
    /// A finished effect.
    Io { req: u32, status: i32, obj: Option<Blob>, data: Vec<u8> },
    /// A finished transaction.
    Store { req: u32, result: Result<Reply, Fail> },
    Message { chan: u8, obj: Option<Blob>, data: Vec<u8> },
    /// `NativeCore.message`.
    Platform { chan: u8, data: Vec<u8> },
    /// `Platform::request` was answered.
    Answer { req: u32, status: i32, data: Vec<u8> },
    Image { image: u32, size: Option<(u32, u32)> },
    /// Another engine changed this localStorage key.
    Storage(String),
    /// Runs on the engine's thread.
    Call(Box<dyn FnOnce(&mut crate::host::Core) + Send>),
    /// Only wakes the engine (a timer is due).
    Tick,
}

pub struct Inbox {
    /// The engine's number: the owner of its connections, locks and channels.
    pub engine: u64,
    platform: Arc<dyn Platform>,
    queue: Mutex<VecDeque<Msg>>,
    closed: AtomicBool,
}

impl Inbox {
    pub fn new(engine: u64, platform: Arc<dyn Platform>) -> Arc<Inbox> {
        Arc::new(Inbox { engine, platform, queue: Mutex::default(), closed: AtomicBool::new(false) })
    }
    pub fn push(&self, msg: Msg) {
        if self.closed.load(Ordering::Acquire) {
            return;
        }
        let first = {
            let mut q = lock(&self.queue);
            q.push_back(msg);
            q.len() == 1
        };
        if first {
            self.platform.wake();
        }
    }
    pub fn io(&self, req: u32, status: i32, data: Vec<u8>) { self.push(Msg::Io { req, status, obj: None, data }) }
    pub fn pop(&self) -> Option<Msg> { lock(&self.queue).pop_front() }
    pub fn is_empty(&self) -> bool { lock(&self.queue).is_empty() }
    /// Wakes the engine for what it left in the queue.
    pub fn rewake(&self) { self.platform.wake() }
    pub fn close(&self) {
        self.closed.store(true, Ordering::Release);
        lock(&self.queue).clear();
    }
}

/// The engines of a store and the BroadcastChannels they have open.
#[derive(Default)]
pub struct Channels(Mutex<Vec<(Arc<Inbox>, Vec<String>)>>);

impl Channels {
    pub fn join(&self, inbox: &Arc<Inbox>) { lock(&self.0).push((inbox.clone(), Vec::new())) }
    pub fn close(&self, engine: u64) { lock(&self.0).retain(|e| e.0.engine != engine) }
    pub fn open_channel(&self, engine: u64, name: &str) {
        for (_, names) in lock(&self.0).iter_mut().filter(|e| e.0.engine == engine) {
            if !names.iter().any(|n| n == name) {
                names.push(name.into());
            }
        }
    }
    pub fn close_channel(&self, engine: u64, name: &str) {
        lock(&self.0).iter_mut().filter(|e| e.0.engine == engine).for_each(|e| e.1.retain(|n| n != name));
    }
    /// `postMessage` to the other engines with the channel open, if this one has it open.
    pub fn send(&self, engine: u64, name: &str, data: &[u8]) {
        let all = lock(&self.0);
        if !all.iter().any(|e| e.0.engine == engine && e.1.iter().any(|n| n == name)) {
            return;
        }
        for (inbox, _) in all.iter().filter(|e| e.0.engine != engine && e.1.iter().any(|n| n == name)) {
            let mut m = vec![16];
            m.extend((name.len() as u32).to_le_bytes());
            m.extend(name.as_bytes());
            m.extend(data);
            inbox.push(Msg::Message { chan: chan::PEER, obj: None, data: m });
        }
    }
    /// The `storage` event of the other engines.
    pub fn storage(&self, engine: u64, key: &str) {
        for (inbox, _) in lock(&self.0).iter().filter(|e| e.0.engine != engine) {
            inbox.push(Msg::Storage(key.into()));
        }
    }
}
