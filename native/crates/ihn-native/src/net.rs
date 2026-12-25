//! HTTP over `Platform::request` (family 3.3, `host/fetch.js`): redirects, the total deadline and aborts live here, the
//! bytes and the idle timeout in the platform.

use crate::blob::{Blob, BlobFile};
use crate::host::Core;
use crate::platform::{self, http, op, status};
use ihn_core::codec::Reader;
use std::collections::HashMap;
use std::path::PathBuf;

/// `fetch` flags (`shell/fx.rs`).
const KEEPALIVE: u32 = 1;
const BLOB: u32 = 2;
const NO_STORE: u32 = 4;
const HEAD_ONLY: u32 = 16;
const PARTS: u32 = 32;
const MAX_HOPS: u32 = 20;

/// Failure statuses of a fetch.
const FAILED: i32 = -1;
const NO_HEADERS: i32 = -2;
const ABORTED: i32 = -3;
const NO_BODY: i32 = -5;

pub struct Request {
    pub method: String,
    pub url: String,
    /// `"name: value\n"…`
    pub headers: String,
    pub flags: u32,
    /// Total time in ms, 0 = none.
    pub deadline: f64,
    /// Longest wait for body bytes in ms, 0 = none.
    pub idle: f64,
    pub body: Option<Blob>,
}

pub enum Outcome {
    /// Status, headers, body.
    Response(i32, String, Blob),
    Failed(i32, String),
}

struct Call {
    request: Request,
    /// The platform's request id.
    pid: u32,
    out: Option<PathBuf>,
    in_body: bool,
    hops: u32,
    timer: Option<(u64, u64)>,
    then: Box<dyn FnOnce(&mut Core, Outcome)>,
}

#[derive(Default)]
pub struct Net {
    calls: HashMap<u64, Call>,
    /// App request → call.
    apps: HashMap<u32, u64>,
    /// Platform request → call.
    pids: HashMap<u32, u64>,
}

impl Net {
    /// Platform requests to give up when the engine goes away (`keepalive` ones go on).
    pub fn pending(&self) -> Vec<u32> { self.calls.values().filter(|c| c.request.flags & KEEPALIVE == 0).map(|c| c.pid).collect() }
}

/// `(scheme://host:port, path…)`.
fn split(url: &str) -> Option<(&str, &str)> {
    let start = url.find("://")? + 3;
    let end = url[start..].find(['/', '?', '#']).map_or(url.len(), |i| start + i);
    Some((&url[..end], &url[end..]))
}

/// A `Location` relative to the URL it came from.
pub(crate) fn resolve(base: &str, to: &str) -> Option<String> {
    let to = to.trim();
    if to.split_once(':').is_some_and(|(s, _)| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b))) {
        return Some(to.into());
    }
    let (origin, path) = split(base)?;
    if let Some(rest) = to.strip_prefix("//") {
        return Some(format!("{}//{rest}", &origin[..origin.find("//")?]));
    }
    let path = path.split(['?', '#']).next().unwrap_or("");
    Some(match to.chars().next() {
        None => base.into(),
        Some('/') => format!("{origin}{to}"),
        Some('?') => format!("{origin}{path}{to}"),
        Some('#') => format!("{}{to}", base.split('#').next().unwrap_or(base)),
        _ => format!("{origin}{}/{to}", path.rsplit_once('/').map_or("", |p| p.0)),
    })
}

pub(crate) fn header<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head.lines().filter_map(|l| l.split_once(':')).find(|(n, _)| n.trim().eq_ignore_ascii_case(name)).map(|(_, v)| v.trim())
}

fn without(head: &str, names: &[&str]) -> String {
    head.split_inclusive('\n').filter(|l| !names.iter().any(|n| l.split(':').next().is_some_and(|h| h.trim().eq_ignore_ascii_case(n)))).collect()
}

impl Core {
    /// Starts a request; `then` runs once, never inside this call.
    pub fn http(&mut self, request: Request, then: impl FnOnce(&mut Core, Outcome) + 'static) -> u64 {
        let id = self.number();
        let timer = (request.deadline > 0.0).then(|| {
            self.after(request.deadline, move |core| {
                let in_body = core.net.calls.get(&id).is_some_and(|c| c.in_body);
                let (code, text) = if in_body { (NO_BODY, "The body took too long") } else { (NO_HEADERS, "The request timed out") };
                core.http_stop(id, code, text);
            })
        });
        self.net.calls.insert(id, Call { request, pid: 0, out: None, in_body: false, hops: 0, timer, then: Box::new(then) });
        self.http_send(id);
        id
    }

