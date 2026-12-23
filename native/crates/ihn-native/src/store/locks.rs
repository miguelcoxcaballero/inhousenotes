//! Web Locks between the engines of the process (family 3.9). Grants are queued as completions, never delivered inside
//! the request. Same rules as the browser: per name first come, first served, shared locks together.

use super::lock;
use crate::inbox::Inbox;
use ihn_app::store::sv::Value;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

struct Entry {
    engine: u64,
    req: u32,
    shared: bool,
    held: bool,
    inbox: Arc<Inbox>,
}

/// Requests by name, oldest first; the held ones come first.
#[derive(Default)]
pub struct Locks(Mutex<BTreeMap<String, Vec<Entry>>>);

/// Grants what can be granted at the head of a queue.
fn grant(queue: &mut [Entry]) {
    for i in 0..queue.len() {
        if queue[i].held {
            continue;
        }
        if !queue[..i].iter().all(|e| e.shared && queue[i].shared) {
            return;
        }
        queue[i].held = true;
        queue[i].inbox.io(queue[i].req, 1, Vec::new());
    }
}

impl Locks {
    pub fn request(&self, inbox: &Arc<Inbox>, req: u32, name: &str, if_available: bool, shared: bool) {
        let mut names = lock(&self.0);
        let queue = names.entry(name.into()).or_default();
        if if_available && !queue.iter().all(|e| e.shared && shared) {
            return inbox.io(req, 0, Vec::new());
        }
        queue.push(Entry { engine: inbox.engine, req, shared, held: false, inbox: inbox.clone() });
        grant(queue);
    }
    fn remove(&self, gone: impl Fn(&Entry) -> bool) {
        lock(&self.0).retain(|_, queue| {
            let n = queue.len();
            queue.retain(|e| !gone(e));
            if queue.len() < n {
                grant(queue);
            }
            !queue.is_empty()
        });
    }
    /// Gives a lock back or stops waiting for it; an unknown request is ignored.
    pub fn release(&self, engine: u64, req: u32) { self.remove(|e| e.engine == engine && e.req == req) }
    pub fn close(&self, engine: u64) { self.remove(|e| e.engine == engine) }
    /// `{held, pending}`: sorted names with the prefix.
    pub fn query(&self, prefix: &str) -> Value {
        let names = lock(&self.0);
        let pick = |held: bool| -> Value {
            let of = names.iter().filter(|(n, _)| n.starts_with(prefix));
            of.flat_map(|(n, q)| q.iter().filter(move |e| e.held == held).map(move |_| Value::from(n.as_str()))).collect::<Vec<_>>().into()
        };
        Value::obj([("held", pick(true)), ("pending", pick(false))])
    }
}
