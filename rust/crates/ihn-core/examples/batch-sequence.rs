//! cargo run --release --manifest-path rust/Cargo.toml -p ihn-core --example batch-sequence
//! Version-vector bookkeeping for a long offline journal. Warm storage for each actor before timing the steady state.
use ihn_core::{id::ActorId, stamp::VersionVector};
use std::hint::black_box;
use std::time::Instant;

fn main() {
    for order in [[1, 2, 3, 4], [3, 4, 1, 2], [1, 1, 2, 2]] {
        let step = *order.iter().max().unwrap();
        let mut times = Vec::new();
        for _ in 0..11 {
            let mut vv = VersionVector::default();
            let actors = [ActorId(1), ActorId(2), ActorId(3), ActorId(4)];
            for actor in actors { vv.add(actor, 1); }
            let start = Instant::now();
            let mut inserted = 0;
            for i in 0..12_500 {
                for seq in order {
                    for actor in actors {
                        inserted += black_box(vv.add(actor, 1 + i * step + seq)) as u32;
                    }
                }
            }
            times.push(start.elapsed().as_micros());
            assert_eq!(inserted, 50_000 * step);
            for actor in actors { assert_eq!(vv.get(actor), 1 + 12_500 * step); }
            assert_eq!(vv.extras().count(), 0);
        }
        times.sort_unstable();
        println!("{order:?} median {} us for 200,000 inputs", times[5]);
    }
}
