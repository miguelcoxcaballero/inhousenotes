//! Whole files: building, reading back, damage, hostile input. The files made here are also written to
//! `$IHN_PDF_OUT` when it is set, for independent readers (tests/v6/pdf/check.py).

use crate::flate::{adler32, crc32, deflate, Level};
use crate::testutil::Rng;
use crate::*;

const STATES: [(&str, f64, &str); 2] = [("GSn", 1.0, "Normal"), ("GSh3", 0.24, "Multiply")];
const CALL: &str = "q /IHN6Ink Do Q";

fn keep(name: &str, d: &[u8]) {
    if let Ok(dir) = std::env::var("IHN_PDF_OUT") {
        std::fs::write(format!("{dir}/{name}.pdf"), d).unwrap();
    }
}

/// How the test files store their structure.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Shape {
    Classic,
    Streams,
    Hybrid,
    /// A second section that replaces page 2.
    Updated,
    /// `startxref` and every offset are wrong.
    WrongOffsets,
    /// No table, no trailer.
    NoXref,
    /// Junk before the header.
    Shifted,
}
const SHAPES: [Shape; 7] = [Shape::Classic, Shape::Streams, Shape::Hybrid, Shape::Updated, Shape::WrongOffsets, Shape::NoXref, Shape::Shifted];

/// Writes objects by hand, so that the reader is not only tested against the writer of this crate.
struct Hand {
    out: Vec<u8>,
    at: Vec<(u32, usize)>,
}

impl Hand {
    fn new() -> Hand { Hand { out: b"%PDF-1.5\n%\x80\x81\x82\x83\n".to_vec(), at: Vec::new() } }
    fn obj(&mut self, num: u32, body: &str) {
        self.at.push((num, self.out.len()));
        self.out.extend(format!("{num} 0 obj\n{body}\nendobj\n").bytes());
    }
    fn stream(&mut self, num: u32, dict: &str, data: &[u8]) {
        self.at.push((num, self.out.len()));
        self.out.extend(format!("{num} 0 obj\n<<{dict}/Length {}>>\nstream\r\n", data.len()).bytes());
        self.out.extend(data);
        self.out.extend(b"\nendstream\nendobj\n");
    }
    fn table(&mut self, trailer: &str, wrong: usize) -> usize {
        let at = self.out.len();
        self.out.extend(b"xref\n0 1\n0000000000 65535 f \n");
        for (num, pos) in std::mem::take(&mut self.at) {
            self.out.extend(format!("{num} 1\n{:010} 00000 n \n", pos + wrong).bytes());
        }
        self.out.extend(format!("trailer\n<<{trailer}>>\nstartxref\n{}\n%%EOF\n", at + wrong * 3).bytes());
        at
    }
}

