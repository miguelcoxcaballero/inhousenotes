//! Family 3.6 (`host/platform.js`): sign-in, PDF publishing, the updater, files, clipboard, share, fullscreen,
//! navigation. Statuses: 0 done, -1 not available, -2 failed (data = message), -3 cancelled by the user; `req` 0 wants
//! no answer.

use crate::blob::{Blob, BlobFile, Obj};
use crate::host::Core;
use crate::inbox::Msg;
use crate::platform::{op, status, Args};
use ihn_app::abi::{chan, life};
use ihn_core::codec::Reader;
use std::collections::VecDeque;
use std::sync::Arc;

/// `window.location` and its history.
pub struct Sys {
    entries: Vec<String>,
    at: usize,
    /// `innerWidth`, `innerHeight`, `devicePixelRatio`.
    pub viewport: (f64, f64, f64),
    pub boot_signed_in: bool,
    /// Files handed to other apps: they may read them long after the share sheet closed.
    shared: VecDeque<Arc<BlobFile>>,
}

impl Default for Sys {
    fn default() -> Sys { Sys { entries: vec![HOME.into()], at: 0, viewport: (0.0, 0.0, 1.0), boot_signed_in: false, shared: VecDeque::new() } }
}

pub const HOME: &str = "https://inhousenotes.com/";

impl Sys {
    pub fn url(&self) -> &str { &self.entries[self.at] }
    pub fn start_at(&mut self, url: &str) { self.entries[self.at] = url.into(); }
}

/// The name a file gets in another app: no path separators or control characters.
fn file_name(name: &str) -> String {
    let clean: String = name.chars().map(|c| if c.is_control() || "/\\:*?\"<>|".contains(c) { '_' } else { c }).collect();
    let clean = clean.trim().trim_start_matches('.').to_string();
    if clean.is_empty() { "document".into() } else { clean }
}

impl Core {
    pub(crate) fn system_effect(&mut self, code: u8, r: &mut Reader) -> Option<()> {
        match code {
            // Google Identity Services is a web page's way to sign in.
            0xa0 => {
                let req = r.u32()?;
                self.done(req, status::UNAVAILABLE, "");
            }
            0xa1 => {
                let (req, interactive) = (r.u32()?, r.u8()? != 0);
                self.auth_request(req, interactive);
            }
            0xa2 => self.sign_out(),
            0xa3 => self.invalidate_token(),
            // `SAVE_PDF` is one request, so there is nothing left to finish and cancelling is dropping the answer.
            0xa4 => {
                let (req, method) = (r.u32()?, r.str()?);
                self.done(req, if method == "cancelPdfExport" { 0 } else { status::UNAVAILABLE }, "");
            }
            0xa5 => {
                let req = r.u32()?;
                self.done(req, status::FAILED, "Incomplete PDF chunk");
            }
            0xa6 => {
                let (req, blob, name, _limit) = (r.u32()?, r.u32()?, r.str()?.to_string(), r.u32()?);
                let blob = self.objs.blob(blob).cloned();
                self.publish(req, blob, name, |core, req, code, data| {
                    // 1: the whole file was published.
                    core.done(req, if code == 0 { 1 } else { code }, &String::from_utf8_lossy(&data));
                });
            }
            0xa8 => {
                let req = r.u32()?;
                self.relay(req, op::UPDATE_SETTINGS, Args::new().u8(0));
            }
            0xa9 => self.tell(op::UPDATE_SETTINGS, Args::new().u8(1)),
            0xaa => self.sys.boot_signed_in = r.u8()? != 0,
            0xab => {
                let (req, action, json) = (r.u32()?, r.u8()?, r.str()?);
                self.relay(req, op::BACKGROUND_SYNC, Args::new().u8(action).str(json));
            }
            0xb0 => {
                let (req, src, base, images) = (r.u32()?, r.u32()?, r.u32()?, r.u8()? != 0);
                let files: Vec<Blob> = match self.objs.get(src) {
                    Some(Obj::Files(f) | Obj::Data(_, f)) => f.iter().filter(|b| !images || b.mime.starts_with("image/")).cloned().collect(),
                    _ => Vec::new(),
                };
                let list: Vec<serde_json::Value> = files
                    .iter()
                    .map(|b| serde_json::json!({ "name": b.name, "type": b.mime, "size": b.len(), "lastModified": b.modified as i64 }))
                    .collect();
                let n = files.len() as i32;
                for (i, b) in files.into_iter().enumerate() {
                    self.objs.set(base + i as u32, Obj::Blob(b));
                }
                if req != 0 {
                    self.io(req, n, 0, serde_json::Value::from(list).to_string().as_bytes());
                }
            }
            0xb4 => {
                let (req, text) = (r.u32()?, r.str()?);
                self.relay(req, op::CLIPBOARD_WRITE, Args::new().str(text));
            }
            0xb8 => {
                let (req, blob, name, mime, title) = (r.u32()?, r.u32()?, file_name(r.str()?), r.str()?.to_string(), r.str()?.to_string());
                let blob = self.objs.blob(blob).cloned();
                self.with_file(req, blob, move |core, file| {
                    core.sys.shared.push_back(file.clone());
                    if core.sys.shared.len() > 4 {
                        core.sys.shared.pop_front();
                    }
                    core.relay(req, op::SHARE, Args::new().path(&file.path).str(&name).str(&mime).str(&title));
                });
            }
            0xb9 => {
                let (blob, name) = (r.u32()?, r.str()?.to_string());
                let blob = self.objs.blob(blob).cloned();
                self.publish(0, blob, name, |core, _, code, data| {
                    if code != 0 {
                        core.log(2, &format!("Download failed: {}", String::from_utf8_lossy(&data)));
                    }
                });
            }
            0xba => {
                let (id, language) = (r.u32()?, r.str()?);
                self.tell(op::LISTEN, Args::new().u32(id).str(language));
            }
            0xbb => self.tell(op::HUSH, Args::new()),
            0xbc => self.tell(op::FULLSCREEN, Args::new().u8(r.u8()?)),
            0xbd => {
                let (w, h, d) = self.sys.viewport;
                self.life(life::RESIZE, w, h, d, "");
                self.shell_resized();
            }
            0xc0 => {
                let (what, url) = (r.u8()?, r.str()?);
                let url = crate::net::resolve(self.sys.url(), url).unwrap_or_else(|| url.into());
                match what {
                    0 => {
                        self.sys.entries.truncate(self.sys.at + 1);
                        self.sys.entries.push(url);
                        self.sys.at += 1;
                    }
                    1 => self.sys.entries[self.sys.at] = url,
                    2 => {
                        if self.sys.at > 0 {
                            self.sys.at -= 1;
                            let url = self.sys.url().to_string();
                            self.message(chan::PLATFORM, 0, url.as_bytes());
                        }
                    }
                    // A new page of this app is a new engine; any other page belongs to the browser.
                    3 | 4 if !url.starts_with(HOME) => self.tell(op::OPEN_URL, Args::new().str(&url)),
                    3..=5 => self.platform.request(0, op::EXIT, &Args::new().u8(1).str(&url).0),
                    6 => self.open_url(&url),
                    _ => return None,
                }
            }
            _ => return None,
        }
        Some(())
    }

