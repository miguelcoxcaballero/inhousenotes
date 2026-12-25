//! Images: JPEG and PNG files as XObjects, and the images of a PDF's pages back out.

use crate::filter::unfilter;
use crate::flate::{crc32, deflate, inflate_to, Deflater, Level};
use crate::input::{Input, Source};
use crate::object::{Dict, Obj, Ref};
use crate::read::Pdf;
use crate::write::Writer;
use crate::util::NumMap;
use crate::Error;

/// An image XObject in the file being written.
/// The default one is no image: ink that draws it draws nothing.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Picture {
    pub num: u32,
    pub width: u32,
    pub height: u32,
}

const PNG: [u8; 8] = [0x89, b'P', b'N', b'G', 13, 10, 26, 10];

pub fn is_png(head: &[u8]) -> bool { head.starts_with(&PNG[..4]) }

fn xobject(w: u32, h: u32, bits: i64, space: Obj) -> Dict {
    Dict::new()
        .with("Type", Obj::name("XObject"))
        .with("Subtype", Obj::name("Image"))
        .with("Width", Obj::Int(w as i64))
        .with("Height", Obj::Int(h as i64))
        .with("BitsPerComponent", Obj::Int(bits))
        .with("ColorSpace", space)
}

fn be32(d: &[u8]) -> u32 { d.iter().take(4).fold(0, |v, b| v << 8 | *b as u32) }

/// Writes the JPEG or PNG file `src` as an image XObject. JPEG data and PNG data without transparency are copied as
/// they are.
pub(crate) fn embed(w: &mut Writer, src: &mut dyn Source) -> Result<Picture, Error> {
    let mut input = Input::new(src);
    let head = input.get(0, 8)?.to_vec();
    if is_png(&head) {
        png(w, input)
    } else {
        jpeg(w, input)
    }
}

fn jpeg(w: &mut Writer, mut input: Input) -> Result<Picture, Error> {
    if input.get(0, 2)? != [0xff, 0xd8] {
        return Err(Error::Image);
    }
    let mut at = 2u64;
    // Marker segments up to the frame header; each is at least 2 bytes long, so this ends.
    let (bits, height, width, channels) = loop {
        let d = input.get(at, 10)?;
        let &[0xff, marker, a, b, ref rest @ ..] = d else { return Err(Error::Image) };
        match marker {
            0xff => at += 1, // fill byte
            0xd8 | 0x01 | 0xd0..=0xd7 => at += 2,
            0xc0..=0xcf if ![0xc4, 0xc8, 0xcc].contains(&marker) => match *rest {
                [bits, h1, h0, w1, w0, n] => break (bits, (h1 as u32) << 8 | h0 as u32, (w1 as u32) << 8 | w0 as u32, n),
                _ => return Err(Error::Image),
            },
            0xd9 | 0xda => return Err(Error::Image),
            _ => at += 2 + ((a as u64) << 8 | b as u64).max(2),
        }
    };
    let space = match channels {
        1 => "DeviceGray",
        3 => "DeviceRGB",
        4 => "DeviceCMYK",
        _ => return Err(Error::Image),
    };
    if width == 0 || height == 0 {
        return Err(Error::Image);
    }
    let mut dict = xobject(width, height, bits as i64, Obj::name(space)).with("Filter", Obj::name("DCTDecode"));
    if channels == 4 {
        // CMYK JPEGs are stored inverted (Adobe).
        dict.set("Decode", Obj::Array([1, 0, 1, 0, 1, 0, 1, 0].map(Obj::Int).to_vec()));
    }
    let num = w.alloc();
    let len = input.len();
    w.begin_stream(num, dict, len);
    w.copy_range(input.source(), 0, len)?;
    w.end_stream();
    Ok(Picture { num, width, height })
}

/// The header of a PNG file and where its image data is.
struct Png {
    width: u32,
    height: u32,
    bits: u8,
    color: u8,
    interlaced: bool,
    palette: Vec<u8>,
    trns: Option<Vec<u8>>,
    idat: Vec<(u64, u64)>,
}

impl Png {
    fn channels(&self) -> usize {
        match self.color {
            2 => 3,
            4 => 2,
            6 => 4,
            _ => 1,
        }
    }
    fn row(&self, width: u32) -> usize { (width as usize * self.channels() * self.bits as usize).div_ceil(8) }
}

