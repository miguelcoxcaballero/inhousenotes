//! The engine's side of the ABI: [`Core`] holds what the effects work on, [`Ctx`] (core + UI) is the `Host` the app
//! sees. Nothing here calls the app: completions and events become [`Event`]s in `Core::queue`, which the engine
//! delivers when the current call has returned, like `host.enter` in `host/entry.js`.

use crate::blob::{Blob, Obj, Objs};
use crate::inbox::{Inbox, Msg};
use crate::platform::{self, op, Args, Platform};
use crate::pool::Pool;
use crate::store::Shared;
use crate::timers::Timers;
use crate::ui::Ui;
use ihn_app::abi::{self, fam, kind, Node, OutBuf};
use ihn_app::{Ask, Host, IntlOp, LsOp, Metric, Rect};
use ihn_core::codec::{Reader, Writer};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::Arc;

/// An `App::event` call to make.
pub struct Event {
    pub kind: u32,
    pub payload: Vec<u8>,
}

/// What the platform answered to a request of the UI.
pub(crate) enum Answer {
    /// Element key, object handle.
    Files(u32, u32),
    Option(u32, i32),
    /// A paste or a drop.
    Transfer { ty: u8, x: f64, y: f64, obj: u32, files: bool },
}

type Then = Box<dyn FnOnce(&mut Core, i32, Vec<u8>)>;
type Later = Box<dyn FnOnce(&mut Core)>;

pub struct Core {
    pub out: OutBuf,
    pub inbox: Arc<Inbox>,
    pub platform: Arc<dyn Platform>,
    pub shared: Arc<Shared>,
    pub pool: Arc<Pool>,
    pub objs: Objs,
    /// Object URLs (`blob:…`).
    pub urls: HashMap<String, Blob>,
    pub queue: VecDeque<Event>,
    pub timers: Timers,
    /// Work of the engine itself with a due time (`performance.now` clock).
    later: BTreeMap<(u64, u64), Later>,
    /// Platform requests under way.
    asked: HashMap<u32, Then>,
    seq: u64,
    session: HashMap<String, String>,
    /// `clock::monotonic_ms` of `performance.now() == 0`.
    pub origin: f64,
    pub flags: u32,
    /// Render stream for the platform (families 2 and 5).
    pub stream: Vec<u8>,
    pub(crate) canvas: crate::canvas::Canvas,
    pub(crate) net: crate::net::Net,
    pub(crate) store: crate::fx::StoreFx,
    pub(crate) auth: crate::auth::Auth,
    pub(crate) sys: crate::sys::Sys,
    pub(crate) worker: Option<crate::worker::Worker>,
    pub(crate) peers: crate::peer::Peers,
    pub(crate) shell: crate::shell::Shell,
    /// The answer of the last `App::event(kind::TEST)`.
    pub test_result: Option<String>,
    pub ready: bool,
    pub(crate) ui_answers: Vec<Answer>,
    /// The store is ready for the app.
    pub start: bool,
    pub touch_points: u32,
    /// The heap will be returned to the system soon.
    pub tidying: bool,
    random: std::fs::File,
}

/// Answers a request exactly once, also when the work panicked.
pub struct Reply {
    inbox: Arc<Inbox>,
    req: u32,
    done: bool,
}

impl Reply {
    pub fn send(mut self, status: i32, obj: Option<Blob>, data: Vec<u8>) {
        self.done = true;
        self.inbox.push(Msg::Io { req: self.req, status, obj, data });
    }
    /// The answer is given another way.
    pub fn disarm(mut self) { self.done = true }
    pub fn fail(self, message: impl std::fmt::Display) { self.send(-1, None, message.to_string().into_bytes()) }
}

impl Drop for Reply {
    fn drop(&mut self) {
        if !self.done {
            self.inbox.io(self.req, -1, b"The operation failed".to_vec());
        }
    }
}

impl Core {
    pub fn new(inbox: Arc<Inbox>, platform: Arc<dyn Platform>, shared: Arc<Shared>, flags: u32) -> std::io::Result<Core> {
        Ok(Core {
            out: OutBuf::default(),
            pool: Arc::new(Pool::new(3)),
            objs: Objs::default(),
            urls: HashMap::new(),
            queue: VecDeque::new(),
            timers: Timers::default(),
            later: BTreeMap::new(),
            asked: HashMap::new(),
            seq: 0,
            session: HashMap::new(),
            origin: crate::clock::monotonic_ms(),
            flags,
            stream: Vec::new(),
            canvas: Default::default(),
            net: Default::default(),
            store: Default::default(),
            auth: Default::default(),
            sys: Default::default(),
            worker: None,
            peers: Default::default(),
            shell: Default::default(),
            test_result: None,
            ready: false,
            ui_answers: Vec::new(),
            touch_points: 0,
            tidying: false,
            start: false,
            random: std::fs::File::open("/dev/urandom")?,
            inbox,
            platform,
            shared,
        })
    }