/// Four pages (nested tree, inherited attributes, shared resources), an image, an attachment, metadata.
fn sample(shape: Shape) -> Vec<u8> {
    let mut h = Hand::new();
    let hello = |n: u32| format!("BT /F1 24 Tf 40 {} Td (Page {n}) Tj ET /Pic Do", 100 + n * 20);
    let small: [(u32, &str); 10] = [
        (1, "<</Type/Catalog/Pages 2 0 R/Names<</EmbeddedFiles 12 0 R>>>>"),
        (2, "<</Type/Pages/Count 4/Kids[3 0 R 6 0 R]/MediaBox[0 0 300 400]/Resources 9 0 R>>"),
        (3, "<</Type/Pages/Parent 2 0 R/Count 2/Kids[4 0 R 5 0 R]/Rotate 90>>"),
        (4, "<</Type/Page/Parent 3 0 R/Contents 20 0 R>>"),
        (5, "<</Type/Page/Parent 3 0 R/Contents[21 0 R]/MediaBox[10 20 210 120]/CropBox[20 30 400 110]/Rotate -90/Annots[14 0 R]>>"),
        (6, "<</Type/Pages/Parent 2 0 R/Count 2/Kids[7 0 R 8 0 R]>>"),
        (7, "<</Type/Page/Parent 6 0 R/Contents 22 0 R>>"),
        (8, "<</Type/Page/Parent 6 0 R/Contents 23 0 R/CropBox[0 0 0 0]/Rotate 45>>"),
        (9, "<</Font<</F1 10 0 R>>/XObject 11 0 R>>"),
        (10, "<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>"),
    ];
    let more: [(u32, &str); 5] = [
        (11, "<</Pic 24 0 R>>"),
        (12, "<</Names[(a.bin)13 0 R]>>"),
        (13, "<</Type/Filespec/F(a.bin)/UF<FEFF00E100620063>/EF<</F 25 0 R>>>>"),
        (14, "<</Type/Annot/Subtype/Link/Rect[0 0 50 50]/Dest[7 0 R/Fit]/P 5 0 R>>"),
        (15, "<</Title<FEFF00430061006600E9>/Subject(\\223quoted\\224)/Keywords(STROKES_Z:!;IHN6:abc)>>"),
    ];
    let packed = matches!(shape, Shape::Streams | Shape::Hybrid);
    for (num, body) in small.iter().chain(&more) {
        if !packed {
            h.obj(*num, body);
        }
    }
    for n in 0..4 {
        match n {
            0 => h.stream(20, "", hello(1).as_bytes()),
            1 => h.stream(21, "/Filter/FlateDecode", &deflate(hello(2).as_bytes(), Level::Best)),
            2 => h.stream(22, "/Filter[/ASCIIHexDecode]", hello(3).bytes().map(|b| format!("{b:02x}")).collect::<String>().as_bytes()),
            _ => h.stream(23, "/Filter/Fl", &deflate(hello(4).as_bytes(), Level::Fast)),
        }
    }
    let mut rng = Rng::new(9);
    let pixels: Vec<u8> = (0..48).flat_map(|i| [i * 5, 255 - i * 5, rng.below(256) as u8]).collect();
    h.stream(24, "/Type/XObject/Subtype/Image/Width 8/Height 6/BitsPerComponent 8/ColorSpace/DeviceRGB/Filter/FlateDecode", &deflate(&pixels, Level::Best));
    h.stream(25, "/Type/EmbeddedFile/Params<</Size 6>>", b"endobj");
    let trailer = "/Root 1 0 R/Info 15 0 R/Size 40";
    if packed {
        let (mut head, mut body) = (String::new(), String::new());
        for (num, text) in small.iter().chain(&more) {
            head += &format!("{num} {} ", body.len());
            body += text;
            body += "\n";
        }
        h.stream(30, &format!("/Type/ObjStm/N 15/First {}/Filter/FlateDecode", head.len()), &deflate((head + &body).as_bytes(), Level::Best));
        let at = h.out.len();
        let mut rows = vec![0u8; 31 * 4];
        for i in 1..=15 {
            rows[i * 4..i * 4 + 4].copy_from_slice(&[2, 0, 30, i as u8 - 1]);
        }
        for (num, pos) in h.at.iter() {
            let i = *num as usize * 4;
            rows[i..i + 4].copy_from_slice(&[1, (*pos >> 8) as u8, *pos as u8, 0]);
        }
        // PNG "up" rows.
        let mut z = Vec::new();
        for (i, r) in rows.chunks(4).enumerate() {
            z.push(2);
            z.extend(r.iter().enumerate().map(|(k, v)| v.wrapping_sub(if i > 0 { rows[i * 4 - 4 + k] } else { 0 })));
        }
        let dict = format!("/Type/XRef/Index[0 31]/W[1 2 1]/Filter/FlateDecode/DecodeParms<</Predictor 12/Columns 4>>{trailer}");
        h.stream(31, &dict, &deflate(&z, Level::Best));
        h.at.pop();
        if shape == Shape::Streams {
            h.out.extend(format!("startxref\n{at}\n%%EOF").bytes());
        } else {
            h.table(&format!("{trailer}/XRefStm {at}"), 0);
        }
        return h.out;
    }
    let mut out = match shape {
        Shape::WrongOffsets => {
            h.table(trailer, 7);
            h.out
        }
        Shape::NoXref => {
            h.out.extend(b"trailer\n<</Info 15 0 R>>\n");
            h.out
        }
        _ => {
            let prev = h.table(trailer, 0);
            if shape == Shape::Updated {
                h.obj(5, "<</Type/Page/Parent 3 0 R/Contents 20 0 R/MediaBox[0 0 111 222]/Rotate 0>>");
                h.table(&format!("{trailer}/Prev {prev}"), 0);
            }
            h.out
        }
    };
    if shape == Shape::Shifted {
        out.splice(0..0, b"HTTP junk\r\n\r\n".iter().copied());
    }
    out
}

fn sizes(pdf: &mut Pdf) -> Vec<(f64, f64)> { (0..pdf.page_count()).map(|i| pdf.page_info(i).unwrap().size()).collect() }

fn all(pdf: &mut Pdf, a: &Attachment) -> Vec<u8> {
    let mut v = Vec::new();
    pdf.attachment_to(a, &mut |d| {
        v.extend_from_slice(d);
        true
    })
    .unwrap();
    v
}

#[test]
fn reads_every_shape_of_file() {
    for shape in SHAPES {
        let d = sample(shape);
        keep(&format!("in-{shape:?}"), &d);
        let mut src = &d[..];
        let mut pdf = Pdf::open(&mut src).unwrap();
        assert_eq!(pdf.was_rebuilt(), matches!(shape, Shape::WrongOffsets | Shape::NoXref), "{shape:?}");
        let second = if shape == Shape::Updated { (111.0, 222.0) } else { (80.0, 190.0) };
        assert_eq!(sizes(&mut pdf), [(400.0, 300.0), second, (300.0, 400.0), (300.0, 400.0)], "{shape:?}");
        if shape != Shape::Updated {
            assert_eq!(pdf.page_info(1).unwrap(), PageInfo { media: [10.0, 20.0, 210.0, 120.0], view: [20.0, 30.0, 210.0, 110.0], rotate: 270 });
        }
        for i in 0..4 {
            let n = if shape == Shape::Updated && i == 1 { 0 } else { i };
            assert!(String::from_utf8(pdf.content(i).unwrap()).unwrap().contains(&format!("(Page {})", n + 1)));
        }
        assert_eq!(pdf.info("Title").unwrap().as_deref(), Some("Café"));
        assert_eq!(pdf.info("Subject").unwrap().as_deref(), Some("\u{fb01}quoted\u{fb02}"));
        assert_eq!(pdf.info("Keywords").unwrap().as_deref(), Some("STROKES_Z:!;IHN6:abc"));
        assert_eq!(pdf.info("Author").unwrap(), None);
        let files = pdf.attachments().unwrap();
        assert_eq!(files.iter().map(|f| &f.name[..]).collect::<Vec<_>>(), ["ábc"]);
        assert_eq!(pdf.attachment_size(&files[0]).unwrap(), 6);
        assert_eq!(all(&mut pdf, &files[0]), b"endobj");
        let (at, n) = pdf.attachment_range(&files[0]).unwrap().unwrap();
        assert_eq!(&d[at as usize..(at + n) as usize], b"endobj");
        let images = pdf.images(0).unwrap();
        assert_eq!(images, [ImageRef { id: Ref { num: 24, gen: 0 }, width: 8, height: 6 }]);
        let ImageData::Png(png) = pdf.image(images[0].id).unwrap() else { panic!() };
        assert_eq!(&png[16..26], [0, 0, 0, 8, 0, 0, 0, 6, 8, 2]);
    }
}

