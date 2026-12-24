//! Chromium IndexedDB's alternative first-party SQLite backend.
//!
//! The metadata and primary key formats differ from LevelDB. Both backends
//! share the Blink/V8 decoder, per-record diagnostics and overall data limit.
//! Never point SQLite's normal recovery machinery at the source profile.
mod blobs;
mod key;
#[cfg(test)]
mod tests;
mod wal;

use super::{external, inject_generated, v8, Source};
use crate::{
    bytes::utf16, level, regular, report, Database, Error, KeyPath, Profile, Record, Result, Store,
};
use rusqlite::{limits::Limit, Connection, OpenFlags};
use std::borrow::Cow;
use std::collections::BTreeSet;
use std::io::Read;
use std::path::Path;

const MAX_FIELD: i32 = 64 * 1024 * 1024;
const MAX_NAME: usize = 16 * 1024;

impl From<rusqlite::Error> for Error {
    fn from(_: rusqlite::Error) -> Self {
        // SQLite messages can include file names or data from a damaged schema.
        Error::Invalid("IndexedDB SQLite file")
    }
}

fn database_name(s: &str) -> bool {
    // Chromium uses "0" for an empty name and an unpadded base32 digest otherwise.
    s == "0"
        || (s.len() == 52
            && s.bytes()
                .all(|b| b.is_ascii_uppercase() || (b'2'..=b'7').contains(&b)))
}

pub(super) fn load(
    dir: &Path,
    origin: &str,
    profile: &mut Profile,
    decoder: &mut v8::Decoder,
) -> Result<()> {
    let mut files = BTreeSet::new();
    for (index, entry) in dir.read_dir()?.enumerate() {
        if index >= 4096 {
            return Err(Error::Limit("SQLite files"));
        }
        let entry = entry?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| Error::Invalid("SQLite file name"))?;
        let kind = entry.file_type()?;
        if database_name(&name) && kind.is_file() {
            files.insert(name);
            continue;
        }
        // Handle journals along with their main file. A dangling companion
        // is not an empty database. It may be the only copy of user data.
        let base = if kind.is_dir() {
            name.strip_suffix('_')
        } else if kind.is_file() {
            ["-wal", "-shm", "-journal"]
                .iter()
                .find_map(|s| name.strip_suffix(*s))
        } else {
            None
        };
        if !base.is_some_and(|s| database_name(s) && regular(&dir.join(s)).is_ok()) {
            report(&mut profile.issues, Error::Invalid("orphan SQLite data"));
        }
    }
    for file in files {
        if let Err(e) = database(&dir.join(file), origin, profile, decoder) {
            report(&mut profile.issues, e);
        }
    }
    Ok(())
}

