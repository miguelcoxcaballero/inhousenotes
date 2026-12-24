//! DEFLATE (RFC 1951) and zlib (RFC 1950), both directions, streaming. Input and output go through callbacks, so a
//! 40 MB image never needs a 40 MB buffer: the decoder keeps 96 KiB, the encoder about 400 KiB.

use crate::util::order;

/// Why a stream stopped early. What was decoded until then has already been handed out.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum FlateError {
    /// Not a zlib stream, or damaged data.
    Corrupt,
    /// The input ended before the stream did.
    Truncated,
    /// The consumer refused more output (a size limit).
    Stopped,
    /// Everything was decoded but the Adler-32 does not match.
    Checksum,
}

pub fn adler32(state: u32, data: &[u8]) -> u32 {
    let (mut a, mut b) = (state & 0xffff, state >> 16);
    for chunk in data.chunks(5552) {
        for &x in chunk {
            a += x as u32;
            b += a;
        }
        a %= 65521;
        b %= 65521;
    }
    b << 16 | a
}

/// CRC-32 of PNG chunks; start with 0 and feed the parts in order.
pub fn crc32(state: u32, data: &[u8]) -> u32 {
    let mut table = [0u32; 256];
    for (i, t) in table.iter_mut().enumerate() {
        *t = (0..8).fold(i as u32, |c, _| if c & 1 != 0 { 0xedb8_8320 ^ (c >> 1) } else { c >> 1 });
    }
    !data.iter().fold(!state, |c, &b| table[((c ^ b as u32) & 255) as usize] ^ (c >> 8))
}

// ---- inflate --------------------------------------------------------------------------------------------------------

const FAST: u32 = 10;

struct Huff {
    /// `len << 9 | symbol` for every `FAST`-bit prefix (0 = longer code).
    fast: [u16; 1 << FAST],
    count: [u16; 16],
    symbol: [u16; 288],
}

impl Huff {
    fn new(lengths: &[u8]) -> Option<Huff> {
        let mut h = Huff { fast: [0; 1 << FAST], count: [0; 16], symbol: [0; 288] };
        for &l in lengths {
            h.count[l as usize & 15] += 1;
        }
        h.count[0] = 0;
        // Over-subscribed sets are invalid; incomplete ones are allowed (a single distance code).
        let mut left = 1i32;
        for &c in &h.count[1..] {
            left = (left << 1) - c as i32;
            if left < 0 {
                return None;
            }
        }
        let (mut offs, mut next, mut code) = ([0u16; 16], [0u32; 16], 0u32);
        for l in 1..16 {
            offs[l] = offs[l - 1] + h.count[l - 1];
            code = (code + h.count[l - 1] as u32) << 1;
            next[l] = code;
        }
        for (sym, &l) in lengths.iter().enumerate().filter(|e| *e.1 != 0) {
            let l = l as usize & 15;
            h.symbol[offs[l] as usize] = sym as u16;
            offs[l] += 1;
            let c = next[l];
            next[l] += 1;
            if l as u32 <= FAST {
                let mut i = (c.reverse_bits() >> (32 - l)) as usize;
                while i < 1 << FAST {
                    h.fast[i] = (l as u16) << 9 | sym as u16;
                    i += 1 << l;
                }
            }
        }
        Some(h)
    }
}

/// Fills the (empty) buffer with the next input bytes; leaves it empty at the end.
pub type Refill<'a> = dyn FnMut(&mut Vec<u8>) + 'a;
/// Takes decoded bytes; `false` stops the decoder.
pub type Emit<'a> = dyn FnMut(&[u8]) -> bool + 'a;

struct Bits<'a, 'b> {
    refill: &'a mut Refill<'b>,
    d: Vec<u8>,
    pos: usize,
    buf: u64,
    cnt: u32,
    /// Zero bits appended after the end of the input (using one of them is an error).
    pad: u32,
}

