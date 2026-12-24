//! Helpers over encoded structured values (`ihn_app::store::sv`): where their blob handles are, and the JS object
//! operations of `host/idb.js` (paths, projection, equality).

/// The structured values of the store: what an importer builds its records from (`import::Record`).
pub use ihn_app::store::sv::Value;
use ihn_app::store::sv;
use ihn_core::codec::Reader;

/// Calls `each(offset of the u32 handle)` for every `Blob` in one encoded value at the start of `bytes`; returns its
/// length. Nothing is copied: strings and binary are skipped by their length.
pub fn walk_blobs(bytes: &[u8], each: &mut dyn FnMut(usize)) -> Option<usize> {
    let mut r = Reader::new(bytes);
    walk(&mut r, bytes.len(), 0, each)?;
    Some(bytes.len() - r.buf.len())
}

fn walk(r: &mut Reader, total: usize, depth: u32, each: &mut dyn FnMut(usize)) -> Option<()> {
    if depth > 96 {
        return None;
    }
    match r.u8()? {
        sv::UNDEF | sv::NULL | sv::FALSE | sv::TRUE => {}
        sv::NUM | sv::DATE => drop(r.take(8)?),
        sv::STR | sv::BYTES | sv::BIG => drop(r.bytes()?),
        sv::TYPED_TAG => {
            r.u8()?;
            r.bytes()?;
        }
        sv::BLOB => {
            each(total - r.buf.len());
            r.take(12)?;
            r.bytes()?;
        }
        sv::ARR | sv::SET => {
            for _ in 0..r.u32()? {
                walk(r, total, depth + 1, each)?;
            }
        }
        sv::OBJ => {
            for _ in 0..r.u32()? {
                r.bytes()?;
                walk(r, total, depth + 1, each)?;
            }
        }
        sv::MAP => {
            for _ in 0..r.u32()? {
                walk(r, total, depth + 1, each)?;
                walk(r, total, depth + 1, each)?;
            }
        }
        _ => return None,
    }
    Some(())
}

/// Same for the operations of a transaction record (`store::tx`): every value of every operation.
pub fn walk_ops(bytes: &[u8], ops: u32, each: &mut dyn FnMut(usize)) -> Option<()> { visit_ops(bytes, ops, each, &mut |_| ()) }

/// The store indices the operations name, with repetitions.
pub fn ops_stores(bytes: &[u8], ops: u32) -> Vec<u8> {
    let mut stores = Vec::new();
    visit_ops(bytes, ops, &mut |_| (), &mut |s| stores.push(s));
    stores
}

fn visit_ops(bytes: &[u8], ops: u32, each: &mut dyn FnMut(usize), store: &mut dyn FnMut(u8)) -> Option<()> {
    let total = bytes.len();
    let mut r = Reader::new(bytes);
    fn range(r: &mut Reader, total: usize, each: &mut dyn FnMut(usize)) -> Option<()> {
        let kind = r.u8()?;
        if kind != 0 {
            walk(r, total, 0, each)?;
        }
        if kind == 2 {
            walk(r, total, 0, each)?;
        }
        if kind >= 2 {
            r.u8()?;
        }
        Some(())
    }
    fn path(r: &mut Reader) -> Option<()> {
        for _ in 0..r.u32()? {
            r.bytes()?;
        }
        Some(())
    }
    for _ in 0..ops {
        let op = r.u8()?;
        store(r.u8()?);
        match op {
            1 => walk(&mut r, total, 0, each)?,
            2 => {
                r.u8()?;
                walk(&mut r, total, 0, each)?;
                walk(&mut r, total, 0, each)?;
            }
            3 | 5 => range(&mut r, total, each)?,
            4 => {
                range(&mut r, total, each)?;
                r.u32()?;
                if r.u8()? & 2 != 0 {
                    for _ in 0..r.u32()? {
                        path(&mut r)?;
                    }
                }
            }
            6 => {
                walk(&mut r, total, 0, each)?;
                r.u8()?;
                for _ in 0..r.u32()? {
                    path(&mut r)?;
                    walk(&mut r, total, 0, each)?;
                }
            }
            7 => {
                walk(&mut r, total, 0, each)?;
                path(&mut r)?;
                r.take(9)?;
            }
            8 => {
                walk(&mut r, total, 0, each)?;
                for _ in 0..r.u32()? {
                    path(&mut r)?;
                }
                walk(&mut r, total, 0, each)?;
                for _ in 0..r.u8()? {
                    store(r.u8()?);
                    range(&mut r, total, each)?;
                }
            }
            _ => return None,
        }
    }
    r.is_empty().then_some(())
}

/// `isObject(x)`: a plain object.
pub fn is_object(v: &Value) -> bool { matches!(v, Value::Obj(_)) }

/// `o[key] = value`, keeping an explicit `undefined`.
fn set_field(fields: &mut Vec<(String, Value)>, key: &str, value: Value) {
    match fields.iter_mut().find(|f| f.0 == key) {
        Some(f) => f.1 = value,
        None => fields.push((key.to_string(), value)),
    }
}

/// `getPath(record, path)`.
pub fn get_path<'a>(v: &'a Value, path: &[&str]) -> &'a Value {
    static UNDEF: Value = Value::Undef;
    path.iter().fold(v, |v, name| if is_object(v) { v.get(name) } else { &UNDEF })
}

