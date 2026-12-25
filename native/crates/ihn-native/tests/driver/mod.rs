//! The desktop driver: the engine with the real app and UI, a scripted platform, and the Drive mock of the e2e suite
//! (`drive.mjs`, needs node) behind real HTTP.
#![allow(dead_code, unused_imports)]

pub mod live;
pub mod raster;
pub mod user;

use ihn_app::abi::mode;
use ihn_core::codec::{Reader, Writer};
use ihn_native::clock;
use ihn_native::engine::{ret, Engine, Options, Remote};
use ihn_native::platform::{chan, op, Platform};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

pub const ANA: &str = "ana@example.test";

// ---- the internet ----

pub struct Net {
    pub node: Child,
    pub port: u16,
}
impl Net {
    pub fn new() -> Net {
        let file = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/drive.mjs");
        let mut node = Command::new("node").arg(file).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().expect("node");
        let mut line = String::new();
        BufReader::new(node.stdout.take().unwrap()).read_line(&mut line).unwrap();
        let net = Net { node, port: line.trim().parse().unwrap() };
        net.eval(&format!("mock.drive.addAccount({{email: '{ANA}', displayName: 'Ana Owner'}})"));
        net
    }
    /// Runs JavaScript with `mock` in scope.
    pub fn eval(&self, code: &str) -> Value {
        let (_, body) = post(self.port, "/eval", "", code.as_bytes()).unwrap();
        serde_json::from_slice(&body).unwrap_or_else(|_| panic!("{code}: {}", String::from_utf8_lossy(&body)))
    }
    /// `METHOD path` of every request since the last call that is about the content of `file`.
    pub fn content_calls(&self, file: &str) -> Vec<String> {
        let calls = self.eval(&format!("return mock.calls.splice(0).filter(c => c.path.includes('/files/{file}') && (/alt=media/.test(c.url) || c.path.startsWith('/upload/'))).map(c => c.method + ' ' + c.path)"));
        calls.as_array().unwrap().iter().map(|c| c.as_str().unwrap().to_string()).collect()
    }
    pub fn revisions(&self, file: &str) -> u64 { self.eval(&format!("return mock.drive.file('{file}').revisions.length")).as_u64().unwrap() }
}
impl Drop for Net {
    fn drop(&mut self) {
        drop(self.node.stdin.take());
        let _ = self.node.wait();
    }
}

pub type Head = HashMap<String, String>;

pub fn post(port: u16, path: &str, head: &str, body: &[u8]) -> std::io::Result<(Head, Vec<u8>)> {
    let mut s = TcpStream::connect(("127.0.0.1", port))?;
    write!(s, "POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Length: {}\r\n{head}\r\n", body.len())?;
    s.write_all(body)?;
    let mut r = BufReader::new(s);
    let (mut line, mut head) = (String::new(), Head::new());
    r.read_line(&mut line)?;
    if line.is_empty() {
        return Err(std::io::ErrorKind::UnexpectedEof.into());
    }
    loop {
        line.clear();
        r.read_line(&mut line)?;
        let Some((k, v)) = line.trim_end().split_once(':') else { break };
        head.insert(k.to_ascii_lowercase(), v.trim().into());
    }
    let mut out = Vec::new();
    r.read_to_end(&mut out)?;
    Ok((head, out))
}

// ---- the device ----

#[derive(Default)]
pub struct Device {
    pub port: u16,
    pub remote: Mutex<Option<Remote>>,
    pub woken: Mutex<bool>,
    pub wake: Condvar,
    pub secrets: Mutex<HashMap<String, String>>,
    pub log: Mutex<Vec<String>>,
    /// Who agrees in the browser; empty: Ana.
    pub account: Mutex<String>,
    /// Every request but HTTP and secrets.
    pub asked: Mutex<Vec<(u8, Vec<u8>)>>,
    /// The files the user picks next: name, type, bytes.
    /// Only this device has no connection.
    pub offline: std::sync::atomic::AtomicBool,
    /// PDFs saved in the Downloads of the phone, and whether the next one finds the disk full.
    pub saved: Mutex<Vec<(String, Vec<u8>)>>,
    pub full: Mutex<bool>,
    pub pick: Mutex<Vec<(String, String, Vec<u8>)>>,
    /// The line the user picks in the next list of a `<select>`.
    pub option: Mutex<i32>,
    /// While this is a list, the pictures of paper for the PDF wait in it.
    pub paper: Mutex<Option<Vec<u32>>>,
}