    pub fn now(&self) -> f64 { crate::clock::monotonic_ms() - self.origin }
    pub fn log(&self, level: u32, text: &str) { self.platform.log(level, text) }
    pub fn headless(&self) -> bool { self.flags & abi::mode::HEADLESS != 0 }
    pub(crate) fn number(&mut self) -> u64 {
        self.seq += 1;
        self.seq
    }

    // ---- events for the app ----

    pub fn event(&mut self, kind: u32, payload: Vec<u8>) { self.queue.push_back(Event { kind, payload }) }
    /// The completion of request `req`.
    pub fn io(&mut self, req: u32, status: i32, obj: u32, data: &[u8]) {
        let mut w = Writer { buf: Vec::with_capacity(12 + data.len()) };
        w.u32(req);
        w.i32(status);
        w.u32(obj);
        w.raw(data);
        self.event(kind::IO, w.buf);
    }
    /// Completion with a Blob: `obj` = its handle, data = `f64 size`.
    pub fn io_blob(&mut self, req: u32, status: i32, blob: Blob) {
        let size = blob.len() as f64;
        let obj = self.objs.hold(Obj::Blob(blob));
        self.io(req, status, obj, &size.to_le_bytes());
    }
    pub fn fail(&mut self, req: u32, message: impl std::fmt::Display) { self.io(req, -1, 0, message.to_string().as_bytes()) }
    pub fn reply(&self, req: u32) -> Reply { Reply { inbox: self.inbox.clone(), req, done: false } }
    pub fn message(&mut self, chan: u8, obj: u32, data: &[u8]) {
        let mut w = Writer { buf: Vec::with_capacity(5 + data.len()) };
        w.u8(chan);
        w.u32(obj);
        w.raw(data);
        self.event(kind::MESSAGE, w.buf);
    }
    pub fn life(&mut self, code: u8, a: f64, b: f64, c: f64, s: &str) {
        let mut w = Writer::default();
        w.u8(code);
        w.f64(a);
        w.f64(b);
        w.f64(c);
        w.str(s);
        self.event(kind::LIFECYCLE, w.buf);
    }

    // ---- requests to the platform ----

    /// Sends a request; `then` gets the answer on this thread.
    pub fn ask(&mut self, op: u8, args: Args, then: impl FnOnce(&mut Core, i32, Vec<u8>) + 'static) -> u32 {
        let id = platform::REQ_TAG | (self.number() as u32 & 0xff_ffff);
        self.asked.insert(id, Box::new(then));
        self.platform.request(id, op, &args.0);
        id
    }
    /// A request whose answer does not matter.
    pub fn tell(&mut self, op: u8, args: Args) {
        let id = platform::REQ_TAG | (self.number() as u32 & 0xff_ffff);
        self.platform.request(id, op, &args.0);
    }
    /// Gives up on a request.
    pub fn cancel(&mut self, id: u32) {
        if self.asked.remove(&id).is_some() {
            self.tell(op::CANCEL, Args::new().u32(id));
        }
    }
    fn answer(&mut self, req: u32, status: i32, data: Vec<u8>) {
        match self.asked.remove(&req) {
            Some(then) => then(self, status, data),
            None if req >> 24 != platform::REQ_TAG >> 24 => self.canvas_answer(req, status, data),
            None => {}
        }
    }
    /// A platform request that answers an app request with its status and data.
    pub fn relay(&mut self, req: u32, op: u8, args: Args) {
        self.ask(op, args, move |core, status, data| {
            if req != 0 {
                core.io(req, status, 0, &data);
            }
        });
    }

    // ---- own timers ----

