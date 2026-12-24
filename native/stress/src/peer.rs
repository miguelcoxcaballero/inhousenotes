//! Native end of the cross-runtime test. Only synthetic session data and a new private store.
//! Platform requests are sent to the parent test process. No network access from here.
use crate::{display::Display, evidence::Sandbox, generate};
use ihn_app::abi::{life, mode};
use ihn_core::codec::{b64_decode, b64_encode, Reader, Writer};
use ihn_core::op::Body;
use ihn_core::snapshot;
use ihn_native::clock::monotonic_ms;
use ihn_native::engine::{Engine, Options};
use ihn_native::platform::{op, Platform};
use ihn_native::store::Shared;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufRead, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

struct Ask(u32, u8, Vec<u8>);
#[derive(Default)]
struct Queue(Mutex<Vec<Ask>>);
impl Platform for Queue {
    fn wake(&self) {}
    fn request(&self, req: u32, op: u8, args: &[u8]) {
        if req != 0 || op == op::BACKGROUND_SYNC {
            self.0.lock().unwrap().push(Ask(req, op, args.to_vec()));
        }
    }
    fn intl(&self, _: u32, s: &str) -> String {
        s.to_owned()
    }
    fn log(&self, level: u32, text: &str) {
        if level >= 3 || (level == 2 && std::env::var_os("IHN_STRESS_DEBUG").is_some()) {
            eprintln!("native test engine: {text}");
        }
    }
}

fn owned(root: &Path, path: &str) -> PathBuf {
    let p = PathBuf::from(path);
    assert!(p
        .parent()
        .unwrap()
        .canonicalize()
        .unwrap()
        .starts_with(root.canonicalize().unwrap()));
    assert!(!p.is_symlink() && p.file_name().is_some());
    p
}

type Outputs = BTreeMap<u32, Option<PathBuf>>;
fn http(id: u32, args: &[u8], dir: &Path, pending: &mut Outputs) -> Value {
    let mut r = Reader::new(args);
    let method = r.str().unwrap();
    let url = r.str().unwrap();
    let head = r.str().unwrap();
    let flags = r.u32().unwrap();
    r.f64().unwrap();
    let mut body = Vec::new();
    for _ in 0..r.u32().unwrap() {
        match r.u8().unwrap() {
            1 => body.extend_from_slice(r.bytes().unwrap()),
            2 => {
                let mut file = File::open(owned(dir, r.str().unwrap())).unwrap();
                let off = r.f64().unwrap() as u64;
                let len = r.f64().unwrap() as u64;
                file.seek(SeekFrom::Start(off)).unwrap();
                assert_eq!(file.take(len).read_to_end(&mut body).unwrap() as u64, len);
            }
            _ => panic!("invalid HTTP part"),
        }
    }
    let out = r.str().unwrap();
    assert!(r.is_empty());
    assert!(pending
        .insert(id, (!out.is_empty()).then(|| owned(dir, out)))
        .is_none());
    json!({"id":id,"method":method,"url":url,"headers":head,"noCache":flags&1!=0,"body":b64_encode(&body,false)})
}
fn respond(e: &Engine, reply: &Value, pending: &mut Outputs) {
    let id = reply["id"].as_u64().unwrap() as u32;
    let status = reply["status"].as_i64().unwrap() as i32;
    let path = pending.remove(&id).unwrap();
    let mut w = Writer::default();
    if status >= 100 {
        w.str(reply["headers"].as_str().unwrap());
        let body = b64_decode(reply["body"].as_str().unwrap().as_bytes()).unwrap();
        if let Some(path) = path {
            File::create_new(path).unwrap().write_all(&body).unwrap();
            w.f64(body.len() as f64);
        } else {
            w.raw(&body);
        }
    }
    e.remote().complete(id, status, w.buf);
}

