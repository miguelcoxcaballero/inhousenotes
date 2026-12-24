//! Read data blocks via the SSTable index. A broken block does not hide
//! verifiable records from the following blocks.
use super::{checksum, uncompress, Entries, MAX_BLOCK};
use crate::{bytes::Cursor, report, Error, Result};
use std::io::{Read, Seek, SeekFrom};

const MAGIC: u64 = 0xdb4775248b80fb57;
const FOOTER: u64 = 48;
const TRAILER: u64 = 5;

#[derive(Clone, Copy)]
struct Handle {
    offset: u64,
    size: u64,
}

impl Handle {
    fn parse(r: &mut Cursor<'_>) -> Result<Self> {
        Ok(Self {
            offset: r.var()?,
            size: r.var()?,
        })
    }

    fn end(self) -> Result<u64> {
        self.offset
            .checked_add(self.size)
            .and_then(|n| n.checked_add(TRAILER))
            .ok_or(Error::Invalid("block extent"))
    }

    fn read(self, file: &mut (impl Read + Seek), end: u64) -> Result<Vec<u8>> {
        if self.size > MAX_BLOCK as u64 || self.end()? > end {
            return Err(Error::Invalid("block extent"));
        }
        let len = self.size as usize;
        file.seek(SeekFrom::Start(self.offset))?;
        let mut bytes = vec![0; len + TRAILER as usize];
        file.read_exact(&mut bytes)?;
        if checksum(&bytes[..=len]) != Cursor(&bytes[len + 1..]).u32()? {
            return Err(Error::Invalid("table checksum"));
        }
        let compression = bytes[len];
        bytes.truncate(len);
        match compression {
            0 => Ok(bytes),
            1 => uncompress(&bytes),
            _ => Err(Error::Unsupported("table compression")),
        }
    }
}

/// Each key shares a prefix with the preceding key. Restart offsets point
/// to entries with no shared prefix, and are validated while streaming.
fn block(data: &[u8], mut visit: impl FnMut(&[u8], &[u8]) -> Result<()>) -> Result<()> {
    let bad = Error::Invalid("table restart array");
    let (main, tail) = data
        .split_at_checked(data.len().saturating_sub(4))
        .ok_or(bad)?;
    let count = Cursor(tail).u32()? as usize;
    if count == 0 || count > main.len() / 4 {
        return Err(bad);
    }
    let (records, offsets) = main.split_at(main.len() - count * 4);
    let mut offsets = Cursor(offsets);
    let mut next = offsets.u32()? as usize;
    if next != 0 {
        return Err(bad);
    }
    let mut r = Cursor(records);
    let mut key = Vec::new();
    while !r.0.is_empty() {
        let start = records.len() - r.0.len();
        let same = r.len()?;
        let suffix = r.len()?;
        let size = r.len()?;
        if start > next || (start == next && same != 0) {
            return Err(bad);
        }
        if start == next {
            next = if offsets.0.is_empty() {
                records.len()
            } else {
                let pos = offsets.u32()? as usize;
                if pos <= start || pos >= records.len() {
                    return Err(bad);
                }
                pos
            };
        }
        if same > key.len() || suffix > MAX_BLOCK - same {
            return Err(Error::Invalid("table prefix"));
        }
        key.truncate(same);
        key.extend_from_slice(r.take(suffix)?);
        visit(&key, r.take(size)?)?;
    }
    if next != records.len() || !offsets.0.is_empty() {
        return Err(bad);
    }
    Ok(())
}

