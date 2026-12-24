//! Bounded cursors. No input-controlled lengths are used without a remaining-data check.
use crate::{Error, Result};

#[derive(Clone, Copy)]
pub(super) struct Cursor<'a>(pub &'a [u8]);

impl<'a> Cursor<'a> {
    pub fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let (part, rest) = self
            .0
            .split_at_checked(n)
            .ok_or(Error::Invalid("truncated field"))?;
        self.0 = rest;
        Ok(part)
    }

    pub fn array<const N: usize>(&mut self) -> Result<[u8; N]> {
        self.take(N)?
            .try_into()
            .map_err(|_| Error::Invalid("field width"))
    }

    pub fn byte(&mut self) -> Result<u8> {
        Ok(self.array::<1>()?[0])
    }
    pub fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.array()?))
    }
    pub fn u64(&mut self) -> Result<u64> {
        Ok(u64::from_le_bytes(self.array()?))
    }

    pub fn var(&mut self) -> Result<u64> {
        let mut out = 0;
        for shift in (0..64).step_by(7) {
            let b = self.byte()?;
            if shift == 63 && b > 1 {
                return Err(Error::Invalid("varint overflow"));
            }
            out |= u64::from(b & 0x7f) << shift;
            if b & 0x80 == 0 {
                return Ok(out);
            }
        }
        Err(Error::Invalid("unfinished varint"))
    }

    pub fn len(&mut self) -> Result<usize> {
        usize::try_from(self.var()?).map_err(|_| Error::Limit("field length"))
    }

    pub fn bytes(&mut self) -> Result<&'a [u8]> {
        let n = self.len()?;
        self.take(n)
    }

    pub fn finish(self) -> Result<()> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(Error::Invalid("trailing bytes"))
        }
    }
}

pub(super) fn utf16(data: &[u8], decode: fn([u8; 2]) -> u16) -> Result<String> {
    let chunks = data.chunks_exact(2);
    if !chunks.remainder().is_empty() {
        return Err(Error::Invalid("odd UTF-16 length"));
    }
    // JS strings can legally contain unpaired surrogates. TextEncoder, used
    // by host/idb.js, replaces each such code unit during UTF-8 conversion.
    Ok(char::decode_utf16(chunks.map(|p| decode([p[0], p[1]])))
        .map(|unit| unit.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_overflow_and_truncation() {
        assert_eq!(Cursor(&[0x80, 1]).var(), Ok(128));
        let mut max = [255; 10];
        max[9] = 1;
        assert_eq!(Cursor(&max).var(), Ok(u64::MAX));
        max[9] = 2;
        assert!(Cursor(&max).var().is_err());
        assert!(Cursor(&[0x80]).var().is_err());
        assert!(Cursor(&[3, 1]).bytes().is_err());
    }
}
