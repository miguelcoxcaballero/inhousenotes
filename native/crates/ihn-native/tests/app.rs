//! The desktop driver: the engine with the real app and UI, a scripted platform, and the Drive mock of the e2e suite
//! (`drive.mjs`, needs node) behind real HTTP.
//!
//! `cargo test -p ihn-native --features ui,testapi --test app`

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

const ANA: &str = "ana@example.test";

// ---- the internet ----

struct Net {
    node: Child,
    port: u16,
}
impl Net {
    fn new() -> Net {
        let file = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/drive.mjs");
        let mut node = Command::new("node").arg(file).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().expect("node");
        let mut line = String::new();
        BufReader::new(node.stdout.take().unwrap()).read_line(&mut line).unwrap();
        let net = Net { node, port: line.trim().parse().unwrap() };
        net.eval(&format!("mock.drive.addAccount({{email: '{ANA}', displayName: 'Ana Owner'}})"));
        net
    }
    /// Runs JavaScript with `mock` in scope.
    fn eval(&self, code: &str) -> Value {
        let (_, body) = post(self.port, "/eval", "", code.as_bytes()).unwrap();
        serde_json::from_slice(&body).unwrap_or_else(|_| panic!("{code}: {}", String::from_utf8_lossy(&body)))
    }
    /// `METHOD path` of every request since the last call that is about the content of `file`.
    fn content_calls(&self, file: &str) -> Vec<String> {
        let calls = self.eval(&format!("return mock.calls.splice(0).filter(c => c.path.includes('/files/{file}') && (/alt=media/.test(c.url) || c.path.startsWith('/upload/'))).map(c => c.method + ' ' + c.path)"));
        calls.as_array().unwrap().iter().map(|c| c.as_str().unwrap().to_string()).collect()
    }
    fn revisions(&self, file: &str) -> u64 { self.eval(&format!("return mock.drive.file('{file}').revisions.length")).as_u64().unwrap() }
}
impl Drop for Net {
    fn drop(&mut self) {
        drop(self.node.stdin.take());
        let _ = self.node.wait();
    }
}

type Head = HashMap<String, String>;

