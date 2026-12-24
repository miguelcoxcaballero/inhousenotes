//! What the page's own scripts do around the app: the first view of `boot.js`, the pills of the toolbar and of Home's
//! navigation (`initLiquidPills` of `host/entry.js`), the zoom menu with its A4 lock (`initZoomAndA4Lock`), Back
//! (`host/platform.js`), and files that other apps drop or paste.
//!
//! The page watches its elements with observers; here [`frame`] compares what they would report once per frame, after
//! the app's own changes.

use crate::host::{Answer, Core, Ctx};
use ihn_core::codec::Reader;

#[cfg(feature = "ui")]
mod real;
#[cfg(feature = "ui")]
pub use real::Shell;

#[cfg(not(feature = "ui"))]
#[derive(Default)]
pub struct Shell;
#[cfg(not(feature = "ui"))]
impl Shell {
    pub fn moving(&self) -> bool { false }
}

/// Before the app starts: `boot.js`.
pub fn boot(c: &mut Ctx, dark: bool) {
    #[cfg(feature = "ui")]
    real::boot(c, dark);
    let _ = (c, dark);
}
/// Once the app has started.
pub fn start(c: &mut Ctx) {
    #[cfg(feature = "ui")]
    real::with(c, |s, ui, core| s.start(ui, core));
    let _ = c;
}
/// Between the app's frame callback and the layout.
pub fn frame(c: &mut Ctx, now: f64) {
    #[cfg(feature = "ui")]
    real::with(c, |s, ui, core| s.frame(ui, core, now));
    let _ = (c, now);
}
/// Events of the listeners of this module; none: the event is for the app.
pub fn event(c: &mut Ctx, kind: u32, payload: &[u8]) -> Option<u32> {
    #[cfg(feature = "ui")]
    if payload.len() > 4 && payload[3] == real::TAG {
        return real::with(c, |s, ui, core| s.event(ui, core, kind, payload)).or(Some(0));
    }
    let _ = (c, kind, payload);
    None
}
/// Sees every op of the app before the UI does.
pub fn watch(c: &mut Ctx, op: u8, payload: &[u8]) {
    #[cfg(feature = "ui")]
    if let Some(ui) = c.ui.as_deref_mut() {
        c.core.shell.watch(ui, op, payload);
    }
    let _ = (c, op, payload);
}
/// The Back gesture while no dialog is open. True: used.
pub fn back(c: &mut Ctx) -> bool {
    #[cfg(feature = "ui")]
    if let Some(ui) = c.ui.as_deref_mut() {
        return real::back(ui);
    }
    let _ = c;
    false
}

impl Core {
    /// Files or text another app dropped or pasted (docs/native/CONTRACTS.md §3.2, message `0x81`).
    pub(crate) fn shell_files(&mut self, data: &[u8]) {
        let mut r = Reader::new(data);
        let mut read = || {
            let (x, y) = (f32::from_bits(r.u32()?), f32::from_bits(r.u32()?));
            let (drop, text) = (r.u8()? == 1, r.str()?.to_string());
            Some((x as f64, y as f64, drop, text, crate::platform::read_files(&mut r)?))
        };
        let Some((x, y, drop, text, list)) = read() else { return };
        let files = !list.is_empty();
        let obj = self.objs.hold(crate::blob::Obj::Data(text, list));
        let ty = if drop { ihn_app::abi::ety::DROP } else { ihn_app::abi::ety::PASTE };
        self.ui_answers.push(Answer::Transfer { ty, x, y, obj, files });
    }
    pub(crate) fn shell_resized(&mut self) {
        #[cfg(feature = "ui")]
        {
            let now = self.now();
            self.shell.resized(now);
        }
    }
    /// `selectBootDestination` of boot.js, without `drive-remember-v1`: the app sets it when somebody taps "Sign in".
    /// Who refused the consent would start on a Home without documents and without a button to sign in.
    pub(crate) fn boot_destination(&mut self) {
        let ls = |k: &str| self.shared.ls.get(k).filter(|v| !v.is_empty());
        let token = ls("drive-token-v1").and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()).is_some_and(|t| {
            let scopes = t["grantedScopes"].as_str().unwrap_or("");
            t["token"].as_str().is_some_and(|t| !t.is_empty())
                && scopes.split_whitespace().any(|s| s == "https://www.googleapis.com/auth/drive")
                && t["expiry"].as_f64().is_some_and(|e| crate::clock::wall_ms() < e - 60_000.0)
        });
        self.sys.boot_signed_in = token || ls("drive-refresh-token-v1").is_some() || ls("drive-hint-email").is_some();
    }
}