impl Bits<'_, '_> {
    fn fill(&mut self) {
        while self.cnt <= 56 {
            if self.pos == self.d.len() && self.pad == 0 {
                self.d.clear();
                self.pos = 0;
                (self.refill)(&mut self.d);
            }
            let b = match self.d.get(self.pos) {
                Some(&b) => {
                    self.pos += 1;
                    b
                }
                None => {
                    self.pad += 8;
                    0
                }
            };
            self.buf |= (b as u64) << self.cnt;
            self.cnt += 8;
        }
    }
    fn drop(&mut self, n: u32) -> Result<(), FlateError> {
        self.buf >>= n;
        self.cnt -= n;
        if self.cnt < self.pad {
            Err(FlateError::Truncated)
        } else {
            Ok(())
        }
    }
    fn bits(&mut self, n: u32) -> Result<u32, FlateError> {
        if self.cnt < n {
            self.fill();
        }
        let v = (self.buf & ((1u64 << n) - 1)) as u32;
        self.drop(n)?;
        Ok(v)
    }
    fn sym(&mut self, h: &Huff) -> Result<u32, FlateError> {
        if self.cnt < 15 {
            self.fill();
        }
        let e = h.fast[(self.buf & ((1 << FAST) - 1)) as usize];
        if e != 0 {
            self.drop((e >> 9) as u32)?;
            return Ok((e & 0x1ff) as u32);
        }
        let (mut code, mut first, mut index) = (0i32, 0i32, 0i32);
        for len in 1..16 {
            code |= ((self.buf >> (len - 1)) & 1) as i32;
            let count = h.count[len] as i32;
            if code - count < first {
                self.drop(len as u32)?;
                return h.symbol.get((index + code - first) as usize).map(|s| *s as u32).ok_or(FlateError::Corrupt);
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        Err(if self.pad > 0 { FlateError::Truncated } else { FlateError::Corrupt })
    }
}

/// The last 32 KiB of the output plus what the consumer has not seen yet.
struct Window<'a, 'b> {
    emit: &'a mut Emit<'b>,
    buf: Vec<u8>,
    sent: usize,
    adler: u32,
}

const WINDOW: usize = 32 << 10;
const WINDOW_BUF: usize = 96 << 10;

impl Window<'_, '_> {
    fn flush(&mut self) -> Result<(), FlateError> {
        let new = &self.buf[self.sent..];
        self.adler = adler32(self.adler, new);
        let more = new.is_empty() || (self.emit)(new);
        if self.buf.len() > WINDOW {
            let from = self.buf.len() - WINDOW;
            self.buf.copy_within(from.., 0);
            self.buf.truncate(WINDOW);
        }
        self.sent = self.buf.len();
        if more {
            Ok(())
        } else {
            Err(FlateError::Stopped)
        }
    }
    fn room(&mut self, n: usize) -> Result<(), FlateError> {
        if self.buf.len() + n > WINDOW_BUF {
            self.flush()
        } else {
            Ok(())
        }
    }
}

const LEN_BASE: [u16; 29] = [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
const LEN_EXTRA: [u8; 29] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
const DIST_BASE: [u16; 30] = [1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577];
const DIST_EXTRA: [u8; 30] = [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13];
const ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];

fn fixed_lengths() -> [u8; 288] {
    let mut l = [8u8; 288];
    l[144..256].fill(9);
    l[256..280].fill(7);
    l
}

fn block(b: &mut Bits, w: &mut Window, lit: &Huff, dist: &Huff) -> Result<(), FlateError> {
    loop {
        let s = b.sym(lit)?;
        if s < 256 {
            w.room(1)?;
            w.buf.push(s as u8);
        } else if s == 256 {
            return Ok(());
        } else {
            let s = s as usize - 257;
            let (Some(&base), Some(&extra)) = (LEN_BASE.get(s), LEN_EXTRA.get(s)) else { return Err(FlateError::Corrupt) };
            let len = base as usize + b.bits(extra as u32)? as usize;
            let d = b.sym(dist)? as usize;
            let (Some(&base), Some(&extra)) = (DIST_BASE.get(d), DIST_EXTRA.get(d)) else { return Err(FlateError::Corrupt) };
            let d = base as usize + b.bits(extra as u32)? as usize;
            w.room(len)?;
            let n = w.buf.len();
            if d > n {
                return Err(FlateError::Corrupt);
            }
            if d >= len {
                w.buf.extend_from_within(n - d..n - d + len);
            } else {
                for i in n - d..n - d + len {
                    let x = w.buf[i];
                    w.buf.push(x);
                }
            }
        }
    }
}

fn blocks(b: &mut Bits, w: &mut Window) -> Result<(), FlateError> {
    loop {
        let last = b.bits(1)?;
        match b.bits(2)? {
            0 => {
                b.drop(b.cnt % 8)?;
                let len = b.bits(16)?;
                if b.bits(16)? != len ^ 0xffff {
                    return Err(FlateError::Corrupt);
                }
                for _ in 0..len {
                    w.room(1)?;
                    let x = b.bits(8)? as u8;
                    w.buf.push(x);
                }
            }
            1 => {
                let (Some(lit), Some(dist)) = (Huff::new(&fixed_lengths()), Huff::new(&[5; 30])) else { return Err(FlateError::Corrupt) };
                block(b, w, &lit, &dist)?;
            }
            2 => {
                let (nlen, ndist, ncode) = (b.bits(5)? as usize + 257, b.bits(5)? as usize + 1, b.bits(4)? as usize + 4);
                if nlen > 286 || ndist > 30 {
                    return Err(FlateError::Corrupt);
                }
                let mut lengths = [0u8; 320];
                for &o in &ORDER[..ncode] {
                    lengths[o] = b.bits(3)? as u8;
                }
                let code = Huff::new(&lengths[..19]).ok_or(FlateError::Corrupt)?;
                lengths = [0; 320];
                let mut i = 0;
                while i < nlen + ndist {
                    let (value, repeat) = match b.sym(&code)? {
                        s @ 0..=15 => (s as u8, 1),
                        16 if i > 0 => (lengths[i - 1], 3 + b.bits(2)? as usize),
                        17 => (0, 3 + b.bits(3)? as usize),
                        18 => (0, 11 + b.bits(7)? as usize),
                        _ => return Err(FlateError::Corrupt),
                    };
                    if i + repeat > nlen + ndist {
                        return Err(FlateError::Corrupt);
                    }
                    lengths[i..i + repeat].fill(value);
                    i += repeat;
                }
                let lit = Huff::new(&lengths[..nlen]).ok_or(FlateError::Corrupt)?;
                let dist = Huff::new(&lengths[nlen..nlen + ndist]).ok_or(FlateError::Corrupt)?;
                block(b, w, &lit, &dist)?;
            }
            _ => return Err(FlateError::Corrupt),
        }
        if last == 1 {
            return Ok(());
        }
    }
}

/// Decodes a zlib stream. Everything decodable is handed to `emit` even when an error follows, so callers that
/// tolerate damaged files can use the prefix.
pub fn inflate_to(refill: &mut Refill, emit: &mut Emit) -> Result<(), FlateError> {
    let mut b = Bits { refill, d: Vec::new(), pos: 0, buf: 0, cnt: 0, pad: 0 };
    let mut w = Window { emit, buf: Vec::with_capacity(WINDOW_BUF), sent: 0, adler: 1 };
    let head = b.bits(16)?;
    let (cmf, flg) = (head & 255, head >> 8);
    if cmf & 15 != 8 || (cmf << 8 | flg) % 31 != 0 || flg & 32 != 0 {
        return Err(FlateError::Corrupt);
    }
    let r = blocks(&mut b, &mut w);
    if r != Err(FlateError::Stopped) {
        w.flush()?;
    }
    r?;
    let sum = b.drop(b.cnt % 8).and_then(|_| Ok((b.bits(16)?.swap_bytes(), b.bits(16)?.swap_bytes() >> 16)));
    match sum {
        Ok((hi, lo)) if hi | lo == w.adler => Ok(()),
        _ => Err(FlateError::Checksum),
    }
}

/// `inflate_to` over bytes in memory, at most `limit` bytes of output (`Stopped` beyond it).
pub fn inflate(data: &[u8], limit: usize) -> (Vec<u8>, Result<(), FlateError>) {
    let (mut out, mut rest) = (Vec::new(), data);
    let r = inflate_to(
        &mut |buf| {
            let n = rest.len().min(32 << 10);
            buf.extend_from_slice(&rest[..n]);
            rest = &rest[n..];
        },
        &mut |part| {
            let n = part.len().min(limit - out.len());
            out.extend_from_slice(&part[..n]);
            n == part.len()
        },
    );
    (out, r)
}

// ---- deflate --------------------------------------------------------------------------------------------------------

/// How hard the encoder looks for matches.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Level {
    /// Entropy coding only: base64 text and other data without repetitions.
    Huffman,
    /// Short chains, no lazy matching: about zlib level 3.
    Fast,
    /// zlib level 6.
    Best,
}

const MAX_MATCH: usize = 258;
const HASH: usize = 1 << 15;
const TOKENS: usize = 16 << 10;
/// The encoder works on a buffer of history + new data and slides it when this much is processed.
const SPAN: usize = 128 << 10;

/// A streaming zlib encoder: [`Deflater::write`] any number of times, then [`Deflater::finish`]. Finished bytes can
/// be drained between writes with [`Deflater::take`].
pub struct Deflater {
    level: Level,
    buf: Vec<u8>,
    /// Next byte of `buf` to encode.
    at: usize,
    /// Position in the whole input of `buf[0]`.
    base: usize,
    head: Vec<u32>,
    prev: Vec<u32>,
    /// `dist << 16 | len` or a literal (`dist == 0`).
    tokens: Vec<u32>,
    /// Input position (in `buf`) where the block of `tokens` starts.
    block: usize,
    out: Vec<u8>,
    bits: u64,
    cnt: u32,
    adler: u32,
}

impl Deflater {
    pub fn new(level: Level) -> Deflater {
        let table = |n| if level == Level::Huffman { Vec::new() } else { vec![0; n] };
        Deflater {
            level,
            buf: Vec::with_capacity(SPAN + WINDOW),
            at: 0,
            base: 0,
            head: table(HASH),
            prev: table(WINDOW),
            tokens: Vec::with_capacity(TOKENS),
            block: 0,
            out: vec![0x78, if level == Level::Best { 0x9c } else { 0x5e }],
            bits: 0,
            cnt: 0,
            adler: 1,
        }
    }

