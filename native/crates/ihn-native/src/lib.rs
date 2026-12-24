//! Native host of `ihn-app` (docs/native/CONTRACTS.md): owns the app and the UI, applies the out-buffer, runs the
//! effects on SQLite, files, sockets and the platform.

pub mod assets;
mod auth;
pub mod blob;
mod canvas;
pub mod clock;
pub mod engine;
mod fx;
pub mod host;
pub mod inbox;
mod net;
pub mod pdf;
mod peer;
pub mod platform;
mod pool;
mod shell;
pub mod store;
mod svg;
mod sys;
mod timers;
pub mod ui;
mod worker;

use std::cell::RefCell;
use std::sync::{Arc, Weak};

thread_local!(static LOG: RefCell<Option<Weak<dyn platform::Platform>>> = const { RefCell::new(None) });

/// Panics are reported in the log of the engine whose thread they happen on, else on stderr (logcat drops it).
pub(crate) fn hook(platform: &Arc<dyn platform::Platform>) {
    static ONCE: std::sync::Once = std::sync::Once::new();
    LOG.with_borrow_mut(|l| *l = Some(Arc::downgrade(platform)));
    static LAST: std::sync::Mutex<Option<Weak<dyn platform::Platform>>> = std::sync::Mutex::new(None);
    *store::lock(&LAST) = Some(Arc::downgrade(platform));
    ONCE.call_once(|| {
        std::panic::set_hook(Box::new(|info| {
            let own = LOG.try_with(|l| l.try_borrow().ok().and_then(|l| l.as_ref().and_then(Weak::upgrade))).ok().flatten();
            let log = own.or_else(|| LAST.try_lock().ok().and_then(|l| l.as_ref().and_then(Weak::upgrade)));
            let text = format!("{info}\n{}", std::backtrace::Backtrace::capture());
            match log {
                Some(p) => p.log(3, &text),
                None => eprintln!("{text}"),
            }
        }));
    });
}
