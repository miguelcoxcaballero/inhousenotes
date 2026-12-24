use crate::driver::Driver;
use crate::evidence::{distribution, ms, pss_kib, Meta};
use crate::generate::Fixture;
use serde_json::json;
use std::time::{Duration, Instant};

pub fn cycles(count: usize, meta: Meta) {
    let f = Fixture::new(20, 16_000);
    let mut d = Driver::new(&f);
    let mut open = Vec::new();
    let mut close = Vec::new();
    let mut memory = Vec::new();
    d.open();
    d.verify(&f);
    let first = pss_kib();
    d.close();
    let baseline = pss_kib();
    for _ in 0..count {
        open.push(d.open());
        d.verify(&f);
        close.push(d.close());
        memory.push(pss_kib() as f64);
    }
    let end = pss_kib();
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
    meta.report("stress.hostCycleGrowthPct",json!(growth),
        "Linux host native engine and Rust UI, same process and editor lifecycle, offline. PSS after Back relative to first warmed Home. Android display and platform excluded.",
        json!({"cycles":count,"closedSessions":closed,"pages":f.pages,"strokes":f.strokes,"firstOpenPssKiB":first,
        "baselineHomePssKiB":baseline,"finalHomePssKiB":end,"homePssKiB":distribution(&memory),
        "pssAfterEveryTenCyclesKiB":memory.iter().skip(9).step_by(10).collect::<Vec<_>>(),
        "openMs":distribution(&open),"backMs":distribution(&close)}));
}

/// Supply one real input event per target vsync. After a slow frame, never flood the
/// engine with synthetic catch-up events, or include parked time in execution times.
fn pace(start: Instant) {
    let period = Duration::from_secs_f64(1. / 120.);
    if let Some(wait) = period.checked_sub(start.elapsed()) {
        std::thread::park_timeout(wait);
    }
}

pub fn scroll(meta: Meta) {
    let f = Fixture::new(300, 100_000);
    let mut d = Driver::new(&f);
    let open = d.open();
    d.verify(&f);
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
    let scroll = Instant::now();
    for frame in 0..frames {
        let start = Instant::now();
        d.e.wheel(400., 640., 0., 120., 0);
        let len = d.tick();
        times.push(ms(start.elapsed()));
        bytes.push(len as f64);
        if frame % 6 == 0 || frame == frames - 1 {
            let pages = d.state("editor.pages");
            let rows = pages["rows"].as_array().unwrap();
            assert_eq!(rows.len(), f.pages);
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
    let to = d.state("editor.viewport")["panY"].as_f64().unwrap();
    assert!(
        pan - to > height * 0.98,
        "scroll did not traverse document: {pan} -> {to}, height {height}"
    );
    assert!(
        seen[0] && seen[f.pages - 1],
        "viewport never reached first/last page"
    );
    assert!(bytes.iter().any(|b| *b > 0.), "no display list");
    d.until("last page rendered", |d| {
        d.state("editor.pages")["rows"][f.pages - 1]["drawn"] == true
    });
    memory.push(pss_kib() as f64);
    d.verify(&f);
    let stats = distribution(&times);
    meta.report("stress.hostScrollWorstMs",stats["max"].clone(),
        "Linux host native Rust UI and SQLite, offline. Wheel, pump, frame, display list. Target 120 Hz, no Android GPU or compositor. Sampling and pacing excluded from per-frame times.",
        json!({"pages":f.pages,"strokes":f.strokes,"targetHz":120,"openMs":open,"scrollMs":elapsed,
           "frameMs":stats,"overBudget":times.iter().filter(|v|**v>1000./120.).count(),
           "over50Ms":times.iter().filter(|v|**v>50.).count(),"streamBytes":distribution(&bytes),
           "activePagesSampled":seen.iter().filter(|v|**v).count(),
           "drawnPagesSampled":drawn.iter().filter(|v|**v).count(),
           "panY":[pan,to],"pssKiB":distribution(&memory)}));
}
