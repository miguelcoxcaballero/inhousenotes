//! The notebook companion in the real app: the user connects a model, writes, pauses, and reads the answer
//! (tests/driver/). Web tests: tests/v6/e2e 20-companion (docs/native/FLOWS.md).
#![cfg(all(feature = "ui", feature = "testapi"))]

mod driver;

use driver::user::*;
use driver::*;
use ihn_native::engine::Options;
use ihn_native::platform;
use serde_json::{json, Value};

type P = (f64, f64);

fn phone(net: &Net, dir: &Dir) -> Phone {
    let p = Phone::scene(net, dir, "template");
    net.eval("mock.ai.calls.length = 0");
    p
}
/// The user connects a model by hand, and turns the microphone off. The panel stays open: closed, it says nothing by itself.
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
    // Its panel opens by itself.
    p.has("#agent-panel.visible");
    p.run(400);
    p.click("#agent-mic");
    p.run(200);
}
fn panel(p: &mut Phone) {
    if !p.is("#agent-panel.visible") {
        p.click("#btn-agent");
        p.has("#agent-panel.visible");
        p.run(300);
    }
}
fn more(p: &mut Phone) {
    panel(p);
    if !p.is("#agent-panel.more") {
        p.click("#agent-more");
        p.has("#agent-panel.more");
        p.run(300);
    }
}
fn item(p: &mut Phone, sel: &str) {
    more(p);
    p.click(sel);
    p.run(300);
}
/// Types a question in the panel.
fn say(p: &mut Phone, words: &str) {
    more(p);
    p.fill("#agent-say", words);
    p.key("Enter", 0);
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
    more(&mut p);
    p.reads("#agent-model-name", "Acme: See 1");
    assert!(p.is("#agent-pick-toggle:checked"), "another model chooses who answers");
    p.reads("#agent-quick-name", "Google: Gemini 3.8 Flash");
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
    assert_eq!((&call["h"]["x-api-key"], &call["m"], &call["host"]), (&json!("sk-ant-good"), &json!("claude-haiku-5-5"), &json!("api.anthropic.com")));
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
    // Nobody asked: that it is looking is not shown.
    p.until("asked", |_| asked(&net) == 1);
    p.has("#btn-agent:not(.thinking)");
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
    // To and fro over the first word, wherever in the height of the ink it was put.
    let way: Vec<P> = (0..=(h / 8.0) as usize).flat_map(|i| [(l - 10.0, t + 8.0 * i as f64), (l + 130.0, t + 8.0 * i as f64)]).collect();
    p.drag(PEN, &way, 2);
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
    say(&mut p, "bórralo todo");
    p.run(300);
    assert_eq!(n(&agent(&mut p)["ghosts"]), 0);
}

