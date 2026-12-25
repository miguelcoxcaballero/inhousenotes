//! The writer: one pass, forward only. Streams go out as they come; everything else is collected into compressed
//! object streams; the cross-reference stream closes the file.

use crate::flate::{Deflater, Level};
use crate::input::Source;
use crate::object::{write_dict, write_int, write_obj, Dict, Obj};
use crate::Error;

/// Where the finished bytes go, in order.
pub trait Sink {
    fn write(&mut self, data: &[u8]);
    /// Appends `len` bytes from offset `at` of the source known as `key` ([`Source::key`]) without passing them
    /// through this module. `false`: not possible, the writer reads and writes them instead.
    fn splice(&mut self, _key: u32, _at: u64, _len: u64) -> bool { false }
}

impl Sink for Vec<u8> {
    fn write(&mut self, data: &[u8]) { self.extend_from_slice(data); }
}

#[derive(Clone, Copy)]
enum Place {
    Unused,
    At(u64),
    In(u32, u32),
}

/// Objects per object stream, and the size that closes one early.
const BATCH: usize = 100;
const BATCH_BYTES: usize = 64 << 10;

pub struct Writer<'a> {
    sink: &'a mut dyn Sink,
    at: u64,
    places: Vec<Place>,
    /// The open object stream: `(object, offset in body)`.
    index: Vec<(u32, usize)>,
    body: Vec<u8>,
    scratch: Vec<u8>,
}

/// What follows the data of a stream.
const END: &[u8] = b"\nendstream\nendobj\n";

