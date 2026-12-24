//! Record the actual UI stream for the Kotlin Presenter's host test.
use crate::driver::Driver;
use crate::evidence::Meta;
use crate::generate::Fixture;
use ihn_app::abi::ptr;
use ihn_core::codec::Writer;
use ihn_native::clock::monotonic_ms;
use std::io::{BufWriter, Write};
use std::path::PathBuf;

fn file(name: &str) -> PathBuf {
    PathBuf::from(std::env::var_os("IHN_STRESS_ROOT").unwrap()).join(name)
}

pub struct Recording(BufWriter<std::fs::File>);
impl Recording {
    pub fn write(&mut self, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        let n = i32::try_from(data.len()).unwrap();
        self.0.write_all(&n.to_be_bytes()).unwrap();
        self.0.write_all(data).unwrap();
    }
    fn marker(&mut self, code: i32) {
        assert!(code < 0);
        self.0.write_all(&code.to_be_bytes()).unwrap();
    }
}

/// Each stroke has the exact same geometry at the last move and the lift.
/// The final release at identical coordinates is deliberately not another sample.
fn batch(series: usize, case: usize, step: usize, count: usize) -> Vec<u8> {
    let action = if step == 0 {
        ptr::DOWN
    } else if step == count {
        ptr::UP
    } else {
        ptr::MOVE
    };
    let n = step.min(count - 1);
    let u = n as f32;
    let x = 185. + (case % 2) as f32 * 220. + u * spacing(series, case);
    let y = 330.
        + (case / 2) as f32 * 95.
        + match (series, case % 4) {
            (0, 0) => 0.,
            (0, 1) => u * 0.8,
            (0, 3) => 22. * (u * 0.85).cos(),
            (2, _) => 18. * (u * 0.14).sin(),
            _ => 18. * (u * 0.4).sin(),
        };
    let p = if action == ptr::UP {
        0.
    } else if series == 0 && case % 2 == 1 {
        0.2 + (n % 10) as f32 * 0.08
    } else {
        0.65
    };
    let mut w = Writer::default();
    w.u8(action);
    w.u8(ptr::PEN);
    w.i32(11);
    w.i32(if action == ptr::MOVE { -1 } else { 0 });
    w.u32(0);
    w.u32(1);
    w.f32(x);
    w.f32(y);
    w.f64(monotonic_ms());
    w.f32(p);
    w.f32(0.);
    w.f32(0.);
    w.u32(u32::from(action != ptr::UP));
    w.buf
}

// Isolate tile movement from the geometry of the stroke. Only spacing
// varies in the second series. Only sample count varies in the third.
const SERIES: [[usize; 12]; 3] = [
    [1, 2, 12, 25, 29, 30, 31, 32, 33, 34, 35, 36],
    [35; 12],
    [46, 47, 48, 49, 50, 51, 60, 64, 80, 95, 96, 98],
];
fn spacing(series: usize, i: usize) -> f32 {
    match series {
        0 => 4.,
        1 => [0.75, 1., 1.5, 2., 2.25, 2.5, 2.75, 3., 3.25, 3.5, 4., 4.375][i],
        2 => 1.,
        _ => unreachable!(),
    }
}
pub fn trace() {
    for (series, contacts) in SERIES.iter().enumerate() {
        record(series, contacts)
    }
}
fn record(series: usize, contacts: &[usize]) {
    let path = file(&format!("ink-{series}.bin"));
    let out = std::fs::File::create_new(path).unwrap();
    let fixture = Fixture::new(1, 0);
    let mut d = Driver::record(&fixture, Some(Recording(BufWriter::new(out))));
    d.open();
    d.until("first page", |d| {
        d.state("editor.pages")["rows"][0]["drawn"] == true
    });
    d.e.test("editor.view.edit", "[]");
    d.tick();
    for (i, &n) in contacts.iter().enumerate() {
        d.recording.as_mut().unwrap().marker(-1);
        let before = d.display.ink;
        for j in 0..n {
            d.e.pointer(&batch(series, i, j, n));
            d.tick();
        }
        assert!(d.display.ink > before);
        assert_eq!(d.state("editor.pen")["points"], n);
        d.recording.as_mut().unwrap().marker(-2);
        d.e.pointer(&batch(series, i, n, n));
        d.tick();
        assert_eq!(d.state("editor.pen")["strokes"], i + 1);
        d.recording.as_mut().unwrap().marker(-3);
    }
    let mut rec = d.recording.take().unwrap();
    rec.marker(-4);
    rec.0.flush().unwrap();
}

pub fn report(meta: Meta) {
    let mut result: serde_json::Value =
        serde_json::from_slice(&std::fs::read(file("raster.json")).unwrap()).unwrap();
    assert_eq!(
        result["contacts"],
        SERIES.iter().map(|s| s.len()).sum::<usize>()
    );
    let cases = result["cases"].as_array_mut().unwrap();
    assert_eq!(cases.len(), SERIES.len() * 12);
    for (index, row) in cases.iter_mut().enumerate() {
        let series = row["series"].as_u64().unwrap() as usize;
        let case = row["case"].as_u64().unwrap() as usize;
        assert_eq!((series, case), (index / 12, index % 12));
        row["points"] = SERIES[series][case].into();
        row["spacingPx"] = spacing(series, case).into();
    }
    let largest = result["largestChannelDelta"].as_u64().unwrap();
    assert!(largest <= 255);
    let key = if meta.official() {
        "native.liveFinalDelta"
    } else {
        "stress.liveFinalDelta"
    };
    meta.report(key,result["largestChannelDelta"].clone(),
        "Robolectric API 36 native graphics, production Kotlin Presenter/CanvasEngine software draw, real Rust display lists. Max absolute RGBA channel difference across the ink area just before and after identical-position pen lift. Physical display/front buffer unmeasured.",result);
}