    /// Runs `then` in `ms`; the result cancels it.
    pub fn after(&mut self, ms: f64, then: impl FnOnce(&mut Core) + 'static) -> (u64, u64) {
        let at = (((self.now() + ms.max(0.0)) * 1e3) as u64, self.number());
        self.later.insert(at, Box::new(then));
        at
    }
    pub fn forget(&mut self, token: (u64, u64)) { self.later.remove(&token); }
    pub fn run_later(&mut self, now: f64) {
        while let Some(e) = self.later.first_entry().filter(|e| e.key().0 as f64 <= now * 1e3) {
            e.remove()(self);
        }
    }
    pub fn deadline(&self) -> Option<f64> {
        let own = self.later.keys().next().map(|k| k.0 as f64 / 1e3 + 0.001);
        match (own, self.timers.deadline()) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    // ---- what other threads sent ----

    pub fn take(&mut self, msg: Msg) {
        match msg {
            Msg::Io { req, status, obj, data } => {
                let obj = obj.map_or(0, |b| self.objs.hold(Obj::Blob(b)));
                self.io(req, status, obj, &data);
            }
            Msg::Store { req, result } => match result {
                Ok(mut reply) => {
                    for (at, blob) in reply.blobs {
                        let id = self.objs.hold(Obj::Blob(blob));
                        reply.data[at..at + 4].copy_from_slice(&id.to_le_bytes());
                    }
                    self.io(req, 0, 0, &reply.data);
                }
                Err(e) => self.io(req, e.0, 0, e.1.as_bytes()),
            },
            Msg::Message { chan, obj, data } => {
                let obj = obj.map_or(0, |b| self.objs.hold(Obj::Blob(b)));
                self.message(chan, obj, &data);
            }
            Msg::Answer { req, status, data } => self.answer(req, status, data),
            Msg::Platform { chan, data } => self.platform_message(chan, &data),
            Msg::Storage(key) => self.life(abi::life::STORAGE, 0.0, 0.0, 0.0, &key),
            Msg::Call(f) => f(self),
            Msg::Image { .. } | Msg::Tick => {}
        }
    }

    fn platform_message(&mut self, chan: u8, data: &[u8]) {
        match chan {
            abi::chan::OAUTH => self.auth_callback(&String::from_utf8_lossy(data)),
            platform::chan::HEADERS => self.http_headers(Reader::new(data).u32().unwrap_or(0)),
            platform::chan::PART => {
                let mut r = Reader::new(data);
                if let Some(pid) = r.u32() {
                    self.http_part(pid, r.buf);
                }
            }
            platform::chan::FILES => self.shell_files(data),
            platform::chan::MEMORY => self.pool.run(crate::sys::purge),
            _ => self.message(chan, 0, data),
        }
    }
}

/// The host the app talks to: the core with the UI of this engine (none when headless).
pub struct Ctx<'a> {
    pub ui: Option<&'a mut Ui>,
    pub core: &'a mut Core,
}

impl Ctx<'_> {
    /// Applies what the app wrote. Records may put events in the queue; they never call the app.
    pub fn apply(&mut self) {
        while !self.core.out.w.buf.is_empty() {
            let buf = std::mem::take(&mut self.core.out.w.buf);
            let mut r = Reader::new(&buf);
            while let (Some(family), Some(op)) = (r.u8(), r.u8()) {
                let Some(payload) = r.bytes() else { break };
                self.record(family, op, payload);
            }
            if self.core.out.w.buf.is_empty() {
                // Keep the buffer, but not one that a single large flush made huge.
                let mut buf = buf;
                buf.clear();
                buf.shrink_to(256 << 10);
                self.core.out.w.buf = buf;
            }
        }
    }

    fn record(&mut self, family: u8, op: u8, payload: &[u8]) {
        match family {
            fam::DOM => {
                crate::shell::watch(self, op, payload);
                if let Some(ui) = &mut self.ui {
                    ui.apply(op, payload);
                }
            }
            fam::CANVAS => {
                self.core.canvas_batch(payload, self.ui.as_deref_mut());
            }
            _ => {
                if self.core.effect(op, payload).is_none() {
                    self.core.log(3, &format!("ihn: malformed or unknown effect 0x{op:02x}"));
                }
            }
        }
    }
}

impl Host for Ctx<'_> {
    fn out(&mut self) -> &mut OutBuf { &mut self.core.out }
    fn flush(&mut self) { self.apply() }
    fn rect(&mut self, h: Node) -> Rect {
        self.apply();
        self.ui.as_mut().map_or(Rect::default(), |ui| ui.rect(h))
    }
    fn metric(&mut self, h: Node, m: Metric) -> f64 {
        self.apply();
        self.ui.as_mut().map_or(0.0, |ui| ui.metric(h, m))
    }
    fn now(&self) -> f64 { self.core.now() }
    fn time(&self) -> f64 { crate::clock::wall_ms() }
    fn random(&mut self, buf: &mut [u8]) {
        use std::io::Read;
        if self.core.random.read_exact(buf).is_err() {
            // Ids must never repeat: without randomness nothing may go on.
            panic!("/dev/urandom cannot be read");
        }
    }
    fn ls(&mut self, op: LsOp, key: &str, val: Option<&str>) -> Option<String> { self.core.ls(op, key, val) }
    fn intl(&mut self, op: IntlOp, input: &str) -> String { self.core.platform.intl(op as u32, input) }
    fn log(&mut self, level: u32, msg: &str) { self.core.log(level, msg) }
    fn ask(&mut self, q: Ask, input: &str) -> String {
        self.apply();
        self.ui.as_mut().map_or(String::new(), |ui| ui.ask(q, input))
    }
}

impl Core {
    pub fn ls(&mut self, op: LsOp, key: &str, val: Option<&str>) -> Option<String> {
        let ls = &self.shared.ls;
        let changed = match op {
            LsOp::Get => return ls.get(key),
            LsOp::Set => ls.set(key, val.unwrap_or(""))?,
            LsOp::Remove => ls.remove(key),
            LsOp::SessionGet => return self.session.get(key).cloned(),
            LsOp::SessionSet => {
                self.session.insert(key.into(), val.unwrap_or("").into());
                false
            }
            LsOp::SessionRemove => {
                self.session.remove(key);
                false
            }
        };
        if changed {
            self.shared.ls_changed();
            self.shared.channels.storage(self.inbox.engine, key);
        }
        Some(String::new())
    }
}
