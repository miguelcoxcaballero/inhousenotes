//! A large document for the stress tests (tests/scorers/stress.mjs): `stress OUT.pdf [pages=300] [strokes=100000]`.
//! The PDF is what the app itself saves: blank pages plus the snapshot in Keywords; the app draws the ink from it.
use ihn_core::doc::{Author, Doc, Tx};
use ihn_core::id::{ActorId, IdGen};
use ihn_core::op::{Background, Body, Color, Template, Tool};
use ihn_pdf::{Builder, Info, Keywords};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let num = |i: usize, d: usize| args.get(i).and_then(|a| a.parse().ok()).unwrap_or(d);
    let (pages, strokes) = (num(2, 300), num(3, 100_000));
    let (w, h) = (794u32, 1123u32);
    let mut doc = Doc::default();
    let mut author = Author::new(IdGen::new(ActorId(7), 0), 0);
    let mut last = None;
    for p in 0..pages {
        let mut tx = Tx::new(&doc, &mut author, 1_766_000_000_000 + p as u64);
        let page = tx.page_new(last, Template::Default, (w, h), Background::Template);
        last = Some(page);
        // Handwriting-like: rows of short words, 24 points each, slightly different on every page.
        let n = strokes * (p + 1) / pages - strokes * p / pages;
        for s in 0..n {
            let (x, y) = (50.0 + (s % 18) as f64 * 38.0, 60.0 + (s / 18) as f64 * 1000.0 / (n as f64 / 18.0).max(1.0));
            let f = 0.35 + ((s * 7 + p * 13) % 11) as f64 * 0.05;
            let xy = (0..24).flat_map(|k| [x + k as f64 * 1.3, y + (k as f64 * f).sin() * 6.5]).collect();
            let color = Color::parse(["#1a1a1a", "#123456", "#b71c1c"][s % 3]);
            tx.add_stroke(page, Body::Stroke { tool: Tool::Pen, color, width: 1.5, xy, p: None });
        }
        let batch = tx.commit();
        doc.apply(&batch);
    }
    let snapshot = ihn_core::snapshot::encode(&doc);
    let mut out = Vec::new();
    let mut b = Builder::new(&mut out, pages);
    (0..pages).for_each(|i| b.draw(i, w as f64 * 0.75, h as f64 * 0.75, true, None));
    b.finish(&Info { title: "Stress", subject: "", creator: "", producer: "Inhouse Notes", time: 0.0, keywords: Keywords::Packed { prefix: "STROKES_Z:!;IHN6:", data: &snapshot.0 } });
    std::fs::write(&args[1], &out).unwrap();
    println!("{pages} pages, {} strokes, snapshot {} bytes, PDF {} bytes", doc.items.len(), snapshot.0.len(), out.len());
}