pub(super) fn read(
    mut file: impl Read + Seek,
    expected: Option<u64>,
    entries: &mut Entries,
    issues: &mut Vec<Error>,
) -> Result<()> {
    let len = file.seek(SeekFrom::End(0))?;
    if expected.is_some_and(|n| n != len) {
        report(issues, Error::Invalid("table length"));
    }
    let end = len
        .checked_sub(FOOTER)
        .ok_or(Error::Invalid("short table"))?;
    file.seek(SeekFrom::Start(end))?;
    let mut footer = [0; FOOTER as usize];
    file.read_exact(&mut footer)?;
    if Cursor(&footer[40..]).u64()? != MAGIC {
        return Err(Error::Invalid("table magic"));
    }
    let mut r = Cursor(&footer[..40]);
    let meta = Handle::parse(&mut r)?;
    let index = Handle::parse(&mut r)?;
    // Filters are irrelevant to a sequential scan. Check the metaindex itself.
    if let Err(e) = meta.read(&mut file, index.offset.min(end)) {
        report(issues, e);
    }
    let index_data = index.read(&mut file, end)?;
    let mut previous_end = 0;
    block(&index_data, |_, value| {
        let mut r = Cursor(value);
        let handle = Handle::parse(&mut r)?;
        r.finish()?;
        if handle.offset < previous_end {
            return Err(Error::Invalid("overlapping table blocks"));
        }
        previous_end = handle.end()?;
        let result = handle.read(&mut file, index.offset).and_then(|body| {
            block(&body, |key, value| {
                let pos = key
                    .len()
                    .checked_sub(8)
                    .ok_or(Error::Invalid("internal key"))?;
                let tag = Cursor(&key[pos..]).u64()?;
                let v = match tag as u8 {
                    0 if value.is_empty() => None,
                    1 => Some(value),
                    _ => return Err(Error::Invalid("table entry kind")),
                };
                entries.put(tag >> 8, &key[..pos], v)
            })
        });
        if let Err(e) = result {
            report(issues, e);
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor as File;

    fn add(out: &mut Vec<u8>, mut body: Vec<u8>, compressed: bool) -> [u8; 2] {
        let start = out.len();
        body.extend([0, 0, 0, 0, 1, 0, 0, 0]);
        if compressed {
            body = snap::raw::Encoder::new().compress_vec(&body).unwrap();
        }
        let size = body.len();
        assert!(start < 128 && size < 128);
        body.push(u8::from(compressed));
        out.extend(&body);
        out.extend(checksum(&body).to_le_bytes());
        [start as u8, size as u8]
    }

    fn fixture() -> Vec<u8> {
        let mut bytes = vec![];
        let mut data = b"\x00\x09\x01x".to_vec();
        data.extend(0x301u64.to_le_bytes());
        data.push(b'a');
        data.extend([1, 8, 1]);
        data.extend(0x101u64.to_le_bytes());
        data.push(b'b');
        let a = add(&mut bytes, data, true);
        let mut deletion = b"\x00\x09\x00y".to_vec();
        deletion.extend(0x400u64.to_le_bytes());
        let b = add(&mut bytes, deletion, false);
        let meta = add(&mut bytes, vec![], false);
        let idx = add(
            &mut bytes,
            [&b"\0\x01\x02x"[..], &a, b"\0\x01\x02y", &b].concat(),
            false,
        );
        bytes.extend(meta);
        bytes.extend(idx);
        bytes.extend([0; 36]);
        bytes.extend(MAGIC.to_le_bytes());
        bytes
    }

    #[test]
    fn compressed_prefix_versions_and_delete() {
        let mut entries = Entries::default();
        let mut issues = vec![];
        read(File::new(fixture()), None, &mut entries, &mut issues).unwrap();
        assert!(issues.is_empty());
        assert_eq!(entries.rows[b"x".as_slice()], (3, Some(vec![b'a'])));
        assert_eq!(entries.rows[b"y".as_slice()], (4, None));
    }

    #[test]
    fn damaged_data_block_is_skipped_independently() {
        let mut bytes = fixture();
        bytes[0] ^= 1;
        let mut entries = Entries::default();
        let mut issues = vec![];
        read(File::new(&bytes), None, &mut entries, &mut issues).unwrap();
        assert_eq!(issues, [Error::Invalid("table checksum")]);
        assert!(!entries.rows.contains_key(b"x".as_slice()));
        assert_eq!(entries.rows[b"y".as_slice()], (4, None));
        for n in 0..bytes.len() {
            assert!(read(File::new(&bytes[..n]), None, &mut entries, &mut issues).is_err());
        }
    }

    #[test]
    fn rejects_bogus_lengths_before_allocating() {
        let body = [0, 0, 0, 0, 255, 255, 255, 255];
        assert!(block(&body, |_, _| Ok(())).is_err());
        assert!(Handle {
            offset: u64::MAX,
            size: 100
        }
        .end()
        .is_err());
        assert!(uncompress(&[255, 255, 255, 255, 15]).is_err());
    }
}
