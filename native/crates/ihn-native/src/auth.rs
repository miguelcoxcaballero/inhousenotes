//! Google sign-in: the native branch of `vendor/inhouse-services-updater/auth/google-oauth.js` (authorization code with
//! PKCE through the system browser, refresh, shared grant, sign-out), over the same localStorage keys, so an updated
//! app stays signed in. Change the canonical script first; this follows it.

use crate::host::Core;
use crate::net::{Outcome, Request};
use crate::platform::{op, status, Args};
use ihn_app::abi::chan;
use ihn_app::LsOp;
use ihn_core::codec::b64_encode;
use serde_json::{Map, Value};

const ENDPOINT: &str = "https://oauth2.googleapis.com/token";
const AUTH: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const ABOUT: &str = "https://www.googleapis.com/drive/v3/about?fields=user(emailAddress)";
const TTL: f64 = 10.0 * 60.0 * 1000.0;
/// How long an answer of the shared-grant provider may take.
const PROVIDER_MS: f64 = 3000.0;
const TOKEN_MS: f64 = 20_000.0;

const CLIENT: &str = "435784295430-9ta7t92s33r25bamvrnbmgt65iihqpfo.apps.googleusercontent.com";
const REDIRECT: &str = "com.local.inhousenotes:/oauth2redirect";
const SCOPE: &str = "https://www.googleapis.com/auth/drive";
const KEY: &str = "inhouse-notes-oauth-v1";
const TRANSACTION: &str = "inhouse-notes-oauth-v1:transaction";
const SIGNED_OUT: &str = "inhouse-notes-oauth-v1:signed-out";
const REFRESH: &str = "drive-refresh-token-v1";
const HINT: &str = "drive-hint-email";
/// `Platform` secret with the grant the Inhouse apps share.
const SHARED: &str = "google-session";

type Session = Map<String, Value>;
/// A failed sign-in: the status for the app, the message, Google's error code.
type Failure = (i32, String, String);
type Outcome2 = Result<Session, Failure>;
type Then = Box<dyn FnOnce(&mut Core, Outcome2)>;

fn failure(text: &str) -> Failure { (status::FAILED, text.into(), String::new()) }
fn cancelled() -> Failure { failure("Google sign-in was cancelled") }

#[derive(Default)]
pub struct Auth {
    generation: u64,
    signed_out: bool,
    restored: bool,
    /// Requests that wait for the shared grant to be read: `(request, interactive)`.
    restoring: Option<Vec<(u32, bool)>>,
    /// Requests that share the sign-in or refresh under way.
    flight: Option<Vec<u32>>,
    /// The browser is open; answers the flight when the redirect comes back.
    pending: Option<(u64, (u64, u64))>,
    exchanging: bool,
}

/// `application/x-www-form-urlencoded`.
fn form(fields: &[(&str, &str)]) -> String {
    let mut out = String::new();
    for (k, v) in fields {
        if !out.is_empty() {
            out.push('&');
        }
        for (i, part) in [k, v].iter().enumerate() {
            if i == 1 {
                out.push('=');
            }
            for b in part.bytes() {
                match b {
                    b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'*' | b'-' | b'.' | b'_' => out.push(b as char),
                    b' ' => out.push('+'),
                    _ => out.push_str(&format!("%{b:02X}")),
                }
            }
        }
    }
    out
}

/// `new URLSearchParams(query)`.
pub(crate) fn query(q: &str) -> Vec<(String, String)> {
    fn text(s: &str) -> String {
        let b = s.as_bytes();
        let (mut out, mut i) = (Vec::with_capacity(b.len()), 0);
        while i < b.len() {
            let hex = |i: usize| b.get(i).and_then(|c| (*c as char).to_digit(16));
            match b[i] {
                b'+' => out.push(b' '),
                b'%' => match (hex(i + 1), hex(i + 2)) {
                    (Some(h), Some(l)) => {
                        out.push((h * 16 + l) as u8);
                        i += 2;
                    }
                    _ => out.push(b'%'),
                },
                c => out.push(c),
            }
            i += 1;
        }
        String::from_utf8_lossy(&out).into_owned()
    }
    let q = q.strip_prefix(['?', '#']).unwrap_or(q);
    q.split('&').filter(|p| !p.is_empty()).map(|p| p.split_once('=').unwrap_or((p, ""))).map(|(k, v)| (text(k), text(v))).collect()
}