fn open(path: &Path) -> Result<(Connection, u64)> {
    // Never open the real database in a mode that performs rollback
    // recovery. Chromium uses a WAL, handled entirely in memory below.
    let filename = path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or(Error::Invalid("SQLite name"))?;
    let rollback = path.with_file_name(format!("{filename}-journal"));
    match rollback.symlink_metadata() {
        Ok(m) if m.is_file() && m.len() == 0 => (),
        Ok(_) => return Err(Error::Unsupported("pending IndexedDB rollback journal")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
        Err(e) => return Err(e.into()),
    }
    let mut header = [0; 28];
    regular(path)?.read_exact(&mut header)?;
    if &header[..16] != b"SQLite format 3\0" {
        return Err(Error::Invalid("SQLite header"));
    }
    let (db, counter) = match wal::recover(
        path,
        &path.with_file_name(format!("{filename}-wal")),
        &header,
    )? {
        Some(snapshot) => snapshot,
        None => (
            immutable(path)?,
            u32::from_be_bytes([header[24], header[25], header[26], header[27]]),
        ),
    };
    configure(&db)?;
    Ok((db, u64::from(counter)))
}

fn immutable(path: &Path) -> Result<Connection> {
    // Escape the entire absolute path, including any query or fragment
    // delimiters. An attacker-controlled name must not override URI options.
    let mut uri = String::from("file:");
    for &b in std::path::absolute(path)?.as_os_str().as_encoded_bytes() {
        if b == b'/' || b.is_ascii_alphanumeric() {
            uri.push(char::from(b));
        } else {
            use std::fmt::Write;
            write!(uri, "%{b:02X}").map_err(|_| Error::Invalid("SQLite URI"))?;
        }
    }
    uri.push_str("?mode=ro&immutable=1");
    let db = Connection::open_with_flags(
        uri,
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_URI
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    if !db.is_readonly("main")? {
        return Err(Error::Invalid("SQLite read mode"));
    }
    Ok(db)
}

fn configure(db: &Connection) -> Result<()> {
    db.set_limit(Limit::SQLITE_LIMIT_LENGTH, MAX_FIELD)?;
    db.set_limit(Limit::SQLITE_LIMIT_ATTACHED, 0)?;
    db.execute_batch("PRAGMA query_only=ON; PRAGMA trusted_schema=OFF; PRAGMA temp_store=MEMORY;")?;
    // Only read ordinary Chromium tables. Do not execute user-controlled
    // views or module implementations in a corrupt database.
    let unsafe_tables: i64 = db.query_row(
        "SELECT count(*) FROM pragma_table_list WHERE schema='main' AND type!='table'",
        [],
        |r| r.get(0),
    )?;
    if unsafe_tables != 0 {
        return Err(Error::Invalid("unexpected SQLite table type"));
    }
    Ok(())
}

fn name(b: &[u8]) -> Result<String> {
    if b.len() > MAX_NAME {
        return Err(Error::Limit("SQLite metadata"));
    }
    utf16(b, u16::from_le_bytes)
}

fn metadata(db: &Connection) -> Result<(String, i64)> {
    let meta = |key| -> Result<i64> {
        let value: String =
            db.query_row("SELECT value FROM meta WHERE key=?1", [key], |r| r.get(0))?;
        value.parse().map_err(|_| Error::Invalid("SQLite version"))
    };
    let schema = meta("version")?;
    if !(1..=2).contains(&schema) || !(1..=schema).contains(&meta("last_compatible_version")?) {
        return Err(Error::Unsupported("IndexedDB SQLite schema"));
    }
    if schema == 2 {
        let bytes: Vec<u8> = db.query_row(
            "SELECT CAST(value AS BLOB) FROM meta WHERE key='idb_name'",
            [],
            |r| r.get(0),
        )?;
        return Ok((name(&bytes)?, meta("idb_version")?));
    }
    let mut st = db.prepare("SELECT name, version FROM indexed_db_metadata LIMIT 2")?;
    let mut rows = st.query([])?;
    let row = rows
        .next()?
        .ok_or(Error::Invalid("SQLite database metadata"))?;
    let result = (name(&row.get::<_, Vec<u8>>(0)?)?, row.get(1)?);
    if rows.next()?.is_some() {
        return Err(Error::Invalid("SQLite database metadata"));
    }
    Ok(result)
}

fn database(path: &Path, origin: &str, p: &mut Profile, decoder: &mut v8::Decoder) -> Result<()> {
    let (db, last_sequence) = open(path)?;
    let (database, version) = metadata(&db)?;
    if version == -1 {
        return Ok(());
    } // a never-committed initial upgrade
    if version <= 0
        || p.databases
            .iter()
            .any(|d| d.name == database && d.origin == origin)
    {
        return Err(Error::Invalid("SQLite database identity"));
    }
    let status: String = db.query_row("PRAGMA quick_check(1)", [], |r| r.get(0))?;
    if status != "ok" {
        report(&mut p.issues, Error::Invalid("SQLite integrity check"));
    }
    let orphan: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM records r LEFT JOIN object_stores s
         ON s.id=r.object_store_id WHERE s.id IS NULL)",
        [],
        |r| r.get(0),
    )?;
    if orphan {
        report(&mut p.issues, Error::Invalid("SQLite orphan record"));
    }
    let source = Source {
        origin,
        database: &database,
        db_id: 0,
        schema: 0,
        base: path,
    };
    let mut st = db.prepare(
        "SELECT id,name,key_path,auto_increment,key_generator_current_number
         FROM object_stores ORDER BY id",
    )?;
    let mut rows = st.query([])?;
    let mut stores = Vec::new();
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        let store_name = name(&row.get::<_, Vec<u8>>(1)?)?;
        decoder.reserve(128 + store_name.len())?;
        let key_path = if let Some(raw) = row.get::<_, Option<Vec<u8>>>(2)? {
            let path = name(&raw)?;
            decoder.reserve(path.len() + path.matches(' ').count() * 32)?;
            if path.contains(' ') {
                KeyPath::Array(path.split(' ').map(str::to_owned).collect())
            } else {
                KeyPath::String(path)
            }
        } else {
            KeyPath::None
        };
        let auto_increment = match row.get::<_, i64>(3)? {
            0 => false,
            1 => true,
            _ => return Err(Error::Invalid("SQLite key generator")),
        };
        let next_key: u64 = row.get(4)?;
        if id <= 0 || next_key == 0 {
            return Err(Error::Invalid("SQLite object store"));
        }
        let mut store = Store {
            name: store_name,
            key_path,
            auto_increment,
            next_key,
            records: vec![],
        };
        records(&db, &source, id, &mut store, p, decoder)?;
        stores.push(store);
    }
    stores.sort_unstable_by(|a, b| a.name.encode_utf16().cmp(b.name.encode_utf16()));
    if stores.windows(2).any(|s| s[0].name == s[1].name) {
        return Err(Error::Invalid("duplicate SQLite store"));
    }
    p.databases.push(Database {
        origin: origin.to_owned(),
        name: database,
        version: version as u64,
        last_sequence,
        stores,
    });
    Ok(())
}

