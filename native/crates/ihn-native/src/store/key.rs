//! IndexedDB keys as bytes whose `memcmp` order is the IndexedDB key order (number < date < string < binary <
//! array), so that SQLite's BLOB comparison gives the same ranges and the same scan order as the browser.
//!
//! | First byte | Key | Then |
//! |---|---|---|
//! | 0x10 / 0x20 | number / date | 8 bytes, big-endian, sign-adjusted |
//! | 0x30 | string | its UTF-16 code units, escaped so that 0 ends it |
//! | 0x40 | binary | its bytes, escaped the same way |
//! | 0x50 | array | the elements, 0 |
//!
//! A unit `u` takes one byte (`u + 1`) below 0x7f, two below 0x407f, else three: longer forms start with greater
//! bytes, and the end marker is smaller than any of them.

use ihn_app::store::sv::Value;

const NUM: u8 = 0x10;
const DATE: u8 = 0x20;
const STR: u8 = 0x30;
const BIN: u8 = 0x40;
const ARR: u8 = 0x50;
const DEPTH: u32 = 64;

fn number(out: &mut Vec<u8>, tag: u8, n: f64) -> Option<()> {
    if n.is_nan() {
        return None;
    }
    // -0 and 0 are the same key.
    let bits = (n + 0.0).to_bits();
    let ordered = if bits >> 63 == 1 { !bits } else { bits | 1 << 63 };
    out.push(tag);
    out.extend_from_slice(&ordered.to_be_bytes());
    Some(())
}

fn unit(out: &mut Vec<u8>, u: u32) {
    if u < 0x7f {
        out.push(u as u8 + 1);
    } else if u < 0x407f {
        out.extend_from_slice(&(u - 0x7f + 0x8000).to_be_bytes()[2..]);
    } else {
        out.extend_from_slice(&(0xc0_0000 | u).to_be_bytes()[1..]);
    }
}

fn put(out: &mut Vec<u8>, v: &Value, depth: u32) -> Option<()> {
    match v {
        Value::Num(n) => number(out, NUM, *n)?,
        Value::Date(n) => number(out, DATE, *n)?,
        Value::Str(s) => {
            out.push(STR);
            s.encode_utf16().for_each(|u| unit(out, u as u32));
            out.push(0);
        }
        Value::Bytes(b) | Value::Typed(_, b) => {
            out.push(BIN);
            b.iter().for_each(|b| unit(out, *b as u32));
            out.push(0);
        }
        Value::Arr(items) if depth < DEPTH => {
            out.push(ARR);
            for item in items {
                put(out, item, depth + 1)?;
            }
            out.push(0);
        }
        _ => return None,
    }
    Some(())
}

/// `None` for a value that is not a valid key (`DataError` in the browser).
pub fn encode(v: &Value) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(48);
    put(&mut out, v, 0)?;
    Some(out)
}

fn units(b: &mut &[u8], mut each: impl FnMut(u32)) -> Option<()> {
    loop {
        let (&first, rest) = b.split_first()?;
        *b = rest;
        let u = match first {
            0 => return Some(()),
            1..=0x7f => first as u32 - 1,
            0x80..=0xbf => {
                let (&lo, rest) = b.split_first()?;
                *b = rest;
                ((first as u32) << 8 | lo as u32) - 0x8000 + 0x7f
            }
            _ => {
                let (two, rest) = b.split_at_checked(2)?;
                *b = rest;
                (two[0] as u32) << 8 | two[1] as u32
            }
        };
        each(u);
    }
}

