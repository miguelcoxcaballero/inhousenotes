//! Recover SQLite commits from a cold WAL without letting SQLite attach
//! to the original database, touch its shared memory or checkpoint it.
//! See https://sqlite.org/fileformat2.html#walformat .
use crate::{regular, Error, Result};
use rusqlite::Connection;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

// Bound both the frame index and the temporary deserialized database.
// A database with no pending WAL does not require an in-memory copy.
const MAX_WAL: u64 = 256 * 1024 * 1024;
const MAX_IMAGE: usize = 64 * 1024 * 1024;
const BAD: Error = Error::Invalid("IndexedDB SQLite WAL");

fn word(bytes: &[u8]) -> u32 {
    u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

#[derive(Default, Copy, Clone, PartialEq, Eq)]
struct Sum(u32, u32);

impl Sum {
    fn stored(bytes: &[u8]) -> Self {
        Self(word(bytes), word(&bytes[4..]))
    }
    fn add(&mut self, bytes: &[u8], big_endian: bool) {
        let read = |b: &[u8]| {
            if big_endian {
                word(b)
            } else {
                word(b).swap_bytes()
            }
        };
        for pair in bytes.chunks_exact(8) {
            self.0 = self.0.wrapping_add(read(pair)).wrapping_add(self.1);
            self.1 = self.1.wrapping_add(read(&pair[4..])).wrapping_add(self.0);
        }
    }
}

fn page_size(header: &[u8]) -> usize {
    match u16::from_be_bytes([header[16], header[17]]) {
        1 => 65536,
        n => n as usize,
    }
}

pub(super) fn recover(
    path: &Path,
    sidecar: &Path,
    main: &[u8; 28],
) -> Result<Option<(Connection, u32)>> {
    let mut wal = match regular(sidecar) {
        Ok(f) => f,
        Err(Error::Io(std::io::ErrorKind::NotFound)) => return Ok(None),
        Err(e) => return Err(e),
    };
    let len = wal.metadata()?.len();
    if len == 0 {
        return Ok(None);
    }
    if len > MAX_WAL {
        return Err(Error::Limit("SQLite WAL length"));
    }
    let mut header = [0; 32];
    wal.read_exact(&mut header)?;
    let big_endian = match word(&header) {
        0x377f0682 => false,
        0x377f0683 => true,
        _ => return Err(BAD),
    };
    let page = word(&header[8..]) as usize;
    if word(&header[4..]) != 3_007_000
        || !(512..=65_536).contains(&page)
        || !page.is_power_of_two()
        || page_size(main) != page
        || main[18..20] != [2, 2]
    {
        return Err(BAD);
    }
    let mut sum = Sum::default();
    sum.add(&header[..24], big_endian);
    if sum != Sum::stored(&header[24..]) {
        return Err(BAD);
    }

    // A restart reuses the WAL file with new salts and can leave old
    // frames after the new end. Only a full, checksummed frame carrying
    // a non-zero database size commits the preceding frames.
    let mut latest = None;
    let mut frames = Vec::new();
    let mut content = vec![0; page];
    let frame_size = 24 + page as u64;
    let mut offset = 32u64;
    while offset + frame_size <= len {
        let mut frame = [0; 24];
        wal.read_exact(&mut frame)?;
        if frame[8..16] != header[16..24] {
            break;
        }
        let number = word(&frame);
        if number == 0 || number == u32::MAX {
            return Err(BAD);
        }
        wal.read_exact(&mut content)?;
        sum.add(&frame[..8], big_endian);
        sum.add(&content, big_endian);
        if sum != Sum::stored(&frame[16..]) {
            return Err(BAD);
        }
        frames.push((number as usize, offset + 24));
        let n = word(&frame[4..]) as usize;
        if n != 0 {
            latest = Some((frames.len(), n));
        }
        offset += frame_size;
    }
    let Some((committed, pages)) = latest else {
        return Ok(None);
    };
    let size = pages
        .checked_mul(page)
        .filter(|n| *n <= MAX_IMAGE)
        .ok_or(Error::Limit("SQLite WAL image"))?;
    let mut offsets = vec![None; pages];
    for &(number, pos) in &frames[..committed] {
        if let Some(slot) = offsets.get_mut(number - 1) {
            *slot = Some(pos);
        }
    }

    let mut original = regular(path)?;
    let mut image = vec![0; size];
    for (n, (dest, frame)) in image.chunks_exact_mut(page).zip(offsets).enumerate() {
        if let Some(pos) = frame {
            wal.seek(SeekFrom::Start(pos))?;
            wal.read_exact(dest)?;
        } else {
            original.seek(SeekFrom::Start((n * page) as u64))?;
            original.read_exact(dest)?;
        }
    }
    // SQLITE_DESERIALIZE_READONLY works on a rollback-mode image. The
    // current commit is already applied to this private copy. Nothing in
    // the real header, WAL or -shm is modified.
    if &image[..16] != b"SQLite format 3\0"
        || page_size(&image) != page
        || image[18..20] != [2, 2]
        || word(&image[28..]) as usize != pages
    {
        return Err(BAD);
    }
    image[18..20].fill(1);
    let counter = word(&image[24..]);
    let mut db = Connection::open_in_memory()?;
    db.deserialize_read_exact("main", image.as_slice(), size, true)?;
    Ok(Some((db, counter)))
}