/// `setPath(record, path, value)`: missing or non-object parents become objects; `undefined` deletes the field.
pub fn set_path(record: &mut Value, path: &[&str], value: Value) {
    let Some((last, parents)) = path.split_last() else { return };
    let mut v = record;
    for name in parents {
        let Value::Obj(fields) = v else { return };
        if !fields.iter().any(|f| f.0 == *name && is_object(&f.1)) {
            set_field(fields, name, Value::Obj(Vec::new()));
        }
        let at = fields.iter().position(|f| f.0 == *name).unwrap_or(0);
        v = &mut fields[at].1;
    }
    let Value::Obj(fields) = v else { return };
    if value.is_undef() { fields.retain(|f| f.0 != *last) } else { set_field(fields, last, value) }
}

/// `project(value, fields)`.
pub fn project(value: &Value, fields: &[Vec<&str>]) -> Value {
    let mut row = Value::Obj(Vec::new());
    for path in fields {
        let field = get_path(value, path);
        if !field.is_undef() {
            set_path(&mut row, path, field.clone());
        }
    }
    row
}

/// `sameValue(a, b)`: `Object.is` for primitives, deep for `Uint8Array`, arrays and plain objects (in any key
/// order); values of other types never match, so a comparison that cannot be trusted fails closed.
pub fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Undef, Value::Undef) | (Value::Null, Value::Null) => true,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Num(x), Value::Num(y)) => (x.is_nan() && y.is_nan()) || x.to_bits() == y.to_bits(),
        (Value::Str(x), Value::Str(y)) | (Value::Big(x), Value::Big(y)) => x == y,
        (Value::Bytes(x), Value::Bytes(y)) => x == y,
        (Value::Arr(x), Value::Arr(y)) => x.len() == y.len() && x.iter().zip(y).all(|(p, q)| same(p, q)),
        (Value::Obj(x), Value::Obj(y)) => {
            x.len() == y.len() && x.iter().all(|(k, v)| y.iter().find(|f| f.0 == *k).is_some_and(|f| same(v, &f.1)))
        }
        _ => false,
    }
}

/// `Number(v) || 0` of a stored field.
pub fn number(v: &Value) -> f64 {
    let n = match v {
        Value::Num(n) | Value::Date(n) => *n,
        Value::Bool(b) => *b as u8 as f64,
        Value::Str(s) => s.trim().parse().unwrap_or(0.0),
        _ => 0.0,
    };
    if n.is_nan() { 0.0 } else { n }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ihn_app::store::{Key, Put, Range, Store, Tx};

    #[test]
    fn blob_handles_are_found_without_decoding() {
        let blob = |obj| Value::Blob { obj, size: 3.0, mime: "a/b".into() };
        let v = Value::obj([("x", "y".into()), ("b", blob(7)), ("l", vec![1.0.into(), blob(8), Value::Map(vec![(blob(9), Value::Bytes(vec![9; 40]))])].into())]);
        let mut bytes = v.encode();
        let end = bytes.len();
        bytes.extend_from_slice(b"rest");
        let mut at = Vec::new();
        assert_eq!(walk_blobs(&bytes, &mut |o| at.push(o)), Some(end));
        let ids: Vec<u32> = at.iter().map(|&o| u32::from_le_bytes(bytes[o..o + 4].try_into().unwrap())).collect();
        assert_eq!(ids, [7, 8, 9]);
        for cut in 0..end {
            assert_eq!(walk_blobs(&bytes[..cut], &mut |_| ()), None);
        }
    }

    #[test]
    fn every_operation_is_walked() {
        let mut t = Tx::new();
        t.docs_status_scan();
        t.prune_doc("d", &Value::obj([("a", 1.0.into())]));
        t.ops_append("d", 256, 1, b"batch");
        t.kv_add("a", "k", 2.0);
        t.asset_put(&[1; 32], 77, "image/png", 5.0);
        t.asset_ref(&[1; 32], -1, true);
        t.count(Store::Ops, Range::To(Key::Str("x"), true));
        t.scan(Store::Ops, Range::Bound(Key::Str("a"), Key::Str("b"), true, false), 4, true);
        t.get(Store::Docs, Key::Str("d"));
        t.put(Store::Kv, Put::IfAbsent, Key::Pair("a", "b"), &Value::Blob { obj: 78, size: 0.0, mime: String::new() });
        // `Tx::buf` is private to the app: read the operations back from the record the store writes.
        let bytes = crate::store::testing::encode(t);
        let mut ids = Vec::new();
        let n = u32::from_le_bytes(bytes[9..13].try_into().unwrap());
        let ops = &bytes[13..];
        walk_ops(ops, n, &mut |o| ids.push(u32::from_le_bytes(ops[o..o + 4].try_into().unwrap()))).unwrap();
        assert_eq!((n, ids), (11, vec![77, 78]));
    }

    #[test]
    fn paths_follow_the_javascript_rules() {
        let mut v = Value::obj([("a", 1.0.into())]);
        set_path(&mut v, &["a", "b", "c"], 2.0.into());
        assert_eq!(v, Value::obj([("a", Value::obj([("b", Value::obj([("c", 2.0.into())]))]))]));
        set_path(&mut v, &["a", "b", "c"], Value::Undef);
        assert_eq!(get_path(&v, &["a", "b"]), &Value::Obj(vec![]));
        assert!(same(&Value::obj([("x", 1.0.into()), ("y", 2.0.into())]), &Value::obj([("y", 2.0.into()), ("x", 1.0.into())])));
        assert!(!same(&Value::Num(0.0), &Value::Num(-0.0)) && same(&Value::Num(f64::NAN), &Value::Num(f64::NAN)));
        assert!(!same(&Value::Date(1.0), &Value::Date(1.0)), "unknown types fail closed");
        assert_eq!([number(&"5".into()), number(&"x".into()), number(&true.into()), number(&Value::Null)], [5.0, 0.0, 1.0, 0.0]);
    }
}