fn body(kind: i64, compressed: &[u8]) -> Result<Cow<'_, [u8]>> {
    match kind {
        0 => Ok(Cow::Borrowed(compressed)),
        2 => Ok(Cow::Owned(level::uncompress(compressed)?)),
        #[cfg(not(target_os = "android"))]
        1 => {
            let bad = Error::Invalid("IndexedDB Zstandard");
            let size = zstd::zstd_safe::get_frame_content_size(compressed)
                .map_err(|_| bad)?
                .ok_or(bad)?;
            if size > MAX_FIELD as u64 {
                return Err(Error::Limit("Zstandard output"));
            }
            let out = zstd::bulk::decompress(compressed, size as usize).map_err(|_| bad)?;
            if out.len() as u64 != size {
                return Err(bad);
            }
            Ok(Cow::Owned(out))
        }
        _ => Err(Error::Unsupported("IndexedDB compression")),
    }
}

fn records(
    db: &Connection,
    source: &Source<'_>,
    id: i64,
    store: &mut Store,
    profile: &mut Profile,
    decoder: &mut v8::Decoder,
) -> Result<()> {
    let mut st = db.prepare(
        "SELECT row_id,key,compression_type,value FROM records
         WHERE object_store_id=?1 ORDER BY key",
    )?;
    let mut rows = st.query([id])?;
    while let Some(row) = rows.next()? {
        let raw: Vec<u8> = row.get(1)?;
        // Chromium has a much lower practical key size limit. Also charge
        // array items separately so nested keys cannot exhaust memory.
        if raw.len() > 4 * 1024 * 1024 {
            return Err(Error::Limit("SQLite key"));
        }
        decoder.reserve(128 + raw.len() * 4)?;
        let key = match key::decode(&raw) {
            Ok((k, count)) => {
                decoder.reserve(count * std::mem::size_of::<crate::Value>())?;
                k
            }
            Err(_) => {
                decoder.reserve(store.name.len() + source.database.len())?;
                source.unread(profile, Some(&store.name), None);
                continue;
            }
        };
        if store
            .records
            .last()
            .is_some_and(|r| !super::key::compare(&r.key, &key).is_lt())
        {
            return Err(Error::Invalid("duplicate or unordered SQLite key"));
        }
        let mut decode = || -> Result<_> {
            let start = profile.blobs.len();
            let first = u32::try_from(start).map_err(|_| Error::Limit("profile blobs"))?;
            let payload: Vec<u8> = row.get(3)?;
            let bytes = body(row.get(2)?, &payload)?;
            let (mut files, mut embedded) = blobs::read(db, source.base, row.get(0)?, decoder)?;
            // A migrated LevelDB record can still carry a Blink wrapper.
            let unwrapped = external::unwrap(&bytes, &mut files)?;
            embedded.retain(|&i, _| i < files.len());
            let mut value = decoder.decode(&unwrapped, &files, first)?;
            if let (true, KeyPath::String(path)) = (store.auto_increment, &store.key_path) {
                inject_generated(&mut value, path, &key)?;
            }
            Ok((value, files, embedded))
        };
        match decode() {
            Ok((value, mut files, embedded)) => {
                let start = profile.blobs.len();
                for (i, b) in embedded {
                    profile.inline_blobs.insert(start + i, b);
                }
                profile.blobs.append(&mut files);
                store.records.push(Record { key, value });
            }
            Err(_) => {
                decoder.reserve(store.name.len() + source.database.len())?;
                source.unread(profile, Some(&store.name), Some(key));
            }
        }
    }
    Ok(())
}