    fn http_send(&mut self, id: u64) {
        let Some(call) = self.net.calls.get_mut(&id) else { return };
        let r = &call.request;
        call.in_body = false;
        call.out = (r.flags & BLOB != 0 && r.flags & HEAD_ONLY == 0).then(|| self.shared.temp.path());
        let mut flags = 0;
        if r.flags & NO_STORE != 0 {
            flags |= http::NO_STORE;
        }
        if r.flags & HEAD_ONLY != 0 {
            flags |= http::HEAD_ONLY;
        }
        if r.flags & PARTS != 0 {
            flags |= http::PARTS;
        }
        let args = platform::http(&r.method, &r.url, &r.headers, flags, r.idle, r.body.as_ref(), call.out.as_deref());
        let pid = self.ask(op::HTTP, args, move |core, status, data| core.http_answer(id, status, data));
        if let Some(call) = self.net.calls.get_mut(&id) {
            call.pid = pid;
            self.net.pids.insert(pid, id);
        }
    }

    pub(crate) fn http_headers(&mut self, pid: u32) {
        if let Some(call) = self.net.pids.get(&pid).and_then(|id| self.net.calls.get_mut(id)) {
            call.in_body = true;
        }
    }

    /// Bytes of a body that goes on (`fetch_flag::PARTS`).
    pub(crate) fn http_part(&mut self, pid: u32, data: &[u8]) {
        let app = self.net.pids.get(&pid).and_then(|id| self.net.apps.iter().find(|a| a.1 == id)).map(|a| *a.0);
        if let Some(req) = app {
            self.io(req, 1, 0, data);
        }
    }

    fn http_answer(&mut self, id: u64, code: i32, data: Vec<u8>) {
        let Some(call) = self.net.calls.get_mut(&id) else { return };
        self.net.pids.remove(&call.pid);
        if code < 100 {
            if let Some(out) = call.out.take() {
                let _ = std::fs::remove_file(out);
            }
            let status = if code == status::IDLE { NO_BODY } else { FAILED };
            let text = String::from_utf8_lossy(&data).into_owned();
            return self.http_finish(id, Outcome::Failed(status, if text.is_empty() { "The network request failed".into() } else { text }));
        }
        let mut r = Reader::new(&data);
        let head = r.str().unwrap_or("").to_string();
        let mime = header(&head, "content-type").unwrap_or("");
        let body = match call.out.take() {
            Some(out) => {
                let size = r.f64().unwrap_or(0.0) as u64;
                Blob::file(BlobFile::temp(out), size, mime)
            }
            None => Blob::mem(r.buf.to_vec(), mime),
        };
        if let (301 | 302 | 303 | 307 | 308, Some(to)) = (code, header(&head, "location")) {
            let request = &mut call.request;
            let next = resolve(&request.url, to).filter(|u| u.starts_with("https://") || (u.starts_with("http://") && !request.url.starts_with("https://")));
            let Some(next) = next.filter(|_| call.hops < MAX_HOPS) else {
                return self.http_finish(id, Outcome::Failed(FAILED, "The redirect cannot be followed".into()));
            };
            call.hops += 1;
            let method = request.method.to_ascii_uppercase();
            if (code == 303 && method != "GET" && method != "HEAD") || (matches!(code, 301 | 302) && method == "POST") {
                request.method = "GET".into();
                request.body = None;
                request.headers = without(&request.headers, &["content-type", "content-length", "content-encoding", "content-language", "content-location", "content-range"]);
            }
            if split(&next).map(|s| s.0) != split(&request.url).map(|s| s.0) {
                request.headers = without(&request.headers, &["authorization", "cookie"]);
            }
            request.url = next;
            return self.http_send(id);
        }
        self.http_finish(id, Outcome::Response(code, head, body));
    }

    fn http_finish(&mut self, id: u64, outcome: Outcome) {
        let Some(call) = self.net.calls.remove(&id) else { return };
        if let Some(t) = call.timer {
            self.forget(t);
        }
        (call.then)(self, outcome);
    }