/// An uncompressed-looking test picture: a PNG of the given colour type and depth, with varying filters.
fn png(w: u32, h: u32, color: u8, bits: u8, interlaced: bool, trns: Option<&[u8]>, rng: &mut Rng) -> Vec<u8> {
    let n = [1, 0, 3, 1, 2, 0, 4][color as usize];
    let row = |w: u32| (w as usize * n * bits as usize).div_ceil(8);
    let bpp = (n * bits as usize).div_ceil(8);
    let mut raw = Vec::new();
    let mut image = |w: u32, h: u32, raw: &mut Vec<u8>| {
        if w == 0 {
            return;
        }
        let mut up = vec![0u8; row(w)];
        for y in 0..h {
            let cur: Vec<u8> = (0..row(w)).map(|x| if color == 3 && bits == 8 { rng.below(16) as u8 } else { (x as u32 * 3 + y * 5 + rng.below(9)) as u8 }).collect();
            let kind = rng.below(5) as u8;
            raw.push(kind);
            for x in 0..cur.len() {
                let (a, b, c) = (if x >= bpp { cur[x - bpp] } else { 0 }, up[x], if x >= bpp { up[x - bpp] } else { 0 });
                let p = a as i32 + b as i32 - c as i32;
                let (pa, pb, pc) = ((p - a as i32).abs(), (p - b as i32).abs(), (p - c as i32).abs());
                let paeth = if pa <= pb && pa <= pc { a } else if pb <= pc { b } else { c };
                let guess = [0, a, b, ((a as u16 + b as u16) / 2) as u8, paeth][kind as usize];
                raw.push(cur[x].wrapping_sub(guess));
            }
            up = cur;
        }
    };
    if interlaced {
        for (x0, y0, dx, dy) in [(0, 0, 8, 8), (4, 0, 8, 8), (0, 4, 4, 8), (2, 0, 4, 4), (0, 2, 2, 4), (1, 0, 2, 2), (0, 1, 1, 2)] {
            image(w.saturating_sub(x0).div_ceil(dx), h.saturating_sub(y0).div_ceil(dy), &mut raw);
        }
    } else {
        image(w, h, &mut raw);
    }
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut chunk = |kind: &[u8; 4], d: &[u8]| {
        out.extend((d.len() as u32).to_be_bytes());
        out.extend(kind);
        out.extend(d);
        out.extend(crc32(crc32(0, kind), d).to_be_bytes());
    };
    chunk(b"IHDR", &[&w.to_be_bytes()[..], &h.to_be_bytes(), &[bits, color, 0, 0, interlaced as u8]].concat());
    if color == 3 {
        chunk(b"PLTE", &(0..(1usize << bits).min(16) * 3).map(|i| (i * 37) as u8).collect::<Vec<_>>());
    }
    if let Some(t) = trns {
        chunk(b"tRNS", t);
    }
    let z = deflate(&raw, Level::Best);
    for part in z.chunks(z.len().div_ceil(3)) {
        chunk(b"IDAT", part);
    }
    chunk(b"IEND", &[]);
    out
}

