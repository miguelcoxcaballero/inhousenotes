//! What the app asks of its host, against the native one: every UI operation, timers, the store with its locks, two
//! engines of one phone. Web tests: tests/v6/e2e 00-boot, internal-store, internal-peer (docs/native/FLOWS.md).
#![cfg(all(feature = "ui", feature = "testapi"))]

mod driver;

use driver::user::*;
use driver::*;
use ihn_ui::tree::Id;
use serde_json::{json, Value};

/// `app.selftest` uses every operation of the UI once, listeners, observers, animations, timers and each question.
#[test]
fn every_operation_of_the_ui_timers_and_questions_work() {
    let (net, a) = (Net::new(), Dir::new("host"));
    let mut p = Phone::start_with(&net, &a, landscape(), "");
    p.until("it starts", |p| p.e.is_ready());
    assert_eq!(p.cmd("app.selftest", Value::Null), true);
    let root = p.all("#ihn-selftest")[0];
    let t2 = &mut p.e.page().doc;
    let kids: Vec<Id> = t2.tree.children(root).collect();
    let tags: Vec<String> = kids.iter().map(|n| t2.tree.tag(*n).to_string()).collect();
    assert_eq!(tags, ["p", "span", "input", "button", "dialog", "i"]);
    let bold = t2.query_all(kids[0], "b").len();
    let of = |n: usize, name: &str| t2.tree.attr(kids[n], name).map(String::from);
    assert_eq!((of(0, "class").as_deref(), t2.tree.text_content(kids[0]).as_str(), bold), (Some("c d"), "k", 1));
    assert_eq!((t2.tree.text_content(kids[1]).as_str(), of(1, "class").as_deref(), of(1, "data-k").as_deref(), of(1, "data-gone")), ("héllo", Some("b"), Some("v"), None));
    assert_eq!((of(4, "open"), t2.tree.attr(root, "data-bound")), (None, Some("1")));
    assert_eq!(p.value("#ihn-selftest input"), "typed");
    assert!(p.is("#ihn-selftest input:disabled"));
    p.run(400);
    let r = p.cmd("app.selftest_result", Value::Null);
    for (name, want) in json!({ "clicks": 1, "pathOk": true, "timer": true, "interval": 2, "frame": true, "idle": true, "finish": true, "work": true, "resized": true, "mutated": true }).as_object().unwrap() {
        assert_eq!(r[name], *want, "{name}: {r}");
    }
    let s = &r["sync"];
    for (name, want) in json!({ "connected": 1, "bodyWidth": 1280, "innerWidth": 1280, "lsSet": true, "lsGet": "ß1", "session": true, "lsMissing": true, "random": true, "lower": "àb",
        "compare": "-1", "now": true, "time": true, "color": "rgb(255, 0, 0)", "custom": "1", "media": true, "hit": true, "active": true, "capture": false }).as_object().unwrap() {
        assert_eq!(s[name], *want, "{name}: {s}");
    }
    assert!(!p.is("#ihn-selftest"));
    p.no_errors();
}

/// The pen over a control while work waits: the samples cost no timer and the work does not run between them.
#[test]
fn every_sample_of_the_pen_comes_while_work_waits() {
    let (net, a) = (Net::new(), Dir::new("probe"));
    let mut p = Phone::start_with(&net, &a, landscape(), "");
    p.until("it starts", |p| p.e.is_ready());
    p.cmd("app.selftest", Value::Null);
    p.run(100);
    p.cmd("app.pen_probe", Value::Null);
    // The self-test is hidden: here its button gets a place on the screen.
    let root = p.all("#ihn-selftest")[0];
    p.e.page().doc.attr(root, "hidden", None);
    p.e.page().doc.attr(root, "style", Some("position:fixed;inset:20px auto auto 20px;z-index:2147483647"));
    p.run(50);
    let at = p.aim("#ihn-selftest button");
    p.press_at(PEN, at);
    for i in 0..200 {
        p.move_over(PEN, &[at, (at.0 + (i % 5) as f64, at.1)], 1);
    }
    p.lift(PEN, at);
    let seen = p.cmd("app.pen_probe_result", Value::Null);
    p.cmd("app.selftest_result", Value::Null);
    // Down and 200 moves, each at once although work waits that may stay for a minute.
    assert_eq!(seen, 201);
}

