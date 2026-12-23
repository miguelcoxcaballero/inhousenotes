//! Native host of `ihn-app` (docs/native/CONTRACTS.md): owns the app and the UI, applies the out-buffer, runs the
//! effects on SQLite, files, sockets and the platform.

mod auth;
pub mod blob;
mod canvas;
pub mod clock;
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