/// A 16 × 16 grey baseline JPEG (every block flat).
fn jpeg() -> Vec<u8> {
    let mut d = vec![0xff, 0xd8, 0xff, 0xe0, 0, 16, b'J', b'F', b'I', b'F', 0, 1, 1, 0, 0, 1, 0, 1, 0, 0];
    d.extend([0xff, 0xdb, 0, 67, 0]);
    d.extend([16; 64]);
    d.extend([0xff, 0xc0, 0, 11, 8, 0, 16, 0, 16, 1, 1, 0x11, 0]);
    // DC: categories 0 and 5; AC: only end of block.
    d.extend([0xff, 0xc4, 0, 21, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 5]);
    d.extend([0xff, 0xc4, 0, 20, 0x10, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    d.extend([0xff, 0xda, 0, 8, 1, 1, 0, 0, 63, 0]);
    // Block 1: DC +20 (01 10100) EOB (0); blocks 2–4: DC 0 (00) EOB (0).
    d.extend([0b0110_1000, 0b0000_0000, 0b0111_1111, 0xff, 0xd9]);
    d
}

fn info<'a>(title: &'a str, snapshot: &'a [u8]) -> Info<'a> {
    Info {
        title,
        subject: "Notas con S-Pen",
        creator: "Cuaderno Digital App",
        producer: "Inhouse Notes",
        time: 1_766_448_000_000.0,
        keywords: Keywords::Packed { prefix: "STROKES_Z:!;IHN6:", data: snapshot },
    }
}

fn unbase64(s: &str) -> Vec<u8> {
    let abc = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let v: Vec<u32> = s.trim_end_matches('=').chars().map(|c| abc.find(c).unwrap() as u32).collect();
    v.chunks(4).flat_map(|c| (0..c.len() - 1).map(|i| ((c.iter().enumerate().fold(0, |v, (k, b)| v | b << (18 - 6 * k))) >> (16 - 8 * i)) as u8).collect::<Vec<_>>()).collect()
}

#[test]
fn builds_an_export_and_rebuilds_its_source() {
    let mut rng = Rng::new(3);
    let snapshot: Vec<u8> = (0..200_001u32).map(|i| (i / 7) as u8 ^ rng.below(4) as u8).collect();
    let (jpg, pic) = (jpeg(), png(40, 30, 6, 8, false, None, &mut rng));
    for shape in SHAPES {
        let d = sample(shape);
        let build = || {
            let mut out = Vec::new();
            let mut b = Builder::new(&mut out, 7);
            b.states(&STATES);
            let mut src = &d[..];
            let mut pdf = Pdf::open(&mut src).unwrap();
            // Out of order, one page twice, one that does not exist.
            let uses = [(5, 0, false), (1, 1, true), (2, 0, true), (3, 3, true), (6, 9, true)].map(|(slot, page, inked)| Use { slot, page, inked });
            b.copy(&mut pdf, &uses, None).unwrap();
            assert!(b.is_filled(3) && !b.is_filled(6));
            let (a, c) = (b.image(&mut &jpg[..]).unwrap(), b.image(&mut &pic[..]).unwrap());
            assert_eq!((a.width, a.height, c.width, c.height), (16, 16, 40, 30));
            b.draw(0, 595.28, 841.89, true, Some(a));
            b.draw(4, 100.0, 50.0, true, None);
            let form = Form { content: "/GSn gs 1 0 0 RG 5 w 10 10 m 90 190 l S q 50 0 0 40 20 100 cm /Im0 Do Q", packed: None, size: (100.0, 200.0), images: &[c] };
            for slot in [0, 1, 2, 3] {
                b.ink(slot, CALL, "IHN6Ink", &form, Placement::Media, None).unwrap();
            }
            b.attach("zeta.png", &mut &pic[..], 0.0).unwrap();
            b.attach("álbum.jpg", &mut &jpg[..], 0.0).unwrap();
            b.attach("data.txt", &mut &b"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"[..], 0.0).unwrap();
            let n = b.finish(&info("Título (1)", &snapshot));
            assert_eq!(n, out.len() as u64);
            out
        };
        let out = build();
        assert!(out == build(), "the same input gives the same bytes");
        keep(&format!("out-{shape:?}"), &out);
        let mut src = &out[..];
        let mut pdf = Pdf::open(&mut src).unwrap();
        assert!(!pdf.was_rebuilt());
        let second = if shape == Shape::Updated { (111.0, 222.0) } else { (80.0, 190.0) };
        assert_eq!(sizes(&mut pdf), [(595.28, 841.89), second, (400.0, 300.0), (300.0, 400.0), (100.0, 50.0), (400.0, 300.0)], "{shape:?}");
        assert_eq!(pdf.info("Title").unwrap().as_deref(), Some("Título (1)"));
        assert_eq!(pdf.info("Creator").unwrap().as_deref(), Some("Cuaderno Digital App"));
        assert_eq!(pdf.info("CreationDate").unwrap().as_deref(), Some("D:20251223000000Z"));
        let k = pdf.info("Keywords").unwrap().unwrap();
        let (back, ok) = flate::inflate(&unbase64(k.strip_prefix("STROKES_Z:!;IHN6:").unwrap()), 1 << 20);
        assert!(ok.is_ok() && back == snapshot);
        let files = pdf.attachments().unwrap();
        assert_eq!(files.iter().map(|f| &f.name[..]).collect::<Vec<_>>(), ["data.txt", "zeta.png", "álbum.jpg"]);
        assert!(all(&mut pdf, &files[1]) == pic && all(&mut pdf, &files[2]) == jpg && all(&mut pdf, &files[0]).len() == 46);
        assert_eq!(files.iter().map(|f| pdf.attachment_size(f).unwrap()).collect::<Vec<_>>(), [46, pic.len() as u64, jpg.len() as u64]);
        for i in 0..6 {
            let text = String::from_utf8(pdf.content(i).unwrap()).unwrap();
            assert_eq!(text.trim_end().ends_with(CALL), i < 4, "{i}: {text}");
            // Page 6 is the same source page as page 3 without ink: its resources are its own.
            assert_eq!(pdf.images(i).unwrap().len(), [2, 2, 2, 2, 0, 1][i], "{i}");
        }
        // The link of source page 2 pointed to source page 3, which was not copied; `/P` follows the page.
        if shape != Shape::Updated {
            let page = pdf.page(1).unwrap();
            let annot = pdf.lookup(&page, "Annots").unwrap().as_array().unwrap()[0].clone();
            let annot = pdf.resolve(&annot).unwrap();
            assert_eq!(annot.dict().unwrap().get("Dest").as_array().unwrap()[0], Obj::Null);
            let p = annot.dict().unwrap().get("P").clone();
            assert_eq!(pdf.resolve(&p).unwrap().dict().unwrap().get("Contents"), page.get("Contents"));
        }

        // Rebuild of the source from the export: twice gives the same as once.
        let rebuild = |from: &[u8]| {
            let mut out = Vec::new();
            let mut b = Builder::new(&mut out, 4);
            let mut src = from;
            let mut pdf = Pdf::open(&mut src).unwrap();
            let uses = [(1, 1), (0, 2), (3, 3)].map(|(slot, page)| Use { slot, page, inked: false });
            b.copy(&mut pdf, &uses, Some(StripInk { call: CALL, name: "IHN6Ink" })).unwrap();
            b.draw(2, 595.28, 841.89, false, None);
            b.finish(&Info { title: "", subject: "", creator: "", producer: "x", time: 0.0, keywords: Keywords::Text("") });
            out
        };
        let source = rebuild(&out);
        keep(&format!("source-{shape:?}"), &source);
        let mut src = &source[..];
        let mut pdf = Pdf::open(&mut src).unwrap();
        assert_eq!(sizes(&mut pdf), [(400.0, 300.0), second, (595.28, 841.89), (300.0, 400.0)]);
        for i in [0, 1, 3] {
            assert_eq!(pdf.images(i).unwrap().len(), 1);
            let page = pdf.page(i).unwrap();
            assert_eq!(pdf.content_parts(&page).unwrap().len(), 1);
        }
        assert!(pdf.attachments().unwrap().is_empty());
    }
}

/// Sources that are themselves exports: a call left without its form goes, a form that is there is kept.
#[test]
fn ink_of_earlier_exports_is_not_drawn_twice_nor_lost() {
    let export = |from: &[u8], content: &str| {
        let (mut src, mut out) = (from, Vec::new());
        let mut pdf = Pdf::open(&mut src).unwrap();
        let mut b = Builder::new(&mut out, 1);
        b.copy(&mut pdf, &[Use { slot: 0, page: 0, inked: true }], None).unwrap();
        b.ink(0, CALL, "IHN6Ink", &Form { content, packed: None, size: (100.0, 200.0), images: &[] }, Placement::Media, None).unwrap();
        b.finish(&info("", b""));
        out
    };
    let rebuild = |from: &[u8]| {
        let (mut src, mut out) = (from, Vec::new());
        let mut pdf = Pdf::open(&mut src).unwrap();
        let mut b = Builder::new(&mut out, 1);
        b.copy(&mut pdf, &[Use { slot: 0, page: 0, inked: false }], Some(StripInk { call: CALL, name: "IHN6Ink" })).unwrap();
        b.finish(&info("", b""));
        out
    };
    let calls = |d: &[u8]| {
        let mut src = d;
        let mut pdf = Pdf::open(&mut src).unwrap();
        let text = String::from_utf8(pdf.content(0).unwrap()).unwrap();
        text.lines().filter(|l| l.contains("/IHN6Ink")).map(str::to_string).collect::<Vec<_>>()
    };
    let rebuilt_parts = |d: &[u8]| {
        let mut src = d;
        let mut pdf = Pdf::open(&mut src).unwrap();
        let page = pdf.page(0).unwrap();
        let parts = pdf.content_parts(&page).unwrap();
        parts.iter().map(|p| {
            let o = pdf.resolve(p).unwrap();
            pdf.decode(&o).unwrap()
        }).collect::<Vec<_>>()
    };
    // What a rebuild with pdf-lib left: `q`, the content, the call without its form, `Q`.
    let mut h = Hand::new();
    h.obj(1, "<</Type/Catalog/Pages 2 0 R>>");
    h.obj(2, "<</Type/Pages/Kids[3 0 R]/Count 1/MediaBox[0 0 100 200]>>");
    h.obj(3, "<</Type/Page/Parent 2 0 R/Contents[4 0 R 5 0 R 6 0 R 7 0 R]>>");
    h.stream(4, "", b"q");
    h.stream(5, "", b"0 0 9 9 re f");
    h.stream(6, "", CALL.as_bytes());
    h.stream(7, "", b"Q");
    h.table("/Root 1 0 R", 0);
    let first = export(&h.out, "1 1 5 5 re f");
    assert_eq!(calls(&first), [CALL]);
    assert_eq!(calls(&rebuild(&first)), [""; 0]);
    assert_eq!(calls(&rebuild(&h.out)), [""; 0]);
    assert_eq!(rebuilt_parts(&rebuild(&first)), [b"q".to_vec(), b"0 0 9 9 re f".to_vec(), b"Q".to_vec()]);
    // An exported page used as the source of another document.
    let second = export(&first, "2 2 5 5 re f");
    assert_eq!(calls(&second), ["q /IHN6Ink0 Do Q", CALL]);
    let source = rebuild(&second);
    assert_eq!(calls(&source), ["q /IHN6Ink0 Do Q"]);
    assert_eq!(calls(&export(&export(&source, "f"), "f")), ["q /IHN6Ink0 Do Q", "q /IHN6Ink1 Do Q", CALL]);
}

#[test]
fn strips_overlays_and_keeps_the_rest() {
    for shape in SHAPES {
        let d = sample(shape);
        let run = |overlays: &[(usize, Overlay)]| {
            let mut src = &d[..];
            let mut pdf = Pdf::open(&mut src).unwrap();
            let mut out = Vec::new();
            let (size, n) = strip(&mut pdf, &mut out, overlays).unwrap();
            assert_eq!(size, out.len() as u64);
            (out, n)
        };
        assert_eq!(run(&[(0, Overlay::Name("Nope".into())), (99, Overlay::Number(24))]).1, 0);
        let (out, n) = run(&[(0, Overlay::Name("Pic".into())), (2, Overlay::Number(24)), (0, Overlay::Number(24))]);
        assert_eq!(n, 2);
        keep(&format!("strip-{shape:?}"), &out);
        let mut src = &out[..];
        let mut pdf = Pdf::open(&mut src).unwrap();
        assert_eq!((0..4).map(|i| pdf.images(i).unwrap().len()).collect::<Vec<_>>(), [0, 1, 0, 1]);
        assert_eq!(sizes(&mut pdf).len(), 4);
        assert_eq!(pdf.info("Keywords").unwrap().as_deref(), Some("STROKES_Z:!;IHN6:abc"));
        let files = pdf.attachments().unwrap();
        assert_eq!(all(&mut pdf, &files[0]), b"endobj");
    }
}

#[test]
fn png_files_of_every_kind_keep_their_pixels() {
    let mut rng = Rng::new(4);
    let mut out = Vec::new();
    let mut files: Vec<Vec<u8>> = Vec::new();
    for (color, depths) in [(0u8, &[1u8, 2, 4, 8, 16][..]), (2, &[8, 16]), (3, &[1, 2, 4, 8]), (4, &[8, 16]), (6, &[8, 16])] {
        for &bits in depths {
            for interlaced in [false, true] {
                files.push(png(13, 11, color, bits, interlaced, None, &mut rng));
                if color == 3 {
                    files.push(png(13, 11, color, bits, interlaced, Some(&[0, 128]), &mut rng));
                }
            }
        }
    }
    files.push(png(13, 11, 0, 8, false, Some(&[0, 20]), &mut rng));
    files.push(png(1, 1, 6, 8, true, None, &mut rng));
    if let Ok(dir) = std::env::var("IHN_PDF_OUT") {
        for (i, f) in files.iter().enumerate() {
            std::fs::write(format!("{dir}/png-{i:02}.png"), f).unwrap();
        }
    }
    let mut b = Builder::new(&mut out, files.len());
    for (i, f) in files.iter().enumerate() {
        let p = b.image(&mut &f[..]).unwrap();
        b.draw(i, p.width as f64, p.height as f64, false, Some(p));
    }
    b.finish(&info("png", b""));
    keep("png-all", &out);
    let mut src = &out[..];
    let mut pdf = Pdf::open(&mut src).unwrap();
    for i in 0..files.len() {
        assert!(!pdf.images(i).unwrap().is_empty());
    }
    // Cut or wrong files give an error or a picture, never a panic.
    for f in &files {
        for _ in 0..40 {
            let mut f = f[..rng.below(f.len() as u32 + 1) as usize].to_vec();
            if !f.is_empty() {
                let i = rng.below(f.len() as u32) as usize;
                f[i] = rng.below(256) as u8;
            }
            let mut out = Vec::new();
            let _ = Builder::new(&mut out, 0).image(&mut &f[..]);
        }
    }
    assert_eq!(Builder::new(&mut Vec::new(), 0).image(&mut &b"GIF89a........"[..]), Err(Error::Image));
}

/// Uses everything of a file; whatever it is, this ends quickly and without a panic.
fn exercise(d: &[u8]) -> Result<usize, Error> {
    let mut src = d;
    let mut pdf = Pdf::open(&mut src)?;
    let n = pdf.page_count();
    for i in 0..n.min(6) {
        let _ = pdf.page_info(i);
        let _ = pdf.content(i);
        for image in pdf.images(i).unwrap_or_default() {
            let _ = pdf.image(image.id);
        }
    }
    let _ = pdf.info("Keywords");
    for a in pdf.attachments().unwrap_or_default() {
        let _ = pdf.attachment_size(&a);
        let _ = pdf.attachment_to(&a, &mut |_| true);
    }
    let mut out = Vec::new();
    let mut b = Builder::new(&mut out, n.min(6));
    let uses: Vec<Use> = (0..n.min(6)).map(|i| Use { slot: i, page: i, inked: true }).collect();
    let copied = b.copy(&mut pdf, &uses, Some(StripInk { call: "x", name: "Pic" }));
    b.finish(&info("", b""));
    if copied.is_ok() {
        Pdf::open(&mut &out[..]).unwrap();
    }
    let _ = strip(&mut pdf, &mut Vec::new(), &[(0, Overlay::Name("Pic".into()))]);
    Ok(n)
}

#[test]
fn every_truncation_is_handled() {
    for shape in SHAPES {
        let d = sample(shape);
        for end in 0..d.len() {
            let r = exercise(&d[..end]);
            // Once every page object is there, all pages are found again.
            if shape == Shape::Classic && end > d.len() / 2 {
                assert_eq!(r, Ok(4), "{end} of {}", d.len());
            }
        }
    }
}

#[test]
fn mutated_files_are_handled() {
    let mut rng = Rng::new(6);
    let words: [&[u8]; 14] = [b"obj", b"endobj", b"stream", b"endstream", b"<<", b">>", b"[", b"(", b" 0 R", b"/Kids", b"/Length", b"-1", b"99999999999", b"xref"];
    for shape in SHAPES {
        let d = sample(shape);
        for _ in 0..1500 {
            let mut d = d.clone();
            for _ in 0..1 + rng.below(6) {
                let i = rng.below(d.len() as u32) as usize;
                match rng.below(5) {
                    0 => d[i] = rng.below(256) as u8,
                    1 => d[i] = b"0123456789 /<>[]()"[rng.below(18) as usize],
                    2 => {
                        let w = words[rng.below(14) as usize];
                        d.splice(i..i, w.iter().copied());
                    }
                    3 => {
                        let n = (rng.below(40) as usize).min(d.len() - i);
                        d.drain(i..i + n);
                    }
                    _ => {
                        let (from, n) = (rng.below(d.len() as u32) as usize, rng.below(200) as usize);
                        let part = d[from..(from + n).min(d.len())].to_vec();
                        d.splice(i..i, part);
                    }
                }
                if d.is_empty() {
                    break;
                }
            }
            let _ = exercise(&d);
        }
    }
}

#[test]
fn hostile_structures_end() {
    let file = |objects: &[&str]| {
        let mut h = Hand::new();
        for (i, o) in objects.iter().enumerate() {
            h.obj(i as u32 + 1, o);
        }
        h.table("/Root 1 0 R", 0);
        h.out
    };
    // Cycles in the tree, in Parent, in references, in resources.
    assert_eq!(exercise(&file(&["<</Type/Catalog/Pages 2 0 R>>", "<</Type/Pages/Kids[2 0 R 3 0 R 2 0 R]>>", "<</Type/Page/Contents 4 0 R/Resources 5 0 R/MediaBox 4 0 R>>", "4 0 R", "<</XObject 5 0 R/A 5 0 R>>"])), Ok(1));
    // The same page a thousand times, and the same kid list again.
    let kids = "3 0 R ".repeat(1000);
    assert_eq!(exercise(&file(&["<</Type/Catalog/Pages 2 0 R>>", &format!("<</Type/Pages/Kids[{kids}]>>"), "<</Type/Page>>"])), Ok(1000));
    // A tree that doubles at every level is only walked once per node.
    let mut objects = vec!["<</Type/Catalog/Pages 2 0 R>>".to_string()];
    for i in 2..60 {
        objects.push(format!("<</Type/Pages/Kids[{} 0 R {} 0 R]>>", i + 1, i + 1));
    }
    objects.push("<</Type/Page>>".into());
    assert_eq!(exercise(&file(&objects.iter().map(|s| &s[..]).collect::<Vec<_>>())), Ok(2));
    // Xref sections that point at each other, an object stream inside itself, a bomb.
    let mut d = sample(Shape::Classic);
    let at = d.windows(6).position(|w| w == b"\nxref\n").unwrap() + 1;
    let text = String::from_utf8_lossy(&d[at..]).replace("/Size 40", &format!("/Prev {at}"));
    d.splice(at.., text.bytes());
    assert_eq!(exercise(&d), Ok(4));
    let zeros = vec![0u8; 80 << 20];
    let bomb = deflate(&zeros, Level::Fast);
    let mut h = Hand::new();
    h.obj(1, "<</Type/Catalog/Pages 2 0 R>>");
    h.obj(2, "<</Type/Pages/Kids[3 0 R]>>");
    h.obj(3, "<</Type/Page/Contents 4 0 R>>");
    h.stream(4, "/Filter[/FlateDecode]", &bomb);
    h.stream(5, "/Filter[/FlateDecode/FlateDecode/FlateDecode]", &deflate(&bomb, Level::Best));
    h.table("/Root 1 0 R", 0);
    let mut src = &h.out[..];
    let mut pdf = Pdf::open(&mut src).unwrap();
    assert_eq!(pdf.content(0), Err(Error::Limit));
    for junk in [&b""[..], b"%PDF-1.4", b"not a pdf at all", &[0; 5000], b"%PDF-1.7\nstartxref\n0\n%%EOF", b"startxref\n99999999999999999999"] {
        assert_eq!(exercise(junk), Err(Error::NotPdf));
    }
    // `obj` everywhere: the scan stays linear.
    let t = std::time::Instant::now();
    let _ = exercise(&b"1 0 obj<<".repeat(400_000));
    let _ = exercise(&b"1 0 obj[".repeat(400_000));
    let _ = exercise(&b"1 0 obj<</Length 3 0 R>>stream\n".repeat(100_000));
    let _ = exercise(&b"trailer<<".repeat(400_000));
    assert!(t.elapsed().as_secs() < 60, "{:?}", t.elapsed());
}

/// A source that counts what is read and a sink that takes ranges.
struct Big {
    data: Vec<u8>,
    read: u64,
}
impl Source for Big {
    fn size(&self) -> u64 { self.data.len() as u64 }
    fn read(&mut self, at: u64, buf: &mut [u8]) -> bool {
        self.read += buf.len() as u64;
        (&self.data[..]).read(at, buf)
    }
    fn key(&self) -> Option<u32> { Some(7) }
}
struct Splicer<'a> {
    from: &'a [u8],
    out: Vec<u8>,
    spliced: u64,
}
impl Sink for Splicer<'_> {
    fn write(&mut self, data: &[u8]) { self.out.extend_from_slice(data); }
    fn splice(&mut self, key: u32, at: u64, len: u64) -> bool {
        assert_eq!(key, 7);
        self.spliced += len;
        self.out.extend_from_slice(&self.from[at as usize..(at + len) as usize]);
        true
    }
}