    pub fn write(&mut self, mut data: &[u8]) {
        self.adler = adler32(self.adler, data);
        while !data.is_empty() {
            let n = data.len().min(SPAN + WINDOW - self.buf.len());
            self.buf.extend_from_slice(&data[..n]);
            data = &data[n..];
            if self.buf.len() == SPAN + WINDOW {
                self.run(self.buf.len() - MAX_MATCH - 3);
                self.flush_block(false);
                let from = self.at - WINDOW;
                self.buf.drain(..from);
                self.at -= from;
                self.block -= from;
                self.base += from;
            }
        }
    }

    /// The compressed bytes finished so far.
    pub fn take(&mut self) -> Vec<u8> { std::mem::take(&mut self.out) }

    pub fn finish(mut self) -> Vec<u8> {
        self.run(self.buf.len());
        self.flush_block(true);
        self.put(0, (8 - self.cnt % 8) % 8);
        self.drain_bits();
        self.out.extend_from_slice(&self.adler.to_be_bytes());
        self.out
    }

    fn put(&mut self, v: u32, n: u32) {
        self.bits |= (v as u64) << self.cnt;
        self.cnt += n;
        if self.cnt >= 32 {
            self.drain_bits();
        }
    }
    fn drain_bits(&mut self) {
        while self.cnt >= 8 {
            self.out.push(self.bits as u8);
            self.bits >>= 8;
            self.cnt -= 8;
        }
    }

