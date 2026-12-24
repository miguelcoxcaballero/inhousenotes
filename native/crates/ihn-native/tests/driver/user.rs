//! What a person does and sees: taps, pens, keys, the texts on the screen, and the answers of the platform.

use super::raster::Raster;
use super::*;
use ihn_app::abi::ptr;
use ihn_core::render::cmd::op as cmd;
use ihn_ui::tree::Id;

pub use ihn_app::abi::ptr::{MOUSE, PEN, TOUCH};
pub const BEN: &str = "ben@example.test";
pub const CHO: &str = "cho@example.test";
pub const DOWN: u8 = 1;
pub const MOVE: u8 = 2;
pub const UP: u8 = 3;
pub const CANCEL: u8 = 4;
pub const HOVER: u8 = 5;

type P = (f64, f64);

// 0: the next JPEG is kept back; then: its request.
thread_local!(static HELD: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) });
/// The JPEG of a canvas; when the test looks at canvases each one is another (what follows the end of a JPEG is no part of it).
fn jpeg() -> Vec<u8> {
    static N: AtomicU32 = AtomicU32::new(0);
    let mut b = include_bytes!("../white.jpg").to_vec();
    if WATCHED.get() {
        b.extend(N.fetch_add(1, Ordering::Relaxed).to_le_bytes());
    }
    b
}
/// The next JPEG of a canvas takes until [`Phone::finish_jpeg`].
pub fn hold_jpeg() { HELD.set(Some(0)) }
pub fn jpeg_is_held() -> bool { HELD.get().is_some_and(|r| r != 0) }
thread_local!(static WATCHED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });
/// From here on this test also draws what the phones draw on their canvases ([`Phone::inked`]).
pub fn watched() { WATCHED.set(true) }
pub fn raster() -> Option<Box<Raster>> { WATCHED.get().then(Default::default) }
fn dark(p: [u8; 4]) -> bool { p[0] < 160 && p[3] > 128 }

/// The answer of the device to `op`; none: it cannot do that.
pub fn answer(d: &Device, code: u8, args: &[u8]) -> Option<Vec<u8>> {
    let mut r = Reader::new(args);
    let mut w = Writer::default();
    match code {
        op::PICK_FILES => {
            r.str()?;
            r.u8()?;
            files(&mut w, &r.str()?.to_string(), std::mem::take(&mut *d.pick.lock().unwrap()));
        }
        op::SELECT => w.i32(*d.option.lock().unwrap()),
        op::IMAGE_DECODE => {
            for v in image_size(&std::fs::read(r.str()?).ok()?) {
                w.u32(v);
            }
        }
        op::PDF_RENDER => {
            let (_, _, scale) = (r.str()?, r.u32()?, r.f64()?);
            r.u32()?;
            r.str()?;
            r.f64()?;
            let white = include_bytes!("../white.jpg");
            std::fs::write(r.str()?, white).ok()?;
            w.u32((595.28 * scale) as u32);
            w.u32((841.89 * scale) as u32);
            w.f64(white.len() as f64);
        }
        op::SAVE_PDF => {
            let bytes = std::fs::read(r.str()?).ok()?;
            d.saved.lock().unwrap().push((r.str()?.into(), bytes));
            w.str("Saved in Downloads");
        }
        op::CLIPBOARD_READ => return None,
        op::UPDATE_SETTINGS | op::OPEN_URL | op::SHARE | op::CLIPBOARD_WRITE | op::NOTIFY | op::FULLSCREEN | op::BACKGROUND_SYNC | op::EXIT => {}
        _ => return None,
    }
    Some(w.buf)
}

/// `u32 n, n × file`, with the files written below `dir`.
pub fn files(w: &mut Writer, dir: &str, list: Vec<(String, String, Vec<u8>)>) {
    static N: AtomicU32 = AtomicU32::new(0);
    w.u32(list.len() as u32);
    for (name, mime, bytes) in list {
        let path = format!("{dir}/picked-{}", N.fetch_add(1, Ordering::Relaxed));
        std::fs::write(&path, &bytes).unwrap();
        w.str(&path);
        w.str(&name);
        w.str(&mime);
        w.f64(bytes.len() as f64);
        w.f64(1_793_354_400_000.0);
    }
}

