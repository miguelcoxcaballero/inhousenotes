//! Event-driven host loop. Unlike the input stress probes there is no polling tick.
use crate::display::Display;
use crate::evidence::{ms, pss_kib, Meta, Sandbox};
use crate::generate;
use ihn_app::abi::mode;
use ihn_native::clock::monotonic_ms;
use ihn_native::engine::{ret, Engine, Options};
use ihn_native::platform::{op, Platform};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

enum Signal {
    Wake(String),
    Service(u32, u8),
    Error,
}

struct Events(Sender<Signal>);
impl Platform for Events {
    fn wake(&self) {
        let thread = std::thread::current();
        let _ = self
            .0
            .send(Signal::Wake(thread.name().unwrap_or("other").to_owned()));
    }
    fn request(&self, req: u32, op: u8, _: &[u8]) {
        let _ = self.0.send(Signal::Service(req, op));
    }
    fn intl(&self, _: u32, text: &str) -> String {
        text.to_owned()
    }
    fn log(&self, level: u32, _: &str) {
        if level >= 3 {
            let _ = self.0.send(Signal::Error);
        }
    }
}

#[derive(Default)]
struct Count {
    sources: BTreeMap<String, usize>,
    frames: usize,
    services: BTreeMap<u8, usize>,
    streams: usize,
    events: Vec<Value>,
}

struct Loop {
    e: Engine,
    events: Receiver<Signal>,
    frame: Option<Instant>,
    display: Display,
}

impl Loop {
    fn consume(&mut self, status: u32, n: &mut Count) {
        // Like Kotlin Engine.request(), coalesce requests for the same future frame.
        if status & ret::FRAME != 0 && self.frame.is_none() {
            self.frame = Some(Instant::now() + Duration::from_secs_f64(1. / 120.));
        }
        if status & ret::STREAM != 0 {
            let remote = self.e.remote();
            let bytes = self.e.stream();
            n.streams += 1;
            self.display
                .consume(bytes, |id| remote.complete(id, 1, vec![]))
                .unwrap();
        }
    }

    fn observe(&mut self, interval: Duration) -> Count {
        let start = Instant::now();
        let end = start + interval;
        let mut n = Count::default();
        loop {
            let now = Instant::now();
            if now >= end {
                break;
            }
            let event = if self.frame.is_some_and(|at| at <= now) {
                self.frame = None;
                n.frames += 1;
                let status = self.e.frame(monotonic_ms());
                self.consume(status, &mut n);
                "frame".to_owned()
            } else {
                // A timer wake comes from the actual engine alarm via Inbox, never a polling loop.
                let until = self.frame.unwrap_or(end).min(end);
                match self
                    .events
                    .recv_timeout(until.saturating_duration_since(now))
                {
                    Ok(Signal::Wake(source)) => {
                        *n.sources.entry(source.clone()).or_default() += 1;
                        let status = self.e.pump();
                        self.consume(status, &mut n);
                        source
                    }
                    Ok(Signal::Service(id, op)) => {
                        *n.services.entry(op).or_default() += 1;
                        if id != 0 {
                            self.e.remote().complete(
                                id,
                                if op == op::SECRET { 0 } else { -1 },
                                vec![],
                            );
                        }
                        format!("service-{op}")
                    }
                    Ok(Signal::Error) => panic!("engine logged an error"),
                    Err(RecvTimeoutError::Disconnected) => panic!("platform unexpectedly dropped"),
                    Err(RecvTimeoutError::Timeout) => continue,
                }
            };
            if n.events.len() < 32 {
                n.events.push(json!([ms(start.elapsed()), event]));
            }
        }
        n
    }

    fn home(&mut self) {
        assert!(self.e.is_ready());
        let state: Value = serde_json::from_str(&self.e.test("shell.state", "[]")).unwrap();
        assert_eq!(state["view"], "home", "not measuring Home");
        let account: Value = serde_json::from_str(&self.e.test("auth.state", "[]")).unwrap();
        assert_eq!(account["email"], generate::ACCOUNT);
    }
}

pub fn run(seconds: u64, meta: Meta) {
    let dir = Sandbox::new();
    generate::seed(&dir.0, &generate::document(1, 25));
    let (send, events) = mpsc::channel();
    let opts = Options {
        language: "en".into(),
        platform: "Android".into(),
        region: "US".into(),
        flags: mode::E2E,
        touch_points: 10,
        time_zone: "UTC".into(),
        url: "https://inhousenotes.com/".into(),
        ..Default::default()
    };
    let e = Engine::create(
        opts,
        &dir.0.join("files"),
        &dir.0.join("cache"),
        Arc::new(Events(send)),
    )
    .unwrap();
    let mut driver = Loop {
        e,
        events,
        frame: None,
        display: Display::default(),
    };
    let status = driver.e.pump();
    driver.consume(status, &mut Count::default());
    let boot = driver.observe(Duration::from_secs(3));
    assert!(
        boot.frames > 0 && boot.streams > 0,
        "event loop did not present the app"
    );
    driver.home();
    // Test API inspection itself wakes the inbox. Leave two seconds without
    // instrumentation before opening the measurement window.
    driver.observe(Duration::from_secs(2));
    let before = pss_kib();
    let start = Instant::now();
    let count = driver.observe(Duration::from_secs(seconds));
    let duration = ms(start.elapsed());
    let after = pss_kib();
    driver.home();
    let wakes = count.sources.values().sum::<usize>();
    let key = if seconds == 60 && meta.official() {
        "native.idleWakeups"
    } else {
        "stress.idleWakeups"
    };
    meta.report(
        key, json!(wakes + count.frames),
        "Native Rust UI, cached account on offline Home, Linux host. Platform.wake callbacks including the engine alarm, plus requested vsync frames. No polling, input, or test queries during measurement. Excludes Kotlin/OS background services and timer callbacks coalesced inside one pump.",
        json!({"elapsedMs":duration,"warmupSeconds":5,"platformWakes":wakes,"frames":count.frames,
            "wakeThreads":count.sources,"services":count.services,"streams":count.streams,
            "firstEventsMs":count.events,"pssKiB":[before,after],"startupFrames":boot.frames}),
    );
}