    fn token(&mut self, t: u32) {
        self.tokens.push(t);
    }

    fn insert(&mut self, i: usize) -> usize {
        let Some(&[a, b, c]) = self.buf.get(i..i + 3).and_then(|s| <&[u8; 3]>::try_from(s).ok()) else { return 0 };
        let h = (((a as u32) << 16 | (b as u32) << 8 | c as u32).wrapping_mul(0x9e37_79b1) >> 17) as usize;
        let old = self.head[h];
        // Positions are stored + 1; 0 = none.
        let abs = self.base + i;
        self.prev[abs % WINDOW] = old;
        self.head[h] = abs as u32 + 1;
        old as usize
    }

    /// The longest match for `buf[i..]` starting from chain entry `cand`, longer than `best`.
    fn longest(&self, i: usize, mut cand: usize, mut best: usize) -> (usize, usize) {
        let (mut chain, nice) = if self.level == Level::Best { (128, 128) } else { (12, 32) };
        let (abs, max) = (self.base + i, (self.buf.len() - i).min(MAX_MATCH));
        let mut dist = 0;
        if best >= 32 {
            chain /= 4;
        }
        let cur = &self.buf[i..i + max];
        while cand > 0 && chain > 0 && best < max {
            let p = cand - 1;
            // Entries older than the window (or before the buffer) end the chain.
            if p >= abs || abs - p > WINDOW || p < self.base {
                break;
            }
            let other = &self.buf[p - self.base..];
            if other[best] == cur[best] && other[0] == cur[0] {
                let len = cur.iter().zip(other).take_while(|(a, b)| a == b).count();
                if len > best {
                    (best, dist) = (len, abs - p);
                    if len >= nice {
                        break;
                    }
                }
            }
            cand = self.prev[p % WINDOW] as usize;
            chain -= 1;
        }
        (best, dist)
    }

