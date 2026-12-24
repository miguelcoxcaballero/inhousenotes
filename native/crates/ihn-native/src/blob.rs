//! Blobs and the object table behind the u32 handles of the ABI (`host.hold` / `host.obj` in `host/entry.js`).
//!
//! A [`Blob`] is an immutable list of parts, each a range of shared memory or of a file, so slicing and joining copy
//! nothing and a downloaded PDF never enters memory unless someone reads it. Files disappear with their last user.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

/// A file that blobs point into.
#[derive(Debug)]
pub struct BlobFile {
    pub path: PathBuf,
    /// Delete the file when the last blob that uses it goes away: temporary files always, a stored blob once its last
    /// record was deleted.
    reap: AtomicBool,
}

impl BlobFile {
    /// A file owned by its blobs.
    pub fn temp(path: PathBuf) -> Arc<BlobFile> { Arc::new(BlobFile { path, reap: AtomicBool::new(true) }) }
    /// A file owned by the store.
    pub fn stored(path: PathBuf) -> Arc<BlobFile> { Arc::new(BlobFile { path, reap: AtomicBool::new(false) }) }
    /// Owned by its blobs: nobody else writes it or expects it to stay.
    pub fn is_temp(&self) -> bool { self.reap.load(Ordering::Acquire) }
    pub fn reap(&self) { self.reap.store(true, Ordering::Release) }
}

impl Drop for BlobFile {
    fn drop(&mut self) {
        if self.reap.load(Ordering::Acquire) {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

#[derive(Clone, Debug)]
enum Part {
    Mem(Arc<Vec<u8>>, usize, usize),
    File(Arc<BlobFile>, u64, u64),
}

impl Part {
    fn len(&self) -> u64 {
        match self {
            Part::Mem(_, _, n) => *n as u64,
            Part::File(_, _, n) => *n,
        }
    }
}

/// One piece of a [`Blob`].
pub enum PartRef<'a> {
    Mem(&'a [u8]),
    /// Path, offset, length.
    File(&'a Path, u64, u64),
}

/// An immutable byte sequence with the facts of a JS `Blob` / `File`.
#[derive(Clone, Debug, Default)]
pub struct Blob {
    parts: Vec<Part>,
    size: u64,
    pub mime: String,
    pub name: String,
    pub modified: f64,
}

impl Blob {
    pub fn mem(bytes: Vec<u8>, mime: &str) -> Blob {
        let n = bytes.len();
        Blob { parts: if n == 0 { vec![] } else { vec![Part::Mem(Arc::new(bytes), 0, n)] }, size: n as u64, mime: norm(mime), ..Default::default() }
    }
    pub fn file(file: Arc<BlobFile>, len: u64, mime: &str) -> Blob {
        Blob { parts: if len == 0 { vec![] } else { vec![Part::File(file, 0, len)] }, size: len, mime: norm(mime), ..Default::default() }
    }
    pub fn len(&self) -> u64 { self.size }
    pub fn is_empty(&self) -> bool { self.size == 0 }

    /// `blob.slice(start, end)`; `end < 0`: to the end. Like the engine's callers, both are plain offsets.
    pub fn slice(&self, start: f64, end: f64) -> Blob {
        let clamp = |v: f64| if v.is_nan() || v <= 0.0 { 0 } else { (v as u64).min(self.size) };
        let (from, to) = (clamp(start), if end < 0.0 { self.size } else { clamp(end) });
        let mut out = Blob { mime: String::new(), ..Default::default() };
        let mut at = 0;
        for part in &self.parts {
            let n = part.len();
            let (lo, hi) = (from.max(at), to.min(at + n));
            if lo < hi {
                out.parts.push(match part {
                    Part::Mem(b, off, _) => Part::Mem(b.clone(), off + (lo - at) as usize, (hi - lo) as usize),
                    Part::File(f, off, _) => Part::File(f.clone(), off + lo - at, hi - lo),
                });
                out.size += hi - lo;
            }
            at += n;
        }
        out
    }

    pub fn concat<'a>(blobs: impl IntoIterator<Item = &'a Blob>, mime: &str) -> Blob {
        let mut out = Blob { mime: norm(mime), ..Default::default() };
        for b in blobs {
            out.size += b.size;
            out.parts.extend(b.parts.iter().cloned());
        }
        out
    }

    /// The bytes when they are already in one piece of memory.
    pub fn as_mem(&self) -> Option<&[u8]> {
        match &self.parts[..] {
            [] => Some(&[]),
            [Part::Mem(b, off, n)] => Some(&b[*off..off + n]),
            _ => None,
        }
    }
    pub fn read(&self) -> io::Result<Vec<u8>> {
        let mut out = Vec::with_capacity(self.size as usize);
        self.copy_to(&mut out)?;
        Ok(out)
    }
    /// Streams the content.
    pub fn copy_to(&self, w: &mut dyn Write) -> io::Result<()> {
        for part in &self.parts {
            match part {
                Part::Mem(b, off, n) => w.write_all(&b[*off..off + n])?,
                Part::File(f, off, n) => {
                    let mut file = File::open(&f.path)?;
                    file.seek(SeekFrom::Start(*off))?;
                    if io::copy(&mut file.take(*n), w)? != *n {
                        return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "The file of a blob is shorter than the blob"));
                    }
                }
            }
        }
        Ok(())
    }
    /// The file when the blob is exactly one whole file.
    pub fn whole_file(&self) -> Option<&Arc<BlobFile>> {
        match &self.parts[..] {
            [Part::File(f, 0, n)] if std::fs::metadata(&f.path).is_ok_and(|m| m.len() == *n) => Some(f),
            _ => None,
        }
    }
    /// The content as one file, written to `temp` unless it already is one. Keep the result while the path is used.
    pub fn to_file(&self, temp: &Temp) -> io::Result<Arc<BlobFile>> {
        if let Some(f) = self.whole_file() {
            return Ok(f.clone());
        }
        let file = BlobFile::temp(temp.path());
        let mut w = File::create(&file.path)?;
        self.copy_to(&mut w)?;
        Ok(file)
    }
    /// The pieces in order (an HTTP body sends them without joining them).
    pub fn parts(&self) -> impl ExactSizeIterator<Item = PartRef<'_>> {
        self.parts.iter().map(|p| match p {
            Part::Mem(b, off, n) => PartRef::Mem(&b[*off..off + n]),
            Part::File(f, off, n) => PartRef::File(&f.path, *off, *n),
        })
    }
    /// `(bytes in memory, is any part a file)`.
    pub fn footprint(&self) -> (u64, bool) {
        self.parts.iter().fold((0, false), |(m, f), p| match p {
            Part::Mem(_, _, n) => (m + *n as u64, f),
            Part::File(..) => (m, true),
        })
    }
}

