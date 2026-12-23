//! Random access to a file that may not be in memory: a small cache of blocks over a [`Source`].

use crate::Error;

/// Where the bytes of a PDF or an image come from: memory, a browser Blob, a file.
pub trait Source {
    fn size(&self) -> u64;
    /// Fills `buf` from offset `at` (the range is always inside the file); `false` = the bytes cannot be read.
    fn read(&mut self, at: u64, buf: &mut [u8]) -> bool;
    /// The name a [`crate::Sink`] knows this file by, so that whole ranges are copied without passing through here.
    fn key(&self) -> Option<u32> { None }
}

impl Source for &[u8] {
    fn size(&self) -> u64 { self.len() as u64 }
    fn read(&mut self, at: u64, buf: &mut [u8]) -> bool {
        let at = at as usize;
        match self.get(at..at.saturating_add(buf.len())) {
            Some(d) => {
                buf.copy_from_slice(d);
                true
            }
            None => false,
        }
    }
}

const BLOCK: u64 = 64 << 10;
/// Blocks kept (1.5 MiB).
const KEEP: usize = 24;

struct Block {
    no: u64,
    used: u64,
    data: Vec<u8>,
}

pub struct Input<'s> {
    src: &'s mut dyn Source,
    size: u64,
    /// Offset of `%PDF-`: every offset in the file counts from it.
    pub base: u64,
    blocks: Vec<Block>,
    clock: u64,
    joined: Vec<u8>,
}

impl<'s> Input<'s> {
    pub fn new(src: &'s mut dyn Source) -> Input<'s> {
        let size = src.size();
        Input { src, size, base: 0, blocks: Vec::new(), clock: 0, joined: Vec::new() }
    }

    /// Size counted from `base`.
    pub fn len(&self) -> u64 { self.size - self.base }
    pub fn source(&mut self) -> &mut dyn Source { &mut *self.src }

    fn block(&mut self, no: u64) -> Result<usize, Error> {
        self.clock += 1;
        if let Some(i) = self.blocks.iter().position(|b| b.no == no) {
            self.blocks[i].used = self.clock;
            return Ok(i);
        }
        let mut b = if self.blocks.len() < KEEP {
            Block { no, used: 0, data: Vec::new() }
        } else {
            let oldest = self.blocks.iter().enumerate().min_by_key(|b| b.1.used).map_or(0, |b| b.0);
            self.blocks.swap_remove(oldest)
        };
        let at = no * BLOCK;
        b.data.resize(BLOCK.min(self.size - at) as usize, 0);
        if !self.src.read(at, &mut b.data) {
            return Err(Error::Read);
        }
        (b.no, b.used) = (no, self.clock);
        self.blocks.push(b);
        Ok(self.blocks.len() - 1)
    }

    /// Up to `n` bytes from `at` (fewer only at the end of the file).
    pub fn get(&mut self, at: u64, n: usize) -> Result<&[u8], Error> {
        if at >= self.len() {
            return Ok(&[]);
        }
        let n = (n as u64).min(self.len() - at) as usize;
        let at = at + self.base;
        let (first, last) = (at / BLOCK, (at + n as u64).saturating_sub(1).max(at) / BLOCK);
        if first == last {
            let i = self.block(first)?;
            let from = (at % BLOCK) as usize;
            return Ok(&self.blocks[i].data[from..from + n]);
        }
        self.joined.clear();
        self.joined.shrink_to(2 << 20);
        if last - first < 8 {
            for no in first..=last {
                let i = self.block(no)?;
                let start = no * BLOCK;
                let from = at.saturating_sub(start) as usize;
                let to = (at + n as u64 - start).min(BLOCK) as usize;
                self.joined.extend_from_slice(&self.blocks[i].data[from..to]);
            }
        } else {
            // Large ranges do not push everything else out of the cache.
            self.joined.resize(n, 0);
            if !self.src.read(at, &mut self.joined) {
                return Err(Error::Read);
            }
        }
        Ok(&self.joined)
    }

    /// Bytes from `at` to the end of its block (at least 1 inside the file): sequential scans without copies.
    pub fn run(&mut self, at: u64) -> Result<&[u8], Error> {
        let n = BLOCK - (at + self.base) % BLOCK;
        self.get(at, n as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Counting(Vec<u8>, usize);
    impl Source for Counting {
        fn size(&self) -> u64 { self.0.len() as u64 }
        fn read(&mut self, at: u64, buf: &mut [u8]) -> bool {
            self.1 += 1;
            (&self.0[..]).read(at, buf)
        }
    }

    #[test]
    fn ranges_match_the_file_and_blocks_are_reused() {
        let data: Vec<u8> = (0..3_000_000u32).map(|i| (i * 7 + i / 251) as u8).collect();
        let mut src = Counting(data.clone(), 0);
        let mut rng = crate::testutil::Rng::new(5);
        {
            let mut input = Input::new(&mut src);
            input.base = 11;
            for _ in 0..3000 {
                let at = rng.below(3_000_100) as u64;
                let n = [0, 1, 100, 70_000, 300_000, 900_000][rng.below(6) as usize];
                let from = (at as usize + 11).min(data.len());
                assert!(input.get(at, n).unwrap() == &data[from..(from + n).min(data.len())]);
            }
            for _ in 0..100 {
                input.get(500, 10).unwrap();
            }
        }
        let before = src.1;
        Input::new(&mut src).get(0, 10).unwrap();
        assert_eq!(src.1, before + 1);
    }
}