#[test]
fn two_hundred_pages_with_images_pass_through_untouched() {
    let mut rng = Rng::new(8);
    let mut data = Vec::new();
    let pictures: Vec<Vec<u8>> = (0..200).map(|_| [jpeg(), (0..150_000).map(|_| rng.below(256) as u8).collect()].concat()).collect();
    {
        let mut b = Builder::new(&mut data, 200);
        for (i, p) in pictures.iter().enumerate() {
            let p = b.image(&mut &p[..]).unwrap();
            b.draw(i, 600.0, 800.0, true, Some(p));
        }
        b.finish(&info("big", b"snapshot"));
    }
    let copy = data.clone();
    let mut big = Big { data, read: 0 };
    let mut sink = Splicer { from: &copy, out: Vec::new(), spliced: 0 };
    let mut b = Builder::new(&mut sink, 200);
    b.states(&STATES);
    let mut pdf = Pdf::open(&mut big).unwrap();
    let uses: Vec<Use> = (0..200).map(|i| Use { slot: i, page: 199 - i, inked: true }).collect();
    b.copy(&mut pdf, &uses, None).unwrap();
    for i in 0..200 {
        b.ink(i, CALL, "IHN6Ink", &Form { content: "0 0 m 9 9 l S", packed: None, size: (800.0, 1000.0), images: &[] }, Placement::Media, None).unwrap();
    }
    b.finish(&info("copy", b"snapshot"));
    drop(pdf);
    assert_eq!(sink.spliced, pictures.iter().map(|p| p.len() as u64).sum::<u64>());
    // Only blocks with structure are read: the images' own bytes are not needed.
    assert!(big.read < copy.len() as u64 * 6 / 10, "{} of {}", big.read, copy.len());
    let out = sink.out;
    let mut src = &out[..];
    let mut pdf = Pdf::open(&mut src).unwrap();
    assert_eq!(pdf.page_count(), 200);
    for i in [0, 57, 199] {
        let images = pdf.images(i).unwrap();
        assert!(pdf.image(images[0].id).unwrap() == ImageData::Jpeg(pictures[199 - i].clone()));
    }
    assert_ne!(adler32(1, &out), 1);
}

