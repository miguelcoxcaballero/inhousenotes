//! The two page templates that ship as SVG images (`icons/agenda.svg`, `icons/diary.svg`), drawn with canvas commands:
//! Android has no SVG decoder. Only what these files use is understood: filled and stroked paths of relative
//! `m l q c z` in one page-sized clip.

use ihn_core::codec::Writer;
use ihn_core::render::cmd::op;
use std::sync::OnceLock;

struct Path {
    fill: Option<String>,
    /// Colour and width.
    stroke: Option<(String, f64)>,
    ops: Vec<u8>,
}

pub struct Template {
    w: f64,
    h: f64,
    paths: Vec<Path>,
}

fn attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let at = tag.find(&format!(" {name}=\""))? + name.len() + 3;
    tag[at..].split('"').next()
}

fn commands(d: &str) -> Vec<u8> {
    let mut w = Writer::default();
    let (mut x, mut y, mut sx, mut sy) = (0.0, 0.0, 0.0, 0.0);
    for part in d.split_inclusive(|c: char| c.is_ascii_alphabetic()).scan(None, |last, s| {
        // Each piece ends with the letter of the next one.
        let (nums, next) = s.char_indices().next_back().filter(|c| c.1.is_ascii_alphabetic()).map_or((s, None), |(i, c)| (&s[..i], Some(c)));
        let out = last.map(|c: char| (c, nums));
        *last = next;
        Some(out)
    }) {
        let Some((c, nums)) = part else { continue };
        let n: Vec<f64> = nums.split([' ', ',']).filter_map(|v| v.parse().ok()).collect();
        let step = match c {
            'q' => 4,
            'c' => 6,
            _ => 2,
        };
        for (i, a) in n.chunks_exact(step).enumerate() {
            w.u8(match c {
                'm' if i == 0 => op::MOVE_TO,
                'q' => op::QUAD_TO,
                'c' => op::BEZIER_TO,
                _ => op::LINE_TO,
            });
            for p in a.chunks_exact(2) {
                w.f64(x + p[0]);
                w.f64(y + p[1]);
            }
            (x, y) = (x + a[step - 2], y + a[step - 1]);
            if c == 'm' && i == 0 {
                (sx, sy) = (x, y);
            }
        }
        if c == 'z' {
            w.u8(op::CLOSE_PATH);
            (x, y) = (sx, sy);
        }
    }
    // A trailing `z` has no numbers after it.
    if d.ends_with('z') {
        w.u8(op::CLOSE_PATH);
    }
    w.buf
}

impl Template {
    pub fn named(url: &str) -> Option<&'static Template> {
        static AGENDA: OnceLock<Template> = OnceLock::new();
        static DIARY: OnceLock<Template> = OnceLock::new();
        let file = url.split(['?', '#']).next()?.rsplit("icons/").next()?;
        match file {
            "agenda.svg" => Some(AGENDA.get_or_init(|| Template::parse(include_str!("../../../../icons/agenda.svg")))),
            "diary.svg" => Some(DIARY.get_or_init(|| Template::parse(include_str!("../../../../icons/diary.svg")))),
            _ => None,
        }
    }

    fn parse(svg: &str) -> Template {
        let view: Vec<f64> = attr(svg, "viewBox").unwrap_or("").split(' ').filter_map(|v| v.parse().ok()).collect();
        let body = svg.split("</clipPath>").nth(1).unwrap_or(svg);
        let mut paths = Vec::new();
        for tag in body.split("<path").skip(1) {
            let ink = |name: &str| attr(tag, name).filter(|v| *v != "none").map(String::from);
            let fill = ink("fill").filter(|_| attr(tag, "fill-opacity").is_none_or(|o| o.parse() != Ok(0.0)));
            let stroke = ink("stroke").map(|c| (c, attr(tag, "stroke-width").and_then(|v| v.parse().ok()).unwrap_or(1.0)));
            if fill.is_some() || stroke.is_some() {
                paths.push(Path { fill, stroke, ops: commands(attr(tag, "d").unwrap_or("")) });
            }
        }
        Template { w: view[2], h: view[3], paths }
    }

    /// `naturalWidth`, `naturalHeight`: an SVG without a size of its own is 150 px high.
    pub fn size(&self) -> (f64, f64) { ((150.0 * self.w / self.h).round(), 150.0) }

    /// `drawImage(image, …args)` with 2, 4 or 8 numbers.
    pub fn draw(&self, w: &mut Writer, a: &[f64]) {
        let (nw, nh) = self.size();
        let (s, d) = match a.len() {
            8 => ([a[0], a[1], a[2], a[3]], [a[4], a[5], a[6], a[7]]),
            4 => ([0.0, 0.0, nw, nh], [a[0], a[1], a[2], a[3]]),
            _ => ([0.0, 0.0, nw, nh], [a[0], a[1], nw, nh]),
        };
        let num = |w: &mut Writer, op: u8, v: &[f64]| {
            w.u8(op);
            v.iter().for_each(|v| w.f64(*v));
        };
        let text = |w: &mut Writer, op: u8, v: &str| {
            w.u8(op);
            w.str(v);
        };
        w.u8(op::SAVE);
        w.u8(op::BEGIN_PATH);
        num(w, op::RECT, &d);
        w.u8(op::CLIP);
        let (kx, ky) = (d[2] / s[2], d[3] / s[3]);
        num(w, op::TRANSLATE, &[d[0] - s[0] * kx, d[1] - s[1] * ky]);
        num(w, op::SCALE, &[kx * nw / self.w, ky * nh / self.h]);
        // Page templates are stroked solid with butt caps and round joins.
        w.raw(&[op::LINE_CAP, 0, op::LINE_JOIN, 0, op::LINE_DASH, 0]);
        for p in &self.paths {
            w.u8(op::BEGIN_PATH);
            w.raw(&p.ops);
            if let Some(c) = &p.fill {
                text(w, op::FILL_STYLE, c);
                w.u8(op::FILL);
            }
            if let Some((c, width)) = &p.stroke {
                text(w, op::STROKE_STYLE, c);
                num(w, op::LINE_WIDTH, &[*width]);
                w.u8(op::STROKE);
            }
        }
        w.u8(op::RESTORE);
    }
}
