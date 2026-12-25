//! The connection to their model, kept in their own Google account: signing in again, reinstalling or another device
//! brings the key back. It lives in the `appProperties` of an empty file of theirs, which Drive shows to this app alone.
//! Never in the sync folder: that one is shared by link.

use crate::drive::client::{self, Body, Req};
use crate::host::LsOp;
use crate::shell::{fx::{self, Response}, json::Json};
use crate::testapi::json_str;
use crate::{auth, tag, App, Event, Host, Mod};

/// Set while the account does not have the last change yet.
const LS: &str = "inhouse_agent_unsaved";
pub const T_LOOK: u32 = tag(Mod::Agent, 44);
/// After the first screen of Home.
const LATER: f64 = 1500.0;
const FILES: &str = "https://www.googleapis.com/drive/v3/files";
const NAME: &str = "Inhouse Notes – AI connection";
const MARK: &str = "inhouseAgent";
/// Drive takes 124 bytes for a property and its name, and 30 of them.
const PART: usize = 110;
const PARTS: usize = 12;

#[derive(Default, PartialEq)]
enum Step {
    #[default]
    Idle,
    Find,
    Write,
    /// Files that still hold a connection they have ended.
    Forget(Vec<String>),
}

#[derive(Default)]
pub struct State {
    step: Step,
    req: u32,
    /// The account has answered in this session.
    known: bool,
    /// Something changed while a request was on its way.
    again: bool,
}

/// The parts of `text` as properties; parts that are not needed (any more) go.
fn parts(text: &str, new: bool) -> Option<String> {
    let mut out = format!("\"{MARK}\":\"1\"");
    let mut rest = text;
    for i in 0..PARTS {
        let mut n = rest.len().min(PART);
        while !rest.is_char_boundary(n) { n -= 1 }
        let (part, after) = rest.split_at(n);
        rest = after;
        if !part.is_empty() { out += &format!(",\"k{i}\":{}", json_str(part)) } else if !new { out += &format!(",\"k{i}\":null") }
    }
    rest.is_empty().then_some(out)
}
fn whole(props: &Json) -> String { (0..PARTS).map_while(|i| props.get(&format!("k{i}")).and_then(Json::as_str)).collect() }

/// They connected, chose another model or ended the connection.
pub fn changed(app: &mut App, host: &mut dyn Host) {
    host.ls(LsOp::Set, LS, Some("1"));
    look(app, host);
}

/// There is an account: soon.
pub fn soon(app: &mut App, host: &mut dyn Host) {
    let st = &app.st.agent.vault;
    if !st.known && st.step == Step::Idle && auth::token(app).is_some() {
        app.sched.timer(host.out(), T_LOOK, LATER);
    }
}

pub fn look(app: &mut App, host: &mut dyn Host) {
    if app.st.agent.vault.step != Step::Idle {
        app.st.agent.vault.again = true;
        return;
    }
    if auth::token(app).is_none() || auth::signed_out(app) {
        return; // `soon` follows the sign-in
    }
    // Only files of their own: somebody else's could bring somebody else's key.
    let q = format!("appProperties has {{ key='{MARK}' and value='1' }} and 'me' in owners and trashed=false");
    let url = format!("{FILES}?q={}&orderBy=modifiedTime desc&pageSize=10&fields=files(id,appProperties)", fx::url_encode(&q));
    ask(app, host, Req { headers: "Cache-Control: no-cache\n".into(), timeout_ms: 30_000.0, ..Req::get(&url) }, Step::Find);
}

fn ask(app: &mut App, host: &mut dyn Host, req: Req, step: Step) {
    let req = client::request(app, host, Mod::Agent, req);
    let st = &mut app.st.agent.vault;
    (st.step, st.req) = (step, req);
}
fn put(app: &mut App, host: &mut dyn Host, id: Option<&str>, meta: String, step: Step) {
    let (method, url) = match id { Some(id) => ("PATCH", format!("{FILES}/{}?fields=id", fx::url_encode(id))), None => ("POST", format!("{FILES}?fields=id")) };
    ask(app, host, Req { method, url, headers: "Content-Type: application/json\n".into(), body: Body::Bytes(meta.into_bytes()), timeout_ms: 30_000.0, ..Req::default() }, step);
}

