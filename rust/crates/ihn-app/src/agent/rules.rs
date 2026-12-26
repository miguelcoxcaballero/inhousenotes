//! What the person asked it to remember for all their notebooks, one list for every account, and what goes on every
//! page of a notebook. Both stay on this device.

use super::talk::{Fit, Tint};
use crate::host::LsOp;
use crate::shell::json::Json;
use crate::testapi::json_str;
use crate::Host;
use ihn_core::jsfmt::num;

/// `[{a: account, m: [[text, question, template]…]}…]`
const LS: &str = "inhouse_agent_rules";
/// `[{d: document, s: size of the letter, i: [[text, x, y, width, height, step]…]}…]`, the one used last at the end.
const LS_EVERY: &str = "inhouse_agent_every";
const RULES: usize = 30;
const NOTEBOOKS: usize = 100;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rule {
    pub text: String,
    /// Asked when a notebook opens; empty: nothing is asked.
    pub ask: String,
    /// Only for notebooks with this paper; empty: for all.
    pub like: String,
}

/// What is written on every new page: texts with `{dd}`, `{mm}`… for the date, and their places in page units.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stamp {
    pub size: f64,
    pub texts: Vec<(String, f64, f64, Option<Fit>, Tint)>,
}

fn list(host: &mut dyn Host, key: &str) -> Vec<Json> { host.ls(LsOp::Get, key, None).and_then(|s| Json::parse(&s)).map_or(Vec::new(), |j| j.items().to_vec()) }
fn word(j: Option<&Json>) -> String { j.and_then(Json::as_str).unwrap_or("").into() }

fn accounts(host: &mut dyn Host) -> Vec<(String, Vec<Rule>)> {
    list(host, LS).iter().map(|a| {
        let rules = a.get("m").map(Json::items).unwrap_or_default().iter().map(|r| { let r = r.items(); Rule { text: word(r.first()), ask: word(r.get(1)), like: word(r.get(2)) } }).collect();
        (a.text("a").into(), rules)
    }).collect()
}

pub fn of(host: &mut dyn Host, account: &str) -> Vec<Rule> { accounts(host).into_iter().find(|a| a.0 == account).map_or(Vec::new(), |a| a.1) }

pub fn set(host: &mut dyn Host, account: &str, mut rules: Vec<Rule>) {
    let mut all = accounts(host);
    all.retain(|a| a.0 != account);
    rules.drain(..rules.len().saturating_sub(RULES));
    if !rules.is_empty() {
        all.push((account.into(), rules));
    }
    let text: Vec<String> = all.iter().map(|(a, m)| {
        let m: Vec<String> = m.iter().map(|r| format!("[{},{},{}]", json_str(&r.text), json_str(&r.ask), json_str(&r.like))).collect();
        format!("{{\"a\":{},\"m\":[{}]}}", json_str(a), m.join(","))
    }).collect();
    host.ls(LsOp::Set, LS, Some(&format!("[{}]", text.join(","))));
}

fn stamps(host: &mut dyn Host) -> Vec<(String, Stamp)> {
    let n = |j: Option<&Json>| j.and_then(Json::as_f64).unwrap_or(0.0);
    list(host, LS_EVERY).iter().map(|d| {
        let texts = d.get("i").map(Json::items).unwrap_or_default().iter().map(|t| { let t = t.items(); (word(t.first()), n(t.get(1)), n(t.get(2)), t.get(4).and_then(Json::as_f64).map(|h| Fit { w: n(t.get(3)), h, step: n(t.get(5)) }), t.get(6).and_then(Json::as_f64).map(|c| c as u32)) }).collect();
        (d.text("d").into(), Stamp { size: n(d.get("s")).clamp(6.0, 20.0), texts })
    }).collect()
}

pub fn every(host: &mut dyn Host, doc: &str) -> Option<Stamp> { stamps(host).into_iter().find(|s| s.0 == doc).map(|s| s.1) }

pub fn set_every(host: &mut dyn Host, doc: &str, stamp: Option<Stamp>) {
    let mut all = stamps(host);
    all.retain(|s| s.0 != doc);
    if let Some(s) = stamp.filter(|s| !s.texts.is_empty() && !doc.is_empty()) {
        all.push((doc.into(), s));
    }
    all.drain(..all.len().saturating_sub(NOTEBOOKS));
    let text: Vec<String> = all.iter().map(|(d, s)| {
        let i: Vec<String> = s.texts.iter().map(|t| format!("[{},{},{}{}{}]", json_str(&t.0), num(t.1), num(t.2), t.3.map_or(if t.4.is_some() { ",null,null,null".into() } else { String::new() }, |f| format!(",{},{},{}", num(f.w), num(f.h), num(f.step))), t.4.map_or(String::new(), |c| format!(",{c}")))).collect();
        format!("{{\"d\":{},\"s\":{},\"i\":[{}]}}", json_str(d), num(s.size), i.join(","))
    }).collect();
    host.ls(LsOp::Set, LS_EVERY, Some(&format!("[{}]", text.join(","))));
}

/// Puts the date in a text.
pub fn dated(text: &str, (y, m, d): (i64, i64, i64)) -> String {
    [("{yyyy}", format!("{y}")), ("{yy}", format!("{:02}", y % 100)), ("{mm}", format!("{m:02}")), ("{m}", m.to_string()), ("{dd}", format!("{d:02}")), ("{d}", d.to_string())]
        .iter().fold(text.to_string(), |t, (from, to)| t.replace(from, to))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::FakeHost;

    #[test]
    fn every_account_has_its_own_memory() {
        let mut h = FakeHost::default();
        let r = |t: &str| Rule { text: t.into(), ask: "¿La fecha \"como siempre\"?".into(), like: "Default".into() };
        set(&mut h, "ana", vec![r("fecha"), r("letra pequeña")]);
        set(&mut h, "luis", (0..40).map(|i| r(&i.to_string())).collect());
        assert_eq!(of(&mut h, "ana"), [r("fecha"), r("letra pequeña")]);
        assert_eq!((of(&mut h, "luis").len(), of(&mut h, "luis")[0].text.as_str()), (30, "10"));
        set(&mut h, "ana", Vec::new());
        assert!(of(&mut h, "ana").is_empty() && of(&mut h, "").is_empty());
    }

    #[test]
    fn what_goes_on_every_page() {
        let mut h = FakeHost::default();
        let s = Stamp { size: 9.5, texts: vec![("{dd}/{mm}/{yyyy} Física".into(), 60.0, 1080.5, None, Some(0xe81010)), ("{dd}".into(), 1.0, 2.0, Some(Fit { w: 30.0, h: 19.0, step: 15.0 }), None)] };
        set_every(&mut h, "d", Some(s.clone()));
        assert_eq!((every(&mut h, "d"), every(&mut h, "e")), (Some(s), None));
        set_every(&mut h, "d", None);
        assert_eq!(every(&mut h, "d"), None);
        assert_eq!(dated("{dd}/{mm}/{yyyy} {d}.{m}.{yy} Física", (2026, 3, 7)), "07/03/2026 7.3.26 Física");
    }
}