pub struct Shim(pub Arc<Device>);

impl Device {
    pub fn answer(&self, req: u32, status: i32, data: Vec<u8>) {
        if let (true, Some(r)) = (req != 0, &*self.remote.lock().unwrap()) {
            r.complete(req, status, data);
        }
    }

    pub fn http(&self, req: u32, args: &[u8]) -> Option<(i32, Vec<u8>)> {
        if self.offline.load(std::sync::atomic::Ordering::Relaxed) {
            return Some((-1, b"offline".to_vec()));
        }
        let mut r = Reader::new(args);
        let (method, url, headers) = (r.str()?, r.str()?, r.str()?);
        let flags = r.u32()?;
        let head_only = flags & 2 != 0;
        r.f64()?;
        let mut body = Vec::new();
        for _ in 0..r.u32()? {
            if r.u8()? == 1 {
                body.extend_from_slice(r.bytes()?);
            } else {
                let (path, at, len) = (r.str()?, r.f64()? as usize, r.f64()? as usize);
                body.extend_from_slice(&std::fs::read(path).ok()?[at..at + len]);
            }
        }
        let out = r.str()?;
        let map: HashMap<String, &str> = headers.lines().filter_map(|l| l.split_once(':')).map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim())).collect();
        let head = format!("x-method: {method}\r\nx-url: {url}\r\nx-head: {}\r\n", serde_json::to_string(&map).unwrap());
        let Ok((head, mut body)) = post(self.port, "/", &head, &body) else { return Some((-1, b"offline".to_vec())) };
        if head_only {
            body.clear();
        }
        self.remote.lock().unwrap().as_ref()?.message(chan::HEADERS, req.to_le_bytes().to_vec());
        // As the phone gives a body that goes on: in pieces that do not know about lines or characters.
        if flags & 4 != 0 && head["x-status"].starts_with('2') {
            for part in body.chunks(97) {
                let data = [&req.to_le_bytes()[..], part].concat();
                self.remote.lock().unwrap().as_ref()?.message(chan::PART, data);
            }
        }
        let names: serde_json::Map<String, Value> = serde_json::from_str(&head["x-head"]).ok()?;
        let mut w = Writer::default();
        w.str(&names.iter().map(|(k, v)| format!("{}: {}\n", k.to_ascii_lowercase(), v.as_str().map_or(v.to_string(), String::from))).collect::<String>());
        if out.is_empty() {
            w.raw(&body);
        } else {
            std::fs::write(out, &body).ok()?;
            w.f64(body.len() as f64);
        }
        Some((head["x-status"].parse().ok()?, w.buf))
    }

    /// The browser of the device: the user agrees, and the redirect comes back.
    pub fn oauth(&self, args: &[u8]) -> Option<()> {
        let mut r = Reader::new(args);
        let state = r.str()?.split(['?', '&']).find_map(|p| p.strip_prefix("state="))?.to_string();
        post(self.port, "/eval", "", format!("mock.codes.set('code-1', '{}')", Some(self.account.lock().unwrap().clone()).filter(|a| !a.is_empty()).unwrap_or(ANA.into())).as_bytes()).ok()?;
        self.remote.lock().unwrap().as_ref()?.message(1, format!("code=code-1&state={state}").into_bytes());
        Some(())
    }

    pub fn secret(&self, args: &[u8]) -> Option<Vec<u8>> {
        let mut r = Reader::new(args);
        let (action, key, value) = (r.u8()?, r.str()?, r.str()?);
        let mut s = self.secrets.lock().unwrap();
        match action {
            0 => return Some(s.get(key).cloned().unwrap_or_default().into_bytes()),
            1 => drop(s.insert(key.into(), value.into())),
            _ => drop(s.remove(key)),
        }
        Some(Vec::new())
    }
}

