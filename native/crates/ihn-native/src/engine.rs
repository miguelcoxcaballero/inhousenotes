//! The engine: one `App` with its host. Everything here runs on the thread that owns the engine; other threads reach it
//! through [`Remote`].
//!
//! Order of things, as in `host/entry.js`: the app is never entered while it runs. What an effect or another thread
//! wants to tell it waits in `Core::queue` / the [`Inbox`] and is delivered when the current call has returned.

use crate::host::{Core, Ctx, Event};
use crate::inbox::{Inbox, Msg};
use crate::platform::{self, op, Args, Platform};
use crate::store::{import, Shared};
use crate::timers::Alarm;
use crate::ui::{Media, Request, Sink, Ui, Viewport};
use crate::host::Answer;
use ihn_app::abi::{kind, life, mode, Config};
use ihn_app::{App, Host};
use ihn_core::codec::{Reader, Writer};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How long the engine works on queued completions before it lets the thread do something else.
const SLICE: f64 = 8.0;
/// `IdleDeadline.timeRemaining()` never exceeds this.
const IDLE_MAX: f64 = 50.0;
/// Not worth starting idle work for less.
const IDLE_MIN: f64 = 2.0;
/// `requestAnimationFrame` without a display.
const HEADLESS_FRAME: f64 = 16.0;
/// This many panics within `PANIC_WINDOW` ms: the state of the app cannot be trusted any more.
const PANICS: usize = 3;
const PANIC_WINDOW: f64 = 10_000.0;

/// What `frame` and the input calls return.
pub mod ret {
    /// Schedule a vsync `frame`.
    pub const FRAME: u32 = 1;
    /// `stream` has records.
    pub const STREAM: u32 = 2;
    /// `preventDefault`.
    pub const CONSUMED: u32 = 4;
}

/// Shown when the old data is still where it was, but not here.
const NOT_YET: &str = "Notes of the previous version that were not uploaded could not be read yet. They are safe and will be tried again.";

/// Reads the profile of the previous (WebView) app. It must not change anything in the directory.
pub type Importer = fn(&Path) -> Result<import::Profile, String>;

/// `NativeCore.create` (docs/native/CONTRACTS.md §3.3).
#[derive(Clone)]
pub struct Options {
    pub user_agent: String,
    pub language: String,
    pub platform: String,
    pub time_zone: String,
    pub region: String,
    /// `abi::mode` bits.
    pub flags: u32,
    pub viewport: Viewport,
    pub touch_points: u32,
    pub media: Media,
    pub url: String,
    /// `<dataDir>/app_webview`; empty = nothing to import.
    pub legacy: PathBuf,
    pub version: String,
    /// `ihn_legacy::read_profile` when empty.
    pub importer: Option<Importer>,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            user_agent: String::new(),
            language: String::new(),
            platform: String::new(),
            time_zone: String::new(),
            region: String::new(),
            flags: 0,
            viewport: Viewport { w: 800.0, h: 1280.0, dpr: 1.0, safe: [0.0; 4] },
            touch_points: 0,
            media: media(0),
            url: String::new(),
            legacy: PathBuf::new(),
            version: String::new(),
            importer: None,
        }
    }
}

impl Options {
    pub fn decode(bytes: &[u8]) -> Option<Options> {
        let mut r = Reader::new(bytes);
        let r = &mut r;
        let f32 = |r: &mut Reader| r.u32().map(f32::from_bits);
        Some(Options {
            user_agent: r.str()?.into(),
            language: r.str()?.into(),
            platform: r.str()?.into(),
            time_zone: r.str()?.into(),
            region: r.str()?.into(),
            flags: r.u32()?,
            viewport: Viewport { w: f32(r)?, h: f32(r)?, dpr: f32(r)?, safe: [f32(r)?, f32(r)?, f32(r)?, f32(r)?] },
            touch_points: r.u32()?,
            media: media(r.u8()?),
            url: r.str()?.into(),
            legacy: r.str()?.into(),
            version: r.str()?.into(),
            importer: None,
        })
    }
}

pub fn media(bits: u8) -> Media { Media { dark: bits & 1 != 0, reduced_motion: bits & 2 != 0, hover: bits & 4 != 0, fine_pointer: bits & 8 != 0 } }

/// The part of an engine any thread may use. It may outlive the engine.
#[derive(Clone)]
pub struct Remote(Arc<Inbox>);

