//! Incremental restyling against a full one: random changes to the real page must end in the same styles.
mod app;
use app::{vp, CSS, HTML, PHONE};
use ihn_ui::css::selector::state;
use ihn_ui::dom::Doc;
use ihn_ui::tree::{Id, Media};
use std::rc::Rc;

struct Rng(u64);
impl Rng { fn n(&mut self, n: usize) -> usize { self.0 ^= self.0 << 13; self.0 ^= self.0 >> 7; self.0 ^= self.0 << 17; (self.0 >> 11) as usize % n } }
type Snap = Vec<(Id, Option<Rc<ihn_ui::computed::Computed>>)>;
fn snap(d: &Doc) -> Snap { (1..d.tree.len() as u32).map(Id).filter(|i| d.tree[*i].live && d.tree[*i].connected).map(|i| (i, d.style.current(i).map(|s| s.c.clone()))).collect() }
fn elements(d: &Doc) -> Vec<Id> { (1..d.tree.len() as u32).map(Id).filter(|i| d.tree[*i].live && d.tree[*i].connected && d.tree.element(*i).is_some() && *i != Id::HTML && *i != Id::BODY && !matches!(d.tree.tag(*i), "head" | "style" | "script" | "link" | "meta" | "title")).collect() }

#[test]
fn incremental_equals_full() {
    let quiet = "*, *::before, *::after { transition: none !important; animation: none !important }";
    let style = HTML.split("<style>").nth(1).unwrap().split("</style>").next().unwrap();
    let sheets = [CSS[0], style, CSS[2], quiet];
    let mut classes: Vec<&str> = vec![];
    for s in sheets { for (i, _) in s.match_indices('.') { let e = s[i + 1..].find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_')).unwrap_or(0); let c = &s[i + 1..i + 1 + e]; if c.len() > 2 && c.as_bytes()[0].is_ascii_lowercase() && !classes.contains(&c) { classes.push(c) } } }
    assert!(classes.len() > 300);
    let mut r = Rng(0x9e37_79b9_7f4a_7c15);
    let rounds: usize = std::env::var("IHN_ROUNDS").ok().and_then(|v| v.parse().ok()).unwrap_or(150);
    let mut d = Doc::new(&sheets, vp(PHONE), Media::default());
    d.load(HTML);
    d.style.flush(&mut d.tree, &mut d.anims);
    // Show the views, so that there is something to restyle.
    for id in ["drive-home", "editor-view", "welcome-view"] { let n = d.by_id(id); d.inline(n, "display", Some("block")); d.class(n, "hidden", false); }
    let mut chain: Vec<Id> = vec![];
    for round in 0..rounds {
        let mut done = vec![];
        for _ in 0..1 + r.n(4) {
            let els = elements(&d);
            let e = els[r.n(els.len())];
            let what = r.n(12);
            match what {
                0..=4 => { let own: Vec<_> = d.tree.element(e).unwrap().classes.iter().map(|c| c.as_str()).collect(); if !own.is_empty() && r.n(2) == 0 { let c = own[r.n(own.len())]; d.class(e, c, false); done.push(format!("-{c} {e:?}")) } else { let c = classes[r.n(classes.len())]; d.class(e, c, true); done.push(format!("+{c} {e:?}")) } }
                5 => { let (a, v) = [("data-theme", Some("dark")), ("data-theme", Some("light")), ("hidden", Some("")), ("hidden", None), ("disabled", Some("")), ("disabled", None), ("aria-expanded", Some("true")), ("open", Some("")), ("data-mode", Some("grid"))][r.n(9)]; let e = if a == "data-theme" { Id::HTML } else { e }; d.attr(e, a, v); done.push(format!("{a}={v:?} {e:?}")) }
                6 => { if d.tree[e].parent != Id::BODY { d.remove(e); done.push(format!("remove {e:?}")) } }
                7 | 8 => { let c = classes[r.n(classes.len())]; d.insert_html(e, Id::NONE, &format!("<div class='{c}'><button class='btn {c}'>x</button><span></span></div>")); done.push(format!("insert .{c} into {e:?}")) }
                9 | 10 => { let new = d.chain(e); let bit = [state::HOVER, state::ACTIVE, state::FOCUS_WITHIN][r.n(3)]; let old: Vec<Id> = chain.iter().copied().filter(|x| d.tree[*x].live && d.tree[*x].connected).collect(); for b in [state::HOVER, state::ACTIVE, state::FOCUS_WITHIN] { d.set_state(b, &old, if b == bit { &new } else { &[] }) } chain = new; done.push(format!("state {bit} {e:?}")) }
                _ => { let v = [("color", Some("red")), ("fontSize", Some("20px")), ("display", Some("none")), ("display", None), ("--x", Some("1px"))][r.n(5)]; d.inline(e, v.0, v.1); done.push(format!("style {v:?} {e:?}")) }
            }
        }
        d.style.flush(&mut d.tree, &mut d.anims);
        let a = snap(&d);
        d.style.all(&mut d.tree);
        d.style.flush(&mut d.tree, &mut d.anims);
        let b = snap(&d);
        assert_eq!(a.len(), b.len(), "round {round}: {done:?}");
        for (x, y) in a.iter().zip(&b) {
            let ok = match (&x.1, &y.1) { (Some(p), Some(q)) => p == q, (None, None) => true, _ => false };
            if !ok {
                let el = d.tree.element(x.0).map(|e| format!("{} {:?} {:?}", e.tag.as_str(), e.id, e.classes));
                let diff: Vec<_> = match (&x.1, &y.1) { (Some(p), Some(q)) => ihn_ui::css::props::Prop::ALL.iter().filter(|k| !k.same(p, q)).collect(), _ => vec![] };
                panic!("round {round}: {:?} {el:?} differs in {diff:?} (styled {} / {}) after {done:?}", x.0, x.1.is_some(), y.1.is_some());
            }
        }
    }
}