fn image_size(b: &[u8]) -> [u32; 2] {
    let at = |i: usize| u32::from_be_bytes(b[i..i + 4].try_into().unwrap());
    if b.starts_with(b"\x89PNG") { [at(16), at(20)] } else { [220, 311] }
}

/// Answers what the canvas commands of a stream ask for, and counts the ones that draw.
pub fn canvases(remote: &Remote, stream: &[u8], raster: &mut Option<Box<Raster>>) -> u32 {
    let (mut at, mut drawn) = (0, 0);
    while at < stream.len() {
        let n = u32::from_le_bytes(stream[at + 2..at + 6].try_into().unwrap()) as usize;
        if stream[at..at + 2] == [2, 1] {
            drawn += batch(remote, &stream[at + 6..at + 6 + n], raster).expect("a canvas batch");
        }
        at += 6 + n;
    }
    drawn
}
fn batch(remote: &Remote, bytes: &[u8], raster: &mut Option<Box<Raster>>) -> Option<u32> {
    let (mut r, mut drawn) = (Reader::new(bytes), 0);
    let r = &mut r;
    while !r.is_empty() {
        let code = r.u8()?;
        let (mut ints, mut text, mut floats) = (vec![], "", 0);
        match code {
            cmd::SAVE | cmd::RESTORE | cmd::BEGIN_PATH | cmd::CLIP | cmd::PATH_END | cmd::CLOSE_PATH => {}
            cmd::STROKE | cmd::FILL => drawn += 1,
            cmd::STROKE_PATH | cmd::FILL_PATH => {
                drawn += 1;
                ints.push(r.u32()?);
            }
            cmd::DROP | cmd::SELECT | cmd::PATH_BEGIN | cmd::PATH_DROP | cmd::IMAGE_DROP => ints.push(r.u32()?),
            cmd::WIDTH | cmd::HEIGHT | cmd::BIND => ints = vec![r.u32()?, r.u32()?],
            cmd::CTX => ints = vec![r.u32()?, r.u8()? as u32],
            cmd::CREATE => {
                ints.push(r.u32()?);
                if r.u8()? != 0 {
                    ints.extend([r.u32()?, r.u32()?]);
                }
            }
            cmd::SET_TRANSFORM | cmd::BEZIER_TO => floats = 6,
            cmd::SCALE | cmd::TRANSLATE | cmd::MOVE_TO | cmd::LINE_TO => floats = 2,
            cmd::ROTATE | cmd::LINE_WIDTH | cmd::GLOBAL_ALPHA | cmd::SHADOW_BLUR => floats = 1,
            cmd::QUAD_TO | cmd::RECT | cmd::CLEAR_RECT | cmd::FILL_RECT | cmd::STROKE_RECT | cmd::READ_PIXELS => floats = 4,
            cmd::ARC | cmd::ROUND_RECT => floats = 5,
            cmd::LINE_CAP | cmd::LINE_JOIN | cmd::COMPOSITE => ints.push(r.u8()? as u32),
            cmd::FILL_STYLE | cmd::STROKE_STYLE | cmd::FILTER | cmd::SHADOW_COLOR | cmd::FONT | cmd::TEXT_ALIGN | cmd::TEXT_BASELINE => text = r.str()?,
            cmd::FILL_TEXT => (text, floats) = (r.str()?, 2),
            cmd::LINE_DASH => floats = r.u8()? as usize,
            cmd::DRAW_IMAGE => {
                drawn += 1;
                ints = vec![r.u8()? as u32, r.u32()?];
                floats = r.u8()? as usize;
            }
            cmd::RADIAL_FILL => {
                r.take(48)?;
                for _ in 0..r.u8()? {
                    r.take(8)?;
                    r.bytes()?;
                }
            }
            cmd::TO_DATA_URL | cmd::ASYNC_DATA_URL | cmd::TO_BLOB => {
                ints.push(r.u32()?);
                let req = r.u32()?;
                r.bytes()?;
                match HELD.get() {
                    Some(0) => HELD.set(Some(req)),
                    _ => remote.complete(req, 0, jpeg()),
                }
                floats = 1;
            }
            cmd::IMAGE_URL => {
                r.u32()?;
                let (req, url) = (r.u32()?, r.str()?);
                assert!(!url.starts_with("blob:"), "{url}");
                let size = match url.strip_prefix("file://") {
                    Some(f) => std::fs::read(f).ok().map(|b| image_size(&b)),
                    None => Some([220, 311]),
                };
                let mut w = Writer::default();
                for v in size.unwrap_or_default() {
                    w.f64(v as f64);
                }
                remote.complete(req, size.is_none() as i32, w.buf);
            }
            _ => return None,
        }
        let floats: Vec<f64> = r.take(8 * floats)?.chunks(8).map(|b| f64::from_le_bytes(b.try_into().unwrap())).collect();
        if let Some(raster) = raster {
            raster.op(code, &ints, &floats, text);
        }
    }
    Some(drawn)
}

