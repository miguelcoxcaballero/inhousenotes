//! Accelerated Android MotionEvent replay. Elapsed time is deliberately not a latency metric.
use crate::driver::Driver;
use crate::evidence::Meta;
use crate::generate::{self, Fixture};
use ihn_app::abi::ptr;
use ihn_core::codec::Reader;
use ihn_core::doc::Doc;
use ihn_core::op::Body;
use serde_json::json;
use std::time::Duration;

#[derive(Clone, Copy)]
struct Point {
    x: f64,
    y: f64,
    p: f32,
}

fn size(r: &mut Reader) -> usize {
    u32::from_be_bytes(r.take(4).unwrap().try_into().unwrap()) as usize
}

/// There is one page-to-view affine transform, fixed throughout this test.
/// Calibrate translation and axis scale once. Verify the scale against the
/// viewport zoom as well as coordinates, pressure, order and count after reopening.
fn compare(doc: &Doc, expected: &[Vec<Point>], zoom: f64) -> (usize, f64) {
    assert_eq!(doc.order().len(), 1);
    let ids = doc.page_items(doc.order()[0]);
    let mut basis = None;
    let mut errors = 0;
    let mut max_error = 0f64;
    for (i, id) in ids.iter().enumerate() {
        let Body::Stroke {
            xy,
            p: Some(pressure),
            ..
        } = &doc.live(*id).unwrap().body.v
        else {
            panic!("missing pen data")
        };
        let Some(points) = expected.get(i) else {
            errors += pressure.len();
            continue;
        };
        assert_eq!(xy.len(), pressure.len() * 2);
        errors += points.len().abs_diff(pressure.len());
        let (x0, y0, sx, sy) = *basis.get_or_insert_with(|| {
            assert!(xy.len() > 65);
            let sx = (xy[64] - xy[0]) / (points[32].x - points[0].x);
            let sy = (xy[65] - xy[1]) / (points[32].y - points[0].y);
            assert!(
                (sx * zoom - 1.).abs() < 0.01 && (sy * zoom - 1.).abs() < 0.01,
                "unexpected scale: {sx},{sy} vs zoom {zoom}"
            );
            (xy[0] - sx * points[0].x, xy[1] - sy * points[0].y, sx, sy)
        });
        for (j, p) in points.iter().take(pressure.len()).enumerate() {
            let dx = xy[j * 2] - (x0 + sx * p.x);
            let dy = xy[j * 2 + 1] - (y0 + sy * p.y);
            let delta = dx.abs().max(dy.abs());
            max_error = max_error.max(delta);
            if !dx.is_finite()
                || !dy.is_finite()
                || delta > 1e-4
                || pressure[j].to_bits() != p.p.to_bits()
            {
                errors += 1;
            }
        }
    }
    errors += expected.iter().skip(ids.len()).map(Vec::len).sum::<usize>();
    (errors, max_error)
}

pub fn replay(meta: Meta) {
    let dir = std::env::var_os("IHN_STRESS_ROOT").unwrap();
    let data = std::fs::read(std::path::Path::new(&dir).join("pen.bin")).unwrap();
    let mut input = Reader::new(&data);
    let strokes = size(&mut input);
    assert_eq!(strokes, 1000);
    let f = Fixture::new(1, 0);
    let mut d = Driver::new(&f);
    d.open();
    d.verify(&f);
    d.until("first page", |d| {
        d.state("editor.pages")["rows"][0]["drawn"] == true
    });
    d.e.test("editor.view.edit", "[]");
    d.tick();
    let zoom = d.state("editor.viewport")["zoom"].as_f64().unwrap();
    let mut want = Vec::with_capacity(strokes);
    let mut batches = 0;
    let mut samples = 0;
    let mut inflight = Vec::<Point>::new();
    let mut last_time = 0.;
    let mut max_batch = 0;
    while !input.is_empty() {
        let n = size(&mut input);
        let batch = input.take(n).unwrap();
        let mut r = Reader::new(batch);
        let action = r.u8().unwrap();
        assert_eq!(r.u8(), Some(ptr::PEN));
        assert_eq!(r.i32(), Some(3));
        r.take(8).unwrap();
        let count = r.u32().unwrap();
        max_batch = max_batch.max(count);
        assert!(count > 0);
        if action == ptr::DOWN {
            assert!(inflight.is_empty());
        }
        for _ in 0..count {
            let x = f64::from(r.f32().unwrap());
            let y = f64::from(r.f32().unwrap());
            let time = r.f64().unwrap();
            assert!(time > last_time);
            last_time = time;
            let mut p = r.f32().unwrap();
            if action == ptr::UP {
                // The published pen carries the last contact pressure through a zero-pressure lift.
                assert_eq!(p, 0.);
                p = inflight.last().unwrap().p;
            }
            inflight.push(Point { x, y, p });
            r.take(12).unwrap();
            samples += 1;
        }
        assert!(r.is_empty());
        d.e.pointer(batch);
        batches += 1;
        if action == ptr::UP {
            assert_eq!(inflight.len(), 1000);
            want.push(std::mem::take(&mut inflight));
            d.tick();
        } else if action == ptr::DOWN || batches % 8 == 0 {
            d.tick();
        }
    }
    assert!(inflight.is_empty());
    assert_eq!(want.len(), strokes);
    assert_eq!(samples, 1_000_000);
    assert!(d.e.flush(Duration::from_secs(30)));
    d.tick();
    let state = d.state("doc.session");
    assert_eq!(state["failed"], false);
    assert_eq!(state["uncommitted"], 0);
    drop(d);
    let doc = generate::read(&f.root);
    let (errors, max_delta) = compare(&doc, &want, zoom);
    let key = if meta.official() {
        "native.penSampleErrors"
    } else {
        "stress.penSampleErrors"
    };
    meta.report(key,json!(errors),
        "Robolectric API 36 MotionEvent history → production Pointers → Rust engine pointer ABI → native SQLite reopen. Accelerated, no digitizer or JNI timing. One calibrated page transform, exact ordered pressures including carry on lift.",
        json!({"samples":samples,"strokes":strokes,"storedStrokes":doc.items.len(),
        "batches":batches,"maxSamplesPerBatch":max_batch,"tolerancePagePx":1e-4,
        "maxCoordinateErrorPagePx":max_delta,"viewportZoom":zoom}));
    assert_eq!(errors, 0, "sample mismatch");
}
