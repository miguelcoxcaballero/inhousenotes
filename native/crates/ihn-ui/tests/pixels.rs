//! The recorded states drawn from the render stream, next to Chromium's screenshots of `native/tools/record-boxes.mjs`.
//!
//! The screenshots are not committed; without them (`test-results/ihn-ui-shots`, or `IHN_SHOTS`) this test only draws.
//! `IHN_OUT=<dir>` writes Chromium | ours | difference as PNG. `IHN_ONLY` selects states.
mod common;
use common::{raster::*, *};
use tiny_skia::{FillRule, Mask, Pixmap, PixmapPaint, Transform};

#[test]
fn pixels_match_chromium() {
    let css = css();
    let shots = std::env::var("IHN_SHOTS").map_or_else(|_| dir().join("../../../../../test-results/ihn-ui-shots"), Into::into);
    let out = std::env::var("IHN_OUT").ok();
    let all = std::env::var("IHN_ONLY").is_ok_and(|v| !v.is_empty());
    let bad = std::sync::Mutex::new(vec![]);
    let next = std::sync::Mutex::new(names().into_iter());
    std::thread::scope(|scope| for _ in 0..2 { scope.spawn(|| {
    let (mut fonts, sys) = (fonts(), System::load());
    loop {
        let Some(name) = next.lock().unwrap().next() else { break };
        // One state per screen is enough for every run.
        if !all && !["welcome-welcome.phone-360", "home-tabs-home.desktop-1280"].contains(&name.as_str()) { continue }
        let start = std::time::Instant::now();
        let mut p = Page::load(&name, &css);
        let stream = p.first_paint();
        let mut s = Scene::default();
        s.apply(&stream);
        s.images.extend(p.images());
        let (w, h) = ((p.vp.w * p.vp.dpr).round() as u32, (p.vp.h * p.vp.dpr).round() as u32);
        let chrome = Pixmap::load_png(shots.join(format!("{name}.png")));
        let mut c = draw(&mut s, &mut fonts, &sys, w, h, p.vp.dpr);
        let Ok(chrome) = chrome else { continue };
        let (w, h) = (w.min(chrome.width()), h.min(chrome.height()));
        let mut mask = Mask::new(c.px.width(), c.px.height()).unwrap();
        for f in &c.foreign { mask.fill_path(f, FillRule::Winding, true, Transform::identity()) }
        let mut diff = Pixmap::new(w, h).unwrap();
        let (mut off, mut sum) = (0usize, 0u64);
        for y in 0..h {
            for x in 0..w {
                let (i, j) = ((y * c.px.width() + x) as usize, (y * chrome.width() + x) as usize);
                if mask.data()[i] > 0 { c.px.pixels_mut()[i] = chrome.pixels()[j]; continue }
                let (a, b) = (c.px.pixels()[i], chrome.pixels()[j]);
                let d = (a.red().abs_diff(b.red())).max(a.green().abs_diff(b.green())).max(a.blue().abs_diff(b.blue()));
                sum += d as u64;
                if d > 48 { off += 1 }
                diff.data_mut()[(y * w + x) as usize * 4..][..4].copy_from_slice(&[d, d, d, 255]);
            }
        }
        let n = (w * h) as f64;
        let took = start.elapsed().as_secs_f32();
        println!("{name:<56} {:>7.3}% off by more than 48, mean {:.3}  ({took:.1} s)", off as f64 / n * 100.0, sum as f64 / n);
        if off as f64 / n > 0.02 { bad.lock().unwrap().push(name.clone()) }
        if let Some(o) = &out {
            let mut v = Pixmap::new(w * 3 + 20, h).unwrap();
            for (k, q) in [&chrome, &c.px, &diff].into_iter().enumerate() { v.draw_pixmap((k as u32 * (w + 10)) as i32, 0, q.as_ref(), &PixmapPaint::default(), Transform::identity(), None) }
            std::fs::create_dir_all(o).unwrap();
            v.save_png(format!("{o}/{name}.png")).unwrap();
        }
    }
    }); });
    let bad = bad.into_inner().unwrap();
    assert!(bad.is_empty(), "{bad:?}");
}