pub fn landscape() -> Options { Options { viewport: ihn_native::ui::Viewport { w: 1280.0, h: 800.0, dpr: 1.0, safe: [0.0; 4] }, ..Options::default() } }

impl Phone {
    // ---- the device ----

    /// A tablet lying down, with the user signed in and Home loaded.
    pub fn tablet(net: &Net, dir: &Dir) -> Phone { Phone::of(net, dir, landscape(), ANA) }
    pub fn of(net: &Net, dir: &Dir, like: Options, account: &str) -> Phone {
        let mut p = Phone::start_with(net, dir, like, if account == ANA { "" } else { account });
        p.until("the app is ready", |p| p.e.is_ready());
        if p.state("shell")["view"] == "welcome" {
            p.click("#btn-welcome-start");
            p.click("#btn-welcome-login");
        }
        p.until("signed in", |p| p.e.test("shell.state", "[]").contains(if account.is_empty() { ANA } else { account }));
        p.quiet();
        p
    }
    /// No list is being loaded.
pub fn quiet(&mut self) {
        // Before the first request there is none either: it has to stay quiet for a moment.
        let mut since = Instant::now();
        self.until("Home is loaded", |p| {
            if p.state("home")["requests"] != 0 || p.cmd("drive.home.state", json!([]))["crawling"] != false {
                since = Instant::now();
            }
            since.elapsed() > Duration::from_millis(400)
        });
    }
    /// Opens `/?drive=id` as a link does, on a phone where the user is signed in.
    pub fn link(net: &Net, dir: &Dir, account: &str, id: &str) -> Phone {
        let like = Options { url: format!("https://inhousenotes.com/?drive={id}"), ..landscape() };
        if !dir.0.join("files").exists() {
            drop(Phone::of(net, dir, landscape(), account));
        }
        let mut p = Phone::of(net, dir, like, account);
        p.opened(id);
        p
    }
    pub fn opened(&mut self, id: &str) {
        self.until("the document is open", |p| {
            let s = p.state("doc.open");
            s["running"] != true && s["log"].as_array().is_some_and(|l| l.iter().any(|e| e[0] == id && e[1] == true))
        });
        self.until("its page is drawn", |p| p.state("editor.pages")["rows"].as_array().is_some_and(|r| r.iter().any(|r| r["active"] == true && r["drawn"] == true)));
    }
    /// The network of the device goes or comes back.
    pub fn online(&mut self, net: &Net, on: bool) {
        net.eval(&format!("mock.offline = {}", !on));
        self.e.lifecycle(if on { 4 } else { 5 }, 0.0, 0.0, 0.0, "");
    }
    /// What the app asked the platform for with `op`.
    pub fn asked(&self, op: u8) -> Vec<Vec<u8>> { self.device.asked.lock().unwrap().iter().filter(|a| a.0 == op).map(|a| a.1.clone()).collect() }
    pub fn run(&mut self, ms: u64) {
        let end = Instant::now() + Duration::from_millis(ms);
        while Instant::now() < end {
            self.turn();
        }
    }

    // ---- the screen ----

