//! Stream filters other than Flate (ISO 32000-1 §7.4) and the PNG/TIFF predictors.

use crate::flate::inflate;
use crate::Error;

/// `/DecodeParms` of one filter.
#[derive(Clone, Copy, Debug)]
pub struct Params {
    pub predictor: i64,
    pub colors: i64,
    pub bits: i64,
    pub columns: i64,
    pub early: bool,
}

impl Default for Params {
    fn default() -> Self { Params { predictor: 1, colors: 1, bits: 8, columns: 1, early: true } }
}

/// Runs one filter over `data`. `None`: not a filter this engine decodes (image codecs). Damaged data yields what
/// could be decoded, as every viewer does.
pub fn apply(name: &[u8], data: &[u8], p: &Params, limit: usize) -> Option<Result<Vec<u8>, Error>> {
    let out = match name {
        b"FlateDecode" | b"Fl" => {
            let (out, r) = inflate(data, limit);
            if r == Err(crate::flate::FlateError::Stopped) {
                return Some(Err(Error::Limit));
            }
            predict(out, p)
        }
        b"LZWDecode" | b"LZW" => match lzw(data, p.early, limit) {
            Some(out) => predict(out, p),
            None => return Some(Err(Error::Limit)),
        },
        b"ASCII85Decode" | b"A85" => ascii85(data),
        b"ASCIIHexDecode" | b"AHx" => ascii_hex(data),
        b"RunLengthDecode" | b"RL" => match run_length(data, limit) {
            Some(out) => out,
            None => return Some(Err(Error::Limit)),
        },
        _ => return None,
    };
    Some(if out.len() > limit { Err(Error::Limit) } else { Ok(out) })
}

pub fn hex_value(b: u8) -> Option<u8> { (b as char).to_digit(16).map(|d| d as u8) }

fn ascii_hex(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() / 2);
    let mut half = None;
    for &b in data.iter().take_while(|b| **b != b'>') {
        let Some(v) = hex_value(b) else { continue };
        half = match half {
            Some(h) => {
                out.push(h << 4 | v);
                None
            }
            None => Some(v),
        };
    }
    out.extend(half.map(|h| h << 4));
    out
}

fn ascii85(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() / 5 * 4);
    let (mut group, mut n) = (0u32, 0);
    let data = data.strip_prefix(b"<~").unwrap_or(data);
    for &b in data.iter().take_while(|b| **b != b'~') {
        match b {
            b'z' if n == 0 => out.extend_from_slice(&[0; 4]),
            b'!'..=b'u' => {
                group = group.wrapping_mul(85).wrapping_add((b - b'!') as u32);
                n += 1;
                if n == 5 {
                    out.extend_from_slice(&group.to_be_bytes());
                    (group, n) = (0, 0);
                }
            }
            _ => {}
        }
    }
    if n > 1 {
        for _ in n..5 {
            group = group.wrapping_mul(85).wrapping_add(84);
        }
        out.extend_from_slice(&group.to_be_bytes()[..n - 1]);
    }
    out
}

fn run_length(data: &[u8], limit: usize) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(&n) = data.get(i) {
        i += 1;
        match n {
            128 => break,
            0..=127 => {
                let end = (i + n as usize + 1).min(data.len());
                out.extend_from_slice(&data[i..end]);
                i = end;
            }
            _ => {
                let Some(&b) = data.get(i) else { break };
                out.resize(out.len() + 257 - n as usize, b);
                i += 1;
            }
        }
        if out.len() > limit {
            return None;
        }
    }
    Some(out)
}

/// `None` when the output passes `limit`.
fn lzw(data: &[u8], early: bool, limit: usize) -> Option<Vec<u8>> {
    // `(start, len)` in the output of each code's string: a code's string is its predecessor's plus one byte, which
    // is exactly what the output holds from the predecessor's start on.
    let mut table: Vec<(usize, usize)> = Vec::with_capacity(4096);
    let (mut out, mut bits, mut cnt) = (Vec::new(), 0u32, 0);
    let mut prev: Option<(usize, usize)> = None;
    let early = early as usize;
    let mut it = data.iter();
    loop {
        let next = 258 + table.len() + early;
        let width = match next {
            0..=511 => 9,
            512..=1023 => 10,
            1024..=2047 => 11,
            _ => 12,
        };
        while cnt < width {
            let Some(&b) = it.next() else { return Some(out) };
            bits = bits << 8 | b as u32;
            cnt += 8;
        }
        cnt -= width;
        let code = (bits >> cnt) as usize & ((1 << width) - 1);
        bits &= (1 << cnt) - 1;
        match code {
            256 => {
                table.clear();
                prev = None;
                continue;
            }
            257 => return Some(out),
            _ => {}
        }
        let start = out.len();
        // The entry this code completes: the previous string plus the first byte of this one.
        if let Some((s, l)) = prev {
            if table.len() < 4096 - 258 {
                table.push((s, l + 1));
            }
        }
        if code < 256 {
            out.push(code as u8);
        } else {
            let Some(&(s, l)) = table.get(code - 258) else { return Some(out) };
            for i in s..s + l {
                // For the entry just made, `i` reaches `start`, whose byte was pushed by the first turn.
                let b = *out.get(i)?;
                out.push(b);
            }
        }
        if out.len() > limit {
            return None;
        }
        prev = Some((start, out.len() - start));
    }
}

