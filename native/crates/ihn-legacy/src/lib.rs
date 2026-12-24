//! Offline, read-only decoder for the previous Android application's Chromium profile.
//!
//! Call only after all Chromium writers are stopped. The returned blob paths refer to
//! immutable source files: copy their bytes into the destination, never move them.
//! A partial profile is **not** a successful migration. Check [`Profile::is_complete`]
//! before persisting a completion marker. Only records proven independent of
//! every unread item can be made visible after a partial read.

mod assets;
mod bytes;
mod idb;
mod level;
mod local;

pub use ihn_app::store::sv::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const APP: &str = "https://inhousenotes.com";
pub const SHELL: &str = "https://localhost";
const ORIGINS: [(&str, &str); 2] = [
    (APP, "https_inhousenotes.com_0"),
    (SHELL, "https_localhost_0"),
];

#[derive(Default)]
pub struct Profile {
    pub databases: Vec<Database>,
    /// First keyed by HTTPS origin, then by the application's localStorage key.
    pub local_storage: BTreeMap<String, BTreeMap<String, String>>,
    /// Value::Blob.obj is a zero-based index into this vector.
    pub blobs: Vec<Blob>,
    /// Non-empty blobs embedded in SQLite instead of stored as separate
    /// files. Indexed by Value::Blob.obj, like blobs. Never substitute empty
    /// bytes for a missing object.
    pub inline_blobs: BTreeMap<usize, Vec<u8>>,
    /// One location per skipped record, including repeats. Keys are private
    /// data needed for document attribution. Never log these lists.
    pub unread: Vec<Unread>,
    pub unread_local: Vec<(String, Option<String>)>,
    /// Unattributable damage only. No user keys or values appear in diagnostics.
    pub issues: Vec<Error>,
}

impl Profile {
    pub fn is_complete(&self) -> bool {
        self.issues.is_empty() && self.unread.is_empty() && self.unread_local.is_empty()
    }
}

/// A skipped IndexedDB record. A missing store or key could not be decoded.
/// Intentionally lacks Debug, so keys do not end up in diagnostics.
pub struct Unread {
    pub origin: String,
    pub database: String,
    pub store: Option<String>,
    pub key: Option<Value>,
}

pub struct Database {
    pub origin: String,
    pub name: String,
    pub version: u64,
    /// Highest LevelDB sequence or SQLite header change counter. These
    /// counters are local and cannot be compared between databases.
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
    /// None for empty blobs and for data held in Profile.inline_blobs.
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
/// a browser. SQLite-backed buckets are opened read-only and immutable
/// after checking for unfinished transactions. A missing root is an I/O error.
pub fn read_profile(dir: &Path) -> std::result::Result<Profile, Error> {
    if !dir.symlink_metadata()?.is_dir() {
        return Err(Error::Invalid("profile directory"));
    }
    let default = dir.join("Default");
    // Some profiles store both databases directly under the supplied
    // directory. An empty Default/ or its caches alone do not supersede
    // those stores. Resolve the profile once so a stale parent identity
    // can never be combined with a nested account's pending edits.
    let root = if directory(&default)? && (has_storage(&default) || !has_storage(dir)) {
        &default
    } else {
        dir
    };
    let mut profile = Profile::default();
    if let Err(e) = local::load(root, &mut profile) {
        report(&mut profile.issues, e);
    }
    if let Err(e) = idb::load(root, &mut profile) {
        report(&mut profile.issues, e);
    }
    assets::check(&mut profile);
    Ok(profile)
}

/// An unreadable or unsafe nested store is not an absent store. Let the
/// normal readers diagnose it instead of falling back to an older profile.
fn has_storage(root: &Path) -> bool {
    for name in ["Local Storage", "IndexedDB"] {
        let path = root.join(name);
        match directory(&path) {
            Ok(false) => continue,
            Err(_) => return true,
            Ok(true) => {}
        }
        let Ok(entries) = path.read_dir() else {
            return true;
        };
        for entry in entries {
            let Ok(entry) = entry else { return true };
            let file = entry.file_name();
            let Some(file) = file.to_str() else { continue };
            if name == "Local Storage" {
                if local::pre_leveldb(file) {
                    return true;
                }
                if file != "leveldb" {
                    continue;
                }
            } else if !ORIGINS.iter().any(|(_, id)| {
                matches!(
                    file.strip_prefix(id),
                    Some("" | ".indexeddb.leveldb" | ".indexeddb.blob")
                )
            }) {
                continue;
            }
            // An empty directory is scaffolding. A real, even logically
            // empty, database has files (e.g. CURRENT and a manifest).
            // Never follow a symlink or fall back on any I/O failure.
            let store = entry.path();
            if !matches!(directory(&store), Ok(true))
                || store
                    .read_dir()
                    .map_or(true, |mut files| files.next().is_some())
            {
                return true;
            }
        }
    }
    false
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