    pub fn all(&mut self, sel: &str) -> Vec<Id> { self.e.page().doc.query_all(Id::DOCUMENT, sel) }
    pub fn count(&mut self, sel: &str) -> usize { self.all(sel).len() }
    /// An element of the page matches.
    pub fn is(&mut self, sel: &str) -> bool { self.count(sel) > 0 }
    fn shows(&mut self, n: Id) -> bool {
        let ui = self.e.page();
        let r = ui.rect_of(n);
        r.w > 0.0 && r.h > 0.0 && ui.computed_style(n, "visibility") == "visible"
    }
    /// Playwright's `toBeVisible`: it has a box.
    pub fn visible(&mut self, sel: &str) -> bool { self.all(sel).into_iter().any(|n| self.shows(n)) }
    pub fn texts(&mut self, sel: &str) -> Vec<String> {
        let list = self.all(sel);
        let t = &self.e.page().doc.tree;
        list.into_iter().map(|n| t.text_content(n).split_whitespace().collect::<Vec<_>>().join(" ")).collect()
    }
    pub fn text(&mut self, sel: &str) -> String { self.texts(sel).into_iter().next().unwrap_or_else(|| panic!("nothing is {sel}")) }
    pub fn attrs(&mut self, sel: &str, name: &str) -> Vec<String> {
        let list = self.all(sel);
        let t = &self.e.page().doc.tree;
        list.into_iter().map(|n| t.attr(n, name).unwrap_or("").to_string()).collect()
    }
    pub fn attr(&mut self, sel: &str, name: &str) -> String { self.attrs(sel, name).into_iter().next().unwrap_or_else(|| panic!("nothing is {sel}")) }
    /// The files and folders of a grid, by id.
    pub fn items(&mut self, grid: &str) -> Vec<String> { self.attrs(&format!("{grid} [data-drive-item-id]"), "data-drive-item-id") }
    pub fn titles(&mut self, grid: &str) -> Vec<String> { self.attrs(&format!("{grid} .drive-card-title"), "title") }
    pub fn value(&mut self, sel: &str) -> String {
        let n = self.all(sel)[0];
        self.e.page().doc.tree.element(n).unwrap().form.as_ref().unwrap().value.to_string()
    }
    pub fn focused(&mut self, sel: &str) -> bool {
        let list = self.all(sel);
        list.contains(&self.e.page().doc.tree.focus)
    }
    #[track_caller]
    pub fn sees(&mut self, sel: &str) { self.until(&format!("{sel} shows"), |p| p.visible(sel)); }
    #[track_caller]
    pub fn gone(&mut self, sel: &str) { self.until(&format!("{sel} is gone"), |p| !p.visible(sel)); }
    #[track_caller]
    pub fn has(&mut self, sel: &str) { self.until(&format!("{sel} exists"), |p| p.is(sel)); }
    #[track_caller]
    pub fn reads(&mut self, sel: &str, text: &str) {
        let start = std::time::Instant::now();
        while self.texts(sel).first().is_none_or(|t| t != text) {
            assert!(start.elapsed().as_secs() < 30, "{sel} reads {:?}, not {text:?}", self.texts(sel));
            self.turn();
        }
    }

    // ---- hands ----