/// Whether the granted scopes cover the ones this app needs.
fn accepts(scope: &str) -> bool { scope.split_whitespace().any(|s| s == SCOPE) }

fn field<'a>(s: &'a Session, name: &str) -> &'a str { s.get(name).and_then(Value::as_str).unwrap_or("") }
fn number(v: Option<&Value>) -> Option<f64> {
    match v? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

impl Core {
    fn get(&mut self, key: &str) -> Option<String> { self.ls(LsOp::Get, key, None) }
    fn set(&mut self, key: &str, value: &str) { self.ls(LsOp::Set, key, Some(value)); }
    fn remove(&mut self, key: &str) { self.ls(LsOp::Remove, key, None); }
    fn json(&mut self, key: &str) -> Option<Session> {
        match serde_json::from_str(&self.get(key)?) {
            Ok(Value::Object(o)) => Some(o),
            _ => None,
        }
    }
    fn put_session(&mut self, s: &Session) {
        let text = serde_json::to_string(s).unwrap_or_default();
        self.set(KEY, &text);
    }
    fn share_grant(&mut self, s: Option<&Session>) {
        let args = match s {
            Some(s) => Args::new().u8(1).str(SHARED).str(&serde_json::to_string(s).unwrap_or_default()),
            None => Args::new().u8(2).str(SHARED).str(""),
        };
        self.tell(op::SECRET, args);
    }

    /// `auth.request(interactive)` for the app request `req`.
    pub(crate) fn auth_request(&mut self, req: u32, interactive: bool) {
        let out = self.get(SIGNED_OUT).as_deref() == Some("1");
        if !self.auth.restored && !out {
            if let Some(waiting) = &mut self.auth.restoring {
                return waiting.push((req, interactive));
            }
            self.auth.restoring = Some(vec![(req, interactive)]);
            let version = self.auth.generation;
            let timeout = self.after(PROVIDER_MS, move |core| core.grant_read(version, None));
            self.ask(op::SECRET, Args::new().u8(0).str(SHARED).str(""), move |core, code, data| {
                core.forget(timeout);
                core.grant_read(version, if code == 0 { serde_json::from_slice(&data).ok() } else { None });
            });
            return;
        }
        if out {
            self.auth.signed_out = true;
        }
        if self.auth.signed_out && !interactive {
            return self.auth_answer(req, &Err(cancelled()));
        }
        if interactive {
            self.auth.signed_out = false;
            self.remove(SIGNED_OUT);
        }
        if let Some(session) = self.json(KEY) {
            if number(session.get("expiresAt")).is_some_and(|t| t > crate::clock::wall_ms() + 60_000.0) && accepts(field(&session, "scope")) {
                return self.auth_answer(req, &Ok(session));
            }
        }
        if let Some(flight) = &mut self.auth.flight {
            return flight.push(req);
        }
        self.auth.flight = Some(vec![req]);
        self.sign_in(interactive, self.auth.generation);
    }

    /// The shared grant arrived (or not): it is only used by an app that has none, never to change its account.
    fn grant_read(&mut self, version: u64, session: Option<Value>) {
        let Some(waiting) = self.auth.restoring.take() else { return };
        self.auth.restored = true;
        if version != self.auth.generation || self.auth.signed_out {
            return waiting.into_iter().for_each(|(req, _)| self.auth_answer(req, &Err(cancelled())));
        }
        if let Some(Value::Object(s)) = session {
            if self.json(KEY).is_none() && self.get(REFRESH).unwrap_or_default().is_empty() {
                self.put_session(&s);
            }
        }
        waiting.into_iter().for_each(|(req, interactive)| self.auth_request(req, interactive));
    }

    fn auth_answer(&mut self, req: u32, result: &Outcome2) {
        match result {
            Ok(s) => {
                let text = serde_json::to_string(s).unwrap_or_default();
                self.io(req, 0, 0, text.as_bytes());
            }
            Err(e) => self.io(req, e.0, 0, e.1.as_bytes()),
        }
    }

    /// Ends the flight of `version`.
    fn land(&mut self, version: u64, result: Outcome2) {
        if version != self.auth.generation {
            return;
        }
        for req in self.auth.flight.take().unwrap_or_default() {
            self.auth_answer(req, &result);
        }
    }

    fn sign_in(&mut self, interactive: bool, version: u64) {
        let previous = self.json(KEY);
        let refresh = match &previous {
            Some(p) => field(p, "refresh_token").to_string(),
            None => self.get(REFRESH).unwrap_or_default(),
        };
        let scope = previous.as_ref().map(|p| field(p, "scope").to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| SCOPE.into());
        if !refresh.is_empty() && accepts(&scope) {
            let client = previous.as_ref().map(|p| field(p, "client_id").to_string()).filter(|c| !c.is_empty()).unwrap_or_else(|| CLIENT.into());
            let body = form(&[("client_id", &client), ("grant_type", "refresh_token"), ("refresh_token", &refresh)]);
            let previous = previous.unwrap_or_else(|| {
                let mut p = Session::new();
                p.insert("refresh_token".into(), refresh.as_str().into());
                p.insert("scope".into(), SCOPE.into());
                p
            });
            return self.token(body, version, Some(previous), Box::new(move |core, result| match result {
                Err(e) if interactive && e.2 == "invalid_grant" => core.sign_in(true, version),
                other => core.land(version, other),
            }));
        }
        if !interactive {
            return self.land(version, Err(failure("Google sign-in is required")));
        }
        let (verifier, state) = (self.secret(), self.secret());
        let challenge = {
            use sha2::Digest;
            b64_encode(&sha2::Sha256::digest(verifier.as_bytes()), true)
        };
        let mut t = Session::new();
        t.insert("verifier".into(), verifier.into());
        t.insert("state".into(), state.as_str().into());
        t.insert("createdAt".into(), (crate::clock::wall_ms() as i64).into());
        self.set(TRANSACTION, &serde_json::to_string(&t).unwrap_or_default());
        let mut fields = vec![
            ("client_id", CLIENT),
            ("redirect_uri", REDIRECT),
            ("response_type", "code"),
            ("scope", SCOPE),
            ("include_granted_scopes", "true"),
            ("state", &state),
            ("access_type", "offline"),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
            ("prompt", "consent"),
        ];
        let hint = previous.as_ref().map(|p| field(p, "email").to_string()).filter(|e| !e.is_empty()).or_else(|| self.get(HINT)).unwrap_or_default();
        if !hint.is_empty() {
            fields.push(("login_hint", &hint));
        }
        let url = format!("{AUTH}?{}", form(&fields));
        let timeout = self.after(TTL, move |core| {
            core.remove(TRANSACTION);
            core.finish_pending(Err(failure("Google sign-in timed out")));
        });
        self.auth.pending = Some((version, timeout));
        self.ask(op::OAUTH, Args::new().str(&url).str(REDIRECT), |core, code, data| {
            if code != 0 {
                let text = String::from_utf8_lossy(&data).into_owned();
                core.finish_pending(Err(failure(if text.is_empty() { "The browser could not be opened" } else { &text })));
            }
        });
    }

    fn secret(&mut self) -> String {
        let mut b = [0u8; 32];
        ihn_app::Host::random(&mut crate::host::Ctx { ui: None, core: self }, &mut b);
        b64_encode(&b, true)
    }

    fn finish_pending(&mut self, result: Outcome2) {
        if let Some((version, timeout)) = self.auth.pending.take() {
            self.forget(timeout);
            self.land(version, result);
        }
    }

    /// `tokenRequest`: posts a grant and saves the session it returns.
    fn token(&mut self, body: String, version: u64, previous: Option<Session>, then: Then) {
        let request = Request {
            method: "POST".into(),
            url: ENDPOINT.into(),
            headers: "Content-Type: application/x-www-form-urlencoded\n".into(),
            flags: 0,
            deadline: TOKEN_MS,
            idle: 0.0,
            body: Some(crate::blob::Blob::mem(body.into_bytes(), "")),
        };
        self.http(request, move |core, outcome| {
            let result = core.token_answer(outcome, version, previous);
            then(core, result);
        });
    }

    fn token_answer(&mut self, outcome: Outcome, version: u64, previous: Option<Session>) -> Outcome2 {
        let (code, body) = match outcome {
            Outcome::Failed(-1, text) => return Err(failure(&text)),
            // An `AbortError`.
            Outcome::Failed(_, text) => return Err((status::CANCELLED, text, String::new())),
            Outcome::Response(code, _, body) => (code, body.read().unwrap_or_default()),
        };
        let Ok(Value::Object(data)) = serde_json::from_slice(&body) else { return Err(failure("Google sent an unreadable answer")) };
        if version != self.auth.generation || self.auth.signed_out {
            return Err(cancelled());
        }
        if !(200..300).contains(&code) {
            let error = field(&data, "error").to_string();
            // A temporary network or server failure must not destroy an offline grant.
            if error == "invalid_grant" {
                self.remove(KEY);
                self.set(SIGNED_OUT, "1");
                self.share_grant(None);
                self.remove(REFRESH);
            }
            return Err((status::FAILED, "Google authorization failed".into(), error));
        }
        self.save_session(data, version, previous)
    }

    fn save_session(&mut self, mut s: Session, version: u64, previous: Option<Session>) -> Outcome2 {
        let before = |name: &str| previous.as_ref().map_or("", |p| field(p, name)).to_string();
        let or = |a: &str, b: String| if a.is_empty() { b } else { a.to_string() };
        let scope = or(field(&s, "scope"), before("scope"));
        if field(&s, "access_token").is_empty() || !accepts(&scope) {
            return Err(failure("Required Google permissions were not granted"));
        }
        let Some(seconds) = number(s.get("expires_in")).filter(|n| n.is_finite() && *n > 0.0) else {
            return Err(failure("Invalid Google token lifetime"));
        };
        let refresh = or(field(&s, "refresh_token"), before("refresh_token"));
        let client = or(&before("client_id"), CLIENT.into());
        let hint = self.get(HINT).unwrap_or_default();
        let email = or(field(&s, "email"), or(&before("email"), hint));
        let now = crate::clock::wall_ms();
        s.insert("scope".into(), scope.into());
        s.insert("expiresAt".into(), ((now + seconds * 1000.0) as i64).into());
        s.insert("refresh_token".into(), refresh.as_str().into());
        s.insert("client_id".into(), client.into());
        s.insert("email".into(), email.as_str().into());
        s.insert("updatedAt".into(), (now as i64).into());
        self.remove(SIGNED_OUT);
        self.put_session(&s);
        if !refresh.is_empty() {
            self.set(REFRESH, &refresh);
        }
        self.share_grant(Some(&s));
        if email.is_empty() {
            self.find_email(&s, version);
        }
        Ok(s)
    }

    /// Stores the account with the shared grant, so that other scopes ask for the same account.
    fn find_email(&mut self, s: &Session, version: u64) {
        let token = field(s, "access_token").to_string();
        let request = Request {
            method: "GET".into(),
            url: ABOUT.into(),
            headers: format!("Authorization: Bearer {token}\n"),
            flags: 0,
            deadline: TOKEN_MS,
            idle: 0.0,
            body: None,
        };
        self.http(request, move |core, outcome| {
            let Outcome::Response(200..=299, _, body) = outcome else { return };
            let Ok(profile) = serde_json::from_slice::<Value>(&body.read().unwrap_or_default()) else { return };
            let Some(email) = profile["user"]["emailAddress"].as_str().filter(|e| !e.is_empty()) else { return };
            if version != core.auth.generation || core.auth.signed_out {
                return;
            }
            if let Some(mut s) = core.json(KEY).filter(|s| field(s, "access_token") == token) {
                s.insert("email".into(), email.into());
                core.put_session(&s);
                core.share_grant(Some(&s));
            }
        });
    }

    /// `handleCallback(payload)`: the redirect came back, perhaps to a process that did not start the sign-in.
    pub(crate) fn auth_callback(&mut self, payload: &str) {
        if self.auth.exchanging {
            return;
        }
        let waiting = self.auth.pending.is_some();
        let Some(t) = self.json(TRANSACTION) else { return };
        let params = query(payload);
        let param = |name: &str| params.iter().find(|p| p.0 == name).map(|p| p.1.as_str());
        if param("state") != Some(field(&t, "state")) {
            return;
        }
        // Used once, also when it was refused or expired.
        self.remove(TRANSACTION);
        let version = self.auth.generation;
        let (now, created) = (crate::clock::wall_ms(), number(t.get("createdAt")).unwrap_or(0.0));
        let error = if now - created > TTL || created > now {
            "Google sign-in expired"
        } else if param("error").is_some() {
            "Google sign-in was denied"
        } else if param("code").unwrap_or("").is_empty() {
            "Missing Google authorization code"
        } else {
            ""
        };
        if !error.is_empty() {
            return self.exchanged(waiting, Err(failure(error)));
        }
        let body = form(&[
            ("client_id", CLIENT),
            ("code", param("code").unwrap_or("")),
            ("code_verifier", field(&t, "verifier")),
            ("grant_type", "authorization_code"),
            ("redirect_uri", REDIRECT),
        ]);
        self.auth.exchanging = true;
        self.token(body, version, None, Box::new(move |core, result| {
            if version == core.auth.generation {
                core.auth.exchanging = false;
            }
            core.exchanged(waiting, result);
        }));
    }

    fn exchanged(&mut self, waiting: bool, result: Outcome2) {
        if waiting {
            return self.finish_pending(result);
        }
        let text = result.map(|s| serde_json::to_string(&s).unwrap_or_default()).unwrap_or_default();
        self.message(chan::OAUTH, 0, text.as_bytes());
    }

    /// `auth.signOut()`. The grant itself is not revoked: the other Inhouse apps use it.
    pub(crate) fn sign_out(&mut self) {
        let version = self.auth.generation;
        self.finish_pending(Err(cancelled()));
        self.land(version, Err(cancelled()));
        self.auth.generation += 1;
        self.auth.exchanging = false;
        self.remove(TRANSACTION);
        self.auth.signed_out = true;
        self.set(SIGNED_OUT, "1");
        self.share_grant(None);
        self.remove(KEY);
        self.remove(REFRESH);
    }

    /// `auth.invalidate()`.
    pub(crate) fn invalidate_token(&mut self) {
        if let Some(mut s) = self.json(KEY) {
            s.insert("expiresAt".into(), 0.into());
            self.put_session(&s);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forms_and_queries_round_trip() {
        let f = form(&[("redirect_uri", REDIRECT), ("scope", "a b"), ("x", "é&=")]);
        assert_eq!(f, "redirect_uri=com.local.inhousenotes%3A%2Foauth2redirect&scope=a+b&x=%C3%A9%26%3D");
        assert_eq!(query(&f)[2], ("x".into(), "é&=".into()));
        assert_eq!(query("?code=4%2F0A%zz&state"), [("code".into(), "4/0A%zz".into()), ("state".into(), String::new())]);
        assert!(accepts("email https://www.googleapis.com/auth/drive") && !accepts("https://www.googleapis.com/auth/drive.file"));
    }
}
