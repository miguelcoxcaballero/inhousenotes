//! The notebook companion in the real app: the user connects a model, writes, pauses, and reads the answer
//! (tests/driver/). Web tests: tests/v6/e2e 20-companion (docs/native/FLOWS.md).
#![cfg(all(feature = "ui", feature = "testapi"))]

mod driver;

use driver::user::*;
use driver::*;
use ihn_native::engine::Options;
use serde_json::{json, Value};

type P = (f64, f64);

fn phone(net: &Net, dir: &Dir) -> Phone {
    let p = Phone::scene(net, dir, "template");
    net.eval("mock.ai.calls.length = 0");
    p
}
/// The user connects a model by hand.
fn connect(p: &mut Phone, claude: bool) {
    p.click("#btn-agent");
    p.has("#modal-agent.visible");
    p.run(400);
    if claude {
        p.click("#agent-provider-claude");
    }
    p.fill("#agent-key", if claude { "sk-ant-good" } else { "sk-or-v1-good" });
    p.click("#btn-agent-connect");
    p.until("the models", |p| p.count(".agent-model") > 0);
    p.click(".agent-model:first-child");
    p.has("#modal-agent:not(.visible)");
    p.run(400);
}
fn item(p: &mut Phone, sel: &str) {
    p.click("#btn-agent");
    p.sees("#agent-menu");
    p.run(300);
    p.click(sel);
    p.run(300);
}
/// "2 + 2 =" by hand at a point of the page.
fn sum(p: &mut Phone, x: f64, y: f64) {
    let two = |dx: f64| [(0., 8.), (6., 0.), (13., 2.), (14., 9.), (7., 18.), (0., 26.), (8., 26.), (16., 25.)].map(|(a, b)| (x + dx + a, y + b)).to_vec();
    let lines: [Vec<P>; 6] = [
        two(0.0),
        vec![(x + 26., y + 14.), (x + 32., y + 14.), (x + 40., y + 14.)],
        vec![(x + 33., y + 6.), (x + 33., y + 14.), (x + 33., y + 22.)],
        two(50.0),
        vec![(x + 76., y + 11.), (x + 84., y + 11.), (x + 92., y + 10.)],
        vec![(x + 76., y + 18.), (x + 84., y + 18.), (x + 92., y + 17.)],
    ];
    for l in lines {
        p.pen(0, &l);
    }
}
fn agent(p: &mut Phone) -> Value { p.state("agent") }
fn n(v: &Value) -> i64 { v.as_i64().unwrap() }
/// Questions that reached the provider.
fn asked(net: &Net) -> i64 { n(&net.eval("return mock.ai.calls.filter(c => /completions|messages/.test(c.path)).length")) }
fn written(p: &mut Phone) {
    p.until("the answer is written", |p| {
        let s = agent(p);
        n(&s["points"]) > 0 && s["shown"] == s["points"]
    });
}
fn answers(net: &Net, text: &str) { net.eval(&format!("mock.ai.answer = () => {text}")); }

#[test]
fn a_bad_key_is_refused_and_a_good_one_lists_the_models_that_see() {
    let (net, a) = (Net::with(""), Dir::new("ai-connect"));
    let mut p = phone(&net, &a);
    p.click("#btn-agent");
    p.has("#modal-agent.visible");
    p.run(400);
    p.fill("#agent-key", " sk-or-v1-bad ");
    p.click("#btn-agent-connect");
    p.reads("#agent-status", "The key was not accepted.");
    p.fill("#agent-key", "sk-or-v1-good");
    p.key("Enter", 0);
    p.until("two models", |p| p.count(".agent-model") == 2);
    let models: Vec<String> = p.texts(".agent-model");
    assert_eq!(models[1].split_whitespace().collect::<Vec<_>>().join(" ").replace("Learn Free", "LearnFree"), "Zeta: Look & LearnFree");
    assert!(!p.visible("#agent-key"));
    p.fill("#agent-search", "zeta");
    p.until("one model", |p| p.count(".agent-model") == 1);
    p.fill("#agent-search", "");
    p.until("both again", |p| p.count(".agent-model") == 2);
    p.click(".agent-model:first-child");
    p.has("#modal-agent:not(.visible)");
    p.run(400);
    assert_eq!(p.value("#agent-key"), "");
    // Another start still knows it. The menu names the model, and disconnecting forgets the key.
    drop(p);
    let mut p = Phone::link(&net, &a, ANA, "scene-template");
    p.edit_mode();
    p.click("#btn-agent");
    p.sees("#agent-menu");
    p.reads("#agent-model-name", "Acme: See 1");
    assert!(p.is("#agent-auto-toggle:checked"), "it answers by itself");
    p.run(300);
    p.click("#agent-model");
    p.has("#modal-agent.visible");
    p.run(400);
    p.click("#btn-agent-disconnect");
    p.run(400);
    drop(p);
    let mut p = Phone::link(&net, &a, ANA, "scene-template");
    p.edit_mode();
    p.click("#btn-agent");
    p.has("#modal-agent.visible");
    p.sees("#agent-key");
}