    pub fn send(&mut self, action: u8, ptype: u8, id: i32, button: i32, buttons: u32, at: &[(f64, f64, f32)]) { self.batch(action, ptype, id, button, buttons, at, 1.0); }
    /// One event of Android: its history and then its own place, `step` ms apart.
    #[allow(clippy::too_many_arguments)]
    pub fn batch(&mut self, action: u8, ptype: u8, id: i32, button: i32, buttons: u32, at: &[(f64, f64, f32)], step: f64) {
        // Android's times never go back, not even when this machine turns faster than a pen reports.
        let now = clock::monotonic_ms();
        let n = at.len() as f64;
        let step = if n > 1.0 { step.min((now - self.touched).max(0.0) / n) } else { step };
        self.touched = now;
        let mut w = Writer::default();
        w.u8(action);
        w.u8(ptype);
        w.i32(id);
        w.i32(button);
        w.u32(0);
        w.u32(at.len() as u32);
        for (i, (x, y, pressure)) in at.iter().enumerate() {
            w.u32((*x as f32).to_bits());
            w.u32((*y as f32).to_bits());
            w.f64(now - (at.len() - 1 - i) as f64 * step);
            for v in [*pressure, 0.0, 0.0] {
                w.u32(v.to_bits());
            }
            w.u32(buttons);
        }
        self.status = self.e.pointer(&w.buf);
        if self.status & ret::STREAM != 0 {
            self.images();
        }
    }
    /// Where a finger hits the first visible match: it does not move and nothing lies over it, as Playwright waits for.
    #[track_caller]
    pub fn aim(&mut self, sel: &str) -> P {
        let mut last = None;
        let mut why = String::new();
        let end = Instant::now() + Duration::from_secs(45);
        loop {
            let found = self.all(sel).into_iter().find(|n| self.shows(*n));
            if let Some(n) = found {
                let ui = self.e.page();
                let r = ui.rect_of(n);
                let v = ui.viewport();
                let at = (r.x + r.w / 2.0, r.y + r.h / 2.0);
                if at.0 < 0.0 || at.1 < 0.0 || at.0 > v.w as f64 || at.1 > v.h as f64 {
                    ui.scroll_into_view(n);
                }
                let hit = ui.hit(at.0, at.1);
                if last == Some((n, at)) {
                    if ui.doc.tree.contains(n, hit) {
                        return at;
                    }
                    why = format!("{} lies over it at {at:?}", ui.doc.tree.element(hit).map_or("nothing".into(), |e| format!("<{} {:?} {:?}>", ui.doc.tree.tag(hit), e.attr("id"), e.attr("class"))));
                    // Under the tabs or a bar: the user scrolls it to the middle.
                    let to = at.1 - v.h as f64 / 2.0;
                    if to.abs() > 30.0 {
                        self.wheel((at.0, v.h as f64 / 2.0), 0.0, to, 0);
                        last = None;
                        self.run(200);
                        continue;
                    }
                }
                last = Some((n, at));
            } else {
                last = None;
            }
            if Instant::now() > end {
                let n = self.count(sel);
                let home = ["home", "drive.home", "auth", "shell"].map(|m| format!("\n{m}: {}", self.e.test(&format!("{m}.state"), "[]"))).concat();
                let log = self.device.log.lock().unwrap().join("\n");
                panic!("cannot tap {sel} ({n} matches): {why}{home}\n{log}");
            }
            self.run(20);
        }
    }
    #[track_caller]
    pub fn click(&mut self, sel: &str) {
        let at = self.aim(sel);
        self.tap_at(at);
    }
    pub fn tap_at(&mut self, (x, y): P) {
        self.send(DOWN, ptr::TOUCH, 7, 0, 1, &[(x, y, 0.5)]);
        self.turn();
        self.send(UP, ptr::TOUCH, 7, 0, 0, &[(x, y, 0.0)]);
        self.turn();
    }
    /// A click with a mouse. (After a touch the app takes the focus off buttons, so that they do not stay lit.)
    #[track_caller]
    pub fn mouse(&mut self, sel: &str) {
        let at = self.aim(sel);
        self.drag(MOUSE, &[at], 1);
    }
    /// Presses at the first point and goes over the others in `steps` moves each, one per frame.
    pub fn drag(&mut self, ptype: u8, points: &[P], steps: u32) {
        self.press_at(ptype, points[0]);
        self.move_over(ptype, points, steps);
        self.lift(ptype, *points.last().unwrap());
    }
    pub fn press_at(&mut self, ptype: u8, (x, y): P) {
        self.send(DOWN, ptype, ptype as i32, 0, 1, &[(x, y, 0.5)]);
        self.run(8);
    }
    pub fn move_over(&mut self, ptype: u8, points: &[P], steps: u32) {
        for s in points.windows(2) {
            for i in 1..=steps {
                let k = i as f64 / steps as f64;
                self.send(MOVE, ptype, ptype as i32, -1, 1, &[(s[0].0 + (s[1].0 - s[0].0) * k, s[0].1 + (s[1].1 - s[0].1) * k, 0.5)]);
                self.run(8);
            }
        }
    }
    pub fn lift(&mut self, ptype: u8, (x, y): P) {
        self.send(UP, ptype, ptype as i32, 0, 0, &[(x, y, 0.0)]);
        self.turn();
    }
    pub fn wheel(&mut self, (x, y): P, dx: f64, dy: f64, mods: u32) {
        self.status = self.e.wheel(x as f32, y as f32, dx as f32, dy as f32, mods);
        self.run(17);
    }

