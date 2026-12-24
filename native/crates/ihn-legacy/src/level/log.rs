//! Physical log framing is shared by MANIFEST and the write-ahead logs.
//! A record is only exposed when all of its fragments verify.
use super::{checksum, Entries, MAX_BLOCK};
use crate::{bytes::Cursor, report, Error, Result};
use std::io::Read;

const BLOCK: usize = 32768;
const HEADER: usize = 7;

// LevelDB treats a torn write at the current end-of-file as uncommitted.
// An older log, or a full record with a bad checksum, is never a torn tail.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Tail {
    Sealed,
    Writable,
}

pub(super) fn records(
    mut source: impl Read,
    tail: Tail,
    issues: &mut Vec<Error>,
    mut visit: impl FnMut(&[u8]) -> Result<()>,
) -> Result<()> {
    let mut block = Vec::with_capacity(BLOCK);
    let mut pending = None;
    loop {
        block.clear();
        source.by_ref().take(BLOCK as u64).read_to_end(&mut block)?;
        if block.is_empty() {
            break;
        }
        // read_to_end through take() returns a short block only at EOF.
        let final_partial = tail == Tail::Writable && block.len() < BLOCK;
        let mut rest = block.as_slice();
        while rest.len() >= HEADER {
            let mut r = Cursor(rest);
            let crc = r.u32()?;
            let n = usize::from(u16::from_le_bytes(r.array()?));
            let kind = r.byte()?;
            if kind == 0 && n == 0 && crc == 0 && rest.iter().all(|&b| b == 0) {
                rest = &[];
                break;
            }
            let Ok(part) = r.take(n) else {
                let start = block.len() - rest.len();
                if !final_partial || n > BLOCK - start - HEADER {
                    report(issues, Error::Invalid("truncated log record"));
                }
                pending = None;
                rest = &[];
                break;
            };
            let valid = checksum(&rest[6..HEADER + n]) == crc;
            rest = r.0;
            if !valid {
                report(issues, Error::Invalid("log checksum"));
                pending = None;
                continue;
            }
            if matches!(kind, 1 | 2) && pending.take().is_some() {
                report(issues, Error::Invalid("unfinished log chain"));
            }
            let result = match kind {
                1 => visit(part),
                2 => {
                    pending = Some(part.to_vec());
                    Ok(())
                }
                3 | 4 => {
                    let Some(mut full) = pending.take() else {
                        report(issues, Error::Invalid("orphaned log fragment"));
                        continue;
                    };
                    if full.len() + n > MAX_BLOCK {
                        report(issues, Error::Limit("log record"));
                        continue;
                    }
                    full.extend_from_slice(part);
                    if kind == 4 {
                        visit(&full)
                    } else {
                        pending = Some(full);
                        Ok(())
                    }
                }
                _ => {
                    pending = None;
                    Err(Error::Unsupported("log record type"))
                }
            };
            if let Err(e) = result {
                report(issues, e);
            }
        }
        // Zeroes pad the final one to six bytes of a physical block.
        if !final_partial && rest.iter().any(|&b| b != 0) {
            report(issues, Error::Invalid("log trailer"));
            pending = None;
        }
    }
    if tail == Tail::Sealed && pending.is_some() {
        report(issues, Error::Invalid("unfinished log chain"));
    }
    Ok(())
}