fn get(b: &mut &[u8]) -> Option<Value> {
    let (&tag, rest) = b.split_first()?;
    *b = rest;
    Some(match tag {
        NUM | DATE => {
            let (n, rest) = b.split_at_checked(8)?;
            *b = rest;
            let ordered = u64::from_be_bytes(n.try_into().ok()?);
            let n = f64::from_bits(if ordered >> 63 == 1 { ordered & !(1 << 63) } else { !ordered });
            if tag == NUM { Value::Num(n) } else { Value::Date(n) }
        }
        STR => {
            let mut text = Vec::new();
            units(b, |u| text.push(u as u16))?;
            Value::Str(String::from_utf16_lossy(&text))
        }
        BIN => {
            let mut bytes = Vec::new();
            units(b, |u| bytes.push(u as u8))?;
            Value::Typed(0, bytes) // IndexedDB gives binary keys back as ArrayBuffer
        }
        ARR => {
            let mut items = Vec::new();
            while *b.first()? != 0 {
                items.push(get(b)?);
            }
            *b = &b[1..];
            Value::Arr(items)
        }
        _ => return None,
    })
}

pub fn decode(mut b: &[u8]) -> Option<Value> { get(&mut b).filter(|_| b.is_empty()) }

/// The number of a numeric key (the 5.x fingerprints use the greatest one).
pub fn as_number(b: &[u8]) -> Option<f64> { if b.first() == Some(&NUM) { decode(b)?.as_f64() } else { None } }

#[cfg(test)]
mod tests {
    use super::*;
    use std::cmp::Ordering;

    fn reference(a: &Value, b: &Value) -> Ordering {
        fn rank(v: &Value) -> u8 { match v { Value::Num(_) => 0, Value::Date(_) => 1, Value::Str(_) => 2, Value::Typed(..) => 3, _ => 4 } }
        match (a, b) {
            (Value::Num(x), Value::Num(y)) | (Value::Date(x), Value::Date(y)) => x.partial_cmp(y).unwrap(),
            (Value::Str(x), Value::Str(y)) => x.encode_utf16().cmp(y.encode_utf16()),
            (Value::Typed(_, x), Value::Typed(_, y)) => x.cmp(y),
            (Value::Arr(x), Value::Arr(y)) => x.iter().zip(y).map(|(p, q)| reference(p, q)).find(|o| o.is_ne()).unwrap_or(x.len().cmp(&y.len())),
            _ => rank(a).cmp(&rank(b)),
        }
    }

    #[test]
    fn byte_order_is_key_order_and_keys_round_trip() {
        let mut keys: Vec<Value> = [f64::NEG_INFINITY, -1e300, -1.5, -1.0, -1e-300, 0.0, 1e-300, 0.5, 1.0, 2.0, 1e9, f64::INFINITY].map(Value::Num).to_vec();
        keys.extend([-5.0, 0.0, 1.79e12].map(Value::Date));
        keys.extend(["", "\0", "a", "a\0", "a\0b", "aa", "b", "~", "\u{7f}", "\u{80}", "é", "\u{407e}", "\u{407f}", "\u{d7ff}", "\u{e000}", "\u{ffff}", "😀", "a😀"].map(Value::from));
        keys.extend([vec![], vec![0], vec![0, 0], vec![1], vec![0x7e], vec![0x7f], vec![0x80, 1], vec![255]].map(|b| Value::Typed(0, b)));
        let nested: Vec<Value> = keys.iter().map(|k| Value::Arr(vec!["doc".into(), k.clone()])).collect();
        keys.extend(nested);
        keys.extend([vec![], vec![Value::Arr(vec![])], vec!["doc".into()], vec!["doc".into(), Value::Arr(vec![])], vec!["doc".into(), 1.0.into(), 2.0.into()]].map(Value::Arr));
        for a in &keys {
            let ea = encode(a).unwrap();
            assert_eq!(decode(&ea).as_ref(), Some(a));
            for b in &keys {
                assert_eq!(ea.cmp(&encode(b).unwrap()), reference(a, b), "{a:?} / {b:?}");
            }
        }
        assert_eq!(encode(&Value::Num(-0.0)), encode(&Value::Num(0.0)));
        for bad in [Value::Null, Value::Undef, Value::Bool(true), Value::Num(f64::NAN), Value::Arr(vec![Value::Null])] {
            assert_eq!(encode(&bad), None);
        }
        assert_eq!((as_number(&encode(&7.0.into()).unwrap()), as_number(&encode(&"7".into()).unwrap())), (Some(7.0), None));
    }
}