    /// Encodes up to `buf[end]` into tokens, flushing full blocks.
    fn run(&mut self, end: usize) {
        while self.at < end {
            if self.tokens.len() >= TOKENS - 2 {
                self.flush_block(false);
            }
            let i = self.at;
            if self.level == Level::Huffman {
                let n = (end - i).min(TOKENS - self.tokens.len());
                for k in i..i + n {
                    self.token(self.buf[k] as u32);
                }
                self.at += n;
                continue;
            }
            let cand = self.insert(i);
            let (mut len, mut dist) = self.longest(i, cand, 2);
            // A three-byte match far away costs more than three literals.
            if len == 3 && dist > 4096 {
                len = 2;
            }
            if len < 3 {
                self.token(self.buf[i] as u32);
                self.at += 1;
                continue;
            }
            // Lazy matching: a longer match one byte later wins.
            let mut start = i;
            while self.level == Level::Best && len < 32 && start + 1 < end {
                let cand = self.insert(start + 1);
                let (l2, d2) = self.longest(start + 1, cand, len);
                if l2 <= len {
                    // `start + 1` is in the table already.
                    break;
                }
                self.token(self.buf[start] as u32);
                start += 1;
                (len, dist) = (l2, d2);
            }
            self.token((dist as u32) << 16 | len as u32);
            let done = if self.level == Level::Best && start + 1 < end { start + 2 } else { start + 1 };
            for k in done..start + len {
                self.insert(k);
            }
            self.at = start + len;
        }
    }

