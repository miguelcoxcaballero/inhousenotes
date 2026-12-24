//! One sort and one map for the whole crate: the generic ones of `std` cost 40 KB of code in wasm, a copy per type.

use std::cmp::Ordering;

/// `0..n` in ascending order by `cmp`; equal ones keep their order (merge sort).
pub fn order(n: usize, cmp: &mut dyn FnMut(usize, usize) -> Ordering) -> Vec<u32> {
    let mut from: Vec<u32> = (0..n as u32).collect();
    let mut to = from.clone();
    let mut width = 1;
    while width < n {
        for start in (0..n).step_by(2 * width) {
            let (mid, end) = ((start + width).min(n), (start + 2 * width).min(n));
            let (mut a, mut b) = (start, mid);
            for slot in &mut to[start..end] {
                let left = b == end || a < mid && cmp(from[a] as usize, from[b] as usize) != Ordering::Greater;
                let next = if left { &mut a } else { &mut b };
                *slot = from[*next];
                *next += 1;
            }
        }
        std::mem::swap(&mut from, &mut to);
        width *= 2;
    }
    from
}

/// Values by object number.
#[derive(Default)]
pub struct NumMap(Vec<Vec<u32>>);

const PAGE: usize = 1024;

impl NumMap {
    pub fn get(&self, num: u32) -> Option<u32> { self.0.get(num as usize / PAGE)?.get(num as usize % PAGE)?.checked_sub(1) }
    /// `value` must be below `u32::MAX`.
    pub fn set(&mut self, num: u32, value: u32) {
        let page = num as usize / PAGE;
        if self.0.len() <= page {
            self.0.resize(page + 1, Vec::new());
        }
        let page = &mut self.0[page];
        if page.is_empty() {
            page.resize(PAGE, 0);
        }
        page[num as usize % PAGE] = value + 1;
    }
    /// Marks `num`; false if it was marked before.
    pub fn insert(&mut self, num: u32) -> bool {
        let new = self.get(num).is_none();
        self.set(num, 1);
        new
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::Rng;

    #[test]
    fn sorts_like_std_and_maps_like_a_map() {
        let mut rng = Rng::new(12);
        for n in (0..70).chain([1000, 4097]) {
            let v: Vec<u32> = (0..n).map(|_| rng.below(50)).collect();
            let mut want: Vec<u32> = (0..n as u32).collect();
            want.sort_by_key(|i| v[*i as usize]);
            assert_eq!(order(n, &mut |a, b| v[a].cmp(&v[b])), want);
        }
        let (mut m, mut want) = (NumMap::default(), std::collections::BTreeMap::new());
        for _ in 0..5000 {
            let (k, v) = (rng.below(1 << 14) << rng.below(3), rng.below(9));
            m.set(k, v);
            want.insert(k, v);
            let k = rng.below(1 << 16);
            assert_eq!(m.get(k), want.get(&k).copied());
        }
        assert!(m.insert(1 << 24) && !m.insert(1 << 24));
    }
}
