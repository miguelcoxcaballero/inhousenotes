use crate::driver::Driver;
use crate::evidence::{distribution, ms, pss_kib, Meta};
use crate::generate::Fixture;
use serde_json::json;
use std::time::{Duration, Instant};

/// Keep dispatching the real engine's messages after Back. In particular
/// the native host purges free allocator pages on a delayed callback. Never
/// call the allocator from the stress harness to change the measured result.
fn settle(d: &mut Driver) {
    let end = Instant::now() + Duration::from_secs(2);
    while Instant::now() < end {
        let start = Instant::now();
        d.tick();
        pace(start);
    }
    assert_eq!(d.state("shell")["view"], "home");
}

pub fn cycles(count: usize, settled: bool, meta: Meta) {
    let f = Fixture::new(20, 16_000);
    let mut d = Driver::new(&f);
    let mut open = Vec::new();
    let mut close = Vec::new();
    let mut memory = Vec::new();
    d.open();
    d.verify(&f);
    let first = pss_kib();
    d.close();
    let at_first_back = pss_kib();
    if settled {
        settle(&mut d);
    }
    let baseline = pss_kib();
    let alloc0 = crate::evidence::allocator();
    if settled {
        crate::evidence::profile("first");
    }
    for _ in 0..count {
        open.push(d.open());
        d.verify(&f);
        close.push(d.close());
        memory.push(pss_kib() as f64);
    }
    let at_last_back = pss_kib();
    if settled {
        settle(&mut d);
    }
    let end = pss_kib();
    let alloc1 = crate::evidence::allocator();
    if settled {
        crate::evidence::profile("last");
    }
    let shell = d.state("shell");
    let closed = shell["signals"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s[0] == ihn_app::doc::session::sig::CLOSED && s[1] == crate::generate::DOC)
        .count();
    assert_eq!(
        closed, count,
        "the previous session must be released on reopen"
    );
    let growth = (end as f64 / baseline as f64 - 1.) * 100.;
    let key = if settled {
        "stress.hostCycleSettledGrowthPct"
    } else if meta.official() && count == 100 {
        "native.leakPct"
    } else {
        "stress.hostCycleGrowthPct"
    };
    meta.report(key,json!(growth),
        "Linux host native engine and Rust UI, same process and editor lifecycle, offline. PSS after Back relative to first warmed Home. Android display and platform excluded.",
        json!({"cycles":count,"closedSessions":closed,"pages":f.pages,"strokes":f.strokes,"firstOpenPssKiB":first,"initialAllocator":alloc0,"finalAllocator":alloc1,
        "settleSeconds":if settled {2} else {0}, "firstBackPssKiB":at_first_back,"lastBackPssKiB":at_last_back,
        "baselineHomePssKiB":baseline,"finalHomePssKiB":end,"homePssKiB":distribution(&memory),
        "pssAfterEveryTenCyclesKiB":memory.iter().skip(9).step_by(10).collect::<Vec<_>>(),
        "openMs":distribution(&open),"backMs":distribution(&close)}));
}

/// Supply one real input event per target vsync. After a slow frame, never flood the
/// engine with synthetic catch-up events, or include parked time in execution times.
pub fn pace(start: Instant) {
    let period = Duration::from_secs_f64(1. / 120.);
    if let Some(wait) = period.checked_sub(start.elapsed()) {
        std::thread::park_timeout(wait);
    }
}

