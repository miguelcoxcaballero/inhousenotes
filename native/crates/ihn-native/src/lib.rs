//! Native host of `ihn-app` (docs/native/CONTRACTS.md): owns the app and the UI, applies the out-buffer, runs the
//! effects on SQLite, files, sockets and the platform.

pub mod blob;
pub mod clock;
pub mod host;
pub mod inbox;
pub mod pdf;
pub mod platform;
pub mod store;