/// Random access to a blob: files stay open between reads.
pub struct BlobReader {
    /// End offset, part, its file.
    parts: Vec<(u64, Part, Option<File>)>,
    pub len: u64,
}

impl BlobReader {
    pub fn new(blob: &Blob) -> BlobReader {
        let mut end = 0;
        let parts = blob.parts.iter().map(|p| { end += p.len(); (end, p.clone(), None) }).collect();
        BlobReader { parts, len: blob.size }
    }
    /// Fills `buf` from offset `at`.
    pub fn read_at(&mut self, mut at: u64, mut buf: &mut [u8]) -> io::Result<()> {
        use std::os::unix::fs::FileExt;
        while !buf.is_empty() {
            let i = self.parts.partition_point(|p| p.0 <= at);
            let Some((end, part, open)) = self.parts.get_mut(i) else { return Err(io::ErrorKind::UnexpectedEof.into()) };
            let n = buf.len().min((*end - at) as usize);
            let from = at - (*end - part.len());
            let (head, tail) = buf.split_at_mut(n);
            match part {
                Part::Mem(b, off, _) => head.copy_from_slice(&b[*off + from as usize..][..n]),
                Part::File(f, off, _) => {
                    if open.is_none() {
                        *open = Some(File::open(&f.path)?);
                    }
                    if let Some(file) = open {
                        file.read_exact_at(head, *off + from)?;
                    }
                }
            }
            (at, buf) = (at + n as u64, tail);
        }
        Ok(())
    }
}

/// The type of a `new Blob(parts, {type})`: lower case, empty when it has characters outside U+0020..U+007E.
fn norm(mime: &str) -> String { if mime.bytes().all(|b| (0x20..0x7f).contains(&b)) { mime.to_ascii_lowercase() } else { String::new() } }

/// A directory of temporary files with unique names. Each opening has its own, below a common one: threads of an
/// engine that is gone may still write or delete files they were given.
#[derive(Debug)]
pub struct Temp {
    pub dir: PathBuf,
    next: AtomicU64,
}

impl Temp {
    /// Removes what earlier openings left in `parent`.
    pub fn open(parent: PathBuf) -> io::Result<Temp> {
        let _ = std::fs::remove_dir_all(&parent);
        let mut random = [0u8; 8];
        File::open("/dev/urandom")?.read_exact(&mut random)?;
        let dir = parent.join(format!("{:016x}", u64::from_ne_bytes(random)));
        std::fs::create_dir_all(&dir)?;
        Ok(Temp { dir, next: AtomicU64::new(1) })
    }
    pub fn dir(&self) -> &Path { &self.dir }
    /// A new path; nothing is created.
    pub fn path(&self) -> PathBuf { self.dir.join(format!("{:x}", self.next.fetch_add(1, Ordering::Relaxed))) }
}