    fn flush_block(&mut self, last: bool) {
        if self.tokens.is_empty() && !last {
            return;
        }
        let tokens = std::mem::take(&mut self.tokens);
        let (mut lf, mut df) = ([0u32; 286], [0u32; 30]);
        lf[256] = 1;
        for &t in &tokens {
            if t >> 16 == 0 {
                lf[t as usize & 255] += 1;
            } else {
                lf[257 + len_code(t as usize & 0xffff)] += 1;
                df[dist_code(t as usize >> 16)] += 1;
            }
        }
        let (ll, dl) = (code_lengths(&lf, 15), code_lengths(&df, 15));
        let (nl, nd) = (used(&ll, 257), used(&dl, 1));
        // The code lengths of both sets, run-length coded.
        let mut lens: Vec<u8> = ll[..nl].to_vec();
        lens.extend_from_slice(&dl[..nd]);
        let (mut rle, mut cf) = (Vec::new(), [0u32; 19]);
        let mut i = 0;
        while i < lens.len() {
            let v = lens[i];
            let run = lens[i..].iter().take_while(|x| **x == v).count();
            let (sym, extra, bits, n) = match (v, run) {
                (0, 11..) => (18, run.min(138) - 11, 7, run.min(138)),
                (0, 3..) => (17, run - 3, 3, run),
                (_, 4..) => {
                    // The value itself, then a repeat of it.
                    rle.push((v as u32, 0, 0));
                    cf[v as usize] += 1;
                    i += 1;
                    let n = (run - 1).min(6);
                    (16, n - 3, 2, n)
                }
                _ => (v as u32, 0, 0, 1),
            };
            rle.push((sym, extra as u32, bits));
            cf[sym as usize] += 1;
            i += n;
        }
        let cl = code_lengths(&cf, 7);
        let nc = ORDER.iter().rposition(|&o| cl[o] != 0).map_or(4, |p| (p + 1).max(4));
        let cost = |ll: &[u8], dl: &[u8]| -> u64 {
            let lit = lf.iter().zip(ll).map(|(f, l)| *f as u64 * *l as u64).sum::<u64>();
            let len = LEN_EXTRA.iter().enumerate().map(|(i, e)| lf[257 + i] as u64 * *e as u64).sum::<u64>();
            let dist = df.iter().enumerate().map(|(i, f)| *f as u64 * (dl[i] as u64 + DIST_EXTRA[i] as u64)).sum::<u64>();
            lit + len + dist
        };
        let dynamic = cost(&ll, &dl) + 14 + nc as u64 * 3 + rle.iter().map(|r| cl[r.0 as usize] as u64 + r.2 as u64).sum::<u64>();
        let fl = fixed_lengths();
        let fixed = cost(&fl, &[5; 30]);
        let size = self.at - self.block;
        let stored = (size as u64 + 5 * (size as u64 / 65535 + 1)) * 8;
        if stored <= dynamic.min(fixed) {
            self.store(last);
        } else {
            let dynamic = dynamic < fixed;
            self.put(last as u32 | if dynamic { 4 } else { 2 }, 3);
            if dynamic {
                self.put((nl - 257) as u32 | ((nd - 1) as u32) << 5 | ((nc - 4) as u32) << 10, 14);
                for &o in &ORDER[..nc] {
                    self.put(cl[o] as u32, 3);
                }
                let cc = codes(&cl);
                for (sym, extra, bits) in rle {
                    self.put(cc[sym as usize] as u32, cl[sym as usize] as u32);
                    self.put(extra, bits);
                }
                self.symbols(&tokens, &ll, &dl);
            } else {
                self.symbols(&tokens, &fl, &[5; 30]);
            }
        }
        self.block = self.at;
        self.tokens = tokens;
        self.tokens.clear();
    }

    fn symbols(&mut self, tokens: &[u32], ll: &[u8], dl: &[u8]) {
        let (lc, dc) = (codes(ll), codes(dl));
        for &t in tokens {
            if t >> 16 == 0 {
                let s = t as usize & 255;
                self.put(lc[s] as u32, ll[s] as u32);
                continue;
            }
            let (len, dist) = (t as usize & 0xffff, t as usize >> 16);
            let (l, d) = (len_code(len), dist_code(dist));
            self.put(lc[257 + l] as u32, ll[257 + l] as u32);
            self.put((len - LEN_BASE[l] as usize) as u32, LEN_EXTRA[l] as u32);
            self.put(dc[d] as u32, dl[d] as u32);
            self.put((dist - DIST_BASE[d] as usize) as u32, DIST_EXTRA[d] as u32);
        }
        self.put(lc[256] as u32, ll[256] as u32);
    }