#[test]
fn writing_again_calls_the_question_off_and_no_credit_is_said_once() {
    let (net, a) = (Net::with(""), Dir::new("ai-off"));
    let mut p = phone(&net, &a);
    connect(&mut p, false);
    net.eval(r#"mock.ai.delay = 1500; mock.ai.answer = () => '{"items":[{"text":"tarde","x":200,"y":500}]}'"#);
    sum(&mut p, 300.0, 200.0);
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
    item(&mut p, "#agent-send");
    p.until("answered", |p| n(&agent(p)["answers"]) == 2);
}

/// On a phone.
#[test]
fn closed_it_answers_only_when_asked() {
    let (net, a) = (Net::with("lib.addScene(mock, 'template')"), Dir::new("ai-asked"));
    let like = Options { viewport: ihn_native::ui::Viewport { w: 390.0, h: 800.0, dpr: 2.0, safe: [0.0; 4] }, ..Options::default() };
    let mut p = Phone::of(&net, &a, like, ANA);
    p.click(&card("#drive-recents", "scene-template"));
    p.opened("scene-template");
    p.click("#mode-toggle-btn");
    p.has("#editor-view:not(.read-only)");
    let models = || n(&net.eval("return mock.ai.calls.length"));
    // Not connected: it never calls.
    sum(&mut p, 300.0, 200.0);
    p.run(3000);
    assert_eq!(models(), 0);
    connect(&mut p, false);
    p.click("#btn-agent");
    p.has("#agent-panel:not(.visible)");
    p.run(400);
    answers(&net, "'Plain words, no JSON'");
    sum(&mut p, 300.0, 300.0);
    p.run(3200);
    assert_eq!(asked(&net), 0);
    item(&mut p, "#agent-send");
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

/// What the recogniser of the device says: 0 it is open, 1 words, 2 the end and why.
fn ear(p: &mut Phone, what: u8, text: &str) {
    let last = p.asked(platform::op::LISTEN).pop().expect("the microphone was never opened");
    let mut m = last[..4].to_vec();
    m.push(what);
    m.extend_from_slice(text.as_bytes());
    p.e.remote().message(ihn_app::abi::chan::SPEECH, m);
    p.run(100);
}

#[test]
fn it_listens_shows_the_words_answers_on_the_page_and_goes_on_listening() {
    let (net, a) = (Net::with(""), Dir::new("ai-voice"));
    let mut p = phone(&net, &a);
    connect(&mut p, false);
    answers(&net, r#"'{"read":"-","items":[{"text":"Son 4","x":200,"y":300}]}'"#);
    let before = p.asked(platform::op::LISTEN).len();
    p.click("#agent-mic");
    p.until("the microphone", |p| p.asked(platform::op::LISTEN).len() == before + 1);
    // A device that cannot record has a recogniser.
    ear(&mut p, 2, "no-recording");
    let before = before + 1;
    p.until("the recogniser", |p| p.asked(platform::op::LISTEN).len() == before + 1);
    // Only an open microphone is said to be open.
    assert!(!p.is("#agent-panel.listening"));
    ear(&mut p, 0, "");
    p.has("#agent-panel.listening");
    ear(&mut p, 1, "cuánto es dos más");
    p.has("#agent-panel.talking");
    assert_eq!(p.value("#agent-say"), "", "their words are not shown");
    ear(&mut p, 1, "cuánto es dos más dos");
    ear(&mut p, 2, "");
    written(&mut p);
    assert_eq!(asked(&net), 1);
    let text = net.eval("return mock.ai.calls.filter(c => /completions/.test(c.path))[0].body.messages[1].content[0].text");
    assert!(text.as_str().unwrap().contains("They have just said to you: \"cuánto es dos más dos\""), "{text}");
    p.until("it listens again", |p| p.asked(platform::op::LISTEN).len() == before + 2);
    ear(&mut p, 0, "");
    // A silence does not turn it off, nor does a recogniser that was busy.
    p.run(1700);
    ear(&mut p, 2, "no-speech");
    p.until("it goes on after a silence", |p| p.asked(platform::op::LISTEN).len() == before + 3);
    p.has("#agent-panel.listening");
    ear(&mut p, 2, "silent");
    p.until("it tries again", |p| p.asked(platform::op::LISTEN).len() == before + 4);
    assert_eq!(asked(&net), 1);
    // Refused: it says so, and can still be typed to.
    ear(&mut p, 2, "not-allowed");
    p.reads("#soon-toast", "Allow the microphone to talk.");
    say(&mut p, "haz un esquema");
    p.until("asked", |_| asked(&net) == 2);
}

/// The sound of the device, a byte in each character: what they say in it goes to a model that hears.
#[test]
fn it_records_what_they_say() {
    let (net, a) = (Net::with(""), Dir::new("ai-sound"));
    let mut p = phone(&net, &a);
    connect(&mut p, false);
    net.eval(r#"mock.ai.answer = call => call.body.model.includes('lite') ? '{"heard":"was ist das"}' : '{"items":[{"text":"ein Atom","x":200,"y":300}]}'"#);
    p.click("#agent-mic");
    p.run(200);
    let sound = |ms: usize, loud: i16| (0..ms * 16).flat_map(|i| (if i / 40 % 2 == 0 { loud } else { -loud }).to_le_bytes()).map(char::from).collect::<String>();
    ear(&mut p, 0, "");
    ear(&mut p, 5, &sound(500, 20));
    ear(&mut p, 5, &sound(900, 5000));
    p.has("#agent-panel.talking");
    ear(&mut p, 5, &sound(1200, 20));
    written(&mut p);
    let said = net.eval("const c = mock.ai.calls.filter(c => /completions/.test(c.path)); return [c.length, c[0].body.messages[0].content[0].input_audio.data.slice(0, 4), c[1].body.messages[1].content[0].text]");
    assert_eq!((n(&said[0]), said[1].as_str()), (2, Some("UklG")));
    assert!(said[2].as_str().unwrap().contains("They have just said to you: \"was ist das\""), "{said}");
}

#[test]
fn a_failed_question_comes_back_to_the_line() {
    let (net, a) = (Net::with(""), Dir::new("ai-typed"));
    let mut p = phone(&net, &a);
    connect(&mut p, false);
    answers(&net, r#"'{"read":"-","items":[{"text":"vale","x":200,"y":300}]}'"#);
    net.eval("mock.ai.fail = { status: 429, body: {} }");
    say(&mut p, "haz un esquema");
    p.until("it says why", |p| p.texts("#soon-toast").concat().contains("busy"));
    assert_eq!(p.value("#agent-say"), "haz un esquema");
    net.eval("mock.ai.fail = null");
    more(&mut p);
    p.click("#agent-say");
    p.key("Enter", 0);
    written(&mut p);
}

/// In the panel, every word can be told from what is behind it, by day and by night.
#[test]
fn the_popup_can_be_read_at_night() {
    let (net, a) = (Net::with(""), Dir::new("ai-night"));
    let mut p = Phone::tablet(&net, &a);
    p.click("#btn-drive-profile");
    p.sees("#drive-profile-menu");
    p.click(r#"label[for="theme-toggle"]"#);
    p.until("night", |p| p.attr("html", "data-theme") == "dark");
    p.run(400);
    drop(p);
    let mut p = phone(&net, &a);
    assert_eq!(p.attr("html", "data-theme"), "dark");
    connect(&mut p, false);
    more(&mut p);
    let mut light = |sel: &str, what: &str| {
        let node = p.all(sel)[0];
        let css = p.e.page().computed_style(node, what);
        let c: Vec<f64> = css.trim_start_matches(|c: char| !c.is_ascii_digit()).trim_end_matches(')').split(',').map(|v| v.trim().parse().unwrap()).collect();
        0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
    };
    let back = light("#agent-panel .agent-bar", "background-color");
    for sel in ["#agent-say", "#agent-send", "#agent-model-name", "#agent-quick-name", "#agent-mic"] {
        let ink = light(sel, "color");
        assert!((ink - back).abs() > 80.0, "{sel}: {ink} on {back}");
    }
}

const LIBRARY: &str = "mock.drive.addFile({ id: 'doc-physics', name: \"Newton's laws\", mimeType: 'application/vnd.google-apps.document', owner: lib.ANA }).exported = lib.v5Fixture('structure-changed').pdf;
    mock.drive.addFile({ id: 'txt-notes', name: 'Newton notes.txt', mimeType: 'text/plain', owner: lib.ANA, data: Buffer.from('F = m·a') })";

fn steps(net: &Net, list: &[&str]) {
    net.eval(&format!("const l = {}, from = mock.ai.calls.filter(c => /completions/.test(c.path)).length; mock.ai.answer = () => l[mock.ai.calls.filter(c => /completions/.test(c.path)).length - from - 1]", json!(list)));
}

#[test]
fn allowed_to_read_drive_it_looks_at_files_and_opens_one_beside_the_notebook() {
    let (net, a) = (Net::with(""), Dir::new("ai-drive"));
    let mut p = phone(&net, &a);
    net.eval(LIBRARY);
    connect(&mut p, false);
    let state = p.cmd("doc.session.state", json!([]));
    steps(&net, &[r#"{"find":"Newton"}"#, r#"{"open":"txt-notes"}"#, r#"{"open":"doc-physics","pages":[2]}"#, r#"{"show":{"id":"doc-physics","page":2},"items":[{"text":"Aquí","x":300,"y":300,"on":2}]}"#]);
    say(&mut p, "ábreme las leyes de Newton");
    p.until("the file is beside", |p| p.cmd("agent.beside", json!([]))["pages"] == 3);
    p.until("its notes are written", |p| {
        let b = p.cmd("agent.beside", json!([]));
        n(&b["points"]) > 0 && b["shown"] == b["points"]
    });
    assert!(net.eval("return JSON.stringify(mock.ai.calls.filter(c => /completions/.test(c.path)).at(-1).body.messages)").as_str().unwrap().contains("F = m·a"));
    p.reads("#beside-name", "Newton's laws");
    let ([l, _, w, _], [x, _, vw, _]) = (p.e.rect("#beside").unwrap(), p.e.rect("#canvas-viewport").unwrap());
    assert!((l - 640.0).abs() < 1.0 && (w - 640.0).abs() < 1.0 && x == 0.0 && (vw - 640.0).abs() < 1.0, "{l} {w} {x} {vw}");
    // Only reads, and the notebook does not change.
    let calls = net.eval("return mock.calls.filter(c => /doc-physics|txt-notes/.test(c.url)).map(c => c.method)");
    assert!(calls.as_array().unwrap().len() >= 2 && calls.as_array().unwrap().iter().all(|m| m == "GET"), "{calls}");
    p.click("#beside-close");
    p.gone("#beside");
    assert_eq!(p.cmd("doc.session.state", json!([])), state);
}

#[test]
fn the_bar_shares_the_room_and_the_button_changes_sides_and_both_stay() {
    let (net, a) = (Net::with(""), Dir::new("ai-room"));
    let mut p = phone(&net, &a);
    net.eval(LIBRARY);
    connect(&mut p, false);
    let show = |p: &mut Phone| {
        steps(&net, &[r#"{"find":"Newton"}"#, r#"{"show":{"id":"doc-physics","page":1}}"#]);
        say(p, "abre Newton");
        p.until("the file is beside", |p| p.cmd("agent.beside", json!([]))["pages"] == 3);
        p.click("#btn-agent");
        p.run(400);
    };
    let edges = |p: &mut Phone, want: [f64; 4]| {
        let ([l, _, w, _], [x, _, vw, _]) = (p.e.rect("#beside").unwrap(), p.e.rect("#canvas-viewport").unwrap());
        let is = [l, l + w, x, x + vw];
        assert!(is.iter().zip(want).all(|(a, b)| (a - b).abs() < 1.0), "{is:?} instead of {want:?}");
        let [t, _, tw, _] = p.e.rect("#toolbar").unwrap();
        assert!(t >= x - 0.5 && t + tw <= x + vw + 0.5, "the tools at {t}, {tw} wide");
    };
    show(&mut p);
    edges(&mut p, [640.0, 1280.0, 0.0, 640.0]);
    p.drag(TOUCH, &[(643.0, 500.0), (780.0, 505.0), (899.0, 500.0)], 6);
    p.run(400);
    edges(&mut p, [896.0, 1280.0, 0.0, 896.0]);
    p.click("#beside-side");
    p.run(400);
    edges(&mut p, [0.0, 384.0, 384.0, 1280.0]);
    p.drag(PEN, &[(384.0, 500.0), (20.0, 500.0)], 6);
    p.run(400);
    edges(&mut p, [0.0, 320.0, 320.0, 1280.0]);
    p.click("#beside-close");
    p.gone("#beside");
    show(&mut p);
    edges(&mut p, [0.0, 320.0, 320.0, 1280.0]);
}

#[test]
fn the_conversation_belongs_to_the_notebook() {
    let (net, a) = (Net::with(""), Dir::new("ai-past"));
    let mut p = phone(&net, &a);
    connect(&mut p, false);
    answers(&net, r#"'{"items":[{"text":"Un átomo tiene núcleo","x":200,"y":300}]}'"#);
    say(&mut p, "qué es un átomo");
    written(&mut p);
    drop(p);
    let mut p = phone(&net, &a);
    p.click("#btn-agent");
    say(&mut p, "¿y el núcleo?");
    p.until("asked", |_| asked(&net) == 1); // `phone` starts to count again
    let text = net.eval("return mock.ai.calls.filter(c => /completions/.test(c.path)).at(-1).body.messages[1].content[0].text");
    assert!(text.as_str().unwrap().contains("Page 1. They wrote: (said) qué es un átomo You answered: Un átomo tiene núcleo"), "{text}");
}

#[test]
fn it_looks_at_any_page_and_keeps_its_exercise_word_for_word() {
    let (net, a) = (Net::with(""), Dir::new("ai-leaves"));
    let mut p = phone(&net, &a);
    connect(&mut p, false);
    let pages = p.cmd("doc.v5open.doc", json!([]))["pages"].as_array().unwrap().len();
    let exercise = "Un tren sale de Madrid a las 9:00 a 80 km/h y otro sale de Sevilla a las 10:30 a 120 km/h. ".repeat(5) + "¿A qué hora se cruzan?";
    let (look, answer) = (json!({ "look": [1, pages, 99] }).to_string(), json!({ "items": [{ "text": exercise, "x": 60, "y": 200 }] }).to_string());
    steps(&net, &[&look, &answer, r#"{"read":"","items":[]}"#]);
    say(&mut p, "ponme un ejercicio con lo de las otras páginas");
    p.until("it looked", |_| asked(&net) == 2);
    // The pictures are JPEGs.
    let sent = net.eval("return mock.ai.calls.filter(c => /completions/.test(c.path)).at(-1).body.messages.slice(1).map(m => typeof m.content === 'string' ? 0 : m.content.filter(c => c.type === 'image_url').map(c => Buffer.from(c.image_url.url.split(',')[1], 'base64')).filter(b => b[0] === 0xff && b[1] === 0xd8).length)");
    assert_eq!(sent, json!([2, 0, if pages > 1 { 2 } else { 1 }]), "{pages} pages");
    written(&mut p);
    say(&mut p, "bórralo todo");
    p.run(300);
    say(&mut p, "¿cuál era el enunciado?");
    p.until("asked again", |_| asked(&net) == 3);
    let text = net.eval("return mock.ai.calls.filter(c => /completions/.test(c.path)).at(-1).body.messages[1].content[0].text");
    assert!(text.as_str().unwrap().contains(&exercise), "{text}");
}

#[test]
fn a_drawing_with_values_moves_and_a_cover_opens_and_nothing_is_saved() {
    let (net, a) = (Net::with(""), Dir::new("ai-live"));
    let mut p = phone(&net, &a);
    connect(&mut p, false);
    let state = p.cmd("doc.session.state", json!([]));
    net.eval(r#"mock.ai.answer = () => JSON.stringify({ read: '-', items: [{ live: { at: [180, 220, 520, 330], x: [-4, 4], y: [-3, 5], axes: true, vars: [{ name: 'a', from: -2, to: 2, value: 1 }], draw: [{ plot: 'a*x^2 - 1' }] } }, { cover: 'x = 1', label: 'Solución', x: 750, y: 300 }] })"#);
    say(&mut p, "explícame la parábola");
    p.until("both pieces", |p| agent(p)["pieces"].as_array().is_some_and(|l| l.len() == 2));
    p.run(3000);
    p.click("#btn-agent");
    p.run(400);
    let area = |p: &mut Phone, i: usize| agent(p)["pieces"][i]["area"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect::<Vec<_>>();
    let slider = area(&mut p, 0);
    let y = slider[3] - 14.0;
    let way = p.on_page(0, &[(slider[0] + 60.0, y), (slider[0] + 30.0, y), (slider[0] + 9.0, y)]);
    p.drag(PEN, &way, 4);
    p.until("the value follows the pen", |p| agent(p)["pieces"][0]["values"][0].as_f64().unwrap() < -1.7);
    let cover = area(&mut p, 1);
    let at = p.at(0, (cover[0] + cover[2]) / 2.0, (cover[1] + cover[3]) / 2.0);
    p.tap_at(at);
    p.until("the cover opens", |p| agent(p)["pieces"].as_array().unwrap().len() == 1);
    assert_eq!(p.cmd("doc.session.state", json!([])), state);
}

#[test]
fn on_a_phone_the_file_goes_below_and_a_broken_one_says_so() {
    let (net, a) = (Net::with("lib.addScene(mock, 'template')"), Dir::new("ai-below"));
    let like = Options { viewport: ihn_native::ui::Viewport { w: 390.0, h: 800.0, dpr: 2.0, safe: [0.0; 4] }, ..Options::default() };
    let mut p = Phone::of(&net, &a, like, ANA);
    net.eval(LIBRARY);
    net.eval("mock.drive.addFile({ id: 'broken', name: 'Roto.pdf', owner: lib.ANA, data: Buffer.from('no') })");
    p.click(&card("#drive-recents", "scene-template"));
    p.opened("scene-template");
    p.click("#mode-toggle-btn");
    p.has("#editor-view:not(.read-only)");
    connect(&mut p, false);
    steps(&net, &[r#"{"find":"Newton"}"#, r#"{"show":{"id":"doc-physics","page":1}}"#]);
    say(&mut p, "abre Newton");
    p.until("the file is below", |p| p.cmd("agent.beside", json!([]))["pages"] == 3);
    let ([l, t, w, h], [_, vt, _, vh]) = (p.e.rect("#beside").unwrap(), p.e.rect("#canvas-viewport").unwrap());
    assert!(l == 0.0 && (w - 390.0).abs() < 1.0 && (t + h - 800.0).abs() < 1.0 && (vt + vh - t).abs() < 1.0, "{l} {t} {w} {h} {vt} {vh}");
    steps(&net, &[r#"{"find":"Roto"}"#, r#"{"show":{"id":"broken"}}"#]);
    say(&mut p, "abre el roto");
    p.reads(".beside-wait", "The file could not be opened.");
}

/// Closed, its panel means silence: nothing is asked and what is there stays.
#[test]
fn it_answers_by_itself_only_with_its_panel_open() {
    let (net, a) = (Net::with(""), Dir::new("ai-closed"));
    let mut p = phone(&net, &a);
    connect(&mut p, false);
    p.click("#btn-agent");
    p.has("#agent-panel:not(.visible)");
    p.run(400);
    answers(&net, r#"'{"read":"a","items":[{"text":"uno","x":200,"y":500}]}'"#);
    sum(&mut p, 300.0, 200.0);
    p.run(4000);
    assert_eq!((asked(&net), n(&agent(&mut p)["ghosts"])), (0, 0));
    panel(&mut p);
    sum(&mut p, 300.0, 280.0);
    written(&mut p);
    assert_eq!(asked(&net), 1);
}

#[test]
fn into_the_notebook_only_when_told_to_and_after_a_yes() {
    let (net, a) = (Net::with(""), Dir::new("ai-draft"));
    let mut p = phone(&net, &a);
    connect(&mut p, false);
    answers(&net, r#"'{"write":"¿Lo escribo?","items":[{"text":"Hola mundo","x":200,"y":300}]}'"#);
    let lines = p.live();
    say(&mut p, "escribe hola mundo en mi libreta");
    p.has("#agent-panel.asks");
    p.reads("#agent-ask-text", "¿Lo escribo?");
    written(&mut p);
    let top = |p: &mut Phone| agent(p)["box"][1].as_f64().unwrap();
    let from = top(&mut p);
    say(&mut p, "un poco más abajo");
    p.until("it moves", |p| top(p) > from + 15.0);
    assert_eq!((asked(&net), p.live()), (1, lines));
    // No: it goes. Yes: it is ink of the pen, and one step back takes it away.
    say(&mut p, "no");
    p.until("it goes", |p| agent(p)["ghosts"] == 0);
    say(&mut p, "escríbelo en mi libreta");
    p.has("#agent-panel.asks");
    p.run(300);
    p.click("#agent-yes");
    p.until("it is written", |p| p.live() > lines + 8);
    assert_eq!(n(&agent(&mut p)["ghosts"]), 0);
    p.click("#btn-undo");
    p.until("it is undone", |p| p.live() == lines);
    p.no_errors();
}

#[test]
fn their_pen_writes_on_the_file_beside_and_a_finger_moves_it() {
    let (net, a) = (Net::with(""), Dir::new("ai-pencil"));
    let mut p = phone(&net, &a);
    net.eval(LIBRARY);
    connect(&mut p, false);
    steps(&net, &[r#"{"find":"Newton"}"#, r#"{"show":{"id":"doc-physics","page":1}}"#]);
    say(&mut p, "abre Newton");
    p.until("the file is beside", |p| p.cmd("agent.beside", json!([]))["pages"] == 3);
    p.run(600);
    let state = p.cmd("doc.session.state", json!([]));
    let mine = |p: &mut Phone| p.cmd("agent.beside", json!([]))["mine"].as_array().unwrap().iter().map(n).sum::<i64>();
    let top = |p: &mut Phone| p.e.rect(".beside-page").unwrap()[1];
    let from = top(&mut p);
    p.drag(PEN, &[(760.0, 400.0), (900.0, 420.0), (1000.0, 380.0)], 8);
    p.drag(PEN, &[(760.0, 600.0), (900.0, 500.0), (1000.0, 480.0)], 8);
    assert_eq!((mine(&mut p), top(&mut p)), (2, from), "it writes and the file stays: {:?}", p.e.rect(".beside-page"));
    p.drag(TOUCH, &[(900.0, 700.0), (900.0, 500.0), (900.0, 400.0)], 8);
    p.run(800);
    assert_eq!(mine(&mut p), 2, "a finger does not write");
    assert!(top(&mut p) < from - 100.0, "a finger moves the file: {from} {}", top(&mut p));
    assert_eq!(p.cmd("doc.session.state", json!([])), state, "nothing of it is in the notebook");
}

#[test]
fn rub_it_all_out_works_without_the_model() {
    let (net, a) = (Net::with(""), Dir::new("ai-wipe"));
    let mut p = phone(&net, &a);
    net.eval(LIBRARY);
    connect(&mut p, false);
    steps(&net, &[r#"{"find":"Newton"}"#, r#"{"show":{"id":"doc-physics","page":2},"items":[{"text":"Aquí","x":300,"y":300,"on":2},{"text":"Mira","x":300,"y":300}]}"#]);
    say(&mut p, "ábreme las leyes de Newton");
    let notes = |p: &mut Phone| p.cmd("agent.beside", json!([]))["notes"].as_array().map_or(0, Vec::len);
    p.until("the notes", |p| notes(p) == 1);
    written(&mut p);
    let calls = asked(&net);
    say(&mut p, "borra el texto del pdf");
    p.until("the notes go", |p| notes(p) == 0);
    assert!(n(&agent(&mut p)["ghosts"]) > 0);
    say(&mut p, "bórralo todo");
    p.until("all goes", |p| agent(p)["ghosts"] == 0);
    assert_eq!(asked(&net), calls);
}

#[test]
fn it_learns_their_handwriting_and_writes_with_it() {
    let (net, a) = (Net::with(""), Dir::new("ai-hand"));
    let mut p = Phone::scene(&net, &a, "plain");
    connect(&mut p, false);
    p.click("#btn-agent");
    p.run(300);
    let texts = ["la derivada de la suma", "un cuerpo cae del tejado", "calcula el tiempo que tarda", "no hay rozamiento en esto", "puntos medidos con cuidado"];
    for (i, t) in texts.iter().enumerate() {
        for s in ihn_core::hand::write(t, 11.0, 1e4, i as u64 * 31 + 2).strokes {
            let points: Vec<P> = s.xy.chunks_exact(2).map(|q| (250.0 + q[0], 420.0 + i as f64 * 46.0 + q[1])).collect();
            p.pen(0, &points);
        }
    }
    net.eval(r#"mock.ai.answer = call => /Every numbered cell/.test(call.body.messages.at(-1).content.at(-1).text) ? '{"bad":[2]}' : JSON.stringify({ rows: ["la derivada de la suma", "un cuerpo cae del tejado", "calcula el tiempo que tarda", "no hay rozamiento en esto", "puntos medidos con cuidado"] })"#);
    // It learns by itself from more lines than these; now, from what there is.
    p.cmd("agent.hand", json!([]));
    p.until_in(200, "it writes like them", |p| p.count("#soon-toast.visible") > 0);
    assert_eq!(p.text("#soon-toast"), "From now on the AI writes like you.");
    assert_eq!(asked(&net), 2);
    answers(&net, r#"'{"items":[{"text":"suma","x":200,"y":400}]}'"#);
    say(&mut p, "suma");
    written(&mut p);
    // Another start still writes with it.
    drop(p);
    let mut p = Phone::link(&net, &a, ANA, "scene-plain");
    p.edit_mode();
    more(&mut p);
}

#[test]
fn a_part_is_selected_changed_and_erased_with_words_and_pages_go_by() {
    let (net, a) = (Net::with(""), Dir::new("ai-words"));
    let mut p = phone(&net, &a);
    connect(&mut p, false);
    p.click("#btn-agent");
    p.run(300);
    sum(&mut p, 260.0, 520.0);
    panel(&mut p);
    let strokes = |p: &mut Phone| n(&p.state("editor.pen")["strokes"]);
    let all = strokes(&mut p);
    answers(&net, r#"(() => { const s = mock.ai.calls.at(-1).body.messages.at(-1).content[0].text; const b = [...s.split('The lines of what is on the page')[1].split('.')[0].matchAll(/\[(-?\d+), (-?\d+), (-?\d+), (-?\d+)\]/g)].at(-1).slice(1).map(Number); return JSON.stringify({ answer: true, select: [b], items: [] }); })()"#);
    say(&mut p, "selecciona la suma");
    p.until("it is selected", |p| !agent(p)["selected"].is_null());
    let calls = asked(&net);
    let was = agent(&mut p)["selected"][0].as_f64().unwrap();
    say(&mut p, "muévelo a la derecha");
    p.until("it moves", |p| agent(p)["selected"][0].as_f64().is_some_and(|x| x > was + 40.0));
    say(&mut p, "bórralo");
    p.until("it goes", |p| agent(p)["selected"].is_null());
    let _ = all;
    let y = |p: &mut Phone| p.state("editor.viewport")["panY"].as_f64().unwrap();
    let top = y(&mut p);
    say(&mut p, "baja un poco");
    p.until("the page goes up", |p| y(p) < top - 60.0);
    assert_eq!(asked(&net), calls);
}