impl<'a> Writer<'a> {
    pub fn new(sink: &'a mut dyn Sink) -> Writer<'a> {
        let mut w = Writer { sink, at: 0, places: vec![Place::Unused], index: Vec::new(), body: Vec::new(), scratch: Vec::new() };
        w.put(b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n");
        w
    }

    /// Bytes written so far.
    pub fn size(&self) -> u64 { self.at }

    fn put(&mut self, d: &[u8]) {
        self.at += d.len() as u64;
        self.sink.write(d);
    }

    /// Reserves an object number. One that is never written reads as `null`.
    pub fn alloc(&mut self) -> u32 {
        self.places.push(Place::Unused);
        self.places.len() as u32 - 1
    }

    /// Writes an object that is not a stream.
    pub fn object(&mut self, num: u32, o: &Obj) {
        self.places[num as usize] = Place::In(0, self.index.len() as u32);
        self.index.push((num, self.body.len()));
        write_obj(&mut self.body, o);
        self.body.push(b'\n');
        if self.index.len() >= BATCH || self.body.len() >= BATCH_BYTES {
            self.close_batch();
        }
    }

    pub fn add(&mut self, o: &Obj) -> u32 {
        let num = self.alloc();
        self.object(num, o);
        num
    }

    fn close_batch(&mut self) {
        if self.index.is_empty() {
            return;
        }
        let stm = self.alloc();
        let mut head = Vec::new();
        for &(num, at) in &self.index {
            write_int(&mut head, num as i64);
            head.push(b' ');
            write_int(&mut head, at as i64);
            head.push(b' ');
            if let Place::In(s, _) = &mut self.places[num as usize] {
                *s = stm;
            }
        }
        let mut z = Deflater::new(Level::Best);
        z.write(&head);
        z.write(&self.body);
        let dict = Dict::new()
            .with("Type", Obj::name("ObjStm"))
            .with("N", Obj::Int(self.index.len() as i64))
            .with("First", Obj::Int(head.len() as i64))
            .with("Filter", Obj::name("FlateDecode"));
        self.index.clear();
        self.body.clear();
        self.stream(stm, dict, &z.finish());
    }

    /// Starts a stream of `len` encoded bytes; write exactly that many, then [`Writer::end_stream`].
    pub fn begin_stream(&mut self, num: u32, mut dict: Dict, len: u64) {
        self.places[num as usize] = Place::At(self.at);
        dict.set("Length", Obj::Int(len as i64));
        let mut head = std::mem::take(&mut self.scratch);
        head.clear();
        write_int(&mut head, num as i64);
        head.extend_from_slice(b" 0 obj\n");
        write_dict(&mut head, &dict);
        head.extend_from_slice(b"\nstream\n");
        self.put(&head);
        self.scratch = head;
    }
    pub fn stream_data(&mut self, d: &[u8]) { self.put(d); }
    pub fn end_stream(&mut self) { self.put(END); }

    /// A stream whose encoded data is in memory.
    pub fn stream(&mut self, num: u32, dict: Dict, data: &[u8]) {
        self.begin_stream(num, dict, data.len() as u64);
        self.put(data);
        self.end_stream();
    }

    /// A stream compressed here.
    pub fn flate(&mut self, num: u32, dict: Dict, data: &[u8]) { self.flate_at(num, dict, data, Level::Best); }

    /// The same at a level; returns where the encoded data is in the file.
    pub fn flate_at(&mut self, num: u32, dict: Dict, data: &[u8], level: Level) -> (u64, u64) {
        let mut z = Deflater::new(level);
        z.write(data);
        let z = z.finish();
        self.stream(num, dict.with("Filter", Obj::name("FlateDecode")), &z);
        (self.at - END.len() as u64 - z.len() as u64, z.len() as u64)
    }

    /// A stream that another file of this writer has compressed: `len` bytes of `src` from `at`.
    pub fn flate_from(&mut self, num: u32, dict: Dict, src: &mut dyn Source, at: u64, len: u64) -> Result<(u64, u64), Error> {
        self.begin_stream(num, dict.with("Filter", Obj::name("FlateDecode")), len);
        let start = self.at;
        self.copy_range(src, at, len)?;
        self.end_stream();
        Ok((start, len))
    }

    /// Stream data taken as it is from a source.
    pub fn copy_range(&mut self, src: &mut dyn Source, mut at: u64, mut len: u64) -> Result<(), Error> {
        if len == 0 {
            return Ok(());
        }
        if src.key().is_some_and(|key| self.sink.splice(key, at, len)) {
            self.at += len;
            return Ok(());
        }
        let mut buf = vec![0; len.min(256 << 10) as usize];
        while len > 0 {
            let n = len.min(buf.len() as u64) as usize;
            if !src.read(at, &mut buf[..n]) {
                return Err(Error::Read);
            }
            self.put(&buf[..n]);
            at += n as u64;
            len -= n as u64;
        }
        Ok(())
    }

    /// An object in an object stream of its own, given by what `write` feeds the encoder. For the metadata, whose
    /// Keywords are too large to exist as one object and have nothing to match.
    pub fn alone(&mut self, num: u32, write: impl FnOnce(&mut Deflater)) {
        let stm = self.alloc();
        self.places[num as usize] = Place::In(stm, 0);
        let mut head = Vec::new();
        write_int(&mut head, num as i64);
        head.extend_from_slice(b" 0 ");
        let mut z = Deflater::new(Level::Huffman);
        z.write(&head);
        write(&mut z);
        let dict = Dict::new()
            .with("Type", Obj::name("ObjStm"))
            .with("N", Obj::Int(1))
            .with("First", Obj::Int(head.len() as i64))
            .with("Filter", Obj::name("FlateDecode"));
        self.stream(stm, dict, &z.finish());
    }

    /// Closes the file and returns its size.
    pub fn finish(mut self, root: u32, info: u32) -> u64 {
        self.close_batch();
        let num = self.alloc();
        let at = self.at;
        self.places[num as usize] = Place::At(at);
        let wide = if at >> 32 != 0 { 5 } else { 4 };
        let mut rows = Vec::with_capacity(self.places.len() * (wide + 3));
        for p in &self.places {
            let (kind, a, b) = match *p {
                Place::Unused => (0, 0, 0),
                Place::At(at) => (1, at, 0),
                Place::In(stm, i) => (2, stm as u64, i),
            };
            rows.push(kind);
            rows.extend_from_slice(&a.to_be_bytes()[8 - wide..]);
            rows.extend_from_slice(&(b as u16).to_be_bytes());
        }
        let mut dict = Dict::new()
            .with("Type", Obj::name("XRef"))
            .with("Size", Obj::Int(self.places.len() as i64))
            .with("W", Obj::Array(vec![Obj::Int(1), Obj::Int(wide as i64), Obj::Int(2)]))
            .with("Root", Obj::reference(root));
        if info != 0 {
            dict.set("Info", Obj::reference(info));
        }
        self.flate(num, dict, &rows);
        let mut tail = b"startxref\n".to_vec();
        write_int(&mut tail, at as i64);
        tail.extend_from_slice(b"\n%%EOF\n");
        self.put(&tail);
        self.at
    }
}