    /// A key of a keyboard.
    pub fn key(&mut self, key: &str, mods: u32) {
        let code = match key {
            k if k.len() == 1 && k.chars().all(char::is_alphabetic) => format!("Key{}", k.to_uppercase()),
            k => k.to_string(),
        };
        for down in [true, false] {
            self.status = self.e.key(down, key, &code, mods);
            self.turn();
        }
    }
    /// The keyboard on the screen: puts `text` in place of the selection of the focused field, letter by letter.
    pub fn write(&mut self, text: &str) {
        for c in text.chars() {
            let t = &self.e.page().doc.tree;
            let n = t.focus;
            let old = match t.element(n).and_then(|e| e.form.as_ref()) {
                Some(f) => f.value.to_string(),
                None => t.text_content(n),
            };
            self.edit(&format!("{old}{c}"), 0);
        }
    }
    /// The keyboard replaces the whole text of the focused field. `action` 1: and then Enter.
    pub fn edit(&mut self, text: &str, action: u32) {
        let n = self.e.page().doc.tree.focus;
        assert!(n.some() && n != Id::BODY, "no field has the focus");
        let end = text.encode_utf16().count() as u32;
        self.status = self.e.text_edit(n.0, text, end, end, action);
        self.turn();
    }
    #[track_caller]
    pub fn fill(&mut self, sel: &str, text: &str) {
        // A dialog can still move while its list arrives: whoever misses taps again.
        for _ in 0..5 {
            if self.focused(sel) {
                break;
            }
            self.click(sel);
            self.run(300);
        }
        let t = &self.e.page().doc.tree;
        let has = format!("{:?} {:?}", t.tag(t.focus), t.attr(t.focus, "id"));
        assert!(self.focused(sel), "{sel} has no focus: {has} has it");
        self.edit(text, 0);
    }
    /// Opens the list of a `<select>` and picks the line with `value`.
    #[track_caller]
    pub fn choose(&mut self, sel: &str, value: &str) {
        self.sees(sel);
        let n = self.all(sel)[0];
        let ui = self.e.page();
        let list = ui.doc.tree.options(n);
        let i = list.iter().position(|o| ui.doc.option_value(*o) == value).unwrap_or_else(|| panic!("{sel} has no {value}"));
        *self.device.option.lock().unwrap() = i as i32;
        let before = self.asked(op::SELECT).len();
        self.click(sel);
        self.until("the list of the select", |p| p.asked(op::SELECT).len() > before);
        self.run(50);
    }
    pub fn pick(&mut self, name: &str, mime: &str, bytes: Vec<u8>) { self.device.pick.lock().unwrap().push((name.into(), mime.into(), bytes)); }

    // ---- the paper ----