/// Undoes `/Predictor` (1 = none, 2 = TIFF, ≥ 10 = PNG). Impossible parameters leave the data as it is.
pub fn predict(mut data: Vec<u8>, p: &Params) -> Vec<u8> {
    if p.predictor < 2 || !(1..=32).contains(&p.colors) || ![1, 2, 4, 8, 16].contains(&p.bits) || !(1..=1 << 24).contains(&p.columns) {
        return data;
    }
    let bpp = ((p.colors * p.bits + 7) / 8) as usize;
    let row = ((p.colors * p.bits * p.columns + 7) / 8) as usize;
    if p.predictor == 2 {
        for r in data.chunks_mut(row) {
            match p.bits {
                8 => (bpp..r.len()).for_each(|i| r[i] = r[i].wrapping_add(r[i - bpp])),
                16 => {
                    for i in (bpp..r.len().saturating_sub(1)).step_by(2) {
                        let v = u16::from_be_bytes([r[i], r[i + 1]]).wrapping_add(u16::from_be_bytes([r[i - bpp], r[i - bpp + 1]]));
                        r[i..i + 2].copy_from_slice(&v.to_be_bytes());
                    }
                }
                bits => {
                    // Sub-byte samples: walk them one by one.
                    let (bits, colors) = (bits as usize, p.colors as usize);
                    let mask = (1u8 << bits) - 1;
                    let get = |r: &[u8], s: usize| r[s * bits / 8] >> (8 - bits - s * bits % 8) & mask;
                    for s in colors..r.len() * 8 / bits {
                        let v = get(r, s).wrapping_add(get(r, s - colors)) & mask;
                        let sh = 8 - bits - s * bits % 8;
                        let b = &mut r[s * bits / 8];
                        *b = *b & !(mask << sh) | v << sh;
                    }
                }
            }
        }
        return data;
    }
    let mut out = Vec::with_capacity(data.len());
    let mut last = vec![0u8; row];
    for line in data.chunks_mut(row + 1) {
        let (kind, cur) = (line[0], &mut line[1..]);
        unfilter(kind, cur, &last, bpp);
        out.extend_from_slice(cur);
        last[..cur.len()].copy_from_slice(cur);
    }
    out
}

