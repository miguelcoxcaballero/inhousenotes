//! localStorage: a map in memory shared by the engines and written behind by the store's writer thread. Changes made
//! before a transaction was issued reach the disk before that transaction completes; the others follow within
//! `LS_DELAY` (browsers take seconds). A failed write is tried again with the next one.

use super::lock;
use std::collections::{BTreeSet, HashMap};
use std::sync::Mutex;

/// `setItem` throws beyond this many UTF-16 units of keys and values (Chrome's quota).
const QUOTA: usize = 5 << 20;

#[derive(Default)]
pub(super) struct State {
    pub(super) map: HashMap<String, String>,
    dirty: BTreeSet<String>,
    /// Changes whose write failed.
    late: BTreeSet<String>,
    pub(super) size: usize,
    /// More settings of the previous app may come: also what is deleted without being there has to be known.
    pub(super) pending: bool,
}
impl State {
    /// The value in memory goes to the disk with the next write.
    pub(super) fn touch(&mut self, key: &str) { self.dirty.insert(key.into()); }
    /// Changed, and the change is not on the disk yet.
    pub(super) fn changed(&self, key: &str) -> bool { self.dirty.contains(key) || self.late.contains(key) }
}

pub struct Ls(pub(super) Mutex<State>);

pub(super) fn units(s: &str) -> usize { s.encode_utf16().count() }

impl Ls {
    pub fn new(rows: Vec<(String, String)>, pending: bool) -> Ls {
        let map: HashMap<String, String> = rows.into_iter().collect();
        let size = map.iter().map(|(k, v)| units(k) + units(v)).sum();
        Ls(Mutex::new(State { map, size, pending, ..Default::default() }))
    }
    pub fn get(&self, key: &str) -> Option<String> { lock(&self.0).map.get(key).cloned() }
    /// Whether the value changed; `None` when the quota is exceeded (nothing changes).
    pub fn set(&self, key: &str, value: &str) -> Option<bool> {
        let mut s = lock(&self.0);
        let old = s.map.get(key);
        if old.is_some_and(|o| o == value) {
            return Some(false);
        }
        let before = old.map_or(0, |o| units(o) + units(key));
        let size = s.size - before + units(key) + units(value);
        if size > QUOTA && size > s.size {
            return None;
        }
        s.size = size;
        s.map.insert(key.into(), value.into());
        s.dirty.insert(key.into());
        Some(true)
    }
    /// Whether the key existed.
    pub fn remove(&self, key: &str) -> bool {
        let mut s = lock(&self.0);
        let Some(old) = s.map.remove(key) else {
            if s.pending {
                s.dirty.insert(key.into());
            }
            return false;
        };
        s.size -= units(&old) + units(key);
        s.dirty.insert(key.into());
        true
    }
    pub(super) fn dirty(&self) -> bool { !lock(&self.0).dirty.is_empty() }
    /// The changes since the last call.
    pub(super) fn take(&self) -> Vec<(String, Option<String>)> {
        let mut s = lock(&self.0);
        let mut keys = std::mem::take(&mut s.dirty);
        keys.append(&mut s.late);
        keys.into_iter().map(|k| (s.map.get(&k).cloned(), k)).map(|(v, k)| (k, v)).collect()
    }
    /// The changes did not reach the disk: they go with the next write. They do not wake the writer by themselves, so
    /// a full disk is not hammered.
    pub(super) fn failed(&self, changes: Vec<(String, Option<String>)>) {
        lock(&self.0).late.extend(changes.into_iter().map(|c| c.0));
    }
}