#[test]
fn the_visible_box_can_carry_the_ink() {
    // What `Placement::Visible` maps the form's corners to, for every rotation: bottom left, bottom right, top left as
    // seen on screen.
    let d = sample(Shape::Classic);
    let mut src = &d[..];
    let mut pdf = Pdf::open(&mut src).unwrap();
    let mut out = Vec::new();
    let mut b = Builder::new(&mut out, 2);
    b.states(&STATES);
    b.copy(&mut pdf, &[Use { slot: 0, page: 0, inked: true }, Use { slot: 1, page: 1, inked: true }], None).unwrap();
    let form = Form { content: "0 0 m 100 0 l S", packed: None, size: (100.0, 200.0), images: &[] };
    b.ink(0, CALL, "IHN6Ink", &form, Placement::Visible, None).unwrap();
    b.ink(1, CALL, "IHN6Ink", &form, Placement::Visible, None).unwrap();
    b.finish(&info("", b""));
    let mut src = &out[..];
    let mut pdf = Pdf::open(&mut src).unwrap();
    let mut corner = |i: usize, (u, v): (f64, f64)| {
        let page = pdf.page(i).unwrap();
        let r = pdf.lookup(&page, "Resources").unwrap();
        let x = pdf.lookup(r.as_dict().unwrap(), "XObject").unwrap();
        let f = pdf.resolve(x.as_dict().unwrap().get("IHN6Ink")).unwrap();
        let m: Vec<f64> = f.dict().unwrap().get("Matrix").as_array().unwrap().iter().map(|v| v.as_num().unwrap()).collect();
        (m[0] * u + m[2] * v + m[4], m[1] * u + m[3] * v + m[5])
    };
    // Turned 90° clockwise: the page's bottom right corner is seen at the bottom left.
    assert_eq!([corner(0, (0.0, 0.0)), corner(0, (100.0, 0.0)), corner(0, (0.0, 200.0))], [(300.0, 0.0), (300.0, 400.0), (0.0, 0.0)]);
    // 270°: the crop box's top left corner.
    assert_eq!([corner(1, (0.0, 0.0)), corner(1, (100.0, 0.0)), corner(1, (0.0, 200.0))], [(20.0, 110.0), (20.0, 30.0), (210.0, 110.0)]);
}

