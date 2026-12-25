//! Builds the PDFs of Inhouse Notes: exports (ARCHITECTURE §8.2), rebuilt sources (§4.5) and stripped 5.x files.

use crate::copy::Copier;
use crate::flate::{Deflater, Level};
use crate::image::{embed, is_png, Picture};
use crate::input::{Input, Source};
use crate::object::{write_dict, write_real, Dict, Obj};
use crate::page::PageInfo;
use crate::read::Pdf;
use crate::write::{Sink, Writer};
use crate::Error;
use crate::util::{order, NumMap};

/// Page `page` (0-based) of a source shown as page `slot` of the output.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Use {
    pub slot: usize,
    pub page: usize,
    /// [`Builder::ink`] will be called for this slot.
    pub inked: bool,
}

/// The ink layer of an earlier export, removed while copying: the content stream that is exactly `call` when it is
/// the page's last one, and the XObject `name`.
#[derive(Clone, Copy, Debug)]
pub struct StripInk<'a> {
    pub call: &'a str,
    pub name: &'a str,
}

/// A page's ink as a Form XObject.
pub struct Form<'a> {
    pub content: &'a str,
    /// The content as another file of this builder has it, compressed: used instead of `content`.
    pub packed: Option<(u64, u64)>,
    /// The coordinate space of the content, mapped onto the page: `[0 0 width height]`.
    pub size: (f64, f64),
    /// `images[k]` is drawn by the content as `/Im<k>`.
    pub images: &'a [Picture],
}

/// Which box of a copied page the ink covers.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Placement {
    /// The media box, unrotated: what every release up to 6.2 wrote.
    Media,
    /// What is seen on screen: the crop box, turned by `/Rotate`.
    Visible,
}

pub enum Keywords<'a> {
    Text(&'a str),
    /// `prefix` (plain ASCII) + base64(zlib(`data`)).
    Packed { prefix: &'a str, data: &'a [u8] },
}

/// The document information dictionary.
pub struct Info<'a> {
    pub title: &'a str,
    pub subject: &'a str,
    pub creator: &'a str,
    pub producer: &'a str,
    /// Creation and modification time, milliseconds since 1970 (UTC).
    pub time: f64,
    pub keywords: Keywords<'a>,
}

struct Page {
    dict: Dict,
    /// Content streams, already numbered for the output.
    contents: Vec<Obj>,
    info: PageInfo,
    copied: bool,
    /// Content streams of the source that only draw one form, `q /Name Do Q`: position and text.
    calls: Vec<(usize, Vec<u8>)>,
}

/// Around the page's own content. More than one level: content that leaves its last `q` open would otherwise keep its
/// clip and matrix for the ink. The line breaks end a comment the content may finish with.
const SAVE: &str = "q q q";
const RESTORE: &str = "\nQ Q Q\n";

/// Kids per node of the page tree.
const FAN: usize = 32;

/// Writes a document of a fixed number of page slots. Everything heavy goes to the sink as soon as it is known;
/// page dictionaries wait for [`Builder::finish`]. A slot that was never filled is left out.
pub struct Builder<'a> {
    w: Writer<'a>,
    pages: Vec<Option<Page>>,
    nums: Vec<u32>,
    states: u32,
    save: u32,
    restore: u32,
    call: Option<(String, u32)>,
    /// Content streams of drawn pages by what they draw.
    drawn: Vec<([u64; 2], bool, Option<Picture>, u32)>,
    files: Vec<(Vec<u8>, u32)>,
    /// Layers (optional content groups) of the copied pages, those hidden at first, and when that changes.
    layers: Vec<Obj>,
    hidden: Vec<Obj>,
    layer_events: Vec<Obj>,
    /// Bytes of ink compressed so far.
    inked: usize,
}

/// Ink (bytes) compressed at the best level. More than that in one file, thousands of strokes, is compressed about
/// five times faster and a tenth larger: the file must not keep its writer waiting for most of a minute.
const INK_BEST: usize = 6 << 20;
/// The same for the snapshot in the metadata.
const PACKED_BEST: usize = 12 << 20;