impl Remote {
    pub fn complete(&self, req: u32, status: i32, data: Vec<u8>) { self.0.push(Msg::Answer { req, status, data }) }
    pub fn message(&self, chan: u8, data: Vec<u8>) { self.0.push(Msg::Platform { chan, data }) }
    pub fn image_loaded(&self, image: u32, size: Option<(u32, u32)>) { self.0.push(Msg::Image { image, size }) }
}

pub struct Engine {
    app: Option<App>,
    ui: Option<Ui>,
    core: Core,
    alarm: Alarm,
    options: Options,
    begun: bool,
    /// Something changed what is on the screen since the last paint.
    dirty: bool,
    /// Time and length of the last frame.
    frame: (f64, f64),
    panics: Vec<f64>,
    handed: Vec<u8>,
}

/// Connects the UI to the app for the duration of one call.
struct Bridge<'a> {
    app: &'a mut App,
    core: &'a mut Core,
    panicked: bool,
}

impl Sink for Bridge<'_> {
    fn event(&mut self, ui: &mut Ui, kind: u32, payload: &[u8]) -> u32 {
        if let Some(bits) = crate::shell::event(&mut Ctx { ui: Some(ui), core: self.core }, kind, payload) {
            return bits;
        }
        match enter(self.app, Some(ui), self.core, |app, host| app.event(host, kind, payload)) {
            Some(bits) => bits,
            None => {
                self.panicked = true;
                0
            }
        }
    }
}

/// Runs one call into the app and applies what it wrote. `None`: it panicked; what it wrote until then is applied, as
/// the browser would have done.
fn enter<T>(app: &mut App, ui: Option<&mut Ui>, core: &mut Core, call: impl FnOnce(&mut App, &mut dyn Host) -> T) -> Option<T> {
    let mut ctx = Ctx { ui, core };
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| call(app, &mut ctx)));
    ctx.apply();
    result.ok()
}