/// What a handle stands for.
#[derive(Clone, Debug)]
pub enum Obj {
    Blob(Blob),
    /// A `FileList`.
    Files(Vec<Blob>),
    /// A `DataTransfer` / `clipboardData`: text and files.
    Data(String, Vec<Blob>),
    /// An open PDF (`pdf.rs`).
    Pdf(Arc<crate::pdf::Doc>),
}

/// Handle table. Handles below `0x8000_0000` are given out here, the others are chosen by the app.
#[derive(Default)]
pub struct Objs {
    map: HashMap<u32, Obj>,
    next: u32,
}

impl Objs {
    pub fn hold(&mut self, obj: Obj) -> u32 {
        loop {
            self.next = (self.next + 1) & 0x7fff_ffff;
            if self.next != 0 && !self.map.contains_key(&self.next) {
                self.map.insert(self.next, obj);
                return self.next;
            }
        }
    }
    pub fn set(&mut self, id: u32, obj: Obj) { self.map.insert(id, obj); }
    pub fn get(&self, id: u32) -> Option<&Obj> { self.map.get(&id) }
    pub fn blob(&self, id: u32) -> Option<&Blob> {
        match self.map.get(&id) {
            Some(Obj::Blob(b)) => Some(b),
            _ => None,
        }
    }
    pub fn release(&mut self, id: u32) -> Option<Obj> { self.map.remove(&id) }
    pub fn len(&self) -> usize { self.map.len() }
    pub fn is_empty(&self) -> bool { self.map.is_empty() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slices_and_joins_share_their_bytes_and_files_go_with_the_last_user() {
        let temp = Temp::open(std::env::temp_dir().join(format!("ihn-blob-{}", std::process::id()))).unwrap();
        let path = temp.path();
        std::fs::write(&path, b"0123456789").unwrap();
        let file = Blob::file(BlobFile::temp(path.clone()), 10, "Application/PDF");
        assert_eq!(file.mime, "application/pdf");
        let joined = Blob::concat([&Blob::mem(b"ab".to_vec(), ""), &file.slice(2.0, 5.0), &Blob::mem(b"yz".to_vec(), "")], "x/y");
        assert_eq!((joined.len(), joined.read().unwrap()), (7, b"ab234yz".to_vec()));
        assert_eq!(joined.slice(1.0, 6.0).read().unwrap(), b"b234y");
        assert_eq!(joined.slice(3.0, -1.0).slice(1.0, 2.0).read().unwrap(), b"4");
        assert_eq!(joined.slice(5.0, 3.0).len(), 0);
        assert!(file.whole_file().is_some() && file.slice(0.0, 9.0).whole_file().is_none());
        let mut reader = BlobReader::new(&joined);
        for (at, n) in [(0, 7), (1, 3), (3, 1), (4, 3)] {
            let mut b = vec![0; n];
            reader.read_at(at, &mut b).unwrap();
            assert_eq!(b, &b"ab234yz"[at as usize..][..n]);
        }
        assert!(reader.read_at(5, &mut [0; 3]).is_err());
        assert_eq!(std::fs::read(&joined.to_file(&temp).unwrap().path).unwrap(), b"ab234yz");
        drop((file, reader));
        assert!(path.exists(), "a slice still uses it");
        drop(joined);
        assert!(!path.exists());
        // What belongs to an earlier opening never meets the files of a later one.
        let parent = temp.dir.parent().unwrap().to_path_buf();
        let again = Temp::open(parent.clone()).unwrap();
        assert!(again.path() != path && !temp.dir.exists());
        std::fs::remove_dir_all(parent).unwrap();
    }

    #[test]
    fn handles_of_the_host_and_of_the_app_do_not_collide() {
        let mut objs = Objs::default();
        let a = objs.hold(Obj::Blob(Blob::mem(vec![1], "")));
        objs.set(0x8000_0001, Obj::Files(vec![]));
        let b = objs.hold(Obj::Blob(Blob::default()));
        assert!(a != b && a < 0x8000_0000);
        assert_eq!(objs.blob(a).unwrap().len(), 1);
        assert!(objs.blob(0x8000_0001).is_none() && objs.release(a).is_some() && objs.blob(a).is_none());
        assert_eq!(objs.len(), 2);
    }
}