impl<'a> Builder<'a> {
    pub fn new(sink: &'a mut dyn Sink, slots: usize) -> Builder<'a> {
        let mut w = Writer::new(sink);
        let nums = (0..slots).map(|_| w.alloc()).collect();
        Builder { w, pages: (0..slots).map(|_| None).collect(), nums, states: 0, save: 0, restore: 0, call: None, drawn: Vec::new(), files: Vec::new(), layers: Vec::new(), hidden: Vec::new(), layer_events: Vec::new(), inked: 0 }
    }

    /// The graphics states the ink refers to: name, opacity, blend mode.
    pub fn states(&mut self, list: &[(&str, f64, &str)]) {
        let mut d = Dict::new();
        for (name, alpha, blend) in list {
            let gs = Dict::new()
                .with("Type", Obj::name("ExtGState"))
                .with("CA", Obj::Real(*alpha))
                .with("ca", Obj::Real(*alpha))
                .with("BM", Obj::name(blend));
            d.set(name, Obj::Dict(gs));
        }
        self.states = self.w.add(&Obj::Dict(d));
    }

    /// Copies pages of one source into their slots; `/Rotate`, boxes, content, resources and annotations stay as they
    /// are. Links to other pages of the source follow them when they are copied too. Pages the source does not have
    /// are skipped (their slots stay empty).
    pub fn copy(&mut self, pdf: &mut Pdf, uses: &[Use], strip: Option<StripInk>) -> Result<(), Error> {
        pdf.renew();
        let mut copier = Copier::new(true);
        for u in uses {
            if let (Some(node), Some(&num)) = (pdf.pages.get(u.page), self.nums.get(u.slot)) {
                if node.id.num != 0 && !copier.is_assigned(node.id.num) {
                    copier.assign(node.id.num, num);
                }
            }
        }
        for node in &pdf.pages {
            if !copier.is_assigned(node.id.num) {
                copier.assign(node.id.num, 0);
            }
        }
        for u in uses.iter().filter(|u| u.slot < self.nums.len()) {
            if u.page >= pdf.page_count() {
                continue;
            }
            // Each page has its own allowance: the same page may be used many times.
            pdf.renew();
            let mut dict = pdf.page(u.page)?;
            dict.remove("Parent");
            let info = pdf.geometry(&dict)?;
            let mut contents = pdf.content_parts(&dict)?;
            dict.remove("Contents");
            if u.inked || strip.is_some() {
                own_xobjects(pdf, &mut dict)?;
            }
            if let Some(s) = strip {
                strip_ink(pdf, &mut dict, &mut contents, s)?;
            }
            let mut calls = Vec::new();
            if u.inked {
                for (i, part) in contents.iter().enumerate() {
                    calls.extend(short_part(pdf, part)?.filter(|t| t.starts_with(b"q /") && t.ends_with(b" Do Q")).map(|t| (i, t)));
                }
            }
            let mut value = Obj::Dict(dict);
            copier.renumber(&mut self.w, &mut value);
            contents.iter_mut().for_each(|c| copier.renumber(&mut self.w, c));
            copier.drain(pdf, &mut self.w)?;
            let Obj::Dict(dict) = value else { continue };
            self.pages[u.slot] = Some(Page { dict, contents, info, copied: true, calls });
        }
        self.copy_layers(pdf, &mut copier)
    }

    /// Which layers of the copied pages are hidden is a property of the document: without it all of them show.
    fn copy_layers(&mut self, pdf: &mut Pdf, copier: &mut Copier) -> Result<(), Error> {
        pdf.renew();
        let root = pdf.trailer().get("Root").clone();
        let Obj::Dict(root) = pdf.resolve(&root)?.value else { return Ok(()) };
        let Obj::Dict(all) = pdf.lookup(&root, "OCProperties")? else { return Ok(()) };
        let state = match pdf.lookup(&all, "D")? {
            Obj::Dict(d) => d,
            _ => Dict::new(),
        };
        let w = &mut self.w;
        // Only layers that a copied page uses.
        let mut list = |pdf: &mut Pdf, d: &Dict, key: &str| -> Result<Vec<Obj>, Error> {
            let Obj::Array(mut a) = pdf.lookup(d, key)? else { return Ok(Vec::new()) };
            a.retain(|o| o.as_ref().is_some_and(|r| copier.is_assigned(r.num)));
            a.iter_mut().for_each(|o| copier.renumber(w, o));
            Ok(a)
        };
        let layers = list(pdf, &all, "OCGs")?;
        if pdf.lookup(&state, "BaseState")?.is_name("OFF") {
            let mut on = NumMap::default();
            list(pdf, &state, "ON")?.iter().filter_map(|o| o.as_ref()).for_each(|r| on.set(r.num, 1));
            self.hidden.extend(layers.iter().filter(|o| o.as_ref().is_some_and(|r| on.get(r.num).is_none())).cloned());
        } else {
            self.hidden.append(&mut list(pdf, &state, "OFF")?);
        }
        if let Obj::Array(events) = pdf.lookup(&state, "AS")? {
            for e in events.iter().take(100) {
                let Obj::Dict(mut e) = pdf.resolve(e)?.value else { continue };
                let used = list(pdf, &e, "OCGs")?;
                let (event, category) = (pdf.lookup(&e, "Event")?, pdf.lookup(&e, "Category")?);
                if !used.is_empty() {
                    e = Dict::new().with("Event", event).with("Category", category).with("OCGs", Obj::Array(used));
                    self.layer_events.push(Obj::Dict(e));
                }
            }
        }
        self.layers.extend(layers);
        Ok(())
    }

    /// The slot holds a page.
    pub fn is_filled(&self, slot: usize) -> bool { self.pages.get(slot).is_some_and(|p| p.is_some()) }

    /// A JPEG or PNG file as an image that any page can draw.
    pub fn image(&mut self, src: &mut dyn Source) -> Result<Picture, Error> { embed(&mut self.w, src) }

    /// A new page of `w × h` points: white if asked, then `image` over the whole page.
    pub fn draw(&mut self, slot: usize, w: f64, h: f64, white: bool, image: Option<Picture>) {
        let Some(page) = self.pages.get_mut(slot) else { return };
        let mut resources = Dict::new();
        if let Some(p) = image {
            resources.set("XObject", Obj::Dict(Dict::new().with("Bg", Obj::reference(p.num))));
        }
        let mut contents = Vec::new();
        if white || image.is_some() {
            let key = [w.to_bits(), h.to_bits()];
            let num = match self.drawn.iter().find(|d| (d.0, d.1, d.2) == (key, white, image)) {
                Some(d) => d.3,
                None => {
                    let mut s = b"q\n".to_vec();
                    let size = |s: &mut Vec<u8>, sep: &[u8]| {
                        write_real(s, w);
                        s.extend_from_slice(sep);
                        write_real(s, h);
                    };
                    if white {
                        s.extend_from_slice(b"1 1 1 rg\n0 0 ");
                        size(&mut s, b" ");
                        s.extend_from_slice(b" re\nf\n");
                    }
                    if image.is_some() {
                        size(&mut s, b" 0 0 ");
                        s.extend_from_slice(b" 0 0 cm\n/Bg Do\n");
                    }
                    s.extend_from_slice(b"Q\n");
                    let num = self.w.alloc();
                    self.w.stream(num, Dict::new(), &s);
                    self.drawn.push((key, white, image, num));
                    num
                }
            };
            contents.push(Obj::reference(num));
        }
        let rect = [0.0, 0.0, w, h];
        let dict = Dict::new().with("Type", Obj::name("Page")).with("MediaBox", Obj::Array(rect.map(Obj::Real).to_vec())).with("Resources", Obj::Dict(resources));
        *page = Some(Page { dict, contents, info: PageInfo { media: rect, view: rect, rotate: 0 }, copied: false, calls: Vec::new() });
    }

    /// Puts `/key true` into the page's dictionary: readers ignore it, [`Pdf::page`] has it.
    pub fn mark(&mut self, slot: usize, key: &str) {
        if let Some(page) = self.pages.get_mut(slot).and_then(|p| p.as_mut()) {
            page.dict.set(key, Obj::Bool(true));
        }
    }

    /// Puts `form` on the page as XObject `name`, drawn by one last content stream that is exactly `call`: removing
    /// that stream and that name gives the page back (see [`StripInk`]). The page's own content runs between saved
    /// states, so its graphics state cannot reach the ink.
    ///
    /// The source may already draw a form of that name. Without the form (sources that releases up to 6.2 rebuilt from
    /// their exports kept the call) the call goes, or the new ink would be drawn twice; with it (an exported page that
    /// another program put into another PDF) it is something to keep, under another name.
    ///
    /// Returns where the compressed content is in the file: with that and the file as `last`, [`Form::packed`] puts the
    /// same ink into the next one without drawing it again.
    pub fn ink(&mut self, slot: usize, call: &str, name: &str, form: &Form, placement: Placement, last: Option<&mut dyn Source>) -> Result<(u64, u64), Error> {
        let Some(page) = self.pages.get_mut(slot).and_then(|p| p.as_mut()) else { return Ok((0, 0)) };
        let mut images = Dict::new();
        for (k, p) in form.images.iter().enumerate().filter(|i| i.1.num != 0) {
            images.set(&format!("Im{k}"), Obj::reference(p.num));
        }
        let resources = Dict::new().with("ExtGState", Obj::reference(self.states)).with("XObject", Obj::Dict(images));
        let dict = Dict::new()
            .with("Type", Obj::name("XObject"))
            .with("Subtype", Obj::name("Form"))
            .with("BBox", Obj::Array([0.0, 0.0, form.size.0, form.size.1].map(Obj::Real).to_vec()))
            .with("Matrix", Obj::Array(matrix(&page.info, form.size, placement).map(Obj::Real).to_vec()))
            .with("Resources", Obj::Dict(resources));
        let num = self.w.alloc();
        let place = match (form.packed, last) {
            (Some((at, len)), Some(src)) => self.w.flate_from(num, dict, src, at, len)?,
            _ => {
                let level = if self.inked < INK_BEST { Level::Best } else { Level::Fast };
                self.inked += form.content.len();
                self.w.flate_at(num, dict, form.content.as_bytes(), level)
            }
        };
        // `own_xobjects` made both dictionaries direct.
        let mut resources = if let Some(Obj::Dict(d)) = page.dict.remove("Resources") { d } else { Dict::new() };
        let mut x = if let Some(Obj::Dict(d)) = resources.remove("XObject") { d } else { Dict::new() };
        let taken = x.get(name).clone();
        page.calls.retain(|c| c.1 == call.as_bytes());
        if taken != Obj::Null && !page.calls.is_empty() {
            let other = (0..).map(|n| format!("{name}{n}")).find(|n| !x.has(n)).unwrap_or_default();
            let part = self.w.alloc();
            self.w.stream(part, Dict::new(), format!("q /{other} Do Q").as_bytes());
            x.set(&other, taken);
            page.calls.iter().for_each(|c| page.contents[c.0] = Obj::reference(part));
        } else {
            page.calls.iter().rev().for_each(|c| drop(page.contents.remove(c.0)));
        }
        x.set(name, Obj::reference(num));
        resources.set("XObject", Obj::Dict(x));
        page.dict.set("Resources", Obj::Dict(resources));
        let plain = |w: &mut Writer, num: &mut u32, text: &str| {
            if *num == 0 {
                *num = w.alloc();
                w.stream(*num, Dict::new(), text.as_bytes());
            }
            Obj::reference(*num)
        };
        if page.copied {
            page.contents.insert(0, plain(&mut self.w, &mut self.save, SAVE));
            page.contents.push(plain(&mut self.w, &mut self.restore, RESTORE));
        }
        if self.call.as_ref().is_none_or(|c| c.0 != call) {
            self.call = Some((call.to_string(), 0));
        }
        if let Some((text, num)) = &mut self.call {
            page.contents.push(plain(&mut self.w, num, text));
        }
        Ok(place)
    }

    /// Embeds a file. JPEG and PNG files are stored as they are, others are compressed.
    pub fn attach(&mut self, name: &str, src: &mut dyn Source, time: f64) -> Result<(), Error> {
        let mut input = Input::new(src);
        let (png, len) = (is_png(input.get(0, 4)?), input.len());
        let jpeg = input.get(0, 2)? == [0xff, 0xd8];
        let params = Dict::new().with("Size", Obj::Int(len as i64)).with("ModDate", Obj::Str(date(time)));
        let mime = if png { "image/png" } else { "image/jpeg" };
        let dict = Dict::new().with("Type", Obj::name("EmbeddedFile")).with("Subtype", Obj::name(mime)).with("Params", Obj::Dict(params));
        let num = self.w.alloc();
        if png || jpeg {
            self.w.begin_stream(num, dict, len);
            self.w.copy_range(input.source(), 0, len)?;
            self.w.end_stream();
        } else {
            let (mut z, mut at) = (Deflater::new(Level::Fast), 0);
            while at < len {
                let d = input.run(at)?;
                z.write(d);
                at += d.len() as u64;
            }
            self.w.stream(num, dict.with("Filter", Obj::name("FlateDecode")), &z.finish());
        }
        let key = text_string(name);
        let spec = Dict::new()
            .with("Type", Obj::name("Filespec"))
            .with("F", Obj::Str(key.clone()))
            .with("UF", Obj::Str(key.clone()))
            .with("EF", Obj::Dict(Dict::new().with("F", Obj::reference(num))));
        let spec = self.w.add(&Obj::Dict(spec));
        self.files.push((key, spec));
        Ok(())
    }

    /// Writes the rest and returns the size of the file.
    pub fn finish(mut self, info: &Info) -> u64 {
        let filled: Vec<(u32, Page)> = self.nums.iter().copied().zip(std::mem::take(&mut self.pages)).filter_map(|(n, p)| Some((n, p?))).collect();
        // A balanced tree, level by level from the pages: `(number, pages below)`.
        let mut level: Vec<(u32, usize)> = filled.iter().map(|p| (p.0, 1)).collect();
        let mut nodes: Vec<(u32, Vec<(u32, usize)>)> = Vec::new();
        let mut parent = NumMap::default();
        loop {
            let mut up = Vec::with_capacity(level.len() / FAN + 1);
            for kids in level.chunks(FAN) {
                let num = self.w.alloc();
                kids.iter().for_each(|k| parent.set(k.0, num));
                up.push((num, kids.iter().map(|k| k.1).sum()));
                nodes.push((num, kids.to_vec()));
            }
            level = up;
            if level.len() <= 1 {
                break;
            }
        }
        if level.is_empty() {
            let num = self.w.alloc();
            nodes.push((num, Vec::new()));
            level.push((num, 0));
        }
        let top = level[0].0;
        let up = |num: u32| parent.get(num).map(Obj::reference);
        for (num, kids) in &nodes {
            let mut d = Dict::new()
                .with("Type", Obj::name("Pages"))
                .with("Count", Obj::Int(kids.iter().map(|k| k.1 as i64).sum()))
                .with("Kids", Obj::Array(kids.iter().map(|k| Obj::reference(k.0)).collect()));
            if let Some(p) = up(*num) {
                d.set("Parent", p);
            }
            self.w.object(*num, &Obj::Dict(d));
        }
        for (num, page) in filled {
            let mut d = page.dict;
            d.set("Type", Obj::name("Page"));
            d.set("Parent", up(num).unwrap_or_default());
            let mut contents = page.contents;
            match contents.len() {
                0 => {}
                1 => d.set("Contents", contents.remove(0)),
                _ => d.set("Contents", Obj::Array(contents)),
            }
            self.w.object(num, &Obj::Dict(d));
        }
        let mut catalog = Dict::new().with("Type", Obj::name("Catalog")).with("Pages", Obj::reference(top));
        if !self.files.is_empty() {
            let files = &self.files;
            let sorted = order(files.len(), &mut |a, b| files[a].0.cmp(&files[b].0));
            let names = sorted.iter().map(|i| &files[*i as usize]).flat_map(|(key, spec)| [Obj::Str(key.clone()), Obj::reference(*spec)]).collect();
            let tree = Dict::new().with("Names", Obj::Array(names));
            catalog.set("Names", Obj::Dict(Dict::new().with("EmbeddedFiles", Obj::Dict(tree))));
        }
        if !self.layers.is_empty() {
            let mut state = Dict::new().with("OFF", Obj::Array(self.hidden));
            if !self.layer_events.is_empty() {
                state.set("AS", Obj::Array(self.layer_events));
            }
            catalog.set("OCProperties", Obj::Dict(Dict::new().with("OCGs", Obj::Array(self.layers)).with("D", Obj::Dict(state))));
        }
        let catalog = self.w.add(&Obj::Dict(catalog));
        let num = self.w.alloc();
        write_info(&mut self.w, num, info);
        self.w.finish(catalog, num)
    }
}

/// The page's `/Resources` and their `/XObject` as dictionaries of its own: files share them between pages, and what
/// is added for one page must not show up on another.
fn own_xobjects(pdf: &mut Pdf, page: &mut Dict) -> Result<(), Error> {
    let mut resources = match pdf.lookup(page, "Resources")? {
        Obj::Dict(d) => d,
        _ => Dict::new(),
    };
    let x = match pdf.lookup(&resources, "XObject")? {
        Obj::Dict(d) => d,
        _ => Dict::new(),
    };
    resources.set("XObject", Obj::Dict(x));
    page.set("Resources", Obj::Dict(resources));
    Ok(())
}

/// Removes an XObject from a page prepared by [`own_xobjects`].
fn remove_xobject(page: &mut Dict, hit: impl Fn(&(Vec<u8>, Obj)) -> bool) -> bool {
    for e in page.0.iter_mut().filter(|e| e.0 == b"Resources") {
        let Obj::Dict(r) = &mut e.1 else { continue };
        for e in r.0.iter_mut().filter(|e| e.0 == b"XObject") {
            let Obj::Dict(x) = &mut e.1 else { continue };
            if let Some(i) = x.0.iter().position(&hit) {
                x.0.remove(i);
                return true;
            }
        }
    }
    false
}

fn strip_ink(pdf: &mut Pdf, page: &mut Dict, contents: &mut Vec<Obj>, s: StripInk) -> Result<(), Error> {
    remove_xobject(page, |e| e.0 == s.name.as_bytes());
    let mut texts = contents.iter().map(|c| short_part(pdf, c)).collect::<Result<Vec<_>, Error>>()?;
    let is = |part: Option<&Option<Vec<u8>>>, text: &str| part.is_some_and(|p| p.as_deref() == Some(text.as_bytes()));
    if is(texts.last(), s.call) {
        contents.pop();
        texts.pop();
        // What was put around the page's own content with it (`q … Q` up to 6.2).
        let pair = |save, restore: &str| is(texts.first(), save) && is(texts.last(), restore.trim());
        if contents.len() >= 2 && (pair(SAVE, RESTORE) || pair("q", "Q")) {
            contents.pop();
            contents.remove(0);
            texts.remove(0);
        }
    }
    // Calls of earlier exports that releases up to 6.2 left behind (see [`Builder::ink`]).
    let mut texts = texts.iter();
    contents.retain(|_| !is(texts.next(), s.call));
    Ok(())
}

/// The text of a content stream, if it is a short one: long ones are not read.
fn short_part(pdf: &mut Pdf, part: &Obj) -> Result<Option<Vec<u8>>, Error> {
    let o = pdf.resolve(part)?;
    Ok(if o.stream.is_some_and(|r| r.1 < 256) { Some(pdf.decode(&o)?.trim_ascii().to_vec()) } else { None })
}

/// The form's `[0 0 w h]` on the page.
fn matrix(page: &PageInfo, (w, h): (f64, f64), placement: Placement) -> [f64; 6] {
    let ([x0, y0, x1, y1], turn) = match placement {
        Placement::Media => (page.media, 0),
        Placement::Visible => (page.view, page.rotate),
    };
    let (dx, dy) = (x1 - x0, y1 - y0);
    match turn {
        90 => [0.0, dy / w, -dx / h, 0.0, x1, y0],
        180 => [-dx / w, 0.0, 0.0, -dy / h, x1, y1],
        270 => [0.0, -dy / w, dx / h, 0.0, x0, y1],
        _ => [dx / w, 0.0, 0.0, dy / h, x0, y0],
    }
}

/// A text string: ASCII as it is, anything else UTF-16 with its mark.
fn text_string(s: &str) -> Vec<u8> {
    if s.is_ascii() {
        return s.as_bytes().to_vec();
    }
    let mut out = vec![0xfe, 0xff];
    out.extend(s.encode_utf16().flat_map(|u| u.to_be_bytes()));
    out
}

/// `D:YYYYMMDDHHmmSSZ` of milliseconds since 1970 (civil-from-days, H. Hinnant).
fn date(ms: f64) -> Vec<u8> {
    let s = (ms / 1000.0).clamp(0.0, 253_402_300_799.0) as i64;
    let (days, s) = (s / 86400 + 719_468, s % 86400);
    let era = days / 146_097;
    let doe = days % 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let y = yoe + era * 400 + (m <= 2) as i64;
    format!("D:{y:04}{m:02}{d:02}{:02}{:02}{:02}Z", s / 3600, s / 60 % 60, s % 60).into_bytes()
}

/// Base64 without line breaks, for data that comes in pieces.
struct Base64 {
    held: Vec<u8>,
}

impl Base64 {
    fn put(&mut self, data: &[u8], last: bool, out: &mut Vec<u8>) {
        const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        self.held.extend_from_slice(data);
        let whole = if last { self.held.len() } else { self.held.len() / 3 * 3 };
        for c in self.held[..whole].chunks(3) {
            let v = c.iter().fold(0u32, |v, b| v << 8 | *b as u32) << (8 * (3 - c.len()));
            for i in 0..4 {
                out.push(if i <= c.len() { ABC[(v >> (18 - 6 * i)) as usize & 63] } else { b'=' });
            }
        }
        self.held.drain(..whole);
    }
}

fn write_info(w: &mut Writer, num: u32, info: &Info) {
    let mut d = Dict::new();
    for (k, v) in [("Title", info.title), ("Subject", info.subject), ("Creator", info.creator), ("Producer", info.producer)] {
        d.set(k, Obj::Str(text_string(v)));
    }
    d.set("CreationDate", Obj::Str(date(info.time)));
    d.set("ModDate", Obj::Str(date(info.time)));
    match info.keywords {
        Keywords::Text(t) => {
            if !t.is_empty() {
                d.set("Keywords", Obj::Str(text_string(t)));
            }
            w.object(num, &Obj::Dict(d));
        }
        // Kilobytes to megabytes: compressed twice on the way, in pieces.
        Keywords::Packed { prefix, data } => w.alone(num, |out| {
            let mut head = Vec::new();
            write_dict(&mut head, &d);
            head.truncate(head.len() - 2);
            head.extend_from_slice(b"/Keywords(");
            head.extend_from_slice(prefix.as_bytes());
            out.write(&head);
            let (mut z, mut b64, mut text) = (Deflater::new(if data.len() > PACKED_BEST { Level::Fast } else { Level::Best }), Base64 { held: Vec::new() }, Vec::new());
            let mut packed = |d: &[u8], last: bool| {
                text.clear();
                b64.put(d, last, &mut text);
                out.write(&text);
            };
            for part in data.chunks(64 << 10) {
                z.write(part);
                packed(&z.take(), false);
            }
            packed(&z.finish(), true);
            out.write(b")>>\n");
        }),
    }
}

/// An XObject to remove from a page's resources.
#[derive(Clone, Debug, PartialEq)]
pub enum Overlay {
    Name(String),
    Number(u32),
}

/// Writes the whole of `pdf` (catalog, pages, metadata, embedded files) without the given XObjects of its pages
/// (`(page, which)`, 0-based). Returns the size and how many were found and removed.
pub fn strip(pdf: &mut Pdf, sink: &mut dyn Sink, overlays: &[(usize, Overlay)]) -> Result<(u64, usize), Error> {
    pdf.renew();
    let mut changed: Vec<(u32, Dict)> = Vec::new();
    let mut removed = 0;
    for (index, which) in overlays {
        let Some(id) = pdf.pages.get(*index).map(|p| p.id.num).filter(|n| *n != 0) else { continue };
        let at = match changed.binary_search_by_key(&id, |c| c.0) {
            Ok(at) => at,
            Err(at) => {
                let mut d = pdf.page(*index)?;
                own_xobjects(pdf, &mut d)?;
                changed.insert(at, (id, d));
                at
            }
        };
        removed += remove_xobject(&mut changed[at].1, |e| match which {
            Overlay::Name(n) => e.0 == n.as_bytes(),
            Overlay::Number(n) => e.1.as_ref().is_some_and(|r| r.num == *n),
        }) as usize;
    }
    let mut w = Writer::new(sink);
    let mut copier = Copier::new(false);
    copier.changed = changed;
    let mut roots = Obj::Array(vec![pdf.trailer().get("Root").clone(), pdf.trailer().get("Info").clone()]);
    copier.renumber(&mut w, &mut roots);
    copier.drain(pdf, &mut w)?;
    let num = |i: usize| roots.as_array().and_then(|a| a[i].as_ref()).map_or(0, |r| r.num);
    let (root, info) = (num(0), num(1));
    if root == 0 {
        return Err(Error::NotPdf);
    }
    Ok((w.finish(root, info), removed))
}