fn post(port: u16, path: &str, head: &str, body: &[u8]) -> std::io::Result<(Head, Vec<u8>)> {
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
struct Device {
    port: u16,
    remote: Mutex<Option<Remote>>,
    woken: Mutex<bool>,
    wake: Condvar,
    secrets: Mutex<HashMap<String, String>>,
    log: Mutex<Vec<String>>,
}

struct Shim(Arc<Device>);

impl Device {
    fn answer(&self, req: u32, status: i32, data: Vec<u8>) {
        if let (true, Some(r)) = (req != 0, &*self.remote.lock().unwrap()) {
            r.complete(req, status, data);
        }
    }

    fn http(&self, req: u32, args: &[u8]) -> Option<(i32, Vec<u8>)> {
        let mut r = Reader::new(args);
        let (method, url, headers) = (r.str()?, r.str()?, r.str()?);
        r.u32()?;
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
        let Ok((head, body)) = post(self.port, "/", &head, &body) else { return Some((-1, b"offline".to_vec())) };
        self.remote.lock().unwrap().as_ref()?.message(chan::HEADERS, req.to_le_bytes().to_vec());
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
    fn oauth(&self, args: &[u8]) -> Option<()> {
        let mut r = Reader::new(args);
        let state = r.str()?.split(['?', '&']).find_map(|p| p.strip_prefix("state="))?.to_string();
        post(self.port, "/eval", "", format!("mock.codes.set('code-1', '{ANA}')").as_bytes()).ok()?;
        self.remote.lock().unwrap().as_ref()?.message(1, format!("code=code-1&state={state}").into_bytes());
        Some(())
    }

    fn secret(&self, args: &[u8]) -> Option<Vec<u8>> {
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
        std::thread::spawn(move || match op {
            op::HTTP => {
                let (status, data) = d.http(req, &args).unwrap_or((-1, b"bad request".to_vec()));
                d.answer(req, status, data);
            }
            op::OAUTH => {
                d.answer(req, 0, vec![]);
                d.oauth(&args).unwrap();
            }
            // The paper of a page.
            op::CANVAS_ENCODE => d.answer(req, 0, include_bytes!("white.jpg").to_vec()),
            op::SECRET => d.answer(req, 0, d.secret(&args).unwrap()),
            op::CANCEL | op::PDF_CLOSE => {}
            _ => d.answer(req, -1, vec![]),
        });
    }
    fn intl(&self, _: u32, input: &str) -> String { input.into() }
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
struct Dir(PathBuf);
impl Dir {
    fn new(name: &str) -> Dir {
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

struct Phone {
    e: Engine,
    device: Arc<Device>,
    pumps: u32,
    frames: u32,
    /// Images read from files.
    files: u32,
    last: f64,
    status: u32,
}

impl Phone {
    fn start(net: &Net, dir: &Dir) -> Phone {
        let device = Arc::new(Device { port: net.port, ..Default::default() });
        let options = Options {
            language: "en".into(),
            platform: "Android".into(),
            region: "US".into(),
            time_zone: "UTC".into(),
            user_agent: "test".into(),
            flags: mode::APP | mode::E2E | mode::ONLINE,
            touch_points: 5,
            url: "https://inhousenotes.com/".into(),
            ..Default::default()
        };
        let e = Engine::create(options, &dir.0.join("files"), &dir.0.join("cache"), Arc::new(Shim(device.clone()))).unwrap();
        *device.remote.lock().unwrap() = Some(e.remote());
        Phone { e, device, pumps: 0, frames: 0, files: 0, last: 0.0, status: 0 }
    }
    fn new(net: &Net, dir: &Dir) -> Phone {
        let mut p = Phone::start(net, dir);
        p.until("the app is ready", |p| p.e.is_ready());
        p
    }

    /// What the UI thread does: pumps when it was woken, draws when a frame was asked for, else sleeps.
    fn turn(&mut self) {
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
    fn images(&mut self) {
        let remote = self.e.remote();
        let stream = self.e.stream();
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
    fn until(&mut self, what: &str, mut done: impl FnMut(&mut Phone) -> bool) {
        let end = Instant::now() + Duration::from_secs(60);
        while !done(self) {
            if Instant::now() > end {
                let states = ["shell", "doc.open", "doc.session", "doc.save_state", "collab", "export.pdf", "export.upload"].map(|m| format!("\n{m}: {}", self.e.test(&format!("{m}.state"), "[]")));
                let log = self.device.log.lock().unwrap().clone();
                panic!("timeout: {what}{}\n{}", states.concat(), log[log.len().saturating_sub(30)..].join("\n"));
            }
            self.turn();
        }
    }
    fn cmd(&mut self, name: &str, args: Value) -> Value {
        let text = self.e.test(name, &args.to_string());
        serde_json::from_str(&text).unwrap_or(Value::Null)
    }
    fn state(&mut self, module: &str) -> Value { self.cmd(&format!("{module}.state"), json!([])) }

    fn touch(&mut self, action: u8, x: f64, y: f64) {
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
    fn tap(&mut self, selector: &str) {
        self.until(selector, |p| p.e.rect(selector).is_some());
        let [x, y, w, h] = self.e.rect(selector).unwrap();
        self.touch(1, x + w / 2.0, y + h / 2.0);
        self.touch(3, x + w / 2.0, y + h / 2.0);
    }

    fn signed_in(net: &Net, dir: &Dir) -> Phone {
        let mut p = Phone::new(net, dir);
        if p.state("shell")["view"] != "home" {
            p.tap("#btn-welcome-start");
            p.tap("#btn-welcome-login");
        }
        p.home();
        p
    }
    fn home(&mut self) {
        self.until("Home", |p| p.state("shell")["view"] == "home" && p.e.test("shell.state", "[]").contains(ANA));
    }
    fn open(&mut self, id: &str) {
        let n = self.state("doc.open")["log"].as_array().map_or(0, Vec::len);
        assert_eq!(self.cmd("doc.open.open", json!({"id": id, "name": "Notes.pdf"})), true);
        self.until("the document is open", |p| p.state("doc.open")["log"].as_array().is_some_and(|l| l.len() > n && l.last().unwrap() == &json!([id, true])));
    }
    fn stroke(&mut self) {
        let n = self.live();
        self.until("a stroke", |p| p.cmd("doc.session.stroke", json!([])) == true);
        self.until("the stroke is on the disk", |p| p.live() == n + 1 && p.state("doc.session")["uncommitted"] == 0);
    }
    fn live(&mut self) -> u64 { self.state("doc.session")["live"].as_u64().unwrap_or(0) }
    fn is_saved(&mut self) -> bool { self.state("doc.save_state")["phase"] == "saved" }
    fn saved(&mut self) { self.until("saved in Drive", Phone::is_saved); }
    /// `until` with another device running.
    fn with(&mut self, other: &mut Phone, what: &str, mut done: impl FnMut(&mut Phone, &mut Phone) -> bool) {
        self.until(what, |p| {
            other.turn();
            done(p, other)
        });
    }
}

/// A document of three strokes made on `dir` and saved in Drive.
fn document(net: &Net, dir: &Dir) -> (Phone, String) {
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

#[test]
fn a_document_goes_from_one_device_to_another_and_back() {
    let (net, a, b) = (Net::new(), Dir::new("a"), Dir::new("b"));
    let (mut p, id) = document(&net, &a);
    assert!(net.revisions(&id) >= 1);
    let want = p.state("doc.session")["snapshot"].clone();
    // A device that has nothing.
    let mut q = Phone::signed_in(&net, &b);
    q.until("the preview on the card", |q| q.files > 0);
    q.open(&id);
    q.until("the same content", |q| q.state("doc.session")["snapshot"] == want);
    q.stroke();
    p.with(&mut q, "the stroke of the other device", |p, _| p.live() == 4);
    p.stroke();
    p.with(&mut q, "the stroke of the first device", |_, q| q.live() == 5);
    p.with(&mut q, "both saved", |p, q| p.is_saved() && q.is_saved());
    // A new process: everything is there at once.
    let want = p.state("doc.session")["snapshot"].clone();
    drop((p, q));
    let mut p = Phone::signed_in(&net, &a);
    p.open(&id);
    assert_eq!(p.state("doc.session")["snapshot"], want);
}

/// The largest chunk of `doc` in the database.
fn chunk(dir: &Dir, doc: &str) -> Option<Vec<u8>> {
    let c = rusqlite::Connection::open(dir.0.join("files/ihn/store.db")).unwrap();
    let store: i64 = c.query_row("SELECT s.id FROM stores s JOIN dbs d ON d.id = s.db WHERE d.name = 'inhouse-notes-v6' AND s.name = 'chunks'", [], |r| r.get(0)).ok()?;
    // The key encoding adds one to the characters of a text.
    let key: Vec<u8> = doc.bytes().map(|b| b + 1).collect();
    c.query_row(&format!("SELECT v FROM s{store} WHERE instr(k, ?1) ORDER BY length(v) DESC LIMIT 1"), [key], |r| r.get(0)).ok()
}

/// Damages the page of the database that holds that chunk; the next start salvages. Of the journal only the last
/// entry is left, as when the others are some days old: compaction removes those.
fn damage(dir: &Dir, doc: &str) {
    let file = dir.0.join("files/ihn/store.db");
    let row = chunk(dir, doc).unwrap();
    let c = rusqlite::Connection::open(&file).unwrap();
    let ops: i64 = c.query_row("SELECT id FROM stores WHERE name = 'ops'", [], |r| r.get(0)).unwrap();
    assert!(c.execute(&format!("DELETE FROM s{ops} WHERE rowid < (SELECT max(rowid) FROM s{ops})"), []).unwrap() > 0);
    c.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(())).unwrap();
    drop(c);
    let mut bytes = std::fs::read(&file).unwrap();
    let part = &row[..row.len().min(200)];
    let at = bytes.windows(part.len()).position(|w| w == part).unwrap() / 4096 * 4096;
    bytes[at..at + 100].fill(0x5a);
    std::fs::write(&file, bytes).unwrap();
    std::fs::write(dir.0.join("files/ihn/store.db.damaged"), b"").unwrap();
}

/// REVIEW-native.md C1.
#[test]
fn a_salvaged_document_takes_the_file_in_drive_before_it_writes_one() {
    let (net, a, b) = (Net::new(), Dir::new("a"), Dir::new("b"));
    let (mut p, id) = document(&net, &a);
    p.cmd("doc.session.compact", json!([]));
    // A stroke that only this device has.
    net.eval("mock.offline = true");
    p.stroke();
    assert_eq!(p.live(), 4);
    drop(p);
    damage(&a, &id);
    net.eval("mock.offline = false");
    net.content_calls(&id);
    let before = net.revisions(&id);

    let mut p = Phone::signed_in(&net, &a);
    let log = p.device.log.lock().unwrap().join("\n");
    assert!(log.contains("has been rebuilt") && log.contains(&id), "{log}");
    p.open(&id);
    p.until("merged", |p| p.live() == 4);
    p.saved();
    p.until("exported", |_| net.revisions(&id) > before);
    let calls = net.content_calls(&id);
    assert!(calls[0].starts_with("GET"), "the first thing is the download: {calls:?}");
    assert!(calls.iter().any(|c| c.contains("/upload/")), "{calls:?}");
    drop(p);
    // And Drive has everything.
    let mut q = Phone::signed_in(&net, &b);
    q.open(&id);
    q.until("four strokes from Drive", |q| q.live() == 4);
}

/// An engine with nothing to do sleeps (REVIEW-native.md C4).
#[test]
fn a_tap_costs_a_few_frames() {
    let (net, a) = (Net::new(), Dir::new("a"));
    let mut p = Phone::new(&net, &a);
    let run = |p: &mut Phone, ms: u64| {
        let (pumps, frames, end) = (p.pumps, p.frames, Instant::now() + Duration::from_millis(ms));
        while Instant::now() < end {
            p.turn();
        }
        (p.pumps - pumps, p.frames - frames)
    };
    run(&mut p, 2000);
    let idle = run(&mut p, 1000);
    assert!(idle.0 <= 5 && idle.1 <= 5, "idle: {idle:?} pumps and frames in a second");
    p.touch(1, 5.0, 5.0);
    p.touch(3, 5.0, 5.0);
    let after = run(&mut p, 2000);
    assert!(after.0 <= 20 && after.1 <= 130, "after a tap: {after:?} pumps and frames in two seconds");
}

/// Emulator run 51483119422: the main thread stood still for longer than the app waits for its database.
#[test]
fn a_slow_start_keeps_the_store() {
    let (net, a) = (Net::new(), Dir::new("a"));
    let (p, id) = document(&net, &a);
    // A background engine uses the store while the window is away and comes back.
    let headless = Options { flags: mode::APP | mode::HEADLESS | mode::ONLINE, url: "https://inhousenotes.com/".into(), ..Default::default() };
    let device = Arc::new(Device { port: net.port, secrets: Mutex::new(p.device.secrets.lock().unwrap().clone()), ..Default::default() });
    let mut worker = Engine::create(headless, &a.0.join("files"), &a.0.join("cache"), Arc::new(Shim(device.clone()))).unwrap();
    *device.remote.lock().unwrap() = Some(worker.remote());
    worker.frame(-1.0);
    drop(p);
    let mut p = Phone::start(&net, &a);
    let end = Instant::now() + Duration::from_secs(13);
    while Instant::now() < end {
        // Every turn of the main thread takes longer than any timeout of the store.
        p.turn();
        std::thread::sleep(Duration::from_millis(5500));
        worker.frame(-1.0);
    }
    p.home();
    p.open(&id);
    let s = p.state("doc.session");
    assert_eq!((&s["persistent"], &s["live"]), (&json!(true), &json!(3)), "{s}");
    p.stroke();
    let log = p.device.log.lock().unwrap().join("\n");
    assert!(!log.contains("degraded"), "{log}");
}
