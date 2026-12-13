//! cargo run --release --manifest-path rust/Cargo.toml -p ihn-sync --example ink-packets
//! Isolates preparing pressure samples for a local tab and direct peers. No transport, UI or storage.
use ihn_core::{doc::LivePreview, id::ActorId};
use ihn_sync::{mode::Link, Config, Sync, SyncEffect};
use std::hint::black_box;
use std::time::Instant;

fn main() {
    for peers in [0, 1, 3] {
        let inst = 0x1000;
        let mut sync = Sync::new(Config {
            doc_id: "doc".into(), inst, actor: ActorId::tab(inst, 0), profile: Default::default(),
            can_edit: true, visible: true, online: true, stored: Default::default(), seed: inst,
        });
        sync.core.contact = true;
        for i in 0..peers {
            sync.core.presence.remotes.entry(0x2000 + i).or_default().link = Link::Open;
        }
        for n in [1, 8, 3071] {
            let packets = [LivePreview::Points { live: 2, from: 3, xy: vec![0.4; 2 * n], p: Some(vec![0.5; n]) }];
            let iters = if n > 100 { 250 } else { 50_000 };
            let mut times = Vec::new();
            for _ in 0..7 {
                let mut bytes = 0;
                let start = Instant::now();
                for i in 0..iters {
                    let effects = sync.preview_points(i as f64, black_box(&packets)).unwrap();
                    assert_eq!(effects.len() as u64, peers + 1);
                    for effect in effects {
                        let SyncEffect::Send { bytes: data, .. } = effect else { panic!("unexpected effect") };
                        bytes += black_box(data).len();
                    }
                }
                times.push(start.elapsed().as_nanos() / iters as u128);
                assert_eq!(bytes, (peers as usize + 1) * (20 * n + if n < 128 { 11 } else { 12 }) * iters);
            }
            times.sort_unstable();
            println!("{peers} peers + tab, {n} samples: {} ns/packet", times[3]);
        }
    }
}
