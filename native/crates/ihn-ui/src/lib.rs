//! `ihn-ui`: the native counterpart of the browser for `ihn-app` (docs/native/CONTRACTS.md §1).
//!
//! It parses the same markup and stylesheets the web app ships, applies the DOM ops of the ABI to its own tree,
//! computes styles, lays out, animates, hit-tests and writes a compact render stream. It never draws pixels: the
//! platform replays the stream (Android: `RenderNode` + `Canvas`).
//!
//! Module owners: tree/HTML/CSS/animation/input = N1; layout/text/SVG/paint = N2; `computed` and `render` are shared.
pub mod computed;
pub mod css;
pub mod json;
pub mod dom;
mod hash;
pub mod html;
pub mod style;
pub mod anim;
pub mod event;
pub mod hit;
pub mod input;
pub mod scroll;
pub mod serialize;
pub mod ui;
pub mod render;
pub mod matrix;
pub mod tree;
pub mod text;
pub mod svg;
pub mod layout;
pub mod paint;
pub use event::Sample;
pub use input::{Action, PointerInput};
pub use text::Fonts;
pub use ui::{Media, Request, Sink, Ui, Viewport};
