//! Reading a PDF: cross-reference, objects, streams, recovery.

use crate::crypt::{Cipher, Crypt};
use crate::filter::{self, Params};
use crate::input::{Input, Source};
use crate::object::{is_space, Dict, Obj, ParseError, Parser, Ref};
use crate::util::order;
use crate::Error;
use std::rc::Rc;

/// An object of the file: its value and, for a stream, where its raw data is.
#[derive(Clone, Debug, Default)]
pub struct Object {
    pub id: Option<Ref>,
    pub value: Obj,
    /// `(offset, length)` of the encoded data in the file; `value` is the stream dictionary.
    pub stream: Option<(u64, u64)>,
}

impl Object {
    pub fn dict(&self) -> Option<&Dict> { self.value.as_dict() }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Entry {
    Free,
    At(u64),
    /// `(object stream, index in it)`.
    In(u32, u32),
}

/// A decoded object stream.
struct ObjStm {
    num: u32,
    /// `(object number, offset in data)`.
    index: Vec<(u32, usize)>,
    data: Vec<u8>,
}

/// Decoded structure (one xref or object stream, a content stream) larger than this is refused.
const MAX_DECODED: usize = 64 << 20;
/// Decoded object streams kept.
const KEEP_STREAMS: usize = 8;
/// Sections of an incremental file at most.
const MAX_SECTIONS: usize = 4096;
/// Object numbers a file may use (Acrobat's limit is 8,388,607).
const MAX_NUM: u32 = 1 << 24;

pub struct Pdf<'s> {
    pub(crate) input: Input<'s>,
    /// Sorted by object number.
    xref: Vec<(u32, Entry)>,
    trailer: Dict,
    rebuilt: bool,
    streams: Vec<Rc<ObjStm>>,
    crypt: Option<Crypt>,
    pub(crate) pages: Vec<crate::page::Node>,
    /// Bytes this operation may still parse, scan or inflate: no input makes the work superlinear.
    work: u64,
    depth: u8,
}