pub fn scroll(pages: usize, meta: Meta) {
    let f = Fixture::new(pages, pages * 100_000 / 300);
    let mut d = Driver::new(&f);
    let open = d.open();
    d.verify(&f);
    d.until("first page rendered", |d| {
        d.state("editor.pages")["rows"][0]["drawn"] == true
    });
    let metrics: serde_json::Value =
        serde_json::from_str(&d.e.test("editor.layout.metrics", "[]")).unwrap();
    let viewport = d.state("editor.viewport");
    let pan = viewport["panY"].as_f64().unwrap();
    let height = metrics["contentHeight"].as_f64().unwrap() * viewport["zoom"].as_f64().unwrap();
    // Stop with the final page in view, before an overscroll might add a page.
    let frames = ((height + pan - 1280.) / 100.).ceil() as usize;
    assert!(frames > f.pages);
    let mut times = Vec::with_capacity(frames);
    let mut bytes = Vec::with_capacity(frames);
    let mut memory = vec![pss_kib() as f64];
    let mut seen = vec![false; f.pages];
    let mut drawn = vec![false; f.pages];
    let (mut center_samples, mut missing) = (0, 0);
    let req_before = d.display.requests;
    let scroll = Instant::now();
    for frame in 0..frames {
        let start = Instant::now();
        d.e.wheel(400., 640., 0., 120., 0);
        let len = d.tick();
        times.push(ms(start.elapsed()));
        bytes.push(len as f64);
        if frame % 6 == 0 || frame == frames - 1 {
            let current = d.state("editor.viewport");
            let pos =
                (640. - current["panY"].as_f64().unwrap()) / current["zoom"].as_f64().unwrap();
            let tops = metrics["tops"].as_array().unwrap();
            let center = tops
                .partition_point(|v| v.as_f64().unwrap() <= pos)
                .saturating_sub(1);
            let pages = d.state("editor.pages");
            let rows = pages["rows"].as_array().unwrap();
            assert_eq!(rows.len(), f.pages);
            if pos - tops[center].as_f64().unwrap() < rows[center]["h"].as_f64().unwrap() {
                center_samples += 1;
                missing +=
                    usize::from(rows[center]["drawn"] != true && rows[center]["preview"] != true);
            }
            for (i, p) in rows.iter().enumerate() {
                seen[i] |= p["active"] == true;
                drawn[i] |= p["drawn"] == true;
            }
        }
        if frame % 120 == 0 {
            memory.push(pss_kib() as f64);
        }
        pace(start);
    }
    let elapsed = ms(scroll.elapsed());
    let req_during = d.display.requests - req_before;
    let to = d.state("editor.viewport")["panY"].as_f64().unwrap();
    assert!(
        pan - to > height - 1600.,
        "scroll did not traverse document: {pan} -> {to}, height {height}"
    );
    // Full canvases are deliberately deferred while the viewport is moving. Verify
    // both endpoints when settled, and report how many were active during motion.
    let idle_start = Instant::now();
    assert!(bytes.iter().any(|b| *b > 0.), "no display list");
    d.until("last page rendered", |d| {
        d.state("editor.pages")["rows"][f.pages - 1]["drawn"] == true
    });
    let settle_ms = ms(idle_start.elapsed());
    memory.push(pss_kib() as f64);
    d.verify(&f);
    let stats = distribution(&times);
    let key = if meta.official() && f.pages == 300 && f.strokes == 100_000 {
        "native.stressWorst"
    } else {
        "stress.hostScrollWorstMs"
    };
    meta.report(key,stats["max"].clone(),
        "Linux host native Rust UI and SQLite, offline. Wheel, pump, frame, display list. Target 120 Hz, no Android GPU or compositor. Includes stream parsing. Sampling and pacing excluded. Cold scroll, canvas encoding unavailable. Check content coverage separately.",
        json!({"pages":f.pages,"strokes":f.strokes,"targetHz":120,"openMs":open,"scrollMs":elapsed,
           "frameMs":stats,"overBudget":times.iter().filter(|v|**v>1000./120.).count(),
           "over50Ms":times.iter().filter(|v|**v>50.).count(),"streamBytes":distribution(&bytes),
           "activePagesSampled":seen.iter().filter(|v|**v).count(),
           "drawnPagesSampled":drawn.iter().filter(|v|**v).count(),
           "panY":[pan,to],"lastDrawnAfterStopMs":settle_ms,"centerSamples":center_samples,"withoutDrawingOrPreview":missing,
           "canvasRequestsInMotion":req_during,"unavailableCanvasRequests":d.display.requests,"pssKiB":distribution(&memory)}));
}