fn png_header(input: &mut Input) -> Result<Png, Error> {
    let d = input.get(0, 33)?;
    if d.len() < 33 || d[..8] != PNG || &d[12..16] != b"IHDR" {
        return Err(Error::Image);
    }
    let mut p = Png {
        width: be32(&d[16..]),
        height: be32(&d[20..]),
        bits: d[24],
        color: d[25],
        interlaced: d[28] == 1,
        palette: Vec::new(),
        trns: None,
        idat: Vec::new(),
    };
    let depth_ok = match p.color {
        0 => matches!(p.bits, 1 | 2 | 4 | 8 | 16),
        3 => matches!(p.bits, 1 | 2 | 4 | 8),
        2 | 4 | 6 => matches!(p.bits, 8 | 16),
        _ => false,
    };
    if !depth_ok || d[26] != 0 || d[27] != 0 || d[28] > 1 || p.width == 0 || p.height == 0 || p.width > 1 << 16 || p.height > 1 << 16 {
        return Err(Error::Image);
    }
    let mut at = 33u64;
    loop {
        let d = input.get(at, 8)?;
        if d.len() < 8 {
            break;
        }
        let (n, kind) = (be32(d) as u64, [d[4], d[5], d[6], d[7]]);
        let data = at + 8;
        // A file cut inside its image data keeps what it has.
        let have = n.min(input.len().saturating_sub(data));
        match &kind {
            b"PLTE" => p.palette = input.get(data, have.min(768) as usize)?.to_vec(),
            b"tRNS" => p.trns = Some(input.get(data, have.min(256) as usize)?.to_vec()),
            b"IDAT" if have > 0 => p.idat.push((data, have)),
            b"IEND" => break,
            _ => {}
        }
        at = data + n + 4;
    }
    p.palette.truncate(p.palette.len() / 3 * 3);
    if p.idat.is_empty() || p.color == 3 && p.palette.is_empty() {
        return Err(Error::Image);
    }
    Ok(p)
}

fn predictor(colors: usize, bits: u8, width: u32) -> Obj {
    Obj::Dict(
        Dict::new()
            .with("Predictor", Obj::Int(15))
            .with("Colors", Obj::Int(colors as i64))
            .with("BitsPerComponent", Obj::Int(bits as i64))
            .with("Columns", Obj::Int(width as i64)),
    )
}

/// Feeds the inflated image data of a PNG to `row`, one filter byte + row at a time.
fn png_rows(input: &mut Input, idat: &[(u64, u64)], size: usize, row: &mut dyn FnMut(&mut [u8]) -> bool) -> Result<(), Error> {
    let mut parts = idat.iter().copied();
    let (mut at, mut left, mut failed) = (0, 0, None);
    let mut line: Vec<u8> = Vec::with_capacity(size);
    let _ = inflate_to(
        &mut |out| {
            if left == 0 {
                let Some(next) = parts.next() else { return };
                (at, left) = next;
            }
            match input.run(at) {
                Ok(d) => {
                    let n = d.len().min(left as usize);
                    out.extend_from_slice(&d[..n]);
                    at += n as u64;
                    left -= n as u64;
                }
                Err(e) => failed = Some(e),
            }
        },
        &mut |mut part| {
            while !part.is_empty() {
                let n = part.len().min(size - line.len());
                line.extend_from_slice(&part[..n]);
                part = &part[n..];
                if line.len() == size {
                    if !row(&mut line) {
                        return false;
                    }
                    line.clear();
                }
            }
            true
        },
    );
    failed.map_or(Ok(()), Err)
}

