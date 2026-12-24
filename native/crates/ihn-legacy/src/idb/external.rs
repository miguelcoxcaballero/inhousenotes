//! BlobEntry values describe the external objects of one structured value.
//! Large Blink values may themselves live in the last blob.
use super::key;
use crate::{bytes::Cursor, directory, level, regular, Blob, Error, Result};
use std::borrow::Cow;
use std::io::Read;
use std::path::{Path, PathBuf};

const MAX_WRAPPED: u64 = 64 * 1024 * 1024;

fn location(base: &Path, db: u64, id: u64, size: u64) -> Result<Option<PathBuf>> {
    if id == 0 || id > i64::MAX as u64 {
        return Err(Error::Invalid("blob number"));
    }
    if size == 0 {
        return Ok(None);
    }
    let db_dir = base.join(format!("{db:x}"));
    let shard = db_dir.join(format!("{:02x}", (id >> 8) & 255));
    if !directory(base)? || !directory(&db_dir)? || !directory(&shard)? {
        return Err(Error::Invalid("missing blob directory"));
    }
    let file = shard.join(format!("{id:x}"));
    if regular(&file)?.metadata()?.len() != size {
        return Err(Error::Invalid("blob size"));
    }
    Ok(Some(file))
}

pub(super) fn blobs(base: &Path, db: u64, data: &[u8], schema: u64) -> Result<Vec<Blob>> {
    let mut r = Cursor(data);
    let mut blobs = vec![];
    while !r.0.is_empty() {
        let kind = r.byte()?;
        if kind > 1 {
            return Err(Error::Unsupported("external object type"));
        }
        let id = r.var()?;
        let mime = key::sized(&mut r)?;
        if schema < 4 && kind == 1 {
            return Err(Error::Unsupported("old File metadata"));
        }
        let size = r.var()?;
        if kind == 1 {
            key::sized(&mut r)?; // file name
            r.var()?; // last modified, microseconds since the Windows epoch
        }
        let path = location(base, db, id, size)?;
        if blobs.len() >= 65_536 {
            return Err(Error::Limit("blob count"));
        }
        blobs.push(Blob { path, size, mime });
    }
    Ok(blobs)
}

/// Chromium uses pseudo-version 17 for wrapping, distinct from a normal
/// Blink 17 header (whose following byte would be the V8 version tag).
pub(super) fn unwrap<'a>(bytes: &'a [u8], blobs: &mut Vec<Blob>) -> Result<Cow<'a, [u8]>> {
    let body = if let Some(header) = bytes.strip_prefix(&[0xff, 17, 1]) {
        let mut r = Cursor(header);
        let size = r.var()?;
        let index = r.len()?;
        r.finish()?;
        let blob = blobs.pop().ok_or(Error::Invalid("missing value wrapper"))?;
        if index != blobs.len() || size != blob.size {
            return Err(Error::Invalid("value wrapper descriptor"));
        }
        if size > MAX_WRAPPED {
            return Err(Error::Limit("value wrapper"));
        }
        let path = blob.path.ok_or(Error::Invalid("empty value wrapper"))?;
        let mut data = Vec::new();
        regular(&path)?.take(size + 1).read_to_end(&mut data)?;
        if data.len() as u64 != size {
            return Err(Error::Invalid("short value wrapper"));
        }
        Cow::Owned(data)
    } else {
        Cow::Borrowed(bytes)
    };
    if let Some(compressed) = body.strip_prefix(&[0xff, 17, 2]) {
        return Ok(Cow::Owned(level::uncompress(compressed)?));
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn empty_blob_needs_no_file() {
        let mut list = blobs(Path::new("not-there"), 1, &[0, 2, 0, 0], 5).unwrap();
        assert_eq!(list.len(), 1);
        assert!(list[0].path.is_none());
        assert!(unwrap(&[0xff, 17, 1, 1, 0], &mut list).is_err());
    }

    #[test]
    fn bounded_inline_snappy_and_missing_wrapper() {
        let data = b"an encoded value";
        let mut bytes = vec![0xff, 17, 2];
        bytes.extend(snap::raw::Encoder::new().compress_vec(data).unwrap());
        assert_eq!(unwrap(&bytes, &mut vec![]).unwrap().as_ref(), data);
        assert!(unwrap(&[0xff, 17, 1, 1, 0], &mut vec![]).is_err());
    }
}