fn print_json(data: Value) {
    println!("{data}");
    std::io::stdout().flush().unwrap();
}
fn boot(
    dir: &Path,
    entries: Option<&Value>,
    q: Arc<Queue>,
    flags: Option<u32>,
    android: bool,
) -> Engine {
    let files = dir.join("files");
    let cache = dir.join("cache");
    if let Some(entries) = entries {
        let s = Shared::open(&files, &cache).unwrap();
        for (k, v) in entries.as_object().unwrap() {
            s.ls.set(k, v.as_str().unwrap()).unwrap();
        }
        s.ls_changed();
        assert!(s.flush(Duration::from_secs(10)));
    }
    let mut opts = Options {
        language: "en".into(),
        platform: "Android".into(),
        region: "US".into(),
        flags: mode::E2E | if entries.is_some() { mode::ONLINE } else { 0 },
        touch_points: 10,
        time_zone: "UTC".into(),
        url: "https://inhousenotes.com/?e2e=1".into(),
        ..Default::default()
    };
    if android {
        assert!(flags.is_none());
        opts.flags |= mode::APP;
    }
    if let Some(flags) = flags {
        // Only accept the supported foreground-independent APK flags.
        let required = mode::APP | mode::HEADLESS | mode::ONLINE;
        assert_eq!(flags & !mode::HIDDEN, required);
        opts.flags = flags;
        if std::env::var_os("IHN_WORKER_INSPECT").is_some() {
            opts.flags |= mode::E2E;
        }
        opts.touch_points = 0;
        opts.viewport.w = 412.;
        opts.viewport.h = 915.;
        opts.url.clear();
    }
    Engine::create(opts, &files, &cache, q).unwrap()
}

