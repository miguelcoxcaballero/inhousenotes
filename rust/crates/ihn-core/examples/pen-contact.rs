//! cargo run --release --manifest-path rust/Cargo.toml -p ihn-core --example pen-contact
//! Pass a file path after -- to save the complete drawing command stream for comparisons.
//! PEN_NO_PREDICTION=1 exercises the current web and Android input path.
//! Measures geometry and command encoding only. No browser, rasterization, I/O or sync in the timed runs.

use ihn_core::op::{Color, Tool};
use ihn_core::render::cmd::{Cmds, Surf};
use ihn_core::render::live::{commit, update_tile, Live, PageTarget};
use ihn_core::render::{PathCache, StrokeRef};
use std::io::{BufWriter, Write};
use std::time::Instant;

fn main() -> std::io::Result<()> {
    let mut dump = std::env::args_os().nth(1).map(std::fs::File::create).transpose()?.map(BufWriter::new);
    let predict = std::env::var_os("PEN_NO_PREDICTION").is_none();
    for n in [64, 512, 2048, 8192] {
        let mut cmds = Cmds::new();
        let (mut pts, mut pressure) = (Vec::new(), Vec::new());
        let mut live = Live::default();
        let target = PageTarget { surf: Surf(1), sx: 2.0, sy: 2.0 };
        let mut origin = None;
        let mut stroke = StrokeRef::new(Tool::Pen, &Color::Hex(0x235678), 2.6, &[]);
        for i in 0..n {
            let t = i as f64;
            pts.extend([140.0 + (t / 19.0).cos() * 130.0, 200.0 + (t / 8.0).sin() * 20.0]);
            pressure.push((0.5 + (t / 40.0).sin() * 0.32) as f32);
        }
        let start = Instant::now();
        for i in (0..n).step_by(2) {
            stroke.xy = &pts[..(i + 1) * 2];
            stroke.p = Some(&pressure[..i + 1]);
            let ahead = if predict { &pts[2 * i + 2..2 * i + 4] } else { &[] };
            origin = update_tile(&mut cmds, &mut live, target, Surf(2), origin, &stroke, ahead);
            assert!(origin.is_some());
            std::hint::black_box(&cmds.w.buf);
            if let Some(w) = &mut dump { w.write_all(&cmds.w.buf)?; }
            cmds.w.buf.clear();
        }
        stroke.xy = &pts;
        stroke.p = Some(&pressure);
        commit(&mut cmds, &mut PathCache::default(), &mut live, target, &stroke);
        if let Some(w) = &mut dump {
            w.write_all(&cmds.w.buf)?;
            w.flush()?;
        } else {
            println!("{n} samples in {} us", start.elapsed().as_micros());
        }
    }
    Ok(())
}