impl Platform for Shim {
    fn wake(&self) {
        *self.0.woken.lock().unwrap() = true;
        self.0.wake.notify_all();
    }
    fn request(&self, req: u32, op: u8, args: &[u8]) {
        let (d, args) = (self.0.clone(), args.to_vec());
        if !matches!(op, op::HTTP | op::SECRET) {
            d.asked.lock().unwrap().push((op, args.clone()));
        }
        std::thread::spawn(move || match op {
            op::HTTP => {
                let (status, data) = d.http(req, &args).unwrap_or((-1, b"bad request".to_vec()));
                d.answer(req, status, data);
            }
            op::OAUTH => {
                d.answer(req, 0, vec![]);
                if d.account.lock().unwrap().as_str() == "deny" {
                    if let Some(r) = d.remote.lock().unwrap().as_ref() {
                        let args = String::from_utf8_lossy(&args).to_string();
                        let state = args.split(['?', '&']).find_map(|p| p.strip_prefix("state=")).unwrap_or("").split('\0').next().unwrap().to_string();
                        r.message(1, format!("error=access_denied&state={state}").into_bytes());
                    }
                    return;
                }
                d.oauth(&args).unwrap();
            }
            // The paper of a page.
            op::CANVAS_ENCODE if d.paper.lock().unwrap().as_mut().map(|l| l.push(req)).is_some() => {}
            op::CANVAS_ENCODE => d.answer(req, 0, include_bytes!("../white.jpg").to_vec()),
            op::SECRET => d.answer(req, 0, d.secret(&args).unwrap()),
            op::CANCEL | op::PDF_CLOSE => {}
            // The disk of the phone is full.
            op::SAVE_PDF if std::mem::take(&mut *d.full.lock().unwrap()) => d.answer(req, -2, b"No space left on device".to_vec()),
            _ => match user::answer(&d, op, &args) {
                Some(data) => d.answer(req, 0, data),
                None => d.answer(req, -1, vec![]),
            },
        });
    }
    /// Names compare and change case as in `Intl`; the other operations give back what they get.
    fn intl(&self, op: u32, input: &str) -> String {
        match op {
            1 => {
                let mut names = input.split('\0').map(|n| (n.to_lowercase(), n.to_string()));
                (names.next().cmp(&names.next()) as i32).to_string()
            }
            2 => input.to_lowercase(),
            3 => input.to_uppercase(),
            _ => input.into(),
        }
    }
    fn log(&self, level: u32, text: &str) {
        // A panic, the test's own ones too: the engine's hook brings them here.
        if level == 3 {
            eprintln!("{text}");
        }
        if let Ok(mut log) = self.0.log.lock() {
            log.push(format!("{level} {text}"));
        }
    }
}

