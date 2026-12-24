//! What was said on each notebook, so that the companion goes on where they left it, also after closing it. It
//! stays on this device, apart from the document, and goes with the connection to the model.

use crate::host::LsOp;
use crate::shell::json::Json;
use crate::testapi::json_str;
use crate::Host;

/// `localStorage`: `[{d: document, a: [page, last answer as it was sent], t: [[page, read, answer]…]}…]`, the one used last at the end.
const LS: &str = "inhouse_agent_past";
const NOTEBOOKS: usize = 20;
const TURNS: usize = 30;
/// The last answer is kept whole, unless it is longer than this.
const ANSWER: usize = 4000;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Turn {
    /// The id of the page, as text.
    pub page: String,
    pub read: String,
    pub said: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Past {
    doc: String,
    pub turns: Vec<Turn>,
    /// The page of the last answer and that answer as the model wrote it.
    pub last: (String, String),
}

fn all(host: &mut dyn Host) -> Vec<Past> {
    let Some(j) = host.ls(LsOp::Get, LS, None).and_then(|s| Json::parse(&s)) else { return Vec::new() };
    let word = |j: Option<&Json>| j.and_then(Json::as_str).unwrap_or("").to_string();
    j.items().iter().map(|n| {
        let list = |key| n.get(key).map(Json::items).unwrap_or_default();
        let a = list("a");
        Past {
            doc: n.text("d").into(),
            last: (word(a.first()), word(a.get(1))),
            turns: list("t").iter().map(|t| { let t = t.items(); Turn { page: word(t.first()), read: word(t.get(1)), said: word(t.get(2)) } }).collect(),
        }
    }).collect()
}

pub fn of(host: &mut dyn Host, doc: &str) -> Past { all(host).into_iter().find(|p| p.doc == doc).unwrap_or_default() }

/// Remembers a turn of the notebook `doc`. `raw`: the answer as the model wrote it.
pub fn add(host: &mut dyn Host, doc: &str, turn: Turn, raw: &str) {
    if doc.is_empty() {
        return;
    }
    let mut every = all(host);
    let mut p = every.iter().position(|p| p.doc == doc).map(|i| every.remove(i)).unwrap_or_default();
    p.doc = doc.into();
    p.last = (turn.page.clone(), if raw.len() > ANSWER { String::new() } else { raw.trim().into() });
    p.turns.push(turn);
    p.turns.drain(..p.turns.len().saturating_sub(TURNS));
    every.push(p);
    every.drain(..every.len().saturating_sub(NOTEBOOKS));
    let text: Vec<String> = every.iter().map(|p| {
        let turns: Vec<String> = p.turns.iter().map(|t| format!("[{},{},{}]", json_str(&t.page), json_str(&t.read), json_str(&t.said))).collect();
        format!("{{\"d\":{},\"a\":[{},{}],\"t\":[{}]}}", json_str(&p.doc), json_str(&p.last.0), json_str(&p.last.1), turns.join(","))
    }).collect();
    host.ls(LsOp::Set, LS, Some(&format!("[{}]", text.join(","))));
}

pub fn forget(host: &mut dyn Host) { host.ls(LsOp::Remove, LS, None); }

impl Past {
    /// The turns worth telling, oldest first: the last ten, and the last ten of this page.
    pub fn relevant(&self, page: &str) -> impl Iterator<Item = &Turn> {
        let recent = self.turns.len().saturating_sub(10);
        let here: Vec<usize> = self.turns.iter().enumerate().filter(|t| t.1.page == page).map(|t| t.0).collect();
        let first = here[here.len().saturating_sub(10)..].to_vec();
        self.turns.iter().enumerate().filter(move |(i, _)| *i >= recent || first.contains(i)).map(|t| t.1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::FakeHost;

    fn turn(page: &str, read: &str) -> Turn { Turn { page: page.into(), read: read.into(), said: "\"sí\"\n".into() } }

    #[test]
    fn every_notebook_has_its_own_past_and_the_oldest_go() {
        let mut h = FakeHost::default();
        assert_eq!(of(&mut h, "a"), Past::default());
        add(&mut h, "", turn("p", "x"), "{}");
        for i in 0..40 {
            add(&mut h, "a", turn(if i < 5 { "p1" } else { "p2" }, &i.to_string()), "{\"items\":[]}");
        }
        add(&mut h, "b", turn("q", "b"), &"x".repeat(ANSWER + 1));
        let a = of(&mut h, "a");
        assert_eq!((a.turns.len(), a.turns[0].read.as_str(), a.turns[29].said.as_str()), (30, "10", "\"sí\"\n"));
        assert_eq!(a.last, ("p2".into(), "{\"items\":[]}".into()));
        assert_eq!(of(&mut h, "b").last, ("q".into(), String::new()));
        for i in 0..NOTEBOOKS {
            add(&mut h, &format!("n{i}"), turn("p", "x"), "");
        }
        assert_eq!((of(&mut h, "a").turns.len(), of(&mut h, "n0").turns.len()), (0, 1));
        forget(&mut h);
        assert_eq!(of(&mut h, "n0"), Past::default());
    }

    #[test]
    fn what_happened_on_this_page_is_told_even_if_it_is_old() {
        let p = Past { turns: (0..30).map(|i| turn(if i < 3 { "p1" } else { "p2" }, &i.to_string())).collect(), ..Past::default() };
        let told: Vec<&str> = p.relevant("p1").map(|t| t.read.as_str()).collect();
        assert_eq!((told.len(), &told[..4]), (13, &["0", "1", "2", "20"][..]));
        assert_eq!(p.relevant("p2").count(), 10);
    }
}