/// The scenario `basic` of the store on the real SQLite: what each transaction answers, as in Chromium.
#[test]
fn transactions_locks_and_the_schema_are_those_of_the_web() {
    let (net, a) = (Net::new(), Dir::new("store"));
    let mut p = Phone::start_with(&net, &a, landscape(), "");
    p.until("it starts", |p| p.e.is_ready());
    assert_eq!(p.cmd("store.selftest", json!({ "run": "basic", "db": "ihn6-selftest-basic" })), true);
    p.until("done", |p| p.cmd("store.selftest_done", Value::Null) == true);
    let r = p.cmd("store.selftest_result", Value::Null);
    let status: Vec<i64> = r["steps"].as_array().unwrap().iter().map(|s| s["status"].as_i64().unwrap()).collect();
    assert_eq!(status, [0, -7, 0, 0, 0, 0, 1, 0, 0, 1, 1, 0, 0]);
}

/// Two engines of one phone (the app and its upload in the background): each has an actor of its own, and the number of
/// one that ended is free again.
#[test]
fn each_engine_has_its_own_actor_and_leaves_it_when_it_ends() {
    let (net, a) = (Net::library(), Dir::new("slots"));
    let slot = |p: &mut Phone| {
        p.cmd("store.slot", json!({ "account": ANA }));
        p.until("a slot", |p| !p.cmd("store.health", Value::Null)["slot"].is_null());
        p.cmd("store.health", Value::Null)["slot"].clone()
    };
    let mut one = Phone::tablet(&net, &a);
    assert_eq!(slot(&mut one), 0);
    let mut two = Phone::start_with(&net, &a, landscape(), "");
    two.until("it starts", |p| p.e.is_ready());
    assert_eq!((slot(&mut two), slot(&mut two)), (json!(1), json!(1)));
    drop(one);
    let mut three = Phone::start_with(&net, &a, landscape(), "");
    three.until("it starts", |p| p.e.is_ready());
    assert_eq!(slot(&mut three), 0);
}

/// One effect of the shell with its fields, as the app writes it; what it answers.
struct Fx<'a>(&'a mut Phone, Vec<Value>);
impl Fx<'_> {
    fn call(&mut self, op: u32, fields: Value) -> Value { self.0.cmd("shell.fx", json!({ "op": op, "fields": fields })) }
    fn obj(&mut self, op: u32, fields: Value) -> Value { self.call(op, fields)["obj"].clone() }
    fn answer(&mut self, req: &Value) -> Value {
        let seen = &mut self.1;
        let mut found = Value::Null;
        self.0.until("an answer", |p| {
            seen.extend(p.cmd("shell.fx_results", Value::Null)["results"].as_array().unwrap().iter().cloned());
            found = seen.iter().rev().find(|r| r["req"] == *req).cloned().unwrap_or(Value::Null);
            !found.is_null()
        });
        found
    }
    fn ask(&mut self, op: u32, fields: Value) -> Value {
        let req = self.call(op, fields)["req"].clone();
        self.answer(&req)
    }
    fn send(&mut self, method: &str, path: &str, head: &str, flags: u32, [deadline, idle]: [u32; 2], body: Value) -> Value {
        let mut f = json!([["r"], ["s", method], ["s", format!("https://www.googleapis.com/__fx/{path}")], ["s", head], ["u", flags], ["f", deadline], ["f", idle]]);
        f.as_array_mut().unwrap().extend(body.as_array().unwrap().iter().cloned());
        self.call(0x30, f)["req"].clone()
    }
    fn fetch(&mut self, method: &str, path: &str, head: &str, flags: u32, body: Value) -> Value {
        let req = self.send(method, path, head, flags, [5000, 0], body);
        self.answer(&req)
    }
    fn read(&mut self, obj: &Value, from: i32, to: i32) -> Value { self.ask(0x3b, json!([["r"], ["u", obj], ["f", from], ["f", to]])) }
}
fn text(v: &Value) -> &str { v["text"].as_str().unwrap() }
fn code(v: &Value) -> i64 { v["status"].as_i64().unwrap() }

