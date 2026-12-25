//! The PDF engine of Inhouse Notes, shared by the web build and the Android app (docs/native/CONTRACTS.md §4).
//!
//! * [`Pdf`] reads a file: cross-reference tables and streams, object streams, hybrid and incremental files, damaged
//!   cross-references (rebuilt by scanning), files encrypted without a password; page tree, boxes, metadata, embedded
//!   files, page content, images.
//! * [`Builder`] writes one: page copies from any number of sources, blank pages, images, ink forms, attachments,
//!   metadata. Pages come out in slot order.
//! * [`strip`] removes XObjects of a file's pages and [`Builder::copy`] can remove an ink layer.
//!
//! Bytes come through a [`Source`] and go to a [`Sink`]. Stream data of a source is never decoded and, when the sink
//! can copy ranges itself ([`Sink::splice`]), never even enters this module: memory use depends on the structure of a
//! file, not on its size. No external crates, no unsafe code, no clock, no randomness: the same input gives the same
//! file.
#![forbid(unsafe_code)]

mod build;
mod copy;
mod crypt;
mod filter;
pub mod flate;
mod image;
mod input;
mod object;
mod page;
mod read;
mod util;
mod write;

#[cfg(test)]
mod testutil;
#[cfg(test)]
mod tests;

pub use build::{strip, Builder, Form, Info, Keywords, Overlay, Placement, StripInk, Use};
pub use image::{gray, ImageData, ImageRef, Picture};
pub use input::Source;
pub use object::{Dict, Obj, Ref};
pub use page::{Attachment, PageInfo};
pub use read::{Object, Pdf};
pub use write::{Sink, Writer};

/// Why a file cannot be used.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Error {
    /// No PDF structure at all, or nothing left of it after a rebuild.
    NotPdf,
    /// Encrypted with a password (or a handler) this engine does not have.
    Encrypted,
    /// The file asks for more work or memory than any real document needs.
    Limit,
    /// The source could not be read.
    Read,
    /// An image that is neither JPEG nor PNG, or a damaged one.
    Image,
}

impl Error {
    pub fn message(self) -> &'static str {
        match self {
            Error::NotPdf => "The file is not a readable PDF",
            Error::Encrypted => "The PDF is protected with a password",
            Error::Limit => "The PDF is too complex",
            Error::Read => "The file could not be read",
            Error::Image => "The image is not a readable JPEG or PNG",
        }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str(self.message()) }
}
impl std::error::Error for Error {}
