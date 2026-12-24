//! Copies objects from a [`Pdf`] into a [`Writer`] with new numbers. Work goes through a queue, so cycles and long
//! chains of references need no recursion, and stream data goes through untouched.

use crate::object::{Dict, Obj, Ref};
use crate::read::{Object, Pdf};
use crate::write::Writer;
use crate::Error;
use crate::util::NumMap;

pub(crate) struct Copier {
    /// Source number → number in the file being written (0 = becomes `null`).
    map: NumMap,
    queue: Vec<(u32, u32)>,
    /// Page tree nodes and catalogs reached through references are left out: only the pages asked for are copied.
    pages_only: bool,
    /// Objects written with another dictionary than the source's, by number.
    pub changed: Vec<(u32, Dict)>,
}

impl Copier {
    pub fn new(pages_only: bool) -> Copier { Copier { map: NumMap::default(), queue: Vec::new(), pages_only, changed: Vec::new() } }

    /// References to `num` become references to `to` (0: `null`) instead of a copy.
    pub fn assign(&mut self, num: u32, to: u32) { self.map.set(num, to); }
    pub fn is_assigned(&self, num: u32) -> bool { self.map.get(num).is_some() }

    /// Renumbers every reference in `o`; objects seen for the first time are queued.
    pub fn renumber(&mut self, w: &mut Writer, o: &mut Obj) {
        match o {
            Obj::Ref(r) => {
                let to = match self.map.get(r.num) {
                    Some(to) => to,
                    None => {
                        let to = w.alloc();
                        self.map.set(r.num, to);
                        self.queue.push((r.num, to));
                        to
                    }
                };
                *o = if to == 0 { Obj::Null } else { Obj::reference(to) };
            }
            Obj::Array(a) => a.iter_mut().for_each(|v| self.renumber(w, v)),
            Obj::Dict(d) => d.0.iter_mut().for_each(|e| self.renumber(w, &mut e.1)),
            _ => {}
        }
    }

    /// Copies everything queued.
    pub fn drain(&mut self, pdf: &mut Pdf, w: &mut Writer) -> Result<(), Error> {
        while let Some((from, to)) = self.queue.pop() {
            let o = match self.changed.binary_search_by_key(&from, |c| c.0) {
                Ok(i) => Object { value: Obj::Dict(std::mem::take(&mut self.changed[i].1)), ..Object::default() },
                Err(_) => pdf.load(Ref { num: from, gen: 0 })?,
            };
            self.object(pdf, w, o, to)?;
        }
        Ok(())
    }

    /// Writes `o` as object `to`.
    pub fn object(&mut self, pdf: &mut Pdf, w: &mut Writer, o: Object, to: u32) -> Result<(), Error> {
        let kind = o.dict().map(|d| d.get("Type"));
        if self.pages_only && kind.is_some_and(|t| t.is_name("Page") || t.is_name("Pages") || t.is_name("Catalog")) {
            return Ok(()); // never written: reads as null
        }
        let cipher = pdf.cipher(&o);
        let mut value = o.value;
        let Some((at, len)) = o.stream else {
            if value != Obj::Null {
                self.renumber(w, &mut value);
                w.object(to, &value);
            }
            return Ok(());
        };
        let Obj::Dict(d) = &mut value else { return Ok(()) };
        d.remove("Length");
        self.renumber(w, &mut value);
        let Obj::Dict(dict) = value else { return Ok(()) };
        let Some(mut c) = cipher else {
            w.begin_stream(to, dict, len);
            pdf.copy_range(w, at, len)?;
            w.end_stream();
            return Ok(());
        };
        // Encrypted: decrypted on the way. The length is only known afterwards, so it is held in memory.
        let (mut out, mut buf, end) = (Vec::new(), Vec::new(), at + len);
        let mut at = at;
        while at < end {
            let part = pdf.input.run(at)?;
            let n = part.len().min((end - at) as usize);
            if n == 0 {
                break;
            }
            buf.clear();
            buf.extend_from_slice(&part[..n]);
            c.update(&buf, &mut out);
            at += n as u64;
        }
        c.finish(&mut out);
        w.stream(to, dict, &out);
        Ok(())
    }
}

impl Pdf<'_> {
    pub(crate) fn copy_range(&mut self, w: &mut Writer, at: u64, len: u64) -> Result<(), Error> {
        // Small streams come from the blocks that are loaded anyway.
        if len <= 64 << 10 {
            w.stream_data(self.input.get(at, len as usize)?);
            return Ok(());
        }
        let at = at + self.input.base;
        w.copy_range(self.input.source(), at, len)
    }
}