/// Requests, blobs, SHA-256 and deflate, with the cases of the web test.
#[test]
fn requests_blobs_hashes_and_deflate_answer_like_the_browser() {
    let (net, a) = (Net::new(), Dir::new("fx"));
    let mut p = Phone::start_with(&net, &a, landscape(), "");
    p.until("it starts", |p| p.e.is_ready());
    net.eval(r#"mock.fx = [];
        const rule = (name, more) => mock.inject({ path: '/__fx/' + name, times: Infinity, ...more });
        const seen = r => { mock.fx.push({ method: r.method, headers: r.headers, body: r.body ? Buffer.from(r.body).toString() : '' }); return mock.fx.at(-1).body; };
        const plain = { 'content-type': 'text/plain', etag: '"v7"' };
        rule('echo', { respond: r => ({ status: 200, headers: plain, body: 'echo:' + seen(r) }) });
        rule('split', { respond: () => ({ status: 200, headers: plain, body: 'x'.repeat(8192) + 'á✓fin' }) });
        rule('missing', { respond: () => ({ status: 404, headers: plain, body: 'echo:' }) });
        rule('resume', { respond: r => (seen(r), { status: 308, headers: { range: 'bytes=0-4', 'x-probe': 'yes' }, body: '' }) });
        rule('fail', { abort: true });
        rule('hold', { hold: true });"#);
    let none = json!([["b", 0]]);
    let bytes = |t: &str| json!([["b", 1], ["x", t]]);
    let blob = |o: &Value, from: i32, to: i32| json!([["b", 2], ["u", o], ["f", from], ["f", to]]);
    let last = || net.eval("return mock.fx.at(-1)");
    let with = |list: Value, more: Value| Value::Array([list.as_array().unwrap().clone(), more.as_array().unwrap().clone()].concat());
    let mut f = Fx(&mut p, vec![]);

    let r = f.fetch("POST", "echo", "Content-Type: text/plain\nX-One: 1\n", 4 | 8, bytes("héllo"));
    assert!(code(&r) == 200 && text(&r).contains("etag: \"v7\"\n") && text(&r).ends_with("echo:héllo"), "{r}");
    let l = last();
    let head = |l: &Value, name: &str| l["headers"].as_object().unwrap().iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str().unwrap().to_string());
    assert_eq!((l["method"].as_str(), l["body"].as_str(), head(&l, "x-one").as_deref(), head(&l, "content-type").as_deref()), (Some("POST"), Some("héllo"), Some("1"), Some("text/plain")));
    let r = f.fetch("GET", "split", "", 0, none.clone());
    assert!(code(&r) == 200 && text(&r).ends_with(&("x".repeat(8192) + "á✓fin")));
    assert_eq!(code(&f.fetch("GET", "missing", "", 0, none.clone())), 404);
    // The status alone.
    let r = f.fetch("GET", "echo", "", 16, none.clone());
    assert!(code(&r) == 200 && !text(&r).contains("echo:"), "{r}");
    // No connection, too late, called off.
    assert_eq!(code(&f.fetch("GET", "fail", "", 0, none.clone())), -1);
    let req = f.send("GET", "hold", "", 0, [1000, 0], none.clone());
    assert_eq!(code(&f.answer(&req)), -2);
    let req = f.send("GET", "hold", "", 0, [0, 0], none.clone());
    f.0.run(200);
    f.call(0x31, json!([["u", req]]));
    assert_eq!(code(&f.answer(&req)), -3);
    net.eval("mock.release()");

    let hello = f.obj(0x38, json!([["o"], ["s", "text/plain"], ["x", "hello world"]]));
    let world = f.obj(0x39, json!([["o"], ["u", hello], ["f", 6], ["f", -1], ["s", ""]]));
    let both = f.obj(0x3a, json!([["o"], ["s", "text/x-test"], ["u", 2], ["u", world], ["u", hello]]));
    assert_eq!(text(&f.read(&both, 0, -1)), "worldhello world");
    assert_eq!(text(&f.read(&both, 5, 10)), "hello");
    let r = f.ask(0x3e, json!([["r"], ["u", both]]));
    assert!(r["hex"].as_str().unwrap().starts_with("0000000000003040") && text(&r).contains("text/x-test"), "{r}");
    assert_eq!(code(&f.read(&json!(12345), 0, -1)), -1);

    // A part of an upload that can go on, and a download as a blob.
    let r = f.fetch("PUT", "resume", "Content-Range: bytes 0-4/16\n", 1, blob(&both, 0, 5));
    assert!(code(&r) == 308 && text(&r).contains("range: bytes=0-4\n"), "{r}");
    let l = last();
    assert_eq!((l["method"].as_str(), l["body"].as_str(), head(&l, "content-range").as_deref()), (Some("PUT"), Some("world"), Some("bytes 0-4/16")));
    let req = f.send("POST", "echo", "", 2, [5000, 3000], bytes("pdf bytes"));
    let r = f.answer(&req);
    assert_eq!((code(&r), text(&f.read(&r["obj"], 0, -1))), (200, "echo:pdf bytes"));
    f.call(0x01, json!([["u", r["obj"]]]));
    assert_eq!(code(&f.read(&r["obj"], 0, -1)), -1);

    let r = f.ask(0x78, with(json!([["r"]]), bytes("abc")));
    assert_eq!(r["hex"], "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    let r = f.ask(0x78, with(json!([["r"]]), blob(&hello, 0, 5)));
    assert_eq!(r["hex"], "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824");
    let long = "inhouse notes ".repeat(40);
    let r = f.ask(0x90, with(json!([["r"], ["b", 4]]), bytes(&long)));
    let hex = r["hex"].as_str().unwrap();
    let size = f64::from_le_bytes(std::array::from_fn(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap()));
    assert!(size < 60.0, "{size}");
    let back = f.ask(0x90, with(json!([["r"], ["b", 1]]), blob(&r["obj"], 0, -1)));
    assert_eq!(text(&back), long);
    let r = f.ask(0x90, with(json!([["r"], ["b", 2]]), bytes(&long)));
    assert!(r["hex"].as_str().unwrap().starts_with("78"), "{r}");
    assert_eq!(code(&f.ask(0x90, with(json!([["r"], ["b", 1]]), bytes("not deflate")))), -1);
}

/// What the app asks of the reader of PDFs: pages, sizes, a picture, an attachment, and files that are no PDF.
#[test]
fn the_reader_of_pdfs_answers_like_the_one_of_the_web() {
    let (net, a) = (Net::with("lib.addScene(mock, 'structure-changed')"), Dir::new("reader"));
    net.eval("mock.drive.addFile({ id: 'not-pdf', name: 'x.pdf', owner: lib.ANA, data: Buffer.from('hello') }); mock.drive.addFile({ id: 'an-image', name: 'x.png', mimeType: 'image/png', owner: lib.ANA, data: Buffer.from('89504e470d0a1a0a', 'hex') })");
    let mut p = Phone::tablet(&net, &a);
    let mut probe = |id: &str| {
        p.cmd("doc.open.pdf_probe", json!({ "id": id }));
        p.until("the reader", |p| !p.cmd("doc.open.pdf_probe_result", Value::Null).is_null());
        p.cmd("doc.open.pdf_probe_result", Value::Null)
    };
    let r = probe("scene-structure-changed");
    assert_eq!(r, json!({ "pages": 3, "kind": 1, "attachments": 1, "sizes": [595.28, 419.53, 446.25, 315, 595.28, 841.89], "raster": [true, 297, 420], "attachmentSize": 1696 }));
    let r = probe("not-pdf");
    assert_eq!((&r["stage"], &r["error"]), (&json!(2), &json!(-1)), "{r}");
    let r = probe("an-image");
    assert_eq!((&r["stage"], &r["error"], &r["message"]), (&json!(2), &json!(-2), &json!("This PDF is larger than the 64 MB safety limit.")), "{r}");
}
