//! Blink version envelope and the V8 wire format used by IndexedDB.
//! The web host encodes trees, while V8 encodes graphs. Reserve object IDs
//! before their children, keep views as slices, then expand with a budget.
//! This also bounds pathological back references and sparse arrays.
use crate::{
    bytes::{utf16, Cursor},
    Blob, Error, Result, Value,
};

const MAX_DEPTH: u8 = 90;
const MAX_NODES: usize = 1_000_000;
const MAX_OUTPUT: usize = 128 * 1024 * 1024;

// A tiny sparse array or chain of references can expand to megabytes. One
// budget covers the whole profile, including both origins. External blob
// contents remain on disk and are not charged as resident data.
pub(super) struct Decoder {
    remaining: usize,
}

impl Decoder {
    pub(super) fn new() -> Self {
        Self {
            remaining: 256 * 1024 * 1024,
        }
    }
    #[cfg(test)]
    pub(super) fn with_budget(remaining: usize) -> Self {
        Self { remaining }
    }
    /// When we cannot retain even the key needed to identify a missing
    /// row, the result must be incomplete for the whole profile.
    pub(super) fn retain(&mut self, p: &mut crate::Profile, bytes: usize) -> bool {
        if let Err(e) = self.reserve(bytes) {
            crate::report(&mut p.issues, e);
            false
        } else {
            true
        }
    }
    /// Account for payload held outside the decoded value tree (SQLite
    /// inline blobs and metadata). The budget spans both origins.
    pub(super) fn reserve(&mut self, amount: usize) -> Result<()> {
        self.remaining = self
            .remaining
            .checked_sub(amount)
            .ok_or(Error::Limit("profile data"))?;
        Ok(())
    }
    pub(super) fn decode(&mut self, bytes: &[u8], files: &[Blob], first: u32) -> Result<Value> {
        if self.remaining < std::mem::size_of::<Value>() {
            return Err(Error::Limit("profile values"));
        }
        let (version, r) = envelope(bytes)?;
        let mut parser = Parser {
            r,
            version,
            files,
            first,
            nodes: vec![],
            ids: vec![],
            slots: MAX_NODES,
        };
        let root = parser.item(0)?;
        parser.padding();
        parser.r.finish()?;
        let allowed = self.remaining.min(MAX_OUTPUT);
        let mut budget = Budget(allowed);
        let result = parser.expand(root, 0, &mut budget);
        self.remaining -= allowed - budget.0;
        result
    }
}

fn envelope(bytes: &[u8]) -> Result<(u64, Cursor<'_>)> {
    let mut r = Cursor(bytes);
    if r.byte()? != 0xff {
        return Err(Error::Invalid("Blink version tag"));
    }
    let blink = r.var()?;
    if blink > 21 {
        return Err(Error::Unsupported("Blink version"));
    }
    if blink == 21 {
        if r.byte()? != 0xfe {
            return Err(Error::Invalid("Blink trailer tag"));
        }
        let offset = u64::from_be_bytes(r.array()?);
        let size = u32::from_be_bytes(r.array()?) as usize;
        if offset != 0 || size != 0 {
            if size == 0 || offset.checked_add(size as u64) != Some(bytes.len() as u64) {
                return Err(Error::Invalid("Blink trailer range"));
            }
            let n =
                r.0.len()
                    .checked_sub(size)
                    .ok_or(Error::Invalid("Blink trailer"))?;
            r = Cursor(r.take(n)?);
        }
    }
    let version = if blink >= 16 {
        if r.byte()? != 0xff {
            return Err(Error::Invalid("V8 version tag"));
        }
        r.var()?
    } else {
        blink
    };
    if !(9..=16).contains(&version) {
        return Err(Error::Unsupported("V8 version"));
    }
    Ok((version, r))
}