    /// `window.open(url)` and links with a target.
    pub(crate) fn open_url(&mut self, url: &str) {
        if let Some(blob) = self.urls.get(url).cloned() {
            return self.publish(0, Some(blob), "document".into(), |_, _, _, _| ());
        }
        self.tell(op::OPEN_URL, Args::new().str(url));
    }

    /// `<a download>`.
    pub(crate) fn download(&mut self, url: &str, name: &str) {
        match self.urls.get(url).cloned() {
            Some(blob) => self.publish(0, Some(blob), name.into(), |_, _, _, _| ()),
            None => self.open_url(url),
        }
    }

    fn done(&mut self, req: u32, code: i32, text: &str) {
        if req != 0 {
            self.io(req, code, 0, text.as_bytes());
        }
    }

    /// Publishes a file in Downloads.
    fn publish(&mut self, req: u32, blob: Option<Blob>, name: String, then: impl FnOnce(&mut Core, u32, i32, Vec<u8>) + Send + 'static) {
        let name = file_name(&name);
        self.with_file(req, blob, move |core, file| {
            core.ask(op::SAVE_PDF, Args::new().path(&file.path).str(&name), move |core, code, data| {
                drop(file);
                then(core, req, code, data);
            });
        });
    }

    /// Runs `then` with the blob as a file; a missing or unreadable one answers `req`.
    fn with_file(&mut self, req: u32, blob: Option<Blob>, then: impl FnOnce(&mut Core, Arc<BlobFile>) + Send + 'static) {
        let Some(blob) = blob else { return self.done(req, status::FAILED, "The file is no longer available") };
        let (inbox, temp) = (self.inbox.clone(), self.shared.temp.clone());
        self.pool.run(move || {
            let file = blob.to_file(&temp);
            inbox.push(Msg::Call(Box::new(move |core| match file {
                Ok(f) => then(core, f),
                Err(e) => core.done(req, status::FAILED, &e.to_string()),
            })));
        });
    }
}

/// Gives the free pages of the heap back to the system.
pub(crate) fn purge() {
    extern "C" {
        #[cfg(target_os = "android")]
        fn mallopt(param: i32, value: i32) -> i32;
        #[cfg(all(target_os = "linux", target_env = "gnu"))]
        fn malloc_trim(pad: usize) -> i32;
    }
    // SAFETY: both only touch memory that nobody uses. `M_PURGE_ALL` (Android 14) or `M_PURGE` (9).
    #[cfg(target_os = "android")]
    unsafe {
        if mallopt(-104, 0) == 0 {
            mallopt(-101, 0);
        }
    }
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    unsafe {
        malloc_trim(0);
    }
}
