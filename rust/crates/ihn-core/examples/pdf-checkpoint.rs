//! cargo run --release --manifest-path rust/Cargo.toml -p ihn-core --example pdf-checkpoint
//! Snapshot encoding after a local checkpoint, and a separate Drive import into an empty replica.
use ihn_core::doc::{Author, Doc, Tx};
use ihn_core::id::{ActorId, IdGen};
use ihn_core::op::{Background, Body, Color, Template, Tool};
use ihn_core::codec::Writer;
use ihn_core::snapshot;
use std::time::Instant;

fn main() {
    for n in [800, 2400, 9600] {
        let mut doc = Doc::default();
        let mut author = Author::new(IdGen::new(ActorId::tab(0x0bad_cafe_0000_0200, 3), 0), 0);
        let mut tx = Tx::new(&doc, &mut author, 1_793_354_400_000);
        let page = tx.page_new(None, Template::Default, (794, 1123), Background::Template);
        for i in 0..n {
            let y = (i % 1100) as f64;
            let tool = if i % 7 == 0 { Tool::Highlighter } else { Tool::Pen };
            let xy = vec![10.0, y, 35.0, y + 3.0, 72.0, y + 1.0];
            tx.add_stroke(page, Body::Stroke { tool, color: Color::Hex(0x024681), width: 2.0, xy, p: None });
        }
        let batch = tx.commit();
        doc.apply(&batch);
        doc.take_dirty();
        let checkpoint = snapshot::encode_chunk(&doc, page);
        let encode = |cached: bool| {
            let start = Instant::now();
            let mut out = Writer::default();
            snapshot::encode_from_checkpoint(&doc, &mut out, cached.then_some((page, checkpoint.as_slice())));
            (start.elapsed().as_micros(), out.buf)
        };
        let mut old = Vec::new();
        let mut new = Vec::new();
        for round in 0..11 {
            let (a, b) = if round % 2 == 0 { (encode(false), encode(true)) } else {
                let b = encode(true);
                (encode(false), b)
            };
            assert!(a.1 == b.1);
            old.push(a.0);
            new.push(b.0);
        }
        old.sort_unstable();
        new.sort_unstable();
        println!("{n} strokes, {} page bytes, median {} -> {} us", checkpoint.len(), old[5], new[5]);
        import(&doc, n);
    }
}

// Compare the former validation pass plus merge against validating in
// load_snapshot. Keep network, PDF.js and the final correctness check out.
fn import(source: &Doc, n: usize) {
    let snap = snapshot::encode(source);
    let measure = |preflight: bool| {
        let mut local = Doc::default();
        let start = Instant::now();
        if preflight {
            assert!(std::hint::black_box(snap.decode()).is_ok());
        }
        let other = snap.decode().unwrap();
        local.merge(&other);
        drop(other);
        let elapsed = start.elapsed().as_micros();
        assert!(snapshot::encode(&local).0 == snap.0);
        elapsed
    };
    let mut before = Vec::new();
    let mut after = Vec::new();
    for round in 0..11 {
        for preflight in [round % 2 == 0, round % 2 != 0] {
            let time = measure(preflight);
            if preflight { before.push(time); } else { after.push(time); }
        }
    }
    before.sort_unstable();
    after.sort_unstable();
    println!("{n} strokes, import + merge median {} -> {} us", before[5], after[5]);
}