impl<'s> Pdf<'s> {
    /// Opens a file. The page tree is read here, so that a damaged one is repaired before anything is used.
    pub fn open(src: &'s mut dyn Source) -> Result<Pdf<'s>, Error> {
        let mut pdf = Pdf {
            input: Input::new(src),
            xref: Vec::new(),
            trailer: Dict::new(),
            rebuilt: false,
            streams: Vec::new(),
            crypt: None,
            pages: Vec::new(),
            work: 0,
            depth: 0,
        };
        pdf.renew();
        // Offsets count from the header, which may follow other bytes.
        let head = pdf.input.get(0, 1024)?;
        let base = head.windows(5).position(|w| w == b"%PDF-");
        pdf.input.base = base.unwrap_or(0) as u64;
        let read = pdf.read_xref().and_then(|_| pdf.set_crypt());
        let usable = match read {
            Ok(()) => pdf.catalog_ok()?,
            Err(e @ (Error::Read | Error::Encrypted | Error::Limit)) => return Err(e),
            Err(_) => false,
        };
        if !usable {
            pdf.rebuild()?;
        }
        pdf.pages = pdf.read_pages()?;
        if pdf.pages.is_empty() && !pdf.rebuilt {
            pdf.rebuild()?;
            pdf.pages = pdf.read_pages()?;
        }
        if pdf.pages.is_empty() {
            pdf.pages = pdf.stray_pages()?;
        }
        if pdf.pages.is_empty() && !pdf.catalog_ok()? {
            return Err(Error::NotPdf);
        }
        Ok(pdf)
    }

    /// A fresh work allowance; every public operation starts with one.
    pub(crate) fn renew(&mut self) { self.work = (256 << 20) + 48 * self.input.len(); }

    fn charge(&mut self, n: usize) -> Result<(), Error> {
        self.work = self.work.checked_sub(n as u64 + 16).ok_or(Error::Limit)?;
        Ok(())
    }

    pub fn is_encrypted(&self) -> bool { self.crypt.is_some() }
    /// The cross-reference was missing or wrong and has been rebuilt by scanning the file.
    pub fn was_rebuilt(&self) -> bool { self.rebuilt }
    pub fn trailer(&self) -> &Dict { &self.trailer }

    // ---- objects ----------------------------------------------------------------------------------------------------

    /// Parses with `f` in a window at `at` that grows until the value fits.
    fn windowed<T>(&mut self, at: u64, mut n: usize, f: &mut dyn FnMut(&mut Parser) -> Result<T, ParseError>) -> Result<Option<(T, u64)>, Error> {
        loop {
            self.charge(n)?;
            let left = self.input.len().saturating_sub(at);
            let d = self.input.get(at, n)?;
            let mut p = Parser { d, p: 0, eof: n as u64 >= left };
            match f(&mut p) {
                Ok(v) => return Ok(Some((v, at + p.p as u64))),
                Err(ParseError::Short) => n = n.saturating_mul(4),
                Err(ParseError::Bad) => return Ok(None),
            }
        }
    }

    /// The object whose header `num gen obj` is at `at`. For streams the data range is found and checked.
    fn object_at(&mut self, at: u64) -> Result<Option<Object>, Error> {
        let parsed = self.windowed(at, 1024, &mut |p| {
            let (num, gen) = (p.uint()?, p.uint()?);
            if !p.keyword(b"obj")? || num > MAX_NUM as u64 {
                return Err(ParseError::Bad);
            }
            if p.keyword(b"endobj")? {
                return Ok((num, gen, Obj::Null, false)); // an empty object
            }
            let value = p.value()?;
            let stream = matches!(value, Obj::Dict(_)) && p.keyword(b"stream")?;
            if stream {
                stream_start(p)?;
            }
            Ok((num, gen, value, stream))
        })?;
        let Some(((num, gen, mut value, stream), end)) = parsed else { return Ok(None) };
        let id = Ref { num: num as u32, gen: gen as u16 };
        let mut range = None;
        if stream {
            let declared = match value.as_dict().map(|d| d.get("Length")) {
                Some(Obj::Ref(r)) if self.depth < 4 => {
                    let r = *r;
                    self.depth += 1;
                    let v = self.load(r);
                    self.depth -= 1;
                    v?.value.as_int()
                }
                Some(o) => o.as_int(),
                None => None,
            };
            range = Some((end, self.stream_len(end, declared)?));
        }
        if let Some(c) = &self.crypt {
            c.strings(id, &mut value);
        }
        Ok(Some(Object { id: Some(id), value, stream: range }))
    }

    /// The length of the stream data at `at`: the declared one when `endstream` follows it, otherwise up to the next
    /// `endstream` (or `endobj`, or the end of the file).
    fn stream_len(&mut self, at: u64, declared: Option<i64>) -> Result<u64, Error> {
        let left = self.input.len().saturating_sub(at);
        if let Some(n) = declared.and_then(|n| u64::try_from(n).ok()).filter(|n| *n <= left) {
            let tail = self.input.get(at + n, 24)?;
            let skip = tail.iter().take_while(|b| is_space(**b)).count();
            if tail[skip..].starts_with(b"endstream") {
                return Ok(n);
            }
        }
        let end = match self.find(b"endstream", at)? {
            Some(p) => p,
            None => match self.find(b"endobj", at)? {
                Some(p) => p,
                None => return Ok(left),
            },
        };
        // The end-of-line marker before `endstream` is not data.
        let n = end - at;
        let two = self.input.get(end.saturating_sub(2).max(at), n.min(2) as usize)?;
        Ok(n - match two {
            [b'\r', b'\n'] => 2,
            [.., b'\n' | b'\r'] => 1,
            _ => 0,
        })
    }

    /// The first `needle` at or after `at`.
    fn find(&mut self, needle: &[u8], mut at: u64) -> Result<Option<u64>, Error> {
        let len = self.input.len();
        while at < len {
            let mut d = self.input.run(at)?;
            if d.len() < 64 {
                d = self.input.get(at, 128)?;
            }
            let n = d.len();
            let hit = d.windows(needle.len()).position(|w| w == needle);
            self.charge(hit.unwrap_or(n))?;
            if let Some(i) = hit {
                return Ok(Some(at + i as u64));
            }
            if at + n as u64 >= len {
                break;
            }
            at += (n - needle.len() + 1) as u64;
        }
        Ok(None)
    }

    fn entry(&self, num: u32) -> Entry { self.xref.binary_search_by_key(&num, |e| e.0).map_or(Entry::Free, |i| self.xref[i].1) }

    /// The object `r`; missing, free and unreadable ones are `Null`.
    pub fn load(&mut self, r: Ref) -> Result<Object, Error> {
        for _ in 0..2 {
            match self.entry(r.num) {
                Entry::Free => break,
                Entry::At(at) => {
                    if let Some(o) = self.object_at(at)?.filter(|o| o.id.is_some_and(|i| i.num == r.num)) {
                        return Ok(o);
                    }
                }
                Entry::In(stm, index) => {
                    if let Some(s) = self.object_stream(stm)? {
                        // The index is a hint; the number decides.
                        let hit = s.index.get(index as usize).filter(|e| e.0 == r.num).or_else(|| s.index.iter().find(|e| e.0 == r.num));
                        if let Some(&(_, at)) = hit {
                            let mut p = Parser { d: s.data.get(at..).unwrap_or(&[]), p: 0, eof: true };
                            let value = p.value().unwrap_or_default();
                            self.charge(p.p)?;
                            return Ok(Object { id: Some(r), value, stream: None });
                        }
                    }
                }
            }
            // The cross-reference is wrong about this object.
            if self.rebuilt {
                break;
            }
            self.rebuild()?;
        }
        Ok(Object { id: Some(r), ..Object::default() })
    }

    /// Follows references (a chain of at most 8) to a value.
    pub fn resolve(&mut self, o: &Obj) -> Result<Object, Error> {
        let mut o = Object { value: o.clone(), ..Object::default() };
        for _ in 0..8 {
            let Obj::Ref(r) = o.value else { return Ok(o) };
            o = self.load(r)?;
        }
        Ok(Object::default())
    }

    /// `dict[key]` resolved to its value.
    pub fn lookup(&mut self, dict: &Dict, key: &str) -> Result<Obj, Error> {
        match dict.get(key) {
            r @ Obj::Ref(_) => Ok(self.resolve(r)?.value),
            o => Ok(o.clone()),
        }
    }

    fn object_stream(&mut self, num: u32) -> Result<Option<Rc<ObjStm>>, Error> {
        if let Some(i) = self.streams.iter().position(|s| s.num == num) {
            let s = self.streams.remove(i);
            self.streams.push(s.clone());
            return Ok(Some(s));
        }
        let Entry::At(at) = self.entry(num) else { return Ok(None) };
        if self.depth >= 4 {
            return Ok(None);
        }
        self.depth += 1;
        let made = self.object_at(at).and_then(|o| match o {
            Some(o) if o.stream.is_some() => self.index_objects(num, &o),
            _ => Ok(None),
        });
        self.depth -= 1;
        let made = made?;
        if let Some(s) = &made {
            while self.streams.len() >= KEEP_STREAMS || self.streams.len() > 1 && self.streams.iter().map(|s| s.data.len()).sum::<usize>() > 16 << 20 {
                self.streams.remove(0);
            }
            self.streams.push(s.clone());
        }
        Ok(made)
    }

    fn index_objects(&mut self, num: u32, o: &Object) -> Result<Option<Rc<ObjStm>>, Error> {
        let Some(dict) = o.dict() else { return Ok(None) };
        let (n, first) = (self.lookup(dict, "N")?.as_int().unwrap_or(0), self.lookup(dict, "First")?.as_int().unwrap_or(0));
        let data = self.decode(o)?;
        let Ok(first) = usize::try_from(first) else { return Ok(None) };
        let mut index = Vec::new();
        let mut p = Parser { d: &data[..first.min(data.len())], p: 0, eof: true };
        for _ in 0..n.max(0) {
            let (Ok(num), Ok(at)) = (p.uint(), p.uint()) else { break };
            if num <= MAX_NUM as u64 {
                index.push((num as u32, first.saturating_add(at.min(u32::MAX as u64) as usize)));
            }
        }
        Ok(Some(Rc::new(ObjStm { num, index, data })))
    }

    // ---- stream data ------------------------------------------------------------------------------------------------

    pub(crate) fn cipher(&self, o: &Object) -> Option<Cipher> { self.crypt.as_ref()?.stream(o.id?, o.dict()?) }

    /// The stream's data as stored, decrypted.
    pub fn raw(&mut self, o: &Object) -> Result<Vec<u8>, Error> {
        let Some((at, n)) = o.stream else { return Ok(Vec::new()) };
        if n > MAX_DECODED as u64 {
            return Err(Error::Limit);
        }
        self.charge(n as usize)?;
        let cipher = self.cipher(o);
        let d = self.input.get(at, n as usize)?;
        let Some(mut c) = cipher else { return Ok(d.to_vec()) };
        let mut out = Vec::with_capacity(d.len());
        c.update(d, &mut out);
        c.finish(&mut out);
        Ok(out)
    }

    /// The filters of a stream with their parameters.
    pub(crate) fn filters(&mut self, dict: &Dict) -> Result<Vec<(Vec<u8>, Dict)>, Error> {
        let list = |o: Obj| match o {
            Obj::Array(a) => a,
            Obj::Null => Vec::new(),
            o => vec![o],
        };
        let names = list(self.lookup(dict, if dict.has("Filter") { "Filter" } else { "F" })?);
        let params = list(self.lookup(dict, if dict.has("DecodeParms") { "DecodeParms" } else { "DP" })?);
        let mut out = Vec::new();
        for (i, name) in names.iter().take(16).enumerate() {
            let Obj::Name(name) = self.resolve(name)?.value else { continue };
            let parms = match params.get(i) {
                Some(p) => self.resolve(p)?.value,
                None => Obj::Null,
            };
            out.push((name, if let Obj::Dict(d) = parms { d } else { Dict::new() }));
        }
        Ok(out)
    }

    /// Decodes the stream up to an image codec: the data and the codec's filter that is left, if any.
    pub fn decode_to_codec(&mut self, o: &Object) -> Result<(Vec<u8>, Option<(Vec<u8>, Dict)>), Error> {
        let mut data = self.raw(o)?;
        let Some(dict) = o.dict() else { return Ok((data, None)) };
        for (name, parms) in self.filters(dict)? {
            if name == b"Crypt" {
                continue;
            }
            let mut p = Params::default();
            for (key, v) in [("Predictor", &mut p.predictor), ("Colors", &mut p.colors), ("BitsPerComponent", &mut p.bits), ("Columns", &mut p.columns)] {
                if let Some(n) = self.lookup(&parms, key)?.as_int() {
                    *v = n;
                }
            }
            p.early = self.lookup(&parms, "EarlyChange")?.as_int() != Some(0);
            match filter::apply(&name, &data, &p, MAX_DECODED) {
                Some(r) => data = r?,
                None => return Ok((data, Some((name, parms)))),
            }
            self.charge(data.len())?;
        }
        Ok((data, None))
    }

    /// The decoded data of a stream; an image codec's data is returned as stored.
    pub fn decode(&mut self, o: &Object) -> Result<Vec<u8>, Error> { Ok(self.decode_to_codec(o)?.0) }

    // ---- cross-reference --------------------------------------------------------------------------------------------

    fn read_xref(&mut self) -> Result<(), Error> {
        let len = self.input.len();
        let tail = self.input.get(len.saturating_sub(2048), 2048)?;
        let at = tail.windows(9).rposition(|w| w == b"startxref").ok_or(Error::NotPdf)?;
        let start = Parser { d: &tail[at + 9..], p: 0, eof: true }.uint().map_err(|_| Error::NotPdf)?;
        // Newest first; the first definition of a number wins.
        let mut all: Vec<(u32, Entry)> = Vec::new();
        let (mut next, mut seen) = (Some(start), Vec::new());
        while let Some(at) = next.take() {
            if seen.contains(&at) || seen.len() >= MAX_SECTIONS {
                break;
            }
            seen.push(at);
            let mut section = Vec::new();
            let dict = self.xref_section(at, &mut section)?;
            // A hybrid file's hidden objects are free in its table and defined in the stream it points to.
            if let Some(at) = dict.get("XRefStm").as_int().and_then(|v| u64::try_from(v).ok()).filter(|at| !seen.contains(at)) {
                seen.push(at);
                let mut hidden = Vec::new();
                if self.xref_section(at, &mut hidden).is_ok() {
                    all.append(&mut hidden);
                }
            }
            all.append(&mut section);
            next = self.lookup(&dict, "Prev")?.as_int().and_then(|v| u64::try_from(v).ok());
            for (k, v) in dict.0 {
                if matches!(&k[..], b"Root" | b"Info" | b"Encrypt" | b"ID") && !self.trailer.0.iter().any(|e| e.0 == k) {
                    self.trailer.0.push((k, v));
                }
            }
        }
        self.xref = settle(all.len(), &|i| all[i], &mut |a, b| all[a].0.cmp(&all[b].0));
        Ok(())
    }

    /// Reads the table or stream at `at` into `out` and returns its trailer dictionary.
    fn xref_section(&mut self, at: u64, out: &mut Vec<(u32, Entry)>) -> Result<Dict, Error> {
        let table = self.windowed(at, 4096, &mut |p| {
            out.clear();
            if !p.keyword(b"xref")? {
                return Err(ParseError::Bad);
            }
            while !p.keyword(b"trailer")? {
                let (first, count) = (p.uint()?, p.uint()?);
                for i in 0..count {
                    let (offset, _) = (p.uint()?, p.uint()?);
                    p.space();
                    let kind = match p.d.get(p.p) {
                        None if !p.eof => return Err(ParseError::Short),
                        // Offset 0 in use is a writer's way of saying free.
                        Some(b'n') if offset > 0 => Entry::At(offset),
                        Some(b'n' | b'f') => Entry::Free,
                        _ => return Err(ParseError::Bad),
                    };
                    p.p += 1;
                    let num = first.saturating_add(i);
                    if num <= MAX_NUM as u64 {
                        out.push((num as u32, kind));
                    }
                }
            }
            match p.value()? {
                Obj::Dict(d) => Ok(d),
                _ => Err(ParseError::Bad),
            }
        })?;
        if let Some((dict, _)) = table {
            return Ok(dict);
        }
        out.clear();
        let o = self.object_at(at)?.filter(|o| o.stream.is_some()).ok_or(Error::NotPdf)?;
        self.xref_stream(&o, out)?;
        match o.value {
            Obj::Dict(d) => Ok(d),
            _ => Err(Error::NotPdf),
        }
    }

    fn xref_stream(&mut self, o: &Object, out: &mut Vec<(u32, Entry)>) -> Result<(), Error> {
        let dict = o.dict().filter(|d| d.get("Type").is_name("XRef")).ok_or(Error::NotPdf)?;
        let widths: Vec<usize> = dict.get("W").as_array().unwrap_or(&[]).iter().filter_map(|w| w.as_int()).filter(|w| (0..=8).contains(w)).map(|w| w as usize).collect();
        let [a, b, c] = widths[..] else { return Err(Error::NotPdf) };
        let row = a + b + c;
        if row == 0 {
            return Err(Error::NotPdf);
        }
        let data = self.decode(o)?;
        let index: Vec<i64> = match dict.get("Index") {
            Obj::Array(v) => v.iter().filter_map(|v| v.as_int()).collect(),
            _ => vec![0, i64::MAX],
        };
        let mut rows = data.chunks_exact(row);
        for range in index.chunks_exact(2) {
            for (i, r) in (0..range[1].max(0)).zip(rows.by_ref()) {
                let field = |d: &[u8], default: u64| if d.is_empty() { default } else { d.iter().fold(0u64, |v, b| v << 8 | *b as u64) };
                let (kind, x, y) = (field(&r[..a], 1), field(&r[a..a + b], 0), field(&r[a + b..], 0));
                let Ok(num) = u32::try_from(range[0].saturating_add(i)) else { continue };
                if num <= MAX_NUM {
                    let e = match kind {
                        1 => Entry::At(x),
                        2 if x <= MAX_NUM as u64 => Entry::In(x as u32, y.min(u32::MAX as u64) as u32),
                        _ => Entry::Free,
                    };
                    out.push((num, e));
                }
            }
        }
        Ok(())
    }

    fn set_crypt(&mut self) -> Result<(), Error> {
        self.crypt = None;
        let e = self.trailer.get("Encrypt").clone();
        if e == Obj::Null {
            return Ok(());
        }
        // Every value direct, down to `/CF /StdCF /CFM`.
        // Anything but a dictionary is a damaged file, not a protected one (pdf.js agrees).
        let Obj::Dict(dict) = self.direct(&e, 3)? else { return Ok(()) };
        let id = self.trailer.get("ID").clone();
        let id = self.resolve(&id)?.value;
        let id = match id.as_array().and_then(|a| a.first()) {
            Some(first) => self.resolve(first)?.value.as_str().unwrap_or(&[]).to_vec(),
            None => Vec::new(),
        };
        self.crypt = Some(Crypt::new(&dict, &id, e.as_ref().map_or(0, |r| r.num))?);
        // Whatever was decoded before the key was known is stale.
        self.streams.clear();
        Ok(())
    }

    /// `o` with the references in it replaced by their values, `depth` dictionaries deep.
    fn direct(&mut self, o: &Obj, depth: u32) -> Result<Obj, Error> {
        let mut o = self.resolve(o)?.value;
        if let (Obj::Dict(d), true) = (&mut o, depth > 0) {
            for e in d.0.iter_mut() {
                e.1 = self.direct(&e.1, depth - 1)?;
            }
        }
        Ok(o)
    }

    fn catalog_ok(&mut self) -> Result<bool, Error> {
        let root = self.trailer.get("Root").clone();
        let root = self.resolve(&root)?;
        let Some(d) = root.dict() else { return Ok(false) };
        Ok(matches!(self.lookup(d, "Pages")?, Obj::Dict(_)))
    }

    // ---- recovery ---------------------------------------------------------------------------------------------------

    /// Rebuilds the cross-reference by scanning the file for objects. Later definitions win, as in an incremental
    /// file.
    fn rebuild(&mut self) -> Result<(), Error> {
        self.rebuilt = true;
        self.streams.clear();
        let len = self.input.len();
        // `(number, position, entry)`: positions order the definitions, those in object streams included.
        let mut found: Vec<(u32, u64, Entry)> = Vec::new();
        let (mut trailer, mut stms, mut catalog) = (Dict::new(), Vec::new(), None);
        let merge = |t: &mut Dict, d: &Dict| {
            for k in ["Root", "Info", "Encrypt", "ID"] {
                if d.has(k) {
                    t.set(k, d.get(k).clone());
                }
            }
        };
        let mut at = 0u64;
        // Values are only parsed while this lasts: a hostile file cannot make every parse long.
        let mut budget = 16 * len + (16 << 20);
        while let Some((hit, table)) = self.next_mark(at)? {
            if table {
                at = hit + 7;
                if let Some((Obj::Dict(d), _, end)) = self.peek_value(at, &mut budget)? {
                    merge(&mut trailer, &d);
                    at = end;
                }
                continue;
            }
            // `hit` is at `obj`; the two numbers are before it.
            let from = hit.saturating_sub(24);
            let header = header_before(self.input.get(from, (hit - from) as usize)?);
            at = hit + 3;
            let Some((num, start)) = header else { continue };
            let start = from + start as u64;
            found.push((num, start, Entry::At(start)));
            let Some((value, stream, end)) = self.peek_value(at, &mut budget)? else { continue };
            at = end;
            let Obj::Dict(d) = value else { continue };
            let kind = d.get("Type");
            if kind.is_name("Catalog") {
                catalog = Some(num);
            }
            if stream {
                if kind.is_name("XRef") {
                    merge(&mut trailer, &d);
                } else if kind.is_name("ObjStm") {
                    stms.push((num, start));
                }
                // Step over the data, which may contain anything; without a right length its end is searched.
                at = end + self.stream_len(end, d.get("Length").as_int())?;
            }
        }
        // The last definition of a number first.
        let newest = |found: &[(u32, u64, Entry)]| settle(found.len(), &|i| (found[i].0, found[i].2), &mut |a, b| found[a].0.cmp(&found[b].0).then(found[b].1.cmp(&found[a].1)));
        self.xref = newest(&found);
        self.trailer = trailer;
        self.set_crypt()?;
        for (num, at) in stms {
            if self.entry(num) == Entry::At(at) {
                if let Some(s) = self.object_stream(num)? {
                    found.extend(s.index.iter().enumerate().map(|(i, e)| (e.0, at + 1, Entry::In(num, i as u32))));
                }
            }
        }
        self.xref = newest(&found);
        if self.xref.is_empty() {
            return Err(Error::NotPdf);
        }
        if !self.catalog_ok()? {
            // No usable trailer: any catalog will do, the last one first.
            for i in 0..self.xref.len() {
                let (num, e) = self.xref[i];
                if catalog.is_none() && matches!(e, Entry::In(..)) && self.load(Ref { num, gen: 0 })?.dict().is_some_and(|d| d.get("Type").is_name("Catalog")) {
                    catalog = Some(num);
                }
            }
            if let Some(num) = catalog {
                self.trailer.set("Root", Obj::reference(num));
            }
        }
        Ok(())
    }

    /// The next `obj` keyword (with white space or a digit before it) or `trailer` (`true`).
    fn next_mark(&mut self, mut at: u64) -> Result<Option<(u64, bool)>, Error> {
        let len = self.input.len();
        while at < len {
            let mut d = self.input.run(at)?;
            if d.len() < 64 {
                d = self.input.get(at, 128)?;
            }
            let n = d.len();
            let hit = (0..n).find(|&i| match d[i] {
                b'o' => d[i..].starts_with(b"obj") && (i == 0 || is_space(d[i - 1]) || d[i - 1].is_ascii_digit()),
                b't' => d[i..].starts_with(b"trailer"),
                _ => false,
            });
            let table = hit.is_some_and(|i| d[i] == b't');
            self.charge(hit.unwrap_or(n))?;
            if let Some(i) = hit {
                return Ok(Some((at + i as u64, table)));
            }
            if at + n as u64 >= len {
                break;
            }
            // Marks cut by the edge are seen whole by the next turn. At `i == 0` the byte before is unknown, but then
            // the numbers before the keyword decide.
            at += n as u64 - 6;
        }
        Ok(None)
    }

    /// The value at `at` if it is complete within 64 KiB: `(value, stream data follows, its end or the data offset)`.
    fn peek_value(&mut self, at: u64, budget: &mut u64) -> Result<Option<(Obj, bool, u64)>, Error> {
        let mut size = 1024;
        while *budget > 0 && size <= 64 << 10 {
            *budget = budget.saturating_sub(size as u64);
            let left = self.input.len().saturating_sub(at);
            let d = self.input.get(at, size)?;
            let mut p = Parser { d, p: 0, eof: size as u64 >= left };
            let parsed = p.value().and_then(|v| {
                let stream = matches!(v, Obj::Dict(_)) && p.keyword(b"stream")?;
                if stream {
                    stream_start(&mut p)?;
                }
                Ok((v, stream))
            });
            match parsed {
                Ok((v, stream)) => return Ok(Some((v, stream, at + p.p as u64))),
                Err(ParseError::Short) => size *= 8,
                Err(ParseError::Bad) => break,
            }
        }
        Ok(None)
    }

    /// Without a page tree: every page object of the file, in file order.
    fn stray_pages(&mut self) -> Result<Vec<crate::page::Node>, Error> {
        let mut at: Vec<(u64, u32)> = Vec::new();
        for i in 0..self.xref.len() {
            let Some(&(num, e)) = self.xref.get(i) else { break };
            let o = self.load(Ref { num, gen: 0 })?;
            if o.dict().is_some_and(|d| d.get("Type").is_name("Page")) {
                at.push((if let Entry::At(p) = e { p } else { u64::MAX }, num));
            }
        }
        let order = order(at.len(), &mut |a, b| at[a].cmp(&at[b]));
        Ok(order.into_iter().map(|i| crate::page::Node::stray(Ref { num: at[i as usize].1, gen: 0 })).collect())
    }
}

/// The first entry of each number in the order given by `cmp`.
fn settle(n: usize, entry: &dyn Fn(usize) -> (u32, Entry), cmp: &mut dyn FnMut(usize, usize) -> std::cmp::Ordering) -> Vec<(u32, Entry)> {
    let mut out: Vec<(u32, Entry)> = Vec::with_capacity(n);
    for i in order(n, cmp) {
        let e = entry(i as usize);
        if out.last().is_none_or(|l| l.0 != e.0) {
            out.push(e);
        }
    }
    out
}

/// Steps over the end of line after the `stream` keyword.
fn stream_start(p: &mut Parser) -> Result<(), ParseError> {
    // Some writers put spaces before it.
    let blanks = p.d[p.p..].iter().take_while(|b| **b == b' ').count();
    match (p.d.get(p.p + blanks), p.d.get(p.p + blanks + 1)) {
        (Some(b'\r'), Some(b'\n')) => p.p += blanks + 2,
        (Some(b'\r' | b'\n'), Some(_)) => p.p += blanks + 1,
        (_, None) if !p.eof => return Err(ParseError::Short),
        _ => {}
    }
    Ok(())
}

/// `num gen ` right before an `obj` keyword: the number and the offset where it starts.
fn header_before(d: &[u8]) -> Option<(u32, usize)> {
    let back = |mut end: usize, f: fn(u8) -> bool| {
        while end > 0 && f(d[end - 1]) {
            end -= 1;
        }
        end
    };
    let digit = |b: u8| b.is_ascii_digit();
    let gen_end = back(d.len(), is_space);
    let gen = back(gen_end, digit);
    let num_end = back(gen, is_space);
    let num = back(num_end, digit);
    if gen == gen_end || num_end == gen || num == num_end || num_end - num > 10 {
        return None;
    }
    let v = d[num..num_end].iter().fold(0u64, |v, b| v * 10 + (b - b'0') as u64);
    (v <= MAX_NUM as u64).then_some((v as u32, num))
}
