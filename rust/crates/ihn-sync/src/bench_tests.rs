//! Costs and delays of sync (docs/native/SYNC-AUDIT.md §6). Requests, delays and visibility come from the simulator's
//! clock and its latency model (see `sim.rs`); encode and merge times are measured.
//! `cargo test --release --manifest-path rust/Cargo.toml -p ihn-sync bench -- --ignored --nocapture --test-threads=1`

use super::sim::*;
use crate::*;
use ihn_core::testutil::Rng;
use std::time::Instant;

fn percentiles(name: &str, unit: &str, mut v: Vec<f64>) {
    v.sort_by(f64::total_cmp);
    let at = |p: f64| v[((v.len() - 1) as f64 * p).round() as usize];
    println!("{name}: n {} P50 {:.1} P95 {:.1} P99 {:.1} max {:.1} {unit}", v.len(), at(0.5), at(0.95), at(0.99), v[v.len() - 1]);
}
fn go(sim: &mut Sim, ms: f64) {
    let end = sim.now + ms;
    while sim.now < end {
        sim.run(10f64.min(end - sim.now));
        serve(sim);
    }
}
fn has(sim: &Sim, d: usize, b: &EncodedBatch) -> bool { b.header().is_some_and(|(a, s, _)| sim.devs[d].replica.doc.vv.contains(a, s)) }
fn in_pdf(sim: &Sim, doc: &str) -> bool {
    let vv = &sim.devs[0].replica.doc.vv;
    pdf_parts(&sim.drive.files[doc].bytes).and_then(|p| p.1.version_vector()).is_some_and(|h| h.covers(vv))
}
fn requests(sim: &Sim, from: f64) -> String {
    let mut n = std::collections::BTreeMap::new();
    for l in sim.drive.log.iter().filter(|l| l.at >= from) {
        *n.entry(l.kind).or_insert(0) += 1;
    }
    format!("{} {n:?}", n.values().sum::<i32>())
}
fn world(seed: u64, devices: usize, p2p: bool) -> (Sim, String) {
    let mut sim = Sim::new(seed);
    if !p2p {
        sim.block_all_p2p();
    }
    let doc = sim.drive.create_doc("ann@x", "Notes");
    sim.drive.share(&doc, "bob@x", true);
    for i in 0..devices {
        let d = sim.add_dev(if i == 0 { "ann@x" } else { "bob@x" }, 0x1000 * (i as u64 + 1), 0.0, crate::parts);
        sim.open(d, &doc);
    }
    go(&mut sim, 30_000.0);
    (sim, doc)
}

#[test]
#[ignore]
fn bench_visibility_on_another_device() {
    for (name, p2p) in [("Drive relay", false), ("peer link", true)] {
        let (mut waits, mut pdf, mut rng) = (Vec::new(), Vec::new(), Rng::new(5));
        for seed in 0..10 {
            let (mut sim, doc) = world(seed, 2, p2p);
            for _ in 0..20 {
                let b = sim.edit(0);
                let t = sim.now;
                let (mut seen, mut stored) = (None, None);
                while seen.is_none() || stored.is_none() {
                    go(&mut sim, 10.0);
                    if seen.is_none() && has(&sim, 1, &b) {
                        seen = Some(sim.now - t);
                    }
                    if stored.is_none() && in_pdf(&sim, &doc) {
                        stored = Some(sim.now - t);
                    }
                    assert!(sim.now - t < 300_000.0);
                }
                waits.extend(seen);
                pdf.extend(stored);
                go(&mut sim, rng.range(3_000.0, 12_000.0));
            }
        }
        percentiles(&format!("{name}: a stroke is on the other device after"), "ms", waits);
        percentiles(&format!("{name}: it is in Drive's PDF after"), "ms", pdf);
    }
}

#[test]
#[ignore]
fn bench_requests() {
    let (mut sim, _) = world(1, 1, false);
    let t = sim.now - T0;
    go(&mut sim, 3_600_000.0);
    println!("idle hour, one visible device: {}", requests(&sim, t));
    sim.io(0, SyncIo::Lifecycle(Lifecycle::Hidden));
    let t = sim.now - T0;
    go(&mut sim, 3_600_000.0);
    println!("idle hour, one hidden device: {}", requests(&sim, t));
    for p2p in [false, true] {
        let (mut sim, _) = world(2, 2, p2p);
        let t = sim.now - T0;
        go(&mut sim, 3_600_000.0);
        println!("idle hour, two visible devices (peer link {p2p}): {}", requests(&sim, t));
        let t = sim.now - T0;
        for _ in 0..20 {
            sim.edit(0);
            go(&mut sim, 500.0);
        }
        go(&mut sim, 60_000.0);
        println!("20 edits in 10 s and the minute after, two devices (peer link {p2p}): {}", requests(&sim, t));
    }
    let (mut sim, _) = world(3, 1, false);
    let t = sim.now - T0;
    for _ in 0..20 {
        sim.edit(0);
        go(&mut sim, 500.0);
    }
    go(&mut sim, 60_000.0);
    println!("20 edits in 10 s and the minute after, one device: {}", requests(&sim, t));
}