    /// Ends a call from this side.
    pub fn http_stop(&mut self, id: u64, code: i32, text: &str) {
        let Some(call) = self.net.calls.get(&id) else { return };
        let pid = call.pid;
        self.net.pids.remove(&pid);
        self.cancel(pid);
        // The platform deletes its unfinished file; a finished one whose answer is on its way goes with this.
        if let Some(out) = self.net.calls.get_mut(&id).and_then(|c| c.out.take()) {
            self.after(2000.0, move |_| drop(std::fs::remove_file(out)));
        }
        self.http_finish(id, Outcome::Failed(code, text.into()));
    }

    // ---- the ABI ----

    /// `0x30`.
    pub(crate) fn fetch(&mut self, r: &mut Reader) -> Option<()> {
        let req = r.u32()?;
        let (method, url, headers) = (r.str()?.to_string(), r.str()?.to_string(), r.str()?.to_string());
        let (flags, deadline, idle) = (r.u32()?, r.f64()?, r.f64()?);
        let body = match self.source(r)? {
            Source::None => None,
            Source::Some(b) => Some(b),
            Source::Missing => {
                self.fail(req, "Missing upload data");
                return Some(());
            }
        };
        let id = self.http(Request { method, url, headers, flags, deadline, idle, body }, move |core, outcome| {
            core.net.apps.remove(&req);
            let (code, head, body) = match outcome {
                Outcome::Failed(code, text) => return core.io(req, code, 0, text.as_bytes()),
                Outcome::Response(code, head, body) => (code, head, body),
            };
            let mut w = ihn_core::codec::Writer { buf: Vec::with_capacity(16 + head.len()) };
            w.str(&head);
            if flags & BLOB != 0 {
                w.f64(body.len() as f64);
                let obj = core.objs.hold(crate::blob::Obj::Blob(body));
                return core.io(req, code, obj, &w.buf);
            }
            match body.as_mem() {
                Some(b) => w.raw(b),
                None => return core.fail(req, "The body is not in memory"),
            }
            core.io(req, code, 0, &w.buf);
        });
        // `then` never ran yet: failures come back through the platform.
        if self.net.calls.contains_key(&id) {
            self.net.apps.insert(req, id);
        }
        Some(())
    }

    /// `0x31`.
    pub(crate) fn fetch_abort(&mut self, req: u32) {
        if let Some(id) = self.net.apps.get(&req) {
            self.http_stop(*id, ABORTED, "The request was aborted");
        }
    }

    /// A byte source: `u8 kind` 0 none, 1 inline bytes, 2 `u32 blob, f64 start, f64 end` (end < 0: to the end).
    pub(crate) fn source(&self, r: &mut Reader) -> Option<Source> {
        Some(match r.u8()? {
            1 => Source::Some(Blob::mem(r.bytes()?.to_vec(), "")),
            2 => {
                let (blob, start, end) = (r.u32()?, r.f64()?, r.f64()?);
                match self.objs.blob(blob) {
                    Some(b) if start > 0.0 || end >= 0.0 => Source::Some(b.slice(start, end)),
                    Some(b) => Source::Some(b.clone()),
                    None => Source::Missing,
                }
            }
            _ => Source::None,
        })
    }
}

pub(crate) enum Source {
    None,
    Some(Blob),
    Missing,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locations_resolve_like_urls() {
        let base = "https://www.googleapis.com/drive/v3/files?x=1#f";
        for (to, want) in [
            ("https://a.example/b", "https://a.example/b"),
            ("//b.example/c?d", "https://b.example/c?d"),
            ("/up", "https://www.googleapis.com/up"),
            ("other?y", "https://www.googleapis.com/drive/v3/other?y"),
            ("?z", "https://www.googleapis.com/drive/v3/files?z"),
        ] {
            assert_eq!(resolve(base, to).as_deref(), Some(want));
        }
        assert_eq!(resolve("https://h", "x").as_deref(), Some("https://h/x"));
        assert_eq!(without("A: 1\nAuthorization: s\nb: 2\n", &["authorization"]), "A: 1\nb: 2\n");
        assert_eq!(header("content-type: a/b\nLocation: x:y\n", "location"), Some("x:y"));
    }
}
