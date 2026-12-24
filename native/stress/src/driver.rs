//! The real native UI, event loop and store. Stop at the Android display-list boundary.
use crate::evidence::ms;
use crate::generate::{Fixture, DOC, TITLE};
use ihn_app::abi::mode;
use ihn_native::clock::monotonic_ms;
use ihn_native::engine::{Engine, Options};
use ihn_native::platform::{op, Platform};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(crate) struct Offline {
    replies: Mutex<Vec<(u32, u8)>>,
}
impl Platform for Offline {
    fn wake(&self) {} // the host pumps on each tick
    fn request(&self, req: u32, op: u8, _args: &[u8]) {
        if req != 0 {
            self.replies.lock().unwrap().push((req, op));
        }
    }
    fn intl(&self, _op: u32, text: &str) -> String {
        text.to_owned()
    }
    fn log(&self, level: u32, text: &str) {
        if level >= 3 {
            eprintln!("engine error: {text}");
        }
    }
}

pub struct Driver {
    pub e: Engine,
    pub display: crate::display::Display,
    system: Arc<Offline>,
    pub recording: Option<crate::raster::Recording>,
}

impl Driver {
    pub fn new(f: &Fixture) -> Self {
        Self::record(f, None)
    }
    pub fn record(f: &Fixture, recording: Option<crate::raster::Recording>) -> Self {
        Self::start(&f.root, Default::default(), recording)
    }
    pub fn start(
        dir: &std::path::Path,
        legacy: std::path::PathBuf,
        recording: Option<crate::raster::Recording>,
    ) -> Self {
        let system = Arc::new(Offline::default());
        let opts = Options {
            language: "en".into(),
            platform: "Android".into(),
            region: "US".into(),
            flags: mode::E2E,
            legacy,
            touch_points: 10,
            time_zone: "UTC".into(),
            url: "https://inhousenotes.com/".into(),
            ..Default::default()
        };
        let e =
            Engine::create(opts, &dir.join("files"), &dir.join("cache"), system.clone()).unwrap();
        let mut d = Self {
            e,
            system,
            display: Default::default(),
            recording,
        };
        d.until("startup", |d| d.e.is_ready());
        d
    }
    pub fn tick(&mut self) -> usize {
        for (req, op) in self.system.replies.lock().unwrap().drain(..) {
            self.e
                .remote()
                .complete(req, if op == op::SECRET { 0 } else { -1 }, vec![]);
        }
        self.e.pump();
        self.e.frame(monotonic_ms());
        let remote = self.e.remote();
        let data = self.e.stream();
        if let Some(recording) = &mut self.recording {
            recording.write(data);
        }
        self.display
            .consume(data, |req| remote.complete(req, 1, vec![]))
            .expect("malformed display stream");
        data.len()
    }
    pub fn until(&mut self, phase: &str, mut done: impl FnMut(&mut Self) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            self.tick();
            if done(self) {
                break;
            }
            if Instant::now() > deadline {
                panic!(
                    "timeout at {phase}; open={}, shell={}, doc={}",
                    self.state("doc.open"),
                    self.state("shell"),
                    self.state("doc.session")
                );
            }
            std::thread::park_timeout(Duration::from_millis(1));
        }
    }
    pub fn state(&mut self, module: &str) -> Value {
        let value = self.e.test(&format!("{module}.state"), "[]");
        serde_json::from_str(&value).unwrap_or_else(|_| panic!("missing {module}.state: {value}"))
    }
    pub fn open(&mut self) -> f64 {
        self.open_file(DOC, TITLE)
    }
    pub fn open_file(&mut self, id: &str, title: &str) -> f64 {
        let old = self.state("doc.open")["log"].as_array().unwrap().len();
        let start = Instant::now();
        assert_eq!(
            self.e
                .test("doc.open.open", &json!({"id":id,"name":title}).to_string()),
            "true"
        );
        self.until("open", |d| {
            let open = d.state("doc.open");
            let log = open["log"].as_array().unwrap();
            if log.len() == old {
                return false;
            }
            assert_eq!(
                log.last(),
                Some(&json!([id, true])),
                "fixture did not open: {open}"
            );
            true
        });
        self.tick();
        ms(start.elapsed())
    }

    pub fn verify(&mut self, f: &Fixture) {
        let doc = self.state("doc.session");
        assert_eq!(doc["docId"], DOC, "{doc}");
        assert_eq!(doc["persistent"], true, "{doc}");
        assert_eq!(doc["pages"], f.pages, "{doc}");
        assert_eq!(doc["live"], f.strokes, "{doc}");
        assert_eq!(doc["snapshot"], f.expected, "{doc}");
        assert_eq!(doc["failed"], false, "{doc}");
    }
    pub fn close(&mut self) -> f64 {
        let start = Instant::now();
        assert!(self.e.back(), "Android Back not handled");
        self.until("home", |d| d.state("shell")["view"] == "home");
        // The app retains the session for sync until the next open. Count actual close signals there.
        ms(start.elapsed())
    }
}