// Inspect only live inline PNGs of the documents (the `assets` store, as the
// browser's probe does): Home keeps its page pictures in the same table. Do not
// rely on the in-memory attachment map or on MIME metadata from an untrusted PDF.
fn png_hashes(dir: &Path) -> Vec<String> {
    use ihn_core::v5::sha256::sha256;
    use rusqlite::{Connection, OpenFlags};
    let db = Connection::open_with_flags(
        dir.join("files/ihn/store.db"),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let mut stmt = db.prepare(
        "SELECT data FROM blobs WHERE id = ?1 AND refs > 0 AND length(data) = size AND size <= 1048576 AND substr(data,1,8) = X'89504E470D0A1A0A'",
    ).unwrap();
    let mut hashes = Vec::new();
    for id in crate::fixture::asset_blobs(&db) {
        let mut rows = stmt.query([id]).unwrap();
        while let Some(row) = rows.next().unwrap() {
            let hash = sha256(row.get_ref(0).unwrap().as_blob().unwrap());
            hashes.push(ihn_app::store::sv::hex(&hash));
        }
    }
    hashes.sort();
    hashes
}

// The WorkManager engine and a resumed Activity share one database,
// BroadcastChannels and locks. Queues and request identifiers are per engine.
struct Client {
    e: Engine,
    q: Arc<Queue>,
    pending: Outputs,
    display: Display,
}

impl Client {
    fn new(dir: &Path, entries: Option<&Value>, flags: Option<u32>, android: bool) -> Self {
        let q = Arc::new(Queue::default());
        let e = boot(dir, entries, q.clone(), flags, android);
        Self {
            e,
            q,
            pending: Outputs::new(),
            display: Display::default(),
        }
    }

    fn finish(mut self, worker: bool) {
        if worker {
            self.e.lifecycle(life::PAGEHIDE, 0., 0., 0., "");
            self.e
                .lifecycle(ihn_native::platform::life::FLUSH, 0., 0., 0., "");
        }
        assert!(self.e.flush(Duration::from_secs(10)));
    }
}

pub fn run() {
    let d = Sandbox::new();
    let mut input = std::io::stdin()
        .lock()
        .lines()
        .map(|l| serde_json::from_str::<Value>(&l.unwrap()).unwrap());
    let init = input.next().unwrap();
    if init["upgrade"] == true {
        let hint = init["entries"]["drive-hint-email"].as_str().unwrap();
        assert!(
            hint == "ana@example.test" || (init["identity"] == true && hint == "ben@example.test")
        );
        if let Some(copy) = std::env::var_os("IHN_DEVICE_COPY") {
            crate::fixture::copy_native_store(&d.0, Path::new(&copy));
        } else {
            let fixture = std::env::var_os("IHN_DEVICE_FIXTURE").unwrap();
            crate::fixture::import_fixture(&d.0, Path::new(&fixture));
        }
        if let Some(damage) = init["damage"].as_str() {
            crate::fixture::damage_image(&d, damage);
        }
    }
    let folder = (init["upgrade"] == true).then(|| crate::fixture::sync_folder(&d.0));
    let flags = init["workerFlags"]
        .as_u64()
        .map(|n| u32::try_from(n).unwrap());
    let worker = flags.is_some();
    assert_eq!(worker, init["worker"] == true);
    let android = !worker && init["identity"] == true;
    let mut primary = Some(Client::new(&d.0, Some(&init["entries"]), flags, android));
    let mut foreground: Option<Client> = None;
    let mut original = generate::document(1, 2);
    if init["editRegion"] == true {
        // Put both originals well inside the editor's visible area so a
        // real pen eraser on the web can remove just the first one.
        for item in original.items.values_mut() {
            if let Body::Stroke { xy, .. } = &mut item.body.v {
                for p in xy.chunks_exact_mut(2) {
                    p[0] += 180.;
                    p[1] += 300.;
                }
            }
        }
    }
    // Document titles omit the file extension. Export confirmation strips it.
    original.name.v = generate::TITLE.trim_end_matches(".pdf").to_owned();
    print_json(json!({"folder":folder,"seed":b64_encode(&snapshot::encode(&original).0,false)}));
    for message in input {
        if message["stop"] == true {
            break;
        }
        let editor = message["foreground"] == true;
        let worker = flags.is_some() && !editor;
        let slot = if editor {
            assert!(flags.is_some(), "a second editor requires a worker");
            &mut foreground
        } else {
            &mut primary
        };
        if let Some(client) = slot {
            for r in message["responses"].as_array().unwrap() {
                respond(&client.e, r, &mut client.pending);
            }
        } else {
            assert!(message["responses"].as_array().unwrap().is_empty());
        }
        if message["restart"] == true || message["dispose"] == true {
            slot.take()
                .expect("closing an absent engine")
                .finish(worker);
            if message["dispose"] == true {
                print_json(json!({"disposed":true}));
                continue;
            }
        }
        let owner = message.get("owner");
        if let Some(owner) = owner {
            assert!(!editor && init["identity"] == true && message["restart"] == true);
            assert!(slot.is_none());
            assert_eq!(owner["drive-hint-email"], "ana@example.test");
        }
        let Client {
            e,
            q,
            pending,
            display,
        } = slot.get_or_insert_with(|| {
            Client::new(&d.0, owner, if worker { flags } else { None }, android)
        });
        if let Some(online) = message["online"].as_bool() {
            e.lifecycle(
                if online { life::ONLINE } else { life::OFFLINE },
                0.,
                0.,
                0.,
                "",
            );
        }
        e.pump();
        let mut results = Vec::new();
        for cmd in message["commands"].as_array().unwrap() {
            let name = cmd[0].as_str().unwrap();
            if name == "android.back" {
                results.push(json!(e.back()));
            } else if name == "store.upgraded" {
                assert!(init["identity"] == true && init["upgrade"] == true);
                assert!(e.flush(Duration::from_secs(10)));
                let (record, doc) = generate::read_owned(&d.0, "scene-inline-images", "ana@example.test");
                results.push(json!({
                    "firstAccount":record.account=="ana@example.test",
                    "secondAccount":record.account=="ben@example.test",
                    "pending":record.upload_pending(),
                    "pendingPdf":record.flags.export_pending,
                    "pendingInk":record.flags.relay_pending,
                    "created":record.flags.created,
                    "live":doc.items.values().filter(|i|i.is_live()).count(),
                    "snapshot":generate::fingerprint(&doc),
                }));
            } else if name == "store.png" {
                assert!(e.flush(Duration::from_secs(10)));
                results.push(json!(png_hashes(&d.0)));
            } else if name == "android.surface" {
                results.push(json!({
                    "canvas":e.rect(".page-canvas"),
                    "fade":e.rect("#loading-overlay.fading-out").is_some(),
                    "loading":e.rect("#loading-overlay.visible").is_some(),
                    "modal":e.rect(".modal-overlay.visible").is_some(),
                }));
            } else if name == "android.pen" {
                let stroke = usize::try_from(cmd[1][0].as_u64().unwrap()).unwrap();
                let step = usize::try_from(cmd[1][1].as_u64().unwrap()).unwrap();
                assert!(stroke < 100 && step <= crate::writing::MOVES + 1);
                let flags = e.pointer(&crate::writing::pen(stroke, step));
                results.push(json!({
                    "up":step == crate::writing::MOVES + 1,
                    "consumed":flags & ihn_native::engine::ret::CONSUMED != 0,
                }));
            } else if name == "read.snapshot" {
                let bytes = b64_decode(cmd[1].as_str().unwrap().as_bytes()).unwrap();
                let doc = snapshot::decode(&bytes).unwrap();
                let covers = |vv: &str| {
                    let bytes = b64_decode(vv.as_bytes()).unwrap();
                    let before =
                        ihn_core::stamp::VersionVector::decode(&mut Reader::new(&bytes)).unwrap();
                    doc.vv.covers(&before)
                };
                if let Some(vv) = cmd[2].as_str() {
                    assert!(covers(vv), "uploaded PDF is behind the durable edit");
                }
                // Independent checks also need to diagnose a partial PDF
                // without aborting before observing the other writer.
                let coverage: Vec<_> = cmd[2]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|v| covers(v.as_str().unwrap()))
                    .collect();
                let originals = original
                    .items
                    .iter()
                    .filter(|(k, it)| doc.items.get(*k) == Some(it))
                    .count();
                let mut native = 0;
                let mut browser = 0;
                for item in doc.items.values().filter(|item| item.is_live()) {
                    if let Body::Stroke { xy, .. } = &item.body.v {
                        if xy.as_slice() == [10., 10., 60., 80., 120., 40.] {
                            native += 1;
                        }
                        // The CDP stroke starts at 1/4 of this 794 × 1123 page.
                        if xy.len() >= 16
                            && (xy[0] - 198.5).abs() < 4.
                            && (xy[1] - 280.75).abs() < 4.
                        {
                            browser += 1;
                        }
                    }
                }
                let live = doc.items.values().filter(|item| item.is_live()).count();
                let images = doc
                    .items
                    .values()
                    .filter(|item| item.is_live() && matches!(item.body.v, Body::Image { .. }))
                    .count();
                results.push(json!({"fingerprint":generate::fingerprint(&doc),"items":doc.items.len(),"pages":doc.order().len(),"live":live,"images":images,
                    "strokes":[originals,native,browser],"coverage":coverage}));
            } else {
                let result = e.test(name, &cmd[1].to_string());
                results.push(serde_json::from_str(&result).unwrap_or(Value::Null));
            }
        }
        if worker {
            // The Kotlin worker steps with Core.PUMP and has no window.
            e.pump();
        } else {
            e.frame(monotonic_ms());
        }
        let remote = e.remote();
        display
            .consume(e.stream(), |id| remote.complete(id, 1, vec![]))
            .unwrap();
        let mut outgoing = Vec::new();
        let mut pdfs = Vec::new();
        let mut unsupported = Vec::new();
        let mut background = Vec::new();
        let tasks = std::mem::take(&mut *q.0.lock().unwrap());
        for Ask(id, kind, args) in tasks {
            match kind {
                op::HTTP => outgoing.push(http(id, &args, &d.0, pending)),
                op::SECRET => remote.complete(id, 0, vec![]),
                op::SAVE_PDF | op::SHARE => {
                    let mut r = Reader::new(&args);
                    let bytes = std::fs::read(owned(&d.0, r.str().unwrap())).unwrap();
                    pdfs.push(b64_encode(&bytes, false));
                    remote.complete(id, 0, vec![]);
                }
                op::BACKGROUND_SYNC => {
                    let mut r = Reader::new(&args);
                    let action = r.u8().unwrap();
                    let payload = r.str().unwrap();
                    assert!(action <= 2);
                    background.push(json!({"action":action,"payload":payload}));
                    if id != 0 {
                        remote.complete(id, 0, vec![]);
                    }
                }
                op::CANCEL => {}
                _ => {
                    unsupported.push(kind);
                    remote.complete(id, -1, vec![]);
                }
            }
        }
        print_json(
            json!({"ready":e.is_ready(),"results":results,"http":outgoing,"pdfs":pdfs,
            "unsupported":unsupported,"imageRequests":display.requests,"background":background}),
        );
    }
    if let Some(editor) = foreground {
        editor.finish(false);
    }
    if let Some(app) = primary {
        app.finish(worker);
    }
}