enum Node<'a> {
    Pending,
    Leaf(Value),
    Blob(u32, &'a Blob),
    Buffer(&'a [u8]),
    View(Option<u8>, &'a [u8]),
    Object(Vec<(String, usize)>),
    Array(Vec<usize>),
    Map(Vec<(usize, usize)>),
    Set(Vec<usize>),
}

struct Parser<'a> {
    r: Cursor<'a>,
    files: &'a [Blob],
    first: u32,
    version: u64,
    nodes: Vec<Node<'a>>,
    ids: Vec<usize>,
    slots: usize,
}

struct Budget(usize);
impl Budget {
    fn charge(&mut self, n: usize) -> Result<()> {
        self.0 = self
            .0
            .checked_sub(n)
            .ok_or(Error::Limit("structured value size"))?;
        Ok(())
    }
}

impl<'a> Parser<'a> {
    fn padding(&mut self) {
        while self.r.0.first() == Some(&0) {
            self.r.0 = &self.r.0[1..];
        }
    }

    fn peek(&mut self) -> Result<u8> {
        self.padding();
        self.r
            .0
            .first()
            .copied()
            .ok_or(Error::Invalid("missing V8 tag"))
    }

    fn tag(&mut self) -> Result<u8> {
        loop {
            self.padding();
            let tag = self.r.byte()?;
            if tag != b'?' {
                return Ok(tag);
            }
            self.r.var()?; // legacy object-count hint
        }
    }

    fn check(&mut self, count: usize) -> Result<()> {
        if self.r.len()? != count {
            return Err(Error::Invalid("V8 count"));
        }
        Ok(())
    }

    fn node(&mut self, node: Node<'a>, object: bool) -> Result<usize> {
        let i = self.nodes.len();
        if i >= MAX_NODES {
            return Err(Error::Limit("V8 nodes"));
        }
        self.nodes.push(node);
        if object {
            self.ids.push(i);
        }
        Ok(i)
    }

    fn item(&mut self, depth: u8) -> Result<usize> {
        if depth > MAX_DEPTH {
            return Err(Error::Limit("V8 nesting"));
        }
        let tag = self.tag()?;
        let i = match tag {
            b'^' => {
                let id = self.r.len()?;
                let &i = self.ids.get(id).ok_or(Error::Invalid("V8 reference"))?;
                if matches!(self.nodes[i], Node::Pending) {
                    return Err(Error::Unsupported("cyclic structured value"));
                }
                i
            }
            b'o' | b'A' | b'a' | b';' | b'\'' => {
                let i = self.node(Node::Pending, true)?;
                let node = self.container(tag, depth + 1)?;
                self.nodes[i] = node;
                i
            }
            b'B' | b'C' | b'~' => {
                let len = self.r.len()?;
                if tag == b'~' && self.r.len()? < len {
                    return Err(Error::Invalid("resizable buffer length"));
                }
                let data = self.r.take(len)?;
                self.node(Node::Buffer(data), true)?
            }
            b'D' => {
                let date = Value::Date(f64::from_le_bytes(self.r.array()?));
                self.node(Node::Leaf(date), true)?
            }
            b'\\' => {
                let host = self.r.byte()?;
                self.host_object(host)?
            }
            b'i' | b'e' if self.version < 13 => self.host_object(tag)?,
            _ => {
                let value = self.scalar(tag)?;
                self.node(Node::Leaf(value), false)?
            }
        };
        if let Node::Buffer(data) = self.nodes[i] {
            self.padding();
            if self.r.0.first() == Some(&b'V') {
                self.r.byte()?;
                return self.view(data);
            }
        }
        Ok(i)
    }

    fn host_object(&mut self, tag: u8) -> Result<usize> {
        // A File is also a Blob in host/idb.js.
        if !matches!(tag, b'i' | b'e') {
            return Err(Error::Unsupported("Blink host object"));
        }
        let index = self.r.len()?;
        let f = self
            .files
            .get(index)
            .ok_or(Error::Invalid("missing indexed blob"))?;
        let obj = u32::try_from(index)
            .ok()
            .and_then(|n| self.first.checked_add(n))
            .ok_or(Error::Limit("blob index"))?;
        self.node(Node::Blob(obj, f), true)
    }

    fn view(&mut self, data: &'a [u8]) -> Result<usize> {
        let (kind, width) = match self.r.var()? {
            code if code <= 255 => match code as u8 {
                b'B' => (None, 1),
                b'b' => (Some(1), 1),
                b'C' => (Some(2), 1),
                b'w' => (Some(3), 2),
                b'W' => (Some(4), 2),
                b'd' => (Some(5), 4),
                b'D' => (Some(6), 4),
                b'f' => (Some(7), 4),
                b'F' => (Some(8), 8),
                b'q' => (Some(9), 8),
                b'Q' => (Some(10), 8),
                b'?' => (Some(11), 1),
                _ => return Err(Error::Unsupported("typed view")),
            },
            _ => return Err(Error::Invalid("typed view tag")),
        };
        let offset = self.r.len()?;
        let n = self.r.len()?;
        if self.version >= 14 && self.r.var()? & !3 != 0 {
            return Err(Error::Unsupported("typed view flags"));
        }
        if offset % width != 0 || n % width != 0 {
            return Err(Error::Invalid("typed view alignment"));
        }
        let mut buffer = Cursor(data);
        buffer.take(offset)?;
        self.node(Node::View(kind, buffer.take(n)?), true)
    }

    fn scalar(&mut self, tag: u8) -> Result<Value> {
        let value = match tag {
            b'_' => Value::Undef,
            b'0' => Value::Null,
            b'T' | b'F' => Value::Bool(tag == b'T'),
            b'I' | b'U' => {
                let n = u32::try_from(self.r.var()?).map_err(|_| Error::Invalid("V8 integer"))?;
                if tag == b'I' {
                    Value::Num((((n >> 1) as i32) ^ -((n & 1) as i32)) as f64)
                } else {
                    Value::Num(n as f64)
                }
            }
            b'N' => Value::Num(f64::from_le_bytes(self.r.array()?)),
            b'Z' => Value::Big(bigint(&mut self.r)?),
            b'"' => Value::Str(self.r.bytes()?.iter().copied().map(char::from).collect()),
            b'c' => Value::Str(utf16(self.r.bytes()?, u16::from_le_bytes)?),
            b'S' => Value::Str(
                std::str::from_utf8(self.r.bytes()?)
                    .map_err(|_| Error::Invalid("V8 UTF-8"))?
                    .to_owned(),
            ),
            _ => return Err(Error::Unsupported("structured value tag")),
        };
        Ok(value)
    }

    fn properties(&mut self, end: u8, depth: u8) -> Result<Vec<(String, usize)>> {
        let mut out = vec![];
        while self.peek()? != end {
            let tag = self.tag()?;
            let key = match self.scalar(tag)? {
                Value::Str(s) => s,
                Value::Num(n) if n.fract() == 0. && n >= 0. && n < u32::MAX as f64 => n.to_string(),
                _ => return Err(Error::Invalid("V8 property key")),
            };
            out.push((key, self.item(depth)?));
            if out.len() > MAX_NODES {
                return Err(Error::Limit("V8 property count"));
            }
        }
        self.r.byte()?;
        self.check(out.len())?;
        Ok(out)
    }

    fn container(&mut self, tag: u8, depth: u8) -> Result<Node<'a>> {
        match tag {
            b'o' => Ok(Node::Object(self.properties(b'{', depth)?)),
            b'A' | b'a' => {
                let n = self.r.len()?;
                self.slots = self
                    .slots
                    .checked_sub(n)
                    .ok_or(Error::Limit("array length"))?;
                let mut values = vec![];
                let end = if tag == b'A' {
                    for _ in 0..n {
                        if self.peek()? == b'-' {
                            self.r.byte()?;
                            values.push(self.node(Node::Leaf(Value::Undef), false)?);
                        } else {
                            values.push(self.item(depth)?);
                        }
                    }
                    b'$'
                } else {
                    let undef = self.node(Node::Leaf(Value::Undef), false)?;
                    values.resize(n, undef);
                    b'@'
                };
                // The web encoding only includes indexed array elements.
                for (key, value) in self.properties(end, depth)? {
                    if let Ok(index) = key.parse::<usize>() {
                        if key == index.to_string() && index < n {
                            values[index] = value;
                        }
                    }
                }
                self.check(n)?;
                Ok(Node::Array(values))
            }
            b';' => {
                let mut pairs = vec![];
                while self.peek()? != b':' {
                    pairs.push((self.item(depth)?, self.item(depth)?));
                    if pairs.len() > MAX_NODES {
                        return Err(Error::Limit("map size"));
                    }
                }
                self.r.byte()?;
                self.check(pairs.len() * 2)?;
                Ok(Node::Map(pairs))
            }
            b'\'' => {
                let mut items = vec![];
                while self.peek()? != b',' {
                    items.push(self.item(depth)?);
                    if items.len() > MAX_NODES {
                        return Err(Error::Limit("set size"));
                    }
                }
                self.r.byte()?;
                self.check(items.len())?;
                Ok(Node::Set(items))
            }
            _ => Err(Error::Invalid("V8 container")),
        }
    }

    fn expand(&self, id: usize, depth: u8, budget: &mut Budget) -> Result<Value> {
        if depth > MAX_DEPTH {
            return Err(Error::Limit("reference nesting"));
        }
        budget.charge(std::mem::size_of::<Value>())?;
        let value = match &self.nodes[id] {
            Node::Pending => return Err(Error::Invalid("unfinished V8 object")),
            Node::Blob(obj, f) => {
                budget.charge(f.mime.len())?;
                Value::Blob {
                    obj: *obj,
                    size: f.size as f64,
                    mime: f.mime.clone(),
                }
            }
            Node::Leaf(v) => {
                match v {
                    Value::Big(s) | Value::Str(s) => budget.charge(s.len())?,
                    _ => {}
                }
                v.clone()
            }
            Node::Buffer(data) => {
                budget.charge(data.len())?;
                Value::Typed(0, data.to_vec())
            }
            Node::View(kind, data) => {
                budget.charge(data.len())?;
                match kind {
                    None => Value::Bytes(data.to_vec()),
                    Some(k) => Value::Typed(*k, data.to_vec()),
                }
            }
            Node::Array(ids) | Node::Set(ids) => {
                let mut items = vec![];
                for &i in ids {
                    items.push(self.expand(i, depth + 1, budget)?);
                }
                if matches!(self.nodes[id], Node::Array(_)) {
                    Value::Arr(items)
                } else {
                    Value::Set(items)
                }
            }
            Node::Map(pairs) => {
                let mut map = vec![];
                for &(k, v) in pairs {
                    map.push((
                        self.expand(k, depth + 1, budget)?,
                        self.expand(v, depth + 1, budget)?,
                    ));
                }
                Value::Map(map)
            }
            Node::Object(pairs) => {
                let mut fields = vec![];
                for (key, i) in pairs {
                    budget.charge(std::mem::size_of::<String>() + key.len())?;
                    fields.push((key.clone(), self.expand(*i, depth + 1, budget)?));
                }
                Value::Obj(fields)
            }
        };
        Ok(value)
    }
}