pub(super) fn apply(data: &[u8], entries: &mut Entries) -> Result<()> {
    let mut r = Cursor(data);
    let first = r.u64()?;
    let count = u64::from(r.u32()?);
    if first > (1 << 56) - count.max(1) {
        return Err(Error::Invalid("batch sequence"));
    }
    // A corrupt final operation invalidates the entire batch. Validate before
    // publishing any key without allocating an array of untrusted length.
    let op = |r: &mut Cursor<'_>| -> Result<()> {
        match r.byte()? {
            0 => {
                r.bytes()?;
            }
            1 => {
                r.bytes()?;
                r.bytes()?;
            }
            _ => return Err(Error::Invalid("batch operation")),
        }
        Ok(())
    };
    let mut check = r;
    for _ in 0..count {
        op(&mut check)?;
    }
    check.finish()?;
    for seq in first..first + count {
        let kind = r.byte()?;
        let key = r.bytes()?;
        let value = if kind == 1 { Some(r.bytes()?) } else { None };
        entries.put(seq, key, value)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::level::test_util::physical;

    fn read(b: &[u8]) -> (Vec<Vec<u8>>, Vec<Error>) {
        let mut values = vec![];
        let mut issues = vec![];
        records(b, Tail::Writable, &mut issues, |v| {
            values.push(v.to_vec());
            Ok(())
        })
        .unwrap();
        (values, issues)
    }

    #[test]
    fn split_record_and_padding() {
        for gap in 0..=6 {
            let mut data = physical(1, &vec![7; BLOCK - HEADER - gap]);
            data.resize(BLOCK, 0);
            data.extend(physical(2, &vec![3; BLOCK - HEADER]));
            data.extend(physical(3, &vec![4; BLOCK - HEADER]));
            data.extend(physical(4, b"end"));
            let (records, issues) = read(&data);
            assert!(issues.is_empty());
            assert_eq!(records.len(), 2);
            assert_eq!(records[1].len(), 2 * (BLOCK - HEADER) + 3);
            assert!(records[1].ends_with(b"end"));
        }
    }

    #[test]
    fn partial_corrupt_and_orphan_records_never_leak() {
        let mut bad = physical(3, b"missing");
        bad[0] ^= 1;
        let data = [
            physical(2, b"start"),
            bad,
            physical(4, b"orphan"),
            physical(1, b"safe"),
            physical(2, b"torn"),
        ]
        .concat();
        let (records, issues) = read(&data);
        assert_eq!(records, [b"safe"]);
        assert!(issues.contains(&Error::Invalid("log checksum")));
        for n in 0..data.len() {
            let (records, _) = read(&data[..n]);
            assert!(records.is_empty() || records == [b"safe"]);
        }
    }

    #[test]
    fn only_a_cut_at_the_current_end_is_ignored() {
        let good = physical(1, b"committed");
        let body = physical(1, b"trailing");
        for cut in 1..body.len() {
            let bytes = [good.as_slice(), &body[..cut]].concat();
            let (values, issues) = read(&bytes);
            assert!(issues.is_empty(), "offset {cut}");
            assert_eq!(values, [b"committed"]);
            let mut older = vec![];
            records(&bytes[..], Tail::Sealed, &mut older, |_| Ok(())).unwrap();
            assert!(!older.is_empty());
        }
        let mut chain = physical(2, &vec![1; BLOCK - HEADER]);
        chain.extend(physical(3, &vec![2; BLOCK - HEADER]));
        assert_eq!(read(&chain), (vec![], vec![]));
        let mut issues = vec![];
        records(&chain[..], Tail::Sealed, &mut issues, |_| Ok(())).unwrap();
        assert_eq!(issues, [Error::Invalid("unfinished log chain")]);
        chain.extend(physical(1, b"new"));
        assert!(!read(&chain).1.is_empty());
        let mut corrupt = good;
        corrupt[0] ^= 1;
        assert_eq!(read(&corrupt).1, [Error::Invalid("log checksum")]);
        let mut corrupt = vec![0; BLOCK];
        corrupt[4..6].copy_from_slice(&u16::MAX.to_le_bytes());
        corrupt.extend(physical(1, b"valid later"));
        let (values, issues) = read(&corrupt);
        assert_eq!(values, [b"valid later"]);
        assert_eq!(issues, [Error::Invalid("truncated log record")]);
    }

    #[test]
    fn write_batch_validation_is_atomic() {
        let mut entries = Entries::default();
        let mut data = 7u64.to_le_bytes().to_vec();
        data.extend_from_slice(&2u32.to_le_bytes());
        data.extend_from_slice(b"\x01\x01a\x01b\x00\x01c");
        for n in 0..data.len() {
            assert!(apply(&data[..n], &mut entries).is_err());
            assert!(entries.rows.is_empty());
        }
        apply(&data, &mut entries).unwrap();
        assert_eq!(
            entries.rows[b"a".as_slice()].1.as_deref(),
            Some(b"b".as_slice())
        );
        assert_eq!(entries.rows[b"c".as_slice()], (8, None));
    }
}