/// A place for the files of a device, removed at the end.
pub struct Dir(pub PathBuf);
impl Dir {
    pub fn new(name: &str) -> Dir {
        static N: AtomicU32 = AtomicU32::new(0);
        let d = std::env::temp_dir().join(format!("ihn-app-{}-{}-{name}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Dir(d)
    }
}
impl Drop for Dir {
    fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
}

pub struct Phone {
    pub e: Engine,
    pub device: Arc<Device>,
    pub pumps: u32,
    pub frames: u32,
    /// Images read from files.
    pub files: u32,
    pub last: f64,
    pub status: u32,
    /// Commands that put something on a canvas.
    pub painted: u32,
    /// When the last event of a pointer was.
    pub touched: f64,
    /// What is on the canvases, when the test asked for it.
    pub raster: Option<Box<raster::Raster>>,
}

impl Phone {
    pub fn start(net: &Net, dir: &Dir) -> Phone { Phone::start_with(net, dir, Options::default(), "") }
    /// With the viewport, the address and more of `like`, for the user `account`.
    pub fn start_with(net: &Net, dir: &Dir, like: Options, account: &str) -> Phone {
        let device = Arc::new(Device { port: net.port, account: Mutex::new(account.into()), ..Default::default() });
        let options = Options {
            language: "en".into(),
            platform: "Android".into(),
            region: "US".into(),
            time_zone: "UTC".into(),
            user_agent: "test".into(),
            flags: mode::APP | mode::E2E | mode::ONLINE,
            touch_points: 5,
            url: if like.url.is_empty() { "https://inhousenotes.com/".into() } else { like.url.clone() },
            ..like
        };
        let e = Engine::create(options, &dir.0.join("files"), &dir.0.join("cache"), Arc::new(Shim(device.clone()))).unwrap();
        *device.remote.lock().unwrap() = Some(e.remote());
        Phone { e, device, pumps: 0, frames: 0, files: 0, last: 0.0, status: 0, painted: 0, touched: 0.0, raster: user::raster() }
    }
    pub fn new(net: &Net, dir: &Dir) -> Phone {
        let mut p = Phone::start(net, dir);
        p.until("the app is ready", |p| p.e.is_ready());
        p
    }

    /// What the UI thread does: pumps when it was woken, draws when a frame was asked for, else sleeps.
    pub fn turn(&mut self) {
        if std::mem::take(&mut *self.device.woken.lock().unwrap()) {
            self.pumps += 1;
            self.status = self.e.frame(-1.0);
        }
        let now = clock::monotonic_ms();
        if self.status & ret::FRAME != 0 && now - self.last >= 16.0 {
            self.frames += 1;
            self.last = now;
            self.status = self.e.frame(now);
        }
        if self.status & ret::STREAM != 0 {
            self.images();
        }
        let woken = self.device.woken.lock().unwrap();
        if !*woken {
            drop(self.device.wake.wait_timeout(woken, Duration::from_millis(if self.status & ret::FRAME != 0 { 2 } else { 20 })).unwrap());
        }
    }
    /// Loads the images of the UI as the platform does: it can read files, not `blob:` URLs.
    pub fn images(&mut self) {
        let remote = self.e.remote();
        let stream = self.e.stream();
        self.painted += user::canvases(&remote, stream, &mut self.raster);
        let mut at = 0;
        while at < stream.len() {
            let n = u32::from_le_bytes(stream[at + 2..at + 6].try_into().unwrap()) as usize;
            let mut r = Reader::new(&stream[at + 6..at + 6 + n]);
            if stream[at..at + 2] == [5, 5] {
                let (image, url) = (r.u32().unwrap(), r.str().unwrap());
                assert!(!url.starts_with("blob:"), "{url}");
                if let Some(file) = url.strip_prefix("file://") {
                    assert!(!std::fs::read(file).unwrap().is_empty());
                    self.files += 1;
                }
                remote.image_loaded(image, Some((220, 311)));
            }
            at += 6 + n;
        }
    }
    #[track_caller]
    pub fn until(&mut self, what: &str, done: impl FnMut(&mut Phone) -> bool) { self.until_in(40, what, done) }
    /// `until` with as many seconds as it may take. (Who left without a word counts as the writer of the PDF for 90 s.)
    #[track_caller]
    pub fn until_in(&mut self, seconds: u64, what: &str, mut done: impl FnMut(&mut Phone) -> bool) {
        let end = Instant::now() + Duration::from_secs(seconds);
        while !done(self) {
            if Instant::now() > end {
                let states = ["shell", "auth", "home", "drive.home", "doc.open", "doc.session", "doc.save_state", "collab", "export.pdf", "export.upload", "editor.input", "editor.toolbar", "editor.selection", "home.dialogs"].map(|m| format!("\n{m}: {}", self.e.test(&format!("{m}.state"), "[]")));
                let log = self.device.log.lock().unwrap().clone();
                panic!("timeout: {what}{}\n{}", states.concat(), log[log.len().saturating_sub(30)..].join("\n"));
            }
            self.turn();
        }
    }
    pub fn cmd(&mut self, name: &str, args: Value) -> Value {
        let text = self.e.test(name, &args.to_string());
        serde_json::from_str(&text).unwrap_or(Value::Null)
    }
    pub fn state(&mut self, module: &str) -> Value { self.cmd(&format!("{module}.state"), json!([])) }

    pub fn touch(&mut self, action: u8, x: f64, y: f64) {
        let mut w = Writer::default();
        w.u8(action);
        w.u8(3);
        w.i32(7);
        w.i32(0);
        w.u32(0);
        w.u32(1);
        w.u32((x as f32).to_bits());
        w.u32((y as f32).to_bits());
        w.f64(clock::monotonic_ms());
        for v in [if action == 3 { 0.0f32 } else { 0.5 }, 0.0, 0.0] {
            w.u32(v.to_bits());
        }
        w.u32((action != 3) as u32);
        self.status = self.e.pointer(&w.buf);
    }
    pub fn tap(&mut self, selector: &str) {
        self.until(selector, |p| p.e.rect(selector).is_some());
        let [x, y, w, h] = self.e.rect(selector).unwrap();
        self.touch(1, x + w / 2.0, y + h / 2.0);
        self.touch(3, x + w / 2.0, y + h / 2.0);
    }

    pub fn signed_in(net: &Net, dir: &Dir) -> Phone {
        let mut p = Phone::new(net, dir);
        if p.state("shell")["view"] != "home" {
            p.tap("#btn-welcome-start");
            p.tap("#btn-welcome-login");
        }
        p.home();
        p
    }
    pub fn home(&mut self) {
        self.until("Home", |p| p.state("shell")["view"] == "home" && p.e.test("shell.state", "[]").contains(ANA));
    }
    pub fn open(&mut self, id: &str) {
        let n = self.state("doc.open")["log"].as_array().map_or(0, Vec::len);
        assert_eq!(self.cmd("doc.open.open", json!({"id": id, "name": "Notes.pdf"})), true);
        self.until("the document is open", |p| p.state("doc.open")["log"].as_array().is_some_and(|l| l.len() > n && l.last().unwrap() == &json!([id, true])));
    }
    pub fn stroke(&mut self) {
        let n = self.live();
        self.until("a stroke", |p| p.cmd("doc.session.stroke", json!([])) == true);
        self.until("the stroke is on the disk", |p| p.live() == n + 1 && p.state("doc.session")["uncommitted"] == 0);
    }
    pub fn live(&mut self) -> u64 { self.state("doc.session")["live"].as_u64().unwrap_or(0) }
    pub fn is_saved(&mut self) -> bool { self.state("doc.save_state")["phase"] == "saved" }
    pub fn saved(&mut self) { self.until("saved in Drive", Phone::is_saved); }
    /// `until` with another device running.
    pub fn with(&mut self, other: &mut Phone, what: &str, mut done: impl FnMut(&mut Phone, &mut Phone) -> bool) {
        self.until(what, |p| {
            other.turn();
            done(p, other)
        });
    }
}

/// A document of three strokes made on `dir` and saved in Drive.
pub fn document(net: &Net, dir: &Dir) -> (Phone, String) {
    let mut p = Phone::signed_in(net, dir);
    p.until("a document can be made", |p| p.cmd("doc.create.new", json!({"folder": "", "name": "Notes"})) == true);
    p.until("a new document", |p| p.state("doc.session")["writable"] == true);
    for _ in 0..3 {
        p.stroke();
    }
    p.saved();
    let id = p.state("doc.session")["docId"].as_str().unwrap().to_string();
    (p, id)
}