/// An Adam7 image as plain rows with filter 0.
fn deinterlace(input: &mut Input, p: &Png) -> Result<Vec<u8>, Error> {
    const PASSES: [(u32, u32, u32, u32); 7] = [(0, 0, 8, 8), (4, 0, 8, 8), (0, 4, 4, 8), (2, 0, 4, 4), (0, 2, 2, 4), (1, 0, 2, 2), (0, 1, 1, 2)];
    let size = p.row(p.width) + 1;
    let total = size.checked_mul(p.height as usize).filter(|n| *n <= 256 << 20).ok_or(Error::Limit)?;
    let mut out = vec![0u8; total];
    let bits = p.channels() * p.bits as usize;
    let bpp = bits.div_ceil(8);
    let mut passes = PASSES.iter().filter(|q| p.width > q.0 && p.height > q.1);
    // The rows of all passes follow each other with changing widths: one byte at a time through a small state.
    let mut pass = passes.next();
    let (mut y, mut line, mut up): (u32, Vec<u8>, Vec<u8>) = (0, Vec::new(), Vec::new());
    png_rows(input, &p.idat, 1, &mut |b| {
        let Some(&(x0, y0, dx, dy)) = pass else { return false };
        let columns = (p.width - x0).div_ceil(dx);
        line.push(b[0]);
        if line.len() < p.row(columns) + 1 {
            return true;
        }
        let (kind, cur) = (line[0], &mut line[1..]);
        up.resize(cur.len(), 0);
        unfilter(kind, cur, &up, bpp);
        let to = (y0 + y * dy) as usize * size + 1;
        for i in 0..columns as usize {
            let x = x0 as usize + i * dx as usize;
            if bits >= 8 {
                out[to + x * bpp..to + (x + 1) * bpp].copy_from_slice(&cur[i * bpp..(i + 1) * bpp]);
            } else {
                let v = cur[i * bits / 8] >> (8 - bits - i * bits % 8) & ((1 << bits) - 1);
                out[to + x * bits / 8] |= v << (8 - bits - x * bits % 8);
            }
        }
        up.clear();
        up.extend_from_slice(cur);
        line.clear();
        y += 1;
        if y0 + y * dy >= p.height {
            y = 0;
            up.clear();
            pass = passes.next();
        }
        true
    })?;
    Ok(out)
}

fn png(w: &mut Writer, mut input: Input) -> Result<Picture, Error> {
    let p = png_header(&mut input)?;
    let (n, sample) = (p.channels(), p.bits.div_ceil(8) as usize);
    let space = match p.color {
        0 | 4 => Obj::name("DeviceGray"),
        3 => Obj::Array(vec![Obj::name("Indexed"), Obj::name("DeviceRGB"), Obj::Int(p.palette.len() as i64 / 3 - 1), Obj::Str(p.palette.clone())]),
        _ => Obj::name("DeviceRGB"),
    };
    let alpha = matches!(p.color, 4 | 6);
    let colors = if alpha { n - 1 } else { n };
    let num = w.alloc();
    let mut dict = xobject(p.width, p.height, p.bits as i64, space)
        .with("Filter", Obj::name("FlateDecode"))
        .with("DecodeParms", predictor(colors, p.bits, p.width));
    let table = p.trns.as_ref().filter(|t| p.color == 3 && t.iter().any(|a| *a < 255));
    if let Some(t) = p.trns.as_ref().filter(|t| !alpha && p.color != 3 && t.len() >= 2 * n) {
        // One colour is transparent: a colour key mask in the samples' own depth.
        let max = ((1u32 << p.bits) - 1) as u16;
        let key = t.chunks_exact(2).take(n).flat_map(|c| [(u16::from_be_bytes([c[0], c[1]]) & max) as i64; 2]);
        dict.set("Mask", Obj::Array(key.map(Obj::Int).collect()));
    }
    let size = p.row(p.width) + 1;
    let plain = if p.interlaced { Some(deinterlace(&mut input, &p)?) } else { None };
    // The rows of the image, deinterlaced or straight from the file.
    let rows = |input: &mut Input, row: &mut dyn FnMut(&mut [u8]) -> bool| match &plain {
        Some(d) => {
            for line in d.chunks_exact(size) {
                row(&mut line.to_vec());
            }
            Ok(())
        }
        None => png_rows(input, &p.idat, size, row),
    };
    if alpha || table.is_some() {
        // The samples of a row are filtered byte by byte per channel, so a filtered row splits into a filtered row of
        // colours and one of alpha: both keep the filters the PNG's encoder chose.
        let (mut color, mut veil) = (Deflater::new(Level::Fast), Deflater::new(Level::Fast));
        let (mut up, mut cur) = (vec![0u8; p.width as usize * sample], Vec::new());
        let (mut opaque, mut done, mut line) = (true, 0, Vec::new());
        rows(&mut input, &mut |d| {
            if done == p.height {
                return false;
            }
            done += 1;
            if alpha {
                (line.clear(), cur.clear());
                line.push(d[0]);
                for px in d[1..].chunks_exact(n * sample) {
                    line.extend_from_slice(&px[..colors * sample]);
                    cur.extend_from_slice(&px[colors * sample..]);
                }
                color.write(&line);
                veil.write(&d[..1]);
                veil.write(&cur);
                unfilter(d[0], &mut cur, &up, sample);
                opaque &= cur.iter().all(|a| *a == 255);
                std::mem::swap(&mut up, &mut cur);
            } else if let Some(t) = table {
                // Palette alpha: the colours are copied as they are, the mask is looked up.
                let bits = p.bits as usize;
                up.resize(size - 1, 0);
                unfilter(d[0], &mut d[1..], &up, 1);
                up.copy_from_slice(&d[1..]);
                line.clear();
                line.push(0);
                line.extend((0..p.width as usize).map(|x| {
                    let i = d[1 + x * bits / 8] >> (8 - bits - x * bits % 8) & ((1u16 << bits) - 1) as u8;
                    t.get(i as usize).copied().unwrap_or(255)
                }));
                veil.write(&line);
                opaque = false;
            }
            true
        })?;
        if !opaque {
            let m = w.alloc();
            let bits = if alpha { p.bits } else { 8 };
            let d = xobject(p.width, p.height, bits as i64, Obj::name("DeviceGray"))
                .with("Filter", Obj::name("FlateDecode"))
                .with("DecodeParms", predictor(1, bits, p.width));
            w.stream(m, d, &veil.finish());
            dict.set("SMask", Obj::reference(m));
        }
        if alpha {
            w.stream(num, dict, &color.finish());
            return Ok(Picture { num, width: p.width, height: p.height });
        }
    }
    match &plain {
        Some(d) => w.stream(num, dict, &deflate(d, Level::Fast)),
        None => {
            w.begin_stream(num, dict, p.idat.iter().map(|i| i.1).sum());
            for &(at, n) in &p.idat {
                w.copy_range(input.source(), at, n)?;
            }
            w.end_stream();
        }
    }
    Ok(Picture { num, width: p.width, height: p.height })
}

