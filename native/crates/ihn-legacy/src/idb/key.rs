//! Chromium IndexedDB LevelDB coding. Metadata integers are little endian;
//! IDB strings are UTF-16BE, unlike the little-endian V8 payloads.
use crate::{
    bytes::{utf16, Cursor},
    Error, KeyPath, Result, Value,
};
use std::cmp::Ordering;

pub(super) fn int(data: &[u8]) -> Result<u64> {
    let mut bytes = [0; 8];
    if data.is_empty() || data.len() > bytes.len() {
        return Err(Error::Invalid("integer width"));
    }
    bytes[..data.len()].copy_from_slice(data);
    let value = u64::from_le_bytes(bytes);
    if value > i64::MAX as u64 {
        return Err(Error::Invalid("negative id"));
    }
    Ok(value)
}

pub(super) fn prefix(r: &mut Cursor<'_>) -> Result<(u64, u64, u64)> {
    let lengths = r.byte()?;
    let db = int(r.take(usize::from(lengths >> 5) + 1)?)?;
    let store = int(r.take(usize::from((lengths >> 2) & 7) + 1)?)?;
    let index = int(r.take(usize::from(lengths & 3) + 1)?)?;
    Ok((db, store, index))
}

pub(super) fn string(bytes: &[u8]) -> Result<String> {
    utf16(bytes, u16::from_be_bytes)
}

pub(super) fn sized(r: &mut Cursor<'_>) -> Result<String> {
    let n = r.len()?.checked_mul(2).ok_or(Error::Limit("IDB string"))?;
    string(r.take(n)?)
}

pub(super) fn path(bytes: &[u8]) -> Result<KeyPath> {
    if bytes.len() < 3 || !bytes.starts_with(&[0, 0]) {
        return Ok(KeyPath::String(string(bytes)?));
    }
    let mut r = Cursor(&bytes[2..]);
    let path = match r.byte()? {
        0 => KeyPath::None,
        1 => KeyPath::String(sized(&mut r)?),
        2 => {
            let count = r.len()?;
            if count > 65_536 {
                return Err(Error::Limit("key path parts"));
            }
            let mut keys = vec![];
            for _ in 0..count {
                keys.push(sized(&mut r)?);
            }
            KeyPath::Array(keys)
        }
        _ => return Err(Error::Invalid("key path tag")),
    };
    r.finish()?;
    Ok(path)
}

pub(super) fn decode(bytes: &[u8]) -> Result<Value> {
    let mut r = Cursor(bytes);
    let key = item(&mut r, 0, &mut 1_000_000)?;
    r.finish()?;
    Ok(key)
}

fn item(r: &mut Cursor<'_>, depth: u8, budget: &mut usize) -> Result<Value> {
    *budget = budget.checked_sub(1).ok_or(Error::Limit("key elements"))?;
    match r.byte()? {
        1 => Ok(Value::Str(sized(r)?)),
        tag @ (2 | 3) => {
            let n = f64::from_le_bytes(r.array()?);
            if n.is_nan() || tag == 2 && n.abs() > 8.64e15 {
                return Err(Error::Invalid("numeric key"));
            }
            Ok(if tag == 2 {
                Value::Date(n)
            } else {
                Value::Num(n + 0.0)
            })
        }
        4 => {
            if depth >= 64 {
                return Err(Error::Limit("array key nesting"));
            }
            let count = r.len()?;
            if count > *budget || count > r.0.len() {
                return Err(Error::Invalid("array key length"));
            }
            let mut items = vec![];
            for _ in 0..count {
                items.push(item(r, depth + 1, budget)?);
            }
            Ok(Value::Arr(items))
        }
        // Opening an IDB cursor turns a binary key into an ArrayBuffer.
        6 => Ok(Value::Typed(0, r.bytes()?.to_vec())),
        _ => Err(Error::Invalid("primary key tag")),
    }
}

/// The encoded length is not an allocation bound. Empty arrays are
/// particularly cheap on disk, but every child occupies a Value in memory.
pub(super) fn heap_bytes(key: &Value) -> usize {
    match key {
        Value::Str(s) => s.capacity(),
        Value::Typed(_, bytes) => bytes.capacity(),
        Value::Arr(items) => items.iter().map(heap_bytes).fold(
            items.capacity() * std::mem::size_of::<Value>(),
            usize::saturating_add,
        ),
        _ => 0,
    }
}

fn rank(key: &Value) -> u8 {
    match key {
        Value::Num(_) => 0,
        Value::Date(_) => 1,
        Value::Str(_) => 2,
        Value::Typed(..) => 3,
        Value::Arr(_) => 4,
        _ => 5,
    }
}

/// Raw bytes cannot be used for cursor order (type order, lengths, UTF-16
/// code units, signed doubles and compound keys all matter).
pub(super) fn compare(a: &Value, b: &Value) -> Ordering {
    match (a, b) {
        (Value::Date(x), Value::Date(y)) | (Value::Num(x), Value::Num(y)) => {
            x.partial_cmp(y).unwrap_or(Ordering::Equal)
        }
        (Value::Str(x), Value::Str(y)) => x.encode_utf16().cmp(y.encode_utf16()),
        (Value::Typed(_, x), Value::Typed(_, y)) => x.cmp(y),
        (Value::Arr(x), Value::Arr(y)) => x
            .iter()
            .zip(y)
            .map(|(i, j)| compare(i, j))
            .find(|o| !o.is_eq())
            .unwrap_or_else(|| x.len().cmp(&y.len())),
        _ => rank(a).cmp(&rank(b)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn coded_keys_use_independent_widths() {
        let mut r = Cursor(&[0b00101001, 3, 1, 7, 0, 1, 0, 2, 9]);
        assert_eq!(prefix(&mut r).unwrap(), (259, 65_543, 512));
        assert_eq!(r.0, [9]);
        let key = decode(&[4, 2, 1, 1, 0, 65, 6, 2, 3, 255]).unwrap();
        assert_eq!(
            key,
            Value::Arr(vec![Value::Str("A".into()), Value::Typed(0, vec![3, 255])])
        );
        assert!(decode(&[3, 0, 0, 0, 0, 0, 0, 248, 127]).is_err());
        assert!(decode(&[4, 255, 255, 255, 255, 15]).is_err());
        assert_eq!(
            path(b"\0\0\x02\x02\x01\0a\x01\0b").unwrap(),
            KeyPath::Array(vec!["a".into(), "b".into()])
        );
    }

    #[test]
    fn key_order_uses_utf16_and_never_lexicographic_lengths() {
        let s = |v: &str| Value::Str(v.into());
        assert!(compare(&s("🌵"), &s("\u{e000}")).is_lt());
        assert!(compare(&s("aaa"), &s("b")).is_lt());
        assert!(compare(&Value::Num(2.0), &Value::Date(0.0)).is_lt());
        assert!(compare(&Value::Arr(vec![]), &Value::Arr(vec![s("a")])).is_lt());
    }
}
