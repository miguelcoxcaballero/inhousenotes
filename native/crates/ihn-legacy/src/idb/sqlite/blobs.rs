//! SQLite stores new blobs inline, with large data split into ordered
//! chunks. Migrated LevelDB files can remain next to the SQLite file.
use super::v8::Decoder;
use crate::{directory, regular, Blob, Error, Result};
use rusqlite::Connection;
use std::collections::BTreeMap;
use std::path::Path;

type Objects = (Vec<Blob>, BTreeMap<usize, Vec<u8>>);

pub(super) fn read(
    db: &Connection,
    path: &Path,
    record: i64,
    decoder: &mut Decoder,
) -> Result<Objects> {
    let mut files = Vec::new();
    let mut inline = BTreeMap::new();
    let mut st = db.prepare_cached(
        "SELECT b.row_id,b.object_type,b.mime_type,b.size_bytes,b.bytes
         FROM blob_references r LEFT JOIN blobs b ON b.row_id=r.blob_row_id
         WHERE r.record_row_id=?1 ORDER BY r.blob_row_id",
    )?;
    let mut rows = st.query([record])?;
    while let Some(row) = rows.next()? {
        if files.len() >= 65_536 {
            return Err(Error::Limit("blob count"));
        }
        let id: i64 = row.get(0)?;
        if id <= 0 || !matches!(row.get::<_, i64>(1)?, 0 | 1) {
            return Err(Error::Unsupported("external object type"));
        }
        let mime: String = row.get(2)?;
        decoder.reserve(96 + mime.len())?;
        let size: u64 = row.get(3)?;
        let file = if let Some(mut bytes) = row.get::<_, Option<Vec<u8>>>(4)? {
            let len = usize::try_from(size).map_err(|_| Error::Limit("SQLite blob length"))?;
            decoder.reserve(len)?;
            if bytes.len() > len {
                return Err(Error::Invalid("SQLite blob size"));
            }
            let mut chunks=db.prepare_cached(
                "SELECT chunk_index,bytes FROM overflow_blob_chunks WHERE blob_row_id=?1 ORDER BY chunk_index")?;
            let mut data = chunks.query([id])?;
            let mut expected = 1i64;
            while let Some(chunk) = data.next()? {
                if chunk.get::<_, i64>(0)? != expected {
                    return Err(Error::Invalid("SQLite blob chunk order"));
                }
                let more: Vec<u8> = chunk.get(1)?;
                if more.is_empty() || more.len() > len - bytes.len() {
                    return Err(Error::Invalid("SQLite blob chunk size"));
                }
                bytes.extend_from_slice(&more);
                expected += 1;
            }
            if bytes.len() != len {
                return Err(Error::Invalid("SQLite blob length"));
            }
            if len != 0 {
                inline.insert(files.len(), bytes);
            }
            None
        } else if size == 0 {
            None
        } else {
            let filename = path
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or(Error::Invalid("SQLite file name"))?;
            let dir = path.with_file_name(format!("{filename}_"));
            let file = dir.join(format!("{id:x}"));
            if !directory(&dir)? || regular(&file)?.metadata()?.len() != size {
                return Err(Error::Invalid("legacy SQLite blob size"));
            }
            Some(file)
        };
        files.push(Blob {
            path: file,
            size,
            mime,
        });
    }
    Ok((files, inline))
}