impl Engine {
    /// Opens the store. The app starts at the first [`Engine::pump`], for which `platform.wake` was called.
    pub fn create(options: Options, files: &Path, cache: &Path, platform: Arc<dyn Platform>) -> Result<Engine, String> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        crate::hook(&platform);
        let shared = Shared::open(files, cache).map_err(|e| e.1)?;
        let inbox = Inbox::new(NEXT.fetch_add(1, Ordering::Relaxed), platform.clone());
        shared.channels.join(&inbox);
        let mut flags = options.flags | mode::APP | if options.media.dark { mode::DARK_SCHEME } else { 0 } | if options.media.reduced_motion { mode::REDUCED_MOTION } else { 0 };
        if !cfg!(feature = "testapi") {
            flags &= !mode::E2E;
        }
        let alarm = Alarm::start(inbox.clone()).map_err(|e| e.to_string())?;
        // To the app, a hidden page is one that has handed its work to the background. This engine is the background.
        if flags & mode::HEADLESS != 0 {
            flags &= !mode::HIDDEN;
        }
        let core = Core::new(inbox, platform, shared, flags).map_err(|e| e.to_string())?;
        let mut engine = Engine {
            app: None,
            ui: None,
            core,
            alarm,
            begun: false,
            dirty: true,
            frame: (0.0, 1000.0 / 60.0),
            panics: Vec::new(),
            handed: Vec::new(),
            options,
        };
        engine.core.sys.viewport = engine.viewport_now();
        engine.core.touch_points = engine.options.touch_points;
        if let Some(r) = &engine.core.shared.salvaged {
            engine.core.platform.log(3, &format!("The store was damaged and has been rebuilt: {r:?}"));
        }
        if !engine.core.headless() {
            engine.ui = Some(crate::ui::new(crate::assets::HTML, crate::assets::CSS, engine.options.viewport, engine.options.media, engine.core.platform.clone()));
        }
        // Nothing is asked of the platform before it knows this engine: the first pump starts the app.
        engine.core.inbox.push(Msg::Tick);
        Ok(engine)
    }

    pub fn remote(&self) -> Remote { Remote(self.core.inbox.clone()) }

    fn viewport_now(&self) -> (f64, f64, f64) {
        let v = &self.options.viewport;
        (v.w as f64, v.h as f64, if v.dpr > 0.0 { v.dpr as f64 } else { 1.0 })
    }

    /// The first start after the update from the WebView app takes over its data before the app looks at the store.
    fn import(&mut self) {
        if self.options.legacy.as_os_str().is_empty() || !self.options.legacy.is_dir() {
            return self.start();
        }
        let read: Importer = self.options.importer.unwrap_or(|dir| ihn_legacy::read_profile(dir).map_err(|e| e.to_string()));
        // Both engines may start at once: the lock lets one import and the other find it done.
        static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let (shared, inbox, dir, platform) = (self.core.shared.clone(), self.core.inbox.clone(), self.options.legacy.clone(), self.core.platform.clone());
        let version = if self.options.version.is_empty() { crate::assets::version().to_string() } else { self.options.version.clone() };
        self.core.pool.run(move || {
            // The engine must start whatever happens here.
            struct Go(Arc<Inbox>);
            impl Drop for Go {
                fn drop(&mut self) { self.0.push(Msg::Call(Box::new(|core| core.start = true))) }
            }
            let _go = Go(inbox);
            let _one = crate::store::lock(&ONE);
            if !shared.import_pending() {
                return;
            }
            let tell = || platform.request(0, op::NOTIFY, &Args::new().str(NOT_YET).u8(1).0);
            if !shared.import_try(&dir, &version) {
                return tell();
            }
            let failed = |why: String| {
                platform.log(3, &format!("The previous app's data could not be read completely: {why}"));
                tell();
            };
            let profile = match std::panic::catch_unwind(|| read(&dir)).unwrap_or_else(|_| Err("the reader failed".into())) {
                Ok(p) => p,
                Err(e) => {
                    shared.import_failed(&dir, &version);
                    return failed(e);
                }
            };
            match shared.import(profile) {
                Ok(import::Outcome::Already) => {}
                Ok(import::Outcome::Complete(r)) => platform.log(1, &format!("Took over the previous app's data: {r:?}")),
                Ok(import::Outcome::Incomplete(why, kept, r)) => {
                    shared.import_failed(&dir, &version);
                    failed(format!("{why}; {kept} records kept aside; taken over: {r:?}"));
                }
                // The store's fault, not the profile's.
                Err(e) => failed(e.1),
            }
        });
    }

    fn start(&mut self) {
        self.core.start = false;
        if self.app.is_some() {
            return;
        }
        self.core.boot_destination();
        let o = &self.options;
        if !o.url.is_empty() {
            self.core.sys.start_at(&o.url);
        }
        let (w, h, dpr) = self.viewport_now();
        let config = Config {
            version: if o.version.is_empty() { crate::assets::version().into() } else { o.version.clone() },
            url: self.core.sys.url().into(),
            user_agent: o.user_agent.clone(),
            language: o.language.clone(),
            flags: self.core.flags | if self.core.sys.boot_signed_in { ihn_app::shell::fx::BOOT_SIGNED_IN } else { 0 },
            viewport: (w, h),
            dpr,
            max_touch_points: o.touch_points,
            platform: o.platform.clone(),
            time_zone: o.time_zone.clone(),
            region: o.region.clone(),
        };
        if let Some(ui) = &mut self.ui {
            crate::shell::boot(&mut Ctx { ui: Some(ui), core: &mut self.core }, o.media.dark);
        }
        let mut app = App::new(config);
        let ok = enter(&mut app, self.ui.as_mut(), &mut self.core, |app, host| app.init(host)).is_some();
        self.app = Some(app);
        if !ok {
            self.panicked();
        }
        if let Some(ui) = &mut self.ui {
            crate::shell::start(&mut Ctx { ui: Some(ui), core: &mut self.core });
        }
        self.settle();
        self.arm();
        self.core.inbox.rewake();
    }

    fn panicked(&mut self) {
        let now = self.core.now();
        self.panics.retain(|t| now - t < PANIC_WINDOW);
        self.panics.push(now);
        if self.panics.len() >= PANICS {
            self.panics.clear();
            self.core.log(3, "ihn: too many failures, the engine starts again");
            self.core.platform.request(0, op::EXIT, &Args::new().u8(1).str("").0);
        }
    }

    /// Delivers everything that waits for the app, until nothing is left.
    fn settle(&mut self) -> u32 {
        let mut bits = 0;
        let Some(app) = &mut self.app else { return 0 };
        loop {
            if let Some(ui) = &mut self.ui {
                let mut sink = Bridge { app, core: &mut self.core, panicked: false };
                ui.pump(&mut sink);
                if sink.panicked {
                    self.panics.push(self.core.now());
                }
            }
            let Some(Event { kind, payload }) = self.core.queue.pop_front() else { break };
            match enter(app, self.ui.as_mut(), &mut self.core, |app, host| app.event(host, kind, &payload)) {
                Some(b) => bits |= b,
                None => self.panics.push(self.core.now()),
            }
        }
        if self.panics.len() >= PANICS {
            self.panics.pop();
            self.panicked();
        }
        bits
    }

    fn take(&mut self, msg: Msg) {
        match msg {
            Msg::Tick => self.alarm.fired(),
            Msg::Image { image, size } => {
                if let Some(ui) = &mut self.ui {
                    ui.image_loaded(image, size);
                    self.dirty = true;
                }
            }
            msg => self.core.take(msg),
        }
        if self.core.start {
            self.start();
        }
        if !self.core.ui_answers.is_empty() {
            self.ui_answers();
        }
        self.settle();
    }

    /// Delivers what other threads sent and the timers that are due, for at most about [`SLICE`] ms.
    pub fn pump(&mut self) -> u32 {
        if !std::mem::replace(&mut self.begun, true) {
            self.import();
        }
        let until = self.core.now() + SLICE;
        let mut limit = usize::MAX;
        loop {
            // What arrived while this thread was busy comes before the timers, or an answer that is here would be too
            // late for its timeout. Then in turns, so that a stream of completions cannot hold the timers up; each
            // round takes those set before it.
            let mark = self.core.timers.mark();
            let mut n = 0;
            while let Some(msg) = (n < limit).then(|| self.core.inbox.pop()).flatten() {
                self.take(msg);
                n += 1;
                if self.core.now() > until {
                    break;
                }
            }
            limit = 16;
            let now = self.core.now();
            self.core.run_later(now);
            self.settle();
            while self.app.is_some() {
                let Some(id) = self.core.timers.pop(now, mark) else { break };
                self.core.event(kind::TIMER, id.to_le_bytes().to_vec());
                self.settle();
            }
            if self.headless_frame(now) {
                self.settle();
            }
            if self.core.inbox.is_empty() {
                break;
            }
            if self.core.now() > until {
                self.core.inbox.rewake();
                break;
            }
        }
        let status = self.status();
        // Without a frame to wait for the thread is idle after this.
        if status & ret::FRAME == 0 || self.hidden() {
            let next = self.core.deadline().map_or(IDLE_MAX, |d| d - self.core.now());
            self.idle(next.min(IDLE_MAX));
        }
        self.idle_late();
        self.arm();
        self.status()
    }

    fn hidden(&self) -> bool { self.app.as_ref().is_none_or(|a| a.cfg.has(mode::HIDDEN)) || self.core.headless() }

    /// There is no vsync without a window: `requestAnimationFrame` follows a timer.
    fn headless_frame(&mut self, now: f64) -> bool {
        if self.ui.is_some() || !self.core.timers.raf || now < self.frame.0 + HEADLESS_FRAME {
            return false;
        }
        self.frame.0 = now;
        self.app_frame(now);
        true
    }

    fn app_frame(&mut self, now: f64) {
        self.core.timers.raf = false;
        if let Some(app) = &mut self.app {
            if enter(app, self.ui.as_mut(), &mut self.core, |app, host| app.frame(host, now)).is_none() {
                self.panicked();
            }
        }
    }

    /// Idle callbacks for `left` ms.
    fn idle(&mut self, left: f64) {
        let end = self.core.now() + left;
        while self.core.timers.has_idle() && self.core.inbox.is_empty() {
            let left = end - self.core.now();
            if left < IDLE_MIN {
                // What is left runs at the next opportunity; there may be no other reason to wake up.
                self.core.after(1.0, |_| ());
                break;
            }
            self.idle_one(left, false);
        }
    }

    /// Those whose timeout has passed run even without idle time.
    fn idle_late(&mut self) { while self.idle_one(0.0, true) {} }

    fn idle_one(&mut self, left: f64, late: bool) -> bool {
        let Some((id, timed_out)) = self.core.timers.pop_idle(self.core.now(), late) else { return false };
        let mut w = Writer::default();
        w.u32(id);
        w.f64(if timed_out { 0.0 } else { left });
        w.u8(timed_out as u8);
        self.core.event(kind::IDLE, w.buf);
        self.settle();
        true
    }

    /// `NativeCore.frame`: `time` = vsync (`CLOCK_MONOTONIC` ms), or negative for a [`Engine::pump`].
    pub fn frame(&mut self, time: f64) -> u32 {
        if time < 0.0 {
            return self.pump();
        }
        let (start, period) = (self.core.now(), time - self.core.origin - self.frame.0);
        let now = time - self.core.origin;
        // The shortest interval between frames is the display's; pauses and dropped frames only make it longer.
        if period > 3.0 {
            self.frame.1 = if period < self.frame.1 * 1.5 { self.frame.1 + (period - self.frame.1) * 0.2 } else { self.frame.1 };
        }
        self.frame.0 = now;
        self.settle();
        // The order of a browser frame: scrolling and animations, frame callbacks, layout and its observers, paint.
        self.with_ui(|ui, sink| drop(ui.frame(sink, now)));
        self.settle();
        if self.core.timers.raf {
            self.app_frame(now);
            self.settle();
        }
        if let (Some(ui), Some(_)) = (&mut self.ui, &self.app) {
            crate::shell::frame(&mut Ctx { ui: Some(ui), core: &mut self.core }, now);
        }
        self.with_ui(|ui, sink| ui.settle(sink));
        self.settle();
        if let Some(ui) = &mut self.ui {
            self.core.paint(ui);
        }
        self.dirty = false;
        self.requests();
        // The rest of the frame, minus what the platform needs to replay the stream.
        let left = self.frame.1 * 0.75 - (self.core.now() - start.min(now.max(start - self.frame.1)));
        if left >= IDLE_MIN {
            self.idle(left);
        }
        self.idle_late();
        self.arm();
        self.status()
    }

    fn status(&self) -> u32 {
        // What the UI has planned (a long press, a delayed animation) happens in a frame.
        let due = !self.hidden() && self.ui.as_ref().and_then(Ui::next_deadline).is_some_and(|d| d <= self.core.now());
        let frame = self.ui.is_some() && (due || self.dirty || self.ui.as_ref().is_some_and(Ui::wants_frame) || self.core.timers.raf || self.core.shell.moving());
        (if frame { ret::FRAME } else { 0 }) | (if self.core.stream.is_empty() { 0 } else { ret::STREAM })
    }

    /// Gives the alarm the next moment something is due.
    fn arm(&mut self) {
        let mut at = if self.app.is_some() { self.core.deadline() } else { None };
        if self.ui.is_none() && self.core.timers.raf {
            at = Some(at.unwrap_or(f64::MAX).min(self.frame.0 + HEADLESS_FRAME));
        }
        // One that has passed is served by the frame `status` asks for; without a window there are none.
        if let Some(d) = self.ui.as_ref().and_then(Ui::next_deadline).filter(|d| !self.hidden() && *d > self.core.now()) {
            at = Some(at.unwrap_or(f64::MAX).min(d));
        }
        self.alarm.set(at.map(|t| t + self.core.origin));
    }

    /// Records for the platform since the last call. Valid until the next call into the engine.
    pub fn stream(&mut self) -> &[u8] {
        self.handed.clear();
        self.handed.shrink_to(1 << 20);
        std::mem::swap(&mut self.handed, &mut self.core.stream);
        &self.handed
    }

    // ---- input ----

    /// Runs `act` with the UI connected to the app.
    fn with_ui<T>(&mut self, act: impl FnOnce(&mut Ui, &mut dyn Sink) -> T) -> Option<T> {
        let (Some(ui), Some(app)) = (&mut self.ui, &mut self.app) else { return None };
        let mut sink = Bridge { app, core: &mut self.core, panicked: false };
        // The UI itself may fail on something unforeseen: the app goes on without that event.
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| act(ui, &mut sink)));
        if sink.panicked || result.is_err() {
            self.panicked();
        }
        result.ok()
    }

    fn input(&mut self, act: impl FnOnce(&mut Ui, &mut dyn Sink) -> bool) -> u32 {
        let used = self.with_ui(act).unwrap_or(false);
        self.settle();
        self.requests();
        self.arm();
        self.status() | if used { ret::CONSUMED } else { 0 }
    }
    /// One pointer batch (docs/native/CONTRACTS.md §3.1).
    pub fn pointer(&mut self, batch: &[u8]) -> u32 {
        let origin = self.core.origin;
        self.input(|ui, sink| crate::ui::pointer(ui, sink, batch, origin).unwrap_or(false))
    }
    /// `meta`: `abi::ev` bits (modifiers, `REPEAT`).
    pub fn key(&mut self, down: bool, key: &str, code: &str, meta: u32) -> u32 {
        let now = self.core.now();
        self.input(|ui, sink| ui.key(sink, down, key, code, meta & !ihn_app::abi::ev::REPEAT, meta & ihn_app::abi::ev::REPEAT != 0, now))
    }
    pub fn text_edit(&mut self, key: u32, value: &str, start: u32, end: u32, action: u32) -> u32 {
        self.input(|ui, sink| {
            ui.text_edit(sink, key, value, (start as usize, end as usize), action as u8);
            true
        })
    }
    pub fn wheel(&mut self, x: f32, y: f32, dx: f32, dy: f32, meta: u32) -> u32 {
        let now = self.core.now();
        self.input(|ui, sink| ui.wheel(sink, x as f64, y as f64, dx as f64, dy as f64, meta, now))
    }

    /// What the UI wants from the platform.
    fn requests(&mut self) {
        for r in self.ui.as_mut().map(Ui::take_requests).unwrap_or_default() {
            match r {
                Request::PickFiles { key, accept, multiple } => {
                    let args = Args::new().str(&accept).u8(multiple as u8).path(self.core.shared.temp.dir());
                    self.core.ask(op::PICK_FILES, args, move |core, code, data| {
                        if let Some(files) = (code == 0).then(|| platform::read_files(&mut Reader::new(&data))).flatten().filter(|f| !f.is_empty()) {
                            let obj = core.objs.hold(crate::blob::Obj::Files(files));
                            core.ui_answers.push(Answer::Files(key, obj));
                        }
                    });
                }
                Request::Select { key, rect, options, selected } => {
                    let mut args = Args::new();
                    for v in rect {
                        args = args.u32((v as f32).to_bits());
                    }
                    args = args.u32(selected as u32).u32(options.len() as u32);
                    for (label, disabled) in &options {
                        args = args.str(label).u8(*disabled as u8);
                    }
                    self.core.ask(op::SELECT, args, move |core, code, data| {
                        if let Some(i) = Reader::new(&data).i32().filter(|_| code == 0) {
                            core.ui_answers.push(Answer::Option(key, i));
                        }
                    });
                }
                Request::OpenLink { href, download: Some(name), .. } => self.core.download(&href, &name),
                Request::OpenLink { href, .. } => {
                    let url = crate::net::resolve(self.core.sys.url(), &href).unwrap_or(href);
                    self.core.open_url(&url);
                }
                Request::Haptic(kind) => self.core.stream.extend([5, 9, 1, 0, 0, 0, kind]),
            }
        }
    }

    /// Answers of the platform that go to the UI, not to the app.
    fn ui_answers(&mut self) {
        for a in std::mem::take(&mut self.core.ui_answers) {
            self.dirty = true;
            self.with_ui(|ui, sink| match a {
                Answer::Files(key, obj) => ui.files_chosen(sink, key, obj),
                Answer::Option(key, i) => ui.select_option(sink, key, i),
                Answer::Transfer { ty, x, y, obj, files } => drop(ui.transfer(sink, ty, x, y, obj, files)),
            });
        }
    }
    /// The Back gesture; true when the app used it.
    pub fn back(&mut self) -> bool {
        if self.with_ui(|ui, sink| ui.cancel_dialog(sink)) == Some(true) {
            self.dirty = true;
            self.settle();
            self.arm();
            self.core.inbox.rewake();
            return true;
        }
        let Some(ui) = &mut self.ui else { return false };
        let used = self.app.is_some() && crate::shell::back(&mut Ctx { ui: Some(ui), core: &mut self.core });
        self.dirty |= used;
        self.settle();
        self.arm();
        if used {
            self.core.inbox.rewake();
        }
        used
    }

    // ---- lifecycle ----

    pub fn lifecycle(&mut self, code: u8, a: f64, b: f64, c: f64, s: &str) {
        match code {
            platform::life::DEEP_LINK => self.core.platform.request(0, op::EXIT, &Args::new().u8(1).str(s).0),
            life::VISIBILITY if self.core.headless() => {}
            platform::life::FLUSH => {
                self.flush(Duration::from_secs(2));
            }
            _ => {
                let bit = match code {
                    life::VISIBILITY => Some((mode::HIDDEN, a != 0.0)),
                    life::ONLINE => Some((mode::ONLINE, true)),
                    life::OFFLINE => Some((mode::ONLINE, false)),
                    _ => None,
                };
                if let Some((bit, on)) = bit {
                    self.core.flags = self.core.flags & !bit | if on { bit } else { 0 };
                }
                if self.app.is_some() {
                    self.core.life(code, a, b, c, s);
                    self.settle();
                }
                if matches!(code, life::BLUR | life::FOCUS) {
                    self.with_ui(|ui, sink| ui.focus_change(sink, code == life::FOCUS));
                    self.settle();
                }
                self.arm();
                self.core.inbox.rewake();
            }
        }
    }

    /// Lets the app finish what it has started to write; true when all of it is on the disk.
    pub fn flush(&mut self, limit: Duration) -> bool {
        let until = Instant::now() + limit;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            let done = self.core.shared.flush(left);
            // Completions may start the next transaction of a save.
            let mut more = false;
            while let Some(msg) = self.core.inbox.pop() {
                more |= matches!(msg, Msg::Store { .. });
                self.take(msg);
            }
            if !done || !more {
                self.arm();
                return done;
            }
        }
    }

    pub fn viewport(&mut self, v: Viewport) {
        self.options.viewport = v;
        if let Some(ui) = &mut self.ui {
            ui.set_viewport(v);
        }
        let (w, h, dpr) = self.viewport_now();
        self.core.sys.viewport = (w, h, dpr);
        self.dirty = true;
        if self.app.is_some() {
            self.core.life(life::RESIZE, w, h, dpr, "");
            self.core.shell_resized();
            self.settle();
        }
        self.arm();
        self.core.inbox.rewake();
    }

    pub fn media(&mut self, m: Media) {
        let old = std::mem::replace(&mut self.options.media, m);
        if let Some(ui) = &mut self.ui {
            ui.set_media(m);
        }
        self.dirty = true;
        for (code, bit, was, is) in [(life::SCHEME, mode::DARK_SCHEME, old.dark, m.dark), (life::MOTION, mode::REDUCED_MOTION, old.reduced_motion, m.reduced_motion)] {
            if was != is {
                self.core.flags = self.core.flags & !bit | if is { bit } else { 0 };
                if self.app.is_some() {
                    self.core.life(code, is as u8 as f64, 0.0, 0.0, "");
                }
            }
        }
        self.settle();
        self.arm();
        self.core.inbox.rewake();
    }

    pub fn is_ready(&self) -> bool { self.core.ready }

    /// The page, for the desktop driver.
    #[cfg(all(feature = "ui", feature = "testapi"))]
    pub fn page(&mut self) -> &mut Ui { self.ui.as_mut().expect("a headless engine has no page") }
    /// Where the first element of a CSS selector is (`x, y, w, h` in CSS px), for the desktop driver.
    #[cfg(all(feature = "ui", feature = "testapi"))]
    pub fn rect(&mut self, selector: &str) -> Option<[f64; 4]> {
        let ui = self.ui.as_mut()?;
        let n = ui.doc.query(ihn_ui::tree::Id::DOCUMENT, selector);
        let r = (!n.is_none()).then(|| ui.rect_of(n))?;
        (r.w > 0.0 && r.h > 0.0).then_some([r.x, r.y, r.w, r.h])
    }

    /// `__IHN_TEST_API__.cmd`.
    pub fn test(&mut self, name: &str, args: &str) -> String {
        if !cfg!(feature = "testapi") || self.app.is_none() {
            return String::new();
        }
        self.core.test_result = None;
        let mut w = Writer::default();
        w.str(name);
        w.str(args);
        self.core.event(kind::TEST, w.buf);
        self.settle();
        self.arm();
        self.core.inbox.rewake();
        self.core.test_result.take().unwrap_or_else(|| "undefined".into())
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let engine = self.core.inbox.engine;
        for id in self.core.net.pending() {
            self.core.platform.request(0, op::CANCEL, &Args::new().u32(id).0);
        }
        self.core.inbox.close();
        self.core.shared.close_engine(engine);
        // Without its connections nothing of this engine can be issued any more; what was issued gets written.
        self.core.shared.flush(Duration::from_secs(2));
    }
}