fn forget(app: &mut App, host: &mut dyn Host, mut ids: Vec<String>) {
    let Some(id) = ids.pop() else { return done(app, host) };
    let props = parts("", false).unwrap_or_default().replace("\"1\"", "null");
    put(app, host, Some(&id), format!("{{\"trashed\":true,\"appProperties\":{{{props}}}}}"), Step::Forget(ids));
}

/// The account has what this device has.
fn done(app: &mut App, host: &mut dyn Host) {
    let st = &mut app.st.agent.vault;
    st.step = Step::Idle;
    st.known = true;
    if std::mem::take(&mut st.again) {
        return look(app, host);
    }
    host.ls(LsOp::Remove, LS, None);
}

pub fn io(app: &mut App, host: &mut dyn Host, io: &crate::Io) -> bool {
    let st = &mut app.st.agent.vault;
    if st.step == Step::Idle || st.req != io.req {
        return false;
    }
    let step = std::mem::take(&mut st.step);
    if !(200..300).contains(&io.status) {
        // The mark stays: the next sign-in or start tries again.
        if std::mem::take(&mut st.again) { look(app, host) }
        return true;
    }
    match step {
        Step::Idle => {}
        Step::Write => done(app, host),
        Step::Forget(ids) => forget(app, host, ids),
        Step::Find => {
            let json = Json::parse(Response::parse(io.data).text()).unwrap_or(Json::Null);
            let files = json.get("files").map_or(&[][..], Json::items);
            let first = files.first().map(|f| (f.text("id").to_string(), f.get("appProperties").map(whole).unwrap_or_default()));
            let unsaved = host.ls(LsOp::Get, LS, None).is_some();
            match (app.st.agent.link.as_ref().map(super::link_text), first) {
                (None, Some(_)) if unsaved => forget(app, host, files.iter().map(|f| f.text("id").into()).collect()),
                (None, Some((_, text))) => {
                    done(app, host);
                    super::restore(app, host, &text);
                }
                (Some(text), file) if unsaved || file.is_none() => match parts(&text, file.is_none()) {
                    None => done(app, host),
                    Some(p) if file.is_none() => put(app, host, None, format!("{{\"name\":{},\"mimeType\":\"application/json\",\"appProperties\":{{{p}}}}}", json_str(NAME)), Step::Write),
                    Some(p) => put(app, host, file.as_ref().map(|f| &f.0[..]), format!("{{\"appProperties\":{{{p}}}}}"), Step::Write),
                },
                _ => done(app, host),
            }
        }
    }
    true
}

/// Signed out: the account keeps its copy, this device nothing.
pub fn leave(app: &mut App, host: &mut dyn Host) {
    let st = std::mem::take(&mut app.st.agent.vault);
    if st.step != Step::Idle { client::abort(app, host, st.req) }
    app.sched.clear(host.out(), T_LOOK);
    host.ls(LsOp::Remove, LS, None);
}

/// Does the account have to be asked about this event? Decided without the code above, which arrives after the start.
#[inline]
pub fn wakes(app: &App, event: &Event) -> bool { matches!(event, Event::Msg(m) if m.chan == crate::shell::sig::AUTH) && !app.st.agent.vault.known && auth::token(app).is_some() }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_connection_fits_in_properties_and_comes_back() {
        let text = format!("{{\"key\":\"sk-{}\",\"name\":\"Visión – ñ 模型\"}}", "a1".repeat(120));
        let p = parts(&text, true).unwrap();
        let json = Json::parse(&format!("{{{p}}}")).unwrap();
        assert_eq!((whole(&json), json.text(MARK)), (text.clone(), "1"));
        for i in 0..PARTS { assert!(json.get(&format!("k{i}")).and_then(Json::as_str).is_none_or(|v| v.len() + 3 <= 124)); }
        // A shorter one leaves nothing of the longer.
        assert!(parts("x", false).unwrap().ends_with("\"k11\":null") && !parts("x", true).unwrap().contains("null"));
        assert_eq!(parts(&"x".repeat(PART * PARTS + 1), true), None);
    }
}