// ---- extraction -----------------------------------------------------------------------------------------------------

/// An image drawn by a page.
#[derive(Clone, Debug, PartialEq)]
pub struct ImageRef {
    pub id: Ref,
    pub width: u32,
    pub height: u32,
}

/// An extracted image.
#[derive(Clone, Debug, PartialEq)]
pub enum ImageData {
    /// The file as embedded.
    Jpeg(Vec<u8>),
    /// JPEG 2000, JBIG2 or CCITT data as embedded, with the name of its filter.
    Encoded(String, Vec<u8>),
    /// A PNG made from the samples (with the soft mask as alpha for grey and RGB images).
    Png(Vec<u8>),
}

/// Images of one page at most.
const MAX_IMAGES: usize = 4096;

impl Pdf<'_> {
    /// The image XObjects of a page's resources, those inside its forms included.
    pub fn images(&mut self, index: usize) -> Result<Vec<ImageRef>, Error> {
        self.renew();
        let page = self.page(index)?;
        let (mut out, mut seen, mut stack) = (Vec::new(), NumMap::default(), vec![page.get("Resources").clone()]);
        while let Some(res) = stack.pop() {
            let Obj::Dict(res) = self.resolve(&res)?.value else { continue };
            let Obj::Dict(x) = self.lookup(&res, "XObject")? else { continue };
            for (_, v) in &x.0 {
                let Some(id) = v.as_ref().filter(|r| seen.insert(r.num)) else { continue };
                let o = self.load(id)?;
                let Some(d) = o.dict().filter(|_| o.stream.is_some()) else { continue };
                let kind = d.get("Subtype");
                if kind.is_name("Form") {
                    stack.push(d.get("Resources").clone());
                } else if kind.is_name("Image") && out.len() < MAX_IMAGES {
                    let mut side = |k: &str| Ok(self.lookup(d, k)?.as_int().unwrap_or(0).clamp(0, 1 << 20) as u32);
                    out.push(ImageRef { id, width: side("Width")?, height: side("Height")? });
                }
            }
        }
        Ok(out)
    }

    /// The image `id` as a file.
    pub fn image(&mut self, id: Ref) -> Result<ImageData, Error> {
        self.renew();
        let o = self.load(id)?;
        let Some(d) = o.dict().cloned() else { return Err(Error::Image) };
        let (data, codec) = self.decode_to_codec(&o)?;
        if let Some((name, _)) = codec {
            return Ok(match &name[..] {
                b"DCTDecode" | b"DCT" => ImageData::Jpeg(data),
                _ => ImageData::Encoded(String::from_utf8_lossy(&name).into_owned(), data),
            });
        }
        let mut int = |k: &str| Ok(self.lookup(&d, k)?.as_int().unwrap_or(0));
        let (w, h, mut bits) = (int("Width")?, int("Height")?, int("BitsPerComponent")?);
        let stencil = *d.get("ImageMask") == Obj::Bool(true);
        if stencil {
            bits = 1;
        }
        if !(1..=1 << 16).contains(&w) || !(1..=1 << 16).contains(&h) || ![1, 2, 4, 8, 16].contains(&bits) || w * h > 1 << 27 {
            return Err(Error::Image);
        }
        let (w, h, bits) = (w as usize, h as usize, bits as usize);
        let space = if stencil { Space::Gray } else { self.space(d.get("ColorSpace"), 0)? };
        let n = space.channels();
        let inverted = matches!(self.lookup(&d, "Decode")?.as_array(), Some([a, ..]) if a.as_num() == Some(1.0)) && !matches!(space, Space::Indexed(..));
        let row = (w * n * bits).div_ceil(8);
        let sample = |x: usize, y: usize| -> u8 {
            // Sample `x` of row `y`, 8 bits (indexes unscaled).
            let at = y * row + x * bits / 8;
            let v = data.get(at).copied().unwrap_or(0);
            let v = if bits >= 8 { v } else { v >> (8 - bits - x * bits % 8) & ((1 << bits) - 1) as u8 };
            if matches!(space, Space::Indexed(..)) {
                return v;
            }
            let v = if bits < 8 { (v as u32 * 255 / ((1 << bits) - 1)) as u8 } else { v };
            if inverted {
                255 - v
            } else {
                v
            }
        };
        let mask = self.soft_mask(&d, w, h)?;
        let gray = matches!(space, Space::Gray);
        let mut out = Vec::with_capacity(h * (1 + w * 4));
        for y in 0..h {
            out.push(0);
            for x in 0..w {
                match &space {
                    Space::Gray => out.push(sample(x, y)),
                    Space::Rgb => out.extend((0..3).map(|c| sample(x * 3 + c, y))),
                    Space::Cmyk => {
                        let k = 255 - sample(x * 4 + 3, y) as u32;
                        out.extend((0..3).map(|c| ((255 - sample(x * 4 + c, y) as u32) * k / 255) as u8));
                    }
                    Space::Indexed(table) => {
                        let i = sample(x, y) as usize * 3;
                        out.extend((i..i + 3).map(|i| table.get(i).copied().unwrap_or(0)));
                    }
                }
                if let Some(m) = &mask {
                    out.push(m[y * w + x]);
                }
            }
        }
        let color = if gray { 0 } else { 2 } | if mask.is_some() { 4 } else { 0 };
        Ok(ImageData::Png(encode_png(w as u32, h as u32, color, &out)))
    }

    /// The soft mask of an image as 8-bit alpha of `w × h` (nearest neighbour); `None` without a readable one.
    fn soft_mask(&mut self, d: &Dict, w: usize, h: usize) -> Result<Option<Vec<u8>>, Error> {
        let o = self.resolve(d.get("SMask"))?;
        let Some(m) = o.dict().filter(|_| o.stream.is_some()) else { return Ok(None) };
        let mut int = |k: &str| Ok(self.lookup(m, k)?.as_int().unwrap_or(0));
        let (mw, mh, bits) = (int("Width")?, int("Height")?, int("BitsPerComponent")?);
        if mw < 1 || mh < 1 || mw * mh > 1 << 27 || ![1, 2, 4, 8, 16].contains(&bits) {
            return Ok(None);
        }
        let (data, None) = self.decode_to_codec(&o)? else { return Ok(None) };
        let (mw, mh, bits) = (mw as usize, mh as usize, bits as usize);
        let row = (mw * bits).div_ceil(8);
        let mut out = Vec::with_capacity(w * h);
        for y in 0..h {
            for x in 0..w {
                let x = x * mw / w;
                let v = data.get(y * mh / h * row + x * bits / 8).copied().unwrap_or(255);
                out.push(if bits >= 8 { v } else { ((v >> (8 - bits - x * bits % 8)) as u32 & ((1 << bits) - 1)) as u8 * (255 / ((1u32 << bits) - 1)) as u8 });
            }
        }
        Ok(Some(out))
    }

    fn space(&mut self, o: &Obj, depth: u32) -> Result<Space, Error> {
        let v = self.resolve(o)?.value;
        let (name, args) = match &v {
            Obj::Name(n) => (&n[..], &[][..]),
            Obj::Array(a) => (a.first().and_then(|n| n.as_name()).unwrap_or(b""), a.get(1..).unwrap_or(&[])),
            _ => return Err(Error::Image),
        };
        Ok(match (name, args) {
            (b"DeviceGray" | b"G" | b"CalGray", _) => Space::Gray,
            (b"DeviceRGB" | b"RGB" | b"CalRGB", _) => Space::Rgb,
            (b"DeviceCMYK" | b"CMYK", _) => Space::Cmyk,
            (b"ICCBased", [profile, ..]) => {
                let p = self.resolve(profile)?;
                match p.dict().map(|d| d.get("N").clone()) {
                    Some(n) => match self.resolve(&n)?.value.as_int() {
                        Some(1) => Space::Gray,
                        Some(4) => Space::Cmyk,
                        _ => Space::Rgb,
                    },
                    None => return Err(Error::Image),
                }
            }
            (b"Indexed" | b"I", [base, _, table]) if depth == 0 => {
                let base = self.space(base, 1)?;
                let t = self.resolve(table)?;
                let raw = if t.stream.is_some() { self.decode(&t)? } else { t.value.as_str().unwrap_or(&[]).to_vec() };
                Space::Indexed(match base {
                    Space::Gray => raw.iter().flat_map(|v| [*v; 3]).collect(),
                    Space::Cmyk => raw.chunks_exact(4).flat_map(|c| [0, 1, 2].map(|i| ((255 - c[i] as u32) * (255 - c[3] as u32) / 255) as u8)).collect(),
                    _ => raw,
                })
            }
            _ => return Err(Error::Image),
        })
    }
}

