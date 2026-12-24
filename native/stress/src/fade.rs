//! Use Notes' own styles and native hit testing on two isolated layers.
//! The candidate change lives only in this test, after the actual CSS.
use ihn_app::abi::ptr;
use ihn_ui::dom::Obj;
use ihn_ui::event::POINTER;
use ihn_ui::ui::{Media, Sink, Ui, Viewport};
use ihn_ui::{Action, Fonts, PointerInput, Sample};

const NOTES: &str = include_str!("../../../index.html");
const LAYERS: &str = r#"<html><body>
<canvas id="paper" style="position:fixed;left:0;top:0;width:800px;height:1100px"></canvas>
<div id="loading-overlay" class="visible"></div>
</body></html>"#;
const CANDIDATE: &str = include_str!("../fixtures/loading-fade.css");

struct Trace;
impl Sink for Trace {
    fn event(&mut self, _: &mut Ui, _: u32, _: &[u8]) -> u32 {
        0
    }
}

fn frame(ui: &mut Ui, t: f64) {
    ui.frame(&mut Trace, t);
    ui.settle(&mut Trace);
    ui.paint(&mut Vec::new());
}

fn target(extra: &str, hiding_ms: Option<f64>) -> String {
    let mut css: Vec<_> = ihn_ui::html::sheets(NOTES).into_iter().flatten().collect();
    assert!(css.iter().any(|s| s.contains("#loading-overlay")));
    css.push(extra);
    let mut ui = Ui::new(
        LAYERS,
        &css,
        Fonts::bundled(),
        Viewport {
            w: 800.,
            h: 1100.,
            dpr: 1.,
            safe: [0.; 4],
        },
        Media::default(),
    );
    frame(&mut ui, 1000.);
    frame(&mut ui, 1500.);
    if let Some(ms) = hiding_ms {
        let overlay = ui.doc.by_id("loading-overlay");
        ui.doc.class(overlay, "fading-out", true);
        ui.doc.class(overlay, "visible", false);
        frame(&mut ui, 1510.);
        frame(&mut ui, 1510. + ms);
    }
    ui.trace = Some(vec![]);
    ui.pointer(
        &mut Trace,
        PointerInput {
            action: Action::Down,
            ptype: ptr::PEN,
            id: 7,
            button: 0,
            mods: 0,
            samples: vec![Sample {
                x: 170.,
                y: 340.,
                t: 1510. + hiding_ms.unwrap_or_default(),
                pressure: 0.6,
                tilt_x: 0.,
                tilt_y: 0.,
                buttons: 1,
            }],
        },
    );
    let event = ui
        .trace
        .as_ref()
        .unwrap()
        .iter()
        .find(|e| e.ty == (POINTER | ptr::DOWN))
        .unwrap();
    let Obj::Node(n) = event.target else {
        panic!("no pointer target")
    };
    ui.doc
        .tree
        .element(n)
        .unwrap()
        .id
        .unwrap()
        .as_str()
        .to_owned()
}

fn check(extra: &str) {
    assert_eq!(target(extra, None), "loading-overlay", "still loading");
    let times = [1., 90., 180., 250., 280., 300., 320., 360., 450.];
    let actual = times.map(|t| target(extra, Some(t)));
    println!("fade {times:?} => {actual:?}");
    assert_eq!(
        actual, ["paper"; 9],
        "a hidden overlay ate the first contact"
    );
}

#[test]
#[ignore = "A4 regression: loading fade can block the pen"]
fn current_css() {
    check("");
}

#[test]
fn candidate_css() {
    check(CANDIDATE);
}
