//! Continuous contact with historical samples through the Android pointer ABI.
use crate::driver::Driver;
use crate::editor::pace;
use crate::evidence::{distribution, ms, pss_kib, Meta};
use crate::generate::{self, Fixture, DOC};
use ihn_app::abi::{ptr, Io};
use ihn_app::store::{v5::Page, DocRecord, DB_NAME};
use ihn_core::codec::Writer;
use ihn_native::clock::monotonic_ms;
use ihn_native::store::Shared;
use serde_json::json;
use std::sync::mpsc;
use std::time::{Duration, Instant};

pub(crate) const MOVES: usize = 12;
pub(crate) fn pen(stroke: usize, step: usize) -> Vec<u8> {
    let action = match step {
        0 => ptr::DOWN,
        n if n > MOVES => ptr::UP,
        _ => ptr::MOVE,
    };
    let mut w = Writer::default();
    w.u8(action);
    w.u8(ptr::PEN);
    w.i32(7);
    w.i32(if action == ptr::MOVE { -1 } else { 0 });
    w.u32(0);
    let history = usize::from(action == ptr::MOVE);
    w.u32((history + 1) as u32);
    let now = monotonic_ms();
    for h in (0..=history).rev() {
        let t = step as f32 - h as f32 * 0.5;
        let x = 170. + (stroke % 4) as f32 * 115. + t * 7.;
        let y = 340. + ((stroke / 4) % 25) as f32 * 21. + (t * 0.93).sin() * 7.;
        w.f32(x);
        w.f32(y);
        w.f64(now - h as f64 * 1000. / 240.);
        w.f32(if action == ptr::UP { 0. } else { 0.6 });
        w.f32(0.);
        w.f32(0.);
        w.u32(u32::from(action != ptr::UP));
    }
    w.buf
}

/// A FIFO barrier queued immediately after pen-up on the real writer. Timestamp it
/// before examining the document row. The sequence check prevents acknowledging an
/// empty queue in place of a committed stroke. This never forces or speeds up a commit.
fn observe(s: &Shared, start: Instant, tx: mpsc::Sender<(f64, u32)>) {
    s.call(move |db| {
        let elapsed = ms(start.elapsed());
        let reply = db
            .page(DB_NAME, "docs", &Default::default(), 2, 1e6)
            .unwrap()
            .unwrap();
        let io = Io {
            req: 1,
            status: 0,
            obj: 0,
            data: &reply.data,
        };
        let page = Page::parse(&io).unwrap();
        let (_, v) = page
            .rows
            .iter()
            .find(|r| r.0.as_str() == Some(DOC))
            .unwrap();
        let d = DocRecord::from_value(v);
        let seq = d.seq.iter().map(|(_, n)| *n).sum();
        tx.send((elapsed, seq)).unwrap();
    });
}

pub fn run(n: usize, meta: Meta) {
    let f = Fixture::new(20, 16_000);
    let mut d = Driver::new(&f);
    d.open();
    d.verify(&f);
    d.until("first page drawn", |d| {
        d.state("editor.pages")["rows"][0]["drawn"] == true
    });
    d.e.test("editor.view.edit", "[]");
    d.tick();
    let shared = Shared::open(&f.root.join("files"), &f.root.join("cache")).unwrap();
    let (tx, rx) = mpsc::channel();
    let mut frames = Vec::new();
    let mut calls = Vec::new();
    let mut commits = Vec::new();
    let mut memory = vec![pss_kib() as f64];
    let mut first = Vec::new();
    let mut ink_frames = 0usize;
    let start = Instant::now();
    for i in 0..n {
        let down = Instant::now();
        let mut visible = false;
        for step in 0..=MOVES + 1 {
            let bytes = pen(i, step);
            let ink = d.display.ink;
            let tick = Instant::now();
            d.e.pointer(&bytes);
            calls.push(ms(tick.elapsed()));
            if step > MOVES {
                observe(&shared, tick, tx.clone());
            }
            d.tick();
            frames.push(ms(tick.elapsed()));
            if d.display.ink > ink && step <= MOVES {
                ink_frames += 1;
                if !visible {
                    first.push(ms(down.elapsed()));
                    visible = true;
                }
            }
            pace(tick);
        }
        assert!(
            visible,
            "no live ink before lift {i}: pen={}, viewer={}, input={}",
            d.state("editor.pen"),
            d.state("editor.view"),
            d.state("editor.input")
        );
        if i % 20 == 0 {
            memory.push(pss_kib() as f64);
        }
    }
    let duration = ms(start.elapsed());
    for i in 0..n {
        let (elapsed, seq) = rx.recv_timeout(Duration::from_secs(30)).unwrap();
        assert_eq!(
            seq,
            (f.pages + i + 1) as u32,
            "writer barrier missed edit {i}"
        );
        commits.push(elapsed);
    }
    d.until("durable strokes", |d| {
        d.state("doc.session")["uncommitted"] == 0
    });
    let state = d.state("doc.session");
    assert_eq!(state["live"], n + f.strokes);
    assert_eq!(state["failed"], false);
    assert_eq!(d.state("editor.pen")["strokes"], n);
    memory.push(pss_kib() as f64);
    drop(shared);
    drop(d);
    let stored = generate::read(&f.root);
    assert_eq!(stored.items.len(), n + f.strokes);
    assert_eq!(
        generate::fingerprint(&stored),
        state["snapshot"],
        "changed after restart"
    );
    let stats = distribution(&commits);
    let key = if meta.official() && n >= 100 {
        "native.commitP95"
    } else {
        "stress.hostCommitP95"
    };
    meta.report(key,stats["p95"].clone(),
        "Native Rust host, real editor, offline, continuous stylus. Lift to FIFO barrier after the SQLite commit. Input and display-list CPU costs exclude the Android digitizer, GPU and compositor.",
        json!({"pageCount":f.pages,"initialStrokes":f.strokes,"verifiedNewStrokes":n,"targetHz":120,
            "moveBatchesPerStroke":MOVES,"historicalSamplesPerMove":1,"durationMs":duration,"liveFrames":ink_frames,
            "firstLiveCommandMs":distribution(&first),"liftToWriterMs":stats,"pointerMs":distribution(&calls),
            "inputAndFrameMs":distribution(&frames),"pssKiB":distribution(&memory)}));
}