    fn store(&mut self, last: bool) {
        let (mut from, end) = (self.block, self.at);
        loop {
            let n = (end - from).min(65535);
            let done = from + n == end;
            self.put((last && done) as u32, 3);
            self.put(0, (8 - self.cnt % 8) % 8);
            self.drain_bits();
            self.out.extend_from_slice(&(n as u16).to_le_bytes());
            self.out.extend_from_slice(&(!(n as u16)).to_le_bytes());
            self.out.extend_from_slice(&self.buf[from..from + n]);
            from += n;
            if done {
                return;
            }
        }
    }
}

fn len_code(len: usize) -> usize { LEN_BASE.partition_point(|b| *b as usize <= len) - 1 }
fn dist_code(dist: usize) -> usize { DIST_BASE.partition_point(|b| *b as usize <= dist) - 1 }
fn used(lengths: &[u8], min: usize) -> usize { lengths.iter().rposition(|l| *l != 0).map_or(min, |p| (p + 1).max(min)) }

/// Canonical codes of `lengths`, bit-reversed for output.
fn codes(lengths: &[u8]) -> Vec<u16> {
    let mut count = [0u32; 16];
    lengths.iter().for_each(|l| count[*l as usize & 15] += 1);
    count[0] = 0;
    let (mut next, mut code) = ([0u32; 16], 0);
    for l in 1..16 {
        code = (code + count[l - 1]) << 1;
        next[l] = code;
    }
    lengths
        .iter()
        .map(|&l| {
            if l == 0 {
                return 0;
            }
            let c = next[l as usize & 15];
            next[l as usize & 15] += 1;
            (c.reverse_bits() >> (32 - l as u32)) as u16
        })
        .collect()
}

/// Huffman code lengths of at most `max` bits (0 = unused symbol). At least one symbol gets a code.
fn code_lengths(freq: &[u32], max: usize) -> Vec<u8> {
    let mut out = vec![0u8; freq.len()];
    let mut syms: Vec<(u32, usize)> = freq.iter().enumerate().filter(|f| *f.1 > 0).map(|(i, f)| (*f, i)).collect();
    if syms.len() < 2 {
        out[syms.first().map_or(0, |s| s.1)] = 1;
        return out;
    }
    syms = order(syms.len(), &mut |a, b| syms[a].0.cmp(&syms[b].0)).iter().map(|i| syms[*i as usize]).collect();
    // Two queues: leaves in order of frequency, then inner nodes, which are made in that order too.
    let n = syms.len();
    let mut weight: Vec<u64> = syms.iter().map(|s| s.0 as u64).collect();
    let mut parent = vec![0usize; 2 * n - 1];
    let (mut leaf, mut inner) = (0, n);
    for node in n..2 * n - 1 {
        let mut sum = 0;
        for _ in 0..2 {
            let pick = if leaf < n && (inner >= node || weight[leaf] <= weight[inner]) {
                leaf += 1;
                leaf - 1
            } else {
                inner += 1;
                inner - 1
            };
            sum += weight[pick];
            parent[pick] = node;
        }
        weight.push(sum);
    }
    let mut depth = vec![0usize; 2 * n - 1];
    let mut count = [0u32; 64];
    for i in (0..2 * n - 2).rev() {
        depth[i] = depth[parent[i]] + 1;
        if i < n {
            count[depth[i].min(max)] += 1;
        }
    }
    // Lengths cut to `max` over-subscribe the code: lengthen shorter codes until it fits (Kraft sum = 1).
    let mut total: u32 = (1..=max).map(|l| count[l] << (max - l)).sum();
    while total > 1 << max {
        count[max] -= 1;
        if let Some(l) = (1..max).rev().find(|l| count[*l] > 0) {
            count[l] -= 1;
            count[l + 1] += 2;
        }
        total -= 1;
    }
    // The rarest symbols get the longest codes.
    let mut it = syms.iter();
    for l in (1..=max).rev() {
        for s in it.by_ref().take(count[l] as usize) {
            out[s.1] = l as u8;
        }
    }
    out
}

/// One-shot zlib encoding.
pub fn deflate(data: &[u8], level: Level) -> Vec<u8> {
    let mut d = Deflater::new(level);
    d.write(data);
    d.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::Rng;

    // python3: zlib.compress(b"hello hello hello hello, inflate!\n" * 3, 9) / a stored block.
    const DYN: &[u8] = &[120, 218, 203, 72, 205, 201, 201, 87, 200, 64, 39, 117, 20, 50, 243, 210, 114, 18, 75, 82, 21, 185, 50, 168, 160, 2, 0, 97, 148, 36, 31];
    const STORED: &[u8] = &[120, 1, 1, 5, 0, 250, 255, 104, 101, 108, 108, 111, 6, 44, 2, 21];

    #[test]
    fn inflates_checks_and_reports() {
        let text = b"hello hello hello hello, inflate!\n".repeat(3);
        assert_eq!(inflate(DYN, 1 << 20), (text.clone(), Ok(())));
        assert_eq!(inflate(STORED, 5), (b"hello".to_vec(), Ok(())));
        assert_eq!(inflate(STORED, 4), (b"hell".to_vec(), Err(FlateError::Stopped)));
        for end in 0..DYN.len() {
            let (out, r) = inflate(&DYN[..end], 1 << 20);
            assert!(r.is_err() && text.starts_with(&out), "{end}");
        }
        let mut bad = DYN.to_vec();
        *bad.last_mut().unwrap() ^= 1;
        assert_eq!(inflate(&bad, 1 << 20), (text, Err(FlateError::Checksum)));
        assert_eq!(inflate(&DYN[2..], 1 << 20).1, Err(FlateError::Corrupt));
        assert_eq!(adler32(1, b"Wikipedia"), 0x11E6_0398);
        assert_eq!(crc32(0, b"123456789"), 0xcbf4_3926);
        assert_eq!(crc32(crc32(0, b"1234"), b"56789"), 0xcbf4_3926);
    }

    fn samples(rng: &mut Rng) -> Vec<Vec<u8>> {
        let mut v = vec![vec![], vec![7], vec![0; 300_000], b"abcabcabcabcabc".to_vec(), (0..=255).collect()];
        for n in [100usize, 5_000, 70_000, 400_000] {
            v.push((0..n).map(|_| rng.below(256) as u8).collect());
            v.push((0..n).map(|_| b"ABCDEFGHIJ0123456789+/"[rng.below(22) as usize]).collect());
            // Text with repetitions at many distances and skewed symbols.
            let mut t: Vec<u8> = Vec::new();
            while t.len() < n {
                if t.len() > 10 && rng.below(3) == 0 {
                    let from = rng.below(t.len() as u32) as usize;
                    let len = (3 + rng.below(400) as usize).min(t.len() - from);
                    t.extend_from_within(from..from + len);
                } else {
                    t.extend((0..1 + rng.below(20)).map(|_| 32 + (rng.below(95) & rng.below(95)) as u8));
                }
            }
            v.push(t);
        }
        v
    }

    #[test]
    fn round_trips_at_every_level_in_any_split() {
        let mut rng = Rng::new(1);
        for data in samples(&mut rng) {
            for level in [Level::Huffman, Level::Fast, Level::Best] {
                let z = deflate(&data, level);
                let (back, r) = inflate(&z, data.len());
                assert_eq!(r, Ok(()), "{} {level:?}", data.len());
                assert!(back == data);
                assert!(z.len() <= data.len() + data.len() / 3000 + 24, "{} → {}", data.len(), z.len());
                let mut d = Deflater::new(level);
                let (mut rest, mut parts) = (&data[..], Vec::new());
                while !rest.is_empty() {
                    let n = (1 + rng.below(90_000) as usize).min(rest.len());
                    d.write(&rest[..n]);
                    rest = &rest[n..];
                    parts.extend(d.take());
                }
                parts.extend(d.finish());
                assert!(parts == z);
            }
        }
    }

    #[test]
    fn skewed_frequencies_stay_within_the_code_length_limit() {
        // Fibonacci frequencies make the deepest tree.
        let mut f = vec![1u32, 1];
        while f.len() < 40 {
            f.push(f[f.len() - 1] + f[f.len() - 2]);
        }
        for max in [7usize, 15] {
            let l = code_lengths(&f[..if max == 7 { 19 } else { 40 }], max);
            assert!(l.iter().all(|l| (1..=max as u8).contains(l)));
            assert_eq!(l.iter().map(|l| 1u32 << (max - *l as usize)).sum::<u32>(), 1 << max);
        }
    }

    #[test]
    fn damaged_streams_never_panic() {
        let mut rng = Rng::new(2);
        let data = samples(&mut rng).swap_remove(10);
        let z = deflate(&data[..5000], Level::Best);
        for _ in 0..4000 {
            let mut bad = z.clone();
            for _ in 0..1 + rng.below(4) {
                let i = rng.below(bad.len() as u32) as usize;
                bad[i] = rng.below(256) as u8;
            }
            assert!(inflate(&bad, 1 << 20).0.len() <= 1 << 20);
        }
    }
}
