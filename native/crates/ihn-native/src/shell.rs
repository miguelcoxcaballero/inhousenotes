//! placeholder
use crate::host::{Core, Ctx};
#[derive(Default)]
pub struct Shell;
impl Shell {
    pub fn moving(&self) -> bool { false }
}
pub fn event(_c: &mut Ctx, _kind: u32, _p: &[u8]) -> Option<u32> { None }
pub fn boot(_c: &mut Ctx, _dark: bool) {}
pub fn start(_c: &mut Ctx) {}
pub fn frame(_c: &mut Ctx, _now: f64) {}
pub fn back(_c: &mut Ctx) -> bool { false }
impl Core {
    pub(crate) fn shell_files(&mut self, _data: &[u8]) {}
    pub(crate) fn shell_resized(&mut self) {}
    /// `selectBootDestination` of boot.js.
    pub(crate) fn boot_destination(&mut self) {
        let ls = |k: &str| self.shared.ls.get(k).filter(|v| !v.is_empty());
        let token = ls("drive-token-v1").and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()).is_some_and(|t| {
            let scopes = t["grantedScopes"].as_str().unwrap_or("");
            t["token"].as_str().is_some_and(|t| !t.is_empty())
                && scopes.split_whitespace().any(|s| s == "https://www.googleapis.com/auth/drive")
                && t["expiry"].as_f64().is_some_and(|e| crate::clock::wall_ms() < e - 60_000.0)
        });
        self.sys.boot_signed_in = token || ls("drive-refresh-token-v1").is_some() || ls("drive-remember-v1").as_deref() == Some("1") || ls("drive-hint-email").is_some();
    }
}