// V8 stores a signed magnitude with little-endian 64-bit limbs. Convert to
// decimal in base 10^9, matching String(bigint) used by the web host.
fn bigint(r: &mut Cursor<'_>) -> Result<String> {
    let bits = r.len()?;
    let n = bits >> 1;
    if n > 4096 {
        return Err(Error::Limit("BigInt size"));
    }
    let mut limbs = vec![0u32];
    for &byte in r.take(n)?.iter().rev() {
        let mut carry = u64::from(byte);
        for limb in &mut limbs {
            let val = u64::from(*limb) * 256 + carry;
            *limb = (val % 1_000_000_000) as u32;
            carry = val / 1_000_000_000;
        }
        if carry != 0 {
            limbs.push(carry as u32);
        }
    }
    let high = limbs.pop().unwrap_or_default();
    let mut out = if bits & 1 == 1 && high != 0 {
        format!("-{high}")
    } else {
        high.to_string()
    };
    for limb in limbs.iter().rev() {
        out.push_str(&format!("{limb:09}"));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn value(body: &[u8]) -> Result<Value> {
        let mut data = vec![255, 20, 255, 16];
        data.extend(body);
        Decoder::new().decode(&data, &[], 0)
    }

    #[test]
    fn scalars_and_sparse_indices() {
        assert_eq!(
            value(b"a\x04I\x02I\x07I\x06c\x02\x03\x26@\x02\x04"),
            Ok(Value::Arr(vec![
                Value::Undef,
                Value::Num(-4.),
                Value::Undef,
                Value::Str("☃".into())
            ]))
        );
        assert_eq!(
            value(b"Z\x11\xff\xff\xff\xff\xff\xff\xff\xff"),
            Ok(Value::Big("-18446744073709551615".into()))
        );
        assert_eq!(
            value(b"U\xff\xff\xff\xff\x0f"),
            Ok(Value::Num(u32::MAX as f64))
        );
        assert_eq!(value(b"\"\x02\xc1\xe9"), Ok(Value::Str("Áé".into())));
    }

    #[test]
    fn references_preserve_buffer_and_view_ids() {
        let v = value(b"A\x04B\x04abcdVB\x01\x02\x00^\x01VW\x02\x02\x00^\x02^\x03$\x00\x04");
        let bytes = Value::Bytes(b"bc".to_vec());
        let words = Value::Typed(4, b"cd".to_vec());
        assert_eq!(
            v,
            Ok(Value::Arr(vec![bytes.clone(), words.clone(), bytes, words]))
        );
        assert!(value(b"B\x04abcdVW\x01\x02\x00").is_err());
        assert!(value(b"B\x04abcdVB\x02\x03\x00").is_err());
    }

    #[test]
    fn trailer_and_external_object_indexes() {
        let mut data = vec![255, 21, 254];
        data.extend(20u64.to_be_bytes());
        data.extend(6u32.to_be_bytes());
        data.extend(b"\xff\x10\\i\x00\xa0\x00\x00\x00\x01i");
        let file = Blob {
            path: None,
            size: 0,
            mime: "image/png".into(),
        };
        assert_eq!(
            Decoder::new().decode(&data, &[file], 7),
            Ok(Value::Blob {
                obj: 7,
                size: 0.,
                mime: "image/png".into()
            })
        );
        assert!(Decoder::new().decode(&data, &[], 0).is_err());
        data[10] += 1;
        assert!(envelope(&data).is_err());
    }

    #[test]
    fn invalid_lengths_references_cycles_counts_truncation() {
        for b in [
            b"^\\x00".as_slice(),
            b"A\x01^\x00$\x00\x01",
            b"a\xff\xff\xff\xff\x0f",
            b"o\"\x01aT{\x02",
            b"Z\xff\xff\xff\xff\x0f",
            b"\"\\",
            b"T0",
            b"B\xff\x0f",
        ] {
            assert!(value(b).is_err());
        }
        let wire = b"o\"\x03map;I\x00'TF,\x02:\x02{\x01";
        assert!(value(wire).is_ok());
        for len in 0..wire.len() {
            assert!(value(&wire[..len]).is_err());
        }
    }

    #[test]
    fn one_budget_for_repeated_values_and_origins() {
        let wire = b"\xff\x14\xff\x10\x22\x01a";
        let mut decoder = Decoder {
            remaining: std::mem::size_of::<Value>() + 1,
        };
        assert_eq!(decoder.decode(wire, &[], 0), Ok(Value::Str("a".into())));
        assert!(decoder.decode(wire, &[], 0).is_err());
    }

    #[test]
    fn mutation_corpus_never_assumes_valid_fields() {
        let wire = b"\xff\x14\xff\x10o\x22\x01xA\x02B\x03abcVB\x00\x02\x00^\x02$\x00\x02{\x01";
        assert!(Decoder::new().decode(wire, &[], 0).is_ok());
        for pos in 0..wire.len() {
            for b in 0..=255 {
                let mut changed = *wire;
                changed[pos] = b;
                let _ = Decoder::new().decode(&changed, &[], 0);
            }
        }
    }

    #[test]
    fn malicious_depth_and_expansion_bounded() {
        let wire = [b'A', 1].repeat(500);
        assert!(value(&wire).is_err());
        let mut parser = Parser {
            r: Cursor(b"A\x02B\x03abc^\x01$\x00\x02"),
            version: 16,
            files: &[],
            first: 0,
            nodes: vec![],
            ids: vec![],
            slots: MAX_NODES,
        };
        let root = parser.item(0).unwrap();
        assert!(parser
            .expand(root, 0, &mut Budget(3 * std::mem::size_of::<Value>() + 5))
            .is_err());
    }
}
