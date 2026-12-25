//! A fast hasher for small keys (atoms, node ids, short names). The keys are the app's own, never an attacker's.
use std::hash::{BuildHasherDefault, Hasher};

#[derive(Default, Clone, Copy)]
pub struct Fx(u64);
const K: u64 = 0x517c_c1b7_2722_0a95;
impl Fx { fn add(&mut self, v: u64) { self.0 = (self.0.rotate_left(5) ^ v).wrapping_mul(K) } }
impl Hasher for Fx {
    fn write(&mut self, b: &[u8]) {
        let mut c = b.chunks_exact(8);
        for w in &mut c { self.add(u64::from_le_bytes(w.try_into().unwrap())) }
        let r = c.remainder();
        if !r.is_empty() { let mut w = [0; 8]; w[..r.len()].copy_from_slice(r); self.add(u64::from_le_bytes(w)) }
    }
    fn write_u8(&mut self, v: u8) { self.add(v as u64) }
    fn write_u16(&mut self, v: u16) { self.add(v as u64) }
    fn write_u32(&mut self, v: u32) { self.add(v as u64) }
    fn write_u64(&mut self, v: u64) { self.add(v) }
    fn write_usize(&mut self, v: usize) { self.add(v as u64) }
    // The table takes its index from the low bits, which a multiplication mixes least.
    fn finish(&self) -> u64 { self.0 ^ (self.0 >> 32) }
}
pub type Map<K, V> = std::collections::HashMap<K, V, BuildHasherDefault<Fx>>;
pub type Set<K> = std::collections::HashSet<K, BuildHasherDefault<Fx>>;

/// For addresses: an icon in a `data:` URL is hundreds of bytes long and is looked up on every paint. Sixteen words of
/// it, spread evenly, tell them apart well enough; the comparison in the table is still the whole text.
#[derive(Default, Clone, Copy)]
pub struct Long(Fx);
impl Hasher for Long {
    fn write(&mut self, b: &[u8]) {
        if b.len() <= 128 { return self.0.write(b) }
        self.0.add(b.len() as u64);
        for i in 0..16 { let at = (b.len() - 8) * i / 15; self.0.add(u64::from_le_bytes(b[at..at + 8].try_into().unwrap())) }
    }
    fn write_u8(&mut self, v: u8) { self.0.write_u8(v) }
    fn finish(&self) -> u64 { self.0.finish() }
}
pub type Urls<K, V> = std::collections::HashMap<K, V, BuildHasherDefault<Long>>;