#[test]
fn hidden_layers_stay_hidden() {
    for (state, hidden) in [("/OFF[5 0 R 6 0 R]", 1), ("/BaseState/OFF/ON[4 0 R]", 1), ("/BaseState/OFF", 2), ("/OFF[]", 0)] {
        let mut h = Hand::new();
        h.obj(1, &format!("<</Type/Catalog/Pages 2 0 R/OCProperties<</OCGs[4 0 R 5 0 R 6 0 R]/D<<{state}/AS[<</Event/Print/Category[/Print]/OCGs[6 0 R 5 0 R]>>]>>>>>>"));
        h.obj(2, "<</Type/Pages/Kids[3 0 R]>>");
        h.obj(3, "<</Type/Page/Resources<</Properties<</A 4 0 R/B 5 0 R>>>>>>");
        for i in 4..7 {
            h.obj(i, &format!("<</Type/OCG/Name({i})>>"));
        }
        h.table("/Root 1 0 R", 0);
        let mut out = Vec::new();
        let mut b = Builder::new(&mut out, 1);
        b.copy(&mut Pdf::open(&mut &h.out[..]).unwrap(), &[Use { slot: 0, page: 0, inked: false }], None).unwrap();
        b.finish(&info("", b""));
        let mut src = &out[..];
        let mut pdf = Pdf::open(&mut src).unwrap();
        let root = pdf.resolve(&pdf.trailer().get("Root").clone()).unwrap();
        let all = root.dict().unwrap().get("OCProperties").as_dict().unwrap().clone();
        let d = all.get("D").as_dict().unwrap();
        // Layer 6 is not on the page.
        assert_eq!((all.get("OCGs").as_array().unwrap().len(), d.get("OFF").as_array().unwrap().len()), (2, hidden), "{state}");
        assert_eq!(d.get("AS").as_array().unwrap()[0].as_dict().unwrap().get("OCGs").as_array().unwrap().len(), 1);
    }
}
