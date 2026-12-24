//! Sortable primary keys in Chromium's SQLite IndexedDB backing store.
//! These are different from both idb_cmp2 and the destination store keys.
use crate::{bytes::Cursor, Error, Result, Value};

const SIGN: u64 = 1 << 63;

pub(super) fn decode(bytes: &[u8]) -> Result<(Value, usize)> {
    let mut r = Cursor(bytes);
    let mut remaining = 1_000_000;
    let key = item(&mut r, 0, &mut remaining)?;
    r.finish()?;
    Ok((key, 1_000_000 - remaining))
}

fn item(r: &mut Cursor<'_>, depth: u8, budget: &mut usize) -> Result<Value> {
    *budget = budget.checked_sub(1).ok_or(Error::Limit("key elements"))?;
    match r.byte()? {
        tag @ (0x10 | 0x20) => {
            // Non-negative doubles have their sign bit set. Every bit is
            // inverted for negative doubles, preserving numeric sort order.
            let encoded = u64::from_be_bytes(r.array()?);
            let bits = if encoded & SIGN == 0 {
                !encoded
            } else {
                encoded ^ SIGN
            };
            let number = f64::from_bits(bits);
            if number.is_nan() || bits == SIGN || (tag == 0x20 && number.abs() > 8.64e15) {
                return Err(Error::Invalid("sortable double"));
            }
            Ok(if tag == 0x20 {
                Value::Date(number)
            } else {
                Value::Num(number)
            })
        }
        0x30 => {
            let mut chars = Vec::new();
            loop {
                // Bias single-byte code units by one, reserving zero for the terminator.
                let unit = match r.byte()? {
                    0 => break,
                    x @ 1..=0x7f => u16::from(x - 1),
                    x @ 0x80..=0xbf => {
                        let c = u16::from_be_bytes([x & 0x3f, r.byte()?]);
                        if c < 0x7f {
                            return Err(Error::Invalid("overlong sortable string"));
                        }
                        c
                    }
                    0xff => {
                        let c = u16::from_be_bytes(r.array()?);
                        if c < 0x4000 {
                            return Err(Error::Invalid("overlong sortable string"));
                        }
                        c
                    }
                    _ => return Err(Error::Invalid("sortable string")),
                };
                chars.push(unit);
            }
            Ok(Value::Str(String::from_utf16_lossy(&chars)))
        }
        0x40 => {
            // A marker (9) followed by eight data bytes per block. The
            // terminator gives the number of unpadded bytes in the last one.
            let mut bytes = vec![];
            loop {
                match r.byte()? {
                    0 if bytes.is_empty() => break,
                    9 => bytes.extend_from_slice(r.take(8)?),
                    n @ 1..=8 if !bytes.is_empty() => {
                        let length = bytes.len() - 8 + n as usize;
                        if bytes[length..].iter().any(|b| *b != 0) {
                            return Err(Error::Invalid("sortable binary padding"));
                        }
                        bytes.truncate(length);
                        break;
                    }
                    _ => return Err(Error::Invalid("sortable binary marker")),
                }
            }
            Ok(Value::Typed(0, bytes))
        }
        0x50 if depth < 64 => {
            let mut items = vec![];
            while r.0.first() != Some(&0) {
                items.push(item(r, depth + 1, budget)?);
            }
            r.byte()?;
            Ok(Value::Arr(items))
        }
        0x50 => Err(Error::Limit("array key nesting")),
        _ => Err(Error::Invalid("sortable primary key")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_chromium_encoding_and_truncations() {
        for (encoded, key) in [
            (
                vec![0x10, 0x3f, 0x85, 0x87, 0xff, 0xff, 0xff, 0xff, 0xff],
                Value::Num(-423.5),
            ),
            (
                vec![0x20, 0xc1, 0x36, 0x9e, 0x90, 0, 0, 0, 0],
                Value::Date(1482384.0),
            ),
            (
                vec![
                    0x30, 1, 0x80, 0x7f, 0x80, 0xf1, 0xff, 0xd8, 0x3c, 0xff, 0xdf, 0x19, 0,
                ],
                Value::Str("\0\u{7f}ñ🌙".into()),
            ),
            (
                vec![0x40, 9, 0, 5, 0, 254, 255, 0, 0, 0, 5],
                Value::Typed(0, vec![0, 5, 0, 254, 255]),
            ),
            (
                vec![0x50, 0x50, 0x40, 0, 0, 0x30, 0x42, 0, 0],
                Value::Arr(vec![
                    Value::Arr(vec![Value::Typed(0, vec![])]),
                    Value::Str("A".into()),
                ]),
            ),
        ] {
            assert_eq!(decode(&encoded).map(|p| p.0), Ok(key));
            for len in 0..encoded.len() {
                assert!(decode(&encoded[..len]).is_err());
            }
        }
    }

    #[test]
    fn rejects_non_canonical_keys() {
        for bytes in [
            vec![0x10, 0x7f, 255, 255, 255, 255, 255, 255, 255], // negative zero
            vec![0x10, 255, 255, 255, 255, 255, 255, 255, 255],  // NaN
            vec![0x30, 0x80, 1, 0],
            vec![0x30, 0xff, 0x38, 0, 0],
            vec![0x40, 1],
            vec![0x40, 9, 1, 2, 3, 4, 0, 0, 0, 0, 3],
            vec![0x50, 0, 1],
            vec![0x50; 66],
        ] {
            assert!(decode(&bytes).is_err());
        }
    }
}
