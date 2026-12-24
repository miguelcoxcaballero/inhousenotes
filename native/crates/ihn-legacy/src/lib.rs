//! Offline, read-only decoder for the previous Android application's Chromium profile.
//!
//! Call only after all Chromium writers are stopped. The returned blob paths refer to
//! immutable source files: copy their bytes into the destination, never move them.
//! A partial profile is **not** a successful migration. Check [`Profile::is_complete`]
//! before committing any destination changes or persisting a migration marker.

mod bytes;
mod level;
mod local;

pub use ihn_app::store::sv::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const APP: &str = "https://inhousenotes.com";
pub const SHELL: &str = "https://localhost";

#[derive(Default)]
pub struct Profile {
    pub databases: Vec<Database>,
    /// First keyed by HTTPS origin, then by the application's localStorage key.
    pub local_storage: BTreeMap<String, BTreeMap<String, String>>,
    /// Value::Blob.obj is a zero-based index into this vector.
    pub blobs: Vec<Blob>,
    /// Redacted diagnostics. Neither keys nor values appear in error messages.
    pub issues: Vec<Error>,
}

impl Profile {
    pub fn is_complete(&self) -> bool {
        self.issues.is_empty()
    }
}

pub struct Database {
    pub origin: String,
    pub name: String,
    pub version: u64,
    /// Highest observed sequence in this database. Counters are local to each origin.
    pub last_sequence: u64,
    pub stores: Vec<Store>,
}

pub struct Store {
    pub name: String,
    pub key_path: KeyPath,
    pub auto_increment: bool,
    /// Next numeric key, including any gaps left by deletes.
    pub next_key: u64,
    pub records: Vec<Record>,
}

#[derive(Default, Debug, PartialEq)]
pub enum KeyPath {
    #[default]
    None,
    String(String),
    Array(Vec<String>),
}

pub struct Record {
    pub key: Value,
    pub value: Value,
}

pub struct Blob {
    /// Chromium does not create backing files for empty blobs.
    pub path: Option<PathBuf>,
    pub size: u64,
    pub mime: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Io(std::io::ErrorKind),
    Invalid(&'static str),
    Unsupported(&'static str),
    Limit(&'static str),
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e.kind())
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "legacy profile: {self:?}")
    }
}

impl std::error::Error for Error {}

type Result<T> = std::result::Result<T, Error>;

/// Read an app_webview root or a Chromium Default directory without opening
/// a browser or database engine. A missing root is an I/O error.
pub fn read_profile(dir: &Path) -> std::result::Result<Profile, Error> {
    if !dir.symlink_metadata()?.is_dir() {
        return Err(Error::Invalid("profile directory"));
    }
    let default = dir.join("Default");
    let root = if directory(&default)? { &default } else { dir };
    let mut profile = Profile::default();
    if let Err(e) = local::load(root, &mut profile) {
        report(&mut profile.issues, e);
    }
    // TODO(astra): never mark a profile complete before IndexedDB is wired.
    report(
        &mut profile.issues,
        Error::Unsupported("IndexedDB decoding in progress"),
    );
    Ok(profile)
}

/// Bounded, deduplicated diagnostics even for profiles with many damaged blocks.
fn report(issues: &mut Vec<Error>, error: Error) {
    if issues.len() < 128 && !issues.contains(&error) {
        issues.push(error);
    }
}

/// Only regular files in known directories are data. In particular do not
/// follow symlinks, open FIFOs or use an engine that writes recovery logs.
fn regular(path: &Path) -> Result<std::fs::File> {
    if !path.symlink_metadata()?.is_file() {
        return Err(Error::Invalid("profile file"));
    }
    Ok(std::fs::File::open(path)?)
}

fn directory(path: &Path) -> Result<bool> {
    match path.symlink_metadata() {
        Ok(meta) if meta.is_dir() => Ok(true),
        Ok(_) => Err(Error::Invalid("profile subdirectory")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}