#[test]
fn claude_gets_the_key_in_its_header_and_the_picture_as_a_block() {
    let (net, a) = (Net::with(""), Dir::new("ai-claude"));
    let mut p = phone(&net, &a);
    connect(&mut p, true);
    answers(&net, r#"'{"read":"2+2=","items":[{"text":"4","x":300,"y":300}]}'"#);
    sum(&mut p, 400.0, 300.0);
    written(&mut p);
    let call = net.eval("const c = mock.ai.calls.find(c => /messages/.test(c.path)); return { h: c.headers, m: c.body.model, s: c.body.messages[0].content[0].source, host: c.host }");
    assert_eq!((&call["h"]["x-api-key"], &call["m"], &call["host"]), (&json!("sk-ant-good"), &json!("claude-test"), &json!("api.anthropic.com")));
    assert_eq!(call["s"]["media_type"], "image/jpeg");
    assert!(call["s"]["data"].as_str().unwrap().starts_with("/9j/"));
}

#[test]
fn the_answer_comes_after_a_pause_in_a_lighter_ink_and_stays_out_of_the_notebook() {
    watched();
    let (net, a) = (Net::with(""), Dir::new("ai-ink"));
    let mut p = phone(&net, &a);
    connect(&mut p, false);
    net.eval(r#"mock.ai.delay = 500; mock.ai.answer = call => {
        const m = /between x (\d+) and (\d+), y (\d+) and (\d+)/.exec(call.body.messages[1].content[0].text).slice(1).map(Number);
        return '```json\n' + JSON.stringify({ read: '2 + 2 =', items: [{ text: '4  ¡bien!', x: m[1] + 16, y: m[2] - 10 }, { text: 'Ahora prueba con 12 + 15: suma primero las unidades y luego las decenas.', x: m[0], y: m[3] + 30 }, { circle: [(m[0] + m[1]) / 2, (m[2] + m[3]) / 2, (m[1] - m[0]) / 2 + 24, 40] }] }) + '\n```'; }"#);
    let lines = p.live();
    sum(&mut p, 300.0, 300.0);
    p.has("#btn-agent.thinking");
    written(&mut p);
    p.has("#btn-agent:not(.thinking)");
    assert_eq!(asked(&net), 1);
    let image = net.eval("return mock.ai.calls.find(c => /completions/.test(c.path)).body.messages[1].content[1].image_url.url.slice(0, 40)");
    assert!(image.as_str().unwrap().starts_with("data:image/jpeg;base64,/9j/"), "{image}");
    // The pen is #002FD9: its ink is half way to white.
    assert_eq!(agent(&mut p)["color"], "#8097ec");
    let key = p.canvas(".agent-ink");
    let all = p.raster.as_ref().unwrap().copy(key);
    let solid: Vec<&[u8]> = all.chunks(4).filter(|c| c[3] > 250).collect();
    assert!(solid.len() > 300, "{} pixels", solid.len());
    for (i, want) in [0x80, 0x97, 0xec].into_iter().enumerate() {
        let mean = solid.iter().map(|c| c[i] as f64).sum::<f64>() / solid.len() as f64;
        assert!((mean - want as f64).abs() < 6.0, "channel {i}: {mean}");
    }
    // The document has the six lines of the pen and nothing else, here and in Drive.
    assert_eq!(p.live(), lines + 6);
    p.saved();
    assert_eq!(p.live(), lines + 6);
    assert!(!p.cmd("doc.v5open.doc", json!([])).to_string().to_lowercase().contains("8097ec"));
    drop(p);
    let mut p = Phone::link(&net, &a, ANA, "scene-template");
    assert_eq!((n(&agent(&mut p)["ghosts"]), p.count(".agent-ink"), p.live()), (0, 0, lines + 6));
    let b = Dir::new("ai-ink-b");
    let mut q = Phone::link(&net, &b, ANA, "scene-template");
    assert_eq!((q.live(), n(&agent(&mut q)["ghosts"])), (lines + 6, 0));
}

#[test]
fn the_eraser_rubs_a_phrase_out_and_an_empty_answer_keeps_the_rest() {
    let (net, a) = (Net::with(""), Dir::new("ai-rub"));
    let mut p = phone(&net, &a);
    connect(&mut p, false);
    answers(&net, r#"'{"read":"a","items":[{"text":"uno","x":200,"y":500},{"text":"dos","x":600,"y":500}]}'"#);
    sum(&mut p, 300.0, 200.0);
    written(&mut p);
    let first = n(&agent(&mut p)["ghosts"]);
    let [l, t, _, h] = p.e.rect(".agent-ink").unwrap();
    p.click("#btn-eraser");
    let y = t + h / 2.0;
    p.drag(PEN, &(0..12).map(|i| (l - 10.0 + 6.0 * i as f64, y)).collect::<Vec<_>>(), 1);
    p.until("a phrase goes", |p| n(&agent(p)["ghosts"]) < first);
    let left = n(&agent(&mut p)["ghosts"]);
    assert!(left > 0);
    p.click("#toolbar [data-tool=\"pen\"]");
    answers(&net, r#"'{"read":"b","items":[]}'"#);
    sum(&mut p, 300.0, 290.0);
    p.until("asked again", |_| asked(&net) == 2);
    p.until("answered", |p| agent(p)["asking"] == false);
    assert_eq!(n(&agent(&mut p)["ghosts"]), left);
    let text = net.eval("return mock.ai.calls.filter(c => /completions/.test(c.path))[1].body.messages[1].content[0].text");
    assert!(text.as_str().unwrap().contains("They wrote: a You answered: uno / dos"), "{text}");
    // An answer with words replaces what is there.
    answers(&net, r#"'{"read":"c","items":[{"text":"tres","x":300,"y":620}]}'"#);
    sum(&mut p, 300.0, 340.0);
    p.until("a third answer", |p| agent(p)["answers"] == 3 || n(&agent(p)["ghosts"]) != left);
    written(&mut p);
    item(&mut p, "#agent-clear");
    assert_eq!(n(&agent(&mut p)["ghosts"]), 0);
}

#[test]
fn writing_again_calls_the_question_off_and_no_credit_is_said_once() {
    let (net, a) = (Net::with(""), Dir::new("ai-off"));
    let mut p = phone(&net, &a);
    connect(&mut p, false);
    net.eval(r#"mock.ai.delay = 1500; mock.ai.answer = () => '{"items":[{"text":"tarde","x":200,"y":500}]}'"#);
    sum(&mut p, 300.0, 200.0);
    p.has("#btn-agent.thinking");
    p.until("asked", |_| asked(&net) == 1);
    sum(&mut p, 300.0, 280.0);
    p.has("#btn-agent:not(.thinking)");
    p.run(1700);
    assert_eq!(n(&agent(&mut p)["answers"]), 0);
    written(&mut p);
    assert_eq!(asked(&net), 2);
    net.eval("mock.ai.delay = 0; mock.ai.fail = { status: 402, body: { error: { message: 'Insufficient credits' } } }");
    sum(&mut p, 300.0, 360.0);
    p.reads("#soon-toast", "There is no credit left on this key.");
    let calls = asked(&net);
    sum(&mut p, 450.0, 360.0);
    p.run(3000);
    assert_eq!(asked(&net), calls, "it goes on asking by itself");
    net.eval("mock.ai.fail = null");
    item(&mut p, "#agent-now");
    p.until("answered", |p| n(&agent(p)["answers"]) == 2);
}

/// On a phone.
#[test]
fn with_the_switch_off_it_answers_only_when_asked() {
    let (net, a) = (Net::with("lib.addScene(mock, 'template')"), Dir::new("ai-asked"));
    let like = Options { viewport: ihn_native::ui::Viewport { w: 390.0, h: 800.0, dpr: 2.0, safe: [0.0; 4] }, ..Options::default() };
    let mut p = Phone::of(&net, &a, like, ANA);
    p.click(&card("#drive-recents", "scene-template"));
    p.opened("scene-template");
    // Between the word and the switch, the middle of the button, the CSS of phones lets a tap through.
    p.click("#mode-toggle-label");
    p.has("#editor-view:not(.read-only)");
    let models = || n(&net.eval("return mock.ai.calls.length"));
    // Not connected: it never calls.
    sum(&mut p, 300.0, 200.0);
    p.run(3000);
    assert_eq!(models(), 0);
    connect(&mut p, false);
    p.click("#btn-agent");
    p.sees("#agent-menu");
    p.run(300);
    p.click(".agent-menu .eraser-toggle");
    p.has("#agent-auto-toggle:not(:checked)");
    p.tap_at((195.0, 500.0));
    p.gone("#agent-menu");
    answers(&net, "'Plain words, no JSON'");
    sum(&mut p, 300.0, 300.0);
    p.run(3200);
    assert_eq!(asked(&net), 0);
    item(&mut p, "#agent-now");
    written(&mut p);
    assert_eq!(asked(&net), 1);
}

#[test]
fn formulas_are_written_by_hand_in_two_dimensions() {
    let (net, a) = (Net::with(""), Dir::new("ai-tex"));
    let mut p = phone(&net, &a);
    connect(&mut p, false);
    // The model forgets to double its backslashes.
    answers(&net, r#"String.raw`{"read":"f","items":[{"text":"Usa la fórmula:\n$$x = \frac{-b \pm \sqrt{b^2 - 4ac}}{2a}$$\ny queda $x = \frac{3}{4}$","x":120,"y":620},{"text":"$\int_0^1 x^2 dx = \frac{1}{3}$","x":700,"y":640}]}`"#);
    sum(&mut p, 300.0, 200.0);
    written(&mut p);
    let b = agent(&mut p)["box"].clone();
    assert!(b[3].as_f64().unwrap() - b[1].as_f64().unwrap() > 90.0, "{b}");
}