enum Space {
    Gray,
    Rgb,
    Cmyk,
    /// RGB triples.
    Indexed(Vec<u8>),
}

impl Space {
    fn channels(&self) -> usize {
        match self {
            Space::Gray | Space::Indexed(_) => 1,
            Space::Rgb => 3,
            Space::Cmyk => 4,
        }
    }
}

/// A PNG file from filtered 8-bit rows (`color`: the IHDR colour type).
pub(crate) fn encode_png(w: u32, h: u32, color: u8, rows: &[u8]) -> Vec<u8> {
    let mut out = PNG.to_vec();
    let mut chunk = |kind: &[u8; 4], d: &[u8]| {
        out.extend_from_slice(&(d.len() as u32).to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(d);
        out.extend_from_slice(&crc32(crc32(0, kind), d).to_be_bytes());
    };
    let mut head = [w.to_be_bytes(), h.to_be_bytes()].concat();
    head.extend_from_slice(&[8, color, 0, 0, 0]);
    chunk(b"IHDR", &head);
    chunk(b"IDAT", &deflate(rows, Level::Fast));
    chunk(b"IEND", &[]);
    out
}

/// The width, the height and the greys of a PNG of 8 bits that is not interlaced, as the canvas of a page makes them.
pub fn gray(png: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let d = png.get(..33).filter(|d| is_png(d) && d[24] == 8 && d[28] == 0)?;
    let (w, h, n) = (be32(&d[16..]), be32(&d[20..]), match d[25] { 0 => 1usize, 2 => 3, 4 => 2, 6 => 4, _ => return None });
    if w == 0 || h == 0 || w > 1 << 14 || h > 1 << 14 {
        return None;
    }
    let (mut data, mut at) = (Vec::new(), 33);
    while let Some(head) = png.get(at..at + 8) {
        let size = be32(head) as usize;
        if &head[4..8] == b"IDAT" {
            data.extend_from_slice(png.get(at + 8..(at + 8).checked_add(size)?)?);
        }
        at = at.checked_add(size)?.checked_add(12)?;
    }
    let row = w as usize * n;
    let (mut raw, _) = crate::flate::inflate(&data, (row + 1) * h as usize);
    if raw.len() != (row + 1) * h as usize {
        return None;
    }
    let (mut up, mut out) = (vec![0u8; row], Vec::with_capacity((w * h) as usize));
    for line in raw.chunks_exact_mut(row + 1) {
        let (kind, cur) = line.split_at_mut(1);
        unfilter(kind[0], cur, &up, n);
        out.extend(cur.chunks_exact(n).map(|p| if n > 2 { ((p[0] as u32 * 77 + p[1] as u32 * 151 + p[2] as u32 * 28) >> 8) as u8 } else { p[0] }));
        up.copy_from_slice(cur);
    }
    Some((w, h, out))
}