/// One PNG row filter undone in place; `up` is the row above.
pub fn unfilter(kind: u8, cur: &mut [u8], up: &[u8], bpp: usize) {
    for i in 0..cur.len().min(up.len()) {
        let (a, b, c) = if i >= bpp { (cur[i - bpp], up[i], up[i - bpp]) } else { (0, up[i], 0) };
        let add = match kind {
            1 => a,
            2 => b,
            3 => ((a as u16 + b as u16) / 2) as u8,
            4 => {
                let (a, b, c) = (a as i32, b as i32, c as i32);
                let (pa, pb, pc) = ((b - c).abs(), (a - c).abs(), (a + b - 2 * c).abs());
                (if pa <= pb && pa <= pc { a } else if pb <= pc { b } else { c }) as u8
            }
            _ => return,
        };
        cur[i] = cur[i].wrapping_add(add);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(name: &[u8], data: &[u8]) -> Vec<u8> { apply(name, data, &Params::default(), 1 << 20).unwrap().unwrap() }

    #[test]
    fn ascii_filters() {
        assert_eq!(run(b"AHx", b"48 65 6C6c 6f7>zz"), b"Hello\x70");
        assert_eq!(run(b"A85", b"87cURD_*#4DfTZ)~>"), b"Hello, World");
        assert_eq!(run(b"A85", b"<~z!!~>"), [0, 0, 0, 0, 0]);
        assert_eq!(run(b"RL", &[2, 1, 2, 3, 254, 9, 128, 5]), [1, 2, 3, 9, 9, 9]);
        assert_eq!(apply(b"RL", &[129, 9, 129, 9], &Params::default(), 200), Some(Err(Error::Limit)));
        assert!(apply(b"DCTDecode", b"", &Params::default(), 1).is_none());
    }

    /// The reference encoder of the round-trip test: clears the table when it is full.
    fn lzw_encode(data: &[u8], early: usize) -> Vec<u8> {
        let (mut out, mut acc, mut n) = (Vec::new(), 0u64, 0u32);
        let mut put = |code: usize, size: usize, out: &mut Vec<u8>| {
            // The decoder's table is one entry behind.
            let w = if size + early > 2048 { 12 } else if size + early > 1024 { 11 } else if size + early > 512 { 10 } else { 9 };
            acc = acc << w | code as u64;
            n += w;
            while n >= 8 {
                out.push((acc >> (n - 8)) as u8);
                n -= 8;
            }
            acc &= (1 << n) - 1;
        };
        let mut dict = std::collections::HashMap::new();
        put(256, 258, &mut out);
        let mut cur: Vec<u8> = Vec::new();
        let code = |dict: &std::collections::HashMap<Vec<u8>, usize>, s: &[u8]| if s.len() == 1 { s[0] as usize } else { dict[s] };
        for &b in data {
            let mut longer = cur.clone();
            longer.push(b);
            if longer.len() == 1 || dict.contains_key(&longer) {
                cur = longer;
                continue;
            }
            put(code(&dict, &cur), 258 + dict.len(), &mut out);
            dict.insert(longer, 258 + dict.len());
            if dict.len() == 4096 - 258 - 2 {
                put(256, 258 + dict.len(), &mut out);
                dict.clear();
            }
            cur = vec![b];
        }
        if !cur.is_empty() {
            put(code(&dict, &cur), 258 + dict.len(), &mut out);
        }
        put(257, 258 + dict.len() + 1, &mut out);
        put(0, 258, &mut out);
        out
    }

    #[test]
    fn lzw_round_trips_and_matches_the_specification_example() {
        // ISO 32000-1 §7.4.4.2, example 1.
        assert_eq!(run(b"LZW", &[0x80, 0x0b, 0x60, 0x50, 0x22, 0x0c, 0x0c, 0x85, 0x01]), [45, 45, 45, 45, 45, 65, 45, 45, 45, 66]);
        let mut rng = crate::testutil::Rng::new(3);
        for n in [1usize, 50, 3000, 60_000] {
            let data: Vec<u8> = (0..n).map(|_| (rng.below(7) * rng.below(7)) as u8).collect();
            for early in [0, 1] {
                let p = Params { early: early == 1, ..Params::default() };
                let got = apply(b"LZW", &lzw_encode(&data, early), &p, 1 << 20).unwrap().unwrap();
                assert!(got == data, "{n} early {early}: {} of {}", got.len(), data.len());
            }
        }
        for _ in 0..2000 {
            let junk: Vec<u8> = (0..200).map(|_| rng.below(256) as u8).collect();
            let _ = apply(b"LZW", &junk, &Params::default(), 4096);
        }
    }

    #[test]
    fn predictors() {
        let png = Params { predictor: 15, colors: 1, bits: 8, columns: 3, ..Params::default() };
        let rows = vec![0, 1, 2, 3, 1, 1, 1, 1, 2, 1, 1, 1, 3, 2, 2, 2, 4, 1, 1, 1];
        assert_eq!(predict(rows, &png), [1, 2, 3, 1, 2, 3, 2, 3, 4, 3, 5, 6, 4, 6, 7]);
        let tiff = Params { predictor: 2, columns: 3, ..Params::default() };
        assert_eq!(predict(vec![1, 1, 1, 5, 1, 1], &tiff), [1, 2, 3, 5, 6, 7]);
        let nibbles = Params { predictor: 2, bits: 4, columns: 4, ..Params::default() };
        assert_eq!(predict(vec![0x11, 0x1f], &nibbles), [0x12, 0x32]);
        let words = Params { predictor: 2, bits: 16, columns: 2, ..Params::default() };
        assert_eq!(predict(vec![0, 255, 0, 1], &words), [0, 255, 1, 0]);
        // Impossible parameters and short data never panic.
        assert_eq!(predict(vec![1, 2], &Params { predictor: 12, colors: 0, ..png }), [1, 2]);
        assert_eq!(predict(vec![2, 9], &png), [9]);
    }
}