#[test]
#[ignore]
fn bench_merge() {
    use ihn_core::op::{Background, Body, Color, Op, Template, Tool};
    for (strokes, pages) in [(10_000usize, 30usize), (100_000, 300)] {
        let rounds = if strokes > 50_000 { 25 } else { 100 };
        let mut a = SimReplica::new("doc", ActorId::tab(0x1000, 0));
        let (mut rng, mut bytes, mut local, mut log) = (Rng::new(1), 0, Vec::new(), Vec::new());
        for i in 0..pages {
            let mut tx = ihn_core::doc::Tx::new(&a.doc, &mut a.author, T0 as u64);
            tx.page_new(None, Template::Default, (794, 1123), Background::Template);
            let _ = i;
            let b = tx.commit();
            a.doc.apply(&b);
        }
        let order = a.doc.order().to_vec();
        for i in 0..strokes {
            let (mut x, mut y) = (rng.range(50.0, 700.0), rng.range(50.0, 1000.0));
            let xy = (0..40).flat_map(|_| { (x, y) = (x + rng.range(-3.0, 5.0), y + rng.range(-3.0, 3.0)); [x, y] }).map(|v| (v * 100.0).round() / 100.0).collect();
            let body = Body::Stroke { tool: Tool::Pen, color: Color::Hex(1), width: 2.0, xy, p: None };
            let t = Instant::now();
            let mut tx = ihn_core::doc::Tx::new(&a.doc, &mut a.author, T0 as u64 + i as u64);
            tx.add_stroke(order[i % pages], body);
            let b = tx.commit();
            let e = ihn_core::snapshot::encode_batch(&b);
            a.doc.apply_owned(b);
            if i + 1000 >= strokes {
                local.push(t.elapsed().as_secs_f64() * 1e6);
                log.push(e.clone());
            }
            bytes += e.0.len();
        }
        percentiles(&format!("{strokes} strokes, commit one more here (without IndexedDB)"), "µs", local);
        let mut encode = Vec::new();
        for _ in 0..rounds {
            let t = Instant::now();
            std::hint::black_box(ihn_core::snapshot::encode(&a.doc));
            encode.push(t.elapsed().as_secs_f64() * 1000.0);
        }
        let snap = ihn_core::snapshot::encode(&a.doc);
        println!("{strokes} strokes of 40 points: {:.1} bytes each as a batch, {:.1} in the snapshot ({:.1} MiB)", bytes as f64 / strokes as f64, snap.0.len() as f64 / strokes as f64, snap.0.len() as f64 / 1048576.0);
        percentiles(&format!("{strokes} strokes, encode the snapshot"), "ms", encode);
        let (mut whole, mut same, mut tail) = (Vec::new(), Vec::new(), Vec::new());
        for _ in 0..rounds {
            let mut b = SimReplica::new("doc", ActorId::tab(0x2000, 0));
            let t = Instant::now();
            b.doc.merge(&snap.decode().unwrap());
            whole.push(t.elapsed().as_secs_f64() * 1000.0);
            let t = Instant::now();
            b.doc.merge(&snap.decode().unwrap());
            same.push(t.elapsed().as_secs_f64() * 1000.0);
            assert_eq!(b.doc.items.len(), a.doc.items.len());
        }
        let mut b = SimReplica::new("doc", ActorId::tab(0x3000, 0));
        b.doc.merge(&snap.decode().unwrap());
        for (n, e) in log.iter().enumerate() {
            let mut one = e.decode().unwrap();
            (one.actor, one.seq) = (ActorId::tab(0x4000, 0), n as u32 + 1);
            for op in &mut one.ops {
                if let Op::ItemPut { item, .. } = op {
                    item.0 ^= 0x4000 << 64;
                }
            }
            let one = ihn_core::snapshot::encode_batch(&one);
            let t = Instant::now();
            b.doc.apply_owned(one.decode().unwrap());
            tail.push(t.elapsed().as_secs_f64() * 1e6);
        }
        percentiles(&format!("{strokes} strokes, merge into an empty document"), "ms", whole);
        percentiles(&format!("{strokes} strokes, merge again (nothing new)"), "ms", same);
        percentiles(&format!("{strokes} strokes, one more remote stroke"), "µs", tail);
    }
}