    /// A point of page `i`, in its own 794 × 1123 units, on the screen.
    pub fn at(&mut self, i: usize, x: f64, y: f64) -> P {
        self.has(&format!(r#"canvas.page-canvas[data-page="{i}"]"#));
        let [l, t, w, h] = self.e.rect(&format!(r#"canvas.page-canvas[data-page="{i}"]"#)).expect("the page has a canvas");
        (l + x * w / 794.0, t + y * h / 1123.0)
    }
    pub fn on_page(&mut self, i: usize, points: &[P]) -> Vec<P> { points.iter().map(|(x, y)| self.at(i, *x, *y)).collect() }
    /// The canvases drawn over page `i`, with the page itself first: key and box.
    fn layers(&mut self, i: usize) -> Vec<(u32, [f64; 4])> {
        let list = self.all(&format!(r#".page-wrapper[data-page="{i}"] canvas"#));
        let shown: Vec<Id> = list.into_iter().filter(|n| self.shows(*n)).collect();
        let ui = self.e.page();
        shown.into_iter().map(|n| (ihn_ui::paint::canvas_key(&ui.doc.tree, n), ui.rect_of(n))).map(|(k, r)| (k, [r.x, r.y, r.w, r.h])).collect()
    }
    /// There is ink at a point of page `i`, on the page or on what lies over it while the pen writes.
    pub fn inked(&mut self, i: usize, x: f64, y: f64) -> bool {
        let (px, py) = self.at(i, x, y);
        let list = self.layers(i);
        let raster = self.raster.as_ref().expect("`watched` first");
        list.iter().any(|(k, [l, t, w, h])| (0.0..1.0).contains(&((px - l) / w)) && (0.0..1.0).contains(&((py - t) / h)) && dark(raster.at(*k, (px - l) / w, (py - t) / h)))
    }
    /// The canvas `sel` alone has opaque ink at a point of page `i` (`livePixel` of the web tests).
    pub fn ink_on(&mut self, sel: &str, i: usize, x: f64, y: f64) -> bool {
        let (px, py) = self.at(i, x, y);
        if !self.visible(sel) {
            return false;
        }
        let n = self.all(sel)[0];
        let ui = self.e.page();
        let (key, r) = (ihn_ui::paint::canvas_key(&ui.doc.tree, n), ui.rect_of(n));
        let (x, y) = ((px - r.x) / r.w, (py - r.y) / r.h);
        (0.0..1.0).contains(&x) && (0.0..1.0).contains(&y) && self.raster.as_ref().expect("`watched` first").at(key, x, y)[3] > 128
    }
    /// How high the ink of the page itself is between `y0` and `y1` at `x` (`inkHeight` of the web tests).
    pub fn height(&mut self, i: usize, x: f64, y0: f64, y1: f64) -> f64 {
        let key = self.canvas(&format!(r#"canvas.page-canvas[data-page="{i}"]"#));
        let raster = self.raster.as_ref().expect("`watched` first");
        let step = 794.0 / raster.size(key).0.max(1) as f64;
        (0..((y1 - y0) / step) as usize).filter(|n| dark(raster.at(key, x / 794.0, (y0 + *n as f64 * step) / 1123.0))).count() as f64 * step
    }
    pub fn canvas(&mut self, sel: &str) -> u32 {
        let n = self.all(sel)[0];
        ihn_ui::paint::canvas_key(&self.e.page().doc.tree, n)
    }
    /// The pen over points of page `i`.
    pub fn pen(&mut self, i: usize, points: &[P]) {
        let points = self.on_page(i, points);
        self.drag(PEN, &points, 3);
    }
    /// One line of the pen that becomes a stroke.
    #[track_caller]
    pub fn ink(&mut self, y: f64) {
        let n = self.live();
        self.pen(0, &[(120.0, y), (200.0, y + 12.0), (300.0, y)]);
        self.until("the line is a stroke", |p| p.live() == n + 1);
    }
    /// From reading to writing.
    pub fn edit_mode(&mut self) {
        if self.is("#editor-view.read-only") {
            self.click("#mode-toggle-btn");
        }
        self.has("#editor-view:not(.read-only):not(.hidden)");
    }
    pub fn finish_jpeg(&mut self) {
        let req = HELD.take().filter(|r| *r != 0).expect("a JPEG is held");
        self.e.remote().complete(req, 0, jpeg());
        self.run(100);
    }
    /// The app on a scene of tests/v6/fixtures/v5, open to write.
    pub fn scene(net: &Net, dir: &Dir, name: &str) -> Phone {
        net.eval(&format!("lib.addScene(mock, {name:?})"));
        let mut p = Phone::link(net, dir, ANA, &format!("scene-{name}"));
        p.edit_mode();
        p
    }
    /// Files pasted (kind 0) or dropped (kind 1) into the window at `at`.
    pub fn deliver(&mut self, kind: u8, at: P, list: &[(&str, &str, &[u8])]) {
        let mut w = Writer::default();
        w.f32(at.0 as f32);
        w.f32(at.1 as f32);
        w.u8(kind);
        w.str("");
        let dir = std::env::temp_dir().to_string_lossy().to_string();
        files(&mut w, &dir, list.iter().map(|(n, m, b)| (n.to_string(), m.to_string(), b.to_vec())).collect());
        self.e.remote().message(0x81, w.buf);
        self.run(50);
    }
    pub fn leave(&mut self) {
        self.click("#btn-drive-home");
        self.has("#drive-home:not(.hidden)");
        self.until("Home", |p| p.state("shell")["view"] == "home");
    }
    /// The log of the engine has no error.
    pub fn no_errors(&self) {
        let log = self.device.log.lock().unwrap();
        let bad: Vec<_> = log.iter().filter(|l| l.starts_with("3 ")).collect();
        assert!(bad.is_empty(), "{bad:#?}");
    }
}

// ---- Home ----

pub fn card(grid: &str, id: &str) -> String { format!(r#"{grid} [data-drive-item-id="{id}"]"#) }
pub fn tab(p: &mut Phone, name: &str) { p.click(&format!(r#"#home-nav [data-home-tab="{name}"]"#));
    assert_eq!(p.attr("#drive-home", "data-home-tab"), name);
}
/// The ⋮ menu of a card.
pub fn menu(p: &mut Phone, grid: &str, id: &str, action: &str) {
    p.click(&format!("{} .drive-card-more", card(grid, id)));
    p.sees("body > .drive-card-dropdown:not(.hidden)");
    assert_eq!(p.count("body > .drive-card-dropdown:not(.hidden) button"), 4);
    p.click(&format!(r#"body > .drive-card-dropdown:not(.hidden) button[data-action="{action}"]"#));
}
/// Pulls the handle of a slider to its end.
pub fn slide(p: &mut Phone, handle: &str, track: &str) {
    let from = p.aim(handle);
    let t = p.e.rect(track).unwrap();
    p.drag(TOUCH, &[from, (t[0] + t[2] / 2.0, from.1), (t[0] + t[2] - 2.0, from.1)], 5);
}
/// Opens these folders in the folder picker, one in the other.
pub fn into(p: &mut Phone, names: &[&str]) {
    for name in names {
        p.until(name, |p| p.texts("#folder-picker-list .folder-picker-item").iter().any(|t| t.contains(name)));
        let i = p.texts("#folder-picker-list .folder-picker-item").iter().position(|t| t.contains(name)).unwrap();
        p.click(&format!("#folder-picker-list .folder-picker-item:nth-child({})", i + 1));
        p.reads("#folder-picker-breadcrumbs .folder-picker-breadcrumb.active", name);
    }
}
/// The path of the open folder, once nothing moves.
pub fn stack(p: &mut Phone, want: &[&str]) {
    p.until(&format!("the folder {want:?}"), |p| p.state("home")["stack"] == json!(want));
    p.until("the folder has opened", |p| p.state("home")["animating"] == false);
}

impl Net {
    /// With the people and files of a scene: a statement with `mock` and `lib` (driver/lib.mjs).
    pub fn with(code: &str) -> Net {
        let net = Net::new();
        net.eval(&format!("lib.addAccounts(mock); {code}"));
        net
    }
    pub fn library() -> Net { Net::with("lib.library(mock)") }
    /// The document `v6-doc` of three pages with two strokes and an image.
    pub fn fixture(&self, p: &mut Phone, more: &str) { self.fixture_of(p, "fixture", more) }
    /// `kind`: `fixture` or `dense-fixture` (800 lines more).
    pub fn fixture_of(&self, p: &mut Phone, kind: &str, more: &str) {
        let snapshot = p.cmd(&format!("doc.session.{kind}"), json!([]));
        self.eval(&format!("lib.container(mock, {snapshot}, {{ {more} }})"));
    }
    /// The bytes of a `Buffer` of the mock.
    pub fn bytes(&self, expression: &str) -> Vec<u8> { serde_json::from_value(self.eval(&format!("return [...{expression}]"))).unwrap() }
    pub fn file(&self, id: &str, field: &str) -> Value { self.eval(&format!("return mock.drive.file({id:?})?.{field}")) }
}
