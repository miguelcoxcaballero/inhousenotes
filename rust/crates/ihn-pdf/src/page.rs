//! Page tree, page geometry, document metadata and embedded files.

use crate::flate::inflate_to;
use crate::object::{Dict, Obj, Ref};
use crate::read::{Object, Pdf};
use crate::util::NumMap;
use crate::Error;
use std::rc::Rc;

/// A page: its object and what it inherits.
#[derive(Clone)]
pub(crate) struct Node {
    /// `num == 0`: the dictionary sits directly in the tree.
    pub id: Ref,
    direct: Option<Rc<Dict>>,
    inherited: Rc<Dict>,
}

impl Node {
    pub fn stray(id: Ref) -> Node { Node { id, direct: None, inherited: Rc::new(Dict::new()) } }
}

const INHERITED: [&str; 4] = ["Resources", "MediaBox", "CropBox", "Rotate"];
/// More pages than any document the app opens (it stops at 2,000).
const MAX_PAGES: usize = 100_000;
/// US Letter: the size of a page without a usable box.
const LETTER: [f64; 4] = [0.0, 0.0, 612.0, 792.0];

/// The geometry of a page. Boxes are `[x0, y0, x1, y1]` in points, normalised.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PageInfo {
    pub media: [f64; 4],
    /// The visible part: the crop box inside the media box.
    pub view: [f64; 4],
    /// 0, 90, 180 or 270 degrees clockwise.
    pub rotate: i32,
}

impl PageInfo {
    /// Width and height as shown (view box, turned), in points.
    pub fn size(&self) -> (f64, f64) {
        let (w, h) = (self.view[2] - self.view[0], self.view[3] - self.view[1]);
        if self.rotate % 180 == 0 {
            (w, h)
        } else {
            (h, w)
        }
    }
}

/// An embedded file.
#[derive(Clone, Debug, PartialEq)]
pub struct Attachment {
    pub name: String,
    pub(crate) stream: Obj,
}

/// A PDF text string: UTF-16 or UTF-8 with a mark, otherwise PDFDocEncoding.
pub fn text(s: Vec<u8>) -> String {
    let utf16 = |f: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = s[2..].chunks_exact(2).map(|c| f([c[0], c[1]])).collect();
        String::from_utf16(&units).ok()
    };
    let marked = match &s[..] {
        [0xfe, 0xff, ..] => utf16(u16::from_be_bytes),
        [0xff, 0xfe, ..] => utf16(u16::from_le_bytes),
        [0xef, 0xbb, 0xbf, rest @ ..] => std::str::from_utf8(rest).ok().map(str::to_string),
        _ => None,
    };
    if let Some(t) = marked {
        return t;
    }
    const LOW: [char; 8] = ['\u{2d8}', '\u{2c7}', '\u{2c6}', '\u{2d9}', '\u{2dd}', '\u{2db}', '\u{2da}', '\u{2dc}'];
    const HIGH: [char; 33] = [
        '\u{2022}', '\u{2020}', '\u{2021}', '\u{2026}', '\u{2014}', '\u{2013}', '\u{192}', '\u{2044}', '\u{2039}', '\u{203a}', '\u{2212}', '\u{2030}', '\u{201e}', '\u{201c}', '\u{201d}',
        '\u{2018}', '\u{2019}', '\u{201a}', '\u{2122}', '\u{fb01}', '\u{fb02}', '\u{141}', '\u{152}', '\u{160}', '\u{178}', '\u{17d}', '\u{131}', '\u{142}', '\u{153}', '\u{161}', '\u{17e}',
        '\u{9f}', '\u{20ac}',
    ];
    if s.iter().all(|b| b.is_ascii() && !(0x18..0x20).contains(b)) {
        return String::from_utf8(s).unwrap_or_default();
    }
    s.iter()
        .map(|&b| match b {
            0x18..=0x1f => LOW[b as usize - 0x18],
            0x80..=0xa0 => HIGH[b as usize - 0x80],
            _ => b as char,
        })
        .collect()
}

impl Pdf<'_> {
    pub fn page_count(&self) -> usize { self.pages.len() }

    /// Depth first, in page order, without recursion; every node is visited once.
    pub(crate) fn read_pages(&mut self) -> Result<Vec<Node>, Error> {
        let root = self.trailer().get("Root").clone();
        let root = self.resolve(&root)?;
        let Some(top) = root.dict().map(|d| d.get("Pages").clone()) else { return Ok(Vec::new()) };
        let mut out = Vec::new();
        let (mut seen, mut walked) = (NumMap::default(), false);
        let mut stack = vec![(top, Rc::new(Dict::new()))];
        while let Some((kid, inherited)) = stack.pop() {
            let o = self.resolve(&kid)?;
            let Obj::Dict(d) = o.value else { continue };
            let kids = match self.lookup(&d, "Kids")? {
                Obj::Array(k) if !d.get("Type").is_name("Page") => k,
                // `/Kids 3 0 R`: one kid without the brackets.
                Obj::Dict(_) if d.get("Kids").as_ref().is_some() => vec![d.get("Kids").clone()],
                _ => {
                    // The root of the tree is never a page itself, unless it says so.
                    if d.get("Type").is_name("Page") || !d.get("Type").is_name("Pages") && walked {
                        if out.len() >= MAX_PAGES {
                            return Err(Error::Limit);
                        }
                        let id = kid.as_ref().unwrap_or(Ref { num: 0, gen: 0 });
                        out.push(Node { id, direct: (id.num == 0).then(|| Rc::new(d)), inherited });
                    }
                    continue;
                }
            };
            walked = true;
            if let Some(r) = kid.as_ref() {
                if !seen.insert(r.num) {
                    continue;
                }
            }
            let mut merged: Option<Dict> = None;
            for key in INHERITED {
                if d.has(key) {
                    merged.get_or_insert_with(|| (*inherited).clone()).set(key, d.get(key).clone());
                }
            }
            let inherited = merged.map_or(inherited, Rc::new);
            if stack.len() + kids.len() > 4 * MAX_PAGES {
                return Err(Error::Limit);
            }
            stack.extend(kids.into_iter().rev().map(|k| (k, inherited.clone())));
        }
        Ok(out)
    }

    /// The dictionary of page `index` with the inherited attributes filled in.
    pub fn page(&mut self, index: usize) -> Result<Dict, Error> {
        let Some(node) = self.pages.get(index).cloned() else { return Ok(Dict::new()) };
        let mut d = match &node.direct {
            Some(d) => (**d).clone(),
            None => match self.load(node.id)?.value {
                Obj::Dict(d) => d,
                _ => Dict::new(),
            },
        };
        for (k, v) in &node.inherited.0 {
            if !d.0.iter().any(|e| e.0 == *k) {
                d.0.push((k.clone(), v.clone()));
            }
        }
        Ok(d)
    }

    fn rect(&mut self, d: &Dict, key: &str) -> Result<Option<[f64; 4]>, Error> {
        let v = self.lookup(d, key)?;
        let Some(a) = v.as_array().filter(|a| a.len() == 4) else { return Ok(None) };
        let mut r = [0.0; 4];
        for (r, v) in r.iter_mut().zip(a) {
            match self.resolve(v)?.value.as_num() {
                Some(n) if n.abs() < 1e7 => *r = n,
                _ => return Ok(None),
            }
        }
        let r = [r[0].min(r[2]), r[1].min(r[3]), r[0].max(r[2]), r[1].max(r[3])];
        Ok((r[2] > r[0] && r[3] > r[1]).then_some(r))
    }

    /// Boxes and rotation of page `index`, read the way pdf.js does.
    pub fn page_info(&mut self, index: usize) -> Result<PageInfo, Error> {
        self.renew();
        let d = self.page(index)?;
        self.geometry(&d)
    }

    pub(crate) fn geometry(&mut self, d: &Dict) -> Result<PageInfo, Error> {
        let media = self.rect(d, "MediaBox")?.unwrap_or(LETTER);
        let mut view = media;
        if let Some(c) = self.rect(d, "CropBox")? {
            let cut = [c[0].max(media[0]), c[1].max(media[1]), c[2].min(media[2]), c[3].min(media[3])];
            if cut[2] > cut[0] && cut[3] > cut[1] {
                view = cut;
            }
        }
        let turn = self.lookup(d, "Rotate")?.as_num().unwrap_or(0.0);
        let rotate = if turn % 90.0 == 0.0 { (turn % 360.0 + 360.0) as i32 % 360 } else { 0 };
        Ok(PageInfo { media, view, rotate })
    }

    /// The page's content streams, decoded and joined.
    pub fn content(&mut self, index: usize) -> Result<Vec<u8>, Error> {
        self.renew();
        let d = self.page(index)?;
        let mut out = Vec::new();
        for part in self.content_parts(&d)? {
            let o = self.resolve(&part)?;
            out.extend(self.decode(&o)?);
            out.push(b'\n');
        }
        Ok(out)
    }

    /// `/Contents` as a list of (references to) streams.
    pub(crate) fn content_parts(&mut self, page: &Dict) -> Result<Vec<Obj>, Error> {
        let c = page.get("Contents").clone();
        let o = self.resolve(&c)?;
        Ok(match o.value {
            Obj::Array(a) => a,
            _ if o.stream.is_some() => vec![c],
            _ => Vec::new(),
        })
    }

    /// An entry of the document information dictionary as text.
    pub fn info(&mut self, key: &str) -> Result<Option<String>, Error> {
        self.renew();
        let info = self.trailer().get("Info").clone();
        let Obj::Dict(mut d) = self.resolve(&info)?.value else { return Ok(None) };
        // The value is moved out: `/Keywords` holds the whole document.
        let v = match d.remove(key) {
            Some(r @ Obj::Ref(_)) => self.resolve(&r)?.value,
            v => v.unwrap_or_default(),
        };
        Ok(if let Obj::Str(s) = v { Some(text(s)) } else { None })
    }

    /// The files of the `/EmbeddedFiles` name tree, in its order.
    pub fn attachments(&mut self) -> Result<Vec<Attachment>, Error> {
        self.renew();
        let mut out: Vec<Attachment> = Vec::new();
        let root = self.trailer().get("Root").clone();
        let Obj::Dict(root) = self.resolve(&root)?.value else { return Ok(out) };
        let Obj::Dict(names) = self.lookup(&root, "Names")? else { return Ok(out) };
        let mut seen = NumMap::default();
        let mut stack = vec![names.get("EmbeddedFiles").clone()];
        while let Some(node) = stack.pop() {
            if let Some(r) = node.as_ref() {
                if !seen.insert(r.num) {
                    continue;
                }
            }
            let Obj::Dict(d) = self.resolve(&node)?.value else { continue };
            if let Obj::Array(kids) = self.lookup(&d, "Kids")? {
                stack.extend(kids.into_iter().rev());
            }
            let Obj::Array(pairs) = self.lookup(&d, "Names")? else { continue };
            for pair in pairs.chunks_exact(2) {
                let Obj::Str(key) = self.resolve(&pair[0])?.value else { continue };
                let Obj::Dict(spec) = self.resolve(&pair[1])?.value else { continue };
                let mut name = String::new();
                for k in ["UF", "F", "Unix", "Mac", "DOS"] {
                    if let (true, Obj::Str(s)) = (name.is_empty(), self.lookup(&spec, k)?) {
                        name = text(s).replace("\\\\", "\\").replace("\\/", "/").replace('\\', "/");
                    }
                }
                if name.is_empty() {
                    // The key stands in for it.
                    name = text(key);
                }
                let Obj::Dict(ef) = self.lookup(&spec, "EF")? else { continue };
                let stream = ["UF", "F", "Unix", "Mac", "DOS"].iter().map(|k| ef.get(k)).find(|o| **o != Obj::Null).cloned().unwrap_or_default();
                if out.len() < 10_000 {
                    out.push(Attachment { name, stream });
                }
            }
        }
        Ok(out)
    }

    /// The size of an embedded file, without decoding it when the file says it or stores it plainly.
    pub fn attachment_size(&mut self, a: &Attachment) -> Result<u64, Error> {
        self.renew();
        let o = self.resolve(&a.stream)?;
        let Some(d) = o.dict() else { return Ok(0) };
        if let (Some((_, n)), true) = (o.stream, self.filters(d)?.is_empty() && !self.is_encrypted()) {
            return Ok(n);
        }
        let params = self.lookup(d, "Params")?;
        if let Some(n) = params.as_dict().and_then(|p| p.get("Size").as_int()).filter(|n| *n > 0) {
            return Ok(n as u64);
        }
        let mut n = 0;
        self.data_to(&o, &mut |part| {
            n += part.len() as u64;
            true
        })?;
        Ok(n)
    }

    /// The bytes of an embedded file, piece by piece; `emit` stops it with `false`.
    pub fn attachment_to(&mut self, a: &Attachment, emit: &mut dyn FnMut(&[u8]) -> bool) -> Result<(), Error> {
        self.renew();
        let o = self.resolve(&a.stream)?;
        self.data_to(&o, emit)
    }

    /// Where an embedded file sits in this file when it is stored plainly: `(offset, length)` from the start of the
    /// source.
    pub fn attachment_range(&mut self, a: &Attachment) -> Result<Option<(u64, u64)>, Error> {
        self.renew();
        let o = self.resolve(&a.stream)?;
        let plain = match o.dict() {
            Some(d) => self.filters(d)?.is_empty() && self.cipher(&o).is_none(),
            None => false,
        };
        Ok(o.stream.filter(|_| plain).map(|(at, n)| (at + self.input.base, n)))
    }

    /// Decoded stream data in pieces. The usual cases (stored, Flate) never hold the whole.
    pub(crate) fn data_to(&mut self, o: &Object, emit: &mut dyn FnMut(&[u8]) -> bool) -> Result<(), Error> {
        let (Some((mut at, n)), Some(d)) = (o.stream, o.dict()) else { return Ok(()) };
        let filters = self.filters(d)?;
        let flate = matches!(&filters[..], [(name, p)] if (name == b"FlateDecode" || name == b"Fl") && p.get("Predictor").as_int().unwrap_or(1) < 2);
        if !filters.is_empty() && !flate {
            let data = self.decode(o)?;
            emit(&data);
            return Ok(());
        }
        let mut cipher = self.cipher(o);
        let end = at + n;
        let mut failed = None;
        let input = &mut self.input;
        let mut next = |out: &mut Vec<u8>| {
            while out.is_empty() && at < end {
                match input.run(at) {
                    Ok(d) if !d.is_empty() => {
                        let d = &d[..d.len().min((end - at) as usize)];
                        at += d.len() as u64;
                        match &mut cipher {
                            Some(c) => c.update(d, out),
                            None => out.extend_from_slice(d),
                        }
                    }
                    Ok(_) => at = end,
                    Err(e) => {
                        failed = Some(e);
                        at = end;
                    }
                }
            }
            if at == end {
                if let Some(c) = cipher.take() {
                    c.finish(out);
                }
            }
        };
        if flate {
            // A damaged end still gives what comes before it, as in every viewer.
            let _ = inflate_to(&mut next, emit);
        } else {
            let mut buf = Vec::new();
            loop {
                buf.clear();
                next(&mut buf);
                if buf.is_empty() || !emit(&buf) {
                    break;
                }
            }
        }
        failed.map_or(Ok(()), Err)
    }
}
